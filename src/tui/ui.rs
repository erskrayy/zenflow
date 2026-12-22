use crate::config::Mode;
use crate::tui::app::{App, TurboAction};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Gauge, Paragraph, Wrap},
};

pub fn render(f: &mut Frame, app: &App) {
    // In short windows prefer the compact view over clipping the update command.
    let min_height = if app.update.is_some() { 33 } else { 28 };
    if f.area().width < 80 || f.area().height < min_height {
        let cpu = &app.state.cpu;
        let mem = &app.state.memory;
        let temperature = cpu
            .temperature_c
            .map(|value| format!("{value:.0}°C"))
            .unwrap_or_else(|| "—".into());
        let gpu = app
            .state
            .gpu
            .as_ref()
            .map(|gpu| format!("GPU  {}%  {}°C", gpu.util_gpu_percent, gpu.temperature_c))
            .unwrap_or_else(|| "GPU  —".into());
        let mut text = format!(
            "Режим: {}  |  {}\nCPU  {} MHz  {}  {}\n{}\nОЗУ  {:.1} / {:.1} GB\n\n[1] Chill  [2] Active  [3] {}  [4] Auto\n[Q] Выход\n\n{}\n{}",
            app.selection()
                .map(|m| m.to_string())
                .unwrap_or_else(|| "—".into()),
            if app.is_root { "ROOT" } else { "MONITOR" },
            cpu.avg_freq_mhz,
            temperature,
            cpu.current_governor,
            gpu,
            mem.used_mb as f32 / 1024.0,
            mem.total_mb as f32 / 1024.0,
            match app.turbo_action() {
                TurboAction::Calibrate => "Тест",
                TurboAction::Apply => "Turbo",
                TurboAction::Locked => "Недоступен",
            },
            app.log_message,
            app.auto_reason
        );
        if let Some(tag) = &app.update {
            text.push_str(&format!(
                "\nДоступно обновление: {tag}\n{}",
                crate::updates::INSTALL
            ));
        }
        let compact = Paragraph::new(text)
            .style(Style::default().fg(Color::White))
            .wrap(Wrap { trim: true })
            .block(
                Block::default()
                    .title(" ⚡ ZENFLOW ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            );
        f.render_widget(compact, f.area());
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),                                        // Header
            Constraint::Length(12),                                       // CPU & GPU Cards
            Constraint::Length(9), // Mode Selector Cards (4 columns)
            Constraint::Length(if app.update.is_some() { 9 } else { 6 }), // Status
            Constraint::Min(0),    // Keep spare space outside the status panel
        ])
        .split(f.area());

    render_header(f, app, chunks[0]);
    render_hardware(f, app, chunks[1]);
    render_modes(f, app, chunks[2]);
    render_footer(f, app, chunks[3]);
}

fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let header_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(area);

    let title_spans = vec![
        Span::styled(
            "⚡ ZENFLOW ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            env!("CARGO_PKG_VERSION"),
            Style::default().fg(Color::DarkGray),
        ),
        Span::raw(" — Linux Performance"),
    ];
    let title_p = Paragraph::new(Line::from(title_spans)).block(
        Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(title_p, header_chunks[0]);

    let priv_badge = if app.is_root {
        Span::styled(
            " [ROOT] ",
            Style::default()
                .bg(Color::Green)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            " [MONITOR] ",
            Style::default()
                .bg(Color::Yellow)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
    };

    let mut status_spans = vec![Span::raw("configured: ")];
    if app.selection().is_none() {
        status_spans.push(Span::raw("— (нет допуска)"));
    } else if app.config.active_mode == Mode::Auto {
        let (eff_color, eff_icon) = match app.auto_effective_mode {
            Mode::Chill => (Color::Green, "🍃"),
            Mode::Active => (Color::Blue, "🎮"),
            Mode::Turbo => (Color::LightRed, "🚀"),
            Mode::Auto => (Color::Cyan, "🤖"),
        };
        status_spans.push(Span::styled(
            " 🤖 AUTO ",
            Style::default()
                .bg(Color::Cyan)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ));
        status_spans.push(Span::raw(" recommendation: "));
        status_spans.push(Span::styled(
            format!(" {} {} ", eff_icon, app.auto_effective_mode),
            Style::default()
                .bg(eff_color)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        let (mode_color, mode_icon) = match app.config.active_mode {
            Mode::Chill => (Color::Green, "🍃"),
            Mode::Active => (Color::Blue, "🎮"),
            Mode::Turbo => (Color::LightRed, "🚀"),
            Mode::Auto => (Color::Cyan, "🤖"),
        };
        status_spans.push(Span::styled(
            format!(" {} {} ", mode_icon, app.config.active_mode),
            Style::default()
                .bg(mode_color)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        ));
    }

    status_spans.push(Span::raw(" "));
    status_spans.push(priv_badge);

    let status_p = Paragraph::new(Line::from(status_spans))
        .alignment(Alignment::Right)
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
    f.render_widget(status_p, header_chunks[1]);
}

fn render_hardware(f: &mut Frame, app: &App, area: Rect) {
    let hw_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    // CPU Card
    let cpu = &app.state.cpu;
    let cpu_block = Block::default()
        .title(" 💻 ПРОЦЕССОР (CPU) ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan));

    let cpu_inner = cpu_block.inner(hw_chunks[0]);
    f.render_widget(cpu_block, hw_chunks[0]);

    let cpu_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(2),
            Constraint::Length(2),
            Constraint::Length(3),
        ])
        .split(cpu_inner);

    let cpu_model_text = format!("Модель: {} ({} потоков)", cpu.model, cpu.thread_count);
    f.render_widget(
        Paragraph::new(cpu_model_text).style(Style::default().fg(Color::White)),
        cpu_layout[0],
    );

    let gov_style = if cpu.current_governor == "performance" {
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    };
    let gov_line = Line::from(vec![
        Span::raw("Governor: "),
        Span::styled(&cpu.current_governor, gov_style),
        Span::raw("  |  Драйвер: "),
        Span::styled(&cpu.scaling_driver, Style::default().fg(Color::DarkGray)),
    ]);
    f.render_widget(Paragraph::new(gov_line), cpu_layout[1]);

    // Temp gauge
    let cpu_temp = cpu.temperature_c.unwrap_or(0.0);
    let temp_ratio = safe_ratio(cpu_temp as f64, 95.0);
    let temp_color = if cpu_temp < 55.0 {
        Color::Green
    } else if cpu_temp < 75.0 {
        Color::Yellow
    } else {
        Color::Red
    };
    let temp_gauge = Gauge::default()
        .block(
            Block::default().title(
                cpu.temperature_c
                    .map(|c| format!("Температура: {c:.1}°C"))
                    .unwrap_or_else(|| "Температура: unknown".into()),
            ),
        )
        .gauge_style(Style::default().fg(temp_color))
        .ratio(temp_ratio);
    f.render_widget(temp_gauge, cpu_layout[2]);

    // Frequency gauge
    let freq_ratio = safe_ratio(cpu.avg_freq_mhz as f64, 4500.0);
    let freq_gauge = Gauge::default()
        .block(Block::default().title(format!(
            "Ср. частота: {:.0} MHz (шкала 4500)",
            cpu.avg_freq_mhz
        )))
        .gauge_style(Style::default().fg(Color::Cyan))
        .ratio(freq_ratio);
    f.render_widget(freq_gauge, cpu_layout[3]);

    // Cores sample
    let core_str = cpu
        .core_freqs_mhz
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, f)| format!("C{}:{:.0}M", i, f))
        .collect::<Vec<_>>()
        .join(" ");
    let cores_p =
        Paragraph::new(format!("Ядра: {}", core_str)).style(Style::default().fg(Color::DarkGray));
    f.render_widget(cores_p, cpu_layout[4]);

    // GPU Card
    let gpu_block = Block::default()
        .title(" 🎮 ВИДЕОКАРТА ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Green));

    let gpu_inner = gpu_block.inner(hw_chunks[1]);
    f.render_widget(gpu_block, hw_chunks[1]);

    if let Some(ref gpu) = app.state.gpu {
        let gpu_layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Length(2),
                Constraint::Length(2),
                Constraint::Length(2),
            ])
            .split(gpu_inner);

        let gpu_line = format!(
            "{}  |  Загрузка GPU: {}% (VRAM: {}%)",
            gpu.name, gpu.util_gpu_percent, gpu.util_mem_percent
        );
        f.render_widget(
            Paragraph::new(gpu_line).style(Style::default().fg(Color::White)),
            gpu_layout[0],
        );

        // Power gauge
        let power_ratio = safe_ratio(gpu.power_draw_w as f64, gpu.power_limit_w as f64);
        let power_gauge = Gauge::default()
            .block(Block::default().title(format!(
                "Питание: {:.1}W / Лимит: {:.0}W (Диапазон: {:.0}-{:.0}W)",
                gpu.power_draw_w, gpu.power_limit_w, gpu.power_min_limit_w, gpu.power_max_limit_w
            )))
            .gauge_style(Style::default().fg(Color::LightGreen))
            .ratio(power_ratio);
        f.render_widget(power_gauge, gpu_layout[1]);

        // Temp & Fan line
        let fan_str = gpu
            .fan_speed_percent
            .map(|f| format!("{}%", f))
            .unwrap_or_else(|| "unknown".into());
        let gpu_temp_ratio = safe_ratio(gpu.temperature_c as f64, 90.0);
        let gpu_temp_color = if gpu.temperature_c < 55.0 {
            Color::Green
        } else if gpu.temperature_c < 75.0 {
            Color::Yellow
        } else {
            Color::Red
        };
        let gpu_temp_gauge = Gauge::default()
            .block(Block::default().title(format!(
                "Температура GPU: {:.1}°C  |  Кулер: {}",
                gpu.temperature_c, fan_str
            )))
            .gauge_style(Style::default().fg(gpu_temp_color))
            .ratio(gpu_temp_ratio);
        f.render_widget(gpu_temp_gauge, gpu_layout[2]);

        // VRAM Gauge
        let vram_used_gb = gpu.memory_used_mb as f32 / 1024.0;
        let vram_total_gb = gpu.memory_total_mb as f32 / 1024.0;
        let vram_ratio = safe_ratio(gpu.memory_used_mb as f64, gpu.memory_total_mb as f64);
        let vram_gauge = Gauge::default()
            .block(Block::default().title(format!(
                "Видеопамять: {:.2} GB / {:.2} GB",
                vram_used_gb, vram_total_gb
            )))
            .gauge_style(Style::default().fg(Color::Magenta))
            .ratio(vram_ratio);
        f.render_widget(vram_gauge, gpu_layout[3]);

        // Clocks & persistence
        let clocks_text = format!(
            "Частоты: Чип {} MHz, Память {} MHz  |  Persistence: {}",
            gpu.clock_graphics_mhz,
            gpu.clock_memory_mhz,
            match gpu.persistence_mode {
                Some(true) => "ON",
                Some(false) => "OFF",
                None => "N/A",
            }
        );
        f.render_widget(
            Paragraph::new(clocks_text).style(Style::default().fg(Color::DarkGray)),
            gpu_layout[4],
        );
    } else if let Some(ref intel) = app.state.intel {
        f.render_widget(Paragraph::new(intel.to_string()), gpu_inner);
    } else {
        f.render_widget(
            Paragraph::new(
                app.state
                    .gpu_error
                    .as_deref()
                    .unwrap_or("GPU telemetry unavailable"),
            )
            .style(Style::default().fg(Color::Red)),
            gpu_inner,
        );
    }
}

