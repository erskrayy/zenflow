pub mod app;
pub mod ui;

use crate::config::{Config, Mode};
use app::{App, TurboAction};
use crossterm::{
    cursor::Show,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::io::{self, stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn confirms_test(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && key.modifiers == KeyModifiers::NONE
        && matches!(key.code, KeyCode::Char('y' | 'д'))
}

fn turbo_request(
    key: KeyEvent,
    displayed: TurboAction,
    current: TurboAction,
) -> Option<TurboAction> {
    // Refresh may revoke eligibility, but must never turn a switch into a benchmark.
    if displayed != current || key.modifiers != KeyModifiers::NONE {
        return None;
    }
    match key.code {
        KeyCode::Char('3') => Some(current),
        KeyCode::Char('t') if current == TurboAction::Apply => Some(current),
        _ => None,
    }
}

pub fn run_tui(config: Config, config_path: PathBuf) -> Result<(), io::Error> {
    enable_raw_mode()?;
    let calibrate = with_cleanup(
        || {
            let _ = disable_raw_mode();
            let _ = execute!(stdout(), LeaveAlternateScreen, Show);
        },
        || run_session(config, config_path),
    )?;
    if calibrate {
        // The installed helper owns the terminal and authenticated UID. Exiting
        // releases this panel's regulator lock before calibration starts.
        std::process::exit(73);
    }
    Ok(())
}

fn run_session(config: Config, config_path: PathBuf) -> Result<bool, io::Error> {
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(config, config_path);

    let mut confirming = false;
    loop {
        let tick_rate = Duration::from_millis(app.config.refresh_interval_ms);
        terminal.draw(|f| {
            if confirming {
                ui::confirm_calibration(f);
            } else {
                ui::render(f, &app);
            }
        })?;

        let timeout = tick_rate.saturating_sub(app.last_tick.elapsed());
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            if confirming {
                confirming = false;
                if confirms_test(key) {
                    app.refresh_eligibility();
                    if app.turbo_action() == TurboAction::Calibrate {
                        return Ok(true);
                    }
                    app.set_log("Доступность Turbo изменилась. Тест не запущен.".into());
                } else {
                    app.set_log("Тест отменён до запуска.".into());
                }
            } else {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => {
                        app.should_quit = true;
                    }
                    KeyCode::Char('1') | KeyCode::Char('c') => {
                        app.switch_mode(Mode::Chill);
                    }
                    KeyCode::Char('2') | KeyCode::Char('a') => {
                        app.switch_mode(Mode::Active);
                    }
                    KeyCode::Char('3') | KeyCode::Char('t') => {
                        let displayed = app.turbo_action();
                        app.refresh_eligibility();
                        match turbo_request(key, displayed, app.turbo_action()) {
                            Some(TurboAction::Calibrate) => confirming = true,
                            Some(TurboAction::Apply) => app.switch_mode(Mode::Turbo),
                            Some(TurboAction::Locked) => app.set_log(app.turbo_reason.clone()),
                            None if displayed != app.turbo_action() => {
                                app.set_log(
                                "Доступность Turbo изменилась. Проверь подсказку и повтори выбор."
                                    .into(),
                            );
                            }
                            None => {}
                        }
                    }
                    KeyCode::Char('4') | KeyCode::Char(' ') => {
                        app.switch_mode(Mode::Auto);
                    }
                    KeyCode::Char('r') => {
                        app.on_tick();
                        app.set_log("Данные оборудования обновлены вручную".into());
                    }
                    KeyCode::Char('s') | KeyCode::Char('S') => {
                        app.set_log(
                        "После выхода: zenflow setup — проверка обновлений и справка по режимам."
                            .into(),
                    );
                    }
                    _ => {}
                }
            }
        }

        if app.last_tick.elapsed() >= tick_rate {
            app.on_tick();
            app.last_tick = Instant::now();
        }

        if app.should_quit {
            break;
        }
    }

    Ok(false)
}

struct Cleanup<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for Cleanup<F> {
    fn drop(&mut self) {
        if let Some(cleanup) = self.0.take() {
            cleanup();
        }
    }
}

fn with_cleanup<T>(cleanup: impl FnOnce(), work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _guard = Cleanup(Some(cleanup));
    work()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn calibration_confirmation_rejects_repeats_and_cancellation() {
        use KeyCode::*;
        for code in [Char('3'), Enter, Esc, Char('q'), Char('n')] {
            assert!(!confirms_test(KeyEvent::new(code, KeyModifiers::NONE)));
        }
        assert!(!confirms_test(KeyEvent::new(
            Char('c'),
            KeyModifiers::CONTROL
        )));
        assert!(!confirms_test(KeyEvent::new(Char('y'), KeyModifiers::ALT)));
        for code in [Char('y'), Char('д')] {
            assert!(confirms_test(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    #[test]
    fn turbo_key_never_silently_changes_action_after_refresh() {
        use app::TurboAction::*;
        let key = KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE);
        assert_eq!(turbo_request(key, Apply, Calibrate), None);
        assert_eq!(turbo_request(key, Calibrate, Apply), None);
        assert_eq!(turbo_request(key, Locked, Calibrate), None);
    }

    #[test]
    fn turbo_test_requires_plain_three_not_a_shortcut() {
        use app::TurboAction::*;
        let t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE);
        assert_eq!(turbo_request(t, Calibrate, Calibrate), None);
        assert_eq!(turbo_request(t, Apply, Apply), Some(Apply));
    }

    #[test]
    fn turbo_ignores_modified_keys() {
        use app::TurboAction::*;
        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
        ] {
            for code in ['3', 't'] {
                let key = KeyEvent::new(KeyCode::Char(code), modifiers);
                assert_eq!(turbo_request(key, Calibrate, Calibrate), None);
                assert_eq!(turbo_request(key, Apply, Apply), None);
            }
        }
    }

    #[test]
    fn plain_three_follows_the_displayed_panel_action() {
        use app::TurboAction::*;
        let key = KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE);
        for action in [Calibrate, Apply, Locked] {
            assert_eq!(turbo_request(key, action, action), Some(action));
        }
    }

    #[test]
    fn terminal_cleanup_runs_after_an_event_or_drawing_error() {
        let restored = Cell::new(false);
        let result: io::Result<()> = with_cleanup(
            || restored.set(true),
            || Err(io::Error::other("synthetic drawing error")),
        );
        assert!(result.is_err());
        assert!(restored.get());
    }

    #[test]
    fn terminal_cleanup_runs_during_unwinding() {
        let restored = Cell::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: io::Result<()> =
                with_cleanup(|| restored.set(true), || panic!("synthetic event panic"));
        }));
        assert!(result.is_err());
        assert!(restored.get());
    }
}
