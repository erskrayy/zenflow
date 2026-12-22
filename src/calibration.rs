//! Explicit, bounded calibration. Remote advice never grants eligibility.

use crate::config::{ApplicationLock, Config, Mode, ProfileConfig};
use crate::hardware::{HardwareController, HardwareState, snapshot::Snapshot};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const EVIDENCE_PATH: &str = "/etc/zenflow/calibration.json";
const OUTPUT_LIMIT: usize = 65_536;
const CPU_LIMIT_C: f32 = 85.0;
const GPU_LIMIT_C: f32 = 75.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trial {
    pub score: f64,
    pub unit: String,
    pub duration_secs: f64,
    pub samples: usize,
    pub cpu_busy_samples: usize,
    pub gpu_busy_samples: usize,
    pub cpu_max_c: f32,
    pub gpu_max_c: Option<f32>,
    pub cpu_tail_rise_c: f32,
    pub gpu_tail_rise_c: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    version: u32,
    hardware: String,
    active: ProfileConfig,
    turbo: ProfileConfig,
    baseline: Vec<Trial>,
    candidate: Vec<Trial>,
    measured_at: u64,
}

impl Evidence {
    fn valid_for(&self, config: &Config, hardware: &str) -> bool {
        self.version == 1
            && self.measured_at > 0
            && self.hardware == hardware
            && self.active == config.active
            && self.turbo == config.turbo
            && assess(
                &self.baseline,
                &self.candidate,
                Coverage::for_config(config),
            )
            .is_ok()
    }

    pub fn summary(&self) -> crate::ai::CalibrationSummary {
        let max_cpu = |trials: &[Trial]| trials.iter().map(|t| t.cpu_max_c).reduce(f32::max);
        let max_gpu = |trials: &[Trial]| trials.iter().filter_map(|t| t.gpu_max_c).reduce(f32::max);
        crate::ai::CalibrationSummary {
            baseline_score: mean(&self.baseline),
            candidate_score: mean(&self.candidate),
            baseline_cpu_max_c: max_cpu(&self.baseline),
            candidate_cpu_max_c: max_cpu(&self.candidate),
            baseline_gpu_max_c: max_gpu(&self.baseline),
            candidate_gpu_max_c: max_gpu(&self.candidate),
            local_accepted: assess(
                &self.baseline,
                &self.candidate,
                Coverage::for_profiles(&self.active, &self.turbo),
            )
            .is_ok(),
        }
    }
}

