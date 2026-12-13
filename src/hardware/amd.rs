//! AMDGPU sysfs backend. Units follow the kernel's hwmon ABI.
//! https://docs.kernel.org/gpu/amdgpu/thermal.html
use super::gpu::GpuInfo;
use crate::config::ProfileConfig;
use std::fs;
use std::path::{Path, PathBuf};

pub struct AmdGpu {
    device: PathBuf,
    hwmon: PathBuf,
}

impl AmdGpu {
    pub fn discover(root: &Path) -> Result<Option<Self>, String> {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Cannot enumerate DRM devices: {error}")),
        };
        let mut cards: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                    s.strip_prefix("card")
                        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                })
            })
            .collect();
        cards.sort();
        for card in cards {
            let device = card.join("device");
            if fs::read_to_string(device.join("vendor"))
                .unwrap_or_default()
                .trim()
                != "0x1002"
            {
                continue;
            }
            let driver = fs::read_link(device.join("driver"))
                .map_err(|e| format!("AMD driver unavailable: {e}"))?;
            if driver.file_name().is_none_or(|s| s != "amdgpu") {
                continue;
            }
            let mut hwmons: Vec<_> = fs::read_dir(device.join("hwmon"))
                .map_err(|e| format!("AMD hwmon unavailable: {e}"))?
                .flatten()
                .map(|entry| entry.path())
                .collect();
            hwmons.sort();
            for hwmon in hwmons {
                if fs::read_to_string(hwmon.join("name"))
                    .unwrap_or_default()
                    .trim()
                    == "amdgpu"
                {
                    return Ok(Some(Self { device, hwmon }));
                }
            }
            return Err("AMD GPU found, but amdgpu sensors are unavailable".into());
        }
        Ok(None)
    }

    fn value(path: &Path) -> Result<f32, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("AMD {}: {e}", path.display()))?;
        let value: f32 = text
            .trim()
            .parse()
            .map_err(|_| format!("Invalid AMD sensor: {}", path.display()))?;
        if !value.is_finite() || value < 0.0 {
            return Err(format!("Invalid AMD sensor: {}", path.display()));
        }
        Ok(value)
    }

    pub fn power_limits(&self) -> Result<Option<(f32, f32)>, String> {
        let min = self.hwmon.join("power1_cap_min");
        let max = self.hwmon.join("power1_cap_max");
        if !min.exists() || !max.exists() || !self.hwmon.join("power1_cap").exists() {
            return Ok(None);
        }
        let range = (
            Self::value(&min)? / 1_000_000.0,
            Self::value(&max)? / 1_000_000.0,
        );
        if range.0 <= 0.0 || range.1 < range.0 {
            return Err("Invalid AMD power range".into());
        }
        Ok(Some(range))
    }

    pub fn default_power_limit(&self) -> Result<Option<f32>, String> {
        let path = self.hwmon.join("power1_cap_default");
        if !path.exists() {
            return Ok(None);
        }
        let watts = Self::value(&path)? / 1_000_000.0;
        if watts <= 0.0 {
            return Err("Invalid AMD default power cap".into());
        }
        Ok(Some(watts))
    }

    pub fn preflight(&self, profile: &ProfileConfig) -> Result<(), String> {
        if profile.gpu_core_offset_mhz.is_some()
            || profile.gpu_lock_max_clock_mhz.is_some()
            || profile.gpu_reset_clocks
            || profile.gpu_persistence.is_some()
        {
            return Err("AMD supports power limits here; NVIDIA clock locks/reset and persistence are unsupported".into());
        }
        if let Some(power) = profile.gpu_power_limit_w {
            let (min, max) = self
                .power_limits()?
                .ok_or("AMD power cap control is unavailable")?;
            if (power as f32) < min || (power as f32) > max {
                return Err(format!("AMD power limit {power}W outside {min}..{max}W"));
            }
        }
        Ok(())
    }

    pub fn set_power_limit(&self, power: u32) -> Result<(), String> {
        let mut profile = crate::config::Config::default().active;
        profile.gpu_power_limit_w = Some(power);
        self.preflight(&profile)?;
        fs::write(
            self.hwmon.join("power1_cap"),
            (u64::from(power) * 1_000_000).to_string(),
        )
        .map_err(|e| format!("AMD power cap write failed: {e}"))
    }

    pub fn read_info(&self) -> Result<GpuInfo, String> {
        let read = |name: &str| Self::value(&self.hwmon.join(name));
        let device = |name: &str| Self::value(&self.device.join(name));
        let (min, max) = self
            .power_limits()?
            .ok_or("AMD power cap sensors unavailable")?;
        let busy = device("gpu_busy_percent")?;
        let memory_busy = device("mem_busy_percent")?;
        let temperature = read("temp1_input")? / 1000.0;
        if busy > 100.0 || memory_busy > 100.0 || temperature > 150.0 {
            return Err("AMD telemetry outside valid range".into());
        }
        let memory_used = device("mem_info_vram_used")? / 1_048_576.0;
        let memory_total = device("mem_info_vram_total")? / 1_048_576.0;
        if memory_total <= 0.0 || memory_used > memory_total {
            return Err("Invalid AMD VRAM telemetry".into());
        }
        let name = fs::read_to_string(self.device.join("product_name"))
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                format!(
                    "Radeon ({})",
                    fs::read_to_string(self.device.join("device"))
                        .unwrap_or_else(|_| "unknown device".into())
                        .trim()
                )
            });
        Ok(GpuInfo {
            name: format!("AMD {}", name.trim()),
            temperature_c: temperature,
            fan_speed_percent: None, // PWM duty is not measured fan RPM or percentage.
            power_draw_w: read("power1_average").or_else(|_| read("power1_input"))? / 1_000_000.0,
            power_limit_w: read("power1_cap")? / 1_000_000.0,
            power_min_limit_w: min,
            power_max_limit_w: max,
            util_gpu_percent: busy as u32,
            util_mem_percent: memory_busy as u32,
            memory_used_mb: memory_used as u32,
            memory_total_mb: memory_total as u32,
            clock_graphics_mhz: (read("freq1_input")? / 1_000_000.0) as u32,
            clock_memory_mhz: (read("freq2_input")? / 1_000_000.0) as u32,
            persistence_mode: None,
            core_offset_mhz: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "zenflow-amd-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let device = root.join("card1/device");
            let hwmon = device.join("hwmon/hwmon2");
            fs::create_dir_all(&hwmon).unwrap();
            symlink("../../../drivers/amdgpu", device.join("driver")).unwrap();
            for (name, value) in [
                ("vendor", "0x1002"),
                ("device", "0x744c"),
                ("product_name", "Radeon fixture"),
                ("gpu_busy_percent", "90"),
                ("mem_busy_percent", "25"),
                ("mem_info_vram_used", "2147483648"),
                ("mem_info_vram_total", "8589934592"),
            ] {
                fs::write(device.join(name), value).unwrap();
            }
            for (name, value) in [
                ("name", "amdgpu"),
                ("temp1_input", "65000"),
                ("power1_average", "125000000"),
                ("power1_cap", "200000000"),
                ("power1_cap_min", "100000000"),
                ("power1_cap_max", "250000000"),
                ("freq1_input", "2300000000"),
                ("freq2_input", "1000000000"),
            ] {
                fs::write(hwmon.join(name), value).unwrap();
            }
            Self(root)
        }
        fn gpu(&self) -> AmdGpu {
            AmdGpu::discover(&self.0).unwrap().unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn amd_sysfs_telemetry_uses_kernel_units() {
        let f = Fixture::new();
        let info = f.gpu().read_info().unwrap();
        assert_eq!(info.temperature_c, 65.0);
        assert_eq!(info.power_draw_w, 125.0);
        assert_eq!(info.util_gpu_percent, 90);
        assert_eq!(info.memory_total_mb, 8192);
        assert_eq!(info.clock_graphics_mhz, 2300);
    }

    #[test]
    fn power_write_is_bounded_and_converted_to_microwatts() {
        let f = Fixture::new();
        let gpu = f.gpu();
        assert!(gpu.set_power_limit(99).is_err());
        assert_eq!(
            fs::read_to_string(gpu.hwmon.join("power1_cap")).unwrap(),
            "200000000"
        );
        gpu.set_power_limit(175).unwrap();
        assert_eq!(
            fs::read_to_string(gpu.hwmon.join("power1_cap")).unwrap(),
            "175000000"
        );
    }

    #[test]
    fn default_power_comes_from_the_vendor_default_sensor() {
        let f = Fixture::new();
        let gpu = f.gpu();
        assert_eq!(gpu.default_power_limit().unwrap(), None);
        fs::write(gpu.hwmon.join("power1_cap_default"), "175000000").unwrap();
        assert_eq!(gpu.default_power_limit().unwrap(), Some(175.0));
        fs::write(gpu.hwmon.join("power1_cap_default"), "NaN").unwrap();
        assert!(gpu.default_power_limit().is_err());
    }

    #[test]
    fn missing_and_invalid_sensors_are_errors_not_idle() {
        let f = Fixture::new();
        let gpu = f.gpu();
        fs::write(gpu.device.join("gpu_busy_percent"), "101").unwrap();
        assert!(gpu.read_info().is_err());
        fs::remove_file(gpu.device.join("gpu_busy_percent")).unwrap();
        assert!(gpu.read_info().is_err());
    }

    #[test]
    fn nvidia_specific_controls_are_rejected_before_amd_writes() {
        let f = Fixture::new();
        let gpu = f.gpu();
        let mut profile = crate::config::Config::default().active;
        profile.gpu_persistence = Some(false);
        assert!(gpu.preflight(&profile).is_err());
        fs::remove_file(gpu.hwmon.join("power1_cap_min")).unwrap();
        assert_eq!(gpu.power_limits().unwrap(), None);
    }
}
