// Executes a plan on Hyprland. Deterministic steps (open app/site/folder,
// keys, scroll, skip, typing, quit) run directly; on-screen steps (click,
// focus_input, menu, targeted typing) are grounded with the hybrid reader
// (AT-SPI) plus the TypeSafe chooser (or the configured model as a fallback).

use crate::planner::{self, PlanStep};
use crate::state::{HudStatus, SharedState};
use tauri::{AppHandle, Emitter};

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/root".to_string())
}

fn folder_path(name: &str) -> String {
    let n = name.to_lowercase();
    match n.as_str() {
        "home" => home(),
        "desktop" => format!("{}/Desktop", home()),
        "documents" => format!("{}/Documents", home()),
        "downloads" => format!("{}/Downloads", home()),
        "pictures" => format!("{}/Pictures", home()),
        "music" => format!("{}/Music", home()),
        "videos" | "movies" => format!("{}/Videos", home()),
        _ => {
            if n.starts_with('/') || n.starts_with('~') {
                name.replace('~', &home())
            } else {
                format!("{}/{}", home(), name)
            }
        }
    }
}

fn normalize_url(t: &str) -> String {
    let t = t.trim();
    if t.contains("://") {
        t.to_string()
    } else {
        format!("https://{t}")
    }
}

// Safeguard: keys HyperHud must never press (e.g. escape, which stops the agent).
fn key_blocked(state: &SharedState, key: &str) -> bool {
    let k = key.trim().to_lowercase();
    state
        .lock()
        .unwrap()
        .config
        .blocked_keys
        .iter()
        .any(|b| b.trim().to_lowercase() == k)
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(str::to_string)
        .collect()
}

/// Narrow the reader's targets to something a decision endpoint will accept,
/// preferring labels that share words with the step's description. Order is
/// preserved among equally-scored candidates so screen order still breaks ties.
fn shortlist(
    targets: &[&crate::reader::Target],
    step: &PlanStep,
    limit: usize,
) -> Vec<crate::systemone::Candidate> {
    ranked(targets, step).into_iter().take(limit).collect()
}

/// The ranking behind `shortlist`, kept separate so it can be logged/tested.
fn ranked(targets: &[&crate::reader::Target], step: &PlanStep) -> Vec<crate::systemone::Candidate> {
    // Only the words describing the target itself. Including the app/window name
    // or the step kind ("click") matched almost everything.
    let mut keys = words(step.target.as_deref().unwrap_or(""));
    for extra in words(&step.kind.replace('_', " ")) {
        if !keys.contains(&extra) {
            keys.push(extra);
        }
    }

    let mut scored: Vec<(i32, usize, &crate::reader::Target)> = targets
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let t: &crate::reader::Target = t;
            let label = t.candidate.label.to_lowercase();
            let mut score = 0i32;
            for k in &keys {
                if label.contains(k.as_str()) {
                    score += 3;
                }
            }
            // Prefer something a click can actually land on. Containers
            // (toolbars, frames, documents, panels) describe or hold other
            // controls rather than being an action themselves, and long page
            // prose is not a control at all — a click must not land on those.
            match t.role.as_str() {
                "button" | "link" | "menu item" | "check box" | "radio button"
                | "toggle button" | "push button" => score += 4,
                "entry" | "text" => score += 1,
                "combo box" | "spin button" | "slider" => score += 1,
                "tool bar" | "frame" | "document web" | "label" | "panel"
                | "scroll pane" | "section" | "menu bar" | "menu" | "heading"
                | "image" => score -= 6,
                "list item" | "list" | "table" | "table cell" | "paragraph" => score -= 2,
                _ => {}
            }
            (score, i, t)
        })
        .collect();
    // best match first, then screen order
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, t)| t.candidate.clone()).collect()
}

/// Which reader grounds an on-screen step first.
fn ground_via_vision(state: &SharedState) -> bool {
    let s = state.lock().unwrap();
    s.config.grounding != "accessibility"
}

