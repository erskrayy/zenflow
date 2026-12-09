pub mod amd;
pub mod cpu;
pub mod gpu;
pub mod memory;
pub mod nvml;

use crate::config::ProfileConfig;
use crate::privilege::Privilege;
use cpu::{CpuInfo, CpuManager};
use gpu::{GpuInfo, GpuManager};
use memory::{MemoryInfo, MemoryManager};

#[derive(Debug, Clone)]
pub struct HardwareState {
    pub cpu: CpuInfo,
    pub gpu: Option<GpuInfo>,
    pub gpu_error: Option<String>,
    pub memory: MemoryInfo,
}

pub struct HardwareController {
    cpu_manager: CpuManager,
    gpu_manager: GpuManager,
}

#[derive(Debug, Clone)]
pub struct ApplyReport {
    pub cpu_status: Result<String, String>,
    pub gpu_status: Result<String, String>,
    pub memory_status: Result<String, String>,
}

impl ApplyReport {
    pub fn is_success(&self) -> bool {
        self.cpu_status.is_ok() && self.gpu_status.is_ok() && self.memory_status.is_ok()
    }

    pub fn into_result(self) -> Result<(), String> {
        let errors: Vec<_> = [
            ("CPU", self.cpu_status),
            ("GPU", self.gpu_status),
            ("Memory", self.memory_status),
        ]
        .into_iter()
        .filter_map(|(component, status)| status.err().map(|e| format!("{component}: {e}")))
        .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

impl Default for HardwareController {
    fn default() -> Self {
        Self::new()
    }
}

impl HardwareController {
    pub fn new() -> Self {
        Self {
            cpu_manager: CpuManager::new(),
            gpu_manager: GpuManager::new(),
        }
    }

    pub fn read_state(&self) -> HardwareState {
        let (gpu, gpu_error) = match self.gpu_manager.read_info() {
            Ok(gpu) => (gpu, None),
            Err(error) => (None, Some(error)),
        };
        HardwareState {
            cpu: self.cpu_manager.get_info(),
            gpu,
            gpu_error,
            memory: MemoryManager::get_info(),
        }
    }

    pub fn apply_profile(profile: &ProfileConfig) -> ApplyReport {
        if !Privilege::is_root() {
            return failed_preflight("Hardware application requires root".into());
        }
        apply_with(profile, &mut SystemBackend)
    }
}

trait Backend {
    fn preflight(&mut self, profile: &ProfileConfig) -> Result<bool, String>;
    fn cpu(&mut self, profile: &ProfileConfig) -> Result<(), String>;
    fn gpu(&mut self, profile: &ProfileConfig) -> Result<(), String>;
    fn memory(&mut self) -> Result<(), String>;
}

struct SystemBackend;

impl Backend for SystemBackend {
    fn preflight(&mut self, profile: &ProfileConfig) -> Result<bool, String> {
        CpuManager::preflight(profile)?;
        GpuManager::preflight(profile)
    }
    fn cpu(&mut self, profile: &ProfileConfig) -> Result<(), String> {
        CpuManager::apply_profile(profile)
    }
    fn gpu(&mut self, profile: &ProfileConfig) -> Result<(), String> {
        // Remove an offset before lowering clocks or power. Positive offsets are last.
        if profile.gpu_core_offset_mhz == Some(0) {
            nvml::set_core_offset(0)?;
        }
        if let Some(power) = profile.gpu_power_limit_w {
            GpuManager::set_power_limit(power)?;
        }
        if profile.gpu_lock_max_clock_mhz.is_some() || profile.gpu_reset_clocks {
            GpuManager::set_clock_lock(profile.gpu_lock_max_clock_mhz)?;
        }
        if let Some(enabled) = profile.gpu_persistence {
            GpuManager::set_persistence(enabled)?;
        }
        if let Some(offset) = profile.gpu_core_offset_mhz.filter(|v| *v > 0) {
            // Recheck temperature immediately before applying, not only in preflight.
            GpuManager::check_offset_temperature()?;
            nvml::set_core_offset(offset)?;
        }
        Ok(())
    }
    fn memory(&mut self) -> Result<(), String> {
        MemoryManager::trim_caches()
    }
}

fn failed_preflight(error: String) -> ApplyReport {
    ApplyReport {
        cpu_status: Err(format!("Preflight: {error}")),
        gpu_status: Err("Not attempted".into()),
        memory_status: Err("Not attempted".into()),
    }
}

fn apply_with(profile: &ProfileConfig, backend: &mut impl Backend) -> ApplyReport {
    let gpu_available = match backend.preflight(profile) {
        Ok(available) => available,
        Err(error) => return failed_preflight(error),
    };
    let cpu_status = backend
        .cpu(profile)
        .map(|_| "Requested governor, EPP and frequency limit written".into());
    if cpu_status.is_err() {
        return ApplyReport {
            cpu_status,
            gpu_status: Err("Not attempted after CPU failure".into()),
            memory_status: Err("Not attempted after CPU failure".into()),
        };
    }
    let gpu_status = if gpu_available {
        backend
            .gpu(profile)
            .map(|_| "Requested GPU settings written".into())
    } else {
        Ok("Skipped: no GPU settings requested".into())
    };
    let memory_status = if gpu_status.is_err() {
        Err("Not attempted after GPU failure".into())
    } else if profile.trim_memory {
        backend
            .memory()
            .map(|_| "Requested compaction and cache drop completed".into())
    } else {
        Ok("Unchanged (cache trimming disabled)".into())
    };
    ApplyReport {
        cpu_status,
        gpu_status,
        memory_status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeBackend {
        fail: Option<&'static str>,
        gpu_present: bool,
        writes: Vec<&'static str>,
    }
    impl Backend for FakeBackend {
        fn preflight(&mut self, _: &ProfileConfig) -> Result<bool, String> {
            if self.fail == Some("preflight") {
                Err("invalid device limits".into())
            } else {
                Ok(self.gpu_present)
            }
        }
        fn cpu(&mut self, _: &ProfileConfig) -> Result<(), String> {
            self.perform("cpu")
        }
        fn gpu(&mut self, _: &ProfileConfig) -> Result<(), String> {
            self.perform("gpu")
        }
        fn memory(&mut self) -> Result<(), String> {
            self.perform("memory")
        }
    }
    impl FakeBackend {
        fn perform(&mut self, name: &'static str) -> Result<(), String> {
            self.writes.push(name);
            if self.fail == Some(name) {
                Err(format!("{name} rejected"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn failed_preflight_performs_no_writes() {
        let mut backend = FakeBackend {
            fail: Some("preflight"),
            ..Default::default()
        };
        let report = apply_with(&crate::config::Config::default().active, &mut backend);
        assert!(!report.is_success());
        assert!(backend.writes.is_empty());
    }

    #[test]
    fn component_errors_fail_the_report_and_stop_later_writes() {
        let mut profile = crate::config::Config::default().turbo;
        profile.trim_memory = true; // FakeBackend only: no kernel memory operations.
        for (fail, expected) in [
            ("cpu", vec!["cpu"]),
            ("gpu", vec!["cpu", "gpu"]),
            ("memory", vec!["cpu", "gpu", "memory"]),
        ] {
            let mut backend = FakeBackend {
                fail: Some(fail),
                gpu_present: true,
                ..Default::default()
            };
            let report = apply_with(&profile, &mut backend);
            assert!(!report.is_success());
            assert!(report.into_result().unwrap_err().contains("rejected"));
            assert_eq!(backend.writes, expected);
        }
    }

    #[test]
    fn absent_nvidia_is_explicitly_skipped_for_cpu_only_operation() {
        let mut backend = FakeBackend::default();
        let report = apply_with(&crate::config::Config::default().active, &mut backend);
        assert!(report.is_success());
        assert!(report.gpu_status.as_ref().unwrap().contains("Skipped"));
        assert_eq!(backend.writes, vec!["cpu"]);
    }
}
