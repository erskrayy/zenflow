use crate::config::Mode;
use std::process::Command;

pub struct Notifier;

impl Notifier {
    pub fn notify_manual_switch(mode: Mode, reason: &str) {
        // Never launch a desktop command through root's inherited environment.
        if crate::privilege::Privilege::is_root() {
            return;
        }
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

        // Totally silent, low priority notification
        let _ = Command::new("notify-send")
            .args([
                "-a",
                "Zenflow",
                "-i",
                icon,
                "-u",
                "low",
                "-h",
                "boolean:suppress-sound:true",
                "-h",
                "string:sound-name:",
                "-t",
                "2500",
                title,
                &body,
            ])
            .output();
    }
}
