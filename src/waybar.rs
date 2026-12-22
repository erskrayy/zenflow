use crate::auto::AutoEngine;
use crate::config::{Config, Mode};
use crate::hardware::{HardwareController, HardwareState};
use crate::privilege::Privilege;
use serde_json::json;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

pub fn output_waybar_json(config: &Config) {
    let mut engine = AutoEngine::new(Mode::Active);
    engine.warm_up();
    let controller = HardwareController::new();
    let state = controller.read_state();
    println!(
        "{}",
        frame(config, &state, &mut engine, &Config::config_path())
    );
}

/// Waybar owns this child's lifetime. A closed stdout ends the monitor cleanly.
pub fn watch(path: &Path) -> Result<(), String> {
    // Workspace helpers may match our `waybar` subcommand as a process name and
    // send the panel's SIGRTMIN+8 refresh signal here too. The producer already
    // refreshes itself; this notification must not terminate its stable history.
    if unsafe { libc::signal(libc::SIGRTMIN() + 8, libc::SIG_IGN) } == libc::SIG_ERR {
        return Err(format!(
            "Cannot ignore panel refresh signal: {}",
            io::Error::last_os_error()
        ));
    }
    let controller = HardwareController::new();
    let mut engine = AutoEngine::new(Mode::Active);
    let mut previous = None;
    loop {
        let (output, delay) = match Config::load_from(path) {
            Ok(config) => {
                if previous.as_ref().is_some_and(|old| old != &config) {
                    engine = AutoEngine::new(Mode::Active);
                    engine.warm_up();
                }
                let state = controller.read_state();
                let output = frame(&config, &state, &mut engine, path);
                let delay = Duration::from_secs(config.auto.poll_interval_secs.min(5));
                previous = Some(config);
                (output, delay)
            }
            Err(error) => {
                // Do not keep presenting a stale mode after an invalid live reload.
                engine = AutoEngine::new(Mode::Active);
                previous = None;
                (
                    json!({"text": "⚡ Zenflow !", "tooltip": escape_markup(&error),
                    "class": ["error"], "application": "unknown"}),
                    Duration::from_secs(2),
                )
            }
        };
        let result = {
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "{output}").and_then(|_| stdout.flush())
        };
        if let Err(error) = result {
            return if error.kind() == io::ErrorKind::BrokenPipe {
                Ok(())
            } else {
                Err(error.to_string())
            };
        }
        std::thread::sleep(delay);
    }
}

fn frame(
    config: &Config,
    state: &HardwareState,
    engine: &mut AutoEngine,
    path: &Path,
) -> serde_json::Value {
    let eligibility = crate::calibration::status_for(config, Privilege::is_root());
    engine.set_turbo_available(eligibility.turbo_available);
    let decision = engine.recommend(state, &config.auto);
    let recommendation = if config.active_mode == Mode::Auto
        && engine.cpu_usage().is_some()
        && state.gpu_error.is_none()
    {
        Some((decision.target_mode, decision.reason))
    } else {
        None
    };
    status_json(
        config,
        state,
        recommendation,
        engine.cpu_usage(),
        path,
        &eligibility,
    )
}

fn status_json(
    config: &Config,
    state: &HardwareState,
    recommendation: Option<(Mode, String)>,
    cpu_usage: Option<f32>,
    source: &Path,
    eligibility: &crate::calibration::Status,
) -> serde_json::Value {
    let mode = config.active_mode;
    let class_name = match mode {
        Mode::Chill => "chill",
        Mode::Active => "active",
        Mode::Turbo => "turbo",
        Mode::Auto => "auto",
    };
    let locked = mode == Mode::Turbo && !eligibility.turbo_available;
    let indicator = if locked { "turbo-locked" } else { class_name };
    let mut classes = vec![indicator.to_string()];
    let mut label = mode.to_string();
    if locked {
        label.push_str(" 🔒");
    }
    if let Some((target, _)) = &recommendation {
        label = format!("Auto→{target}");
        classes.push(format!(
            "recommended-{}",
            target.to_string().to_ascii_lowercase()
        ));
    }
    if state.gpu_error.is_some() {
        classes.push("error".into());
    }
    if cpu_usage.is_none() {
        classes.push("warming".into());
    }
    let application = if Privilege::is_root() {
        "unconfirmed"
    } else {
        "monitor-only"
    };
    classes.push(application.into());
    let gpu_label = state
        .gpu
        .as_ref()
        .map(|g| format!("{:.0}W", g.power_draw_w))
        .unwrap_or_else(|| "GPU —".into());
    let text = format!("⚡ {label} · {gpu_label}");
    let recommended_mode = recommendation
        .as_ref()
        .map(|(m, _)| m.to_string().to_ascii_lowercase());
    let reason = recommendation
        .map(|(mode, reason)| format!("recommendation: {mode} ({reason}); not confirmed applied"))
        .unwrap_or_else(|| {
            if locked {
                eligibility.turbo_reason.clone()
            } else if mode == Mode::Auto {
                "Auto: collecting telemetry or paused; application not confirmed".into()
            } else {
                "Configured selection; application not confirmed by this monitor".into()
            }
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
                state.gpu_error.as_deref().unwrap_or("GPU unavailable")
            )
        });
    let cpu_load = cpu_usage
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "unknown".into());
    let monitor = if Privilege::is_root() {
        "Read-only widget; applied hardware state unconfirmed"
    } else {
        "Только мониторинг (monitor only): настройки железа не применяются"
    };
    let tooltip = escape_markup(&format!(
        "Zenflow\nconfigured: {mode}\n{reason}\n{monitor}\nCPU: {cpu_load} | {cpu_temp} | {:.0} MHz\nGPU: {gpu_status}\nRAM: {:.1}/{:.1} GB\nConfig: {}\nЛКМ: панель · ПКМ: выбрать Auto для мониторинга",
        state.cpu.avg_freq_mhz,
        state.memory.used_mb as f32 / 1024.0,
        state.memory.total_mb as f32 / 1024.0,
        source.display()
    ));
    json!({
        "text": text,
        "tooltip": tooltip,
        "class": classes,
        "alt": indicator,
        "turbo_available": eligibility.turbo_available,
        "turbo_reason": eligibility.turbo_reason,
        "configured_mode": class_name,
        "recommended_mode": recommended_mode,
        "application": application,
        "cpu_usage": cpu_usage
    })
}

fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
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
            intel: None,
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
            None,
            Path::new("/fixture/config.toml"),
            &crate::calibration::Status {
                turbo_available: true,
                turbo_reason: "verified".into(),
            },
        );
        assert_eq!(output["configured_mode"], "auto");
        assert_eq!(output["recommended_mode"], "turbo");
        assert!(output["text"].as_str().unwrap().contains("Auto"));
        assert!(output["text"].as_str().unwrap().contains("Auto→Turbo"));
        let tooltip = output["tooltip"].as_str().unwrap();
        assert!(tooltip.contains("recommendation: Turbo"));
        assert!(tooltip.contains("CPU: unknown"));
        assert!(tooltip.contains("GPU: unknown"));
    }
}
