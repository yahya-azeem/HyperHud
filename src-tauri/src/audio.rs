use crate::state::SharedState;
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Command, Stdio};
use tauri::{AppHandle, Emitter};

const BYTES_PER_SEC: usize = 16000 * 2; // 16kHz mono s16le
const BUFFER_SECS: usize = 12;

pub fn spawn(state: SharedState, app: AppHandle) {
    // No STT command means speech input is off: do not open the microphone at
    // all. (There has never been a speech-output path in HyperHud.)
    if crate::capture::stt_cmd(&state).is_none() {
        return;
    }
    std::thread::spawn(move || run(state, app));
}

fn run(state: SharedState, app: AppHandle) {
    let (src, interval) = {
        let s = state.lock().unwrap();
        (s.config.audio_source.clone(), s.config.stt_interval_secs.max(1))
    };
    // Transcribe a window of `interval` seconds but advance only half of it, so
    // consecutive windows overlap. Without the overlap a phrase that starts just
    // before a boundary arrives split across two chunks ("…hey" | "jarvis…") and
    // neither matches the wake phrase — a common way commands were being missed.
    let step = (interval / 2).max(1);

    let mut ring: VecDeque<u8> = VecDeque::with_capacity(BYTES_PER_SEC * BUFFER_SECS);
    let max_cap = BYTES_PER_SEC * BUFFER_SECS;
    let mut since_last = 0usize;
    let mut has_cmd = crate::capture::stt_cmd(&state).is_some();

    loop {
        if crate::kill::aborted() {
            break;
        }
        if !has_cmd {
            has_cmd = crate::capture::stt_cmd(&state).is_some();
        }

        let mut parec = Command::new("parec");
        if !src.trim().is_empty() {
            parec.args(["--device", &src]);
        }
        let child = parec
            .args(["--format=s16le", "--rate=16000", "--channels=1", "--raw"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();

        let mut stdout = match child {
            Ok(c) => c.stdout.expect("parec stdout"),
            Err(e) => {
                eprintln!("[hyperhud] audio: parec failed ({}) — retrying in 3s", e);
                std::thread::sleep(std::time::Duration::from_secs(3));
                continue;
            }
        };

        let mut chunk = [0u8; 4096];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    for b in &chunk[..n] {
                        if ring.len() >= max_cap {
                            ring.pop_front();
                        }
                        ring.push_back(*b);
                    }
                    since_last += n;

                    if since_last >= BYTES_PER_SEC * step as usize {
                        since_last = 0;
                        // Safeguard: voice mode turns itself off after a while.
                        if crate::capture::voice_listening(&state) {
                            let (since, timeout) = {
                                let s = state.lock().unwrap();
                                (s.voice_since_ms, s.config.voice_mode_timeout_secs)
                            };
                            if since > 0 && now_ms().saturating_sub(since) > timeout * 1000 {
                                crate::capture::set_voice_listening(&state, false);
                                eprintln!("[hyperhud] voice mode timed out");
                            }
                        }
                        if has_cmd {
                            if let Some(text) = transcribe_chunk(&state, &ring, interval) {
                                crate::capture::append_transcript(&state, text.clone());
                                // Optional (off by default): re-read the screen on new
                                // speech. Off avoids a model call every STT chunk.
                                let speech_reads = {
                                    let s = state.lock().unwrap();
                                    s.config.proactive && s.config.proactive_on_speech
                                };
                                if speech_reads && crate::capture::expanded(&state) {
                                    crate::llm::spawn_observe(state.clone(), app.clone(), false);
                                }
                                handle_voice(&state, &app, &text);
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!("[hyperhud] audio: read error ({}) — restarting capture", e);
                    break;
                }
            }
        }

        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn transcribe_chunk(state: &SharedState, ring: &VecDeque<u8>, interval: u64) -> Option<String> {
    let cmd = match crate::capture::stt_cmd(state) {
        Some(c) => c,
        None => return None,
    };

    let take = BYTES_PER_SEC * interval as usize;
    let start = ring.len().saturating_sub(take);
    let bytes: Vec<u8> = ring.iter().skip(start).copied().collect();
    if bytes.len() < BYTES_PER_SEC {
        return None; // not enough audio yet
    }

    // Skip near-silent windows: whisper is slow, and given only room noise it
    // invents text ("Thank you.", "you") that can look like speech. A quiet
    // window is usually a pause between phrases rather than a missed command.
    let peak = bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
        .max()
        .unwrap_or(0);
    if peak < 350 {
        return None;
    }

    let dir = crate::config::cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let wav_path = dir.join(format!("chunk_{}.wav", std::process::id()));

    if let Err(e) = write_wav(&wav_path, &bytes) {
        eprintln!("[hyperhud] audio: wav write failed: {}", e);
        return None;
    }

    let args: Vec<String> = cmd
        .iter()
        .map(|a| if a == "{file}" { wav_path.to_string_lossy().into_owned() } else { a.clone() })
        .collect();

    let out = Command::new(&args[0]).args(&args[1..]).output();
    let _ = std::fs::remove_file(&wav_path);

    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Ok(o) => {
            eprintln!(
                "[hyperhud] audio: stt failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            );
            return None;
        }
        Err(e) => {
            eprintln!("[hyperhud] audio: stt launch failed: {}", e);
            return None;
        }
    };

    if text.is_empty() {
        return None;
    }
    Some(text)
}

// Turn recognised speech into a command: "Hey Jev <command>" always works when
// voice commands are on; a bare utterance runs while voice mode is listening.
// Safeguard: an identical command repeated within the cooldown is ignored, so a
// stuck audio loop can't hammer the same action.
fn handle_voice(state: &SharedState, app: &tauri::AppHandle, text: &str) {
    let (enabled, phrase, cooldown) = {
        let s = state.lock().unwrap();
        (
            s.config.voice_commands,
            s.config.voice_wake_phrase.clone(),
            s.config.voice_command_cooldown_secs,
        )
    };
    if !enabled {
        return;
    }
    let mut command: Option<String> = None;
    if !phrase.trim().is_empty() {
        if let Some(cmd) = crate::wake::command(text, &phrase) {
            let cmd = cmd.trim();
            if !cmd.is_empty() {
                command = Some(cmd.to_string());
            }
        }
    }
    if command.is_none() && crate::capture::voice_listening(state) {
        let cmd = text.trim();
        if !cmd.is_empty() {
            command = Some(cmd.to_string());
        }
    }
    let Some(cmd) = command else { return };

    // Visible cue: tell the HUD what was heard, so it's obvious when the mic and
    // wake phrase worked (and what was mis-heard when they didn't).
    let _ = app.emit("hud-heard", format!("heard: {} — {cmd}", text.trim()));

    let now = now_ms();
    {
        let s = state.lock().unwrap();
        if !s.last_voice_cmd.is_empty()
            && s.last_voice_cmd.eq_ignore_ascii_case(&cmd)
            && now.saturating_sub(s.last_voice_ms) < cooldown * 1000
        {
            eprintln!("[hyperhud] voice: ignored repeat '{cmd}'");
            return;
        }
    }
    {
        let mut s = state.lock().unwrap();
        s.last_voice_cmd = cmd.clone();
        s.last_voice_ms = now;
    }
    crate::exec::run_command(state.clone(), app.clone(), cmd);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn write_wav(path: &std::path::Path, pcm: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let sample_rate = 16000u32;
    let channels = 1u16;
    let bits = 16u16;
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * channels as u32 * bits as u32 / 8;
    // block align is a 16-bit field: channels * bits / 8 (was written as 32-bit,
    // which shifted the "data" tag and made every WAV unreadable)
    let block_align = channels * bits / 8;

    let mut f = std::fs::File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&channels.to_le_bytes())?;
    f.write_all(&sample_rate.to_le_bytes())?;
    f.write_all(&byte_rate.to_le_bytes())?;
    f.write_all(&block_align.to_le_bytes())?;
    f.write_all(&bits.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    f.write_all(pcm)?;
    f.flush()
}