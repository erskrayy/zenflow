//! These tests execute only read-only CLI branches with isolated configuration.
//! No profile application, service action, sudo or hardware mutation is permitted.
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn calibration_help_documents_explicit_unprivileged_bounded_workload() {
    let sandbox = Sandbox::new();
    let result = sandbox.run(&["calibrate", "--help"]);
    assert!(result.status.success());
    let text = String::from_utf8(result.stdout).unwrap();
    for flag in [
        "--status",
        "--as-user",
        "--timeout-secs",
        "--repeats",
        "--ai",
        "--builtin",
    ] {
        assert!(text.contains(flag), "missing {flag}");
    }
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn builtin_calibration_is_explicit_and_still_requires_authorization() {
    let sandbox = Sandbox::new();
    for args in [
        vec!["calibrate", "--builtin", "--status"],
        vec![
            "calibrate",
            "--builtin",
            "--as-user",
            "1000",
            "--",
            "/bin/true",
        ],
    ] {
        let result = sandbox.run(&args);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("cannot be used"));
    }
    if unsafe { libc::geteuid() } != 0 {
        let result = sandbox.run(&["calibrate", "--builtin", "--as-user", "1000"]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("requires an explicitly authorized")
        );
    }
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn uncalibrated_turbo_selection_is_rejected_without_saving() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    let result = sandbox.run(&["select", "turbo"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("calibrat"));
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn calibration_status_is_system_scoped_even_with_broken_user_configuration() {
    let sandbox = Sandbox::new();
    let directory = sandbox.0.join(".config/zenflow");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("config.toml");
    fs::write(&path, "[broken user config\n").unwrap();
    for args in [
        vec!["calibrate", "--status", "--json"],
        vec!["status", "--json"],
    ] {
        let output = sandbox.run(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(value["turbo_available"].is_boolean());
        assert!(!value["turbo_reason"].as_str().unwrap().trim().is_empty());
    }
    assert_eq!(fs::read_to_string(path).unwrap(), "[broken user config\n");
}

#[test]
fn generated_configuration_is_toml_without_touching_user_files() {
    let sandbox = Sandbox::new();
    let result = sandbox.run(&["generate-config"]);
    if result.status.success() {
        let value: toml::Value =
            toml::from_str(&String::from_utf8(result.stdout).unwrap()).unwrap();
        assert_eq!(value["active_mode"].as_str(), Some("active"));
    } else {
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("No CPU frequency scaling policies")
        );
    }
    assert!(!sandbox.0.join(".config/zenflow/config.toml").exists());
}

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
            .env("XDG_CACHE_HOME", self.0.join(".cache"))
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
fn cached_update_only_reports_a_newer_valid_version() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    let dir = sandbox.0.join(".cache/zenflow");
    fs::create_dir_all(&dir).unwrap();
    for (tag, expected) in [
        ("v9.0.0-dev.10", "v9.0.0-dev.10"),
        ("v0.0.1", ""),
        ("v9.0.0;bad", ""),
    ] {
        fs::write(dir.join("release"), tag).unwrap();
        let result = sandbox.run(&["update-notice"]);
        assert!(result.status.success(), "{:?}", result.stderr);
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), expected);
    }
    fs::write(dir.join("release"), "v9.0.0").unwrap();
    fs::create_dir_all(sandbox.0.join(".config/zenflow")).unwrap();
    fs::write(sandbox.0.join(".config/zenflow/no-updates"), "").unwrap();
    assert!(sandbox.run(&["update-notice"]).stdout.is_empty());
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
        "{}: {}",
        result.status,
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
    assert!(text.contains("GPU telemetry unavailable: Malformed NVIDIA record"));
    assert!(!text.contains("NVIDIA GPU не обнаружен"));
    assert!(!sandbox.0.join(".config").exists());
}

#[test]
fn selecting_auto_is_a_monitor_preference_without_hardware_access() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    let selected = sandbox.run(&["select", "auto"]);
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    assert!(String::from_utf8_lossy(&selected.stdout).contains("monitor only"));
    let path = sandbox.0.join(".config/zenflow/config.toml");
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.contains("active_mode = \"auto\""));
    let output = sandbox.run(&["waybar"]);
    assert!(
        output.status.success(),
        "{}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["configured_mode"], "auto");
    assert_eq!(value["application"], "monitor-only");
    assert!(value["recommended_mode"].is_string());
    assert_eq!(fs::read_to_string(path).unwrap(), saved);
}

