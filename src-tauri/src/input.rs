// Low-level desktop input for Hyprland: pointer positioning via the compositor
// (exact) and clicks/scroll via ydotool; keyboard/text via wtype. Mirrors the
// action verbs of jev-use Sources/JevDesktop/Desktop.swift.

use std::process::{Command, Stdio};

fn ydotoold_socket() -> String {
    if let Ok(s) = std::env::var("YDOTOOL_SOCKET") {
        if !s.is_empty() {
            return s;
        }
    }
    if let Ok(d) = std::env::var("XDG_RUNTIME_DIR") {
        if !d.is_empty() {
            return format!("{d}/.ydotool_socket");
        }
    }
    "/tmp/.ydotool_socket".to_string()
}

fn run(cmd: &str, args: &[&str]) {
    let _ = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn run_ydotool(args: &[&str]) -> bool {
    let sock = ydotoold_socket();
    Command::new("ydotool")
        .args(args)
        .env("YDOTOOL_SOCKET", sock)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn hypr_eval(lua: &str) {
    run("hyprctl", &["eval", lua]);
}

/// Absolute pointer position (exact, unlike ydotool's accelerated move).
pub fn move_pointer(x: i32, y: i32) {
    hypr_eval(&format!(
        "hl.dispatch(hl.dsp.cursor.move({{ x = {x}, y = {y} }}))"
    ));
}

pub fn click(button: &str) -> bool {
    let code = match button.to_lowercase().as_str() {
        "right" => "0xC1",
        "middle" => "0xC2",
        _ => "0xC0", // left
    };
    run_ydotool(&["click", code])
}

/// Click at a screen coordinate: position exactly, then click the button.
/// Returns false when the click could not be delivered (e.g. ydotoold is down).
pub fn click_at(x: i32, y: i32, button: &str) -> bool {
    move_pointer(x, y);
    std::thread::sleep(std::time::Duration::from_millis(60));
    click(button)
}

pub fn scroll(down: bool, times: i32) -> bool {
    let times = times.max(1);
    let step = if down { "-1" } else { "1" };
    let mut ok = true;
    for _ in 0..times {
        ok &= run_ydotool(&["mousemove", "-w", "--", step, "0"]);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    ok
}

/// Whether the ydotoold daemon is actually reachable. Clicks and scrolling go
/// through it; without it they fail silently, so callers should check.
pub fn ydotool_ready() -> bool {
    let sock = ydotoold_socket();
    std::os::unix::net::UnixStream::connect(&sock).is_ok()
}

pub fn type_text(text: &str) {
    run("wtype", &["--", text]);
}

/// Returns false for a key name we don't map.
pub fn press_key(name: &str) -> bool {
    let keysym = match name.trim().to_lowercase().as_str() {
        "return" | "enter" => "Return",
        "space" => "space",
        "escape" | "esc" => "Escape",
        "tab" => "Tab",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "Prior",
        "pagedown" | "page_down" => "Next",
        _ => return false,
    };
    run("wtype", &["-k", keysym]);
    true
}

pub fn focus_class(class: &str) {
    hypr_eval(&format!(
        "hl.dispatch(hl.dsp.focus({{ window = \"class:^(.*{class}.*)$\" }}))"
    ));
}

fn client_classes() -> Vec<String> {
    let out = match Command::new("hyprctl").args(["-j", "clients"]).output() {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| c.get("class").and_then(|x| x.as_str()).map(str::to_string))
        .collect()
}

/// Focus an already-running app whose class matches, else launch it.
pub fn open_app(name: &str) -> String {
    let needle = name.to_lowercase();
    if let Some(class) = client_classes()
        .into_iter()
        .find(|c| c.to_lowercase().contains(&needle))
    {
        focus_class(&class);
        return format!("Focused {class}");
    }
    let id = name.to_lowercase().replace(' ', "-");
    let launched = Command::new("gtk-launch")
        .arg(&id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if launched {
        return format!("Launched {id}");
    }
    let _ = Command::new("setsid")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    format!("Launch requested: {name}")
}

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

pub fn open_path(path: &str) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn kill_app(name: &str) -> bool {
    let needle = name.to_lowercase();
    let out = match Command::new("hyprctl").args(["-j", "clients"]).output() {
        Ok(o) => o,
        Err(_) => return false,
    };
    let v: serde_json::Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(_) => return false,
    };
    for c in v.as_array().into_iter().flatten() {
        let class = c.get("class").and_then(|x| x.as_str()).unwrap_or("");
        if class.to_lowercase().contains(&needle) {
            if let Some(pid) = c.get("pid").and_then(|x| x.as_i64()) {
                let _ = Command::new("kill").arg(pid.to_string()).status();
                return true;
            }
        }
    }
    false
}
