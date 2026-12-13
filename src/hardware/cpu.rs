use crate::config::ProfileConfig;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct CpuInfo {
    pub model: String,
    pub core_count: usize,
    pub thread_count: usize,
    pub current_governor: String,
    pub available_governors: Vec<String>,
    pub avg_freq_mhz: f32,
    pub core_freqs_mhz: Vec<f32>,
    pub temperature_c: Option<f32>,
    pub scaling_driver: String,
    pub epp: Option<String>,
}

pub struct CpuManager {
    hwmon_temp_path: Option<PathBuf>,
}

impl Default for CpuManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuManager {
    pub fn new() -> Self {
        let hwmon_temp_path = Self::find_cpu_temperature_sensor();
        Self { hwmon_temp_path }
    }

    fn find_cpu_temperature_sensor() -> Option<PathBuf> {
        // First check hwmon for k10temp (AMD Ryzen) or coretemp (Intel)
        if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
            for entry in entries.flatten() {
                let name_file = entry.path().join("name");
                if let Ok(name) = fs::read_to_string(&name_file) {
                    let name_trimmed = name.trim();
                    if name_trimmed == "k10temp"
                        || name_trimmed == "coretemp"
                        || name_trimmed == "zenpower"
                    {
                        let temp1 = entry.path().join("temp1_input");
                        if temp1.exists() {
                            return Some(temp1);
                        }
                    }
                }
            }
        }

