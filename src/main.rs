pub mod auto;
pub mod config;
pub mod hardware;
pub mod notification;
pub mod privilege;
pub mod service;
pub mod tui;
pub mod waybar;

use auto::{AutoDecision, AutoEngine};
use clap::{Parser, Subcommand, ValueEnum};
use colored::*;
use config::{Config, Mode};
use hardware::{ApplyReport, HardwareController};
use notification::Notifier;
use privilege::Privilege;
use service::ServiceManager;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "zenflow", version, about = "⚡ Умная оптимизация системы и режимов для Linux (AMD Ryzen + NVIDIA GPU)", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Внутренний флаг для применения профиля через sudo
    #[arg(long, hide = true)]
    apply_internal: Option<String>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Включить тихий режим «Chill» (видео, серфинг, холод и 0dB)
    Chill,
    /// Включить сбалансированный режим «Active» (игры, работа, плавный FPS)
    Active,
    /// Включить турбо-режим «Turbo» (максимум для ИИ и тяжелых игр)
    Turbo,
    /// Включить умный авто-режим «Auto» (авто-детект ИИ, игр, компиляции и простоя)
    Auto,
    /// Установить режим по названию
    Set {
        #[arg(value_enum)]
        mode: CliMode,
    },
    /// Запустить фоновый демон авто-оптимизации в реальном времени
    Daemon,
    /// Управление фоновым сервисом systemd (install, start, stop, status)
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Вывод статуса в формате JSON для Waybar
    Waybar,
    /// Показать готовые бинды для Hyprland
    Hyprland,
    /// Показать текущий статус процессора, видеокарты и профиля
    Status,
    /// Запустить интерактивный TUI-дашборд
    Tui,
    /// Настроить права sudo для переключения профилей без ввода пароля
    Setup,
}

