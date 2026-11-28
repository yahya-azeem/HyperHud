use crate::state::SharedState;
use std::sync::atomic::{AtomicI32, Ordering};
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
const HUD_BAR_W: i32 = 132;
const HUD_BAR_H: i32 = 28;
const HUD_BAR_X: i32 = 300;
const HUD_BAR_Y: i32 = 18;

// Grow/shrink the HUD to fit its content, clamped to a floor and the configured
// max (also capped to the monitor). Width is fixed and the top edge stays put,
// so the panel grows downward. Returns the applied height.
pub fn resize(state: &SharedState, content_h: f64) -> f64 {
    let (w, max_h, margin, anchor, x_frac) = cfg(state);
    let (pw, ph) = crate::config::physical_size()
        .unwrap_or_else(|| crate::capture::last_phys(state));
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
// Where the user last dragged the HUD. `i32::MIN` means "not dragged yet".
// Static so a hide/show cycle returns to the same place without touching the
// config file.
static DRAG_X: AtomicI32 = AtomicI32::new(i32::MIN);
static DRAG_Y: AtomicI32 = AtomicI32::new(i32::MIN);
// The chip has its own remembered spot so dragging it does not decide where
// the expanded panel opens.
static BAR_X: AtomicI32 = AtomicI32::new(i32::MIN);
static BAR_Y: AtomicI32 = AtomicI32::new(i32::MIN);
static DRAG_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DRAG_WIN_X: AtomicI32 = AtomicI32::new(0);
static DRAG_WIN_Y: AtomicI32 = AtomicI32::new(0);
static DRAG_CUR_X: AtomicI32 = AtomicI32::new(0);
static DRAG_CUR_Y: AtomicI32 = AtomicI32::new(0);
static DRAG_MAX_X: AtomicI32 = AtomicI32::new(0);
static DRAG_MAX_Y: AtomicI32 = AtomicI32::new(0);
static DRAG_BAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn drag_pos() -> Option<(i32, i32)> {
    let x = DRAG_X.load(Ordering::Relaxed);
    let y = DRAG_Y.load(Ordering::Relaxed);
    if x == i32::MIN || y == i32::MIN {
        None
    } else {
        Some((x, y))
    }
}

pub fn position() -> Option<(i32, i32)> {
    hypr_window_geom().map(|(_, _, x, y)| (x, y))
}

/// Move the window to a screen position and remember it for the next reveal.
pub fn drag_to(x: i32, y: i32) {
    // A short window is the collapsed chip: remember that position separately
    // so the expanded panel keeps its own anchor.
    if let Some((_, h, ..)) = hypr_window_geom() {
        if h <= HUD_BAR_H + 8 {
            BAR_X.store(x, Ordering::Relaxed);
            BAR_Y.store(y, Ordering::Relaxed);
            hypr_move(x, y);
            return;
        }
    }
    DRAG_X.store(x, Ordering::Relaxed);
    DRAG_Y.store(y, Ordering::Relaxed);
    hypr_move(x, y);
}

/// Drag by following the global cursor position. Per-event movementX feedback
/// runs away once the window itself moves under the pointer; the compositor's
/// cursor position does not.
fn hypr_request(cmd: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let path = format!("{runtime}/hypr/{sig}/.socket.sock");
    let mut sock = UnixStream::connect(path).ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
    sock.write_all(cmd.as_bytes()).ok()?;
    sock.shutdown(std::net::Shutdown::Write).ok()?;
    let mut out = String::new();
    sock.read_to_string(&mut out).ok()?;
    Some(out)
}

fn cursor_fast() -> Option<(i32, i32)> {
    let out = hypr_request("cursorpos")?;
    let (x, y) = out.trim().split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn move_fast(x: i32, y: i32) {
    let _ = hypr_request(&format!(
        "eval hl.dispatch(hl.dsp.window.move({{ x = {x}, y = {y}, window = \"class:{CLASS}\" }}))"
    ));
}

pub fn drag_begin() {
    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        eprintln!("[hyperhud] drag begin");
    }
    let Some((w, h, x, y)) = hypr_window_geom() else { return };
    let Some((cx, cy)) = cursor_fast() else { return };
    let (pw, ph) = crate::config::physical_size().unwrap_or((1920, 1200));
    DRAG_WIN_X.store(x, Ordering::Relaxed);
    DRAG_WIN_Y.store(y, Ordering::Relaxed);
    DRAG_CUR_X.store(cx, Ordering::Relaxed);
    DRAG_CUR_Y.store(cy, Ordering::Relaxed);
    DRAG_MAX_X.store((pw - w).max(0), Ordering::Relaxed);
    DRAG_MAX_Y.store((ph - h).max(0), Ordering::Relaxed);
    DRAG_BAR.store(h <= HUD_BAR_H + 8, Ordering::Relaxed);
    DRAG_ACTIVE.store(true, Ordering::Relaxed);
}

pub fn drag_update() {
    if !DRAG_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let Some((cx, cy)) = cursor_fast() else { return };
    let dx = cx - DRAG_CUR_X.load(Ordering::Relaxed);
    let dy = cy - DRAG_CUR_Y.load(Ordering::Relaxed);
    let nx = (DRAG_WIN_X.load(Ordering::Relaxed) + dx)
        .clamp(0, DRAG_MAX_X.load(Ordering::Relaxed));
    let ny = (DRAG_WIN_Y.load(Ordering::Relaxed) + dy)
        .clamp(0, DRAG_MAX_Y.load(Ordering::Relaxed));
    if DRAG_BAR.load(Ordering::Relaxed) {
        BAR_X.store(nx, Ordering::Relaxed);
        BAR_Y.store(ny, Ordering::Relaxed);
    } else {
        DRAG_X.store(nx, Ordering::Relaxed);
        DRAG_Y.store(ny, Ordering::Relaxed);
    }
    move_fast(nx, ny);
}

pub fn drag_end() {
    // Remember where the compositor left it: the chip and the panel each keep
    // their own spot across hide/show.
    if let Some((_, h, x, y)) = hypr_window_geom() {
        if h <= HUD_BAR_H + 8 {
            BAR_X.store(x, Ordering::Relaxed);
            BAR_Y.store(y, Ordering::Relaxed);
        } else {
            DRAG_X.store(x, Ordering::Relaxed);
            DRAG_Y.store(y, Ordering::Relaxed);
        }
    }
    DRAG_ACTIVE.store(false, Ordering::Relaxed);
}

/// Move by a pointer delta. Relative movement avoids Wayland's unreliable
/// absolute screen coordinates and keeps the chip under the cursor.
pub fn drag_by(dx: i32, dy: i32) {
    let Some((_, h, x, y)) = hypr_window_geom() else { return };
    let nx = (x + dx).max(0);
    let ny = (y + dy).max(0);
    if h <= HUD_BAR_H + 8 {
        BAR_X.store(nx, Ordering::Relaxed);
        BAR_Y.store(ny, Ordering::Relaxed);
    } else {
        DRAG_X.store(nx, Ordering::Relaxed);
        DRAG_Y.store(ny, Ordering::Relaxed);
    }
    hypr_move(nx, ny);
}

fn bar_pos() -> Option<(i32, i32)> {
    let x = BAR_X.load(Ordering::Relaxed);
    let y = BAR_Y.load(Ordering::Relaxed);
    if x == i32::MIN || y == i32::MIN {
        None
    } else {
        Some((x, y))
    }
}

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
    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        eprintln!("[hyperhud] expand");
    }
    place_and_show(app, state, false);
}