// Ground an on-screen step. Vision leads because accessibility trees proved
// unstable here (Nautilus exposed 120 nodes with file cells, then 24 with none
// for the same window), so a target can be missing from the tree entirely.
// Accessibility stays as a precise fallback when vision can't find the target.
fn ground_and_act(state: &SharedState, command: &str, step: &PlanStep) -> String {
    if crate::kill::aborted() {
        return "aborted".to_string();
    }
    let app = planner::front_app();
    let window = planner::window_title();
    let description = step
        .target
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| step.summary());

    if ground_via_vision(state) {
        match crate::vision::locate(state, &description, &app, &window) {
            Ok(Some((x, y))) => return act_at(step, x, y, &description),
            Ok(None) => {
                eprintln!("[hyperhud] vision found no '{description}', trying accessibility")
            }
            Err(e) => eprintln!("[hyperhud] vision: {e}; trying accessibility"),
        }
    }
    ground_via_accessibility(state, command, step, &app, &window, &description)
}

fn ground_via_accessibility(
    state: &SharedState,
    command: &str,
    step: &PlanStep,
    app: &str,
    window: &str,
    description: &str,
) -> String {
    let targets = crate::reader::read(app);
    if targets.is_empty() {
        return format!("not found (no accessibility tree; vision failed): {description}");
    }
    // Only things the user can actually see. Atspi reports elements scrolled
    // far outside the window (page text at y=5673 on a 1200px screen), and a
    // click there lands nowhere.
    let (pw, ph) = crate::capture::last_phys(state);
    let visible: Vec<&crate::reader::Target> = targets
        .iter()
        .filter(|t| t.w > 0 && t.h > 0 && t.y + t.h > 0 && t.y < ph && t.x + t.w > 0 && t.x < pw)
        .collect();
    // Decision endpoints share a fixed option-token budget across a question's
    // options (Laya: head_max_len 256). With 30+ options each label gets ~3
    // tokens and accuracy collapses — verified live: 32 options made Laya pick
    // "Account" at p=0.12, while the same question with 6 options picked
    // "Open a new tab" at p=0.76. Keep the list tight.
    let cands = shortlist(&visible, step, 10);
    let decision = {
        let s = state.lock().unwrap();
        s.config.decision_url.clone().map(|url| {
            let key = s
                .config
                .typesafe_api_key
                .clone()
                .filter(|k| !k.trim().is_empty());
            (url, key)
        })
    };
    let chosen = if let Some((url, key)) = decision {
        let ctx = crate::systemone::grounding_context(step, command, app, window);
        match tauri::async_runtime::block_on(crate::systemone::ground(&url, ctx, &cands, key.as_deref()))
        {
            Ok(d) => {
                eprintln!(
                    "[hyperhud] laya chose {:?} (p={:.2}) over: {:?}",
                    d.grounded_candidate(&cands).map(|c| c.label),
                    d.grounding_probability(),
                    cands.iter().take(6).map(|c| c.label.clone()).collect::<Vec<_>>()
                );
                d.grounded_candidate(&cands).map(|c| c.id)
            }
            Err(e) => return format!("decision endpoint: {e}"),
        }
    } else {
        match planner::choose_blocking(state, command, step, &cands) {
            Ok(id) => id,
            Err(e) => return format!("chooser: {e}"),
        }
    };
    match chosen.and_then(|id| targets.iter().find(|t| t.candidate.id == id)) {
        Some(t) => {
            let (cx, cy) = t.center();
            act_at(step, cx, cy, &t.candidate.label)
        }
        None => format!("not found on screen: {description}"),
    }
}

fn act_at(step: &PlanStep, x: i32, y: i32, label: &str) -> String {
    let click = |button: &str| -> String {
        if crate::input::click_at(x, y, button) {
            String::new()
        } else {
            " (click failed: ydotoold not reachable — start it or the click does nothing)"
                .to_string()
        }
    };
    match step.kind.as_str() {
        "click" | "menu" => format!("Clicked '{label}' at {x},{y}{}", click("left")),
        "focus_input" => format!("Focused '{label}'{}", click("left")),
        "type_text" => {
            let text = step.text.as_deref().unwrap_or("");
            let note = click("left");
            std::thread::sleep(std::time::Duration::from_millis(120));
            crate::input::type_text(text);
            format!("Typed into '{label}'{note}")
        }
        _ => format!("no grounded action for '{}'", step.kind),
    }
}

/// A cheap signature of what is on screen: the focused window's class, title and
/// geometry. Used to tell whether an action actually did anything.
fn screen_fingerprint() -> String {
    let out = std::process::Command::new("hyprctl")
        .args(["-j", "activewindow"])
        .output();
    match out {
        Ok(o) => {
            let v: serde_json::Value =
                serde_json::from_slice(&o.stdout).unwrap_or(serde_json::Value::Null);
            format!(
                "{}|{}|{}",
                v.get("class").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("title").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("address").and_then(|x| x.as_str()).unwrap_or("")
            )
        }
        Err(_) => String::new(),
    }
}

