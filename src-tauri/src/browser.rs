use serde::Deserialize;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Page text pulled from the active browser tab through AT-SPI.
///
/// This is read-only and deliberately separate from the screenshot: the image
/// is what the user sees in the window, while this is the full accessible text
/// of the page, including what is below the fold or too small to read in a JPEG.
#[derive(Debug, Clone)]
pub struct PageContext {
    pub text: String,
    pub title: String,
    pub url: String,
    pub source: String,
}

impl PageContext {
    pub fn as_prompt_block(&self) -> String {
        let mut out = if self.source == "meeting" {
            String::from(
                "Active meeting window (read-only; participants, chat and captions from the page/accessibility tree; the screenshot may crop them):",
            )
        } else {
            String::from(
                "Active browser tab (accessibility tree, read-only; includes page text the screenshot may crop or miss):",
            )
        };
        if !self.url.trim().is_empty() {
            out.push_str(&format!("\nURL: {}", self.url.trim()));
        }
        if !self.title.trim().is_empty() {
            out.push_str(&format!("\nTitle: {}", self.title.trim()));
        }
        out.push_str("\n---\n");
        out.push_str(self.text.trim());
        out.push_str("\n---");
        out
    }
}

#[derive(Deserialize)]
struct Raw {
    ok: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    outline: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    source: String,
}

/// Locate the helper: an explicit config command, then HyperHud's installed
/// helper, then whatever `browser-context` is on PATH.
pub fn default_cmd() -> Vec<String> {
    if let Ok(v) = std::env::var("HYPERHUD_BROWSER_CONTEXT") {
        let parts: Vec<String> = v.split_whitespace().map(|s| s.to_string()).collect();
        if !parts.is_empty() {
            return parts;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let mut p = PathBuf::from(home);
        p.push(".local/bin/browser-context");
        if p.is_file() {
            return vec![p.to_string_lossy().to_string()];
        }
    }
    vec!["browser-context".to_string()]
}

/// Run the helper with a hard timeout so a stuck AT-SPI call never holds up a
/// query. Returns None on any failure; the caller keeps the screenshot path.
pub fn read(cmd: Vec<String>, max_chars: usize, timeout_ms: u64) -> Option<PageContext> {
    if cmd.is_empty() {
        return None;
    }
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .arg("--max-chars")
        .arg(max_chars.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(500));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let mut raw = String::new();
    child.stdout.take()?.read_to_string(&mut raw).ok()?;
    let parsed: Raw = serde_json::from_str(raw.trim()).ok()?;
    if !parsed.ok {
        return None;
    }

    // The outline carries the same text plus role tags (<link>, <button>,
    // <entry>), which gives the model structure without shipping raw HTML.
    let body = if parsed.outline.trim().is_empty() {
        parsed.text
    } else {
        parsed.outline
    };
    let body = body.trim().to_string();
    if body.is_empty() {
        return None;
    }
    Some(PageContext {
        text: body,
        title: parsed.title,
        url: parsed.url,
        source: if parsed.source.is_empty() { "atspi".to_string() } else { parsed.source },
    })
}
