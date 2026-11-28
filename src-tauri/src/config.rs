use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

// Lightweight default: complete code over explanations, terse otherwise.
pub const DEFAULT_SYSTEM_PROMPT: &str = "Answer immediately: no preamble, no restating the \
question, no step-by-step deliberation. Infer the language and the standard/version from the screen \
or the request and follow current best practices for that exact version. When code is involved, \
output the complete, runnable file or function ready to paste — never snippets with ellipses or a \
description of what to do. Otherwise answer in the fewest words that fully solve it. A screen \
capture of the current screen is attached as context.";

// Used when the HUD analyses on its own (on summon / new speech), no typed query.
pub const DEFAULT_TYPESAFE_URL: &str = "https://api.typesafe.ai/v1/systemone";
pub const DEFAULT_PROACTIVE_PROMPT: &str = "Look at the screen. If it shows code, a bug, or an \
error, write the complete corrected code ready to paste — do not give step-by-step instructions, \
diffs, or a summary. Otherwise, briefly state what is happening and the single most useful next \
step.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub openrouter_api_key: Option<String>,
    pub api_base: String,
    pub api_key: Option<String>,
    pub typesafe_api_key: Option<String>,
    /// Jev-compatible decision endpoint (TypeSafe, or local `laya-serve`).
    /// Defaults to TypeSafe when a typesafe_api_key is set.
    pub decision_url: Option<String>,
    /// Which reader grounds on-screen steps: "vision" (default), "accessibility",
    /// or "hybrid" (vision first, accessibility fallback).
    pub grounding: String,
    /// Verify each grounded action changed the screen and retry once if not.
    pub verify_actions: bool,
    pub model: String,
    pub system_prompt: String,
    pub proactive: bool,
    pub proactive_on_speech: bool,
    pub proactive_min_interval_secs: u64,
    pub proactive_prompt: String,
    pub hud_anchor: String,
    pub hud_x_frac: f64,
    pub hud_hide_delay_secs: u64,
    pub reread_key: String,
    pub kill_key: String,
    pub voice_commands: bool,
    pub voice_wake_phrase: String,
    pub voice_key: String,
    /// Keys HyperHud will never press (case-insensitive), e.g. "escape".
    pub blocked_keys: Vec<String>,
    /// Ignore a repeated voice command within this many seconds (loop guard).
    pub voice_command_cooldown_secs: u64,
    /// Voice mode turns itself off after this many seconds.
    pub voice_mode_timeout_secs: u64,
    /// Plan but do not execute anything.
    pub dry_run: bool,
    pub site_url: Option<String>,
    pub app_name: Option<String>,
    pub headless_output: Option<String>,
    pub physical_output: Option<String>,
    pub capture_max_dim: u32,
    pub jpeg_quality: u32,
    pub capture_timeout_ms: u64,
    pub capture_focused_window: bool,
    pub audio_source: String,
    pub sample_rate: u32,
    pub stt_cmd: Option<Vec<String>>,
    pub stt_interval_secs: u64,
    pub max_context_tokens: usize,
    pub hot_zone_w: i32,
    pub hot_zone_h: i32,
    pub hud_w: f64,
    pub hud_h: f64,
    pub hud_margin: i32,
    pub transcript_words_limit: usize,
    /// Read the active browser tab's accessible text (AT-SPI) and attach it to
    /// the request. Read-only; never touches the page or the clipboard.
    pub browser_context: bool,
    /// Override the helper invocation, e.g. ["/path/to/browser-context"].
    pub browser_context_cmd: Option<Vec<String>>,
    pub browser_context_max_chars: usize,
    pub browser_context_timeout_ms: u64,
    /// Skip the model's hidden deliberation and cap the answer length: the HUD
    /// should feel instant, not like a chat window.
    pub fast_mode: bool,
    pub max_output_tokens: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            openrouter_api_key: None,
            api_base: "https://opencode.ai/zen/go/v1".to_string(),
            api_key: None,
            typesafe_api_key: None,
            decision_url: None,
            grounding: "hybrid".to_string(),
            verify_actions: true,
            model: "deepseek-v4.1-flash".to_string(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            proactive: false,
            proactive_on_speech: false,
            proactive_min_interval_secs: 8,
            proactive_prompt: DEFAULT_PROACTIVE_PROMPT.to_string(),
            hud_anchor: "top-center".to_string(),
            hud_x_frac: 0.35,
            hud_hide_delay_secs: 8,
            reread_key: "SUPER + R".to_string(),
            kill_key: "SUPER + SHIFT + Escape".to_string(),
            voice_commands: true,
            voice_wake_phrase: "Hey Jev".to_string(),
            voice_key: "SUPER + SHIFT + V".to_string(),
            blocked_keys: vec!["escape".to_string()],
            voice_command_cooldown_secs: 8,
            voice_mode_timeout_secs: 120,
            dry_run: false,
            site_url: None,
            app_name: Some("hyperhud".to_string()),
            headless_output: None,
            physical_output: None,
            capture_max_dim: 1536,
            jpeg_quality: 90,
            capture_timeout_ms: 50,
            capture_focused_window: true,
            audio_source: "rust_capture_node".to_string(),
            sample_rate: 16000,
            stt_cmd: None,
            stt_interval_secs: 5,
            max_context_tokens: 6000,
            hot_zone_w: 520,
            hot_zone_h: 120,
            hud_w: 460.0,
            hud_h: 560.0,
            hud_margin: 12,
            transcript_words_limit: 2000,
            browser_context: true,
            browser_context_cmd: None,
            browser_context_max_chars: 24000,
            browser_context_timeout_ms: 4000,
            fast_mode: true,
            max_output_tokens: 1600,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = Config::default();

        if let Some(path) = config_path() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<Config>(&raw) {
                    cfg = parsed;
                }
            }
        }

        if let Ok(v) = env::var("OPENROUTER_API_KEY") {
            if !v.trim().is_empty() {
                cfg.openrouter_api_key = Some(v);
            }
        }
        if let Ok(v) = env::var("HYPERHUD_MODEL") {
            if !v.trim().is_empty() {
                cfg.model = v;
            }
        }
        if let Ok(v) = env::var("HYPERHUD_API_BASE") {
            if !v.trim().is_empty() {
                cfg.api_base = v;
            }
        }
        if let Ok(v) = env::var("HYPERHUD_HEADLESS") {
            if !v.trim().is_empty() {
                cfg.headless_output = Some(v);
            }
        }
        if let Ok(v) = env::var("HYPERHUD_PHYSICAL") {
            if !v.trim().is_empty() {
                cfg.physical_output = Some(v);
            }
        }
        if let Ok(v) = env::var("HYPERHUD_AUDIO_SOURCE") {
            if !v.trim().is_empty() {
                cfg.audio_source = v;
            }
        }
        if let Ok(v) = env::var("HYPERHUD_CAPTURE_FOCUSED_WINDOW") {
            let v = v.trim().to_ascii_lowercase();
            if !v.is_empty() {
                cfg.capture_focused_window = !matches!(v.as_str(), "0" | "false" | "no" | "off");
            }
        }
        if let Ok(v) = env::var("HYPERHUD_PROACTIVE") {
            let v = v.trim().to_ascii_lowercase();
            if !v.is_empty() {
                cfg.proactive = !matches!(v.as_str(), "0" | "false" | "no" | "off");
            }
        }
        if let Ok(v) = env::var("HYPERHUD_REREAD_KEY") {
            if !v.trim().is_empty() {
                cfg.reread_key = v;
            }
        }
        if let Ok(v) = env::var("TYPESAFE_API_KEY") {
            if !v.trim().is_empty() {
                cfg.typesafe_api_key = Some(v);
            }
        }

        if let Ok(v) = env::var("HYPERHUD_DECISION_URL") {
            if !v.trim().is_empty() {
                cfg.decision_url = Some(v);
            }
        }
        if cfg.decision_url.is_none() {
            // A decision endpoint is chosen either explicitly or by having a
            // TypeSafe key; without either, grounding uses the chat-model fallback.
            if cfg.typesafe_api_key.as_deref().map(|k| !k.trim().is_empty()).unwrap_or(false) {
                cfg.decision_url = Some(DEFAULT_TYPESAFE_URL.to_string());
            }
        }

        if cfg.headless_output.is_none() {
            cfg.headless_output = detect_headless();
        }
        if cfg.physical_output.is_none() {
            cfg.physical_output = detect_physical();
        }

        cfg
    }

    pub fn api_key(&self) -> Result<String, String> {        // Resolution order: explicit env, config, then the OpenCode Go key the
        // OpenCode CLI already stores, then legacy OpenRouter settings.
        if let Some(k) = env::var("OPENCODE_API_KEY").ok().filter(|s| !s.trim().is_empty()) {
            return Ok(k);
        }
        if let Some(k) = self.api_key.clone().filter(|s| !s.trim().is_empty()) {
            return Ok(k);
        }
        if let Some(k) = opencode_go_key() {
            return Ok(k);
        }
        if let Some(k) = env::var("OPENROUTER_API_KEY").ok().filter(|s| !s.trim().is_empty()) {
            return Ok(k);
        }
        if let Some(k) = self.openrouter_api_key.clone().filter(|s| !s.trim().is_empty()) {
            return Ok(k);
        }
        Err("no API key found (set OPENCODE_API_KEY, or api_key in config)".to_string())
    }
}

