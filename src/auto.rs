use crate::config::{AutoConfig, Mode};
use crate::hardware::HardwareState;
use std::time::{Duration, Instant};
use sysinfo::{ProcessesToUpdate, System};

#[derive(Debug, Clone)]
pub struct AutoDecision {
    pub target_mode: Mode,
    pub reason: String,
    pub changed: bool,
}

pub struct AutoEngine {
    sys: System,
    current_applied: Mode,
    candidate_mode: Mode,
    candidate_start: Instant,
    last_process_refresh: Instant,
    cached_process_match: Option<(Mode, String)>,
    initialized: bool,
}

impl AutoEngine {
    pub fn new(initial_mode: Mode) -> Self {
        let sys = System::new().expect("Не удалось инициализировать sysinfo");
        Self {
            sys,
            current_applied: if initial_mode.is_concrete() { initial_mode } else { Mode::Active },
            candidate_mode: Mode::Active,
            candidate_start: Instant::now(),
            last_process_refresh: Instant::now().checked_sub(Duration::from_secs(10)).unwrap_or_else(Instant::now),
            cached_process_match: None,
            initialized: false,
        }
    }

    pub fn current_mode(&self) -> Mode {
        self.current_applied
    }

    pub fn evaluate(&mut self, hw: &HardwareState, cfg: &AutoConfig) -> AutoDecision {
        // 1. Refresh processes every 1.5s
        if self.last_process_refresh.elapsed() >= Duration::from_millis(1500) || !self.initialized {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            self.cached_process_match = self.scan_processes(hw);
            self.last_process_refresh = Instant::now();
        }

        // 2. Determine raw candidate mode
        let (raw_candidate, reason) = if let Some((mode, ref proc_name)) = self.cached_process_match {
            (mode, format!("Обнаружен процесс: {}", proc_name))
        } else {
            self.evaluate_by_metrics(hw, cfg)
        };

        // 3. First run initialization
        if !self.initialized {
            self.initialized = true;
            self.current_applied = raw_candidate;
            self.candidate_mode = raw_candidate;
            self.candidate_start = Instant::now();
            return AutoDecision {
                target_mode: self.current_applied,
                reason,
                changed: true,
            };
        }

        // 4. Smoothing / hysteresis logic
        let now = Instant::now();
        if raw_candidate != self.candidate_mode {
            self.candidate_mode = raw_candidate;
            self.candidate_start = now;
        }

        let is_upgrade = self.rank(raw_candidate) > self.rank(self.current_applied);
        let required_duration = if is_upgrade {
            Duration::from_millis(800) // Fast 0.8s upscale for games/AI
        } else {
            Duration::from_secs(cfg.downscale_delay_secs) // Slower downscale to prevent jitter
        };

        let changed = if raw_candidate != self.current_applied && self.candidate_start.elapsed() >= required_duration {
            self.current_applied = raw_candidate;
            true
        } else {
            false
        };

        AutoDecision {
            target_mode: self.current_applied,
            reason,
            changed,
        }
    }

    fn rank(&self, mode: Mode) -> u8 {
        match mode {
            Mode::Chill => 1,
            Mode::Active => 2,
            Mode::Turbo => 3,
            Mode::Auto => 2,
        }
    }

    fn evaluate_by_metrics(&self, hw: &HardwareState, cfg: &AutoConfig) -> (Mode, String) {
        let gpu_util = hw.gpu.as_ref().map(|g| g.util_gpu_percent).unwrap_or(0);
        let gpu_power = hw.gpu.as_ref().map(|g| g.power_draw_w).unwrap_or(0.0);
        let cpu_freq = hw.cpu.avg_freq_mhz;

        // Turbo condition: High GPU utilization or heavy GPU power draw
        if gpu_util >= cfg.turbo_gpu_util || gpu_power >= 110.0 {
            return (
                Mode::Turbo,
                format!("Высокая нагрузка GPU: {}% ({:.1}W)", gpu_util, gpu_power),
            );
        }

        // Active condition: Moderate GPU load or CPU ramping up
        if gpu_util >= cfg.chill_gpu_util || gpu_power >= 45.0 || cpu_freq > 3500.0 {
            return (
                Mode::Active,
                format!("Активная нагрузка: GPU {}% ({:.1}W), CPU {:.0}MHz", gpu_util, gpu_power, cpu_freq),
            );
        }

        // Chill condition: System is idling or doing light media
        (
            Mode::Chill,
            format!("Простой системы: GPU {}% ({:.1}W), 0dB тишина", gpu_util, gpu_power),
        )
    }

