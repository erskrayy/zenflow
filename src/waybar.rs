use crate::auto::AutoEngine;
use crate::config::{Config, Mode};
use crate::hardware::HardwareController;
use serde_json::json;

pub fn output_waybar_json(config: &Config) {
    let controller = HardwareController::new();
    let state = controller.read_state();

    let (active_name, class_name, reason) = if config.active_mode == Mode::Auto {
        let mut auto_engine = AutoEngine::new(Mode::Active);
        let decision = auto_engine.evaluate(&state, &config.auto);
        (
            format!("{} {}", decision.target_mode.icon(), decision.target_mode),
            match decision.target_mode {
                Mode::Chill => "chill",
                Mode::Active => "active",
                Mode::Turbo => "turbo",
                Mode::Auto => "auto",
            },
            decision.reason,
        )
    } else {
        (
            format!("{} {}", config.active_mode.icon(), config.active_mode),
            match config.active_mode {
                Mode::Chill => "chill",
                Mode::Active => "active",
                Mode::Turbo => "turbo",
                Mode::Auto => "auto",
            },
            config.active_mode.description().to_string(),
        )
    };

    let cpu_temp = state.cpu.temperature_c.unwrap_or(0.0);
    let gpu_power = state.gpu.as_ref().map(|g| g.power_draw_w).unwrap_or(0.0);
    let gpu_temp = state.gpu.as_ref().map(|g| g.temperature_c).unwrap_or(0.0);
    let gpu_util = state.gpu.as_ref().map(|g| g.util_gpu_percent).unwrap_or(0);

    let text = format!("⚡ {}", active_name);
    let tooltip = format!(
        "Zenflow Optimizer\n\
         Режим: {}\n\
         Статус: {}\n\
         CPU: {:.1}°C | {:.0} MHz\n\
         GPU: {:.1}W | {:.1}°C ({}%)",
        active_name, reason, cpu_temp, state.cpu.avg_freq_mhz, gpu_power, gpu_temp, gpu_util
    );

    let output = json!({
        "text": text,
        "tooltip": tooltip,
        "class": class_name,
        "alt": class_name
    });

    println!("{}", output);
}
