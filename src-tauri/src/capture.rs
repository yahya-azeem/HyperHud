use crate::state::{AppState, CapturedFrame, HudStatus, SharedState};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Instant;

pub struct Shot {
    pub frame: CapturedFrame,
    /// Screen rectangle (x, y, w, h) the JPEG was taken from, when known.
    pub region: Option<(i32, i32, i32, i32)>,
}

pub fn capture(state: &SharedState) -> Result<CapturedFrame, String> {
    capture_shot(state).map(|s| s.frame)
}

pub fn capture_shot(state: &SharedState) -> Result<Shot, String> {
    let (headless, max_dim, q, timeout_ms, focused_window) = {
        let s = state.lock().unwrap();
        let cfg = &s.config;
        let headless = cfg
            .headless_output
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| cfg.physical_output.clone().filter(|s| !s.trim().is_empty()))
            .ok_or_else(|| "no output configured for capture (set headless_output or physical_output)".to_string())?;
        (
            headless,
            cfg.capture_max_dim,
            cfg.jpeg_quality,
            cfg.capture_timeout_ms,
            cfg.capture_focused_window,
        )
    };

    let dir = crate::config::cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let pid = std::process::id();
    let png = dir.join(format!("frame_{}.png", pid));
    let jpg = dir.join(format!("frame_{}.jpg", pid));

    let started = Instant::now();
    let mut region: Option<(i32, i32, i32, i32)> = None;
    // Two capture backends:
    //  - ":N"      -> X11 virtual display (hyperhud sandbox): grab its root
    //                 window directly. This is exactly what call participants
    //                 see, and never includes host-side windows.
    //  - otherwise -> Hyprland, via grim. By default we target the focused
    //                 window (skipping our own overlay) so the model sees the
    //                 app being discussed instead of the whole desktop; if no
    //                 suitable window is found we fall back to the configured
    //                 output.
    let shot = if headless.starts_with(':') {
        Command::new("import")
            .args(["-display", &headless, "-window", "root"])
            .arg(&png)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("import failed to launch: {}", e))?
    } else {
        // If the HUD is on screen it would occlude the captured window — and
        // its no_screen_share mask paints a black rectangle over that area — so
        // make it invisible for the brief grim grab, then put it back.
        let hide_hud = expanded(state);
        if hide_hud {
            crate::overlay::hide_for_capture();
        }
        let mut grim = Command::new("grim");
        let geom = if focused_window { focused_window_geom() } else { None };
        region = geom;
        match geom {
            Some((x, y, w, h)) => grim.args(["-g", &format!("{},{} {}x{}", x, y, w, h)]),
            None => grim.args(["-o", &headless]),
        };
        let shot = grim
            .arg(&png)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("grim failed to launch: {}", e));
        if hide_hud {
            crate::overlay::restore_after_capture();
        }
        shot?
    };
    let elapsed = started.elapsed().as_millis() as u64;

    if !shot.status.success() {
        let _ = std::fs::remove_file(&png);
        return Err(if headless.starts_with(':') {
            format!(
                "import could not capture display {} (is the sandbox up? scripts/sandbox.sh start)",
                headless
            )
        } else {
            format!(
                "grim could not capture {} (is the output active?)",
                headless
            )
        });
    }

    // dynamic degradation: if the capture was slow, drop encode resolution
    let mut dim = max_dim;
    if elapsed > timeout_ms && dim > 512 {
        dim = 768;
    }
    if elapsed > timeout_ms * 2 && dim > 512 {
        dim = 512;
    }

    // ffmpeg's mjpeg qscale runs 2 (best) .. 31 (worst), but our config is a
    // 0..100 quality where higher is better. Passing the raw value (as before)
    // fell outside the range and clamped to the worst setting, which is why
    // captures came out so blurry.
    let qv = (31 - (q.min(100) as i32 * 29 / 100)).clamp(2, 31);

    let ff = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&png)
        .arg("-vf")
        // downscale only, with a sharp scaler; never upscale a small window
        .arg(format!("scale='min({},iw)':-2:flags=lanczos", dim))
        .arg("-q:v")
        .arg(qv.to_string())
        .arg(&jpg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg failed to launch: {}", e))?;

    if !ff.success() {
        let _ = std::fs::remove_file(&png);
        return Err("ffmpeg encode failed".to_string());
    }

    let mut buf = Vec::new();
    let f = std::fs::File::open(&jpg).map_err(|e| e.to_string())?;
    f.take(8 * 1024 * 1024).read_to_end(&mut buf).map_err(|e| e.to_string())?;

    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&jpg);

    let (w, h) = jpeg_dims(&buf);
    let frame = CapturedFrame {
        jpeg_base64: B64.encode(&buf),
        width: w,
        height: h,
        elapsed_ms: elapsed,
    };

    state.lock().unwrap().last_capture = Some(frame.clone());
    Ok(Shot { frame, region })
}

// Classes HyperHud's own overlay can appear under; never capture these.
fn is_hud_class(class: &str) -> bool {
    matches!(class, "hyperhud" | "stealth-hud" | "dev.hyperhud.stealth")
}