fn render_modes(f: &mut Frame, app: &App, area: Rect) {
    let mode_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(25),
            Constraint::Percentage(25),
            Constraint::Percentage(25),
            Constraint::Percentage(25),
        ])
        .split(area);

    let active_mode = app.config.active_mode;

    // Chill Card [1]
    let is_chill = active_mode == Mode::Chill;
    let chill_border_style = if is_chill {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let chill_block = Block::default()
        .title(if is_chill {
            " ▶ [1] 🍃 CHILL "
        } else {
            " [1] 🍃 CHILL "
        })
        .borders(Borders::ALL)
        .border_type(if is_chill {
            BorderType::Double
        } else {
            BorderType::Plain
        })
        .border_style(chill_border_style);
    let chill_inner = chill_block.inner(mode_chunks[0]);
    f.render_widget(chill_block, mode_chunks[0]);
    let chill_text = vec![
        Line::from(Span::styled(
            "• Простой / Видео",
            Style::default().fg(Color::White),
        )),
        Line::from(format!("• CPU: {}", app.config.chill.cpu_governor)),
        Line::from(format!(
            "• GPU: {}",
            app.config
                .chill
                .gpu_power_limit_w
                .map(|w| format!("{w} W"))
                .unwrap_or_else(|| "по умолчанию".into())
        )),
        Line::from("• Hardware-dependent limits"),
    ];
    f.render_widget(Paragraph::new(chill_text), chill_inner);

    // Active Card [2]
    let is_active = active_mode == Mode::Active;
    let active_border_style = if is_active {
        Style::default()
            .fg(Color::Blue)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let active_block = Block::default()
        .title(if is_active {
            " ▶ [2] 🎮 ACTIVE "
        } else {
            " [2] 🎮 ACTIVE "
        })
        .borders(Borders::ALL)
        .border_type(if is_active {
            BorderType::Double
        } else {
            BorderType::Plain
        })
        .border_style(active_border_style);
    let active_inner = active_block.inner(mode_chunks[1]);
    f.render_widget(active_block, mode_chunks[1]);
    let active_text = vec![
        Line::from(Span::styled(
            "• Игры / IDE / Код",
            Style::default().fg(Color::White),
        )),
        Line::from(format!("• CPU: {}", app.config.active.cpu_governor)),
        Line::from(format!(
            "• GPU: {}",
            app.config
                .active
                .gpu_power_limit_w
                .map(|w| format!("{w} W"))
                .unwrap_or_else(|| "по умолчанию".into())
        )),
        Line::from("• Hardware-dependent limits"),
    ];
    f.render_widget(Paragraph::new(active_text), active_inner);

    // Turbo Card [3]
    let is_turbo = app.selection() == Some(Mode::Turbo);
    let turbo_border_style = if is_turbo {
        Style::default()
            .fg(Color::LightRed)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let turbo_block = Block::default()
        .title(match app.turbo_action() {
            TurboAction::Calibrate => " [3] TURBO · ТЕСТ ",
            TurboAction::Locked => " [3] TURBO ",
            TurboAction::Apply if is_turbo => " ▶ [3] 🚀 TURBO ",
            TurboAction::Apply => " [3] 🚀 TURBO ",
        })
        .borders(Borders::ALL)
        .border_type(if is_turbo {
            BorderType::Double
        } else {
            BorderType::Plain
        })
        .border_style(turbo_border_style);
    let turbo_inner = turbo_block.inner(mode_chunks[2]);
    f.render_widget(turbo_block, mode_chunks[2]);
    let turbo_text = if !app.turbo_available {
        if app.can_calibrate {
            vec![
                Line::from("[3] Подтверждение"),
                Line::from("Нагрузка ~3–5 мин"),
                Line::from("Ctrl+C — отмена"),
                Line::from("Успех → Turbo"),
            ]
        } else {
            vec![
                Line::from("Turbo недоступен"),
                Line::from("Нужна системная"),
                Line::from("панель ZenFlow"),
            ]
        }
    } else {
        vec![
            Line::from(Span::styled(
                "• ИИ / Тяжелые игры",
                Style::default().fg(Color::White),
            )),
            Line::from(format!("• CPU: {}", app.config.turbo.cpu_governor)),
            Line::from(format!(
                "• GPU: {}",
                app.config
                    .turbo
                    .gpu_power_limit_w
                    .map(|w| format!("{w} W"))
                    .unwrap_or_else(|| "по умолчанию".into())
            )),
            Line::from("• Hardware-dependent limits"),
        ]
    };
    f.render_widget(Paragraph::new(turbo_text), turbo_inner);

    // Auto Card [4]
    let is_auto = active_mode == Mode::Auto;
    let auto_border_style = if is_auto {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let auto_block = Block::default()
        .title(if is_auto {
            " ▶ [4] 🤖 AUTO (АКТИВЕН) "
        } else {
            " [4] 🤖 AUTO "
        })
        .borders(Borders::ALL)
        .border_type(if is_auto {
            BorderType::Double
        } else {
            BorderType::Plain
        })
        .border_style(auto_border_style);
    let auto_inner = auto_block.inner(mode_chunks[3]);
    f.render_widget(auto_block, mode_chunks[3]);

    let auto_status_line = if is_auto {
        format!("➔ Recommend: {}", app.auto_effective_mode)
    } else {
        "• Анализ процессов".into()
    };
    let auto_text = vec![
        Line::from(Span::styled(
            "• Умный авто-режим",
            Style::default().fg(Color::White),
        )),
        Line::from(Span::styled(
            auto_status_line,
            Style::default().fg(Color::Cyan),
        )),
        Line::from(Span::raw("• Детект AI/игр/фона")),
        Line::from(Span::raw("• Hysteresis / delayed downscale")),
    ];
    f.render_widget(Paragraph::new(auto_text), auto_inner);
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    let footer_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray));

    let inner = footer_block.inner(area);
    f.render_widget(footer_block, area);

    let footer_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);

    // Memory info
    let mem = &app.state.memory;
    let mem_used_gb = mem.used_mb as f32 / 1024.0;
    let mem_total_gb = mem.total_mb as f32 / 1024.0;
    let swap_used_gb = mem.swap_used_mb as f32 / 1024.0;
    let swap_total_gb = mem.swap_total_mb as f32 / 1024.0;

    let mem_line = format!(
        "💾 ОЗУ: {:.2} GB / {:.2} GB ({:.0}%)  |  SWAP: {:.2} GB / {:.2} GB  |  Доступно: {:.2} GB",
        mem_used_gb,
        mem_total_gb,
        (mem.used_mb as f32 / mem.total_mb.max(1) as f32) * 100.0,
        swap_used_gb,
        swap_total_gb,
        mem.available_mb as f32 / 1024.0
    );
    f.render_widget(
        Paragraph::new(mem_line).style(Style::default().fg(Color::Yellow)),
        footer_layout[0],
    );

    // Status / Log message
    let log_line = Line::from(vec![
        Span::styled(
            "🔔 Статус: ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(&app.log_message, Style::default().fg(Color::White)),
    ]);
    f.render_widget(Paragraph::new(log_line), footer_layout[1]);

    // Help hotkeys
    let hotkeys = Line::from(vec![
        Span::styled(" [1] ", Style::default().bg(Color::Green).fg(Color::Black)),
        Span::raw(" Chill  "),
        Span::styled(" [2] ", Style::default().bg(Color::Blue).fg(Color::Black)),
        Span::raw(" Active  "),
        Span::styled(
            " [3] ",
            Style::default()
                .bg(if app.turbo_available {
                    Color::Red
                } else {
                    Color::DarkGray
                })
                .fg(Color::Black),
        ),
        Span::raw(match app.turbo_action() {
            TurboAction::Calibrate => " Тест  ",
            TurboAction::Apply => " Turbo  ",
            TurboAction::Locked => " Недоступно  ",
        }),
        Span::styled(" [4] ", Style::default().bg(Color::Cyan).fg(Color::Black)),
        Span::raw(" Auto  "),
        Span::styled(
            " [S] ",
            Style::default().bg(Color::DarkGray).fg(Color::White),
        ),
        Span::raw(" Setup  "),
        Span::styled(
            " [R] ",
            Style::default().bg(Color::DarkGray).fg(Color::White),
        ),
        Span::raw(" Датчики  "),
        Span::styled(
            " [Q] ",
            Style::default().bg(Color::DarkGray).fg(Color::White),
        ),
        Span::raw(" Выход"),
    ]);
    let mut lines = vec![hotkeys];
    if let Some(tag) = &app.update {
        lines.push(Line::from(vec![
            Span::styled(
                "↑ Доступно обновление: ",
                Style::default()
                    .fg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("v{} → {tag}", env!("CARGO_PKG_VERSION"))),
        ]));
        lines.push(Line::from(Span::styled(
            crate::updates::INSTALL,
            Style::default().fg(Color::Cyan),
        )));
    }
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }),
        footer_layout[2],
    );
}

