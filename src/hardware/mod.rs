pub mod cpu;
pub mod gpu;
pub mod memory;

use crate::config::ProfileConfig;
use crate::privilege::Privilege;
use cpu::{CpuInfo, CpuManager};
use gpu::{GpuInfo, GpuManager};
use memory::{MemoryInfo, MemoryManager};

#[derive(Debug, Clone)]
pub struct HardwareState {
    pub cpu: CpuInfo,
    pub gpu: Option<GpuInfo>,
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

impl HardwareController {
    pub fn new() -> Self {
        Self {
            cpu_manager: CpuManager::new(),
            gpu_manager: GpuManager::new(),
        }
    }

    pub fn read_state(&self) -> HardwareState {
        HardwareState {
            cpu: self.cpu_manager.get_info(),
            gpu: self.gpu_manager.get_info(),
            memory: MemoryManager::get_info(),
        }
    }

    pub fn apply_profile(profile: &ProfileConfig) -> ApplyReport {
        let is_root = Privilege::is_root();

        // 1. CPU
        let cpu_status = if !is_root {
            Err("Требуются права root для смены CPU governor/частот".into())
        } else {
            let mut cpu_logs = Vec::new();
            match CpuManager::set_governor(&profile.cpu_governor) {
                Ok(_) => cpu_logs.push(format!("Governor: {}", profile.cpu_governor)),
                Err(e) => cpu_logs.push(format!("Governor error: {}", e)),
            }

            if let Some(ref epp) = profile.cpu_epp {
                let _ = CpuManager::set_epp(epp);
                cpu_logs.push(format!("EPP: {}", epp));
            }

            let _ = CpuManager::set_max_freq(profile.cpu_max_freq_mhz.map(|mhz| mhz * 1000));
            if let Some(mhz) = profile.cpu_max_freq_mhz {
                cpu_logs.push(format!("MaxFreq: {} MHz", mhz));
            } else {
                cpu_logs.push("MaxFreq: Dynamic Boost".into());
            }

            Ok(cpu_logs.join(", "))
        };

        // 2. GPU
        let gpu_status = if !GpuManager::new().is_available() {
            Err("NVIDIA GPU не обнаружен".into())
        } else if !is_root {
            Err("Требуются права root для смены лимитов питания GPU".into())
        } else {
            let mut gpu_logs = Vec::new();

            if let Some(pl) = profile.gpu_power_limit_w {
                match GpuManager::set_power_limit(pl) {
                    Ok(_) => gpu_logs.push(format!("PowerLimit: {}W", pl)),
                    Err(e) => gpu_logs.push(format!("PL error: {}", e)),
                }
            }

            match GpuManager::set_clock_lock(profile.gpu_lock_max_clock_mhz) {
                Ok(_) => {
                    if let Some(clock) = profile.gpu_lock_max_clock_mhz {
                        gpu_logs.push(format!("ClockLock: {} MHz", clock));
                    } else {
                        gpu_logs.push("Clocks: Unlocked (Auto-boost)".into());
                    }
                }
                Err(e) => gpu_logs.push(format!("Clocks error: {}", e)),
            }

            match GpuManager::set_persistence(profile.gpu_persistence) {
                Ok(_) => gpu_logs.push(format!("Persistence: {}", if profile.gpu_persistence { "ON" } else { "OFF" })),
                Err(e) => gpu_logs.push(format!("Persistence error: {}", e)),
            }

            Ok(gpu_logs.join(", "))
        };

        // 3. Memory
        let memory_status = if profile.trim_memory {
            if is_root {
                match MemoryManager::trim_caches() {
                    Ok(_) => Ok("Кэш ядра и страницы памяти сжаты/освобождены".into()),
                    Err(e) => Err(e),
                }
            } else {
                Err("Очистка системного кэша требует прав root".into())
            }
        } else {
            Ok("Память не изменялась (штатный режим)".into())
        };

        ApplyReport {
            cpu_status,
            gpu_status,
            memory_status,
        }
    }
}
