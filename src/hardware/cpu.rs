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
                    if name_trimmed == "k10temp" || name_trimmed == "coretemp" || name_trimmed == "zenpower" {
                        let temp1 = entry.path().join("temp1_input");
                        if temp1.exists() {
                            return Some(temp1);
                        }
                    }
                }
            }
        }

        // Generic fallback to any temp*_input
        if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
            for entry in entries.flatten() {
                let temp1 = entry.path().join("temp1_input");
                if temp1.exists() {
                    return Some(temp1);
                }
            }
        }
        None
    }

    pub fn get_info(&self) -> CpuInfo {
        let model = Self::read_model_name();
        let scaling_driver = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver")
            .unwrap_or_else(|_| "generic".into())
            .trim()
            .to_string();

        let current_governor = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
            .unwrap_or_else(|_| "unknown".into())
            .trim()
            .to_string();

        let available_governors = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_available_governors")
            .unwrap_or_default()
            .split_whitespace()
            .map(|s| s.to_string())
            .collect();

        let epp = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference")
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
            core_count: thread_count / 2.max(1),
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
                if line.starts_with("model name") {
                    if let Some((_, val)) = line.split_once(':') {
                        return val.trim().to_string();
                    }
                }
            }
        }
        "Unknown CPU".to_string()
    }

    fn read_core_frequencies() -> Vec<f32> {
        let mut freqs = Vec::new();
        let mut idx = 0;
        loop {
            let path = format!("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_cur_freq", idx);
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(khz) = content.trim().parse::<f32>() {
                    freqs.push(khz / 1000.0);
                } else {
                    break;
                }
            } else {
                break;
            }
            idx += 1;
        }
        freqs
    }

    fn read_temperature(&self) -> Option<f32> {
        if let Some(ref path) = self.hwmon_temp_path {
            if let Ok(val) = fs::read_to_string(path) {
                if let Ok(milli_c) = val.trim().parse::<f32>() {
                    return Some(milli_c / 1000.0);
                }
            }
        }
        None
    }

    pub fn set_governor(governor: &str) -> Result<(), String> {
        let mut idx = 0;
        let mut applied_count = 0;
        let mut err_msg = None;

        loop {
            let path = format!("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_governor", idx);
            if !Path::new(&path).exists() {
                break;
            }
            if let Err(e) = fs::write(&path, governor) {
                err_msg = Some(format!("Ошибка записи в {}: {}", path, e));
                break;
            }
            applied_count += 1;
            idx += 1;
        }

        if let Some(err) = err_msg {
            Err(err)
        } else if applied_count == 0 {
            Err("Не найдено ни одного интерфейса масштабирования CPU".into())
        } else {
            Ok(())
        }
    }

    pub fn set_epp(epp: &str) -> Result<(), String> {
        let mut idx = 0;
        loop {
            let path = format!("/sys/devices/system/cpu/cpu{}/cpufreq/energy_performance_preference", idx);
            if !Path::new(&path).exists() {
                break;
            }
            let _ = fs::write(&path, epp);
            idx += 1;
        }
        Ok(())
    }

    pub fn set_max_freq(max_khz: Option<u32>) -> Result<(), String> {
        let mut idx = 0;
        loop {
            let max_path = format!("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_max_freq", idx);
            let cpuinfo_max_path = format!("/sys/devices/system/cpu/cpu{}/cpufreq/cpuinfo_max_freq", idx);
            if !Path::new(&max_path).exists() {
                break;
            }

            let val_to_write = if let Some(khz) = max_khz {
                khz.to_string()
            } else if let Ok(info_max) = fs::read_to_string(&cpuinfo_max_path) {
                info_max.trim().to_string()
            } else {
                break;
            };

            let _ = fs::write(&max_path, val_to_write);
            idx += 1;
        }
        Ok(())
    }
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
