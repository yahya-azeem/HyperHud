mod audio;
mod capture;
mod command_input;
mod config;
mod exec;
#[allow(dead_code)]
mod input;
mod kill;
mod llm;
mod overlay;
mod planner;
mod reader;
mod state;
mod systemone;
mod toggle;
mod vision;
#[allow(dead_code)]
mod wake;

use state::{AppState, HudStatus, SharedState};
use tauri::{AppHandle, Emitter, Manager, State};

pub fn run() {
    if std::env::args().any(|a| a == "--toggle") {
        toggle::send_toggle();
        return;
    }
    if std::env::args().any(|a| a == "--reread") {
        toggle::send_reread();
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--plan") {
        let text = args.get(i + 1..).map(|s| s.join(" ")).unwrap_or_default();
        toggle::send_plan(&text);
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--run") {
        let text = args.get(i + 1..).map(|s| s.join(" ")).unwrap_or_default();
        toggle::send_run(&text);
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--locate") {
        let text = args.get(i + 1..).map(|s| s.join(" ")).unwrap_or_default();
        toggle::send_locate(&text);
        return;
    }
    if args.iter().any(|a| a == "--kill") {
        toggle::send_kill();
        return;
    }
    if args.iter().any(|a| a == "--voice") {
        toggle::send_voice();
        return;
    }

    let shared: SharedState = std::sync::Arc::new(std::sync::Mutex::new(AppState::new(
        config::Config::load(),
    )));

    tauri::Builder::default()
        .manage(shared.clone())
        .setup(move |app| {
            let handle = app.handle().clone();

            overlay::spawn_initial_geometry(handle.clone(), shared.clone());
            overlay::register_reread_bind(&shared);
            overlay::register_kill_bind(&shared);
            overlay::register_voice_bind(&shared);

            audio::spawn(shared.clone(), handle.clone());
            overlay::spawn_hitbox(handle.clone(), shared.clone());
            toggle::spawn(shared.clone(), handle.clone());

            if capture::stt_cmd(&shared).is_none() {
                capture::set_status(&shared, HudStatus::SttUnavailable);
            } else {
                capture::set_status(&shared, HudStatus::Listening);
            }
            let _ = handle.emit("hud-status", capture::status_key(&shared));

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ask_llm,
            hud_blurred,
            hud_focus,
            hud_collapse,
            get_status,
            get_transcript,
            capture_now,
            hud_resize,
            hud_max_height
        ])
        .run(tauri::generate_context!())
        .expect("error while running hyperhud");
}

#[tauri::command]
async fn ask_llm(
    app: AppHandle,
    state: State<'_, SharedState>,
    query: String,
) -> Result<(), String> {
    llm::ask(state.inner().clone(), app, query).await
}

#[tauri::command]
fn hud_blurred(app: AppHandle, state: State<'_, SharedState>) {
    overlay::collapse(&app, state.inner());
}

#[tauri::command]
fn hud_focus(app: AppHandle, state: State<'_, SharedState>) {
    overlay::expand(&app, state.inner());
}

#[tauri::command]
fn hud_collapse(app: AppHandle, state: State<'_, SharedState>) {
    overlay::collapse(&app, state.inner());
}

#[tauri::command]
fn get_status(state: State<'_, SharedState>) -> String {
    capture::status_key(state.inner())
}

#[tauri::command]
fn get_transcript(state: State<'_, SharedState>) -> String {
    capture::transcript_tail(state.inner())
}

#[tauri::command]
fn capture_now(state: State<'_, SharedState>) -> Result<String, String> {
    let f = capture::capture(state.inner())?;
    Ok(format!(
        "captured {}x{} in {}ms",
        f.width, f.height, f.elapsed_ms
    ))
}

#[tauri::command]
fn hud_resize(state: State<'_, SharedState>, height: f64) -> f64 {
    overlay::resize(state.inner(), height)
}

#[tauri::command]
fn hud_max_height(state: State<'_, SharedState>) -> f64 {
    overlay::max_height(state.inner())
}