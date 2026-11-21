use std::process::Command;

#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub temperature_c: f32,
    pub fan_speed_percent: Option<u32>,
    pub power_draw_w: f32,
    pub power_limit_w: f32,
    pub power_min_limit_w: f32,
    pub power_max_limit_w: f32,
    pub util_gpu_percent: u32,
    pub util_mem_percent: u32,
    pub memory_used_mb: u32,
    pub memory_total_mb: u32,
    pub clock_graphics_mhz: u32,
    pub clock_memory_mhz: u32,
    pub persistence_mode: bool,
}

pub struct GpuManager {
    has_nvidia_smi: bool,
}

impl GpuManager {
    pub fn new() -> Self {
        let has_nvidia_smi = which::which("nvidia-smi").is_ok();
        Self { has_nvidia_smi }
    }

    pub fn is_available(&self) -> bool {
        self.has_nvidia_smi
    }

    pub fn get_info(&self) -> Option<GpuInfo> {
        if !self.has_nvidia_smi {
            return None;
        }

        let output = Command::new("nvidia-smi")
            .args([
                "--query-gpu=name,temperature.gpu,fan.speed,power.draw,power.limit,power.min_limit,power.max_limit,utilization.gpu,utilization.memory,memory.used,memory.total,clocks.current.graphics,clocks.current.memory,persistence_mode",
                "--format=csv,noheader,nounits",
            ])
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let text = String::from_utf8_lossy(&output.stdout);
        let first_line = text.lines().next()?;
        let parts: Vec<&str> = first_line.split(',').map(|s| s.trim()).collect();

        if parts.len() < 14 {
            return None;
        }

        Some(GpuInfo {
            name: parts[0].to_string(),
            temperature_c: parts[1].parse::<f32>().unwrap_or(0.0),
            fan_speed_percent: parts[2].parse::<u32>().ok(),
            power_draw_w: parts[3].parse::<f32>().unwrap_or(0.0),
            power_limit_w: parts[4].parse::<f32>().unwrap_or(145.0),
            power_min_limit_w: parts[5].parse::<f32>().unwrap_or(123.0),
            power_max_limit_w: parts[6].parse::<f32>().unwrap_or(145.0),
            util_gpu_percent: parts[7].parse::<u32>().unwrap_or(0),
            util_mem_percent: parts[8].parse::<u32>().unwrap_or(0),
            memory_used_mb: parts[9].parse::<u32>().unwrap_or(0),
            memory_total_mb: parts[10].parse::<u32>().unwrap_or(8192),
            clock_graphics_mhz: parts[11].parse::<u32>().unwrap_or(0),
            clock_memory_mhz: parts[12].parse::<u32>().unwrap_or(0),
            persistence_mode: parts[13].eq_ignore_ascii_case("enabled"),
        })
    }

    pub fn set_power_limit(limit_w: u32) -> Result<(), String> {
        let output = Command::new("nvidia-smi")
            .args(["-pl", &limit_w.to_string()])
            .output()
            .map_err(|e| format!("Не удалось запустить nvidia-smi: {}", e))?;

        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr);
            let out = String::from_utf8_lossy(&output.stdout);
            Err(format!("{}{}", err.trim(), out.trim()))
        }
    }

    pub fn set_clock_lock(max_mhz: Option<u32>) -> Result<(), String> {
        let output = match max_mhz {
            Some(max) => Command::new("nvidia-smi")
                .args(["-lgc", &format!("210,{}", max)])
                .output(),
            None => Command::new("nvidia-smi")
                .args(["-rgc"])
                .output(),
        }.map_err(|e| format!("Не удалось выполнить команду фиксации частот: {}", e))?;

        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr);
            let out = String::from_utf8_lossy(&output.stdout);
            Err(format!("{}{}", err.trim(), out.trim()))
        }
    }

    pub fn set_persistence(enabled: bool) -> Result<(), String> {
        let flag = if enabled { "1" } else { "0" };
        let output = Command::new("nvidia-smi")
            .args(["-pm", flag])
            .output()
            .map_err(|e| format!("Не удалось запустить nvidia-smi: {}", e))?;

        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr);
            let out = String::from_utf8_lossy(&output.stdout);
            Err(format!("{}{}", err.trim(), out.trim()))
        }
    }
}
