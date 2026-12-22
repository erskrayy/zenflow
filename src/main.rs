pub mod ai;
pub mod auto;
pub mod calibration;
pub mod config;
pub mod hardware;
pub mod notification;
pub mod privilege;
pub mod service;
pub mod tui;
mod updates;
pub mod waybar;

use ai::AiFeedback;
use auto::{AutoDecision, AutoEngine};
use clap::{Args, Parser, Subcommand, ValueEnum};
use colored::*;
use config::{ApplicationLock, Config, Mode};
use hardware::{ApplyReport, HardwareController};
use privilege::Privilege;
use service::ServiceManager;
use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "zenflow", version, about = "Linux performance profiles and workload monitoring", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Legacy internal profile entry point (root only; never elevates)
    #[arg(long, hide = true)]
    apply_internal: Option<String>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Apply the lower-limit Chill profile (requires root)
    Chill,
    /// Apply the stock Active profile (requires root)
    Active,
    /// Apply measured Turbo (requires root and successful calibration)
    Turbo,
    /// Select Auto and apply one recommendation (requires root)
    Auto,
    /// Select a profile by name
    Set {
        #[arg(value_enum)]
        mode: CliMode,
    },
    /// Save a monitor preference without applying hardware settings (user only)
    Select {
        #[arg(value_enum)]
        mode: CliMode,
    },
    /// Monitor workloads; apply recommendations only as root with Auto selected
    Daemon,
    /// Manage the systemd user service (does not grant tuning permissions)
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Print one Waybar JSON status object
    Waybar {
        /// Stream status continuously, preserving Auto recommendation history
        #[arg(long)]
        watch: bool,
    },
    /// Print Hyprland/Waybar integration examples
    Hyprland,
    /// Read sensors and show the configured selection
    Status {
        /// Read-only system Turbo eligibility JSON (no sensors, configuration writes or AI)
        #[arg(long)]
        json: bool,
    },
    /// Compare stock Active and Turbo using a built-in or custom unprivileged benchmark
    Calibrate(CalibrateArgs),
    /// Open the terminal dashboard (unprivileged sessions monitor only)
    Tui,
    /// Select Auto and keep one authorized tuning panel open
    AutoPanel,
    /// Configure notifications interactively or print installation guidance
    Setup,
    #[command(hide = true)]
    UpdateNotice {
        #[arg(long)]
        refresh: bool,
    },
    /// Print hardware-adapted profile TOML without writing files or applying settings
    GenerateConfig,
}

#[derive(Args, Debug)]
struct CalibrateArgs {
    /// Show protected system eligibility; never run a workload or require a GPU/NIM
    #[arg(long, conflicts_with_all = ["as_user", "ai", "command", "builtin"])]
    status: bool,
    /// Machine-readable status (requires --status)
    #[arg(long, requires = "status")]
    json: bool,
    /// Explicit non-root UID for benchmark execution (required unless --status)
    #[arg(long, required_unless_present = "status")]
    as_user: Option<u32>,
    /// Maximum duration per invocation, 10..300 seconds; early exits under 10s fail
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(10..=300))]
    timeout_secs: u64,
    /// Baseline/candidate pairs, 3..5; each must show gain above measured noise
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(3..=5))]
    repeats: u64,
    /// Request optional AI interpretation after hardware restoration
    #[arg(long)]
    ai: bool,
    /// Use the included CPU/NVIDIA CUDA workload (no separate benchmark command)
    #[arg(long, conflicts_with = "command")]
    builtin: bool,
    /// Absolute benchmark path and arguments after --; stdout: {"score":123,"unit":"items/s"}
    #[arg(last = true, required_unless_present_any = ["status", "builtin"], num_args = 1..)]
    command: Vec<std::ffi::OsString>,
}

