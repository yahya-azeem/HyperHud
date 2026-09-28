use crate::config::Config;
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub enum HudStatus {
    Idle,
    Listening,
    Processing,
    Streaming,
    Error(String),
    SttUnavailable,
}

impl HudStatus {
    pub fn key(&self) -> &'static str {
        match self {
            HudStatus::Idle => "idle",
            HudStatus::Listening => "listening",
            HudStatus::Processing => "processing",
            HudStatus::Streaming => "streaming",
            HudStatus::Error(_) => "error",
            HudStatus::SttUnavailable => "stt-unavailable",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub jpeg_base64: String,
    pub width: u32,
    pub height: u32,
    pub elapsed_ms: u64,
}

pub struct AppState {
    pub config: Config,
    pub transcript: VecDeque<String>,
    pub history: Vec<serde_json::Value>,
    pub last_capture: Option<CapturedFrame>,
    pub status: HudStatus,
    pub stt_enabled: bool,
    pub expanded: bool,
    pub voice_listening: bool,
    pub voice_since_ms: u64,
    pub last_voice_cmd: String,
    pub last_voice_ms: u64,
    pub last_phys: (i32, i32),
    pub session_id: String,
    pub last_auto_ms: u64,
    pub run_gen: u64,
}

pub type SharedState = std::sync::Arc<Mutex<AppState>>;

impl AppState {
    pub fn new(config: Config) -> Self {
        let last_phys = crate::config::physical_size().unwrap_or((1920, 1080));
        AppState {
            config,
            transcript: VecDeque::new(),
            history: Vec::new(),
            last_capture: None,
            status: HudStatus::Idle,
            stt_enabled: false,
            expanded: false,
            voice_listening: false,
            voice_since_ms: 0,
            last_voice_cmd: String::new(),
            last_voice_ms: 0,
            last_phys,
            session_id: crate::config::session_id(),
            last_auto_ms: 0,
            run_gen: 0,
        }
    }

    pub fn push_transcript(&mut self, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.transcript.push_back(text);
        // sliding-window pruning: keep the most recent ~N words
        let mut total_words = 0usize;
        let mut keep_from = self.transcript.len();
        for (i, seg) in self.transcript.iter().enumerate().rev() {
            total_words += seg.split_whitespace().count();
            if total_words > self.config.transcript_words_limit {
                break;
            }
            keep_from = i;
        }
        if keep_from > 0 {
            for _ in 0..keep_from {
                self.transcript.pop_front();
            }
        }
    }

    pub fn transcript_tail(&self) -> String {
        self.transcript.iter().cloned().collect::<Vec<_>>().join(" ")
    }
}