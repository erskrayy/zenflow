use crate::config::ProfileConfig;
use crate::privilege::Privilege;
use std::fs;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct UtilityProcess(Child);

impl Drop for UtilityProcess {
    fn drop(&mut self) {
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

pub(super) fn bounded_output(command: &mut Command, timeout: Duration) -> Result<Output, String> {
    let mut process = UtilityProcess(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("Cannot execute NVIDIA utility: {e}"))?,
    );
    let mut stdout = process.0.stdout.take().ok_or("Missing utility stdout")?;
    let mut stderr = process.0.stderr.take().ok_or("Missing utility stderr")?;
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err("Cannot bound NVIDIA utility reads".into());
        }
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut total = 0;
    let mut drain = |reader: &mut dyn Read, bytes: &mut Vec<u8>| -> Result<(), String> {
        let mut buffer = [0; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    total += n;
                    if total > 65_536 {
                        return Err("NVIDIA utility output exceeded 64 KiB".into());
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("NVIDIA utility output failed: {e}")),
            }
        }
    };
    let start = Instant::now();
    loop {
        if start.elapsed() >= timeout {
            return Err("NVIDIA utility timed out".into());
        }
        drain(&mut stdout, &mut out)?;
        drain(&mut stderr, &mut err)?;
        if let Some(status) = process.0.try_wait().map_err(|e| e.to_string())? {
            // Terminate any descendants before the final nonblocking pipe drain.
            unsafe {
                libc::kill(-(process.0.id() as i32), libc::SIGKILL);
            }
            drain(&mut stdout, &mut out)?;
            drain(&mut stderr, &mut err)?;
            return Ok(Output {
                status,
                stdout: out,
                stderr: err,
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub temperature_c: f32,
    pub fan_speed_percent: Option<u32>,
    pub power_draw_w: f32,
    pub power_limit_w: f32,
    pub power_min_limit_w: f32,
    pub power_max_limit_w: f32,
    pub util_gpu_percent: u32,
    pub util_mem_percent: u32,
    pub memory_used_mb: u32,
    pub memory_total_mb: u32,
    pub clock_graphics_mhz: u32,
    pub clock_memory_mhz: u32,
    pub persistence_mode: Option<bool>,
    pub core_offset_mhz: Option<i32>,
}

pub struct GpuManager {
    executable: Option<PathBuf>,
    amd: Option<super::amd::AmdGpu>,
    discovery_error: Option<String>,
}

impl Default for GpuManager {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuManager {
    pub fn new() -> Self {
        let executable = if Privilege::is_root() {
            // Root never resolves executable names through the caller's PATH.
            let path = Path::new("/usr/bin/nvidia-smi");
            trusted_executable(path).ok()
        } else {
            which::which("nvidia-smi").ok()
        };
        let nvidia_present = fs::read_dir("/sys/bus/pci/devices")
            .ok()
            .is_some_and(|entries| {
                entries.flatten().any(|entry| {
                    fs::read_to_string(entry.path().join("vendor"))
                        .unwrap_or_default()
                        .trim()
                        == "0x10de"
                        && fs::read_to_string(entry.path().join("class"))
                            .unwrap_or_default()
                            .trim()
                            .starts_with("0x03")
                })
            });
        let (amd, discovery_error) = if !nvidia_present || executable.is_none() {
            match super::amd::AmdGpu::discover(Path::new("/sys/class/drm")) {
                Ok(amd) => (amd, None),
                Err(error) => (None, Some(error)),
            }
        } else {
            (None, None)
        };
        Self {
            executable,
            amd,
            discovery_error,
        }
    }

    pub fn is_available(&self) -> bool {
        self.executable.is_some() || self.amd.is_some()
    }

    fn command(&self, args: &[&str]) -> Result<Output, String> {
        let executable = self
            .executable
            .as_ref()
            .ok_or("NVIDIA executable unavailable")?;
        if Privilege::is_root() {
            trusted_executable(executable)?;
        }
        let mut command = Command::new(executable);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .args(args);
        let output = bounded_output(&mut command, Duration::from_secs(2))?;
        if !output.status.success() {
            return Err(format!("NVIDIA command failed with {}", output.status));
        }
        Ok(output)
    }

    pub fn read_info(&self) -> Result<Option<GpuInfo>, String> {
        self.check_resolution()?;
        if let Some(amd) = &self.amd {
            return amd.read_info().map(Some);
        }
        if !self.is_available() {
            return Ok(None);
        }
        let output = self.command(&[
            "--id=0",
            "--query-gpu=name,temperature.gpu,fan.speed,power.draw,power.limit,power.min_limit,power.max_limit,utilization.gpu,utilization.memory,memory.used,memory.total,clocks.current.graphics,clocks.current.memory,persistence_mode",
            "--format=csv,noheader,nounits",
        ])?;
        let text =
            std::str::from_utf8(&output.stdout).map_err(|_| "Invalid NVIDIA output encoding")?;
        parse_info(text).map(|mut info| {
            info.core_offset_mhz = super::nvml::core_offset().ok();
            Some(info)
        })
    }

    pub fn get_info(&self) -> Option<GpuInfo> {
        self.read_info().ok().flatten()
    }

    pub fn preflight(profile: &ProfileConfig) -> Result<bool, String> {
        if profile.gpu_power_limit_w.is_none()
            && profile.gpu_lock_max_clock_mhz.is_none()
            && !profile.gpu_reset_clocks
            && profile.gpu_persistence.is_none()
            && profile.gpu_core_offset_mhz.is_none()
        {
            return Ok(false);
        }
        let manager = Self::new();
        manager.check_resolution()?;
        if let Some(amd) = &manager.amd {
            amd.preflight(profile)?;
            return Ok(true);
        }
        if !manager.is_available() {
            return Err("Explicit GPU settings require a supported GPU and driver".into());
        }
        let output = manager.command(&[
            "--id=0",
            "--query-gpu=power.min_limit,power.max_limit,clocks.max.graphics,persistence_mode",
            "--format=csv,noheader,nounits",
        ])?;
        let text =
            std::str::from_utf8(&output.stdout).map_err(|_| "Invalid NVIDIA limit encoding")?;
        validate_capabilities(text, profile)?;
        if let Some(offset) = profile.gpu_core_offset_mhz {
            if !(0..=30).contains(&offset) {
                return Err("GPU core offset must be 0..30 MHz".into());
            }
            super::nvml::core_offset()?;
            if offset > 0 {
                Self::check_offset_temperature()?;
            }
        }
        Ok(true)
    }

    pub fn power_limits(&self) -> Result<Option<(f32, f32)>, String> {
        self.check_resolution()?;
        if let Some(amd) = &self.amd {
            return amd.power_limits();
        }
        if !self.is_available() {
            return Ok(None);
        }
        let output = self.command(&[
            "--id=0",
            "--query-gpu=power.min_limit,power.max_limit",
            "--format=csv,noheader,nounits",
        ])?;
        let text =
            std::str::from_utf8(&output.stdout).map_err(|_| "Invalid NVIDIA limit encoding")?;
        parse_power_limits(text)
    }

    /// Vendor default, never the allowed maximum or the currently installed cap.
    pub fn default_power_limit(&self) -> Result<Option<f32>, String> {
        self.check_resolution()?;
        if let Some(amd) = &self.amd {
            return amd.default_power_limit();
        }
        if !self.is_available() {
            return Ok(None);
        }
        let output = self.command(&[
            "--id=0",
            "--query-gpu=power.default_limit",
            "--format=csv,noheader,nounits",
        ])?;
        let text = std::str::from_utf8(&output.stdout)
            .map_err(|_| "Invalid default power encoding")?
            .trim();
        parse_default_power(text)
    }

    fn check_resolution(&self) -> Result<(), String> {
        if let Some(error) = &self.discovery_error {
            return Err(error.clone());
        }
        if Privilege::is_root()
            && self.executable.is_none()
            && fs::symlink_metadata("/usr/bin/nvidia-smi").is_ok()
        {
            return Err("NVIDIA utility failed trusted executable validation".into());
        }
        Ok(())
    }

    pub fn check_offset_temperature() -> Result<(), String> {
        let gpu = Self::new()
            .read_info()?
            .ok_or("GPU telemetry required for core offset")?;
        if gpu.temperature_c >= 75.0 {
            return Err("GPU is too warm for a positive offset (75°C policy limit)".into());
        }
        Ok(())
    }

    pub fn set_power_limit(limit_w: u32) -> Result<(), String> {
        let manager = Self::new();
        if let Some(amd) = &manager.amd {
            return amd.set_power_limit(limit_w);
        }
        manager
            .command(&["--id=0", "-pl", &limit_w.to_string()])
            .map(|_| ())
    }

    pub fn set_clock_lock(max_mhz: Option<u32>) -> Result<(), String> {
        let manager = Self::new();
        match max_mhz {
            Some(max) => manager.command(&["--id=0", "-lgc", &format!("210,{max}")]),
            None => manager.command(&["--id=0", "-rgc"]),
        }
        .map(|_| ())
    }

    pub fn set_persistence(enabled: bool) -> Result<(), String> {
        Self::new()
            .command(&["--id=0", "-pm", if enabled { "1" } else { "0" }])
            .map(|_| ())
    }
}

pub(super) fn trusted_executable(path: &Path) -> Result<PathBuf, String> {
    let resolved =
        fs::canonicalize(path).map_err(|e| format!("Trusted NVIDIA utility unavailable: {e}"))?;
    for ancestor in resolved.ancestors() {
        let meta = fs::metadata(ancestor).map_err(|e| e.to_string())?;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(
                "NVIDIA executable and ancestors must be root-owned and not group/world writable"
                    .into(),
            );
        }
    }
    let meta = fs::metadata(&resolved).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.mode() & 0o111 == 0 {
        return Err("NVIDIA path is not executable".into());
    }
    Ok(resolved)
}

fn number(text: &str) -> Result<f32, String> {
    let value: f32 = text
        .parse()
        .map_err(|_| "Unavailable NVIDIA numeric reading")?;
    if !value.is_finite() || value < 0.0 {
        return Err("Invalid NVIDIA numeric reading".into());
    }
    Ok(value)
}

fn parse_default_power(text: &str) -> Result<Option<f32>, String> {
    if matches!(text, "N/A" | "[N/A]" | "[Not Supported]") {
        return Ok(None);
    }
    let value = number(text)?;
    if value <= 0.0 {
        return Err("Invalid vendor default GPU power".into());
    }
    Ok(Some(value))
}

fn parse_power_limits(text: &str) -> Result<Option<(f32, f32)>, String> {
    let fields: Vec<_> = text.trim().split(',').map(str::trim).collect();
    if fields.len() != 2 || text.trim().lines().count() != 1 {
        return Err("Malformed NVIDIA power range".into());
    }
    if fields
        .iter()
        .any(|v| matches!(*v, "N/A" | "[N/A]" | "[Not Supported]"))
    {
        return Ok(None);
    }
    let range = (number(fields[0])?, number(fields[1])?);
    if range.0 <= 0.0 || range.1 < range.0 {
        return Err("Invalid NVIDIA power range".into());
    }
    Ok(Some(range))
}

fn validate_capabilities(text: &str, profile: &ProfileConfig) -> Result<(), String> {
    let fields: Vec<_> = text.trim().split(',').map(str::trim).collect();
    if fields.len() != 4 || text.trim().lines().count() != 1 {
        return Err("Malformed NVIDIA capabilities".into());
    }
    if profile.gpu_persistence.is_some() && !matches!(fields[3], "Enabled" | "Disabled") {
        return Err("GPU persistence control is unsupported/unavailable".into());
    }
    validate_limits(&fields[..3].join(","), profile)
}

fn parse_info(text: &str) -> Result<GpuInfo, String> {
    let fields: Vec<_> = text
        .lines()
        .next()
        .ok_or("Missing NVIDIA record")?
        .split(',')
        .map(str::trim)
        .collect();
    if fields.len() != 14 || fields[0].is_empty() {
        return Err("Malformed NVIDIA record".into());
    }
    let uint = |i: usize| {
        fields[i]
            .parse::<u32>()
            .map_err(|_| format!("Unavailable NVIDIA field {i}"))
    };
    let info = GpuInfo {
        core_offset_mhz: None,
        name: fields[0].into(),
        temperature_c: number(fields[1])?,
        fan_speed_percent: fields[2].parse().ok(),
        power_draw_w: number(fields[3])?,
        power_limit_w: number(fields[4])?,
        power_min_limit_w: number(fields[5])?,
        power_max_limit_w: number(fields[6])?,
        util_gpu_percent: uint(7)?,
        util_mem_percent: uint(8)?,
        memory_used_mb: uint(9)?,
        memory_total_mb: uint(10)?,
        clock_graphics_mhz: uint(11)?,
        clock_memory_mhz: uint(12)?,
        persistence_mode: match fields[13] {
            "Enabled" | "enabled" => Some(true),
            "Disabled" | "disabled" => Some(false),
            _ => return Err("Unavailable NVIDIA persistence state".into()),
        },
    };
    if info.temperature_c > 150.0
        || info.fan_speed_percent.is_some_and(|v| v > 100)
        || info.util_gpu_percent > 100
        || info.util_mem_percent > 100
        || info.power_limit_w <= 0.0
        || info.power_min_limit_w > info.power_limit_w
        || info.power_limit_w > info.power_max_limit_w
        || info.memory_total_mb == 0
        || info.memory_used_mb > info.memory_total_mb
    {
        return Err("Out-of-range NVIDIA telemetry".into());
    }
    Ok(info)
}

fn validate_limits(text: &str, profile: &ProfileConfig) -> Result<(), String> {
    let fields: Vec<_> = text.trim().split(',').map(str::trim).collect();
    if fields.len() != 3 {
        return Err("Malformed NVIDIA limits".into());
    }
    let (min, max) = if profile.gpu_power_limit_w.is_some() {
        (number(fields[0])?, number(fields[1])?)
    } else {
        (f32::MIN_POSITIVE, f32::MAX)
    };
    let clock = if profile.gpu_lock_max_clock_mhz.is_some() || profile.gpu_reset_clocks {
        number(fields[2])?
    } else {
        f32::MAX
    };
    if min <= 0.0 || max < min || clock < 210.0 {
        return Err("Invalid NVIDIA device limits".into());
    }
    if profile
        .gpu_power_limit_w
        .is_some_and(|p| (p as f32) < min || (p as f32) > max)
        || profile
            .gpu_lock_max_clock_mhz
            .is_some_and(|c| c < 210 || c as f32 > clock)
    {
        return Err("Requested GPU settings exceed device limits".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const VALID: &str =
        "Fixture GPU, 40, N/A, 25.5, 130, 100, 145, 10, 4, 512, 8192, 210, 405, Disabled";

    #[test]
    fn missing_fan_is_unknown_but_required_values_are_measured() {
        let info = parse_info(VALID).unwrap();
        assert_eq!(info.fan_speed_percent, None);
        assert_eq!(info.power_limit_w, 130.0);
    }

    #[test]
    fn malformed_or_nonfinite_readings_are_rejected() {
        for bad in [
            VALID.replace("25.5", "N/A"),
            VALID.replace("25.5", "NaN"),
            VALID.replace("25.5", "inf"),
            VALID.replace(", 10,", ", 101,"),
            "missing,fields".into(),
        ] {
            assert!(parse_info(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn out_of_range_gpu_requests_fail_preflight() {
        let mut profile = crate::config::Config::default().active;
        assert!(validate_limits("100, 145, 3000", &profile).is_ok());
        profile.gpu_power_limit_w = Some(146);
        assert!(validate_limits("100, 145, 3000", &profile).is_err());
        profile.gpu_power_limit_w = Some(130);
        profile.gpu_lock_max_clock_mhz = Some(3001);
        assert!(validate_limits("100, 145, 3000", &profile).is_err());
    }

    #[test]
    fn power_only_requests_do_not_require_supported_gpu_clock_controls() {
        let mut profile = crate::config::Config::default().active;
        profile.gpu_power_limit_w = Some(110);
        assert!(validate_limits("100, 145, N/A", &profile).is_ok());
        profile.gpu_lock_max_clock_mhz = Some(1000);
        assert!(validate_limits("100, 145, N/A", &profile).is_err());
    }

    #[test]
    fn unavailable_power_range_omits_gpu_power_settings() {
        assert_eq!(parse_power_limits("[N/A], [N/A]\n").unwrap(), None);
        assert_eq!(parse_power_limits("N/A, N/A\n").unwrap(), None);
        assert_eq!(
            parse_power_limits("60.2, 200.8\n").unwrap(),
            Some((60.2, 200.8))
        );
        assert!(parse_power_limits("NaN, 200").is_err());
        assert!(parse_power_limits("200, 100").is_err());
        assert!(parse_power_limits("100, 200\n100, 200").is_err());
    }

    #[test]
    fn vendor_default_power_is_explicit_and_never_substituted_by_range_maximum() {
        assert_eq!(parse_default_power("145").unwrap(), Some(145.0));
        assert_eq!(parse_default_power("N/A").unwrap(), None);
        for bad in ["0", "NaN", "145, 160", "145\n160"] {
            assert!(parse_default_power(bad).is_err());
        }
    }

    #[test]
    fn utility_timeout_and_output_limit_are_enforced() {
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("30");
        assert!(
            bounded_output(&mut sleeper, std::time::Duration::from_millis(100))
                .unwrap_err()
                .contains("timed out")
        );
        let mut verbose = Command::new("/usr/bin/head");
        verbose.args(["-c", "65537", "/dev/zero"]);
        assert!(
            bounded_output(&mut verbose, std::time::Duration::from_secs(2))
                .unwrap_err()
                .contains("64 KiB")
        );
    }

    #[test]
    fn unsupported_explicit_gpu_operations_fail_capability_validation() {
        let mut profile = crate::config::Config::default().active;
        profile.gpu_persistence = Some(true);
        assert!(validate_capabilities("N/A, N/A, N/A, N/A", &profile).is_err());
        assert!(validate_capabilities("N/A, N/A, N/A, Disabled", &profile).is_ok());
        profile.gpu_persistence = None;
        profile.gpu_reset_clocks = true;
        assert!(validate_capabilities("100, 200, N/A, Disabled", &profile).is_err());
    }
}