fn output_eligibility(json: bool) -> Result<(), String> {
    let status = calibration::status();
    if json {
        println!(
            "{}",
            serde_json::to_string(&status).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "Turbo available: {}. {}",
            status.turbo_available, status.turbo_reason
        );
    }
    Ok(())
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

fn generate_config(root: &Path) -> ExitCode {
    let gpu = hardware::gpu::GpuManager::new();
    let limits = gpu.power_limits().unwrap_or_else(|error| {
        eprintln!("GPU power limits unavailable; generating CPU-only profiles: {error}");
        None
    });
    let stock = limits.and_then(|_| gpu.default_power_limit().ok().flatten());
    let config = match Config::detect_profiles(root, limits, stock) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("Zenflow: monitor only: {error}");
            // The installer distinguishes unavailable controls from a broken binary.
            return ExitCode::from(3);
        }
    };
    match toml::to_string_pretty(&config) {
        Ok(toml) => {
            println!("{toml}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Zenflow: {error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Commands::GenerateConfig)) {
        return generate_config(Path::new("/sys/devices/system/cpu"));
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Zenflow: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let _regulator = if Privilege::is_root()
        && (matches!(
            &cli.command,
            Some(Commands::Tui | Commands::AutoPanel | Commands::Daemon)
        ) || (cli.command.is_none() && std::io::stdout().is_terminal()))
    {
        Some(ApplicationLock::acquire_regulator(&Config::config_path())
            .map_err(|e| format!("A tuning panel or regulator is already running, or its lock is unavailable: {e}"))?)
    } else {
        None
    };
    // These branches neither load nor create hardware configuration.
    match &cli.command {
        Some(Commands::UpdateNotice { refresh }) => {
            if let Some(tag) = updates::notice(*refresh) {
                println!("{tag}");
            }
            return Ok(());
        }
        Some(Commands::Setup) => {
            if !Privilege::is_root()
                && std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
            {
                return updates::setup().map_err(|e| e.to_string());
            }
            println!("{}", Privilege::installation_guidance());
            println!(
                "Turbo is unavailable until measured. Optional later: zenflow calibrate --status; see README for an explicitly authorized benchmark. Installation never runs calibration."
            );
            return Ok(());
        }
        Some(Commands::Calibrate(args)) => {
            if args.status {
                return output_eligibility(args.json);
            }
            return calibration::run(
                &Config::config_path(),
                args.as_user.ok_or("--as-user UID required")?,
                args.command.clone(),
                args.repeats as usize,
                args.timeout_secs,
                args.ai,
            );
        }
        Some(Commands::Status { json: true }) => return output_eligibility(true),
        Some(Commands::Hyprland) => {
            print_hyprland_config();
            return Ok(());
        }
        Some(Commands::Service { action }) => return handle_service_action(action.clone()),
        Some(Commands::Waybar { watch: true }) => return waybar::watch(&Config::config_path()),
        _ => {}
    }
    let (mut config, config_path) = Config::load_or_create()?;

    // 1. Handle internal sudo application
    if let Some(mode_str) = cli.apply_internal {
        if !Privilege::is_root() {
            return Err(
                "Internal profile application requires root; no automatic elevation is performed"
                    .into(),
            );
        }
        let mode = match mode_str.to_lowercase().as_str() {
            "chill" => Mode::Chill,
            "active" => Mode::Active,
            "turbo" => Mode::Turbo,
            _ => {
                return Err(format!("Unknown concrete profile: {mode_str}"));
            }
        };

        let _lock = ApplicationLock::acquire(&config_path)
            .map_err(|e| format!("Cannot lock application: {e}"))?;
        return apply_concrete_mode(mode, &Config::load_from(&config_path)?);
    }

    // 2. Handle subcommands
    match cli.command {
        Some(Commands::Chill) => apply_mode(Mode::Chill, &mut config, &config_path)?,
        Some(Commands::Active) => apply_mode(Mode::Active, &mut config, &config_path)?,
        Some(Commands::Turbo) => apply_mode(Mode::Turbo, &mut config, &config_path)?,
        Some(Commands::Auto) => apply_mode(Mode::Auto, &mut config, &config_path)?,
        Some(Commands::Set { mode }) => apply_mode(mode.into(), &mut config, &config_path)?,
        Some(Commands::Select { mode }) => {
            if Privilege::is_root() {
                return Err("Monitor preferences must be selected as an ordinary user; use set for privileged application".into());
            }
            // Monitor selection reflects the protected installation, not its user config.
            if matches!(mode, CliMode::Turbo) {
                let eligibility = calibration::status();
                if !eligibility.turbo_available {
                    return Err(eligibility.turbo_reason);
                }
            }
            let _lock = ApplicationLock::acquire(&config_path).map_err(|e| e.to_string())?;
            config = Config::load_from(&config_path)?;
            config.active_mode = mode.into();
            config.save_to(&config_path).map_err(|e| e.to_string())?;
            println!(
                "Selected {} (monitor only; no hardware settings changed)",
                config.active_mode
            );
        }
        Some(Commands::Daemon) => run_daemon(&mut config, &config_path)?,
        Some(
            Commands::Service { .. }
            | Commands::Setup
            | Commands::UpdateNotice { .. }
            | Commands::Hyprland
            | Commands::GenerateConfig
            | Commands::Calibrate(_),
        ) => unreachable!(),
        Some(Commands::Waybar { watch: false }) => waybar::output_waybar_json(&config),
        Some(Commands::Waybar { watch: true }) => unreachable!(),
        Some(Commands::Status { json: false }) => print_status(&config)?,
        Some(Commands::Status { json: true }) => unreachable!(),
        Some(Commands::Tui) => {
            tui::run_tui(config, config_path).map_err(|e| e.to_string())?;
        }
        Some(Commands::AutoPanel) => {
            if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
                return Err(
                    "Auto panel requires an interactive terminal; no settings applied".into(),
                );
            }
            apply_mode(Mode::Auto, &mut config, &config_path)?;
            tui::run_tui(config, config_path).map_err(|e| e.to_string())?;
        }
        None => {
            if std::io::stdout().is_terminal() {
                tui::run_tui(config, config_path).map_err(|e| e.to_string())?;
            } else {
                print_status(&config)?;
            }
        }
    }
    Ok(())
}

fn handle_service_action(action: ServiceAction) -> Result<(), String> {
    match action {
        ServiceAction::Install => ServiceManager::install(),
        ServiceAction::Start => ServiceManager::start(),
        ServiceAction::Stop => ServiceManager::stop(),
        ServiceAction::Status => ServiceManager::status(),
        ServiceAction::Uninstall => ServiceManager::uninstall(),
    }
}

fn apply_mode(mode: Mode, config: &mut Config, config_path: &Path) -> Result<(), String> {
    if !Privilege::is_root() {
        return Err("Hardware application requires an administrator-approved root-owned installation; see 'zenflow setup'. No automatic elevation is performed.".into());
    }
    let _lock = ApplicationLock::acquire(config_path)
        .map_err(|e| format!("Cannot lock application: {e}"))?;
    *config = Config::load_from(config_path)?;
    config.require_mode(mode)?;
    let target = if mode == Mode::Auto {
        let controller = HardwareController::new();
        let state = controller.read_state();
        if let Some(error) = &state.gpu_error {
            return Err(format!("Auto paused: GPU telemetry unavailable ({error})"));
        }
        let mut auto_engine = AutoEngine::new(Mode::Chill);
        auto_engine.set_turbo_available(config.turbo_available());
        auto_engine.warm_up();
        let decision = auto_engine.evaluate(&state, &config.auto);
        println!(
            "Auto recommendation: {} ({})",
            decision.target_mode, decision.reason
        );
        decision.target_mode
    } else {
        mode
    };
    let snapshot = config.clone();
    select_mode_with(config, config_path, mode, target, || {
        apply_concrete_mode(target, &snapshot)
    })?;
    Ok(())
}

fn select_mode_with(
    config: &mut Config,
    path: &Path,
    requested: Mode,
    target: Mode,
    apply: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    config.validate()?;
    if !target.is_concrete() {
        return Err("A concrete profile is required".into());
    }
    apply()?;
    let mut updated = config.clone();
    updated.active_mode = requested;
    updated
        .save_to(path)
        .map_err(|e| format!("Profile applied, but selection could not be saved: {e}"))?;
    *config = updated;
    Ok(())
}

fn apply_concrete_mode(mode: Mode, config: &Config) -> Result<(), String> {
    if !Privilege::is_root() {
        return Err("Hardware application requires root; automatic elevation is disabled".into());
    }
    config.validate()?;
    config.require_mode(mode)?;
    if !mode.is_concrete() {
        return Err("A concrete profile is required".into());
    }
    let report = HardwareController::apply_profile(config.get_profile(mode));
    print_apply_report(&mode, &report);
    report.into_result()
}

fn run_daemon(config: &mut Config, config_path: &Path) -> Result<(), String> {
    println!("Zenflow daemon: configuration {}", config_path.display());
    if !Privilege::is_root() {
        eprintln!(
            "Monitor only: no automatic elevation. See 'zenflow setup' for installation guidance."
        );
    }
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    })
    .map_err(|e| format!("Cannot install termination handler: {e}"))?;

    let controller = HardwareController::new();
    let mut auto_engine = AutoEngine::new(config.active_mode);
    let mut ai_feedback = AiFeedback::new(&config.auto);
    let mut advisor_config = config.auto.clone();
    let mut was_auto = false;
    let mut last_recommendation = None;
    let mut retry_after = std::time::Instant::now();

    while running.load(Ordering::SeqCst) {
        let application_lock = if Privilege::is_root() {
            match ApplicationLock::acquire(config_path) {
                Ok(lock) => Some(lock),
                Err(e) => {
                    eprintln!("Application busy or lock unavailable: {e}");
                    sleep_interruptibly(&running, Duration::from_secs(2));
                    continue;
                }
            }
        } else {
            None
        };
        match Config::load_from(config_path) {
            Ok(updated) => {
                if updated != *config {
                    auto_engine = AutoEngine::new(updated.active_mode);
                    retry_after = std::time::Instant::now();
                }
                *config = updated;
                if advisor_config != config.auto {
                    ai_feedback.reconfigure(&config.auto);
                    advisor_config = config.auto.clone();
                }
            }
            Err(e) => {
                eprintln!("Skipping tuning: {e}");
                sleep_interruptibly(&running, Duration::from_secs(2));
                continue;
            }
        }
        if config.active_mode == Mode::Auto {
            if !was_auto {
                auto_engine = AutoEngine::new(Mode::Active);
                retry_after = std::time::Instant::now();
            }
            auto_engine.set_turbo_available(config.turbo_available());
            let state = controller.read_state();
            let mut decision: AutoDecision = if Privilege::is_root() {
                auto_engine.evaluate(&state, &config.auto)
            } else {
                auto_engine.recommend(&state, &config.auto)
            };
            if last_recommendation != Some(decision.target_mode) {
                println!(
                    "{} Auto recommendation: {} ({})",
                    chrono_now(),
                    decision.target_mode,
                    decision.reason
                );
                last_recommendation = Some(decision.target_mode);
            }
            if Privilege::is_root() && decision.changed && std::time::Instant::now() >= retry_after
            {
                match apply_concrete_mode(decision.target_mode, config) {
                    Ok(()) => auto_engine.mark_applied(decision.target_mode),
                    Err(e) => {
                        eprintln!("Profile application failed: {e}");
                        retry_after = std::time::Instant::now() + Duration::from_secs(30);
                    }
                }
            }
            // Optional network work cannot hold the hardware/configuration lock.
            drop(application_lock);
            ai_feedback.annotate(&state, &mut decision, auto_engine.cpu_usage());
            if decision.reason.contains("AI-подсказка:") {
                println!("{} {}", chrono_now(), decision.reason);
            }
        } else {
            last_recommendation = None;
            drop(application_lock);
        }
        was_auto = config.active_mode == Mode::Auto;
        sleep_interruptibly(
            &running,
            Duration::from_secs(config.auto.poll_interval_secs),
        );
    }
    println!("Daemon stopped; hardware settings were not restored.");
    Ok(())
}