#[derive(Subcommand, Debug, Clone)]
enum ServiceAction {
    /// Установить и запустить сервис в systemd user
    Install,
    /// Запустить сервис
    Start,
    /// Остановить сервис
    Stop,
    /// Показать статус сервиса
    Status,
    /// Удалить сервис из автозапуска
    Uninstall,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliMode {
    Chill,
    Active,
    Turbo,
    Auto,
}

impl From<CliMode> for Mode {
    fn from(m: CliMode) -> Self {
        match m {
            CliMode::Chill => Mode::Chill,
            CliMode::Active => Mode::Active,
            CliMode::Turbo => Mode::Turbo,
            CliMode::Auto => Mode::Auto,
        }
    }
}

fn main() {
    let cli = Cli::parse();
    let (mut config, config_path) = Config::load_or_create();

    // 1. Handle internal sudo application
    if let Some(mode_str) = cli.apply_internal {
        let mode = match mode_str.to_lowercase().as_str() {
            "chill" => Mode::Chill,
            "active" => Mode::Active,
            "turbo" => Mode::Turbo,
            _ => {
                eprintln!("Неизвестный режим для применения: {}", mode_str);
                std::process::exit(1);
            }
        };

        let profile = config.get_profile(mode).clone();
        let report = HardwareController::apply_profile(&profile);
        print_apply_report(&mode, &report);
        return;
    }

    // 2. Handle subcommands
    match cli.command {
        Some(Commands::Chill) => apply_mode(Mode::Chill, &mut config, &config_path),
        Some(Commands::Active) => apply_mode(Mode::Active, &mut config, &config_path),
        Some(Commands::Turbo) => apply_mode(Mode::Turbo, &mut config, &config_path),
        Some(Commands::Auto) => apply_mode(Mode::Auto, &mut config, &config_path),
        Some(Commands::Set { mode }) => apply_mode(mode.into(), &mut config, &config_path),
        Some(Commands::Daemon) => run_daemon(&mut config, &config_path),
        Some(Commands::Service { action }) => handle_service_action(action),
        Some(Commands::Waybar) => waybar::output_waybar_json(&config),
        Some(Commands::Hyprland) => print_hyprland_config(),
        Some(Commands::Status) => print_status(&config),
        Some(Commands::Tui) => {
            if let Err(e) = tui::run_tui(config, config_path) {
                eprintln!("Ошибка TUI: {}", e);
            }
        }
        Some(Commands::Setup) => setup_sudo(),
        None => {
            if std::io::stdout().is_terminal() {
                if let Err(e) = tui::run_tui(config, config_path) {
                    eprintln!("Ошибка TUI: {}", e);
                }
            } else {
                print_status(&config);
            }
        }
    }
}

fn handle_service_action(action: ServiceAction) {
    match action {
        ServiceAction::Install => {
            let _ = ServiceManager::install();
        }
        ServiceAction::Start => ServiceManager::start(),
        ServiceAction::Stop => ServiceManager::stop(),
        ServiceAction::Status => ServiceManager::status(),
        ServiceAction::Uninstall => ServiceManager::uninstall(),
    }
}

fn apply_mode(mode: Mode, config: &mut Config, config_path: &Path) {
    if mode == Mode::Auto {
        config.active_mode = Mode::Auto;
        let _ = config.save_to(config_path);
        println!("{}", "🤖 Включен умный Авто-режим (Auto Mode)!".cyan().bold());

        let controller = HardwareController::new();
        let state = controller.read_state();
        let mut auto_engine = AutoEngine::new(Mode::Chill);
        let decision = auto_engine.evaluate(&state, &config.auto);
        println!("Текущее решение: {} {} ({})", decision.target_mode.icon(), decision.target_mode.to_string().bold(), decision.reason);

        Notifier::notify_manual_switch(Mode::Auto, &format!("Цель: {} ({})", decision.target_mode, decision.reason));
        apply_concrete_mode(decision.target_mode, config, config_path);
        return;
    }

    apply_concrete_mode(mode, config, config_path);
}

fn apply_concrete_mode(mode: Mode, config: &mut Config, config_path: &Path) {
    let profile = config.get_profile(mode).clone();

    if Privilege::is_root() {
        let report = HardwareController::apply_profile(&profile);
        config.active_mode = mode;
        let _ = config.save_to(config_path);
        Notifier::notify_manual_switch(mode, "");
        print_apply_report(&mode, &report);
    } else {
        println!("{}", format!("⚡ Переключение на режим {}...", mode).cyan().bold());
        let mode_str = match mode {
            Mode::Chill => "chill",
            Mode::Active => "active",
            Mode::Turbo => "turbo",
            Mode::Auto => "chill",
        };

        let res = Privilege::run_with_sudo(&["--apply-internal", mode_str]);
        match res {
            Ok(_) => {
                config.active_mode = mode;
                let _ = config.save_to(config_path);
                Notifier::notify_manual_switch(mode, "");
                println!("{}", format!("✔ Режим {} успешно активирован", mode).green().bold());
            }
            Err(e) => {
                eprintln!("{}", format!("✖ Не удалось переключить режим: {}", e).red());
                eprintln!("{}", "Подсказка: выполните 'zenflow setup' для настройки быстрого sudo без пароля".yellow());
            }
        }
    }
}

fn run_daemon(config: &mut Config, config_path: &Path) {
    println!("{}", "⚡ ZENFLOW DAEMON — Запущен фоновый мониторинг".cyan().bold());
    println!("Интервал проверки: {} сек. Тихое авто-переключение активного режима.", config.auto.poll_interval_secs);

    let has_privileges = Privilege::has_privileges();
    if !has_privileges {
        eprintln!("{}", "[ВНИМАНИЕ] Фоновый демон запущен без беспарольного sudo.".yellow().bold());
        eprintln!("{}", "Чтобы демон мог менять частоты и ватты без блокировки, настройте sudoers:".yellow());
        eprintln!("{}", "zenflow setup\n".cyan().bold());
    }

    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    let _ = ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    });

    let controller = HardwareController::new();
    let mut auto_engine = AutoEngine::new(config.active_mode);

    while running.load(Ordering::SeqCst) {
        let state = controller.read_state();
        let decision: AutoDecision = auto_engine.evaluate(&state, &config.auto);

        if decision.changed {
            println!(
                "{} [AUTO-SWITCH] ➔ {} {} | Причина: {}",
                chrono_now(),
                decision.target_mode.icon(),
                decision.target_mode.to_string().bold(),
                decision.reason
            );

            // NO notify-send in daemon mode! Completely quiet and silent.

            if Privilege::is_root() {
                let profile = config.get_profile(decision.target_mode).clone();
                let _ = HardwareController::apply_profile(&profile);
                config.active_mode = Mode::Auto;
                let _ = config.save_to(config_path);
            } else if Privilege::can_sudo_without_password() {
                let mode_str = match decision.target_mode {
                    Mode::Chill => "chill",
                    Mode::Active => "active",
                    Mode::Turbo => "turbo",
                    Mode::Auto => "chill",
                };
                let _ = Privilege::run_with_sudo(&["--apply-internal", mode_str]);
                config.active_mode = Mode::Auto;
                let _ = config.save_to(config_path);
            } else {
                // Do not spam failed sudo attempts!
            }
        }

        std::thread::sleep(Duration::from_secs(config.auto.poll_interval_secs));
    }

    println!("\nДемон остановлен.");
}

