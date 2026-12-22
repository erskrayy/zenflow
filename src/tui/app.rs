use crate::auto::{AutoDecision, AutoEngine};
use crate::config::{ApplicationLock, Config, Mode};
use crate::hardware::{ApplyReport, HardwareController, HardwareState};
use crate::privilege::Privilege;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TurboAction {
    Apply,
    Calibrate,
    Locked,
}

pub struct App {
    pub config: Config,
    pub config_path: PathBuf,
    pub controller: HardwareController,
    pub state: HardwareState,
    pub last_tick: Instant,
    pub is_root: bool,
    pub update: Option<String>,
    pub log_message: String,
    pub log_time: Option<Instant>,
    pub should_quit: bool,
    pub auto_engine: AutoEngine,
    pub auto_effective_mode: Mode,
    pub auto_reason: String,
    pub turbo_available: bool,
    pub can_calibrate: bool,
    pub turbo_reason: String,
    retry_after: Instant,
}

fn panel_selection(mode: Mode, available: bool) -> Option<Mode> {
    (mode != Mode::Turbo || available).then_some(mode)
}

fn can_calibrate(root: bool, uid: Option<&str>) -> bool {
    root && uid
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|id| id > 0)
}

impl App {
    pub(super) fn turbo_action(&self) -> TurboAction {
        if self.turbo_available {
            TurboAction::Apply
        } else if self.can_calibrate {
            TurboAction::Calibrate
        } else {
            TurboAction::Locked
        }
    }

    pub fn selection(&self) -> Option<Mode> {
        panel_selection(self.config.active_mode, self.turbo_available)
    }

    pub fn new(config: Config, config_path: PathBuf) -> Self {
        let controller = HardwareController::new();
        let state = controller.read_state();
        let is_root = Privilege::is_root();
        let initial_mode = config.active_mode;
        let mut auto_engine = AutoEngine::new(initial_mode);
        let eligibility = crate::calibration::status_for(&config, is_root);
        auto_engine.set_turbo_available(eligibility.turbo_available);

        Self {
            config,
            config_path,
            controller,
            state,
            last_tick: Instant::now(),
            is_root,
            update: crate::updates::notice(true),
            can_calibrate: can_calibrate(is_root, std::env::var("ZENFLOW_PANEL_UID").ok().as_deref()),
            log_message: match std::env::var("ZENFLOW_PANEL_NOTICE").as_deref() {
                Ok("applied") if is_root => "Калибровка пройдена. Turbo включён.",
                Ok("failed") if is_root => "Проверка пройдена, но включить Turbo не удалось. Подробности после выхода.",
                Ok("locked") if is_root => "Калибровка не пройдена или отменена. Turbo не включён. Подробности после выхода.",
                _ => "Готов к работе. [1/2/3/4] для выбора режима.",
            }.into(),
            log_time: Some(Instant::now()),
            should_quit: false,
            auto_engine,
            turbo_available: eligibility.turbo_available,
            turbo_reason: eligibility.turbo_reason,
            auto_effective_mode: if initial_mode.is_concrete() && (initial_mode != Mode::Turbo || eligibility.turbo_available) {
                initial_mode
            } else {
                Mode::Active
            },
            auto_reason: "Инициализация...".into(),
            retry_after: Instant::now(),
        }
    }

    pub fn on_tick(&mut self) {
        self.state = self.controller.read_state();
        let _application_lock = if self.is_root {
            match ApplicationLock::acquire(&self.config_path) {
                Ok(lock) => Some(lock),
                Err(e) => {
                    self.set_log(format!("Application busy or lock unavailable: {e}"));
                    return;
                }
            }
        } else {
            None
        };
        match Config::load_from(&self.config_path) {
            Ok(config) => {
                if config != self.config {
                    self.auto_engine = AutoEngine::new(config.active_mode);
                    self.retry_after = Instant::now();
                }
                self.config = config;
            }
            Err(e) => {
                self.set_log(format!("Настройки не загружены, применение пропущено: {e}"));
                return;
            }
        }
        self.refresh_eligibility();
        if self.config.active_mode == Mode::Auto {
            self.tick_auto();
        }
    }

    fn tick_auto(&mut self) {
        let decision: AutoDecision = if self.is_root {
            self.auto_engine.evaluate(&self.state, &self.config.auto)
        } else {
            self.auto_engine.recommend(&self.state, &self.config.auto)
        };
        self.auto_reason = decision.reason.clone();

        self.auto_effective_mode = decision.target_mode;
        if decision.changed && self.is_root && Instant::now() >= self.retry_after {
            match self.apply_concrete_mode(decision.target_mode, true, &decision.reason) {
                Ok(()) => self.auto_engine.mark_applied(decision.target_mode),
                Err(e) => {
                    self.set_log(e);
                    self.retry_after = Instant::now() + Duration::from_secs(30);
                }
            }
        }
    }