/// Ground an on-screen step with verification: locate, click, confirm the screen
/// changed, retry once by re-locating.
fn ground_act_verified(state: &SharedState, command: &str, step: &PlanStep) -> String {
    if crate::kill::aborted() {
        return "aborted".to_string();
    }
    let verify = { state.lock().unwrap().config.verify_actions };
    let before = screen_fingerprint();
    let mut last = ground_and_act(state, command, step);
    if !verify {
        return last;
    }
    std::thread::sleep(std::time::Duration::from_millis(600));
    if screen_fingerprint() != before {
        return last;
    }
    if last.starts_with("not found") || last.starts_with("no grounded") {
        return last;
    }
    eprintln!("[hyperhud] no screen change after '{last}'; re-grounding and retrying");
    let retry = ground_and_act(state, command, step);
    std::thread::sleep(std::time::Duration::from_millis(600));
    if screen_fingerprint() != before {
        last = format!("{retry} (retry; screen changed)");
    } else {
        last = format!("{retry} (retry; screen did not change)");
    }
    last
}

fn execute_step(state: &SharedState, command: &str, step: &PlanStep) -> String {
    match step.kind.as_str() {
        "open_url" => {
            let url = normalize_url(step.target.as_deref().unwrap_or(""));
            if url == "https://" {
                return "no web address".to_string();
            }
            crate::input::open_url(&url);
            format!("Opened {url}")
        }
        "open_folder" => {
            let path = folder_path(step.target.as_deref().unwrap_or("Home"));
            crate::input::open_path(&path);
            format!("Opened folder {path}")
        }
        "open_app" => crate::input::open_app(step.target.as_deref().unwrap_or("")),
        "quit_app" => {
            let app = step.target.as_deref().unwrap_or("");
            if crate::input::kill_app(app) {
                format!("Quit {app}")
            } else {
                format!("{app} not running")
            }
        }
        "press_key" => {
            let key = step.target.as_deref().unwrap_or("return");
            if key_blocked(state, key) {
                return format!("blocked key '{key}' (safeguard)");
            }
            if crate::input::press_key(key) {
                format!("Pressed {key}")
            } else {
                format!("Unknown key '{key}'")
            }
        }
        "type_text" => {
            let text = step.text.as_deref().unwrap_or("");
            if text.is_empty() {
                return "nothing to type".to_string();
            }
            // A named input is grounded; otherwise type where focus already is.
            if step.target.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false) {
                return ground_and_act(state, command, step);
            }
            crate::input::type_text(text);
            format!("Typed {text:?}")
        }
        "scroll" => {
            let down = !step.target.as_deref().unwrap_or("down").to_lowercase().starts_with('u');
            let times = step.amount.unwrap_or(1).max(1) as i32;
            crate::input::scroll(down, times);
            format!(
                "Scrolled {}{}",
                if down { "down" } else { "up" },
                if times > 1 { format!(" {times} times") } else { String::new() }
            )
        }
        "skip" => {
            let back = step.target.as_deref().unwrap_or("forward").to_lowercase().starts_with('b');
            let secs = step.amount.unwrap_or(5).max(1);
            let presses = ((secs as f64) / 5.0).round().max(1.0) as i32;
            let key = if back { "left" } else { "right" };
            if key_blocked(state, key) {
                return format!("blocked key '{key}' (safeguard)");
            }
            for _ in 0..presses {
                crate::input::press_key(key);
            }
            format!("Skipped {} {secs}s", if back { "back" } else { "forward" })
        }
        "click" | "focus_input" | "menu" => ground_act_verified(state, command, step),
        other => format!("skipped unknown step '{other}'"),
    }
}

// Locate a described target with vision and report its coordinates (no click) —
// a safe way to check the fallback.
pub fn locate_only(state: SharedState, app: AppHandle, description: String) {
    let _ = app.emit("hud-clear", ());
    crate::overlay::show(&app, &state);
    crate::capture::set_status(&state, HudStatus::Processing);
    std::thread::spawn(move || {
        let front = planner::front_app();
        let window = planner::window_title();
        let text = match crate::vision::locate(&state, &description, &front, &window) {
            Ok(Some((x, y))) => format!("Vision: '{description}' -> {x},{y}"),
            Ok(None) => format!("Vision: '{description}' not found"),
            Err(e) => format!("Vision error: {e}"),
        };
        eprintln!("[hyperhud] {text}");
        let _ = app.emit("hud-token", text);
        crate::capture::set_status(&state, HudStatus::Idle);
    });
}