fn mean(trials: &[Trial]) -> f64 {
    trials.iter().map(|t| t.score).sum::<f64>() / trials.len().max(1) as f64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Coverage {
    cpu: bool,
    gpu: bool,
}

impl Coverage {
    fn for_config(config: &Config) -> Self {
        Self::for_profiles(&config.active, &config.turbo)
    }
    fn for_profiles(a: &ProfileConfig, t: &ProfileConfig) -> Self {
        Self {
            cpu: (a.cpu_governor.as_str(), &a.cpu_epp, a.cpu_max_freq_mhz)
                != (t.cpu_governor.as_str(), &t.cpu_epp, t.cpu_max_freq_mhz),
            gpu: (
                a.gpu_power_limit_w,
                a.gpu_core_offset_mhz,
                a.gpu_persistence,
                a.gpu_reset_clocks,
                a.gpu_lock_max_clock_mhz,
            ) != (
                t.gpu_power_limit_w,
                t.gpu_core_offset_mhz,
                t.gpu_persistence,
                t.gpu_reset_clocks,
                t.gpu_lock_max_clock_mhz,
            ),
        }
    }
}

fn validate_stock_active(config: &Config, gpu_default_w: Option<f32>) -> Result<(), String> {
    let active = &config.active;
    if active.cpu_max_freq_mhz.is_some()
        || active
            .cpu_epp
            .as_deref()
            .is_some_and(|p| matches!(p, "power" | "balance_power"))
        || active.gpu_core_offset_mhz.is_some_and(|v| v != 0)
        || active.gpu_lock_max_clock_mhz.is_some()
        || active.trim_memory
    {
        return Err("Active must be stock: no CPU frequency cap, power-saving EPP, GPU clock lock/offset or cache drop. Review system profiles; nothing was rewritten.".into());
    }
    if let Some(stock) = gpu_default_w {
        if !stock.is_finite()
            || stock <= 0.0
            || active.gpu_power_limit_w.map(|v| v as f32) != Some(stock)
        {
            return Err(format!(
                "Active GPU power must equal vendor default {stock}W; refusing to certify removal of an artificial cap. Update Active explicitly, without using vendor max."
            ));
        }
    } else if active.gpu_power_limit_w.is_some() || config.turbo.gpu_power_limit_w.is_some() {
        return Err("Vendor default GPU power unavailable; cannot verify stock Active".into());
    }
    Ok(())
}

fn validate_trial_profiles(config: &Config) -> Result<(), String> {
    let a = &config.active;
    let t = &config.turbo;
    if a.cpu_epp.is_some() != t.cpu_epp.is_some()
        || a.gpu_power_limit_w.is_some() != t.gpu_power_limit_w.is_some()
        || a.gpu_core_offset_mhz.is_some() != t.gpu_core_offset_mhz.is_some()
        || a.gpu_persistence.is_some() != t.gpu_persistence.is_some()
    {
        return Err("Active and Turbo must both explicitly set each tested EPP/GPU control; omitted settings inherit the preceding trial. Edit the system profiles explicitly.".into());
    }
    Ok(())
}

fn assess(baseline: &[Trial], candidate: &[Trial], coverage: Coverage) -> Result<f64, String> {
    if !(3..=5).contains(&baseline.len()) || baseline.len() != candidate.len() {
        return Err("Calibration needs 3..5 complete baseline/candidate pairs".into());
    }
    let unit = &baseline[0].unit;
    let gpu_present = baseline[0].gpu_max_c.is_some();
    if (!coverage.cpu && !coverage.gpu) || (coverage.gpu && !gpu_present) {
        return Err(
            "Профили не отличаются по измеряемым параметрам или отсутствуют данные GPU".into(),
        );
    }
    for t in baseline.iter().chain(candidate) {
        if !t.score.is_finite()
            || t.score <= 0.0
            || t.unit != *unit
            || t.unit.is_empty()
            || !t.duration_secs.is_finite()
            || !(10.0..=301.0).contains(&t.duration_secs)
            || t.samples < 20
            || t.cpu_busy_samples > t.samples
            || t.gpu_busy_samples > t.samples
            || (coverage.cpu && t.cpu_busy_samples < t.samples.div_ceil(4))
            || (coverage.gpu && t.gpu_busy_samples < t.samples.div_ceil(4))
            || !t.cpu_max_c.is_finite()
            || !(0.0..CPU_LIMIT_C).contains(&t.cpu_max_c)
            || !t.cpu_tail_rise_c.is_finite()
            || t.cpu_tail_rise_c > 2.0
            || t.gpu_max_c.is_some() != gpu_present
            || t.gpu_max_c
                .is_some_and(|v| !v.is_finite() || !(0.0..GPU_LIMIT_C).contains(&v))
            || t.gpu_tail_rise_c.is_some() != gpu_present
            || t.gpu_tail_rise_c.is_some_and(|v| !v.is_finite() || v > 2.0)
        {
            return Err(
                "Недостаточная нагрузка, длительность, полнота температурных данных или стабильность температуры".into(),
            );
        }
    }
    let spread = |trials: &[Trial]| {
        let min = trials.iter().map(|t| t.score).fold(f64::INFINITY, f64::min);
        let max = trials.iter().map(|t| t.score).fold(0.0, f64::max);
        (max - min) / mean(trials)
    };
    let noise = spread(baseline).max(spread(candidate));
    let gain = mean(candidate) / mean(baseline) - 1.0;
    if noise > 0.03
        || gain <= 0.03_f64.max(noise * 2.0)
        || baseline
            .iter()
            .zip(candidate)
            .any(|(b, c)| c.score / b.score - 1.0 <= 0.03)
    {
        return Err(format!(
            "Нет устойчивого выигрыша: прирост {:.2}%, разброс {:.2}%",
            gain * 100.0,
            noise * 100.0
        ));
    }
    Ok(gain)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Score {
    score: f64,
    unit: String,
}

fn parse_score(bytes: &[u8]) -> Result<Score, String> {
    let score: Score = serde_json::from_slice(bytes)
        .map_err(|_| "Workload stdout must contain exactly one score JSON object")?;
    if !score.score.is_finite()
        || score.score <= 0.0
        || score.unit.is_empty()
        || score.unit.len() > 32
        || !score
            .unit
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.-%".contains(&b))
    {
        return Err("Invalid positive score or unit".into());
    }
    Ok(score)
}

/// Only static identity/capabilities: no frequency, temperatures, workload paths or secrets.
fn cpu_policy_paths(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut policies = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name
            .strip_prefix("policy")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            && entry.path().is_dir()
        {
            policies.push(entry.path());
        }
    }
    policies.sort();
    Ok(policies)
}

fn hardware_signature() -> Result<String, String> {
    let mut parts = Vec::new();
    for path in ["/etc/machine-id", "/proc/sys/kernel/osrelease"] {
        parts.push(
            fs::read_to_string(path)
                .map_err(|e| e.to_string())?
                .trim()
                .to_owned(),
        );
    }
    let cpu = fs::read_to_string("/proc/cpuinfo").map_err(|e| e.to_string())?;
    parts.extend(
        cpu.lines()
            .filter(|l| l.starts_with("model name") || l.starts_with("microcode"))
            .map(str::to_owned),
    );
    let policies = cpu_policy_paths(Path::new("/sys/devices/system/cpu/cpufreq"))?;
    if policies.is_empty() {
        return Err("CPU frequency capabilities unavailable".into());
    }
    for policy in policies {
        parts.push(policy.file_name().unwrap().to_string_lossy().into_owned());
        for name in [
            "scaling_driver",
            "cpuinfo_min_freq",
            "cpuinfo_max_freq",
            "related_cpus",
        ] {
            parts.push(
                fs::read_to_string(policy.join(name))
                    .map_err(|e| e.to_string())?
                    .trim()
                    .to_owned(),
            );
        }
    }
    let mut pci: Vec<_> = fs::read_dir("/sys/bus/pci/devices")
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    pci.sort();
    for device in pci {
        if !fs::read_to_string(device.join("class"))
            .unwrap_or_default()
            .trim()
            .starts_with("0x03")
        {
            continue;
        }
        parts.push(device.file_name().unwrap().to_string_lossy().into_owned());
        for name in [
            "vendor",
            "device",
            "subsystem_vendor",
            "subsystem_device",
            "driver/module/version",
        ] {
            parts.push(
                fs::read_to_string(device.join(name))
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            );
        }
    }
    serde_json::to_string(&parts).map_err(|e| e.to_string())
}

pub fn eligibility(config: &Config) -> Result<(), String> {
    Config::check_protected_path(Path::new(EVIDENCE_PATH)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    fs::File::open(EVIDENCE_PATH)
        .map_err(|_| "Turbo unavailable: run an explicit calibration".to_string())?
        .take(262_145)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 262_144 {
        return Err("Calibration evidence too large".into());
    }
    let evidence: Evidence =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid calibration evidence")?;
    if !evidence.valid_for(config, &hardware_signature()?) {
        return Err("Calibration no longer matches hardware/profiles or measured acceptance criteria; repeat calibrate".into());
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Status {
    pub turbo_available: bool,
    pub turbo_reason: String,
}

pub fn status_for(config: &Config, privileged: bool) -> Status {
    if !privileged {
        return status();
    }
    match eligibility(config) {
        Ok(()) => Status { turbo_available: config.turbo_available(), turbo_reason: "Measured Turbo gain confirmed for this hardware and these profiles; workload-specific evidence".into() },
        Err(error) => Status { turbo_available: false, turbo_reason: error },
    }
}

/// Always uses protected system profiles, even when called by a user monitor/bridge.
pub fn status() -> Status {
    let result = (|| {
        let path = Path::new("/etc/zenflow/config.toml");
        Config::check_protected_path(path).map_err(|e| e.to_string())?;
        eligibility(&Config::load_from(path)?)
    })();
    Status { turbo_available: result.is_ok(), turbo_reason: result.err().unwrap_or_else(|| "Measured Turbo gain confirmed for this hardware and these profiles; workload-specific evidence".into()) }
}

struct Identity {
    uid: u32,
    gid: u32,
    groups: Vec<libc::gid_t>,
    home: PathBuf,
    name: OsString,
}

impl Identity {
    fn lookup(uid: u32) -> Result<Self, String> {
        if uid == 0 {
            return Err("Benchmark UID must be nonzero; root workloads are forbidden".into());
        }
        // NSS lookup is complete before fork; the child only uses async-signal-safe setters.
        let mut storage = vec![0_u8; 65_536];
        let mut record: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result = std::ptr::null_mut();
        if unsafe {
            libc::getpwuid_r(
                uid,
                &mut record,
                storage.as_mut_ptr().cast(),
                storage.len(),
                &mut result,
            )
        } != 0
            || result.is_null()
        {
            return Err("Benchmark UID must identify an existing non-root user".into());
        }
        use std::os::unix::ffi::OsStrExt;
        let name = unsafe { CStr::from_ptr(record.pw_name) };
        let home = PathBuf::from(std::ffi::OsStr::from_bytes(
            unsafe { CStr::from_ptr(record.pw_dir) }.to_bytes(),
        ));
        let mut count = 0;
        unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                record.pw_gid,
                std::ptr::null_mut(),
                &mut count,
            );
        }
        if !(1..=1024).contains(&count) {
            return Err("Cannot resolve benchmark user groups".into());
        }
        let mut groups = vec![0; count as usize];
        if unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                record.pw_gid,
                groups.as_mut_ptr(),
                &mut count,
            )
        } < 0
        {
            return Err("Cannot resolve benchmark groups".into());
        }
        groups.truncate(count as usize);
        Ok(Self {
            uid,
            gid: record.pw_gid,
            groups,
            home,
            name: std::ffi::OsStr::from_bytes(name.to_bytes()).to_owned(),
        })
    }
}

