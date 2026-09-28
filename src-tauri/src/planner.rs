// Turns one spoken/typed command into ordered atomic steps with an LLM. Ported
// from jev-use Sources/JevCore/Planner.swift. The provider/model comes from the
// HyperHud config (OpenCode Go by default), not OpenRouter.

use crate::state::SharedState;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, serde::Serialize)]
pub struct PlanStep {
    pub kind: String,
    pub target: Option<String>,
    pub text: Option<String>,
    pub ordinal: Option<i64>,
    pub amount: Option<i64>,
}

impl PlanStep {
    pub fn summary(&self) -> String {
        let t = |fallback: &str| self.target.clone().unwrap_or_else(|| fallback.to_string());
        match self.kind.as_str() {
            "open_app" => format!("Open {}", t("app")),
            "open_url" => format!("Open {}", t("site")),
            "open_folder" => format!("Open {} folder", t("folder")),
            "click" => format!("Click {}", t("control")),
            "focus_input" => format!("Focus {}", t("input")),
            "type_text" => format!("Type {}", self.text.clone().unwrap_or_default()),
            "press_key" => format!("Press {}", t("key")),
            "menu" => format!("Menu {}", t("")),
            "scroll" => {
                let n = self.amount.unwrap_or(1);
                format!("Scroll {}{}", t("down"), if n > 1 { format!(" {n} times") } else { String::new() })
            }
            "skip" => format!("Skip {} {} seconds", t("forward"), self.amount.unwrap_or(5)),
            "quit_app" => format!("Quit {}", t("app")),
            other => format!("{other} {}", t("")),
        }
    }
}

const SYSTEM: &str = r#"You convert one spoken command for a Linux desktop into an ordered list of atomic steps for a desktop controller. Output only steps from this vocabulary (field `kind`):
- open_app: target = app name ("Firefox", "Code", "Files").
- open_url: target = web address such as "youtube.com" or "x.com" (a site name means its address). Opening a site also opens the browser; do not add open_app for the browser unless the user named a specific browser.
- open_folder: target = folder name ("Desktop", "Downloads", "Projects").
- click: target = short description of the control or link as it would be labelled on screen ("Search button", "video result", "Post button"); ordinal = 1 for "first", 2 for "second", -1 for "last" when spoken.
- focus_input: target = description of the input.
- type_text: text = the exact words to type, nothing else; target = description of the input if the user named one, else null.
- press_key: target = one of return, space, escape, left, right, up, down, tab.
- menu: target = menu item name ("New Window", "New Tab", "Save").
- scroll: target = up or down; amount = times (default 1).
- skip: target = forward or back; amount = seconds.
- quit_app: target = app name.
Rules: keep the user's order; one action per step; "search for X" or "look up X" on a site means type_text X into the search box then press_key return; "search this", "search it" or "go" with text already typed means press_key return only; if typed text goes into a search box and a later step needs the results, add press_key return after it; never add a step that sends, posts or submits unless the user asked; polite wrappers ("can you", "please") mean nothing; if the command is one action, return one step. Reply with JSON only, no prose.
Examples:
"Open Wikipedia" -> [open_url wikipedia.org]
"Go to wikipedia.org, search solar eclipse and click the first result" -> [open_url wikipedia.org, type_text "solar eclipse" target "search box", press_key return, click "search result" ordinal 1]
"Click search" -> [click "Search button"]
"Search this" -> [press_key return]
"New window" -> [menu "New Window"]
"Skip forward 30 seconds" -> [skip forward amount 30]
"Open Code and type this: hello" -> [open_app Code, type_text "hello"]"#;

pub fn summarize(steps: &[PlanStep]) -> String {
    steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, s.summary()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_json_lenient(text: &str) -> Result<serde_json::Value, String> {
    let text = text.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        return Ok(v);
    }
    // outermost array (models often return the step list directly)
    if let (Some(a), Some(b)) = (text.find('['), text.rfind(']')) {
        if a < b && text.find('{').map(|c| a < c).unwrap_or(true) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[a..=b]) {
                return Ok(v);
            }
        }
    }
    // outermost object
    if let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) {
        if a < b {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[a..=b]) {
                return Ok(v);
            }
        }
    }
    Err("planner JSON".to_string())
}

