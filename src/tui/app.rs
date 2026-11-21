use crate::auto::{AutoDecision, AutoEngine};
use crate::config::{Config, Mode};
use crate::hardware::{ApplyReport, HardwareController, HardwareState};
use crate::privilege::Privilege;
use std::path::PathBuf;
use std::time::Instant;

pub struct App {
    pub config: Config,
    pub config_path: PathBuf,
    pub controller: HardwareController,
    pub state: HardwareState,
    pub last_tick: Instant,
    pub is_root: bool,
    pub log_message: String,
    pub log_time: Option<Instant>,
    pub should_quit: bool,
    pub is_sudo_available: bool,
    pub auto_engine: AutoEngine,
    pub auto_effective_mode: Mode,
    pub auto_reason: String,
}

impl App {
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        let controller = HardwareController::new();
        let state = controller.read_state();
        let is_root = Privilege::is_root();
        let is_sudo_available = is_root || Privilege::can_sudo_without_password();
        let initial_mode = config.active_mode;
        let auto_engine = AutoEngine::new(initial_mode);

        let mut app = Self {
            config,
            config_path,
            controller,
            state,
            last_tick: Instant::now(),
            is_root,
            log_message: "Готов к работе. [1/2/3/4] для выбора режима.".into(),
            log_time: Some(Instant::now()),
            should_quit: false,
            is_sudo_available,
            auto_engine,
            auto_effective_mode: if initial_mode.is_concrete() { initial_mode } else { Mode::Active },
            auto_reason: "Инициализация...".into(),
        };

        if app.config.active_mode == Mode::Auto {
            app.tick_auto();
        }

        app
    }

    pub fn on_tick(&mut self) {
        self.state = self.controller.read_state();

        if self.config.active_mode == Mode::Auto {
            self.tick_auto();
        }
    }

    fn tick_auto(&mut self) {
        let decision: AutoDecision = self.auto_engine.evaluate(&self.state, &self.config.auto);
        self.auto_reason = decision.reason.clone();

        if decision.changed || self.auto_effective_mode != decision.target_mode {
            self.auto_effective_mode = decision.target_mode;
            self.apply_concrete_mode(decision.target_mode, true, &decision.reason);
        }
    }

    pub fn switch_mode(&mut self, mode: Mode) {
        if self.config.active_mode == mode && mode != Mode::Auto {
            self.set_log(format!("Режим {} уже активен", mode));
            return;
        }

        self.config.active_mode = mode;
        let _ = self.config.save_to(&self.config_path);

        if mode == Mode::Auto {
            self.set_log("🤖 Включен Умный Авто-режим! Анализирую процессы...".into());
            self.tick_auto();
        } else {
            self.apply_concrete_mode(mode, false, "");
        }
    }

    fn apply_concrete_mode(&mut self, mode: Mode, is_auto: bool, reason: &str) {
        let profile = self.config.get_profile(mode).clone();

        if !self.is_root {
            if self.is_sudo_available {
                let mode_str = match mode {
                    Mode::Chill => "chill",
                    Mode::Active => "active",
                    Mode::Turbo => "turbo",
                    Mode::Auto => "active",
                };
                match Privilege::run_with_sudo(&["--apply-internal", mode_str]) {
                    Ok(_) => {
                        let prefix = if is_auto { "🤖 AUTO -> " } else { "" };
                        let extra = if !reason.is_empty() { format!(" ({})", reason) } else { String::new() };
                        self.set_log(format!("{}{} Активирован режим {}{}", prefix, mode.icon(), mode, extra));
                        self.state = self.controller.read_state();
                    }
                    Err(e) => {
                        self.set_log(format!("Ошибка применения через sudo: {}", e));
                    }
                }
            } else {
                self.set_log("Требуются права root! Запустите: sudo zenflow или нажмите [S]".into());
            }
        } else {
            let report: ApplyReport = HardwareController::apply_profile(&profile);
            let prefix = if is_auto { "🤖 AUTO -> " } else { "" };
            let extra = if !reason.is_empty() { format!(" [{}]", reason) } else { String::new() };

            let mut msgs = Vec::new();
            if let Ok(s) = report.cpu_status {
                msgs.push(format!("CPU: {}", s));
            }
            if let Ok(s) = report.gpu_status {
                msgs.push(format!("GPU: {}", s));
            }

            self.set_log(format!("{}{} Режим {}{} : {}", prefix, mode.icon(), mode, extra, msgs.join(" | ")));
            self.state = self.controller.read_state();
        }
    }

    pub fn set_log(&mut self, msg: String) {
        self.log_message = msg;
        self.log_time = Some(Instant::now());
    }
}
