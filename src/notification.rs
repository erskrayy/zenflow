use crate::config::Mode;
use std::process::Command;

pub struct Notifier;

impl Notifier {
    pub fn notify_mode_change(mode: Mode, reason: &str) {
        let (title, icon) = match mode {
            Mode::Chill => ("🍃 Zenflow — Chill", "weather-clear"),
            Mode::Active => ("🎮 Zenflow — Active", "applications-games"),
            Mode::Turbo => ("🚀 Zenflow — Turbo Boost", "preferences-system-performance"),
            Mode::Auto => ("🤖 Zenflow — Auto Mode", "system-run"),
        };

        let body = if reason.is_empty() {
            mode.description().to_string()
        } else {
            format!("{}\nПричина: {}", mode.description(), reason)
        };

        let _ = Command::new("notify-send")
            .args(["-a", "Zenflow", "-i", icon, title, &body])
            .output();
    }
}
