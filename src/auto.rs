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
    last_cpu_refresh: Instant,
    cpu_usage: Option<f32>,
    core_pressure: f32,
    turbo_available: bool,
    explicit_start: Option<Instant>,
    downscale_start: Option<Instant>,
    downscale_peak: Mode,
    initialized: bool,
    applied: bool,
    thermal_limited: bool,
    thermal_sensors: (bool, bool),
}

impl AutoEngine {
    pub fn new(initial_mode: Mode) -> Self {
        let mut sys = System::new().expect("Не удалось инициализировать sysinfo");
        sys.refresh_cpu_all();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        Self {
            sys,
            current_applied: if initial_mode.is_concrete() && initial_mode != Mode::Turbo {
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
            last_cpu_refresh: Instant::now(),
            cpu_usage: None,
            core_pressure: 0.0,
            turbo_available: false,
            explicit_start: None,
            downscale_start: None,
            downscale_peak: Mode::Chill,
            initialized: false,
            applied: false,
            thermal_limited: false,
            thermal_sensors: (false, false),
        }
    }

    /// Turbo requires current hardware/profile calibration evidence from the owner.
    pub fn set_turbo_available(&mut self, available: bool) {
        if self.turbo_available != available {
            self.turbo_available = available;
            if !available {
                self.current_applied = self.eligible_mode(self.current_applied);
                self.candidate_mode = self.eligible_mode(self.candidate_mode);
                self.downscale_peak = self.eligible_mode(self.downscale_peak);
                self.applied = false;
            }
            self.candidate_start = Instant::now();
            self.explicit_start = None;
            self.downscale_start = None;
        }
    }

    fn eligible_mode(&self, mode: Mode) -> Mode {
        if mode == Mode::Turbo && !self.turbo_available {
            Mode::Active
        } else {
            mode
        }
    }

    pub fn current_mode(&self) -> Mode {
        self.current_applied
    }

    pub fn cpu_usage(&self) -> Option<f32> {
        self.cpu_usage
    }

    /// One-shot callers need two spaced CPU/process samples, not lifetime averages.
    pub fn warm_up(&self) {
        let remaining = (sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + Duration::from_millis(1))
            .saturating_sub(self.last_cpu_refresh.elapsed());
        if !remaining.is_zero() {
            std::thread::sleep(remaining);
        }
    }

    /// Advance monitor-only history without claiming a hardware application.
    /// Hardware owners use evaluate + mark_applied only after a successful write.
    pub fn recommend(&mut self, hw: &HardwareState, cfg: &AutoConfig) -> AutoDecision {
        let decision = self.evaluate(hw, cfg);
        if decision.changed {
            self.current_applied = decision.target_mode;
            self.applied = true;
            self.downscale_start = None;
        }
        decision
    }

    /// Only the application owner can acknowledge a successful hardware change.
    pub fn mark_applied(&mut self, mode: Mode) {
        if mode.is_concrete() {
            self.current_applied = self.eligible_mode(mode);
            self.applied = true;
            self.downscale_start = None;
        }
    }

    pub fn evaluate(&mut self, hw: &HardwareState, cfg: &AutoConfig) -> AutoDecision {
        // Thermal downshifts take priority over process shortcuts, CPU warmup and delays.
        // These conservative policy thresholds are not hardware damage limits.
        let cpu_temp = hw.cpu.temperature_c.filter(|t| t.is_finite());
        let gpu_temp = hw
            .gpu
            .as_ref()
            .map(|g| g.temperature_c)
            .filter(|t| t.is_finite());
        let hot = cpu_temp.is_some_and(|t| t >= 85.0) || gpu_temp.is_some_and(|t| t >= 75.0);
        let critical = cpu_temp.is_some_and(|t| t >= 95.0) || gpu_temp.is_some_and(|t| t >= 83.0);
        if hot {
            self.thermal_limited = true;
            self.thermal_sensors.0 |= cpu_temp.is_some_and(|t| t >= 85.0);
            self.thermal_sensors.1 |= gpu_temp.is_some_and(|t| t >= 75.0);
        }
        if self.thermal_limited {
            let cool = cpu_temp.is_none_or(|t| t <= 78.0)
                && gpu_temp.is_none_or(|t| t <= 68.0)
                && (!self.thermal_sensors.0 || cpu_temp.is_some())
                && (!self.thermal_sensors.1 || gpu_temp.is_some())
                && hw.gpu_error.is_none();
            if cool {
                self.thermal_limited = false;
                self.thermal_sensors = (false, false);
                self.candidate_mode = self.current_applied;
                self.candidate_start = Instant::now();
                self.explicit_start = None;
                self.cached_process_match = None;
                self.last_process_refresh = Instant::now()
                    .checked_sub(Duration::from_secs(10))
                    .unwrap_or_else(Instant::now);
            } else {
                let target = if critical || self.current_applied == Mode::Chill {
                    Mode::Chill
                } else {
                    Mode::Active
                };
                self.candidate_mode = target;
                self.candidate_start = Instant::now();
                self.explicit_start = None;
                self.downscale_start = None;
                return AutoDecision {
                    target_mode: target,
                    reason: format!(
                        "Температурное ограничение: CPU {cpu_temp:?}°C, GPU {gpu_temp:?}°C; ожидание охлаждения"
                    ),
                    changed: !self.applied || target != self.current_applied,
                };
            }
        }
        if self.last_cpu_refresh.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            let elapsed = self.last_cpu_refresh.elapsed();
            self.sys.refresh_cpu_all();
            self.last_cpu_refresh = Instant::now();
            let peak = self
                .sys
                .cpus()
                .iter()
                .map(|cpu| cpu.usage())
                .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
                .fold(0.0_f32, f32::max);
            self.update_core_pressure(peak, elapsed);
            let cpu = self.sys.global_cpu_usage();
            self.cpu_usage = (cpu.is_finite() && (0.0..=100.0).contains(&cpu)).then_some(cpu);
        }
        if let Some(error) = &hw.gpu_error {
            self.candidate_mode = self.current_applied;
            self.candidate_start = Instant::now();
            self.explicit_start = None;
            self.downscale_start = None;
            self.cached_process_match = None;
            self.core_pressure = 0.0;
            self.last_process_refresh = Instant::now()
                .checked_sub(Duration::from_secs(10))
                .unwrap_or_else(Instant::now);
            return AutoDecision {
                target_mode: self.current_applied,
                reason: format!("Auto paused: GPU telemetry unavailable ({error})"),
                changed: false,
            };
        }
        let Some(cpu_usage) = self.cpu_usage else {
            return AutoDecision {
                target_mode: self.current_applied,
                reason: "Прогрев датчиков CPU: ожидается второй замер".into(),
                changed: false,
            };
        };

        // 1. Refresh processes every 2 seconds
        if self.last_process_refresh.elapsed() >= Duration::from_millis(2000) || !self.initialized {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            self.cached_process_match = self.scan_processes();
            self.last_process_refresh = Instant::now();
        }

        // 2. Determine raw candidate mode
        let metrics = Self::evaluate_metrics(hw, cpu_usage.max(self.core_pressure), cfg);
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
        let eligible = self.eligible_mode(raw_candidate);
        let reason = if eligible != raw_candidate {
            format!("Turbo недоступен без подтвержденной калибровки; {reason}")
        } else {
            reason
        };
        let raw_candidate = eligible;
        // 3. First run initialization
        if !self.initialized {
            self.initialized = true;
            self.candidate_mode = raw_candidate;
            self.candidate_start = now;
            self.explicit_start = is_explicit_process.then_some(now);
            return AutoDecision {
                // A first metric sample cannot establish sustained Turbo demand.
                target_mode: if raw_candidate == Mode::Turbo {
                    Mode::Active
                } else {
                    raw_candidate
                },
                reason,
                changed: true,
            };
        }

        // 4. Smoothing / hysteresis logic
        if raw_candidate != self.candidate_mode {
            self.candidate_mode = raw_candidate;
            self.candidate_start = now;
            self.explicit_start = None;
        }
        if !is_explicit_process {
            self.explicit_start = None;
        } else if self.explicit_start.is_none() {
            self.explicit_start = Some(now);
        }

        let is_upgrade = Self::rank(raw_candidate) > Self::rank(self.current_applied);
        let is_downscale = Self::rank(raw_candidate) < Self::rank(self.current_applied);
        if is_downscale {
            if self.downscale_start.is_none() {
                self.downscale_start = Some(now);
                self.downscale_peak = raw_candidate;
            } else if Self::rank(raw_candidate) > Self::rank(self.downscale_peak) {
                self.downscale_peak = raw_candidate;
            }
        } else {
            self.downscale_start = None;
        }
        let required_duration = if is_upgrade {
            // General CPU/GPU metric spike -> require sustained 5 seconds of load
            Duration::from_secs(5)
        } else {
            // Downscale only after a sustained quiet interval.
            Duration::from_secs(cfg.downscale_delay_secs.max(20))
        };
        // Keep continuous target evidence across source changes, while the fast
        // process path requires its own uninterrupted 600ms of evidence.
        let process_ready = is_upgrade
            && self
                .explicit_start
                .is_some_and(|start| now.duration_since(start) >= Duration::from_millis(600));
        let downscale_ready = self.downscale_start.is_some_and(|start| {
            now.duration_since(start) >= Duration::from_secs(cfg.downscale_delay_secs.max(20))
        });

        let changed = !self.applied
            || (raw_candidate != self.current_applied
                && (process_ready
                    || downscale_ready
                    || (is_upgrade
                        && now.duration_since(self.candidate_start) >= required_duration)));
        let target_mode = if changed && self.applied && is_downscale {
            self.downscale_peak
        } else if changed {
            if raw_candidate == Mode::Turbo
                && !self.applied
                && !process_ready
                && now.duration_since(self.candidate_start) < Duration::from_secs(5)
            {
                Mode::Active
            } else {
                raw_candidate
            }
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

    /// Track the busiest logical CPU so single-thread work is not diluted by
    /// idle cores. Fast attack and slower release retain short workload gaps.
    fn update_core_pressure(&mut self, peak: f32, elapsed: Duration) {
        if !peak.is_finite() || !(0.0..=100.0).contains(&peak) {
            self.core_pressure = 0.0;
            return;
        }
        if elapsed > Duration::from_secs(10) {
            self.core_pressure = 0.0;
            self.candidate_start = Instant::now();
            self.explicit_start = None;
            self.downscale_start = None;
        }
        let tau = if peak > self.core_pressure { 1.5 } else { 6.0 };
        let alpha = 1.0 - (-elapsed.as_secs_f32().min(2.0) / tau).exp();
        self.core_pressure += alpha * (peak - self.core_pressure);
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
            if *mode == Mode::Turbo && metrics.0 == Mode::Chill {
                return (
                    Mode::Active,
                    format!("Процесс {name}: ожидание измеримой нагрузки"),
                    true,
                );
            }
            return (*mode, format!("Обнаружен процесс: {name}"), true);
        }
        (metrics.0, metrics.1, false)
    }

    fn evaluate_metrics(hw: &HardwareState, cpu_usage: f32, cfg: &AutoConfig) -> (Mode, String) {
        let gpu_util = hw.gpu.as_ref().map(|g| g.util_gpu_percent).unwrap_or(0);
        let gpu_power = hw.gpu.as_ref().map(|g| g.power_draw_w).unwrap_or(0.0);
        // A capped GPU may be saturated at low wattage. Requiring high power here
        // traps Auto in the very profile that prevents the GPU from drawing more.
        if (hw.gpu.is_some() && gpu_util >= cfg.turbo_gpu_util)
            || cpu_usage >= cfg.turbo_cpu_util as f32
        {
            return (
                Mode::Turbo,
                format!(
                    "Тяжелая нагрузка: GPU {}% ({:.1}W), CPU/ядро {:.0}%",
                    gpu_util, gpu_power, cpu_usage
                ),
            );
        }

        if gpu_util > cfg.chill_gpu_util || cpu_usage > cfg.chill_cpu_util as f32 {
            return (
                Mode::Active,
                format!(
                    "Умеренная нагрузка: GPU {}% ({:.1}W), CPU/ядро {:.0}%",
                    gpu_util, gpu_power, cpu_usage
                ),
            );
        }

        (
            Mode::Chill,
            format!(
                "Простой / рабочий стол: GPU {:.1}W, CPU/ядро {:.0}%",
                gpu_power, cpu_usage
            ),
        )
    }

    fn scan_processes(&self) -> Option<(Mode, String)> {
        let mut found_candidate: Option<(Mode, String)> = None;
        for process in self.sys.processes().values() {
            let args: Vec<String> = process
                .cmd()
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            if let Some(signal) = Self::classify_process(
                &process.name().to_string_lossy(),
                &args,
                process.cpu_usage(),
            ) {
                if signal.0 == Mode::Turbo {
                    return Some(signal);
                }
                found_candidate = Some(signal);
            }
        }
        found_candidate
    }

    fn classify_process(name: &str, args: &[String], cpu: f32) -> Option<(Mode, String)> {
        if !cpu.is_finite() || cpu < 2.0 {
            return None;
        }
        let normalize = |value: &str| {
            let value = value
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(value)
                .to_ascii_lowercase();
            value.strip_suffix(".exe").unwrap_or(&value).to_string()
        };
        let name = normalize(name);
        let executable = args
            .first()
            .map(|s| normalize(s))
            .unwrap_or_else(|| name.clone());
        let matches =
            |names: &[&str]| names.contains(&name.as_str()) || names.contains(&executable.as_str());
        let heavy_game = cpu >= 10.0
            && matches(&[
                "cyberpunk2077",
                "witcher3",
                "starfield",
                "eldenring",
                "baldursgate3",
                "bg3",
                "bg3_dx11",
            ]);
        let ai_workload = cpu >= 20.0
            && (matches(&[
                "ollama",
                "ollama_llama_server",
                "llama-server",
                "llama-cli",
                "vllm",
                "koboldcpp",
            ]) || (name.starts_with("python")
                && args.iter().any(|arg| {
                    let arg = arg.to_ascii_lowercase().replace('\\', "/");
                    matches!(arg.as_str(), "vllm" | "torch.distributed.run" | "diffusers")
                        || arg.starts_with("vllm.")
                        || arg.contains("/comfyui/")
                })));
        let compilation = cpu >= 30.0
            && matches(&[
                "rustc", "cargo", "clang", "clang++", "gcc", "g++", "cc1", "cc1plus",
            ]);
        let mode = if heavy_game || ai_workload || compilation {
            Mode::Turbo
        } else if matches(&[
            "cs2",
            "dota2",
            "osu!",
            "osu",
            "minecraft",
            "retroarch",
            "ryujinx",
            "yuzu",
            "rpcs3",
            "pcsx2",
            "cyberpunk2077",
            "witcher3",
            "starfield",
            "eldenring",
            "baldursgate3",
            "bg3",
            "bg3_dx11",
        ]) || (matches(&["java", "javaw"])
            && args
                .iter()
                .any(|arg| arg.starts_with("net.minecraft.") || arg.starts_with("-Dminecraft.")))
        {
            Mode::Active
        } else {
            return None;
        };
        Some((mode, format!("{executable} (CPU {:.0}% одного ядра)", cpu)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncalibrated_turbo_is_clamped_at_every_entry_point() {
        let mut engine = AutoEngine::new(Mode::Turbo);
        assert_eq!(engine.current_mode(), Mode::Active);
        engine.mark_applied(Mode::Turbo);
        assert_eq!(engine.current_mode(), Mode::Active);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        for seconds in [0, 6, 60] {
            let decision = engine.consider_candidate(
                Mode::Turbo,
                "heavy".into(),
                true,
                &cfg,
                now + Duration::from_secs(seconds),
            );
            assert_eq!(decision.target_mode, Mode::Active);
            assert!(decision.reason.contains("калибровки"));
        }
        engine.set_turbo_available(true);
        engine.mark_applied(Mode::Turbo);
        engine.set_turbo_available(false);
        assert_eq!(engine.current_mode(), Mode::Active);
        assert!(
            engine
                .consider_candidate(Mode::Turbo, "load".into(), true, &cfg, Instant::now())
                .changed
        );
    }

    #[test]
    fn first_turbo_sample_and_unacknowledged_retry_need_sustained_evidence() {
        let mut engine = calibrated_engine(Mode::Active);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        for millis in [0, 200, 4999] {
            let decision = engine.consider_candidate(
                Mode::Turbo,
                "spike".into(),
                false,
                &cfg,
                now + Duration::from_millis(millis),
            );
            assert_eq!(decision.target_mode, Mode::Active);
        }
        assert_eq!(
            engine
                .consider_candidate(
                    Mode::Turbo,
                    "sustained".into(),
                    false,
                    &cfg,
                    now + Duration::from_secs(5)
                )
                .target_mode,
            Mode::Turbo
        );
    }

    #[test]
    fn sustained_single_core_pressure_escapes_low_global_average_and_decays() {
        let mut engine = calibrated_engine(Mode::Chill);
        let cfg = AutoConfig::default();
        let state = idle_hardware();
        engine.update_core_pressure(100.0, Duration::from_millis(200));
        assert!(
            engine.core_pressure < cfg.turbo_cpu_util as f32,
            "one spike cannot imply Turbo"
        );
        for _ in 0..5 {
            engine.update_core_pressure(100.0, Duration::from_secs(1));
        }
        assert_eq!(
            AutoEngine::evaluate_metrics(&state, 6.25_f32.max(engine.core_pressure), &cfg).0,
            Mode::Turbo
        );
        engine.update_core_pressure(0.0, Duration::from_secs(1));
        assert!(
            engine.core_pressure > cfg.turbo_cpu_util as f32,
            "brief workload gap retains demand"
        );
        for _ in 0..30 {
            engine.update_core_pressure(0.0, Duration::from_secs(1));
        }
        assert_eq!(
            AutoEngine::evaluate_metrics(&state, engine.core_pressure, &cfg).0,
            Mode::Chill
        );
    }

    #[test]
    fn missing_telemetry_discards_core_pressure_and_thermal_override_is_immediate() {
        let mut engine = calibrated_engine(Mode::Turbo);
        engine.mark_applied(Mode::Turbo);
        engine.core_pressure = 100.0;
        let mut state = idle_hardware();
        state.gpu_error = Some("missing".into());
        engine.evaluate(&state, &AutoConfig::default());
        assert_eq!(engine.core_pressure, 0.0);
        state.cpu.temperature_c = Some(96.0);
        assert_eq!(
            engine.evaluate(&state, &AutoConfig::default()).target_mode,
            Mode::Chill
        );
    }

    fn calibrated_engine(mode: Mode) -> AutoEngine {
        let mut engine = AutoEngine::new(mode);
        engine.set_turbo_available(true);
        engine.current_applied = mode;
        engine
    }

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
            intel: None,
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
    fn returning_load_cancels_downscale_and_success_starts_a_fresh_interval() {
        let mut engine = calibrated_engine(Mode::Turbo);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        engine.consider_candidate(Mode::Turbo, "initial".into(), false, &cfg, now);
        engine.mark_applied(Mode::Turbo);
        let delay = cfg.downscale_delay_secs.max(20);
        for (seconds, mode) in [
            (1, Mode::Active),
            (delay, Mode::Turbo),
            (delay + 1, Mode::Chill),
        ] {
            assert!(
                !engine
                    .consider_candidate(
                        mode,
                        "load".into(),
                        false,
                        &cfg,
                        now + Duration::from_secs(seconds)
                    )
                    .changed
            );
        }
        let later = now + Duration::from_secs(2 * delay + 1);
        let decision = engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, later);
        assert!(decision.changed);
        assert_eq!(decision.target_mode, Mode::Chill);
        engine.mark_applied(Mode::Chill);
        assert!(engine.downscale_start.is_none());
    }

    #[test]
    fn downscale_survives_alternating_lower_load_levels() {
        let mut engine = calibrated_engine(Mode::Turbo);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        engine.consider_candidate(Mode::Turbo, "initial".into(), false, &cfg, now);
        engine.mark_applied(Mode::Turbo);
        let mut decision = None;
        for seconds in 1..=cfg.downscale_delay_secs.max(20) + 1 {
            let mode = if seconds % 2 == 0 {
                Mode::Chill
            } else {
                Mode::Active
            };
            decision = Some(engine.consider_candidate(
                mode,
                "lower demand".into(),
                false,
                &cfg,
                now + Duration::from_secs(seconds),
            ));
        }
        let decision = decision.unwrap();
        assert!(
            decision.changed,
            "continuous lower demand must eventually leave Turbo"
        );
        assert_eq!(
            decision.target_mode,
            Mode::Active,
            "use the highest demand during the quiet interval"
        );
    }

    #[test]
    fn stable_target_survives_alternating_metric_and_process_signals() {
        let cfg = AutoConfig::default();
        for (initial, target, duration) in [
            (Mode::Chill, Mode::Turbo, 6),
            (
                Mode::Turbo,
                Mode::Active,
                cfg.downscale_delay_secs.max(20) + 2,
            ),
        ] {
            let mut engine = calibrated_engine(initial);
            let start = Instant::now();
            engine.consider_candidate(initial, "initial".into(), false, &cfg, start);
            engine.mark_applied(initial);
            let mut last = None;
            for seconds in (0..=duration).step_by(2) {
                last = Some(engine.consider_candidate(
                    target,
                    "continuous demand".into(),
                    seconds % 4 == 2,
                    &cfg,
                    start + Duration::from_secs(seconds),
                ));
            }
            assert!(
                last.unwrap().changed,
                "stable {target} must not restart its timer when the source changes"
            );
        }
    }

    #[test]
    fn process_shortcut_requires_its_own_continuous_evidence() {
        let mut engine = calibrated_engine(Mode::Chill);
        let cfg = AutoConfig::default();
        let now = Instant::now();
        engine.consider_candidate(Mode::Chill, "initial".into(), false, &cfg, now);
        engine.mark_applied(Mode::Chill);
        engine.consider_candidate(Mode::Turbo, "metrics".into(), false, &cfg, now);
        let first_process = engine.consider_candidate(
            Mode::Turbo,
            "new process".into(),
            true,
            &cfg,
            now + Duration::from_secs(2),
        );
        assert!(
            !first_process.changed,
            "metric history cannot be reused for the 600ms process shortcut"
        );
        let sustained = engine.consider_candidate(
            Mode::Turbo,
            "process".into(),
            true,
            &cfg,
            now + Duration::from_millis(2600),
        );
        assert!(sustained.changed);
    }

    #[test]
    fn thermal_limit_overrides_heavy_process_and_recovers_only_after_cooling() {
        let mut engine = calibrated_engine(Mode::Turbo);
        engine.mark_applied(Mode::Turbo);
        let mut state = idle_hardware();
        state.cpu.temperature_c = Some(86.0);
        let decision = engine.evaluate(&state, &AutoConfig::default());
        assert_eq!(decision.target_mode, Mode::Active);
        assert!(
            decision.changed,
            "thermal downshift must bypass normal delays and CPU warmup"
        );
        engine.mark_applied(Mode::Active);
        state.cpu.temperature_c = None;
        assert!(
            engine
                .evaluate(&state, &AutoConfig::default())
                .reason
                .contains("Температур"),
            "a disappearing hot sensor cannot prove cooling"
        );
        state.cpu.temperature_c = Some(82.0);
        assert_eq!(
            engine.evaluate(&state, &AutoConfig::default()).target_mode,
            Mode::Active
        );
        state.cpu.temperature_c = Some(96.0);
        assert_eq!(
            engine.evaluate(&state, &AutoConfig::default()).target_mode,
            Mode::Chill
        );
        state.cpu.temperature_c = Some(77.0);
        assert!(
            !engine
                .evaluate(&state, &AutoConfig::default())
                .reason
                .contains("Температур")
        );
    }

    #[test]
    fn a_process_name_alone_does_not_enable_overclocking_at_idle() {
        let process = Some((Mode::Turbo, "compiler".to_string()));
        let signal = AutoEngine::strongest_signal(process.as_ref(), (Mode::Chill, "idle".into()));
        assert_eq!(signal.0, Mode::Active);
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
    fn busy_gpu_does_not_need_high_wattage_to_escape_chill() {
        let mut state = idle_hardware();
        state.gpu = Some(crate::hardware::gpu::GpuInfo {
            name: "fixture GPU".into(),
            temperature_c: 40.0,
            fan_speed_percent: None,
            power_draw_w: 20.0,
            power_limit_w: 145.0,
            power_min_limit_w: 10.0,
            power_max_limit_w: 145.0,
            util_gpu_percent: 90,
            util_mem_percent: 20,
            memory_used_mb: 100,
            memory_total_mb: 8000,
            clock_graphics_mhz: 500,
            clock_memory_mhz: 1000,
            persistence_mode: Some(false),
            core_offset_mhz: None,
        });
        let cfg = AutoConfig::default();
        assert_eq!(
            AutoEngine::evaluate_metrics(&state, 0.0, &cfg).0,
            Mode::Turbo
        );
        state.gpu.as_mut().unwrap().util_gpu_percent = 30;
        assert_eq!(
            AutoEngine::evaluate_metrics(&state, 0.0, &cfg).0,
            Mode::Active
        );
        state.gpu.as_mut().unwrap().power_limit_w = 0.0;
        assert_eq!(
            AutoEngine::evaluate_metrics(&state, 0.0, &cfg).0,
            Mode::Active
        );
    }

    #[test]
    fn unsampled_cpu_cannot_trigger_the_first_application() {
        let mut engine = calibrated_engine(Mode::Active);
        let decision = engine.evaluate(&idle_hardware(), &AutoConfig::default());
        assert!(!decision.changed, "CPU deltas need two spaced samples");
        assert_eq!(decision.target_mode, Mode::Active);
    }

    #[test]
    fn missing_gpu_samples_interrupt_sustained_load() {
        let mut engine = calibrated_engine(Mode::Chill);
        let cfg = AutoConfig::default();
        let begin = Instant::now();
        engine.consider_candidate(Mode::Chill, "idle".into(), false, &cfg, begin);
        engine.mark_applied(Mode::Chill);
        engine.consider_candidate(Mode::Turbo, "load".into(), false, &cfg, begin);
        let mut state = idle_hardware();
        state.gpu_error = Some("sensor disconnected".into());
        engine.evaluate(&state, &cfg);
        let recovered = engine.consider_candidate(
            Mode::Turbo,
            "recovered".into(),
            false,
            &cfg,
            begin + Duration::from_secs(6),
        );
        assert!(
            !recovered.changed,
            "Unknown intervals are not sustained load"
        );
    }

    #[test]
    fn failed_gpu_telemetry_never_triggers_an_auto_application() {
        let mut state = idle_hardware();
        state.gpu_error = Some("synthetic query failure".into());
        let mut engine = calibrated_engine(Mode::Turbo);
        let result = engine.evaluate(&state, &AutoConfig::default());
        assert!(!result.changed);
        assert_eq!(result.target_mode, Mode::Turbo);
        assert!(result.reason.contains("paused"));
    }

    #[test]
    fn recommendation_does_not_confirm_an_unapplied_profile() {
        let mut engine = calibrated_engine(Mode::Active);
        let decision = engine.consider_candidate(
            Mode::Turbo,
            "load".into(),
            false,
            &AutoConfig::default(),
            Instant::now(),
        );
        assert!(decision.changed);
        assert_eq!(decision.target_mode, Mode::Active);
        assert_eq!(engine.current_mode(), Mode::Active);
    }

    #[test]
    fn an_unacknowledged_application_is_retried() {
        let mut engine = calibrated_engine(Mode::Active);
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
        let mut engine = calibrated_engine(Mode::Chill);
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
        let mut engine = calibrated_engine(Mode::Active);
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
    fn fluctuating_lower_candidates_downscale_to_the_highest_recent_demand() {
        let mut engine = calibrated_engine(Mode::Turbo);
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
        assert!(result.changed);
        assert_eq!(result.target_mode, Mode::Active);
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

    #[test]
    fn only_active_workloads_count_as_process_signals() {
        for (name, args, cpu, expected) in [
            ("gamescope", vec!["gamescope", "--", "cs2"], 50.0, None),
            ("wine64-preloader", vec![], 50.0, None),
            ("proton", vec![], 99.0, None),
            ("not-cs2-helper", vec![], 50.0, None),
            ("javaw", vec!["javaw", "editor.jar"], 40.0, None),
            ("ollama", vec![], 0.0, None),
            ("cyberpunk2077", vec![], 0.0, None),
            ("cs2", vec![], 2.0, Some(Mode::Active)),
            (
                "Cyberpunk2077.ex",
                vec!["C:\\Games\\Cyberpunk2077.exe"],
                30.0,
                Some(Mode::Turbo),
            ),
            ("rustc", vec![], 90.0, Some(Mode::Turbo)),
            ("rustc", vec![], 0.1, None),
            (
                "python3",
                vec!["python3", "-m", "vllm.entrypoints.openai.api_server"],
                80.0,
                Some(Mode::Turbo),
            ),
            ("python3", vec!["python3", "my-torch-notes.py"], 80.0, None),
        ] {
            let args: Vec<_> = args.into_iter().map(String::from).collect();
            assert_eq!(
                AutoEngine::classify_process(name, &args, cpu).map(|s| s.0),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn monitor_recommendation_keeps_history_between_polls() {
        // This exercises recommendation history, not host sampling. Keep the
        // caches valid even if the parallel suite deschedules this thread.
        let now = Instant::now();
        let refresh_after = now + Duration::from_secs(3600);
        let mut engine = AutoEngine {
            sys: System::new().unwrap(),
            current_applied: Mode::Active,
            candidate_mode: Mode::Active,
            candidate_start: now,
            last_process_refresh: refresh_after,
            cached_process_match: None,
            last_cpu_refresh: refresh_after,
            cpu_usage: Some(0.0),
            core_pressure: 0.0,
            turbo_available: true,
            explicit_start: None,
            downscale_start: None,
            downscale_peak: Mode::Chill,
            initialized: true,
            applied: false,
            thermal_limited: false,
            thermal_sensors: (false, false),
        };
        let cfg = AutoConfig::default();
        let first = engine.recommend(&idle_hardware(), &cfg);
        assert_eq!(first.target_mode, Mode::Chill);
        assert!(first.changed);
        assert_eq!(engine.current_mode(), Mode::Chill);
        let second = engine.recommend(&idle_hardware(), &cfg);
        assert_eq!(second.target_mode, Mode::Chill);
        assert!(!second.changed);
        assert_eq!(engine.last_cpu_refresh, refresh_after);
        assert_eq!(engine.last_process_refresh, refresh_after);
        assert!(engine.sys.cpus().is_empty());
        assert!(engine.sys.processes().is_empty());
        let now = Instant::now();
        let spike = engine.consider_candidate(Mode::Turbo, "short spike".into(), false, &cfg, now);
        assert!(!spike.changed);
        assert_eq!(spike.target_mode, Mode::Chill);
        let quiet = engine.consider_candidate(
            Mode::Chill,
            "idle".into(),
            false,
            &cfg,
            now + Duration::from_secs(1),
        );
        assert!(!quiet.changed);
    }
}