struct WatchChild(Child);

#[test]
fn daemon_config_reload_preserves_ai_request_cooldown() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, atomic::AtomicBool};

    let sandbox = Sandbox::new();
    assert!(sandbox.run(&["select", "auto"]).status.success());
    let path = sandbox.0.join(".config/zenflow/config.toml");
    let mut config: toml::Value = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    config["auto"]["poll_interval_secs"] = toml::Value::Integer(1);
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let stopped = Arc::new(AtomicBool::new(false));
    struct StopServer(Arc<AtomicBool>);
    impl Drop for StopServer {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let _stop = StopServer(stopped.clone());
    std::thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut bytes = [0; 8192];
                    let _ = stream.read(&mut bytes);
                    let body = r#"{"choices":[{"message":{"content":"chill"}}]}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    if tx.send(()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    let _child = WatchChild(
        Command::new(env!("CARGO_BIN_EXE_zenflow"))
            .arg("daemon")
            .env("HOME", &sandbox.0)
            .env("XDG_CONFIG_HOME", sandbox.0.join(".config"))
            .env("PATH", &sandbox.0)
            .env("ZENFLOW_AI_BASE_URL", format!("http://{address}"))
            .env("ZENFLOW_AI_MODEL", "fixture")
            .env("ZENFLOW_AI_KEY_ENV", "ZENFLOW_TEST_AI_KEY")
            .env("ZENFLOW_TEST_AI_KEY", "local-fixture-only")
            .env("NO_PROXY", "127.0.0.1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    rx.recv_timeout(Duration::from_secs(8))
        .expect("first advisory request");
    config["auto"]["chill_cpu_util"] = toml::Value::Integer(31);
    fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).is_err(),
        "an unrelated Auto setting must not permit another AI request within 60 seconds"
    );
}

impl Drop for WatchChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn watch_stream_recovers_from_invalid_config_and_reloads_selection() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let sandbox = Sandbox::new();
    assert!(sandbox.run(&["select", "auto"]).status.success());
    let path = sandbox.0.join(".config/zenflow/config.toml");
    let saved = fs::read_to_string(&path).unwrap();
    let mut child = WatchChild(
        Command::new(env!("CARGO_BIN_EXE_zenflow"))
            .args(["waybar", "--watch"])
            .env("HOME", &sandbox.0)
            .env("XDG_CONFIG_HOME", sandbox.0.join(".config"))
            .env("PATH", &sandbox.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let next = || -> serde_json::Value {
        let line = rx
            .recv_timeout(Duration::from_secs(8))
            .expect("watch must flush JSON lines");
        serde_json::from_str(&line).unwrap()
    };
    let first = next();
    assert_eq!(first["configured_mode"], "auto");
    assert_eq!(first["application"], "monitor-only");
    // Some desktop workspace helpers match argv[1] == "waybar" and send the
    // panel's refresh signal to this read-only producer as well as to Waybar.
    assert_eq!(
        unsafe { libc::kill(child.0.id() as i32, libc::SIGRTMIN() + 8) },
        0
    );
    let stable = next();
    assert!(stable["recommended_mode"].is_string());
    fs::write(&path, "[broken config\n").unwrap();
    let error = next();
    assert!(
        error["class"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "error")
    );
    fs::write(
        &path,
        saved.replace("active_mode = \"auto\"", "active_mode = \"turbo\""),
    )
    .unwrap();
    let recovered = next();
    assert_eq!(recovered["configured_mode"], "turbo");
    let available = recovered["turbo_available"].as_bool().unwrap();
    assert_eq!(
        recovered["text"].as_str().unwrap().contains('🔒'),
        !available
    );
    assert_eq!(
        recovered["alt"],
        if available { "turbo" } else { "turbo-locked" }
    );
    assert!(!recovered["turbo_reason"].as_str().unwrap().is_empty());
    assert!(recovered["recommended_mode"].is_null());
    assert_eq!(recovered["application"], "monitor-only");
}
