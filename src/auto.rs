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
    applied: bool,
}

impl AutoEngine {
    pub fn new(initial_mode: Mode) -> Self {
        let mut sys = System::new().expect("Не удалось инициализировать sysinfo");
        sys.refresh_cpu_all();
        Self {
            sys,
            current_applied: if initial_mode.is_concrete() {
                initial_mode
            } else {
                Mode::Active
            },
            candidate_mode: Mode::Active,
            candidate_start: Instant::now(),
            last_process_refresh: Instant::now()
                .checked_sub(Duration::from_secs(10))
                .unwrap_or_else(Instant::now),
            cached_process_match: None,
            initialized: false,
            applied: false,
        }
    }

    pub fn current_mode(&self) -> Mode {
        self.current_applied
    }

    /// Only the application owner can acknowledge a successful hardware change.
    pub fn mark_applied(&mut self, mode: Mode) {
        if mode.is_concrete() {
            self.current_applied = mode;
            self.applied = true;
        }
    }

    pub fn evaluate(&mut self, hw: &HardwareState, cfg: &AutoConfig) -> AutoDecision {
        if let Some(error) = &hw.gpu_error {
            return AutoDecision {
                target_mode: self.current_applied,
                reason: format!("Auto paused: GPU telemetry unavailable ({error})"),
                changed: false,
            };
        }
        self.sys.refresh_cpu_all();

        // 1. Refresh processes every 2 seconds
        if self.last_process_refresh.elapsed() >= Duration::from_millis(2000) || !self.initialized {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            self.cached_process_match = self.scan_processes();
            self.last_process_refresh = Instant::now();
        }

        // 2. Determine raw candidate mode
        let metrics = Self::evaluate_metrics(hw, self.sys.global_cpu_usage(), cfg);
        let (raw_candidate, reason, is_explicit_process) =
            Self::strongest_signal(self.cached_process_match.as_ref(), metrics);

        self.consider_candidate(
            raw_candidate,
            reason,
            is_explicit_process,
            cfg,
            Instant::now(),
        )
    }

    fn consider_candidate(
        &mut self,
        raw_candidate: Mode,
        reason: String,
        is_explicit_process: bool,
        cfg: &AutoConfig,
        now: Instant,
    ) -> AutoDecision {
        // 3. First run initialization
        if !self.initialized {
            self.initialized = true;
            self.candidate_mode = raw_candidate;
            self.candidate_start = now;
            return AutoDecision {
                target_mode: raw_candidate,
                reason,
                changed: true,
            };
        }

        // 4. Smoothing / hysteresis logic
        if raw_candidate != self.candidate_mode {
            self.candidate_mode = raw_candidate;
            self.candidate_start = now;
        }

        let is_upgrade = Self::rank(raw_candidate) > Self::rank(self.current_applied);
        let required_duration = if is_explicit_process && is_upgrade {
            // Known game or active AI started -> immediate response
            Duration::from_millis(600)
        } else if is_upgrade {
            // General CPU/GPU metric spike -> require sustained 5 seconds of load
            Duration::from_secs(5)
        } else {
            // Downscale to quiet mode -> require sustained 25 seconds of quietness
            Duration::from_secs(cfg.downscale_delay_secs.max(20))
        };

        let changed = !self.applied
            || (raw_candidate != self.current_applied
                && now.duration_since(self.candidate_start) >= required_duration);
        let target_mode = if changed {
            raw_candidate
        } else {
            self.current_applied
        };
        let reason = if target_mode != raw_candidate {
            format!("Ожидание стабилизации до {raw_candidate}: {reason}")
        } else {
            reason
        };

        AutoDecision {
            target_mode,
            reason,
            changed,
        }
    }

    fn rank(mode: Mode) -> u8 {
        match mode {
            Mode::Chill => 1,
            Mode::Active => 2,
            Mode::Turbo => 3,
            Mode::Auto => 2,
        }
    }

    fn strongest_signal(
        process: Option<&(Mode, String)>,
        metrics: (Mode, String),
    ) -> (Mode, String, bool) {
        if let Some((mode, name)) = process
            && Self::rank(*mode) >= Self::rank(metrics.0)
        {
            return (*mode, format!("Обнаружен процесс: {name}"), true);
        }
        (metrics.0, metrics.1, false)
    }

    fn evaluate_metrics(hw: &HardwareState, cpu_usage: f32, cfg: &AutoConfig) -> (Mode, String) {
        let gpu_util = hw.gpu.as_ref().map(|g| g.util_gpu_percent).unwrap_or(0);
        let gpu_power = hw.gpu.as_ref().map(|g| g.power_draw_w).unwrap_or(0.0);

        // Turbo condition: High GPU power (>95W) AND high util (>75%), or heavy sustained CPU (>65%)
        if (gpu_util >= cfg.turbo_gpu_util && gpu_power >= 95.0)
            || cpu_usage >= cfg.turbo_cpu_util as f32
        {
            return (
                Mode::Turbo,
                format!(
                    "Тяжелая нагрузка: GPU {}% ({:.1}W), CPU {:.0}%",
                    gpu_util, gpu_power, cpu_usage
                ),
            );
        }

        // Active condition: Real 3D gaming / workload (GPU power >= 55W or CPU >= 30%)
        if (gpu_util > cfg.chill_gpu_util && gpu_power >= 55.0)
            || cpu_usage > cfg.chill_cpu_util as f32
        {
            return (
                Mode::Active,
                format!(
                    "Умеренная нагрузка: GPU {}% ({:.1}W), CPU {:.0}%",
                    gpu_util, gpu_power, cpu_usage
                ),
            );
        }

        // Chill condition: Desktop, live wallpaper (mpvpaper), YouTube, reading (GPU < 55W, CPU < 30%)
        (
            Mode::Chill,
            format!(
                "Простой / рабочий стол: GPU {:.1}W, CPU {:.0}%",
                gpu_power, cpu_usage
            ),
        )
    }