fn chrono_now() -> String {
    let now = std::time::SystemTime::now();
    let duration = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = duration.as_secs();
    let hours = (secs / 3600) % 24;
    let mins = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, s)
}

fn print_apply_report(mode: &Mode, report: &ApplyReport) {
    println!("\n{} {}", mode.icon(), format!("Профиль: {}", mode).bold().underline());
    println!("{}", mode.description().italic());

    println!("\n{}", "--- Результаты настройки железа ---".bold());
    match &report.cpu_status {
        Ok(msg) => println!("  {} CPU: {}", "✔".green(), msg),
        Err(err) => println!("  {} CPU: {}", "✖".red(), err),
    }

    match &report.gpu_status {
        Ok(msg) => println!("  {} GPU: {}", "✔".green(), msg),
        Err(err) => println!("  {} GPU: {}", "✖".red(), err),
    }

    match &report.memory_status {
        Ok(msg) => println!("  {} Память: {}", "✔".green(), msg),
        Err(err) => println!("  {} Память: {}", "✖".red(), err),
    }
    println!();
}

fn print_status(config: &Config) {
    let controller = HardwareController::new();
    let state = controller.read_state();

    println!("{}", "\n⚡ ZENFLOW — Статус системы".cyan().bold());

    if config.active_mode == Mode::Auto {
        let mut auto_engine = AutoEngine::new(Mode::Chill);
        let decision = auto_engine.evaluate(&state, &config.auto);
        println!(
            "Активный режим: {} {} ➔ Сейчас: {} {} ({})\n",
            Mode::Auto.icon(),
            "Auto (Умный)".cyan().bold(),
            decision.target_mode.icon(),
            decision.target_mode.to_string().bold(),
            decision.reason.italic()
        );
    } else {
        println!("Активный режим: {} {} ({})\n", config.active_mode.icon(), config.active_mode.to_string().bold(), config.active_mode.description());
    }

    // CPU
    println!("{}", "💻 Процессор (CPU):".bold());
    println!("  Модель:       {}", state.cpu.model);
    println!("  Governor:     {} (драйвер: {})", state.cpu.current_governor.yellow().bold(), state.cpu.scaling_driver);
    println!("  Ср. частота:  {:.0} MHz", state.cpu.avg_freq_mhz);
    if let Some(temp) = state.cpu.temperature_c {
        println!("  Температура:  {:.1}°C", temp);
    }

    // GPU
    println!("{}", "\n🎮 Видеокарта (NVIDIA):".bold());
    if let Some(gpu) = state.gpu {
        println!("  Модель:       {}", gpu.name);
        println!("  Питание:      {:.1}W / Лимит: {:.0}W (Мин: {:.0}W, Макс: {:.0}W)", gpu.power_draw_w, gpu.power_limit_w, gpu.power_min_limit_w, gpu.power_max_limit_w);
        println!("  Температура:  {:.1}°C (Вентилятор: {}%)", gpu.temperature_c, gpu.fan_speed_percent.unwrap_or(0));
        println!("  Загрузка GPU: {}% (Видеопамять: {}% - {:.2}G/{:.2}G)", gpu.util_gpu_percent, gpu.util_mem_percent, gpu.memory_used_mb as f32 / 1024.0, gpu.memory_total_mb as f32 / 1024.0);
        println!("  Частоты:      Чип {} MHz, Память {} MHz", gpu.clock_graphics_mhz, gpu.clock_memory_mhz);
        println!("  Persistence:  {}", if gpu.persistence_mode { "Включен (ON)".green() } else { "Выключен (OFF)".normal() });
    } else {
        println!("  NVIDIA GPU не обнаружен");
    }

    // Memory
    let mem = state.memory;
    println!("{}", "\n💾 Оперативная память:".bold());
    println!(
        "  RAM:  {:.2} GB / {:.2} GB ({:.0}% занято, доступно: {:.2} GB)",
        mem.used_mb as f32 / 1024.0,
        mem.total_mb as f32 / 1024.0,
        (mem.used_mb as f32 / mem.total_mb.max(1) as f32) * 100.0,
        mem.available_mb as f32 / 1024.0
    );
    println!(
        "  SWAP: {:.2} GB / {:.2} GB",
        mem.swap_used_mb as f32 / 1024.0,
        mem.swap_total_mb as f32 / 1024.0
    );
    println!();
}

