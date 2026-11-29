use crate::auto::AutoEngine;
use crate::config::{Config, Mode};
use crate::hardware::{HardwareController, HardwareState};
use serde_json::json;

pub fn output_waybar_json(config: &Config) {
    let controller = HardwareController::new();
    let state = controller.read_state();

    let recommendation = if config.active_mode == Mode::Auto {
        let mut auto_engine = AutoEngine::new(Mode::Active);
        let decision = auto_engine.evaluate(&state, &config.auto);
        Some((decision.target_mode, decision.reason))
    } else {
        None
    };
    println!("{}", status_json(config, &state, recommendation));
}

fn status_json(
    config: &Config,
    state: &HardwareState,
    recommendation: Option<(Mode, String)>,
) -> serde_json::Value {
    let mode = config.active_mode;
    let class_name = match mode {
        Mode::Chill => "chill",
        Mode::Active => "active",
        Mode::Turbo => "turbo",
        Mode::Auto => "auto",
    };
    let text = format!("⚡ {} {}", mode.icon(), mode);
    let reason = recommendation
        .map(|(mode, reason)| format!("recommendation: {mode} ({reason}); not confirmed applied"))
        .unwrap_or_else(|| {
            "Configured selection; application not confirmed by this monitor".into()
        });
    let cpu_temp = state
        .cpu
        .temperature_c
        .map(|t| format!("{t:.1}°C"))
        .unwrap_or_else(|| "unknown".into());
    let gpu_status = state
        .gpu
        .as_ref()
        .map(|g| {
            format!(
                "{:.1}W | {:.1}°C ({}%)",
                g.power_draw_w, g.temperature_c, g.util_gpu_percent
            )
        })
        .unwrap_or_else(|| {
            format!(
                "unknown ({})",
                state.gpu_error.as_deref().unwrap_or("NVIDIA unavailable")
            )
        });
    let tooltip = format!(
        "Zenflow\nconfigured: {mode}\n{reason}\nCPU: {cpu_temp} | {:.0} MHz\nGPU: {gpu_status}",
        state.cpu.avg_freq_mhz
    );
    json!({
        "text": text,
        "tooltip": tooltip,
        "class": class_name,
        "alt": class_name
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_recommendation_does_not_replace_the_configured_mode() {
        let config = Config {
            active_mode: Mode::Auto,
            ..Config::default()
        };
        let state = HardwareState {
            cpu: crate::hardware::cpu::CpuInfo {
                model: "fixture".into(),
                core_count: 1,
                thread_count: 1,
                current_governor: "unknown".into(),
                available_governors: vec![],
                avg_freq_mhz: 0.0,
                core_freqs_mhz: vec![],
                temperature_c: None,
                scaling_driver: "fixture".into(),
                epp: None,
            },
            gpu: None,
            gpu_error: None,
            memory: crate::hardware::memory::MemoryInfo {
                total_mb: 1,
                used_mb: 0,
                available_mb: 1,
                swap_total_mb: 0,
                swap_used_mb: 0,
            },
        };
        let output = status_json(
            &config,
            &state,
            Some((Mode::Turbo, "synthetic workload".into())),
        );
        assert_eq!(output["class"], "auto");
        assert!(output["text"].as_str().unwrap().contains("Auto"));
        assert!(!output["text"].as_str().unwrap().contains("Turbo"));
        let tooltip = output["tooltip"].as_str().unwrap();
        assert!(tooltip.contains("recommendation: Turbo"));
        assert!(tooltip.contains("CPU: unknown"));
        assert!(tooltip.contains("GPU: unknown"));
    }
}