        None
    }

    pub fn get_info(&self) -> CpuInfo {
        let model = Self::read_model_name();
        let scaling_driver =
            fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver")
                .unwrap_or_else(|_| "generic".into())
                .trim()
                .to_string();

        let current_governor =
            fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
                .unwrap_or_else(|_| "unknown".into())
                .trim()
                .to_string();

        let available_governors =
            fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_available_governors")
                .unwrap_or_default()
                .split_whitespace()
                .map(|s| s.to_string())
                .collect();

        let epp = fs::read_to_string(
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
        )
        .ok()
        .map(|s| s.trim().to_string());

        let core_freqs_mhz = Self::read_core_frequencies();
        let avg_freq_mhz = if !core_freqs_mhz.is_empty() {
            core_freqs_mhz.iter().sum::<f32>() / core_freqs_mhz.len() as f32
        } else {
            0.0
        };

        let thread_count = if !core_freqs_mhz.is_empty() {
            core_freqs_mhz.len()
        } else {
            num_cpus()
        };

        let temperature_c = self.read_temperature();

        CpuInfo {
            model,
            core_count: Self::physical_core_count().unwrap_or(thread_count),
            thread_count,
            current_governor,
            available_governors,
            avg_freq_mhz,
            core_freqs_mhz,
            temperature_c,
            scaling_driver,
            epp,
        }
    }

    fn read_model_name() -> String {
        if let Ok(cpuinfo) = fs::read_to_string("/proc/cpuinfo") {
            for line in cpuinfo.lines() {
                if line.starts_with("model name")
                    && let Some((_, val)) = line.split_once(':')
                {
                    return val.trim().to_string();
                }
            }
        }
        "Unknown CPU".to_string()
    }

    fn read_core_frequencies() -> Vec<f32> {
        cpu_paths(Path::new("/sys/devices/system/cpu"))
            .unwrap_or_default()
            .iter()
            .filter_map(|path| fs::read_to_string(path.join("cpufreq/scaling_cur_freq")).ok())
            .filter_map(|text| text.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|khz| khz / 1000.0)
            .collect()
    }

    fn physical_core_count() -> Option<usize> {
        let mut cores = std::collections::HashSet::new();
        for path in cpu_paths(Path::new("/sys/devices/system/cpu")).ok()? {
            let package = fs::read_to_string(path.join("topology/physical_package_id")).ok()?;
            let core = fs::read_to_string(path.join("topology/core_id")).ok()?;
            cores.insert((package.trim().to_string(), core.trim().to_string()));
        }
        (!cores.is_empty()).then_some(cores.len())
    }

    fn read_temperature(&self) -> Option<f32> {
        if let Some(ref path) = self.hwmon_temp_path
            && let Ok(val) = fs::read_to_string(path)
            && let Ok(milli_c) = val.trim().parse::<f32>()
        {
            let c = milli_c / 1000.0;
            return (c.is_finite() && (-30.0..=150.0).contains(&c)).then_some(c);
        }
        None
    }

    pub fn preflight(profile: &ProfileConfig) -> Result<(), String> {
        plan_profile(Path::new("/sys/devices/system/cpu"), profile).map(|_| ())
    }

    pub fn capabilities(root: &Path) -> Result<(Vec<String>, Vec<String>), String> {
        use std::collections::BTreeSet;
        let mut common: Option<BTreeSet<String>> = None;
        let mut common_epp: Option<BTreeSet<String>> = None;
        for policy in policy_paths(root)? {
            let values: BTreeSet<String> = read_value(&policy.join("scaling_available_governors"))?
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            common = Some(match common {
                Some(previous) => previous.intersection(&values).cloned().collect(),
                None => values,
            });
            let preferences: BTreeSet<String> =
                fs::read_to_string(policy.join("energy_performance_preference"))
                    .and_then(|_| {
                        fs::read_to_string(policy.join("energy_performance_available_preferences"))
                    })
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
            common_epp = Some(match common_epp {
                Some(previous) => previous.intersection(&preferences).cloned().collect(),
                None => preferences,
            });
        }
        let governors: Vec<_> = common.unwrap_or_default().into_iter().collect();
        if governors.is_empty() {
            return Err("No common CPU frequency governor across policies".into());
        }
        Ok((
            governors,
            common_epp.unwrap_or_default().into_iter().collect(),
        ))
    }

    pub fn apply_profile(profile: &ProfileConfig) -> Result<(), String> {
        let plan = plan_profile(Path::new("/sys/devices/system/cpu"), profile)?;
        write_plan(&plan)
    }

    pub fn verify_profile(profile: &ProfileConfig) -> Result<(), String> {
        verify_profile_at(Path::new("/sys/devices/system/cpu"), profile)
    }

    pub fn validate_stock_profile(profile: &ProfileConfig) -> Result<(), String> {
        for policy in policy_paths(Path::new("/sys/devices/system/cpu"))? {
            let driver = read_value(&policy.join("scaling_driver"))?;
            validate_stock_governor(&profile.cpu_governor, &driver)?;
            if policy.join("energy_performance_preference").exists() && profile.cpu_epp.is_none() {
                return Err("Stock Active needs an explicit performance or balance_performance EPP; an omitted EPP could retain Chill's power preference".into());
            }
        }
        Ok(())
    }
}

fn validate_stock_governor(governor: &str, driver: &str) -> Result<(), String> {
    let dynamic_powersave =
        governor == "powersave" && matches!(driver, "intel_pstate" | "amd-pstate-epp");
    if matches!(governor, "powersave" | "conservative") && !dynamic_powersave {
        return Err(format!(
            "Active governor {governor} on {driver} is not a stock dynamic baseline; explicitly choose a supported dynamic governor or performance"
        ));
    }
    Ok(())
}

fn verify_profile_at(root: &Path, profile: &ProfileConfig) -> Result<(), String> {
    for (path, expected) in plan_profile(root, profile)? {
        if read_value(&path)? != expected {
            return Err(format!("CPU profile readback failed at {}", path.display()));
        }
    }
    Ok(())
}

fn cpu_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths: Vec<_> = fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("cpu").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
            })
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    Ok(paths)
}

