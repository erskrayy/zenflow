use super::{
    cpu,
    gpu::{GpuInfo, GpuManager},
    nvml,
};
use crate::config::ProfileConfig;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) struct Snapshot {
    cpu: Vec<(PathBuf, String)>,
    gpu: Option<ProfileConfig>,
}

fn offset_restore_allowed(offset: i32, temperature: Option<f32>) -> Result<(), String> {
    if offset > 0 && !temperature.is_some_and(|t| t.is_finite() && (0.0..75.0).contains(&t)) {
        return Err(
            "Original positive offset left at zero: GPU is hot or temperature unavailable".into(),
        );
    }
    Ok(())
}

fn restore_cpu_with(
    snapshot: &[(PathBuf, String)],
    mut write: impl FnMut(&Path, &str) -> Result<(), String>,
    mut read: impl FnMut(&Path) -> Result<String, String>,
) -> Result<(), String> {
    let mut policies =
        std::collections::BTreeMap::<PathBuf, std::collections::BTreeMap<String, String>>::new();
    for (path, value) in snapshot {
        policies
            .entry(path.parent().ok_or("Invalid CPU snapshot")?.to_owned())
            .or_default()
            .insert(
                path.file_name()
                    .ok_or("Invalid CPU snapshot")?
                    .to_string_lossy()
                    .into_owned(),
                value.clone(),
            );
    }
    let mut errors = Vec::new();
    for (policy, values) in policies {
        // Governor transitions can change bounds/EPP. Restore it before bounds,
        // then open a valid interval before restoring the original minimum.
        if let Some(value) = values.get("scaling_governor")
            && let Err(e) = write(&policy.join("scaling_governor"), value)
        {
            errors.push(e);
        }
        let parsed = (|| -> Result<(u32, u32, u32), String> {
            let parse = |s: &str| {
                s.trim()
                    .parse::<u32>()
                    .map_err(|_| "Invalid CPU restore bound".to_owned())
            };
            let min = parse(
                values
                    .get("scaling_min_freq")
                    .ok_or("Missing CPU minimum snapshot")?,
            )?;
            let max = parse(
                values
                    .get("scaling_max_freq")
                    .ok_or("Missing CPU maximum snapshot")?,
            )?;
            let current_min = parse(&read(&policy.join("scaling_min_freq"))?)?;
            if min > max {
                return Err("Invalid CPU snapshot interval".into());
            }
            Ok((min, max, current_min.min(min)))
        })();
        match parsed {
            Ok((min, max, temporary_min)) => {
                for (name, value) in [
                    ("scaling_min_freq", temporary_min),
                    ("scaling_max_freq", max),
                    ("scaling_min_freq", min),
                ] {
                    if let Err(e) = write(&policy.join(name), &value.to_string()) {
                        errors.push(e);
                    }
                }
            }
            Err(e) => errors.push(e),
        }
        if let Some(value) = values.get("energy_performance_preference")
            && let Err(e) = write(&policy.join("energy_performance_preference"), value)
        {
            errors.push(e);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

impl Snapshot {
    pub(crate) fn capture(
        profiles: &[&ProfileConfig],
        info: Option<&GpuInfo>,
    ) -> Result<Self, String> {
        Self::capture_at(Path::new("/sys/devices/system/cpu"), profiles, info)
    }

    pub(super) fn capture_at(
        root: &Path,
        profiles: &[&ProfileConfig],
        info: Option<&GpuInfo>,
    ) -> Result<Self, String> {
        let mut cpu = Vec::new();
        for policy in cpu::policy_paths(root)? {
            for name in [
                "scaling_min_freq",
                "scaling_max_freq",
                "scaling_governor",
                "energy_performance_preference",
            ] {
                let path = policy.join(name);
                if name == "energy_performance_preference"
                    && !path
                        .try_exists()
                        .map_err(|e| format!("{}: {e}", path.display()))?
                {
                    continue;
                }
                let value =
                    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                cpu.push((path, value.trim().to_owned()));
            }
        }
        if cpu.is_empty() {
            return Err("CPU policies unavailable for restoration".into());
        }

        let gpu = if profiles.iter().any(|p| needs_gpu_readback(p)) {
            let info = info.ok_or("Cannot snapshot GPU settings")?;
            let mut profile = profiles[0].clone();
            profile.gpu_power_limit_w = None;
            profile.gpu_persistence = None;
            profile.gpu_core_offset_mhz = None;
            if profiles.iter().any(|p| p.gpu_power_limit_w.is_some()) {
                if info.power_limit_w.fract() != 0.0 {
                    return Err("Fractional GPU power caps cannot be restored exactly".into());
                }
                profile.gpu_power_limit_w = Some(info.power_limit_w as u32);
            }
            if profiles.iter().any(|p| p.gpu_persistence.is_some()) {
                profile.gpu_persistence = Some(
                    info.persistence_mode
                        .ok_or("Cannot snapshot GPU persistence")?,
                );
            }
            if profiles.iter().any(|p| p.gpu_core_offset_mhz.is_some()) {
                let offset = info
                    .core_offset_mhz
                    .ok_or("Cannot snapshot GPU core offset")?;
                if !(0..=30).contains(&offset) {
                    return Err("Existing GPU offset cannot be restored safely".into());
                }
                profile.gpu_core_offset_mhz = Some(offset);
            }

            Some(profile)
        } else {
            None
        };
        Ok(Self { cpu, gpu })
    }

    pub(crate) fn restore(&self, gpu_touched: bool) -> Result<(), String> {
        let mut errors = Vec::new();
        // Restore each component independently, even after a partially failed application.
        if let Some(gpu) = self.gpu.as_ref().filter(|_| gpu_touched) {
            if gpu.gpu_core_offset_mhz.is_some()
                && let Err(e) = nvml::set_core_offset(0)
            {
                errors.push(e);
            }
            if let Some(power) = gpu.gpu_power_limit_w
                && let Err(e) = GpuManager::set_power_limit(power)
            {
                errors.push(e);
            }
            if let Some(enabled) = gpu.gpu_persistence
                && let Err(e) = GpuManager::set_persistence(enabled)
            {
                errors.push(e);
            }
            if let Some(offset) = gpu.gpu_core_offset_mhz.filter(|v| *v > 0) {
                let temperature = GpuManager::new()
                    .read_info()
                    .ok()
                    .flatten()
                    .map(|g| g.temperature_c);
                if let Err(e) = offset_restore_allowed(offset, temperature)
                    .and_then(|()| nvml::set_core_offset(offset))
                {
                    errors.push(e);
                }
            }
        }
        if let Err(e) = restore_cpu_with(
            &self.cpu,
            |path, value| fs::write(path, value).map_err(|e| format!("{}: {e}", path.display())),
            |path| fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display())),
        ) {
            errors.push(e);
        }
        for (path, value) in &self.cpu {
            if fs::read_to_string(path)
                .ok()
                .is_none_or(|s| s.trim() != value)
            {
                errors.push(format!(
                    "CPU restoration verification failed at {}",
                    path.display()
                ));
            }
        }
        if let Some(expected) = self.gpu.as_ref().filter(|_| gpu_touched)
            && let Err(e) = verify_gpu(expected)
        {
            errors.push(format!("GPU restoration verification failed: {e}"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

pub(super) fn needs_gpu_readback(profile: &ProfileConfig) -> bool {
    profile.gpu_power_limit_w.is_some()
        || profile.gpu_core_offset_mhz.is_some()
        || profile.gpu_persistence.is_some()
}

pub(super) fn verify_gpu(profile: &ProfileConfig) -> Result<(), String> {
    if needs_gpu_readback(profile) {
        let info = GpuManager::new()
            .read_info()?
            .ok_or("GPU profile readback unavailable")?;
        if profile
            .gpu_power_limit_w
            .is_some_and(|v| info.power_limit_w != v as f32)
            || profile
                .gpu_core_offset_mhz
                .is_some_and(|v| info.core_offset_mhz != Some(v))
            || profile
                .gpu_persistence
                .is_some_and(|v| info.persistence_mode != Some(v))
        {
            return Err("GPU profile readback failed".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_restore_orders_governor_then_safe_bounds_then_epp() {
        // Simulate a policy currently capped below its original minimum. Kernels
        // reject min > max instead of postponing the validation until all writes.
        let dir = PathBuf::from("/fixture/policy0");
        let snapshot = vec![
            (dir.join("scaling_min_freq"), "2000".into()),
            (dir.join("scaling_max_freq"), "4000".into()),
            (dir.join("scaling_governor"), "powersave".into()),
            (
                dir.join("energy_performance_preference"),
                "balance_performance".into(),
            ),
        ];
        let mut min = 400_u32;
        let mut max = 1000_u32;
        let mut calls = Vec::new();
        restore_cpu_with(
            &snapshot,
            |path, value| {
                let name = path.file_name().unwrap().to_str().unwrap();
                match name {
                    "scaling_min_freq" => {
                        let v = value.parse::<u32>().unwrap();
                        assert!(v <= max);
                        min = v;
                    }
                    "scaling_max_freq" => {
                        let v = value.parse::<u32>().unwrap();
                        assert!(v >= min);
                        max = v;
                    }
                    _ => (),
                }
                calls.push(name.to_owned());
                Ok(())
            },
            |_| Ok("400".into()),
        )
        .unwrap();
        assert_eq!((min, max), (2000, 4000));
        assert_eq!(
            calls,
            [
                "scaling_governor",
                "scaling_min_freq",
                "scaling_max_freq",
                "scaling_min_freq",
                "energy_performance_preference"
            ]
        );
    }

    #[test]
    fn positive_offset_restore_requires_cool_measured_gpu() {
        assert!(offset_restore_allowed(30, Some(60.0)).is_ok());
        assert!(offset_restore_allowed(30, Some(75.0)).is_err());
        assert!(offset_restore_allowed(30, None).is_err());
        assert!(offset_restore_allowed(30, Some(f32::NAN)).is_err());
        assert!(offset_restore_allowed(0, None).is_ok());
    }
}