// Show the HUD without starting a screen read (used to display a plan).
pub fn show(app: &AppHandle, state: &SharedState) {
    place_and_show(app, state, false);
}

fn place_and_show(app: &AppHandle, state: &SharedState, observe: bool) {
    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        eprintln!("[hyperhud] place_and_show");
    }
    // Mark expanded before the geometry changes: the 150 ms hitbox thread must
    // not see "collapsed" while the window is already back at full height, or
    // it will fold it straight back into the bar.
    crate::capture::set_expanded(state, true);
    let (pw, ph) = crate::config::physical_size()
        .unwrap_or_else(|| crate::capture::last_phys(state));
    let (_, _, margin, anchor, x_frac) = cfg(state);
    // Coming back from the 4 px bar: restore the panel width/min height first.
    let _ = resize(state, HUD_MIN_H);
    let (w, h, ..) = hypr_window_geom().unwrap_or((200, 290, 0, 0));
    let (x, y) = match drag_pos() {
        // A dragged position wins, clamped so a monitor change cannot strand it.
        Some((dx, dy)) => (
            dx.clamp(0, (pw - w).max(0)),
            dy.clamp(0, (ph - h).max(0)),
        ),
        None => hud_pos(&anchor, pw, ph, w, h, margin, x_frac),
    };

    hypr_float();
    hypr_move(x, y);
    // reveal only after it has been positioned; 1.0 because the translucency
    // lives in the stylesheet now, and double-dimming muddies the colour
    overlay_rule("1 1");
    if let Some(win) = app.get_webview_window(WINDOW) {
        // let clicks reach the panel (click-to-type); never focus it
        let _ = win.set_ignore_cursor_events(false);
        // The window starts hidden so its first frame is the chip.
        let _ = win.show();
    }
    let _ = app.emit("hud-visibility", true);
    if observe {
        // make sense of the screen on summon — no typed query needed
        crate::llm::spawn_observe(state.clone(), app.clone(), false);
    }
}