fn safe_ratio(value: f64, limit: f64) -> f64 {
    if !value.is_finite() || !limit.is_finite() || limit <= 0.0 {
        0.0
    } else {
        (value / limit).clamp(0.0, 1.0)
    }
}

pub(super) fn confirm_calibration(f: &mut ratatui::Frame<'_>) {
    let prompt = Paragraph::new(vec![
        Line::styled(
            "Запустить калибровку Turbo?",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Line::from("[д / y] Запустить   [Esc] Отмена"),
        Line::from(""),
        Line::from("Несколько минут нагрузки на CPU и, при необходимости, GPU."),
        Line::from("Закрой игры и подключи питание. Ctrl+C прервёт тест."),
        Line::from("Если GPU прогреется, возможен один дополнительный замер."),
        Line::from("При успехе ZenFlow попробует включить Turbo."),
    ])
    .wrap(Wrap { trim: true });
    f.render_widget(prompt, f.area());
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn invalid_sensor_ratios_render_without_gauge_panics() {
        for (value, limit, expected) in [
            (0.0, 0.0, 0.0),
            (f64::NAN, 1.0, 0.0),
            (1.0, f64::INFINITY, 0.0),
            (-1.0, 5.0, 0.0),
            (10.0, 5.0, 1.0),
        ] {
            let ratio = safe_ratio(value, limit);
            assert_eq!(ratio, expected);
            for (w, h) in [(1, 1), (5, 2), (80, 24)] {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal
                    .draw(|frame| frame.render_widget(Gauge::default().ratio(ratio), frame.area()))
                    .unwrap();
            }
        }
    }
}
