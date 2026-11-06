use crate::state::SharedState;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

const WINDOW: &str = "hud";
const CLASS: &str = "^(hyperhud|stealth-hud|dev\\\\.hyperhud\\\\.stealth)$";

fn cfg(state: &SharedState) -> (f64, f64, i32, String, f64) {
    let s = state.lock().unwrap();
    (
        s.config.hud_w,
        s.config.hud_h,
        s.config.hud_margin,
        s.config.hud_anchor.clone(),
        s.config.hud_x_frac,
    )
}

// Where to place the expanded HUD. Vertical comes from `anchor` (top/center/
// bottom); horizontal is the panel's centre at `x_frac` of the screen width
// (0.5 = centre, smaller = further left), unless the anchor names a right edge.
fn hud_pos(
    anchor: &str,
    pw: i32,
    ph: i32,
    w: i32,
    h: i32,
    margin: i32,
    x_frac: f64,
) -> (i32, i32) {
    let y = if anchor.starts_with("bottom") {
        (ph - h - margin).max(0)
    } else if anchor.starts_with("center") {
        ((ph - h) / 2).max(0)
    } else {
        margin
    };
    let x = if anchor.ends_with("right") {
        (pw - w - margin).max(0)
    } else {
        let want = (x_frac * pw as f64).round() as i32 - w / 2;
        want.clamp(margin, (pw - w - margin).max(margin))
    };
    (x, y)
}

const HUD_MIN_H: f64 = 72.0;