    fn scan_processes(&self, hw: &HardwareState) -> Option<(Mode, String)> {
        let gpu_util = hw.gpu.as_ref().map(|g| g.util_gpu_percent).unwrap_or(0);
        let gpu_power = hw.gpu.as_ref().map(|g| g.power_draw_w).unwrap_or(0.0);

        // Keywords that always trigger Turbo (heavy full-screen games, renderers)
        const HEAVY_GAMES: &[&str] = &[
            "gamescope", "wine64-preloader", "proton", "cyberpunk2077",
            "witcher3", "starfield", "eldenring", "baldursgate3",
        ];

        // AI keywords: Turbo when active (CPU or GPU activity), otherwise Active
        const AI_KEYWORDS: &[&str] = &[
            "ollama", "vllm", "llama-box", "llama-cli", "koboldcpp",
            "text-generation-webui", "lmstudio", "comfyui", "stable-diffusion",
            "invokeai", "torchrun",
        ];

        // Light games & dev tools: Active
        const ACTIVE_KEYWORDS: &[&str] = &[
            "cs2", "dota2", "osu!", "minecraft", "javaw", "retroarch",
            "ryujinx", "yuzu", "rpcs3", "pcsx2", "godot", "unity", "blender",
            "code", "rust-analyzer", "clion", "pycharm", "idea", "studio.sh",
            "obs", "obs64", "kdenlive", "ffmpeg",
        ];

        let mut found_candidate: Option<(Mode, String)> = None;

        for (_pid, process) in self.sys.processes() {
            let name_lower = process.name().to_string_lossy().to_lowercase();
            let cpu = process.cpu_usage();

            // 1. Direct heavy games -> Immediate Turbo
            for kw in HEAVY_GAMES {
                if name_lower.contains(kw) {
                    return Some((Mode::Turbo, format!("Игра: {}", name_lower)));
                }
            }

            // 2. Active AI inference
            for kw in AI_KEYWORDS {
                if name_lower.contains(kw) {
                    // If AI process is actively working (CPU > 5% or GPU > 15% or Power > 50W), engage Turbo
                    if cpu > 5.0 || gpu_util > 15 || gpu_power > 50.0 {
                        return Some((Mode::Turbo, format!("ИИ-инференс: {} (активен)", kw)));
                    } else if found_candidate.is_none() {
                        // AI is idling in background -> keep Active or Chill
                        found_candidate = Some((Mode::Active, format!("ИИ в фоне: {}", kw)));
                    }
                }
            }

            // 3. Python AI scripts
            if name_lower.contains("python") {
                for arg in process.cmd() {
                    let arg_str = arg.to_string_lossy().to_lowercase();
                    for kw in AI_KEYWORDS {
                        if arg_str.contains(kw) {
                            if cpu > 5.0 || gpu_util > 15 || gpu_power > 50.0 {
                                return Some((Mode::Turbo, format!("Python AI: {} (активен)", kw)));
                            } else if found_candidate.is_none() {
                                found_candidate = Some((Mode::Active, format!("Python AI: {} (фон)", kw)));
                            }
                        }
                    }
                }
            }

            // 4. Compilers under active load
            if (name_lower == "rustc" || name_lower == "cargo" || name_lower == "clang++" || name_lower == "g++")
                && cpu > 30.0
            {
                return Some((Mode::Turbo, format!("Компиляция: {} (нагрузка {:.0}%)", name_lower, cpu)));
            }

            // 5. Active games & tools
            if found_candidate.is_none() {
                for kw in ACTIVE_KEYWORDS {
                    if name_lower.contains(kw) {
                        found_candidate = Some((Mode::Active, name_lower.clone()));
                        break;
                    }
                }
            }
        }

        found_candidate
    }
}