fn apply_collapsed_geometry(state: &SharedState) {
    let (pw, ph) = crate::config::physical_size()
        .unwrap_or_else(|| crate::capture::last_phys(state));
    let w = HUD_BAR_W;
    let h = HUD_BAR_H;
    // A small module-sized chip just under the bar. Inside the bar's layer
    // band the waybar owns input, so a chip there could never be dragged.
    // Sit on the widget row: 18 px is the top of the 28 px module inside the
    // theme's 58 px bar, so the panel's centre matches the clock/icons.
    let top = HUD_BAR_Y;
    let (x, y) = match bar_pos() {
        Some((bx, by)) => (
            bx.clamp(0, (pw - w).max(0)),
            // Never let the chip be dragged back under the bar's input layer.
            by.clamp(top, (ph - h).max(0)),
        ),
        None => (
            // Top-left, under the Apps module, like a native waybar module.
            HUD_BAR_X.min((pw - w).max(0)),
            top.min((ph - h).max(0)),
        ),
    };
    overlay_rule("1 1");
    resize_exact(w, h, x, y);
}

pub fn collapse(app: &AppHandle, state: &SharedState) {
    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        eprintln!("[hyperhud] collapse");
    }
    apply_collapsed_geometry(state);
    if let Some(win) = app.get_webview_window(WINDOW) {
        // The chip must accept the pointer to be draggable.
        let _ = win.set_ignore_cursor_events(false);
    }
    crate::capture::set_expanded(state, false);
    let _ = app.emit("hud-visibility", false);
}

// Exact geometry for the collapsed bar. `resize` clamps to the expanded
// minimum, which is right for content but wrong for a 4 px strip.
fn resize_exact(w: i32, h: i32, x: i32, y: i32) {
    let lua = format!(
        "hl.dispatch(hl.dsp.window.resize({{ x = {w}, y = {h}, window = \"class:{CLASS}\" }}))"
    );
    let _ = std::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output();
    hypr_move(x, y);
}

// The window is created by config before the compositor maps it, so the
// off-screen park is retried until it actually lands.
pub fn spawn_initial_geometry(app: AppHandle, state: SharedState) {
    std::thread::spawn(move || {
        // Show the hidden, chip-sized window first: Hyprland cannot move an
        // unmapped toplevel, so applying the geometry before show left it at
        // the compositor's default centre.
        if let Some(win) = app.get_webview_window(WINDOW) {
            let _ = win.set_ignore_cursor_events(false);
            let _ = win.show();
        }
        // Give the compositor a moment to map it before moving; an unmapped
        // toplevel ignores the move.
        std::thread::sleep(Duration::from_millis(250));
        // Start folded into the bar. Never run for seconds: if the user already
        // expanded the HUD, stop, or this thread will collapse it mid-answer.
        for _ in 0..12 {
            if crate::capture::expanded(&state) {
                break;
            }
            apply_collapsed_geometry(&state);
            if let Some((_, h, ..)) = hypr_window_geom() {
                if h <= HUD_BAR_H + 2 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !crate::capture::expanded(&state) {
            apply_collapsed_geometry(&state);
            let _ = app.emit("hud-visibility", false);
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
    if !crate::capture::expanded(state) {
        expand(app, state);
    }
    // This is the explicit ask (SUPER+R), so force a read even with proactive off.
    crate::llm::spawn_observe(state.clone(), app.clone(), true);
}

pub fn spawn_hitbox(app: AppHandle, state: SharedState) {
    std::thread::spawn(move || {
        let mut outside_since: Option<Instant> = None;
        let mut collapse_seen_since: Option<Instant> = None;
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
                if let Some((_, ah, wx, wy)) = hypr_window_geom() {
                    // The collapsed state is a 4 px bar on screen. Only a
                    // taller window here is a leak, and only after a grace
                    // period: an expand sets the state and geometry over a few
                    // milliseconds and must not be folded straight back.
                    if wx < pw && wy < ph && ah > HUD_BAR_H + 8 {
                        let now = Instant::now();
                        let since = *collapse_seen_since.get_or_insert(now);
                        if now.duration_since(since) > Duration::from_millis(1200) {
                            collapse(&app, &state);
                            collapse_seen_since = None;
                            outside_since = None;
                            continue;
                        }
                    } else {
                        collapse_seen_since = None;
                    }
                }
                // No hover hot zone: the collapsed chip opens on click and
                // SUPER+R is the explicit read. A 520x120 corner zone used to
                // expand the HUD whenever the pointer crossed the bar.
            } else {
                collapse_seen_since = None;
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