use crate::auto::AutoDecision;
use crate::config::{AutoConfig, Mode};
use crate::hardware::HardwareState;
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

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

#[derive(Debug, Clone)]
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
            .or_else(|| config.ai_base_url.clone())?;
        let model = std::env::var("ZENFLOW_AI_MODEL")
            .ok()
            .or_else(|| config.ai_model.clone())?;
        let key_env = std::env::var("ZENFLOW_AI_KEY_ENV")
            .ok()
            .or_else(|| config.ai_key_env.clone())
            .unwrap_or_else(|| "ANYMODEL_API_KEY".into());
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

    fn recommend_with_cpu(
        &self,
        hw: &HardwareState,
        offline: &AutoDecision,
        cpu_usage: Option<f32>,
    ) -> Option<Mode> {
        let gpu = hw.gpu.as_ref().map(|g| {
            json!({"util_percent": g.util_gpu_percent, "power_w": g.power_draw_w, "limit_w": g.power_limit_w})
        }).unwrap_or(json!(null));
        let body = json!({
            "model": self.model,
            "temperature": 0,
            "max_tokens": 8,
            "messages": [
                {"role": "system", "content": "Return exactly one lowercase word: chill, active, or turbo. Choose a Linux power profile from telemetry. Never return anything else."},
                {"role": "user", "content": format!("CPU/GPU telemetry: cpu_percent={cpu_usage:?}, gpu={gpu}. Existing offline recommendation: {}. Return one word.", offline.target_mode)}
            ]
        });
        let response = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .ok()?
            .error_for_status()
            .ok()?
            .json::<ChatResponse>()
            .ok()?;
        let content = response
            .choices
            .first()?
            .message
            .content
            .trim()
            .to_ascii_lowercase();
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