pub fn parse_steps(content: &str) -> Result<Vec<PlanStep>, String> {
    let value = parse_json_lenient(content)?;
    let arr = if let Some(a) = value.as_array() {
        a.clone()
    } else if let Some(a) = value.get("steps").and_then(|x| x.as_array()) {
        a.clone()
    } else if value.get("kind").is_some() {
        vec![value.clone()]
    } else {
        return Err("planner returned no steps".into());
    };
    let mut out = Vec::new();
    for item in &arr {
        let kind = item.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if kind.is_empty() {
            continue;
        }
        out.push(PlanStep {
            kind,
            target: item.get("target").and_then(|x| x.as_str()).map(str::to_string),
            text: item.get("text").and_then(|x| x.as_str()).map(str::to_string),
            ordinal: item.get("ordinal").and_then(|x| x.as_i64()),
            amount: item.get("amount").and_then(|x| x.as_i64()),
        });
    }
    if out.is_empty() {
        return Err("planner returned no usable steps".into());
    }
    Ok(out)
}

pub async fn plan(
    model: &str,
    base: &str,
    key: &str,
    session: &str,
    utterance: &str,
    front_app: &str,
    running: &[String],
) -> Result<Vec<PlanStep>, String> {
    let user = format!(
        "Frontmost app: {front_app}. Running apps: {}. Any installed app can be opened by name.\nCommand: {utterance}",
        running.join(", ")
    );
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 900,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": SYSTEM },
            { "role": "user", "content": user }
        ]
    });
    let resp = reqwest::Client::new()
        .post(format!("{}/chat/completions", base.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", "hyperhud/0.1.0")
        .header("x-opencode-session", session)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("planner request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("planner HTTP {}", resp.status()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"]
        .as_str()
        .ok_or_else(|| "planner returned no content".to_string())?;
    let parsed = parse_steps(content);
    if let Err(e) = &parsed {
        let snippet: String = content.chars().take(800).collect();
        eprintln!("[hyperhud] planner parse failed ({e}); raw content: {snippet}");
    }
    parsed
}

fn hypr_clients() -> Vec<serde_json::Value> {
    let out = match std::process::Command::new("hyprctl").args(["-j", "clients"]).output() {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

pub fn front_app() -> String {
    let mut best: Option<(i64, String)> = None;
    for c in hypr_clients() {
        let class = c.get("class").and_then(|x| x.as_str()).unwrap_or("");
        if class == "hyperhud" || class.is_empty() {
            continue;
        }
        let fh = c.get("focusHistoryID").and_then(|x| x.as_i64()).unwrap_or(i64::MAX);
        if best.as_ref().map(|(b, _)| fh < *b).unwrap_or(true) {
            best = Some((fh, class.to_string()));
        }
    }
    best.map(|(_, c)| c).unwrap_or_else(|| "unknown".to_string())
}

fn running_apps() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in hypr_clients() {
        if let Some(class) = c.get("class").and_then(|x| x.as_str()) {
            if !class.is_empty() && class != "hyperhud" && !out.iter().any(|c| c == class) {
                out.push(class.to_string());
            }
        }
    }
    out
}

// Plan a command and show the numbered steps in the HUD. Phase 1: planning only;
// execution lands once the input layer is in place.
pub fn plan_command(state: SharedState, app: AppHandle, command: String) {
    let command = command.trim().to_string();
    if command.is_empty() {
        return;
    }
    let _ = app.emit("hud-clear", ());
    crate::overlay::show(&app, &state);
    crate::capture::set_status(&state, crate::state::HudStatus::Processing);

    std::thread::spawn(move || {
        let result = plan_blocking(&state, &command);
        let text = match result {
            Ok(steps) => format!("Plan for: {command}\n\n{}", summarize(&steps)),
            Err(e) => {
                eprintln!("[hyperhud] planner failed: {e}");
                format!("Could not plan: {e}")
            }
        };
        let _ = app.emit("hud-token", text);
        crate::capture::set_status(&state, crate::state::HudStatus::Idle);
    });
}

/// Read the provider config and run the planner synchronously.
pub fn plan_blocking(state: &SharedState, command: &str) -> Result<Vec<PlanStep>, String> {
    let (base, key, model, session) = {
        let s = state.lock().unwrap();
        (
            s.config.api_base.clone(),
            s.config.api_key()?,
            s.config.model.clone(),
            s.session_id.clone(),
        )
    };
    let front = front_app();
    let running = running_apps();
    tauri::async_runtime::block_on(plan(&model, &base, &key, &session, command, &front, &running))
}

/// The active window's title (for grounding context).
pub fn window_title() -> String {
    let out = std::process::Command::new("hyprctl")
        .args(["-j", "activewindow"])
        .output();
    out.ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v.get("title").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_default()
}

/// Fallback chooser: pick one candidate id with the configured chat model when
/// no TypeSafe key is set. Returns None when the model picks nothing.
pub async fn choose(
    model: &str,
    base: &str,
    key: &str,
    session: &str,
    goal: &str,
    step: &PlanStep,
    candidates: &[crate::systemone::Candidate],
) -> Result<Option<String>, String> {
    let list = candidates
        .iter()
        .map(|c| format!("{}: {}", c.id, c.detail))
        .collect::<Vec<_>>()
        .join("\n");
    let system = "You pick the single best on-screen target for one desktop step. \
        Reply with JSON only, no prose: {\"choice\":\"<id>\"} or {\"choice\":null} if none fits.";
    let user = format!("Goal: {goal}\nStep: {}\nCandidates:\n{list}", step.summary());
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 100,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ]
    });
    let resp = reqwest::Client::new()
        .post(format!("{}/chat/completions", base.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", "hyperhud/0.1.0")
        .header("x-opencode-session", session)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("chooser request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("chooser HTTP {}", resp.status()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"].as_str().unwrap_or("");
    let s = match (content.find('{'), content.rfind('}')) {
        (Some(a), Some(b)) if b > a => &content[a..=b],
        _ => content,
    };
    let val: serde_json::Value = serde_json::from_str(s).map_err(|_| "chooser JSON".to_string())?;
    Ok(val.get("choice").and_then(|c| c.as_str()).map(str::to_string))
}

pub fn choose_blocking(
    state: &SharedState,
    goal: &str,
    step: &PlanStep,
    candidates: &[crate::systemone::Candidate],
) -> Result<Option<String>, String> {
    let (base, key, model, session) = {
        let s = state.lock().unwrap();
        (
            s.config.api_base.clone(),
            s.config.api_key()?,
            s.config.model.clone(),
            s.session_id.clone(),
        )
    };
    tauri::async_runtime::block_on(choose(&model, &base, &key, &session, goal, step, candidates))
}

#[cfg(test)]
mod tests {
    use super::{parse_steps, summarize};

    #[test]
    fn parses_fenced_json_and_summarises() {
        let content = "```json\n{\"steps\":[{\"kind\":\"open_url\",\"target\":\"wikipedia.org\",\"text\":null,\"ordinal\":null,\"amount\":null},{\"kind\":\"click\",\"target\":\"search result\",\"text\":null,\"ordinal\":1,\"amount\":null}]}\n```";
        let steps = parse_steps(content).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(summarize(&steps), "1. Open wikipedia.org\n2. Click search result");
    }

    #[test]
    fn rejects_empty() {
        assert!(parse_steps("{\"steps\":[]}").is_err());
    }

    #[test]
    fn accepts_a_bare_array_of_steps() {
        let steps = parse_steps("[{\"kind\":\"open_url\",\"target\":\"wikipedia.org\"},{\"kind\":\"click\",\"target\":\"result\",\"ordinal\":1}]").unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].ordinal, Some(1));
    }
}
