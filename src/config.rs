use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Chill,
    Active,
    Turbo,
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mode::Chill => write!(f, "Chill"),
            Mode::Active => write!(f, "Active"),
            Mode::Turbo => write!(f, "Turbo"),
        }
    }
}

impl Mode {
    pub fn icon(&self) -> &'static str {
        match self {
            Mode::Chill => "🍃",
            Mode::Active => "🎮",
            Mode::Turbo => "🚀",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Mode::Chill => "Тихий режим: холодное железо, минимальные обороты кулеров",
            Mode::Active => "Сбалансированный: легкие игры, работа, плавный буст",
            Mode::Turbo => "Максимальный: разгон, ИИ-инференс, тяжелые игры без фризов",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    pub description: String,
    pub cpu_governor: String,
    pub cpu_epp: Option<String>,
    pub cpu_max_freq_mhz: Option<u32>,
    pub gpu_power_limit_w: Option<u32>,
    pub gpu_lock_max_clock_mhz: Option<u32>,
    pub gpu_persistence: bool,
    pub trim_memory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub active_mode: Mode,
    pub refresh_interval_ms: u64,
    pub chill: ProfileConfig,
    pub active: ProfileConfig,
    pub turbo: ProfileConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            active_mode: Mode::Active,
            refresh_interval_ms: 1000,
            chill: ProfileConfig {
                description: "Простой: просмотр видео, серфинг, холод и тишина".into(),
                cpu_governor: "powersave".into(),
                cpu_epp: Some("power".into()),
                cpu_max_freq_mhz: Some(2800),
                gpu_power_limit_w: Some(123),
                gpu_lock_max_clock_mhz: Some(1500),
                gpu_persistence: false,
                trim_memory: false,
            },
            active: ProfileConfig {
                description: "Баланс: игры, IDE, работа, плавный авто-буст".into(),
                cpu_governor: "powersave".into(),
                cpu_epp: Some("balance_performance".into()),
                cpu_max_freq_mhz: None,
                gpu_power_limit_w: Some(130),
                gpu_lock_max_clock_mhz: None,
                gpu_persistence: false,
                trim_memory: false,
            },
            turbo: ProfileConfig {
                description: "Турбо: ИИ (LLM / Stable Diffusion), тяжелые игры, компиляция".into(),
                cpu_governor: "performance".into(),
                cpu_epp: Some("performance".into()),
                cpu_max_freq_mhz: None,
                gpu_power_limit_w: Some(145),
                gpu_lock_max_clock_mhz: None,
                gpu_persistence: true,
                trim_memory: true,
            },
        }
    }
}

impl Config {
    pub fn config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".config").join("zenflow").join("config.toml")
    }

    pub fn load_or_create() -> (Self, PathBuf) {
        let path = Self::config_path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(cfg) = toml::from_str::<Config>(&content) {
                    return (cfg, path);
                }
            }
        }

        let default_cfg = Config::default();
        let _ = default_cfg.save_to(&path);
        (default_cfg, path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), std::io::Error> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        fs::write(path, content)
    }

    pub fn get_profile(&self, mode: Mode) -> &ProfileConfig {
        match mode {
            Mode::Chill => &self.chill,
            Mode::Active => &self.active,
            Mode::Turbo => &self.turbo,
        }
    }
}