// Grow/shrink the HUD to fit its content, clamped to a floor and the configured
// max (also capped to the monitor). Width is fixed and the top edge stays put,
// so the panel grows downward. Returns the applied height.
pub fn resize(state: &SharedState, content_h: f64) -> f64 {
    let (w, max_h, margin, anchor, x_frac) = cfg(state);
    let (pw, ph) = crate::capture::last_phys(state);
    let hi = max_h.min((ph as f64 - margin as f64 * 2.0).max(120.0));
    let h = content_h.round().clamp(HUD_MIN_H, hi) as i32;
    let w = w as i32;
    let lua = format!(
        "hl.dispatch(hl.dsp.window.resize({{ x = {w}, y = {h}, window = \"class:{CLASS}\" }}))"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
    // Re-assert the top edge after resizing: Hyprland keeps the window's anchor,
    // which drifted the top upward. Pinning it makes the panel grow downward.
    let (x, y) = hud_pos(&anchor, pw, ph, w, h, margin, x_frac);
    hypr_move(x, y);
    h as f64
}

pub fn max_height(state: &SharedState) -> f64 {
    let (_, max_h, margin, _, _) = cfg(state);
    let (_, ph) = crate::capture::last_phys(state);
    max_h.min((ph as f64 - margin as f64 * 2.0).max(120.0))
}

// Wayland clients cannot position their own toplevel, and WebKitGTK rejects
// compositor resize configures outright, so geometry is driven purely by
// Hyprland's IPC move dispatcher. Collapse parks the window fully off-screen;
// expand returns it to the top-right corner of the physical monitor.
fn hypr_move(x: i32, y: i32) {
    let lua = format!(
        "hl.dispatch(hl.dsp.window.move({{ x = {x}, y = {y}, window = \"class:{CLASS}\" }}))"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
}

// Keep the HUD a non-tiled overlay that never steals keyboard focus.
// `float` lifts it out of the tiling layout and above tiled windows;
// `no_initial_focus` stops it grabbing focus when it maps and
// `no_follow_mouse` stops hover from focusing it; `focus_on_activate=false`
// ignores any raise/activate request the webview makes. Clicking the panel
// still focuses it, so the user can click to type.
//
// `opacity` is "active inactive". While collapsed we pass "0 0" so the pinned
// window can never flash into view during a workspace-switch animation, and
// restore translucent values once it has been positioned on summon.
//
// Border: without this the compositor draws its normal window border around the
// HUD, which reads as a tiled window. `border_size=0` removes it entirely.
fn overlay_rule(opacity: &str) {
    let lua = format!(
        "hl.window_rule({{ name=\"hud-overlay\", match={{ class=\"{CLASS}\" }}, \
         float=true, no_initial_focus=true, no_follow_mouse=true, \
         focus_on_activate=false, no_shadow=true, no_anim=true, \
         border_size=0, rounding=14, \
         opacity=\"{opacity}\" }})"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
}

// Temporarily hide the HUD so a screencopy of the window beneath it isn't
// occluded. It must be both transparent AND unmasked: the `no_screen_share`
// rule paints the window as a black rectangle in captures, which is exactly the
// HUD-shaped black overlay the model was seeing on top of the app.
pub fn hide_for_capture() {
    set_nocapture(false);
    overlay_rule("0 0");
}

pub fn restore_after_capture() {
    overlay_rule("1 1");
    set_nocapture(true);
}

fn set_nocapture(on: bool) {
    let lua = format!(
        "hl.window_rule({{ name=\"hud-nocapture\", match={{ class=\"{CLASS}\" }}, no_screen_share={on} }})"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
}

// Rules are evaluated by the compositor; nudge the live window floating so it
// leaves the tiling layout immediately rather than on next remap.
// NB: Hyprland's `action="set"` actually tiles the window; `enable` floats it.
fn hypr_float() {
    let lua = format!(
        "hl.dispatch(hl.dsp.window.float({{ action=\"enable\", window=\"class:{CLASS}\" }}))"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
}

// Bind the re-read hotkey in Hyprland at startup. `reread_key` may be set to
// "none" to skip. Uses this binary's own path so the bind works regardless of
// PATH. An existing bind on the same combo is cleared first.
pub fn register_reread_bind(state: &SharedState) {
    let key = state.lock().unwrap().config.reread_key.trim().to_string();
    register_bind_key(&key, "--reread");
}

// Bind the emergency killswitch. `kill_key` may be "none" to skip.
pub fn register_kill_bind(state: &SharedState) {
    let key = state.lock().unwrap().config.kill_key.trim().to_string();
    register_bind_key(&key, "--kill");
}

// Bind the voice-mode toggle.
pub fn register_voice_bind(state: &SharedState) {
    let key = state.lock().unwrap().config.voice_key.trim().to_string();
    register_bind_key(&key, "--voice");
}

fn register_bind_key(key: &str, flag: &str) {
    if key.is_empty() || key.eq_ignore_ascii_case("none") {
        return;
    }
    let bin = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "hyperhud".to_string());
    let bin = bin.replace('\\', "\\\\").replace('"', "\\\"");
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &format!("hl.unbind(\"{key}\")")])
        .output();
    let _ = std::process::Command::new("hyprctl")
        .args([
            "eval",
            &format!("hl.bind(\"{key}\", hl.dsp.exec_cmd(\"{bin} {flag}\"))"),
        ])
        .output();
}

fn hypr_window_geom() -> Option<(i32, i32, i32, i32)> {
    let out = std::process::Command::new("hyprctl")
        .args(["-j", "clients"])
        .output()
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    for c in v.as_array()? {
        if c.get("class")?.as_str()? == "hyperhud" {
            let size = c.get("size")?;
            let at = c.get("at")?;
            return Some((
                size.get(0)?.as_i64()? as i32,
                size.get(1)?.as_i64()? as i32,
                at.get(0)?.as_i64()? as i32,
                at.get(1)?.as_i64()? as i32,
            ));
        }
    }
    None
}

pub fn expand(app: &AppHandle, state: &SharedState) {
    place_and_show(app, state, true);
}

// Show the HUD without starting a screen read (used to display a plan).
pub fn show(app: &AppHandle, state: &SharedState) {
    place_and_show(app, state, false);
}

fn place_and_show(app: &AppHandle, state: &SharedState, observe: bool) {
    let (pw, ph) = crate::capture::last_phys(state);
    let (_, _, margin, anchor, x_frac) = cfg(state);
    let (w, h, ..) = hypr_window_geom().unwrap_or((200, 290, 0, 0));
    let (x, y) = hud_pos(&anchor, pw, ph, w, h, margin, x_frac);

    hypr_float();
    hypr_move(x, y);
    // reveal only after it has been positioned; 1.0 because the translucency
    // lives in the stylesheet now, and double-dimming muddies the colour
    overlay_rule("1 1");
    if let Some(win) = app.get_webview_window(WINDOW) {
        // let clicks reach the panel (click-to-type); never focus it
        let _ = win.set_ignore_cursor_events(false);
    }
    crate::capture::set_expanded(state, true);
    let _ = app.emit("hud-visibility", true);
    if observe {
        // make sense of the screen on summon — no typed query needed
        crate::llm::spawn_observe(state.clone(), app.clone(), true);
    }
}

pub fn collapse(app: &AppHandle, state: &SharedState) {
    let (pw, ph) = crate::capture::last_phys(state);
    // go fully transparent first so the park move can't flash on screen
    overlay_rule("0 0");
    hypr_move(pw + 10, ph + 10);
    resize(state, 0.0);
    if let Some(win) = app.get_webview_window(WINDOW) {
        let _ = win.set_ignore_cursor_events(true);
    }
    crate::capture::set_expanded(state, false);
    let _ = app.emit("hud-visibility", false);
}

// The window is created by config before the compositor maps it, so the
// off-screen park is retried until it actually lands.
pub fn spawn_initial_geometry(app: AppHandle, state: SharedState) {
    std::thread::spawn(move || {
        let (pw, ph) = crate::capture::last_phys(&state);
        for _ in 0..20 {
            overlay_rule("0 0");
            hypr_float();
            hypr_move(pw + 10, ph + 10);
            resize(&state, 0.0);
            if let Some((_, _, x, y)) = hypr_window_geom() {
                if x >= pw && y >= ph {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if let Some(win) = app.get_webview_window(WINDOW) {
            let _ = win.set_ignore_cursor_events(true);
        }
    });
}

pub fn toggle(app: &AppHandle, state: &SharedState) {
    if crate::capture::expanded(state) {
        collapse(app, state);
    } else {
        expand(app, state);
    }
}

// Re-read on demand (reread hotkey): show the overlay if hidden, then take a
// fresh capture and analyse it without waiting for a typed query.
pub fn reread(app: &AppHandle, state: &SharedState) {
    if crate::capture::expanded(state) {
        crate::llm::spawn_observe(state.clone(), app.clone(), true);
    } else {
        expand(app, state);
    }
}

pub fn spawn_hitbox(app: AppHandle, state: SharedState) {
    std::thread::spawn(move || {
        let mut outside_since: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_millis(150));

            crate::capture::refresh_phys(&state);
            let (pw, ph) = crate::capture::last_phys(&state);
            let expanded = crate::capture::expanded(&state);
            let (w, h, margin, anchor, x_frac) = cfg(&state);
            let hide_delay_ms = {
                state.lock().unwrap().config.hud_hide_delay_secs * 1000
            };
            let actual = hypr_window_geom();
            let (aw, ah) = actual.map(|(w, h, _, _)| (w, h)).unwrap_or((w as i32, h as i32));

            let Some((cx, cy)) = crate::config::cursor_pos() else { continue };

            if !expanded {
                // self-healing: if the HUD is ever on-screen while collapsed
                // (fullscreen mirror, layout shifts, workspace switches), re-park it
                if let Some((_, _, wx, wy)) = hypr_window_geom() {
                    if wx < pw && wy < ph {
                        collapse(&app, &state);
                        outside_since = None;
                        continue;
                    }
                }
                let in_hotzone = cx >= pw - 520 && cx < pw && cy >= 0 && cy < 120;
                if in_hotzone {
                    expand(&app, &state);
                    outside_since = None;
                }
            } else {
                let (px, py) = hud_pos(&anchor, pw, ph, aw, ah, margin, x_frac);
                let in_panel =
                    cx >= px && cx <= px + aw && cy >= py && cy <= py + ah + 60;
                if in_panel || crate::capture::busy(&state) {
                    // stay up while the cursor is on it, or while a read runs
                    outside_since = None;
                } else {
                    let since = *outside_since.get_or_insert(Instant::now());
                    if since.elapsed() > Duration::from_millis(hide_delay_ms) {
                        collapse(&app, &state);
                        outside_since = None;
                    }
                }
            }
        }
    });
}