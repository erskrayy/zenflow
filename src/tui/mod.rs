pub mod app;
pub mod ui;

use crate::config::{Config, Mode};
use crate::privilege::Privilege;
use app::App;
use crossterm::{
    cursor::Show,
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::io::{self, stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub fn run_tui(config: Config, config_path: PathBuf) -> Result<(), io::Error> {
    enable_raw_mode()?;
    with_cleanup(
        || {
            let _ = disable_raw_mode();
            let _ = execute!(stdout(), LeaveAlternateScreen, Show);
        },
        || run_session(config, config_path),
    )
}

fn run_session(config: Config, config_path: PathBuf) -> Result<(), io::Error> {
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(config, config_path);

    loop {
        let tick_rate = Duration::from_millis(app.config.refresh_interval_ms);
        terminal.draw(|f| ui::render(f, &app))?;

        let timeout = tick_rate.saturating_sub(app.last_tick.elapsed());
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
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
                    app.switch_mode(Mode::Turbo);
                }
                KeyCode::Char('4') | KeyCode::Char(' ') => {
                    app.switch_mode(Mode::Auto);
                }
                KeyCode::Char('r') => {
                    app.on_tick();
                    app.set_log("Данные оборудования обновлены вручную".into());
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    app.set_log(Privilege::installation_guidance().into());
                }
                _ => {}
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

    Ok(())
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
