use crate::privilege::Privilege;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};

pub struct ServiceManager;

impl ServiceManager {
    fn service_path() -> Result<PathBuf, String> {
        ensure_user()?;
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .filter(|p| p.is_absolute())
            .ok_or("An absolute HOME or XDG_CONFIG_HOME is required")?;
        Ok(base.join("systemd").join("user").join("zenflow.service"))
    }

    pub fn install() -> Result<(), String> {
        let path = Self::service_path()?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let unit_content = unit_content(&exe)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        fs::write(&path, unit_content)
            .map_err(|e| format!("Не удалось создать unit файл: {}", e))?;
        run_install_actions(systemctl)?;
        println!(
            "User monitoring service installed: {} (no tuning privileges granted)",
            path.display()
        );
        Ok(())
    }

    pub fn status() -> Result<(), String> {
        systemctl(&["status", "zenflow.service"])
    }

    pub fn stop() -> Result<(), String> {
        systemctl(&["stop", "zenflow.service"])?;
        println!("User service stopped");
        Ok(())
    }

    pub fn start() -> Result<(), String> {
        systemctl(&["start", "zenflow.service"])?;
        println!("User monitoring service started");
        Ok(())
    }

    pub fn uninstall() -> Result<(), String> {
        let path = Self::service_path()?;
        systemctl(&["stop", "zenflow.service"])?;
        systemctl(&["disable", "zenflow.service"])?;
        if path.exists() {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        systemctl(&["daemon-reload"])?;
        println!("User service uninstalled");
        Ok(())
    }
}

fn ensure_user() -> Result<(), String> {
    if Privilege::is_root() {
        Err("User service management must run unprivileged; root installation needs separate administrator review".into())
    } else {
        Ok(())
    }
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    ensure_user()?;
    let result = Command::new("/usr/bin/systemctl")
        .args(["--user", "--no-pager"])
        .args(args)
        .status();
    check_status(result, args[0])
}

fn check_status(result: std::io::Result<ExitStatus>, action: &str) -> Result<(), String> {
    let status = result.map_err(|e| format!("Cannot run systemctl {action}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("systemctl {action} failed: {status}"))
    }
}

fn run_install_actions(mut run: impl FnMut(&[&str]) -> Result<(), String>) -> Result<(), String> {
    run(&["daemon-reload"])?;
    run(&["enable", "zenflow.service"])?;
    run(&["restart", "zenflow.service"])
}

fn unit_content(executable: &Path) -> Result<String, String> {
    let text = executable.to_str().ok_or("Executable path must be UTF-8")?;
    if !executable.is_absolute() || text.chars().any(char::is_control) {
        return Err("Executable path must be absolute and contain no control characters".into());
    }
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    Ok(format!(
        "[Unit]\nDescription=Zenflow workload monitor\nAfter=graphical-session.target\n\n[Service]\nType=simple\nExecStart=\"{escaped}\" daemon\nNoNewPrivileges=yes\nUMask=0077\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn lifecycle_failure_is_not_reported_as_success() {
        assert!(check_status(Ok(ExitStatus::from_raw(0)), "start").is_ok());
        assert!(
            check_status(Ok(ExitStatus::from_raw(256)), "start")
                .unwrap_err()
                .contains("start")
        );
        assert!(check_status(Err(std::io::Error::other("fixture spawn error")), "start").is_err());
    }

    #[test]
    fn failed_reload_prevents_enable_and_restart() {
        let mut seen = Vec::new();
        let result = run_install_actions(|args| {
            seen.push(args.join(" "));
            Err("fixture failure".into())
        });
        assert!(result.is_err());
        assert_eq!(seen, vec!["daemon-reload"]);
    }

    #[test]
    fn unit_quotes_literal_paths_and_refuses_newlines() {
        let unit = unit_content(Path::new("/home/a path/%u/$tool\"name")).unwrap();
        assert!(unit.contains("ExecStart=\"/home/a path/%%u/$$tool\\\"name\" daemon"));
        assert!(unit.contains("NoNewPrivileges=yes"));
        assert!(unit_content(Path::new("/tmp/bad\npath")).is_err());
    }
}
