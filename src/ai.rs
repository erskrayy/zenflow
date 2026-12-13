use crate::auto::AutoDecision;
use crate::config::{AutoConfig, Mode};
use crate::hardware::HardwareState;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

const NIM_BASE_URL: &str = "https://integrate.api.nvidia.com/v1";
const NIM_MODEL: &str = "nvidia/nemotron-3.5-lightning-30b-a3b";

/// Only aggregated benchmark evidence crosses the network. The model cannot
/// certify stability or change hardware; the local calibration owns that gate.
#[derive(Debug, Clone, Serialize)]
pub struct CalibrationSummary {
    pub baseline_score: f64,
    pub candidate_score: f64,
    pub baseline_cpu_max_c: Option<f32>,
    pub candidate_cpu_max_c: Option<f32>,
    pub baseline_gpu_max_c: Option<f32>,
    pub candidate_gpu_max_c: Option<f32>,
    pub local_accepted: bool,
}

impl CalibrationSummary {
    fn is_valid(&self) -> bool {
        [self.baseline_score, self.candidate_score]
            .into_iter()
            .all(|v| v.is_finite() && v > 0.0)
            && [
                self.baseline_cpu_max_c,
                self.candidate_cpu_max_c,
                self.baseline_gpu_max_c,
                self.candidate_gpu_max_c,
            ]
            .into_iter()
            .flatten()
            .all(|v| v.is_finite() && (0.0..=150.0).contains(&v))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationAssessment {
    KeepBaseline,
    AcceptCandidate,
    Retest,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalibrationAdvice {
    pub assessment: CalibrationAssessment,
    pub reason: String,
}

fn parse_calibration_advice(content: &str) -> Option<CalibrationAdvice> {
    let advice: CalibrationAdvice = serde_json::from_str(content).ok()?;
    if advice.reason.trim().is_empty()
        || advice.reason.len() > 600
        || advice.reason.chars().any(char::is_control)
    {
        return None;
    }
    Some(advice)
}

/// An optional background note, never an input to profile application.
pub struct AiFeedback {
    advisor: Option<AiAdvisor>,
    pending: Option<Receiver<Option<Mode>>>,
    next_request: Instant,
}

impl AiFeedback {
    pub fn new(config: &AutoConfig) -> Self {
        Self {
            advisor: AiAdvisor::from_config(config),
            pending: None,
            next_request: Instant::now(),
        }
    }

    pub fn reconfigure(&mut self, config: &AutoConfig) {
        self.advisor = AiAdvisor::from_config(config);
        // Results from the old configuration are stale, but changing settings
        // must never reset the deadline charged to its last request.
        self.pending = None;
    }

    pub fn annotate(
        &mut self,
        hw: &HardwareState,
        decision: &mut AutoDecision,
        cpu_usage: Option<f32>,
    ) {
        let telemetry_ready = hw.gpu_error.is_none()
            && cpu_usage.is_some_and(|value| value.is_finite() && (0.0..=100.0).contains(&value));
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(Some(mode)) => {
                    if telemetry_ready {
                        append_note(decision, mode);
                    }
                    self.pending = None;
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !telemetry_ready {
            return;
        }
        let Some(advisor) = self.advisor.clone() else {
            return;
        };
        let hw = hw.clone();
        let offline = decision.clone();
        self.start_request(Instant::now(), move || {
            advisor.recommend_with_cpu(&hw, &offline, cpu_usage)
        });
    }

    fn start_request(
        &mut self,
        now: Instant,
        request: impl FnOnce() -> Option<Mode> + Send + 'static,
    ) -> bool {
        if self.pending.is_some() || now < self.next_request {
            return false;
        }
        // Charge the interval before starting, including spawn/network/parse failures.
        self.next_request = now + Duration::from_secs(60);
        let (sender, receiver) = mpsc::channel();
        if std::thread::Builder::new()
            .name("zenflow-ai-advisory".into())
            .spawn(move || {
                let _ = sender.send(request());
            })
            .is_ok()
        {
            self.pending = Some(receiver);
        }
        true
    }
}

fn append_note(decision: &mut AutoDecision, advice: Mode) {
    if advice != decision.target_mode {
        return;
    }
    decision
        .reason
        .push_str(&format!("; AI-подсказка: {advice} (не управляет профилем)"));
}

#[derive(Clone)]
pub struct AiAdvisor {
    client: Client,
    endpoint: String,
    model: String,
    key: String,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: String,
}

impl AiAdvisor {
    pub fn from_env() -> Option<Self> {
        Self::from_config(&AutoConfig::default())
    }

    pub fn from_config(config: &AutoConfig) -> Option<Self> {
        let base_url = std::env::var("ZENFLOW_AI_BASE_URL")
            .ok()
            .or_else(|| config.ai_base_url.clone())
            .unwrap_or_else(|| NIM_BASE_URL.into());
        let model = std::env::var("ZENFLOW_AI_MODEL")
            .ok()
            .or_else(|| config.ai_model.clone())
            .unwrap_or_else(|| NIM_MODEL.into());
        let key_env = std::env::var("ZENFLOW_AI_KEY_ENV")
            .ok()
            .or_else(|| config.ai_key_env.clone())
            .unwrap_or_else(|| {
                if base_url.trim_end_matches('/') == NIM_BASE_URL {
                    "NVIDIA_API_KEY".into()
                } else {
                    "ANYMODEL_API_KEY".into()
                }
            });
        let key = std::env::var(key_env).ok()?;
        if base_url.trim().is_empty() || model.trim().is_empty() || key.is_empty() {
            return None;
        }
        Some(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .ok()?,
            endpoint: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            model,
            key,
        })
    }

    pub fn recommend(&self, hw: &HardwareState, offline: &AutoDecision) -> Option<Mode> {
        self.recommend_with_cpu(hw, offline, None)
    }

    /// Optional interpretation after measurements. A positive opinion must never
    /// override a failed local check, missing sensors, or absent measured gain.
    pub fn review_calibration(&self, summary: &CalibrationSummary) -> Option<CalibrationAdvice> {
        if !summary.is_valid() {
            return None;
        }
        let body = json!({
            "model": self.model,
            "temperature": 0,
            "max_tokens": 256,
            "messages": [
                {"role": "system", "content": "Review aggregate power-profile benchmark evidence. Return only JSON with exactly assessment (keep_baseline, accept_candidate, or retest) and reason (a short single-line explanation). Scores are higher-is-better. Unknown sensor temperatures are not proof of safety. You cannot certify stability, change settings, or override local_accepted=false. No commands or tuning values."},
                {"role": "user", "content": serde_json::to_string(summary).ok()?}
            ]
        });
        let mut advice = parse_calibration_advice(&self.request(body)?)?;
        if !summary.local_accepted && advice.assessment == CalibrationAssessment::AcceptCandidate {
            advice.assessment = CalibrationAssessment::Retest;
            advice.reason = "Local verification failed; AI cannot approve Turbo.".into();
        }
        Some(advice)
    }

    fn request(&self, mut body: serde_json::Value) -> Option<String> {
        if self.model.starts_with("nvidia/nemotron-3.5-lightning") {
            body["chat_template_kwargs"] = json!({"enable_thinking": false});
        }
        let response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .ok()?
            .error_for_status()
            .ok()?;
        let mut content = String::new();
        response.take(32_769).read_to_string(&mut content).ok()?;
        if content.len() > 32_768 {
            return None;
        }
        let response: ChatResponse = serde_json::from_str(&content).ok()?;
        Some(response.choices.first()?.message.content.trim().to_string())
    }

    fn recommend_with_cpu(
        &self,
        hw: &HardwareState,
        offline: &AutoDecision,
        cpu_usage: Option<f32>,
    ) -> Option<Mode> {
        let gpu = hw.gpu.as_ref().map(|g| {
            json!({"util_percent": g.util_gpu_percent, "power_w": g.power_draw_w, "limit_w": g.power_limit_w, "temperature_c": g.temperature_c})
        }).unwrap_or(json!(null));
        let body = json!({
            "model": self.model,
            "temperature": 0,
            "max_tokens": 8,
            "messages": [
                {"role": "system", "content": "Return exactly one lowercase word: chill, active, or turbo. Choose a Linux power profile from telemetry. Never return anything else."},
                {"role": "user", "content": format!("CPU/GPU telemetry: cpu_percent={cpu_usage:?}, cpu_temperature_c={:?}, gpu={gpu}. Existing offline recommendation: {}. Return one word.", hw.cpu.temperature_c, offline.target_mode)}
            ]
        });
        let content = self.request(body)?.to_ascii_lowercase();
        parse_mode(&content)
    }
}

fn parse_mode(value: &str) -> Option<Mode> {
    match value {
        "chill" => Some(Mode::Chill),
        "active" => Some(Mode::Active),
        "turbo" => Some(Mode::Turbo),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_advice_is_structured_bounded_and_not_hardware_authority() {
        let advice =
            parse_calibration_advice(r#"{"assessment":"retest","reason":"Variance is too high"}"#)
                .unwrap();
        assert_eq!(advice.assessment, CalibrationAssessment::Retest);
        assert!(
            parse_calibration_advice(
                r#"{"assessment":"accept_candidate","reason":"ok","command":"sudo reboot"}"#
            )
            .is_none()
        );
        assert!(parse_calibration_advice(r#"{"assessment":"overclock","reason":"ok"}"#).is_none());
        assert!(
            parse_calibration_advice(r#"{"assessment":"retest","reason":"\u001b[31mred"}"#)
                .is_none()
        );
    }

    #[test]
    fn calibration_summary_rejects_bad_scores_before_network() {
        let summary = CalibrationSummary {
            baseline_score: 100.0,
            candidate_score: f64::NAN,
            baseline_cpu_max_c: Some(60.0),
            candidate_cpu_max_c: Some(62.0),
            baseline_gpu_max_c: None,
            candidate_gpu_max_c: None,
            local_accepted: false,
        };
        assert!(!summary.is_valid());
        let valid = CalibrationSummary {
            candidate_score: 104.0,
            ..summary
        };
        assert!(valid.is_valid());
        let payload = serde_json::to_value(valid).unwrap();
        assert_eq!(payload.as_object().unwrap().len(), 7);
        assert!(payload.get("processes").is_none());
    }

    #[test]
    fn remote_approval_cannot_override_failed_local_calibration() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/chat/completions", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            loop {
                let count = socket.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&request[..end]);
                    let length: usize = header
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse().ok())
                        })
                        .unwrap();
                    if request.len() >= end + 4 + length {
                        sender
                            .send(
                                serde_json::from_slice::<serde_json::Value>(&request[end + 4..])
                                    .unwrap(),
                            )
                            .unwrap();
                        break;
                    }
                }
            }
            let response = json!({"choices":[{"message":{"content":"{\"assessment\":\"accept_candidate\",\"reason\":\"Looks fast\"}"}}]}).to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });
        let advisor = AiAdvisor {
            client: Client::builder()
                .timeout(Duration::from_secs(2))
                .no_proxy()
                .build()
                .unwrap(),
            endpoint,
            model: NIM_MODEL.into(),
            key: "test-key".into(),
        };
        let summary = CalibrationSummary {
            baseline_score: 100.0,
            candidate_score: 99.0,
            baseline_cpu_max_c: Some(60.0),
            candidate_cpu_max_c: Some(61.0),
            baseline_gpu_max_c: None,
            candidate_gpu_max_c: None,
            local_accepted: false,
        };
        let advice = advisor.review_calibration(&summary).unwrap();
        assert_eq!(advice.assessment, CalibrationAssessment::Retest);
        let body = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        let sent: serde_json::Value =
            serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(sent, serde_json::to_value(summary).unwrap());
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        worker.join().unwrap();
    }

    #[test]
    fn only_concrete_modes_are_accepted() {
        assert_eq!(parse_mode("chill"), Some(Mode::Chill));
        assert_eq!(parse_mode("active"), Some(Mode::Active));
        assert_eq!(parse_mode("turbo"), Some(Mode::Turbo));
        assert_eq!(parse_mode("auto"), None);
        assert_eq!(parse_mode("turbo\nexplain"), None);
    }

    #[test]
    fn contradictory_advice_cannot_change_application_or_hysteresis() {
        let mut decision = AutoDecision {
            target_mode: Mode::Chill,
            changed: false,
            reason: "waiting".into(),
        };
        append_note(&mut decision, Mode::Turbo);
        assert_eq!(decision.target_mode, Mode::Chill);
        assert!(!decision.changed);
        assert!(!decision.reason.contains("Turbo"));
    }

    #[test]
    fn failed_advisory_requests_are_rate_limited() {
        let mut feedback = AiFeedback::new(&AutoConfig::default());
        let now = Instant::now();
        assert!(feedback.start_request(now, || None));
        assert_eq!(
            feedback
                .pending
                .take()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            None
        );
        assert!(
            !feedback.start_request(now + Duration::from_secs(59), || panic!("must not request"))
        );
        assert!(feedback.start_request(now + Duration::from_secs(60), || Some(Mode::Active)));
        assert_eq!(
            feedback
                .pending
                .take()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap(),
            Some(Mode::Active)
        );
    }

    #[test]
    fn completed_advice_requires_healthy_current_telemetry() {
        for (cpu_usage, gpu_error, expected_note) in [
            (None, None, false),
            (Some(10.0), Some("disconnected".to_string()), false),
            (Some(10.0), None, true),
        ] {
            let hw = HardwareState {
                cpu: crate::hardware::cpu::CpuInfo {
                    model: "fixture".into(),
                    core_count: 2,
                    thread_count: 4,
                    current_governor: "powersave".into(),
                    available_governors: vec![],
                    avg_freq_mhz: 1000.0,
                    core_freqs_mhz: vec![],
                    temperature_c: None,
                    scaling_driver: "fixture".into(),
                    epp: None,
                },
                gpu: None,
                intel: None,
                gpu_error,
                memory: crate::hardware::memory::MemoryInfo {
                    total_mb: 4096,
                    used_mb: 1024,
                    available_mb: 3072,
                    swap_total_mb: 0,
                    swap_used_mb: 0,
                },
            };
            let mut feedback = AiFeedback::new(&AutoConfig::default());
            feedback.advisor = None; // The fixture must never use the caller's AI environment.
            let (sender, receiver) = mpsc::channel();
            sender.send(Some(Mode::Chill)).unwrap();
            feedback.pending = Some(receiver);
            let mut decision = AutoDecision {
                target_mode: Mode::Chill,
                changed: false,
                reason: "offline".into(),
            };
            feedback.annotate(&hw, &mut decision, cpu_usage);
            assert_eq!(decision.reason.contains("AI-подсказка:"), expected_note);
            assert_eq!(decision.target_mode, Mode::Chill);
            assert!(!decision.changed);
        }
    }
}
