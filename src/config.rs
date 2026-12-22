use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Chill,
    Active,
    Turbo,
    Auto,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_clock_reset_requires_explicit_request() {
        let mut config = Config {
            active_mode: Mode::Chill,
            ..Config::default()
        };
        config.chill.gpu_lock_max_clock_mhz = Some(1500);
        config.active.gpu_reset_clocks = false;
        let active = config.get_profile(Mode::Active);
        assert_eq!(active.gpu_lock_max_clock_mhz, None);
        assert!(!active.gpu_reset_clocks);
        config.active.gpu_reset_clocks = true;
        assert!(config.get_profile(Mode::Active).gpu_reset_clocks);
    }

    #[test]
    fn portable_defaults_do_not_request_machine_specific_gpu_operations() {
        let config = Config::default();
        let value = toml::Value::try_from(&config).unwrap();
        for mode in ["chill", "active", "turbo"] {
            let profile = value[mode].as_table().unwrap();
            for key in [
                "gpu_power_limit_w",
                "gpu_lock_max_clock_mhz",
                "gpu_persistence",
                "cpu_epp",
                "cpu_max_freq_mhz",
            ] {
                assert!(
                    !profile.contains_key(key),
                    "portable {mode} unexpectedly sets {key}"
                );
            }
        }
    }

    fn capability_fixture(epp: bool) -> PathBuf {
        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "zenflow-capabilities-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for (index, governors) in [
            (0, "powersave performance schedutil"),
            (4, "powersave performance"),
        ] {
            let policy = root.join(format!("cpufreq/policy{index}"));
            fs::create_dir_all(&policy).unwrap();
            fs::write(policy.join("scaling_available_governors"), governors).unwrap();
            if epp {
                fs::write(
                    policy.join("energy_performance_available_preferences"),
                    "power balance_performance performance",
                )
                .unwrap();
                fs::write(policy.join("energy_performance_preference"), "performance").unwrap();
            }
        }
        root
    }

    #[test]
    fn generated_profiles_use_all_cpu_policies_and_arbitrary_gpu_range() {
        let root = capability_fixture(true);
        let config = Config::for_hardware(&root, Some((60.2, 200.8)), Some(150.0)).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(config.chill.gpu_power_limit_w, Some(61));
        assert_eq!(config.active.gpu_power_limit_w, Some(150));
        assert_eq!(config.turbo.gpu_power_limit_w, Some(200));
        assert_eq!(config.chill.cpu_governor, "powersave");
        assert_eq!(config.turbo.cpu_governor, "performance");
        assert_eq!(
            config.active.cpu_epp.as_deref(),
            Some("balance_performance")
        );
        config.validate().unwrap();
    }

    #[test]
    fn automatic_setup_keeps_cpu_controls_if_gpu_default_is_fractional() {
        let root = capability_fixture(false);
        let config = Config::detect_profiles(&root, Some((30.0, 95.0)), Some(62.5)).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(config.chill.cpu_governor, "powersave");
        assert_eq!(config.turbo.cpu_governor, "performance");
        for profile in [config.chill, config.active, config.turbo] {
            assert_eq!(profile.gpu_power_limit_w, None);
        }
    }

    #[test]
    fn generated_cpu_only_profiles_do_not_require_epp() {
        let root = capability_fixture(false);
        let config = Config::for_hardware(&root, None, None).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(config.active.cpu_epp, None);
        assert_eq!(config.active.gpu_power_limit_w, None);
        assert_eq!(config.turbo.cpu_governor, "performance");
    }

    #[test]
    fn advertised_epp_without_a_policy_interface_is_not_requested() {
        let root = capability_fixture(true);
        fs::remove_file(root.join("cpufreq/policy4/energy_performance_preference")).unwrap();
        let config = Config::for_hardware(&root, None, None).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(config.chill.cpu_epp, None);
        assert_eq!(config.active.cpu_epp, None);
        assert_eq!(config.turbo.cpu_epp, None);
    }

    #[test]
    fn omitted_gpu_keys_leave_gpu_unchanged_but_legacy_boolean_retains_reset() {
        let value = toml::Value::try_from(Config::default()).unwrap();
        for (persistence, expected_reset) in
            [(None, false), (Some(false), true), (Some(true), true)]
        {
            let mut profile = value["active"].clone();
            let table = profile.as_table_mut().unwrap();
            table.remove("gpu_reset_clocks");
            if let Some(enabled) = persistence {
                table.insert("gpu_persistence".into(), toml::Value::Boolean(enabled));
            }
            let parsed: ProfileConfig = profile.try_into().unwrap();
            assert_eq!(parsed.gpu_reset_clocks, expected_reset);
        }
    }

    #[test]
    fn system_config_save_mode_is_readable_and_user_config_is_private() {
        assert_eq!(
            Config::save_mode(Path::new("/etc/zenflow/config.toml"), true),
            0o644
        );
        assert_eq!(
            Config::save_mode(Path::new("/root/.config/zenflow/config.toml"), true),
            0o600
        );
        assert_eq!(
            Config::save_mode(Path::new("/home/user/.config/zenflow/config.toml"), false),
            0o600
        );
    }

    #[test]
    fn disjoint_cpu_policies_and_invalid_gpu_ranges_are_rejected() {
        let root = capability_fixture(false);
        for range in [
            Some((f32::NAN, 200.0)),
            Some((201.0, 200.0)),
            Some((60.2, 60.8)),
        ] {
            assert!(Config::for_hardware(&root, range, Some(150.0)).is_err());
        }
        fs::write(
            root.join("cpufreq/policy4/scaling_available_governors"),
            "ondemand",
        )
        .unwrap();
        assert!(Config::for_hardware(&root, None, None).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_intervals_are_rejected_before_saving() {
        let mut config = Config::default();
        config.auto.poll_interval_secs = 0;
        // A validation failure must precede any attempt to create this path.
        let error = config
            .save_to(Path::new("/dev/null/zenflow-test.toml"))
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn unknown_or_fractional_vendor_default_does_not_invent_a_stock_cap() {
        let root = capability_fixture(true);
        for stock in [None, Some(150.5), Some(59.0), Some(201.0)] {
            assert!(Config::for_hardware(&root, Some((60.2, 200.8)), stock).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn overflowed_frequency_is_rejected_before_saving() {
        let mut config = Config::default();
        config.chill.cpu_max_freq_mhz = Some(u32::MAX);
        let error = config
            .save_to(Path::new("/dev/null/zenflow-test.toml"))
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn automatic_profiles_do_not_clear_system_caches_by_default() {
        let config = Config::default();
        assert!(!config.chill.trim_memory);
        assert!(!config.active.trim_memory);
        assert!(!config.turbo.trim_memory);
    }

    #[test]
    fn malformed_file_is_never_replaced_with_defaults() {
        if crate::privilege::Privilege::is_root() {
            return;
        }
        let path =
            std::env::temp_dir().join(format!("zenflow-invalid-{}.toml", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"[invalid configuration\n").unwrap();
        drop(file);
        assert!(Config::load_from(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"[invalid configuration\n");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn invalid_threshold_order_is_rejected() {
        let mut config = Config::default();
        config.auto.chill_cpu_util = config.auto.turbo_cpu_util;
        assert!(config.validate().is_err());
        config = Config::default();
        config.auto.turbo_gpu_util = 101;
        assert!(config.validate().is_err());
    }

    #[test]
    fn applying_instances_cannot_interleave_on_the_same_configuration() {
        if crate::privilege::Privilege::is_root() {
            return;
        }
        let directory = std::env::temp_dir().join(format!("zenflow-lock-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let first = ApplicationLock::acquire(&path).unwrap();
        assert!(ApplicationLock::acquire(&path).is_err());
        drop(first);
        let second = ApplicationLock::acquire(&path).unwrap();
        drop(second);
        fs::remove_file(path.with_extension("lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn one_regulator_runs_while_one_shot_profile_switches_remain_available() {
        if crate::privilege::Privilege::is_root() {
            return;
        }
        let directory =
            std::env::temp_dir().join(format!("zenflow-regulator-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("config.toml");
        let regulator = ApplicationLock::acquire_regulator(&path).unwrap();
        assert!(ApplicationLock::acquire_regulator(&path).is_err());
        let one_shot = ApplicationLock::acquire(&path).unwrap();
        drop(one_shot);
        drop(regulator);
        let replacement = ApplicationLock::acquire_regulator(&path).unwrap();
        drop(replacement);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn privileged_configuration_rejects_a_world_writable_ancestor() {
        // Read-only permission check; this path is never created or opened.
        let error = Config::check_protected_path(Path::new("/tmp/zenflow-untrusted/config.toml"))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mode::Chill => write!(f, "Chill"),
            Mode::Active => write!(f, "Active"),
            Mode::Turbo => write!(f, "Turbo"),
            Mode::Auto => write!(f, "Auto"),
        }
    }
}

impl Mode {
    pub fn icon(&self) -> &'static str {
        match self {
            Mode::Chill => "🍃",
            Mode::Active => "🎮",
            Mode::Turbo => "🚀",
            Mode::Auto => "🤖",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Mode::Chill => "Профиль сниженных лимитов CPU/GPU",
            Mode::Active => "Сбалансированный профиль CPU/GPU",
            Mode::Turbo => "Профиль повышенных лимитов CPU/GPU",
            Mode::Auto => "Умный авто-режим: автоматический выбор под запущенные задачи",
        }
    }

    pub fn is_concrete(&self) -> bool {
        !matches!(self, Mode::Auto)
    }
}

#[cfg(test)]
mod offset_tests {
    use super::*;

    #[test]
    fn core_offset_is_preserved_and_bounded_to_small_positive_steps() {
        let mut value = toml::Value::try_from(Config::default()).unwrap();
        value["chill"]
            .as_table_mut()
            .unwrap()
            .insert("gpu_core_offset_mhz".into(), 0.into());
        value["active"]
            .as_table_mut()
            .unwrap()
            .insert("gpu_core_offset_mhz".into(), 0.into());
        value["turbo"]
            .as_table_mut()
            .unwrap()
            .insert("gpu_core_offset_mhz".into(), 30.into());
        let config: Config = value.clone().try_into().unwrap();
        config.validate().unwrap();
        let saved = toml::Value::try_from(&config).unwrap();
        assert_eq!(
            saved["turbo"]
                .get("gpu_core_offset_mhz")
                .and_then(toml::Value::as_integer),
            Some(30)
        );
        for invalid in [-1, 31, 500] {
            value["turbo"]["gpu_core_offset_mhz"] = invalid.into();
            let config: Config = value.clone().try_into().unwrap();
            assert!(config.validate().is_err());
        }
        value["turbo"]["gpu_core_offset_mhz"] = 30.into();
        value["chill"]
            .as_table_mut()
            .unwrap()
            .remove("gpu_core_offset_mhz");
        let config: Config = value.try_into().unwrap();
        assert!(
            config.validate().is_err(),
            "overclock profiles must always have a reset path"
        );
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "ProfileConfigInput")]
pub struct ProfileConfig {
    pub description: String,
    pub cpu_governor: String,
    pub cpu_epp: Option<String>,
    pub cpu_max_freq_mhz: Option<u32>,
    pub gpu_power_limit_w: Option<u32>,
    pub gpu_lock_max_clock_mhz: Option<u32>,
    pub gpu_reset_clocks: bool,
    pub gpu_core_offset_mhz: Option<i32>,
    pub gpu_persistence: Option<bool>,
    pub trim_memory: bool,
}

#[derive(Deserialize)]
struct ProfileConfigInput {
    description: String,
    cpu_governor: String,
    cpu_epp: Option<String>,
    cpu_max_freq_mhz: Option<u32>,
    gpu_power_limit_w: Option<u32>,
    gpu_lock_max_clock_mhz: Option<u32>,
    gpu_reset_clocks: Option<bool>,
    gpu_core_offset_mhz: Option<i32>,
    gpu_persistence: Option<bool>,
    trim_memory: bool,
}

impl From<ProfileConfigInput> for ProfileConfig {
    fn from(value: ProfileConfigInput) -> Self {
        Self {
            description: value.description,
            cpu_governor: value.cpu_governor,
            cpu_epp: value.cpu_epp,
            cpu_max_freq_mhz: value.cpu_max_freq_mhz,
            gpu_power_limit_w: value.gpu_power_limit_w,
            gpu_lock_max_clock_mhz: value.gpu_lock_max_clock_mhz,
            gpu_core_offset_mhz: value.gpu_core_offset_mhz,
            // Old files always carried this boolean and implicitly reset clock locks.
            gpu_reset_clocks: value
                .gpu_reset_clocks
                .unwrap_or(value.gpu_persistence.is_some()),
            gpu_persistence: value.gpu_persistence,
            trim_memory: value.trim_memory,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoConfig {
    pub poll_interval_secs: u64,
    pub downscale_delay_secs: u64,
    pub turbo_gpu_util: u32,
    pub turbo_cpu_util: u32,
    pub chill_gpu_util: u32,
    pub chill_cpu_util: u32,
    #[serde(default)]
    pub ai_base_url: Option<String>,
    #[serde(default)]
    pub ai_model: Option<String>,
    #[serde(default)]
    pub ai_key_env: Option<String>,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 2,
            downscale_delay_secs: 6,
            turbo_gpu_util: 85,
            turbo_cpu_util: 75,
            chill_gpu_util: 15,
            chill_cpu_util: 20,
            ai_base_url: None,
            ai_model: None,
            ai_key_env: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub active_mode: Mode,
    pub refresh_interval_ms: u64,
    pub chill: ProfileConfig,
    pub active: ProfileConfig,
    pub turbo: ProfileConfig,
    #[serde(default)]
    pub auto: AutoConfig,
}

/// Advisory lock covering configuration reload, hardware application and selection
/// persistence together. Every applying entry point uses this same protected path.
pub struct ApplicationLock(fs::File);

impl ApplicationLock {
    pub fn acquire(config_path: &Path) -> io::Result<Self> {
        Self::acquire_file(config_path.with_extension("lock"))
    }

    /// A lifetime lock shared by privileged foreground daemons and tuning TUIs.
    pub fn acquire_regulator(config_path: &Path) -> io::Result<Self> {
        Self::acquire_file(config_path.with_extension("regulator.lock"))
    }

    fn acquire_file(path: PathBuf) -> io::Result<Self> {
        if crate::privilege::Privilege::is_root() {
            Config::check_protected_path(&path)?;
        }
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Missing configuration directory",
            )
        })?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        if crate::privilege::Privilege::is_root() {
            Config::check_protected_path(&path)?;
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}

impl Drop for ApplicationLock {
    fn drop(&mut self) {
        // Closing the descriptor also releases the lock; explicitly unlock it so
        // the lifetime remains clear even if ownership changes later.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            active_mode: Mode::Active,
            refresh_interval_ms: 1000,
            chill: ProfileConfig {
                description: "Простой: просмотр видео, серфинг, холод и тишина".into(),
                cpu_governor: "powersave".into(),
                cpu_epp: None,
                cpu_max_freq_mhz: None,
                gpu_power_limit_w: None,
                gpu_lock_max_clock_mhz: None,
                gpu_reset_clocks: false,
                gpu_core_offset_mhz: None,
                gpu_persistence: None,
                trim_memory: false,
            },
            active: ProfileConfig {
                description: "Баланс: игры, IDE, работа, плавный авто-буст".into(),
                cpu_governor: "powersave".into(),
                cpu_epp: None,
                cpu_max_freq_mhz: None,
                gpu_power_limit_w: None,
                gpu_lock_max_clock_mhz: None,
                gpu_reset_clocks: false,
                gpu_core_offset_mhz: None,
                gpu_persistence: None,
                trim_memory: false,
            },
            turbo: ProfileConfig {
                description: "Турбо: ИИ (LLM / Stable Diffusion), тяжелые игры, компиляция".into(),
                cpu_governor: "performance".into(),
                cpu_epp: None,
                cpu_max_freq_mhz: None,
                gpu_power_limit_w: None,
                gpu_lock_max_clock_mhz: None,
                gpu_reset_clocks: false,
                gpu_core_offset_mhz: None,
                gpu_persistence: None,
                trim_memory: false,
            },
            auto: AutoConfig::default(),
        }
    }
}

impl Config {
    /// Eligibility is measured evidence, never a manually configured boolean.
    pub fn turbo_available(&self) -> bool {
        crate::calibration::eligibility(self).is_ok()
    }

    pub fn require_mode(&self, mode: Mode) -> Result<(), String> {
        if mode == Mode::Turbo {
            crate::calibration::eligibility(self)?;
        }
        Ok(())
    }
    /// Optional GPU telemetry must not prevent use of a supported CPU.
    pub fn detect_profiles(
        cpu_root: &Path,
        limits: Option<(f32, f32)>,
        stock: Option<f32>,
    ) -> Result<Self, String> {
        if limits.is_some() {
            match Self::for_hardware(cpu_root, limits, stock) {
                Ok(config) => return Ok(config),
                Err(error) => eprintln!("Retrying with CPU-only profiles: {error}"),
            }
        }
        Self::for_hardware(cpu_root, None, None)
    }

    /// Generate new profiles without writing configuration or changing hardware.
    pub fn for_hardware(
        cpu_root: &Path,
        gpu_limits: Option<(f32, f32)>,
        gpu_default_w: Option<f32>,
    ) -> Result<Self, String> {
        let (governors, epp) = crate::hardware::cpu::CpuManager::capabilities(cpu_root)?;
        let limits = match gpu_limits {
            Some((min, max))
                if min.is_finite()
                    && max.is_finite()
                    && min > 0.0
                    && max <= 1_000_000.0
                    && min.ceil() <= max.floor() =>
            {
                let low = min.ceil() as u32;
                let high = max.floor() as u32;
                let stock = gpu_default_w.filter(|v| v.is_finite() && v.fract() == 0.0
                    && *v >= min && *v <= max)
                    .ok_or("Exact vendor default GPU power is unavailable; cannot generate a stock Active baseline")? as u32;
                Some([low, stock, high])
            }
            Some(_) => return Err("Invalid GPU power range".into()),
            None => None,
        };
        let mut config = Self::default();
        let choices: [(&[&str], &str); 3] = [
            (
                &[
                    "powersave",
                    "schedutil",
                    "ondemand",
                    "conservative",
                    "performance",
                ],
                "power",
            ),
            (
                &["schedutil", "ondemand", "powersave", "performance"],
                "balance_performance",
            ),
            (
                &["performance", "schedutil", "ondemand", "powersave"],
                "performance",
            ),
        ];
        for (i, profile) in [&mut config.chill, &mut config.active, &mut config.turbo]
            .into_iter()
            .enumerate()
        {
            profile.cpu_governor = choices[i]
                .0
                .iter()
                .find(|g| governors.iter().any(|v| v == **g))
                .map(|g| (*g).to_string())
                .unwrap_or_else(|| governors[0].clone());
            profile.cpu_epp = epp
                .iter()
                .any(|v| v == choices[i].1)
                .then(|| choices[i].1.to_string());
            profile.gpu_power_limit_w = limits.map(|values| values[i]);
        }
        config.active.description = "Штатная производительность без ограничений Chill".into();
        config.validate()?;
        Ok(config)
    }

    pub fn config_path() -> PathBuf {
        if crate::privilege::Privilege::is_root() {
            return PathBuf::from("/etc/zenflow/config.toml");
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()))
                    .join(".config")
            });
        base.join("zenflow/config.toml")
    }

    pub fn load_or_create() -> Result<(Self, PathBuf), String> {
        let path = Self::config_path();
        Self::load_from(&path).map(|config| (config, path))
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        if crate::privilege::Privilege::is_root() {
            Self::check_protected_path(path).map_err(|e| e.to_string())?;
        }
        let config = match fs::read_to_string(path) {
            Ok(content) => toml::from_str::<Config>(&content)
                .map_err(|e| format!("Invalid configuration {}: {e}", path.display()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
        };
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn check_protected_path(path: &Path) -> io::Result<()> {
        for ancestor in path.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(meta)
                    if meta.file_type().is_symlink()
                        || meta.uid() != 0
                        || meta.mode() & 0o022 != 0 =>
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!(
                            "Privileged configuration must be root-owned, without symlinks or group/world writes: {}",
                            ancestor.display()
                        ),
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.turbo.gpu_core_offset_mhz.is_some_and(|v| v > 0)
            && (self.chill.gpu_core_offset_mhz != Some(0)
                || self.active.gpu_core_offset_mhz != Some(0))
        {
            return Err(
                "Turbo core offset requires explicit zero offsets in Chill and Active".into(),
            );
        }
        if !(50..=60_000).contains(&self.refresh_interval_ms)
            || !(1..=3600).contains(&self.auto.poll_interval_secs)
            || !(1..=86_400).contains(&self.auto.downscale_delay_secs)
        {
            return Err("Invalid refresh/poll/downscale interval (refresh 50..60000 ms, poll 1..3600 s, downscale 1..86400 s)".into());
        }
        let auto = &self.auto;
        if auto.turbo_gpu_util > 100
            || auto.turbo_cpu_util > 100
            || auto.chill_gpu_util >= auto.turbo_gpu_util
            || auto.chill_cpu_util >= auto.turbo_cpu_util
        {
            return Err("Auto utilization thresholds must be 0..100 with chill below turbo".into());
        }
        for profile in [&self.chill, &self.active, &self.turbo] {
            if profile
                .gpu_core_offset_mhz
                .is_some_and(|offset| !(0..=30).contains(&offset))
            {
                return Err("GPU core offset must be 0..30 MHz; zero resets the offset".into());
            }
            let valid_token = |value: &str| {
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            };
            if !valid_token(&profile.cpu_governor)
                || profile
                    .cpu_epp
                    .as_deref()
                    .is_some_and(|epp| !valid_token(epp))
                || profile
                    .cpu_max_freq_mhz
                    .is_some_and(|mhz| mhz == 0 || mhz.checked_mul(1000).is_none())
                || profile.gpu_power_limit_w == Some(0)
                || profile.gpu_lock_max_clock_mhz.is_some_and(|mhz| mhz < 210)
            {
                return Err("Invalid CPU/GPU profile value".into());
            }
        }
        Ok(())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        self.validate()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if crate::privilege::Privilege::is_root() {
            Self::check_protected_path(path)?;
        }
        let mode = Self::save_mode(path, crate::privilege::Privilege::is_root());
        if let Some(parent) = path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(if mode == 0o644 { 0o755 } else { 0o700 })
                .create(parent)?;
        }
        if crate::privilege::Privilege::is_root() {
            Self::check_protected_path(path)?;
        }
        let content = toml::to_string_pretty(self).map_err(io::Error::other)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Missing configuration file name",
            )
        })?;
        let temp = path.with_file_name(format!(
            ".{}.{}-{}.tmp",
            name.to_string_lossy(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)?;
        let result = (|| {
            // The privileged helper uses umask 077; system profiles must still be
            // readable by the unprivileged bridge while the TUI remains open.
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn save_mode(path: &Path, privileged: bool) -> u32 {
        if privileged && path == Path::new("/etc/zenflow/config.toml") {
            0o644
        } else {
            0o600
        }
    }

    pub fn get_profile(&self, mode: Mode) -> &ProfileConfig {
        match mode {
            Mode::Chill => &self.chill,
            Mode::Active => &self.active,
            Mode::Turbo => &self.turbo,
            Mode::Auto => &self.active, // fallback
        }
    }
}