pub(super) fn policy_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut policies = Vec::new();
    match fs::read_dir(root.join("cpufreq")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                if name
                    .to_string_lossy()
                    .strip_prefix("policy")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                {
                    policies.push(entry.path());
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    if policies.is_empty() {
        for cpu in cpu_paths(root)? {
            let path = cpu.join("cpufreq");
            if path.exists() {
                policies.push(path);
            }
        }
    }
    if policies.is_empty() {
        return Err("No CPU frequency scaling policies found".into());
    }
    policies.sort();
    Ok(policies)
}

fn read_value(path: &Path) -> Result<String, String> {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))
}

fn plan_profile(root: &Path, profile: &ProfileConfig) -> Result<Vec<(PathBuf, String)>, String> {
    let mut writes = Vec::new();
    for policy in policy_paths(root)? {
        let governors = read_value(&policy.join("scaling_available_governors"))?;
        if !governors
            .split_whitespace()
            .any(|g| g == profile.cpu_governor)
        {
            return Err(format!(
                "Unsupported CPU governor: {}",
                profile.cpu_governor
            ));
        }
        let governor = policy.join("scaling_governor");
        read_value(&governor)?;
        writes.push((governor, profile.cpu_governor.clone()));
        if let Some(epp) = &profile.cpu_epp {
            let available = read_value(&policy.join("energy_performance_available_preferences"))?;
            if !available.split_whitespace().any(|p| p == epp) {
                return Err(format!("Unsupported CPU EPP: {epp}"));
            }
            let path = policy.join("energy_performance_preference");
            read_value(&path)?;
            writes.push((path, epp.clone()));
        }
        let parse = |name: &str| -> Result<u32, String> {
            read_value(&policy.join(name))?
                .parse()
                .map_err(|_| format!("Invalid CPU frequency: {name}"))
        };
        let min = parse("cpuinfo_min_freq")?;
        let max = parse("cpuinfo_max_freq")?;
        let active_min = parse("scaling_min_freq")?;
        let requested = match profile.cpu_max_freq_mhz {
            Some(mhz) => mhz.checked_mul(1000).ok_or("CPU frequency overflow")?,
            None => max,
        };
        if min == 0 || min > max || requested < min.max(active_min) || requested > max {
            return Err("Requested CPU maximum is outside device/current minimum limits".into());
        }
        let path = policy.join("scaling_max_freq");
        read_value(&path)?;
        writes.push((path, requested.to_string()));
    }
    Ok(writes)
}

fn write_plan(writes: &[(PathBuf, String)]) -> Result<(), String> {
    for (path, value) in writes {
        fs::write(path, value).map_err(|e| {
            format!(
                "CPU write failed at {} (earlier settings may have changed): {e}",
                path.display()
            )
        })?;
    }
    Ok(())
}

