use crate::state::SharedState;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use tauri::Emitter;

pub fn socket_path() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("XDG_RUNTIME_DIR") {
        if !d.is_empty() {
            return std::path::PathBuf::from(d).join("hyperhud.sock");
        }
    }
    crate::config::cache_dir().join("control.sock")
}

// Control socket. The first byte selects the action; the rest is an optional
// payload: 't' toggles the overlay, 'r' re-reads the screen, 'p' plans a command.
pub fn spawn(state: SharedState, app: tauri::AppHandle) {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    if let Ok(listener) = UnixListener::bind(&path) {
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if let Ok(mut stream) = conn {
                    let mut buf = Vec::new();
                    let _ = stream.read_to_end(&mut buf);
                    let _ = stream.write_all(b"ok");
                    match buf.first() {
                        Some(b'h') => crate::overlay::collapse(&app, &state),
                        Some(b'r') => crate::overlay::reread(&app, &state),
                        Some(b'p') => {
                            let text = String::from_utf8_lossy(&buf[1..]).to_string();
                            crate::planner::plan_command(state.clone(), app.clone(), text);
                        }
                        Some(b'R') => {
                            let text = String::from_utf8_lossy(&buf[1..]).to_string();
                            crate::exec::run_command(state.clone(), app.clone(), text);
                        }
                        Some(b'l') => {
                            let text = String::from_utf8_lossy(&buf[1..]).to_string();
                            crate::exec::locate_only(state.clone(), app.clone(), text);
                        }
                        Some(b'k') => crate::kill::engage(&app, &state),
                        Some(b'v') => {
                            let now = !crate::capture::voice_listening(&state);
                            crate::capture::set_voice_listening(&state, now);
                            if now {
                                state.lock().unwrap().voice_since_ms = now_ms();
                            }
                            eprintln!("[hyperhud] voice commands: {}", if now { "listening" } else { "off" });
                            let _ = app.emit(
                                "hud-token",
                                if now { "Voice commands: listening" } else { "Voice commands: off" },
                            );
                        }
                        _ => crate::overlay::toggle(&app, &state),
                    }
                }
            }
        });
    } else {
        eprintln!("[hyperhud] control socket unavailable");
    }
}

fn send(cmd: u8, payload: &[u8]) {
    let path = socket_path();
    match UnixStream::connect(&path) {
        Ok(mut stream) => {
            let _ = stream.write_all(&[cmd]);
            let _ = stream.write_all(payload);
            let _ = stream.shutdown(Shutdown::Write);
            let mut buf = [0u8; 4];
            let _ = stream.read(&mut buf);
            std::process::exit(0);
        }
        Err(_) => {
            eprintln!("hyperhud: not running");
            std::process::exit(1);
        }
    }
}

pub fn send_toggle() {
    send(b't', b"");
}

pub fn send_hide() {
    send(b'h', b"");
}

pub fn send_reread() {
    send(b'r', b"");
}

pub fn send_plan(text: &str) {
    send(b'p', text.as_bytes());
}

pub fn send_run(text: &str) {
    send(b'R', text.as_bytes());
}

pub fn send_locate(text: &str) {
    send(b'l', text.as_bytes());
}

pub fn send_voice() {
    send(b'v', b"");
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// Emergency stop: ask the running HUD to abort and exit, then make sure no
// HyperHud process survives even if the socket is unresponsive.
pub fn send_kill() {
    let path = socket_path();
    if let Ok(mut stream) = UnixStream::connect(&path) {
        let _ = stream.write_all(b"k");
        let _ = stream.shutdown(Shutdown::Write);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
        let mut buf = [0u8; 4];
        let _ = stream.read(&mut buf);
    }
    let me = std::process::id();
    if let Ok(out) = std::process::Command::new("pgrep").arg("-x").arg("hyperhud").output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Ok(pid) = line.trim().parse::<u32>() {
                if pid != me {
                    let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
                }
            }
        }
    }
    std::process::exit(0);
}