pub fn run_command(state: SharedState, app: AppHandle, command: String) {
    let command = command.trim().to_string();
    if command.is_empty() {
        return;
    }
    let _ = app.emit("hud-clear", ());
    crate::overlay::show(&app, &state);
    crate::capture::set_status(&state, HudStatus::Processing);

    std::thread::spawn(move || {
        let steps = match planner::plan_blocking(&state, &command) {
            Ok(s) => s,
            Err(e) => {
                let _ = app.emit("hud-token", format!("Could not plan: {e}"));
                crate::capture::set_status(&state, HudStatus::Idle);
                return;
            }
        };
        // Safeguard: dry run shows the plan but performs nothing.
        if state.lock().unwrap().config.dry_run {
            let _ = app.emit(
                "hud-token",
                format!("Dry run (nothing executed):\n\n{}", planner::summarize(&steps)),
            );
            crate::capture::set_status(&state, HudStatus::Idle);
            return;
        }
        let _ = app.emit("hud-token", format!("Running: {command}\n"));
        for (i, step) in steps.iter().enumerate() {
            if crate::kill::aborted() {
                let _ = app.emit("hud-token", "\nAborted.");
                break;
            }
            let result = execute_step(&state, &command, step);
            eprintln!("[hyperhud] step {}. {} -> {}", i + 1, step.summary(), result);
            let _ = app.emit(
                "hud-token",
                format!("\n{}. {} — {}", i + 1, step.summary(), result),
            );
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        crate::capture::set_status(&state, HudStatus::Idle);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Target;
    use crate::systemone::Candidate;

    fn t(label: &str, role: &str) -> Target {
        Target {
            candidate: Candidate {
                id: format!("a11y_{label}"),
                label: label.to_string(),
                detail: format!("[{label}] {role} '{label}'"),
            },
            role: role.to_string(),
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            value: None,
        }
    }

    fn click_step(target: &str) -> PlanStep {
        PlanStep {
            kind: "click".into(),
            target: Some(target.into()),
            text: None,
            ordinal: None,
            amount: None,
        }
    }

    #[test]
    fn shortlist_prefers_the_matching_button_over_the_frame() {
        let targets = vec![
            t("Firefox", "frame"),
            t("Browser tabs", "tool bar"),
            t("Navigation", "tool bar"),
            t("Close tab", "button"),
            t("Open a new tab (Ctrl+T)", "button"),
            t("List all tabs", "button"),
        ];
        let refs: Vec<&Target> = targets.iter().collect();
        let ranked = shortlist(&refs, &click_step("new tab button"), 80);
        // Buttons describe actions; the frame and toolbars must rank below them.
        assert_eq!(ranked[0].label, "Open a new tab (Ctrl+T)");
    }

    #[test]
    fn shortlist_honours_the_limit_and_keeps_the_best() {
        let targets: Vec<Target> = (0..150)
            .map(|i| t(&format!("Control {i}"), "button"))
            .collect();
        // a distinctive word must rank its match first, even past the cut
        let refs: Vec<&Target> = targets.iter().collect();
        let ranked = shortlist(&refs, &click_step("search button"), 80);
        assert_eq!(ranked.len(), 80);
        let mut with_search = targets;
        with_search.push(t("Search", "button"));
        let refs2: Vec<&Target> = with_search.iter().collect();
        let ranked = shortlist(&refs2, &click_step("search button"), 80);
        assert_eq!(ranked[0].label, "Search");
    }

    #[test]
    fn prose_and_containers_rank_below_real_controls() {
        let targets = vec![
            t(
                "Do you have a disability or chronic condition that substantially limits mobility?",
                "list item",
            ),
            t("Navigation", "tool bar"),
            t("Open a new tab (Ctrl+T)", "button"),
            t("New tab settings", "combo box"),
        ];
        let refs: Vec<&Target> = targets.iter().collect();
        let ranked = shortlist(&refs, &click_step("new tab button"), 80);
        assert_eq!(ranked[0].label, "Open a new tab (Ctrl+T)");
        // the long prose must not outrank a control
        let prose_at = ranked.iter().position(|c| c.label.starts_with("Do you have")).unwrap();
        assert!(prose_at > 0, "prose ranked above a real control");
    }
}
