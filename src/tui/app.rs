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
}

impl App {
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        let controller = HardwareController::new();
        let state = controller.read_state();
        let is_root = Privilege::is_root();
        let is_sudo_available = is_root || Privilege::can_sudo_without_password();

        Self {
            config,
            config_path,
            controller,
            state,
            last_tick: Instant::now(),
            is_root,
            log_message: "Готов к работе. Нажмите [1], [2] или [3] для смены режима.".into(),
            log_time: Some(Instant::now()),
            should_quit: false,
            is_sudo_available,
        }
    }

    pub fn on_tick(&mut self) {
        self.state = self.controller.read_state();
    }

    pub fn switch_mode(&mut self, mode: Mode) {
        if self.config.active_mode == mode {
            self.set_log(format!("Режим {} уже активен", mode));
            return;
        }

        let profile = self.config.get_profile(mode).clone();

        if !self.is_root {
            // Need sudo privileges to apply sysfs / nvidia-smi changes
            if self.is_sudo_available {
                // We can run sudo non-interactively
                let mode_str = match mode {
                    Mode::Chill => "chill",
                    Mode::Active => "active",
                    Mode::Turbo => "turbo",
                };
                match Privilege::run_with_sudo(&["--apply-internal", mode_str]) {
                    Ok(_) => {
                        self.config.active_mode = mode;
                        let _ = self.config.save_to(&self.config_path);
                        self.set_log(format!("{} Активирован режим {} (через sudo)", mode.icon(), mode));
                        self.on_tick();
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
            self.config.active_mode = mode;
            let _ = self.config.save_to(&self.config_path);

            let mut msgs = Vec::new();
            if let Ok(s) = report.cpu_status {
                msgs.push(format!("CPU: {}", s));
            }
            if let Ok(s) = report.gpu_status {
                msgs.push(format!("GPU: {}", s));
            }
            if let Ok(s) = report.memory_status {
                msgs.push(s);
            }

            self.set_log(format!("{} Режим {} включен: {}", mode.icon(), mode, msgs.join(" | ")));
            self.on_tick();
        }
    }

    pub fn set_log(&mut self, msg: String) {
        self.log_message = msg;
        self.log_time = Some(Instant::now());
    }
}