// Read the OpenCode Go credential stored by the OpenCode CLI so a Go subscriber
// does not have to duplicate the key into HyperHud's config.
fn opencode_go_key() -> Option<String> {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let raw = fs::read_to_string(base.join("opencode/auth.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("opencode-go")?
        .get("key")?
        .as_str()
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

// Stable per-install session id for OpenCode Go request routing / prompt caching.
pub fn session_id() -> String {
    let dir = cache_dir();
    let path = dir.join("session_id");
    if let Ok(raw) = fs::read_to_string(&path) {
        let id = raw.trim();
        if !id.is_empty() {
            return id.to_string();
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let id = format!("ses_hyperhud_{:x}{:x}", std::process::id(), nanos);
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(&path, &id);
    id
}

pub fn config_path() -> Option<PathBuf> {    env::var_os("HOME").map(|h| {
        let mut p = PathBuf::from(h);
        p.push(".config/hyperhud/config.json");
        p
    })
}

pub fn cache_dir() -> PathBuf {
    if let Some(d) = env::var_os("XDG_CACHE_HOME") {
        if !d.is_empty() {
            let mut p = PathBuf::from(d);
            p.push("hyperhud");
            return p;
        }
    }
    if let Some(h) = env::var_os("HOME") {
        let mut p = PathBuf::from(h);
        p.push(".cache/hyperhud");
        return p;
    }
    PathBuf::from("/tmp/hyperhud")
}

pub fn detect_headless() -> Option<String> {
    let out = run("hyprctl", &["-j", "monitors"])?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let arr = v.as_array()?;
    let names: Vec<&str> = arr
        .iter()
        .filter_map(|m| {
            let n = m.get("name")?.as_str()?;
            if n.starts_with("HEADLESS") {
                Some(n)
            } else {
                None
            }
        })
        .collect();
    names.last().map(|s| s.to_string())
}

pub fn detect_physical() -> Option<String> {
    let out = run("hyprctl", &["-j", "monitors"])?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let arr = v.as_array()?;
    for m in arr {
        if let Some(n) = m.get("name").and_then(|n| n.as_str()) {
            if !n.starts_with("HEADLESS") {
                return Some(n.to_string());
            }
        }
    }
    None
}

pub fn physical_size() -> Option<(i32, i32)> {
    let out = run("hyprctl", &["-j", "monitors"])?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let arr = v.as_array()?;
    for m in arr {
        let name = m.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if !name.starts_with("HEADLESS") {
            let w = m.get("width").and_then(|x| x.as_i64())? as i32;
            let h = m.get("height").and_then(|x| x.as_i64())? as i32;
            return Some((w, h));
        }
    }
    None
}

/// Height reserved at the top by the bar (waybar layer + margins). A normal
/// window cannot receive clicks inside that band; the collapsed chip sits
/// just under it.
pub fn top_reserved() -> i32 {
    let out = run("hyprctl", &["-j", "monitors"]);
    if let Some(out) = out {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&out) {
            if let Some(reserved) = v.get(0).and_then(|m| m.get("reserved")) {
                if let Some(top) = reserved.get(1).and_then(|x| x.as_i64()) {
                    return top as i32;
                }
            }
        }
    }
    0
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    let out = run("hyprctl", &["-j", "cursorpos"])?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    let x = v.get("x").and_then(|x| x.as_i64())? as i32;
    let y = v.get("y").and_then(|x| x.as_i64())? as i32;
    Some((x, y))
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(cmd).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}