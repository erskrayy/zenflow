pub struct Privilege;

impl Privilege {
    pub fn is_root() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    pub fn can_sudo_without_password() -> bool {
        false
    }

    pub fn has_privileges() -> bool {
        Self::is_root() || Self::can_sudo_without_password()
    }

    pub fn run_with_sudo(args: &[&str]) -> Result<(), String> {
        let _ = args;
        Err("Automatic privilege elevation is disabled; restart Zenflow as root to apply hardware changes.".into())
    }

    pub fn installation_guidance() -> &'static str {
        "Zenflow does not elevate privileges automatically. Hardware application requires an administrator-reviewed, root-owned executable and protected parent directories, trusted system dependencies and /etc/zenflow/config.toml. Never authorize a user-writable project/build binary. See README.md for installation design and acceptance steps; no authorization policy or service is installed by setup."
    }
}