// Geometry (x, y, w, h) of the focused Hyprland window, ignoring HyperHud's
// overlay. When the HUD itself has focus its entry is skipped and we fall back
// to the next window in the compositor's focus history — i.e. what the user was
// actually looking at just before the HUD opened.
fn focused_window_geom() -> Option<(i32, i32, i32, i32)> {
    let out = Command::new("hyprctl")
        .args(["-j", "clients"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;

    let mut best: Option<(i64, i32, i32, i32, i32)> = None;
    for c in v.as_array()? {
        let class = c.get("class").and_then(|x| x.as_str()).unwrap_or("");
        if is_hud_class(class) {
            continue;
        }
        if !c.get("mapped").and_then(|x| x.as_bool()).unwrap_or(true) {
            continue;
        }
        let (Some(at), Some(size)) = (c.get("at"), c.get("size")) else {
            continue;
        };
        let (Some(x), Some(y)) = (
            at.get(0).and_then(|x| x.as_i64()),
            at.get(1).and_then(|x| x.as_i64()),
        ) else {
            continue;
        };
        let (Some(w), Some(h)) = (
            size.get(0).and_then(|x| x.as_i64()),
            size.get(1).and_then(|x| x.as_i64()),
        ) else {
            continue;
        };
        if w <= 0 || h <= 0 {
            continue;
        }
        // focusHistoryID 0 is the focused window, 1 the one before it, ...
        let fh = c
            .get("focusHistoryID")
            .and_then(|x| x.as_i64())
            .unwrap_or(i64::MAX);
        if best.map(|(bf, ..)| fh < bf).unwrap_or(true) {
            best = Some((fh, x as i32, y as i32, w as i32, h as i32));
        }
    }
    best.map(|(_, x, y, w, h)| (x, y, w, h))
}

fn jpeg_dims(buf: &[u8]) -> (u32, u32) {
    // minimal JPEG SOF marker scan for width/height
    let mut i = 2usize;
    while i + 9 < buf.len() {
        if buf[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = buf[i + 1];
        if marker == 0xD8 || (marker >= 0xD0 && marker <= 0xD7) || marker == 0x01 {
            i += 2;
            continue;
        }
        let len = ((buf[i + 2] as usize) << 8) | buf[i + 3] as usize;
        if marker >= 0xC0 && marker <= 0xCF && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
            let h = ((buf[i + 5] as u32) << 8) | buf[i + 6] as u32;
            let w = ((buf[i + 7] as u32) << 8) | buf[i + 8] as u32;
            return (w, h);
        }
        i += 2 + len;
    }
    (0, 0)
}

// refresh physical monitor geometry cache used for window placement
pub fn refresh_phys(state: &SharedState) {
    if let Some(size) = crate::config::physical_size() {
        state.lock().unwrap().last_phys = size;
    }
}

pub fn snapshot_for_llm(
    state: &SharedState,
) -> (String, Option<CapturedFrame>, String, u32, String) {
    let s = state.lock().unwrap();
    let transcript = s.transcript_tail();
    let capture = s.last_capture.clone();
    let model = s.config.model.clone();
    let site_url = s.config.site_url.clone().unwrap_or_default();
    (transcript, capture, model, s.config.jpeg_quality, site_url)
}

pub fn push_history(state: &SharedState, msg: serde_json::Value) {
    let mut s = state.lock().unwrap();
    s.history.push(msg);
    // aggressive pruning of old context
    let limit = s.config.max_context_tokens * 4;
    let mut total: usize = 0;
    let mut drop = 0usize;
    for (i, m) in s.history.iter().enumerate() {
        total += m.to_string().len();
        if total > limit {
            drop = i + 1;
            break;
        }
    }
    if drop > 0 {
        s.history.drain(0..drop);
    }
}

pub fn set_status(state: &SharedState, st: HudStatus) {
    state.lock().unwrap().status = st;
}

pub fn status_key(state: &SharedState) -> String {
    let s = state.lock().unwrap();
    s.status.key().to_string()
}

pub fn set_stt_enabled(state: &SharedState, v: bool) {
    state.lock().unwrap().stt_enabled = v;
}

pub fn stt_enabled(state: &SharedState) -> bool {
    state.lock().unwrap().stt_enabled
}

pub fn transcript_tail(state: &SharedState) -> String {
    let s = state.lock().unwrap();
    s.transcript_tail()
}

pub fn expanded(state: &SharedState) -> bool {
    state.lock().unwrap().expanded
}

pub fn voice_listening(state: &SharedState) -> bool {
    state.lock().unwrap().voice_listening
}

pub fn set_voice_listening(state: &SharedState, v: bool) {
    state.lock().unwrap().voice_listening = v;
}

pub fn set_expanded(state: &SharedState, v: bool) {
    state.lock().unwrap().expanded = v;
}

pub fn last_phys(state: &SharedState) -> (i32, i32) {
    state.lock().unwrap().last_phys
}

pub fn stt_cmd(state: &SharedState) -> Option<Vec<String>> {
    let s = state.lock().unwrap();
    s.config.stt_cmd.clone()
}

pub fn append_transcript(state: &SharedState, text: String) {
    state.lock().unwrap().push_transcript(text);
}

pub fn empty_status(state: &SharedState) -> HudStatus {
    state.lock().unwrap().status.clone()
}

// A read is in flight (capture + model request). Used to keep the overlay open
// while it is working even if the cursor has moved away.
pub fn busy(state: &SharedState) -> bool {
    matches!(
        state.lock().unwrap().status,
        HudStatus::Processing | HudStatus::Streaming
    )
}

#[allow(dead_code)]
pub fn clear_all(state: &SharedState) {
    let mut s = state.lock().unwrap();
    s.history.clear();
    s.transcript.clear();
    s.last_capture = None;
}