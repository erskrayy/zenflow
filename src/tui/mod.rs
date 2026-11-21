pub mod app;
pub mod ui;

use app::App;
use crate::config::{Config, Mode};
use crate::privilege::Privilege;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub fn run_tui(config: Config, config_path: PathBuf) -> Result<(), io::Error> {
    enable_raw_mode()?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(config, config_path);
    let tick_rate = Duration::from_millis(app.config.refresh_interval_ms);

    loop {
        terminal.draw(|f| ui::render(f, &app))?;

        let timeout = tick_rate.saturating_sub(app.last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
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
                            if app.is_root {
                                app.set_log("Вы уже запущены под root (полный доступ)".into());
                            } else {
                                let rule = Privilege::generate_sudoers_rule();
                                app.set_log(format!("Для работы без пароля добавьте в /etc/sudoers.d/zenflow: {}", rule.trim()));
                            }
                        }
                        _ => {}
                    }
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

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}