    fn scan_processes(&self) -> Option<(Mode, String)> {
        // Heavy AAA games that always demand Turbo
        const HEAVY_GAMES: &[&str] = &[
            "gamescope",
            "wine64-preloader",
            "proton",
            "cyberpunk2077",
            "witcher3",
            "starfield",
            "eldenring",
            "baldursgate3",
        ];

        // Specific AI execution engines (when actively computing)
        const AI_ACTIVE_RUNNERS: &[&str] =
            &["ollama_llama_server", "llama-cli", "vllm", "koboldcpp"];

        // Light/esports games
        const ACTIVE_GAMES: &[&str] = &[
            "cs2",
            "dota2",
            "osu!",
            "minecraft",
            "javaw",
            "retroarch",
            "ryujinx",
            "yuzu",
            "rpcs3",
            "pcsx2",
        ];

        let mut found_candidate: Option<(Mode, String)> = None;

        for process in self.sys.processes().values() {
            let name_lower = process.name().to_string_lossy().to_lowercase();
            let cpu = process.cpu_usage();

            // 1. Direct heavy games -> Immediate Turbo
            for kw in HEAVY_GAMES {
                if name_lower.contains(kw) {
                    return Some((Mode::Turbo, format!("Игра: {}", name_lower)));
                }
            }

            // 2. Active AI inference runners
            for kw in AI_ACTIVE_RUNNERS {
                if name_lower.contains(kw) && cpu > 10.0 {
                    return Some((Mode::Turbo, format!("ИИ-инференс: {}", kw)));
                }
            }

            // 3. Ollama / Python AI daemon: only Turbo if ACTUALLY generating (CPU > 20%)
            if (name_lower == "ollama" || name_lower.contains("python")) && cpu > 20.0 {
                let is_ai = name_lower == "ollama"
                    || process.cmd().iter().any(|arg| {
                        let a = arg.to_string_lossy().to_lowercase();
                        a.contains("torch")
                            || a.contains("diffusers")
                            || a.contains("ollama")
                            || a.contains("comfy")
                    });

                if is_ai {
                    return Some((
                        Mode::Turbo,
                        format!("ИИ-вычисления: {} (CPU: {:.0}%)", name_lower, cpu),
                    ));
                }
            }

            // 4. Compilers under active load
            if (name_lower == "rustc"
                || name_lower == "cargo"
                || name_lower == "clang++"
                || name_lower == "g++")
                && cpu > 30.0
            {
                return Some((
                    Mode::Turbo,
                    format!("Компиляция: {} (нагрузка {:.0}%)", name_lower, cpu),
                ));
            }

            // 5. Active games (only actual games, not IDEs/text editors)
            if found_candidate.is_none() {
                for kw in ACTIVE_GAMES {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_hardware() -> HardwareState {
        HardwareState {
            cpu: crate::hardware::cpu::CpuInfo {
                model: "synthetic CPU".into(),
                core_count: 2,
                thread_count: 4,
                current_governor: "powersave".into(),
                available_governors: vec!["powersave".into()],
                avg_freq_mhz: 1000.0,
                core_freqs_mhz: vec![1000.0; 4],
                temperature_c: None,
                scaling_driver: "fixture".into(),
                epp: None,
            },
            gpu: None,
            gpu_error: None,
            memory: crate::hardware::memory::MemoryInfo {
                total_mb: 4096,
                used_mb: 1024,
                available_mb: 3072,
                swap_total_mb: 0,
                swap_used_mb: 0,
            },
        }
    }

    #[test]
    fn configured_cpu_thresholds_drive_metric_decisions() {
        let state = idle_hardware();
        let cfg = AutoConfig {
            turbo_cpu_util: 42,
            chill_cpu_util: 10,
            ..AutoConfig::default()
        };
        for (usage, expected) in [
            (10.0, Mode::Chill),
            (11.0, Mode::Active),
            (41.0, Mode::Active),
            (42.0, Mode::Turbo),
        ] {
            assert_eq!(
                AutoEngine::evaluate_metrics(&state, usage, &cfg).0,
                expected
            );
        }
    }

    #[test]
    fn failed_gpu_telemetry_never_triggers_an_auto_application() {
        let mut state = idle_hardware();
        state.gpu_error = Some("synthetic query failure".into());
        let mut engine = AutoEngine::new(Mode::Turbo);
        let result = engine.evaluate(&state, &AutoConfig::default());
        assert!(!result.changed);
        assert_eq!(result.target_mode, Mode::Turbo);
        assert!(result.reason.contains("paused"));
    }

    #[test]
    fn recommendation_does_not_confirm_an_unapplied_profile() {
        let mut engine = AutoEngine::new(Mode::Active);
        let decision = engine.consider_candidate(
            Mode::Turbo,
            "load".into(),
            false,
            &AutoConfig::default(),
            Instant::now(),
        );
        assert!(decision.changed);
        assert_eq!(decision.target_mode, Mode::Turbo);
        assert_eq!(engine.current_mode(), Mode::Active);
    }

    #[test]
    fn an_unacknowledged_application_is_retried() {
        let mut engine = AutoEngine::new(Mode::Active);
        let now = Instant::now();
        let cfg = AutoConfig::default();
        engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, now);
        let retry = engine.consider_candidate(
            Mode::Chill,
            "idle".into(),
            false,
            &cfg,
            now + Duration::from_secs(2),
        );
        assert!(retry.changed, "A failed application must remain pending");
    }

    #[test]
    fn metric_upgrade_waits_five_seconds_and_failed_upgrade_stays_pending() {
        let mut engine = AutoEngine::new(Mode::Chill);
        let now = Instant::now();
        let cfg = AutoConfig::default();
        engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, now);
        engine.mark_applied(Mode::Chill);
        let begin = now + Duration::from_secs(1);
        assert!(
            !engine
                .consider_candidate(Mode::Turbo, "load".into(), false, &cfg, begin)
                .changed
        );
        assert!(
            !engine
                .consider_candidate(
                    Mode::Turbo,
                    "load".into(),
                    false,
                    &cfg,
                    begin + Duration::from_millis(4999)
                )
                .changed
        );
        assert!(
            engine
                .consider_candidate(
                    Mode::Turbo,
                    "load".into(),
                    false,
                    &cfg,
                    begin + Duration::from_secs(5)
                )
                .changed
        );
        assert!(
            engine
                .consider_candidate(
                    Mode::Turbo,
                    "load".into(),
                    false,
                    &cfg,
                    begin + Duration::from_secs(6)
                )
                .changed
        );
        engine.mark_applied(Mode::Turbo);
        assert!(
            !engine
                .consider_candidate(
                    Mode::Turbo,
                    "load".into(),
                    false,
                    &cfg,
                    begin + Duration::from_secs(7)
                )
                .changed
        );
    }

    #[test]
    fn explicit_upgrade_waits_600ms_and_downscale_is_delayed() {
        let mut engine = AutoEngine::new(Mode::Active);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        engine.consider_candidate(Mode::Active, "game".into(), true, &cfg, now);
        engine.mark_applied(Mode::Active);
        assert!(
            !engine
                .consider_candidate(Mode::Turbo, "game".into(), true, &cfg, now)
                .changed
        );
        assert!(
            !engine
                .consider_candidate(
                    Mode::Turbo,
                    "game".into(),
                    true,
                    &cfg,
                    now + Duration::from_millis(599)
                )
                .changed
        );
        assert!(
            engine
                .consider_candidate(
                    Mode::Turbo,
                    "game".into(),
                    true,
                    &cfg,
                    now + Duration::from_millis(600)
                )
                .changed
        );
        engine.mark_applied(Mode::Turbo);
        let idle = now + Duration::from_secs(1);
        engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, idle);
        assert!(
            !engine
                .consider_candidate(
                    Mode::Chill,
                    "idle".into(),
                    false,
                    &cfg,
                    idle + Duration::from_secs(19)
                )
                .changed
        );
        assert!(
            engine
                .consider_candidate(
                    Mode::Chill,
                    "idle".into(),
                    false,
                    &cfg,
                    idle + Duration::from_secs(20)
                )
                .changed
        );
    }

    #[test]
    fn fluctuating_candidates_restart_downscale_delay() {
        let mut engine = AutoEngine::new(Mode::Turbo);
        let cfg = AutoConfig {
            downscale_delay_secs: 30,
            ..AutoConfig::default()
        };
        let now = Instant::now();
        engine.consider_candidate(Mode::Turbo, "load".into(), false, &cfg, now);
        engine.mark_applied(Mode::Turbo);
        engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, now);
        engine.consider_candidate(
            Mode::Active,
            "work".into(),
            false,
            &cfg,
            now + Duration::from_secs(29),
        );
        let result = engine.consider_candidate(
            Mode::Chill,
            "idle".into(),
            false,
            &cfg,
            now + Duration::from_secs(30),
        );
        assert!(!result.changed);
        assert_eq!(result.target_mode, Mode::Turbo);
    }

    #[test]
    fn light_game_does_not_mask_turbo_metrics() {
        let process = (Mode::Active, "light-game".into());
        let (mode, reason, explicit) =
            AutoEngine::strongest_signal(Some(&process), (Mode::Turbo, "GPU load".into()));
        assert_eq!(mode, Mode::Turbo);
        assert_eq!(reason, "GPU load");
        assert!(!explicit);
    }
}
