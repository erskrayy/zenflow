use std::process::Command;

pub struct Privilege;

impl Privilege {
    pub fn is_root() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    pub fn can_sudo_without_password() -> bool {
        Command::new("sudo")
            .args(["-n", "true"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    pub fn has_privileges() -> bool {
        Self::is_root() || Self::can_sudo_without_password()
    }

    pub fn run_with_sudo(args: &[&str]) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = Command::new("sudo");
        cmd.arg(exe);
        for arg in args {
            cmd.arg(arg);
        }

        let status = cmd.status().map_err(|e| format!("Ошибка вызова sudo: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err("Команда sudo завершилась с ошибкой".into())
        }
    }

    pub fn generate_sudoers_rule() -> String {
        let username = std::env::var("USER").unwrap_or_else(|_| "username".into());
        let current_exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "/usr/local/bin/zenflow".into());

        format!(
            "# Правило для мгновенного переключения профилей zenflow без ввода пароля\n\
             {} ALL=(ALL) NOPASSWD: {}\n",
            username, current_exe
        )
    }
}
