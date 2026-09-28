// Emergency killswitch. A process-wide abort flag lets long loops (command
// execution, audio capture, streaming) stop immediately; engaging it also hides
// the HUD, stops any input helpers we may have launched, and exits.

use std::sync::atomic::{AtomicBool, Ordering};

static ABORT: AtomicBool = AtomicBool::new(false);

pub fn aborted() -> bool {
    ABORT.load(Ordering::SeqCst)
}

pub fn trigger() {
    ABORT.store(true, Ordering::SeqCst);
}

/// Abort all in-flight work, hide the overlay, and terminate HyperHud.
pub fn engage(app: &tauri::AppHandle, state: &crate::state::SharedState) {
    trigger();
    crate::overlay::collapse(app, state);
    // Stop any input helpers mid-flight (each is short-lived, but be safe).
    for p in ["wtype", "ydotool"] {
        let _ = std::process::Command::new("pkill")
            .args(["-x", p])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    std::thread::sleep(std::time::Duration::from_millis(80));
    std::process::exit(0);
}