#[derive(Clone, Copy)]
struct Sample {
    cpu_c: f32,
    gpu_c: Option<f32>,
    cpu_busy: bool,
    gpu_load: u32,
}

fn safe_sample(state: HardwareState, cpu_busy: bool) -> Result<Sample, String> {
    if state.gpu_error.is_some() {
        return Err("GPU telemetry lost during calibration".into());
    }
    let cpu_c = state
        .cpu
        .temperature_c
        .ok_or("CPU temperature required for calibration")?;
    let gpu_c = state.gpu.as_ref().map(|g| g.temperature_c);
    if !cpu_c.is_finite()
        || !(0.0..CPU_LIMIT_C).contains(&cpu_c)
        || gpu_c.is_some_and(|t| !t.is_finite() || !(0.0..GPU_LIMIT_C).contains(&t))
    {
        return Err(format!(
            "Calibration thermal limit reached or invalid temperature: CPU {cpu_c:.2}°C (must be finite, >=0 and <{CPU_LIMIT_C}°C); GPU {} (must be finite, >=0 and <{GPU_LIMIT_C}°C). Workload stopped; restoring original settings",
            gpu_c.map_or_else(|| "absent".to_owned(), |t| format!("{t:.2}°C"))
        ));
    }
    Ok(Sample {
        cpu_c,
        gpu_c,
        cpu_busy,
        gpu_load: state.gpu.as_ref().map_or(0, |g| g.util_gpu_percent),
    })
}

struct ProcessGroup {
    child: Child,
    finished: bool,
}

impl ProcessGroup {
    fn stop(&mut self) {
        if !self.finished {
            // Own PGID was created before exec. Kill descendants even if the leader exited.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.wait();
            self.finished = true;
        }
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.stop();
    }
}

fn drain(reader: &mut impl Read, output: &mut Vec<u8>, total: &mut usize) -> Result<(), String> {
    let mut buffer = [0_u8; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                *total += n;
                if *total > OUTPUT_LIMIT {
                    return Err("Workload output exceeded 64 KiB".into());
                }
                output.extend_from_slice(&buffer[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Cannot read benchmark output: {e}")),
        }
    }
}

fn run_workload(
    command: &[OsString],
    user: &Identity,
    timeout: Duration,
    cancelled: &AtomicBool,
    mut sample: impl FnMut() -> Result<Sample, String>,
) -> Result<Trial, String> {
    if cancelled.load(Ordering::SeqCst) {
        return Err("\nКалибровка отменена".into());
    }
    let executable = command
        .first()
        .ok_or("An explicit benchmark command is required")?;
    if !Path::new(executable).is_absolute() {
        return Err("Benchmark executable must use an absolute path".into());
    }
    let mut cmd = Command::new(executable);
    cmd.args(&command[1..])
        .current_dir(&user.home)
        .env_clear()
        .env("HOME", &user.home)
        .env("USER", &user.name)
        .env("LOGNAME", &user.name)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let uid = user.uid;
    let gid = user.gid;
    let groups = user.groups.clone();
    let root = unsafe { libc::geteuid() == 0 };
    if !root && unsafe { libc::geteuid() } != uid {
        return Err("Cannot switch benchmark identity".into());
    }
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if root
                && (libc::setgroups(groups.len(), groups.as_ptr()) != 0
                    || libc::setgid(gid) != 0
                    || libc::setuid(uid) != 0)
            {
                return Err(std::io::Error::last_os_error());
            }
            if libc::geteuid() == 0 {
                return Err(std::io::Error::other("Root benchmark refused"));
            }
            Ok(())
        });
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Cannot start benchmark as UID {uid}: {e}"))?;
    let mut group = ProcessGroup {
        child,
        finished: false,
    };
    let mut stdout = group.child.stdout.take().ok_or("Missing workload stdout")?;
    let mut stderr = group.child.stderr.take().ok_or("Missing workload stderr")?;
    for fd in [stdout.as_raw_fd(), stderr.as_raw_fd()] {
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err("Cannot bound benchmark output reads".into());
        }
    }
    let start = Instant::now();
    let mut output = Vec::new();
    let mut diagnostics = Vec::new();
    let mut total = 0;
    let mut samples = Vec::new();
    let mut next_sample = Instant::now();
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err("\nКалибровка отменена".into());
        }
        if start.elapsed() >= timeout {
            return Err("Время замера истекло".into());
        }
        drain(&mut stdout, &mut output, &mut total)?;
        drain(&mut stderr, &mut diagnostics, &mut total)?;
        if Instant::now() >= next_sample {
            samples.push(sample()?);
            next_sample = Instant::now() + Duration::from_millis(250);
        }
        if let Some(status) = group.child.try_wait().map_err(|e| e.to_string())? {
            group.stop(); // no background descendants may survive a successful leader either
            drain(&mut stdout, &mut output, &mut total)?;
            drain(&mut stderr, &mut diagnostics, &mut total)?;
            if !status.success() {
                let detail: String = String::from_utf8_lossy(&diagnostics)
                    .chars()
                    .take(1024)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                return Err(format!(
                    "Ошибка теста ({status}); результат отклонён. {}",
                    detail.trim()
                ));
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = parse_score(&output)?;
    let gpu_present = samples.first().is_some_and(|s| s.gpu_c.is_some());
    if samples.iter().any(|s| s.gpu_c.is_some() != gpu_present) {
        return Err("Потеряны данные о температуре GPU".into());
    }
    let rise = |values: Vec<f32>| {
        let quarter = (values.len() / 4).max(1);
        if values.len() < 4 {
            return f32::NAN;
        }
        let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        avg(&values[values.len() - quarter..])
            - avg(&values[values.len() - 2 * quarter..values.len() - quarter])
    };
    Ok(Trial {
        score: result.score,
        unit: result.unit,
        duration_secs: start.elapsed().as_secs_f64(),
        samples: samples.len(),
        cpu_busy_samples: samples.iter().filter(|s| s.cpu_busy).count(),
        gpu_busy_samples: samples.iter().filter(|s| s.gpu_load >= 30).count(),
        cpu_max_c: samples.iter().map(|s| s.cpu_c).fold(f32::NAN, f32::max),
        gpu_max_c: samples.iter().filter_map(|s| s.gpu_c).reduce(f32::max),
        cpu_tail_rise_c: rise(samples.iter().map(|s| s.cpu_c).collect()),
        gpu_tail_rise_c: gpu_present
            .then(|| rise(samples.iter().filter_map(|s| s.gpu_c).collect())),
    })
}

trait Backend {
    type Snapshot;
    fn capture(&mut self) -> Result<Self::Snapshot, String>;
    fn apply(&mut self, mode: Mode) -> Result<(), String>;
    fn restore(&mut self, snapshot: &Self::Snapshot) -> Result<(), String>;
}

struct RestoreGuard<'a, B: Backend> {
    backend: &'a mut B,
    snapshot: B::Snapshot,
    restored: bool,
}
impl<B: Backend> Drop for RestoreGuard<'_, B> {
    fn drop(&mut self) {
        if !self.restored
            && let Err(error) = self.backend.restore(&self.snapshot)
        {
            eprintln!("Calibration RESTORATION FAILED: {error}");
        }
    }
}

