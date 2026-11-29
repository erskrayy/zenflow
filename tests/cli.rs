//! These tests execute only read-only CLI branches with isolated configuration.
//! No profile application, service action, sudo or hardware mutation is permitted.
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "zenflow-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_zenflow"))
            .args(args)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join(".config"))
            .env("PATH", &self.0) // No external commands, including NVIDIA or sudo.
            .output()
            .unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Only the unique directory this test created, never a user path.
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn informational_commands_do_not_create_configuration() {
    let sandbox = Sandbox::new();
    for args in [
        vec!["--help"],
        vec!["--version"],
        vec!["setup"],
        vec!["hyprland"],
    ] {
        let result = sandbox.run(&args);
        assert!(
            result.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn setup_explains_installation_without_generating_a_sudo_policy() {
    let sandbox = Sandbox::new();
    let result = sandbox.run(&["setup"]);
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(!text.contains("NOPASSWD:"));
    assert!(text.contains("root-owned"));
}

#[test]
fn malformed_configuration_is_reported_and_preserved() {
    // Privileged execution deliberately ignores user configuration.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    let directory = sandbox.0.join(".config/zenflow");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("config.toml");
    let invalid = "active_mode = [malformed\n";
    fs::write(&path, invalid).unwrap();
    let result = sandbox.run(&["waybar"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Invalid configuration"));
    assert_eq!(fs::read_to_string(path).unwrap(), invalid);
    assert!(result.stdout.is_empty());
}

#[test]
fn waybar_is_valid_json_without_creating_configuration() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    let result = sandbox.run(&["waybar"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(value["text"].is_string());
    assert!(value["tooltip"].as_str().unwrap().contains("configured"));
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn status_distinguishes_gpu_query_failure_from_absence() {
    // Root intentionally ignores PATH; never allow this fixture to query a real GPU.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let executable = sandbox.0.join("nvidia-smi");
    // This executable only prints a malformed record; no system commands or writes.
    fs::write(
        &executable,
        "#!/bin/sh\nprintf '%s\\n' 'malformed synthetic telemetry'\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let result = sandbox.run(&["status"]);
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(text.contains("NVIDIA telemetry unavailable: Malformed NVIDIA record"));
    assert!(!text.contains("NVIDIA GPU не обнаружен"));
    assert!(!sandbox.0.join(".config").exists());
}