fn sleep_interruptibly(running: &AtomicBool, duration: Duration) {
    let deadline = std::time::Instant::now() + duration;
    while running.load(Ordering::SeqCst) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

fn chrono_now() -> String {
    let now = std::time::SystemTime::now();
    let duration = now
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs();
    let hours = (secs / 3600) % 24;
    let mins = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, s)
}

fn print_apply_report(mode: &Mode, report: &ApplyReport) {
    println!(
        "\n{} {}",
        mode.icon(),
        format!("Профиль: {}", mode).bold().underline()
    );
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

fn print_status(config: &Config) -> Result<(), String> {
    match write_status(config, std::io::stdout().lock()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(|e| format!("Cannot print status: {e}")),
    }
}

fn write_status(config: &Config, mut output: impl std::io::Write) -> std::io::Result<()> {
    macro_rules! line {
        ($($args:tt)*) => { writeln!(output, $($args)*)? };
    }
    let controller = HardwareController::new();
    let state = controller.read_state();

    line!("{}", "\n⚡ ZENFLOW — Статус системы".cyan().bold());
    let eligibility = calibration::status_for(config, Privilege::is_root());

    if config.active_mode == Mode::Auto {
        let mut auto_engine = AutoEngine::new(Mode::Chill);
        auto_engine.set_turbo_available(eligibility.turbo_available);
        auto_engine.warm_up();
        let decision = auto_engine.evaluate(&state, &config.auto);
        line!(
            "Настроен: {} {} ➔ Рекомендация (не подтверждение применения): {} {} ({})\n",
            Mode::Auto.icon(),
            "Auto (Умный)".cyan().bold(),
            decision.target_mode.icon(),
            decision.target_mode.to_string().bold(),
            decision.reason.italic()
        );
    } else {
        line!(
            "Настроенный режим (не подтверждение применения): {} {} ({})\n",
            config.active_mode.icon(),
            config.active_mode.to_string().bold(),
            config.active_mode.description()
        );
    }

    if !eligibility.turbo_available && matches!(config.active_mode, Mode::Auto | Mode::Turbo) {
        line!("🔒 {}\n", eligibility.turbo_reason.yellow());
    }

    // CPU
    line!("{}", "💻 Процессор (CPU):".bold());
    line!("  Модель:       {}", state.cpu.model);
    line!(
        "  Governor:     {} (драйвер: {})",
        state.cpu.current_governor.yellow().bold(),
        state.cpu.scaling_driver
    );
    line!("  Ср. частота:  {:.0} MHz", state.cpu.avg_freq_mhz);
    if let Some(temp) = state.cpu.temperature_c {
        line!("  Температура:  {:.1}°C", temp);
    }

    // GPU
    line!("{}", "\n🎮 Видеокарта:".bold());
    if let Some(gpu) = state.gpu {
        line!("  Модель:       {}", gpu.name);
        line!(
            "  Питание:      {:.1}W / Лимит: {:.0}W (Мин: {:.0}W, Макс: {:.0}W)",
            gpu.power_draw_w,
            gpu.power_limit_w,
            gpu.power_min_limit_w,
            gpu.power_max_limit_w
        );
        line!(
            "  Температура:  {:.1}°C (Вентилятор: {})",
            gpu.temperature_c,
            gpu.fan_speed_percent
                .map(|v| format!("{v}%"))
                .unwrap_or_else(|| "unknown".into())
        );
        line!(
            "  Загрузка GPU: {}% (Видеопамять: {}% - {:.2}G/{:.2}G)",
            gpu.util_gpu_percent,
            gpu.util_mem_percent,
            gpu.memory_used_mb as f32 / 1024.0,
            gpu.memory_total_mb as f32 / 1024.0
        );
        line!(
            "  Частоты:      Чип {} MHz, Память {} MHz",
            gpu.clock_graphics_mhz,
            gpu.clock_memory_mhz
        );
        if let Some(offset) = gpu.core_offset_mhz {
            line!("  Core offset:  {offset:+} MHz");
        }
        line!(
            "  Persistence:  {}",
            match gpu.persistence_mode {
                Some(true) => "Включен (ON)".green(),
                Some(false) => "Выключен (OFF)".normal(),
                None => "Не поддерживается".normal(),
            }
        );
    } else if let Some(intel) = state.intel {
        line!("  {intel}");
    } else if let Some(error) = state.gpu_error {
        line!("  GPU telemetry unavailable: {error}");
    } else {
        line!("  Supported GPU telemetry unavailable");
    }

    // Memory
    let mem = state.memory;
    line!("{}", "\n💾 Оперативная память:".bold());
    line!(
        "  RAM:  {:.2} GB / {:.2} GB ({:.0}% занято, доступно: {:.2} GB)",
        mem.used_mb as f32 / 1024.0,
        mem.total_mb as f32 / 1024.0,
        (mem.used_mb as f32 / mem.total_mb.max(1) as f32) * 100.0,
        mem.available_mb as f32 / 1024.0
    );
    line!(
        "  SWAP: {:.2} GB / {:.2} GB",
        mem.swap_used_mb as f32 / 1024.0,
        mem.swap_total_mb as f32 / 1024.0
    );
    writeln!(output)
}

fn print_hyprland_config() {
    println!(
        "{}",
        "🪟 Интеграция Zenflow с Hyprland & Waybar".cyan().bold()
    );
    println!("\n1. Добавьте хоткеи в ~/.config/hypr/hyprland.conf:");
    println!(
        "{}",
        "----------------------------------------------------".bright_black()
    );
    println!(
        "# Monitor selections only; hardware application requires a reviewed root-owned installation."
    );
    println!("bind = $mainMod, F1, exec, zenflow select chill");
    println!("bind = $mainMod, F2, exec, zenflow select active");
    println!("bind = $mainMod, F3, exec, zenflow select turbo");
    println!("bind = $mainMod, F4, exec, zenflow select auto");
    println!("bind = $mainMod, F5, exec, kitty -e zenflow tui");
    println!(
        "{}",
        "----------------------------------------------------".bright_black()
    );

    println!("\n2. Модуль для Waybar (~/.config/waybar/config.jsonc):");
    println!(
        "{}",
        "----------------------------------------------------".bright_black()
    );
    println!(
        r#""custom/zenflow": {{
    "exec": "zenflow waybar --watch",
    "restart-interval": 5,
    "exec-on-event": false,
    "return-type": "json",
    "format": "{{}}",
    "tooltip": true,
    "on-click": "kitty -e zenflow tui",
    "on-click-right": "kitty --class zenflow -e zenflow auto-panel"
}}"#
    );
    println!(
        "{}",
        "----------------------------------------------------".bright_black()
    );
    println!("Add custom/zenflow to modules-right. Do not set interval or signal for --watch.");
    println!(
        "\nOptional style.css rules:\n#custom-zenflow.chill, #custom-zenflow.recommended-chill {{ color: #9ece6a; }}\n#custom-zenflow.active, #custom-zenflow.recommended-active {{ color: #7dcfff; }}\n#custom-zenflow.turbo, #custom-zenflow.recommended-turbo {{ color: #ffb86c; }}\n#custom-zenflow.error {{ color: #f7768e; }}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_without_frequency_policies_signals_monitor_only() {
        let dir = std::env::temp_dir().join(format!("zenflow-empty-cpu-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let status = generate_config(&dir);
        std::fs::remove_dir(dir).unwrap();
        assert_eq!(status, ExitCode::from(3));
    }

    #[test]
    fn failed_application_never_persists_or_changes_selection() {
        let mut config = Config::default();
        let result = select_mode_with(
            &mut config,
            Path::new("/dev/null/not-a-config"),
            Mode::Auto,
            Mode::Turbo,
            || Err("GPU rejected profile".into()),
        );
        assert_eq!(result, Err("GPU rejected profile".into()));
        assert_eq!(config.active_mode, Mode::Active);
    }

    #[test]
    fn auto_selection_survives_a_successful_concrete_application() {
        if Privilege::is_root() {
            return;
        } // Root must not load/save user-owned fixtures.
        let dir = std::env::temp_dir().join(format!("zenflow-selection-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut config = Config::default();
        select_mode_with(&mut config, &path, Mode::Auto, Mode::Chill, || Ok(())).unwrap();
        assert_eq!(config.active_mode, Mode::Auto);
        assert_eq!(Config::load_from(&path).unwrap().active_mode, Mode::Auto);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn invalid_config_blocks_application() {
        let mut config = Config::default();
        config.auto.poll_interval_secs = 0;
        let result = select_mode_with(
            &mut config,
            Path::new("/dev/null/not-a-config"),
            Mode::Turbo,
            Mode::Turbo,
            || panic!("Must not apply invalid config"),
        );
        assert!(result.is_err());
    }
}