    pub fn switch_mode(&mut self, mode: Mode) {
        self.refresh_eligibility();
        if mode == Mode::Turbo && !self.turbo_available {
            self.set_log(self.turbo_reason.clone());
            return;
        }
        if !self.is_root {
            let result = (|| -> Result<(), String> {
                let _lock =
                    ApplicationLock::acquire(&self.config_path).map_err(|e| e.to_string())?;
                let mut config = Config::load_from(&self.config_path)?;
                config.active_mode = mode;
                config
                    .save_to(&self.config_path)
                    .map_err(|e| e.to_string())?;
                self.config = config;
                self.auto_engine = AutoEngine::new(mode);
                self.auto_engine.set_turbo_available(self.turbo_available);
                self.auto_effective_mode = mode;
                self.auto_reason = "Ожидание замера нагрузки".into();
                Ok(())
            })();
            self.set_log(match result {
                Ok(()) => format!("Выбран {mode}: только мониторинг, настройки железа не изменены"),
                Err(error) => error,
            });
            return;
        }
        let _application_lock = match ApplicationLock::acquire(&self.config_path) {
            Ok(lock) => lock,
            Err(e) => {
                self.set_log(format!("Cannot lock application: {e}"));
                return;
            }
        };
        match Config::load_from(&self.config_path) {
            Ok(config) => self.config = config,
            Err(e) => {
                self.set_log(e);
                return;
            }
        }
        self.refresh_eligibility();
        if let Err(error) = self.config.require_mode(mode) {
            self.set_log(error);
            return;
        }
        let target = if mode == Mode::Auto {
            if let Some(error) = &self.state.gpu_error {
                self.set_log(format!("Auto paused: GPU telemetry unavailable ({error})"));
                return;
            }
            self.auto_engine = AutoEngine::new(Mode::Active);
            self.auto_engine.set_turbo_available(self.turbo_available);
            self.auto_engine.warm_up();
            self.auto_engine
                .evaluate(&self.state, &self.config.auto)
                .target_mode
        } else {
            mode
        };
        if let Err(e) = self.apply_concrete_mode(target, mode == Mode::Auto, "") {
            self.set_log(e);
            return;
        }
        let mut updated = self.config.clone();
        updated.active_mode = mode;
        match updated.save_to(&self.config_path) {
            Ok(()) => {
                self.config = updated;
                self.auto_effective_mode = target;
                self.auto_engine.mark_applied(target);
                self.retry_after = Instant::now();
            }
            Err(e) => self.set_log(format!("Profile applied, but selection was not saved: {e}")),
        }
    }

    fn apply_concrete_mode(
        &mut self,
        mode: Mode,
        is_auto: bool,
        reason: &str,
    ) -> Result<(), String> {
        if !self.is_root {
            return Err("Monitor only: automatic privilege escalation is disabled".into());
        }
        self.config.validate()?;
        self.config.require_mode(mode)?;
        let report: ApplyReport = HardwareController::apply_profile(self.config.get_profile(mode));
        self.state = self.controller.read_state();
        report
            .into_result()
            .map_err(|e| format!("Profile failed: {e}"))?;
        let prefix = if is_auto { "AUTO: " } else { "" };
        self.set_log(format!("{prefix}Applied {mode}. {reason}"));
        Ok(())
    }

    pub fn set_log(&mut self, msg: String) {
        self.log_message = msg;
        self.log_time = Some(Instant::now());
    }

    pub(super) fn refresh_eligibility(&mut self) {
        let status = crate::calibration::status_for(&self.config, self.is_root);
        self.turbo_available = status.turbo_available;
        self.turbo_reason = status.turbo_reason;
        self.auto_engine.set_turbo_available(self.turbo_available);
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    #[test]
    fn stale_turbo_is_not_shown_as_selected() {
        assert_eq!(panel_selection(Mode::Turbo, false), None);
        assert_eq!(panel_selection(Mode::Turbo, true), Some(Mode::Turbo));
        assert_eq!(panel_selection(Mode::Auto, false), Some(Mode::Auto));
    }

    #[test]
    fn only_authenticated_panel_can_offer_the_workload() {
        assert!(can_calibrate(true, Some("1000")));
        assert!(!can_calibrate(false, Some("1000")));
        for uid in [None, Some("0"), Some("-1"), Some("abc")] {
            assert!(!can_calibrate(true, uid));
        }
    }
}