fn num_cpus() -> usize {
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") {
        entries
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("cpu") && name[3..].chars().all(|c| c.is_ascii_digit())
            })
            .count()
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "zenflow-cpu-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            for index in [0, 4] {
                let dir = root.join(format!("cpufreq/policy{index}"));
                fs::create_dir_all(&dir).unwrap();
                for (name, value) in [
                    ("scaling_available_governors", "powersave performance"),
                    ("scaling_governor", "performance"),
                    (
                        "energy_performance_available_preferences",
                        "power balance_performance performance",
                    ),
                    ("energy_performance_preference", "performance"),
                    ("cpuinfo_min_freq", "400000"),
                    ("cpuinfo_max_freq", "4500000"),
                    ("scaling_min_freq", "400000"),
                    ("scaling_max_freq", "4500000"),
                ] {
                    fs::write(dir.join(name), value).unwrap();
                }
            }
            Self(root)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn rollback_restores_distinct_policy_values_after_partial_write() {
        let fixture = Fixture::new();
        let mut profile = crate::config::Config::default().chill;
        profile.gpu_power_limit_w = None;
        profile.cpu_max_freq_mhz = Some(2800);
        profile.cpu_epp = Some("power".into());
        let cap = fixture.0.join("cpufreq/policy4/scaling_max_freq");
        fs::write(&cap, "3900000").unwrap();
        let plan = plan_profile(&fixture.0, &profile).unwrap();
        let snapshot =
            crate::hardware::snapshot::Snapshot::capture_at(&fixture.0, &[&profile], None).unwrap();
        write_plan(&plan[..plan.len() - 1]).unwrap();
        snapshot.restore(false).unwrap();
        assert_eq!(read_value(&cap).unwrap(), "3900000");
        assert_eq!(
            read_value(&fixture.0.join("cpufreq/policy0/scaling_max_freq")).unwrap(),
            "4500000"
        );
        for dir in policy_paths(&fixture.0).unwrap() {
            assert_eq!(
                read_value(&dir.join("scaling_governor")).unwrap(),
                "performance"
            );
            assert_eq!(
                read_value(&dir.join("energy_performance_preference")).unwrap(),
                "performance"
            );
        }
    }

    #[test]
    fn sparse_policy_fixture_receives_all_requested_settings() {
        let fixture = Fixture::new();
        let mut profile = crate::config::Config::default().chill;
        profile.cpu_epp = Some("power".into());
        profile.cpu_max_freq_mhz = Some(2800);
        let plan = plan_profile(&fixture.0, &profile).unwrap();
        assert_eq!(plan.len(), 6);
        write_plan(&plan).unwrap(); // Only fixture paths from the temporary root.
        for index in [0, 4] {
            let dir = fixture.0.join(format!("cpufreq/policy{index}"));
            assert_eq!(
                read_value(&dir.join("scaling_governor")).unwrap(),
                "powersave"
            );
            assert_eq!(
                read_value(&dir.join("scaling_max_freq")).unwrap(),
                "2800000"
            );
        }
    }

    #[test]
    fn invalid_frequency_or_epp_fails_before_any_fixture_write() {
        let fixture = Fixture::new();
        let mut profile = crate::config::Config::default().chill;
        for frequency in [u32::MAX, 1, 4501] {
            profile.cpu_max_freq_mhz = Some(frequency);
            assert!(plan_profile(&fixture.0, &profile).is_err());
        }
        profile.cpu_max_freq_mhz = Some(2800);
        profile.cpu_epp = Some("unsupported".into());
        assert!(plan_profile(&fixture.0, &profile).is_err());
        assert_eq!(
            read_value(&fixture.0.join("cpufreq/policy0/scaling_governor")).unwrap(),
            "performance"
        );
    }

    #[test]
    fn write_errors_are_reported_instead_of_ignored() {
        let fixture = Fixture::new();
        assert!(write_plan(&[(fixture.0.clone(), "cannot write to a directory".into())]).is_err());
    }

    #[test]
    fn calibration_readback_rejects_a_silently_unchanged_cpu_policy() {
        let fixture = Fixture::new();
        let profile = crate::config::Config::default().active;
        assert!(verify_profile_at(&fixture.0, &profile).is_err());
        write_plan(&plan_profile(&fixture.0, &profile).unwrap()).unwrap();
        verify_profile_at(&fixture.0, &profile).unwrap();
        fs::write(
            fixture.0.join("cpufreq/policy4/scaling_max_freq"),
            "2800000",
        )
        .unwrap();
        assert!(verify_profile_at(&fixture.0, &profile).is_err());
    }

    #[test]
    fn stock_active_distinguishes_classic_powersave_from_dynamic_pstate() {
        for driver in ["acpi-cpufreq", "amd-pstate", "intel_cpufreq", "unknown"] {
            for governor in ["powersave", "conservative"] {
                assert!(
                    validate_stock_governor(governor, driver).is_err(),
                    "{driver}: {governor}"
                );
            }
            for governor in ["schedutil", "ondemand", "performance"] {
                assert!(validate_stock_governor(governor, driver).is_ok());
            }
        }
        for driver in ["intel_pstate", "amd-pstate-epp"] {
            assert!(validate_stock_governor("powersave", driver).is_ok());
            assert!(validate_stock_governor("performance", driver).is_ok());
        }
    }
}