fn with_restoration<B: Backend, T>(
    backend: &mut B,
    work: impl FnOnce(&mut B) -> Result<T, String>,
) -> Result<T, String> {
    let snapshot = backend.capture()?;
    let mut guard = RestoreGuard {
        backend,
        snapshot,
        restored: false,
    };
    let result = work(guard.backend);
    let restored = guard.backend.restore(&guard.snapshot);
    guard.restored = restored.is_ok();
    match (result, restored) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (result, Err(error)) => Err(format!(
            "{}; RESTORATION FAILED: {error}; Turbo remains unavailable",
            result.err().unwrap_or_default()
        )),
    }
}

struct SystemBackend<'a> {
    config: &'a Config,
    controller: HardwareController,
    sys: sysinfo::System,
}
const COOL_SECONDS: u64 = 60;
const COOL_DELTA: f32 = 2.0;

const IDLE_LOAD: u32 = 10;
const GPU_START_MAX: f32 = GPU_LIMIT_C - 10.0;

#[derive(Default)]
struct GpuIdle {
    window: Option<(u64, u64, f32, f32)>,
}

impl GpuIdle {
    fn observe(&mut self, now: u64, temp: f32, load: u32) -> bool {
        if load > IDLE_LOAD || !(0.0..=GPU_START_MAX).contains(&temp) {
            self.window = None;
            return false;
        }
        if let Some((start, last, min, max)) = self.window {
            let (low, high) = (min.min(temp), max.max(temp));
            if now <= last + 1 && high - low <= 1.0 {
                self.window = Some((start, now, low, high));
                return now - start >= 10;
            }
        }
        self.window = Some((now, now, temp, temp));
        false
    }
}

fn restart_pair(first: Option<f32>, next: Option<f32>, warmed: &mut bool) -> Result<bool, String> {
    match (first,next) {
        (None,None) => Ok(false),
        (Some(a),Some(b)) if (a-b).abs() <= COOL_DELTA => Ok(false),
        (Some(_),Some(_)) if !*warmed => { *warmed = true; Ok(true) },
        (Some(_),Some(_)) => Err("Стартовые температуры GPU снова различаются более чем на 2°C. Результаты не сопоставимы.".into()),
        _ => Err("Потеряны данные GPU".into()),
    }
}

fn cooldown_status(current: Sample, target: Sample, elapsed: u64) -> String {
    let mut line = format!(
        "Охлаждение · CPU {:.1} → {:.1}°C",
        current.cpu_c,
        target.cpu_c + COOL_DELTA
    );
    if let Some((value, goal)) = current.gpu_c.zip(target.gpu_c) {
        line.push_str(&format!(
            " · GPU {value:.1}°C ({}%) · ≤{:.1}°C или стабильность",
            current.gpu_load,
            (goal + COOL_DELTA).min(GPU_START_MAX)
        ));
    }
    format!(
        "{line} · осталось {} с",
        COOL_SECONDS.saturating_sub(elapsed)
    )
}

