use colored::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub struct ServiceManager;

impl ServiceManager {
    fn service_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home)
            .join(".config")
            .join("systemd")
            .join("user")
            .join("zenflow.service")
    }

    pub fn install() -> Result<(), String> {
        let path = Self::service_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "%h/.local/bin/zenflow".into());

        let unit_content = format!(
            "[Unit]\n\
             Description=Zenflow System Optimizer Background Daemon\n\
             After=graphical-session.target\n\n\
             [Service]\n\
             Type=simple\n\
             ExecStart={} daemon\n\
             Restart=always\n\
             RestartSec=3\n\n\
             [Install]\n\
             WantedBy=default.target\n",
            exe
        );

        fs::write(&path, unit_content).map_err(|e| format!("Не удалось создать unit файл: {}", e))?;
        println!("{} Создан юнит: {}", "✔".green(), path.display());

        let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
        let _ = Command::new("systemctl").args(["--user", "enable", "zenflow"]).status();
        let status = Command::new("systemctl").args(["--user", "restart", "zenflow"]).status();

        match status {
            Ok(s) if s.success() => {
                println!("{} Демон zenflow успешно активирован и запущен через systemd user!", "✔".green().bold());
                println!("Проверить статус: {}", "systemctl --user status zenflow".cyan());
                Ok(())
            }
            _ => Err("Не удалось запустить systemd сервис. Проверьте systemctl --user status zenflow".into()),
        }
    }

    pub fn status() {
        let _ = Command::new("systemctl")
            .args(["--user", "status", "zenflow"])
            .status();
    }

    pub fn stop() {
        let _ = Command::new("systemctl")
            .args(["--user", "stop", "zenflow"])
            .status();
        println!("{} Сервис zenflow остановлен", "✔".green());
    }

    pub fn start() {
        let _ = Command::new("systemctl")
            .args(["--user", "start", "zenflow"])
            .status();
        println!("{} Сервис zenflow запущен", "✔".green());
    }

    pub fn uninstall() {
        let _ = Command::new("systemctl")
            .args(["--user", "stop", "zenflow"])
            .status();
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "zenflow"])
            .status();
        let path = Self::service_path();
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
        println!("{} Сервис zenflow успешно удален", "✔".green());
    }
}