fn setup_sudo() {
    println!("{}", "🔧 Настройка беспарольного применения режимов для zenflow".cyan().bold());
    let rule = Privilege::generate_sudoers_rule();

    println!("\nЧтобы переключать режимы и разгон в 1 клик/кнопку без ввода пароля root,");
    println!("добавьте следующее правило в sudoers:\n");
    println!("{}", rule.green().bold());

    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "zenflow".into());
    let username = std::env::var("USER").unwrap_or_else(|_| "user".into());

    println!("Выполните команду в терминале:");
    println!(
        "{}",
        format!(
            "echo \"{} ALL=(ALL) NOPASSWD: {}\" | sudo tee /etc/sudoers.d/zenflow",
            username, exe
        )
        .yellow()
        .bold()
    );
    println!("\nПосле этого режимы Chill, Active, Turbo и Auto будут переключаться мгновенно!");
}

fn print_hyprland_config() {
    println!("{}", "🪟 Интеграция Zenflow с Hyprland & Waybar".cyan().bold());
    println!("\n1. Добавьте хоткеи в ~/.config/hypr/hyprland.conf:");
    println!("{}", "----------------------------------------------------".bright_black());
    println!("bind = $mainMod, F1, exec, zenflow chill");
    println!("bind = $mainMod, F2, exec, zenflow active");
    println!("bind = $mainMod, F3, exec, zenflow turbo");
    println!("bind = $mainMod, F4, exec, zenflow auto");
    println!("{}", "----------------------------------------------------".bright_black());

    println!("\n2. Модуль для Waybar (~/.config/waybar/config.jsonc):");
    println!("{}", "----------------------------------------------------".bright_black());
    println!(
        r#""custom/zenflow": {{
    "exec": "zenflow waybar",
    "interval": 2,
    "return-type": "json",
    "on-click": "alacritty -e zenflow tui",
    "on-click-right": "zenflow auto"
}}"#
    );
    println!("{}", "----------------------------------------------------".bright_black());
}