impl SystemBackend<'_> {
    fn sample(&mut self) -> Result<Sample, String> {
        self.sys.refresh_cpu_usage();
        let state = self.controller.read_state();
        let cpu_busy = self.sys.cpus().iter().any(|c| c.usage() >= 50.0);
        safe_sample(state, cpu_busy)
    }
    fn cool_to(&mut self, target: Sample, cancelled: &AtomicBool) -> Result<Option<f32>, String> {
        let start = Instant::now();
        let mut idle = GpuIdle::default();
        let mut last = None;
        loop {
            if cancelled.load(Ordering::SeqCst) {
                return Err("\nКалибровка отменена".into());
            }
            let current = self.sample()?;
            if current.gpu_c.is_some() != target.gpu_c.is_some() {
                return Err("Потеряны данные о температуре GPU".into());
            }
            let elapsed = start.elapsed().as_secs();
            let gpu_ready = current.gpu_c.zip(target.gpu_c).is_none_or(|(temp, goal)| {
                idle.observe(elapsed, temp, current.gpu_load)
                    || (current.gpu_load <= IDLE_LOAD
                        && temp <= (goal + COOL_DELTA).min(GPU_START_MAX))
            });
            if current.cpu_c <= target.cpu_c + COOL_DELTA && gpu_ready {
                if last.is_some() {
                    eprintln!("\nОхлаждение завершено.");
                }
                return Ok(current.gpu_c);
            }
            if elapsed >= COOL_SECONDS {
                return Err(format!(
                    "\n{}\nЗа {COOL_SECONDS} с не удалось подготовить замер. Проверь нагрузку GPU и дай компьютеру остыть.",
                    cooldown_status(current, target, elapsed)
                ));
            }
            if last != Some(elapsed) {
                let line = cooldown_status(current, target, elapsed);
                if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                    eprint!("\r{line}   ");
                } else {
                    eprintln!("{line}");
                }
                last = Some(elapsed);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Backend for SystemBackend<'_> {
    type Snapshot = Snapshot;
    fn capture(&mut self) -> Result<Snapshot, String> {
        validate_stock_active(
            self.config,
            crate::hardware::gpu::GpuManager::new().default_power_limit()?,
        )?;
        validate_trial_profiles(self.config)?;
        crate::hardware::cpu::CpuManager::validate_stock_profile(&self.config.active)?;
        for profile in [&self.config.active, &self.config.turbo] {
            if profile.trim_memory
                || profile.gpu_lock_max_clock_mhz.is_some()
                || profile.gpu_reset_clocks
            {
                return Err("Calibration cannot restore cache drops or unreadable GPU clock locks. Disable trim_memory, gpu_reset_clocks and GPU clock locks in Active/Turbo before calibration (use power/governor/offset tuning only).".into());
            }
            crate::hardware::cpu::CpuManager::preflight(profile)?;
            crate::hardware::gpu::GpuManager::preflight(profile)?;
        }
        let state = self.controller.read_state();
        safe_sample(state.clone(), false)?;
        Snapshot::capture(
            &[&self.config.active, &self.config.turbo],
            state.gpu.as_ref(),
        )
    }
    fn apply(&mut self, mode: Mode) -> Result<(), String> {
        let profile = self.config.get_profile(mode);
        HardwareController::apply_profile(profile).into_result()?;
        Ok(())
    }
    fn restore(&mut self, snapshot: &Snapshot) -> Result<(), String> {
        snapshot.restore(true)
    }
}

fn persist(evidence: &Evidence, path: &Path) -> Result<(), String> {
    Config::check_protected_path(path).map_err(|e| e.to_string())?;
    let temp = path.with_file_name(format!(".calibration-{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.write_all(&serde_json::to_vec_pretty(evidence)?)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        fs::File::open(path.parent().unwrap())?.sync_all()
    })()
    .map_err(|e: std::io::Error| e.to_string());
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn builtin_command(config: &Config, timeout_secs: u64) -> Result<Vec<OsString>, String> {
    if timeout_secs < 40 {
        return Err("Built-in calibration needs --timeout-secs at least 40 (default 60); each measurement runs for 20 seconds plus initialization and result checks".into());
    }
    let mut command: Vec<OsString> = [
        "/usr/bin/python3",
        "-I",
        "-c",
        include_str!("builtin_benchmark.py"),
        "--seconds",
        "20",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if Coverage::for_config(config).gpu {
        command.push("--gpu".into());
    }
    Ok(command)
}

pub fn run(
    config_path: &Path,
    uid: u32,
    command: Vec<OsString>,
    repeats: usize,
    timeout_secs: u64,
    ai: bool,
) -> Result<(), String> {
    if !crate::privilege::Privilege::is_root() {
        return Err("Calibration requires an explicitly authorized root-owned installation; benchmark runs only as --as-user UID (never root)".into());
    }
    if !(3..=5).contains(&repeats) || !(10..=300).contains(&timeout_secs) {
        return Err("Use 3..5 pairs and --timeout-secs 10..300 per invocation".into());
    }
    let user = Identity::lookup(uid)?;
    if command.first().is_some_and(|p| !Path::new(p).is_absolute()) {
        return Err("Supply -- /absolute/benchmark [args...] with score JSON stdout".into());
    }
    let _regulator = ApplicationLock::acquire_regulator(config_path)
        .map_err(|e| format!("Another regulator/calibration is running: {e}"))?;
    let _lock = ApplicationLock::acquire(config_path).map_err(|e| e.to_string())?;
    let config = Config::load_from(config_path)?;
    let command = if command.is_empty() {
        eprintln!(
            "Встроенный тест CPU. Для сравнения профилей с разными настройками GPU нужны NVIDIA CUDA/cuBLAS. Тест не гарантирует прирост FPS в играх или стабильность во всех задачах."
        );
        builtin_command(&config, timeout_secs)?
    } else {
        command
    };
    let _ = config_path; // Locks stay live through restoration, evidence persistence and optional review.
    let hardware = hardware_signature()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = cancelled.clone();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::SeqCst);
    })
    .map_err(|e| e.to_string())?;
    let mut backend = SystemBackend {
        config: &config,
        controller: HardwareController::new(),
        sys: sysinfo::System::new().map_err(|e| e.to_string())?,
    };
    // Capture/preflight before revoking an older result or changing any hardware.
    let snapshot = backend.capture()?;
    Config::check_protected_path(Path::new(EVIDENCE_PATH)).map_err(|e| e.to_string())?;
    match fs::remove_file(EVIDENCE_PATH) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    drop(snapshot);
    eprintln!(
        "Калибровка Turbo: пар — {repeats}, до {timeout_secs} с на замер (UID {uid}). Больше баллов — лучше. Ctrl+C — отмена с восстановлением настроек."
    );
    let evidence = with_restoration(&mut backend, |b| {
        let mut baseline = Vec::new();
        let mut candidate = Vec::new();
        b.apply(Mode::Active)?;
        let cool = b.sample()?;
        let mut warmed = false;
        for pair in 0..repeats {
            let order = if pair % 2 == 0 {
                [Mode::Active, Mode::Turbo]
            } else {
                [Mode::Turbo, Mode::Active]
            };
            let mut first = None;
            loop {
                if cancelled.load(Ordering::SeqCst) {
                    return Err("\nКалибровка отменена".into());
                }
                b.apply(Mode::Active)?;
                let gpu = b.cool_to(cool, &cancelled)?;
                if let Some((start, _)) = &first
                    && restart_pair(*start, gpu, &mut warmed)?
                {
                    eprintln!("Первый замер — прогрев. Повторяю пару при новой температуре GPU.");
                    first = None;
                }
                if cancelled.load(Ordering::SeqCst) {
                    return Err("Калибровка отменена".into());
                }
                let mode = order[usize::from(first.is_some())];
                b.apply(mode)?;
                eprintln!("Пара {}/{repeats} · {mode} — идёт замер", pair + 1);
                let trial = run_workload(
                    &command,
                    &user,
                    Duration::from_secs(timeout_secs),
                    &cancelled,
                    || b.sample(),
                )?;
                if trial.duration_secs < 10.0 {
                    return Err(
                        "Benchmark ended before 10s; no representative sustained measurement"
                            .into(),
                    );
                }
                eprintln!("✓ {mode} — замер завершён");
                if let Some((_, previous)) = first {
                    let (active, turbo) = if mode == Mode::Turbo {
                        (previous, trial)
                    } else {
                        (trial, previous)
                    };
                    baseline.push(active);
                    candidate.push(turbo);
                    break;
                }
                first = Some((gpu, trial));
            }
        }
        Ok(Evidence {
            version: 1,
            hardware,
            active: config.active.clone(),
            turbo: config.turbo.clone(),
            baseline,
            candidate,
            measured_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs(),
        })
    })?;
    // Hardware is restored before any disk eligibility or optional network request.
    if cancelled.load(Ordering::SeqCst) {
        return Err("Калибровка отменена. Исходные настройки восстановлены".into());
    }
    let acceptance = assess(
        &evidence.baseline,
        &evidence.candidate,
        Coverage::for_config(&config),
    );
    if let Ok(gain) = acceptance.as_ref() {
        if hardware_signature()? != evidence.hardware {
            return Err("Hardware changed during calibration".into());
        }
        persist(&evidence, Path::new(EVIDENCE_PATH))?;
        println!(
            "Turbo доступен: прирост в этом тесте {:.2}%. Исходные настройки восстановлены",
            gain * 100.0
        );
    }
    if ai {
        if let Some(advisor) = crate::ai::AiAdvisor::from_config(&config.auto) {
            if let Some(advice) = advisor.review_calibration(&evidence.summary()) {
                println!(
                    "Комментарий ИИ (не влияет на допуск): {:?}: {}",
                    advice.assessment, advice.reason
                );
            } else {
                eprintln!("ИИ недоступен. Использован результат локального теста");
            }
        } else {
            eprintln!("ИИ не настроен. Использован результат локального теста");
        }
    }
    acceptance
        .map(|_| ())
        .map_err(|e| format!("{e}; исходные настройки восстановлены; Turbo недоступен"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_policy_discovery_ignores_boost_file() {
        let root =
            std::env::temp_dir().join(format!("zenflow-policy-discovery-{}", std::process::id()));
        fs::create_dir_all(root.join("policy0")).unwrap();
        fs::create_dir_all(root.join("unrelated")).unwrap();
        fs::write(root.join("boost"), "1").unwrap();
        assert_eq!(cpu_policy_paths(&root).unwrap(), vec![root.join("policy0")]);
        fs::remove_dir_all(root).unwrap();
    }

    fn trial(score: f64) -> Trial {
        Trial {
            score,
            unit: "items/s".into(),
            duration_secs: 10.0,
            samples: 40,
            cpu_busy_samples: 35,
            gpu_busy_samples: 35,
            cpu_max_c: 65.0,
            gpu_max_c: Some(60.0),
            cpu_tail_rise_c: 0.5,
            gpu_tail_rise_c: Some(0.5),
        }
    }

    #[test]
    fn calibration_requires_repeated_significant_gain_and_stable_measured_temperatures() {
        let baseline = vec![trial(100.0), trial(100.5), trial(99.5)];
        let candidate = vec![trial(108.0), trial(108.5), trial(107.5)];
        let coverage = Coverage {
            cpu: true,
            gpu: true,
        };
        assert!(assess(&baseline, &candidate, coverage).is_ok());
        assert!(assess(&baseline[..1], &candidate[..1], coverage).is_err());
        assert!(assess(&baseline, &vec![trial(101.0); 3], coverage).is_err());
        assert!(
            assess(
                &baseline,
                &[trial(110.0), trial(105.0), trial(116.0)],
                coverage
            )
            .is_err()
        );
        for broken in [
            Trial {
                cpu_max_c: f32::NAN,
                ..trial(110.0)
            },
            Trial {
                cpu_max_c: 90.0,
                ..trial(110.0)
            },
            Trial {
                gpu_max_c: None,
                ..trial(110.0)
            },
            Trial {
                cpu_tail_rise_c: 5.0,
                ..trial(110.0)
            },
            Trial {
                cpu_busy_samples: 0,
                ..trial(110.0)
            },
            Trial {
                duration_secs: 0.01,
                ..trial(110.0)
            },
        ] {
            assert!(
                assess(
                    &baseline,
                    &[broken.clone(), broken.clone(), broken],
                    coverage
                )
                .is_err()
            );
        }
    }

    #[test]
    fn score_protocol_rejects_missing_metrics_extra_fields_and_nonfinite_scores() {
        assert_eq!(
            parse_score(br#"{"score":123.5,"unit":"items/s"}"#)
                .unwrap()
                .score,
            123.5
        );
        for bad in [
            br#"{"score":0,"unit":"items/s"}"#.as_slice(),
            br#"{"score":1e999,"unit":"items/s"}"#,
            br#"{"score":123}"#,
            br#"{"score":123,"unit":"items/s","passed":true}"#,
            b"log line\n{\"score\":123,\"unit\":\"items/s\"}",
        ] {
            assert!(parse_score(bad).is_err());
        }
    }

    #[test]
    fn evidence_is_invalidated_by_profile_or_hardware_changes() {
        let config = Config::default();
        let evidence = Evidence {
            version: 1,
            hardware: "fixture-machine".into(),
            active: config.active.clone(),
            turbo: config.turbo.clone(),
            baseline: vec![trial(100.0); 3],
            candidate: vec![trial(110.0); 3],
            measured_at: 1,
        };
        assert!(evidence.valid_for(&config, "fixture-machine"));
        assert!(!evidence.valid_for(&config, "other-machine"));
        let mut changed = config.clone();
        changed.turbo.cpu_governor = "powersave".into();
        assert!(!evidence.valid_for(&changed, "fixture-machine"));
        let mut forged = evidence.clone();
        forged.candidate.truncate(1);
        assert!(!forged.valid_for(&config, "fixture-machine"));
    }

    #[test]
    fn artificially_capped_active_cannot_be_a_stock_baseline() {
        let mut config = Config::default();
        config.active.gpu_power_limit_w = Some(130);
        assert!(validate_stock_active(&config, Some(145.0)).is_err());
        config.active.gpu_power_limit_w = Some(160);
        assert!(validate_stock_active(&config, Some(145.0)).is_err());
        config.active.gpu_power_limit_w = Some(145);
        assert!(validate_stock_active(&config, Some(145.0)).is_ok());
        assert!(validate_stock_active(&config, None).is_err());
        config.active.cpu_max_freq_mhz = Some(2800);
        assert!(validate_stock_active(&config, Some(145.0)).is_err());
        config.active.cpu_max_freq_mhz = None;
        config.active.cpu_epp = Some("power".into());
        assert!(validate_stock_active(&config, Some(145.0)).is_err());
    }

    #[test]
    fn calibration_rejects_settings_inherited_from_the_previous_trial() {
        for field in ["epp", "power", "offset", "persistence"] {
            let mut config = Config::default();
            match field {
                "epp" => config.turbo.cpu_epp = Some("performance".into()),
                "power" => config.active.gpu_power_limit_w = Some(145),
                "offset" => config.active.gpu_core_offset_mhz = Some(0),
                "persistence" => config.turbo.gpu_persistence = Some(true),
                _ => unreachable!(),
            }
            assert!(validate_trial_profiles(&config).is_err(), "{field}");
        }
        assert!(validate_trial_profiles(&Config::default()).is_ok());
    }

    #[test]
    fn cpu_only_workload_never_certifies_gpu_changes() {
        let mut config = Config::default();
        config.active.gpu_core_offset_mhz = Some(0);
        config.turbo.gpu_core_offset_mhz = Some(30);
        let baseline = vec![
            Trial {
                gpu_busy_samples: 0,
                ..trial(100.0)
            };
            3
        ];
        let candidate = vec![
            Trial {
                gpu_busy_samples: 0,
                ..trial(110.0)
            };
            3
        ];
        assert!(assess(&baseline, &candidate, Coverage::for_config(&config)).is_err());
        config.turbo.gpu_core_offset_mhz = Some(0);
        assert!(assess(&baseline, &candidate, Coverage::for_config(&config)).is_ok());
        config.turbo.gpu_power_limit_w = Some(160);
        assert!(assess(&baseline, &candidate, Coverage::for_config(&config)).is_err());
    }

    #[test]
    fn gpu_only_workload_never_certifies_cpu_changes() {
        let mut config = Config::default();
        config.active.gpu_power_limit_w = Some(145);
        config.turbo.gpu_power_limit_w = Some(160);
        let baseline = vec![
            Trial {
                cpu_busy_samples: 0,
                ..trial(100.0)
            };
            3
        ];
        let candidate = vec![
            Trial {
                cpu_busy_samples: 0,
                ..trial(110.0)
            };
            3
        ];
        assert!(assess(&baseline, &candidate, Coverage::for_config(&config)).is_err());
        config.turbo.cpu_governor = config.active.cpu_governor.clone();
        assert!(assess(&baseline, &candidate, Coverage::for_config(&config)).is_ok());
    }

    #[test]
    fn restoration_runs_after_partial_application_errors_cancellation_and_panics() {
        #[derive(Default)]
        struct Fake {
            value: i32,
            restores: usize,
            fail_restore: bool,
        }
        impl Backend for Fake {
            type Snapshot = i32;
            fn capture(&mut self) -> Result<i32, String> {
                Ok(self.value)
            }
            fn apply(&mut self, _: Mode) -> Result<(), String> {
                self.value = 99;
                Err("partial GPU write".into())
            }
            fn restore(&mut self, before: &i32) -> Result<(), String> {
                self.restores += 1;
                if self.fail_restore {
                    return Err("driver disappeared".into());
                }
                self.value = *before;
                Ok(())
            }
        }
        let mut fake = Fake {
            value: 7,
            ..Default::default()
        };
        assert!(
            with_restoration(&mut fake, |b| b.apply(Mode::Turbo))
                .unwrap_err()
                .contains("partial")
        );
        assert_eq!((fake.value, fake.restores), (7, 1));
        assert!(
            with_restoration(&mut fake, |b| {
                b.value = 8;
                Err::<(), _>("cancelled".into())
            })
            .is_err()
        );
        assert_eq!((fake.value, fake.restores), (7, 2));
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_restoration(&mut fake, |b| -> Result<(), String> {
                b.value = 33;
                panic!("synthetic panic")
            });
        }));
        assert!(panic.is_err());
        assert_eq!((fake.value, fake.restores), (7, 3));
        fake.fail_restore = true;
        assert!(
            with_restoration(&mut fake, |_| Ok(()))
                .unwrap_err()
                .contains("RESTORATION FAILED")
        );
    }

    fn test_user() -> Identity {
        let uid = unsafe { libc::geteuid() };
        assert_ne!(uid, 0, "process fixtures must run unprivileged");
        Identity::lookup(uid).unwrap()
    }

    #[test]
    fn adaptive_idle_plateau_above_cold_start() {
        let mut idle = GpuIdle::default();
        for sec in 0..10 {
            assert!(!idle.observe(sec, 55., 4));
        }
        assert!(idle.observe(10, 55., 4));
        assert!(!idle.observe(11, 55., 27));
        assert!(!idle.observe(12, 55., 0));
    }

    #[test]
    fn adaptive_rejects_drift_busy_hot_and_sparse_readings() {
        for (start, step, load) in [(60., -0.4, 1), (53., 0.3, 0), (55., 0., 20), (74., 0., 0)] {
            let mut idle = GpuIdle::default();
            for sec in 0..30 {
                assert!(!idle.observe(sec, start + step * sec as f32, load));
            }
        }
        let mut idle = GpuIdle::default();
        assert!(!idle.observe(0, 55., 0));
        assert!(!idle.observe(11, 55., 0));
    }

    #[test]
    fn adaptive_pair_skips_only_one_cold_start() {
        let mut warmed = false;
        assert!(restart_pair(Some(42.), Some(55.), &mut warmed).unwrap());
        assert!(!restart_pair(Some(55.), Some(53.), &mut warmed).unwrap());
        assert!(restart_pair(Some(55.), Some(59.), &mut warmed).is_err());
        assert!(restart_pair(Some(55.), None, &mut warmed).is_err());
        assert!(!restart_pair(None, None, &mut warmed).unwrap());
    }

    #[test]
    fn calibration_cooldown_reports_targets_and_remaining_time() {
        let target = Sample {
            cpu_c: 44.,
            gpu_c: Some(39.),
            ..cool_sample().unwrap()
        };
        let current = Sample {
            cpu_c: 54.,
            gpu_c: Some(43.),
            ..target
        };
        let line = cooldown_status(current, target, 24);
        assert!(line.contains("CPU 54.0 → 46.0°C"));
        assert!(line.contains("GPU 43.0°C (0%) · ≤41.0°C или стабильность"));
        assert!(line.contains("36 с"));
        let cpu = cool_sample().unwrap();
        let line = cooldown_status(cpu, cpu, 61);
        assert!(!line.contains("GPU"));
        assert!(line.contains("0 с"));
    }

    fn cool_sample() -> Result<Sample, String> {
        Ok(Sample {
            cpu_c: 55.0,
            gpu_c: None,
            cpu_busy: false,
            gpu_load: 0,
        })
    }

    #[test]
    fn failed_workload_explains_missing_builtin_dependency() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let command = [
            "/bin/sh",
            "-c",
            "printf 'CUDA cuBLAS runtime missing' >&2; exit 1",
        ]
        .map(OsString::from);
        let error = run_workload(
            &command,
            &test_user(),
            Duration::from_secs(2),
            &AtomicBool::new(false),
            cool_sample,
        )
        .unwrap_err();
        assert!(error.contains("CUDA cuBLAS runtime missing"), "{error}");
    }

    #[test]
    fn workload_rejects_root_identity_and_bounds_output() {
        assert!(Identity::lookup(0).is_err());
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let command =
            ["/bin/sh", "-c", "exec /usr/bin/head -c 65537 /dev/zero"].map(OsString::from);
        let result = run_workload(
            &command,
            &test_user(),
            Duration::from_secs(2),
            &AtomicBool::new(false),
            cool_sample,
        );
        assert!(result.unwrap_err().contains("64 KiB"));
    }

    #[test]
    fn timeout_cancel_and_thermal_error_kill_entire_workload_group() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let user = test_user();
        for failure in ["timeout", "cancel", "thermal"] {
            let cancelled = AtomicBool::new(false);
            let mut child_pid = 0;
            let mut calls = 0;
            let command =
                ["/bin/sh", "-c", "sleep 30 & printf '%s' \"$!\"; wait"].map(OsString::from);
            // Each test command only sleeps. No hardware, benchmark load or root.
            let dir = std::env::temp_dir()
                .join(format!("zenflow-group-{}-{failure}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            let pidfile = dir.join("child");
            let script = format!(
                "sleep 30 & printf '%s' \"$!\" > '{}'; wait",
                pidfile.display()
            );
            let command = [command[0].clone(), command[1].clone(), script.into()];
            let result = run_workload(
                &command,
                &user,
                Duration::from_millis(600),
                &cancelled,
                || {
                    calls += 1;
                    child_pid = fs::read_to_string(&pidfile)
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0);
                    if calls >= 2 {
                        if failure == "cancel" {
                            cancelled.store(true, Ordering::SeqCst);
                        }
                        if failure == "thermal" {
                            return Err("synthetic thermal limit".into());
                        }
                    }
                    cool_sample()
                },
            );
            assert!(result.is_err());
            assert!(child_pid > 0);
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let dead = fs::read_to_string(format!("/proc/{child_pid}/stat"))
                    .ok()
                    .is_none_or(|s| {
                        s.split_once(") ")
                            .is_some_and(|(_, tail)| tail.starts_with('Z'))
                    });
                if dead {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "workload descendant survived {failure}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn score_alone_and_missing_temperature_cannot_pass_as_measured_evidence() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let command = [
            "/bin/sh",
            "-c",
            "printf '%s' '{\"score\":999,\"unit\":\"items/s\"}'",
        ]
        .map(OsString::from);
        let trial = run_workload(
            &command,
            &test_user(),
            Duration::from_secs(2),
            &AtomicBool::new(false),
            cool_sample,
        )
        .unwrap();
        assert!(
            assess(
                &vec![trial.clone(); 3],
                &vec![trial; 3],
                Coverage {
                    cpu: true,
                    gpu: false
                }
            )
            .is_err()
        );
        let result = run_workload(
            &command,
            &test_user(),
            Duration::from_secs(2),
            &AtomicBool::new(false),
            || Err("CPU temperature required".into()),
        );
        assert!(result.unwrap_err().contains("temperature"));
    }

    #[test]
    fn termination_signal_fixture() {
        if std::env::var_os("ZENFLOW_SIGNAL_FIXTURE").is_none() {
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let signal = cancelled.clone();
        ctrlc::set_handler(move || {
            signal.store(true, Ordering::SeqCst);
        })
        .unwrap();
        println!("fixture-ready");
        std::io::stdout().flush().unwrap();
        let command = ["/bin/sleep", "30"].map(OsString::from);
        assert!(
            run_workload(
                &command,
                &test_user(),
                Duration::from_secs(5),
                &cancelled,
                cool_sample
            )
            .unwrap_err()
            .contains("Калибровка отменена")
        );
    }

    #[test]
    fn sigterm_uses_the_same_cancellation_path_as_sigint() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        use std::io::BufRead;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "calibration::tests::termination_signal_fixture",
                "--nocapture",
            ])
            .env("ZENFLOW_SIGNAL_FIXTURE", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            if line.contains("fixture-ready") {
                break;
            }
            line.clear();
        }
        assert!(line.contains("fixture-ready"));
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if start.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("SIGTERM did not cancel promptly");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
