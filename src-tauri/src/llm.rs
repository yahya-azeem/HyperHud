use crate::state::SharedState;
use reqwest::header::HeaderMap;
use tauri::{AppHandle, Emitter};

pub async fn ask(state: SharedState, app: AppHandle, query: String) -> Result<(), String> {
    // Every run gets a generation; a newer run supersedes this one so a fresh
    // proactive read or typed query cancels an in-flight stream.
    let my_gen = {
        let mut s = state.lock().unwrap();
        s.run_gen = s.run_gen.wrapping_add(1);
        s.run_gen
    };

    // fresh slate for the pane: a new read replaces the previous output
    let _ = app.emit("hud-clear", ());

    let (transcript, capture, model, _q, site_url) =
        crate::capture::snapshot_for_llm(&state);

    // OpenCode Go is OpenAI-compatible: point at <api_base>/chat/completions and
    // send a stable session id so the gateway can route and cache the prompt.
    let (api_key, endpoint, system_prompt, session_id, browser_on, browser_cmd, browser_max, browser_timeout, fast_mode, max_output_tokens) = {
        let s = state.lock().unwrap();
        (
            s.config.api_key()?,
            format!(
                "{}/chat/completions",
                s.config.api_base.trim_end_matches('/')
            ),
            s.config.system_prompt.clone(),
            s.session_id.clone(),
            s.config.browser_context,
            s.config.browser_context_cmd.clone(),
            s.config.browser_context_max_chars,
            s.config.browser_context_timeout_ms,
            s.config.fast_mode,
            s.config.max_output_tokens,
        )
    };

    // Read the active browser tab in a blocking task: AT-SPI needs a round trip
    // through D-Bus and must never stall the async runtime.
    let page = if browser_on {
        let cmd = browser_cmd.unwrap_or_else(crate::browser::default_cmd);
        tauri::async_runtime::spawn_blocking(move || {
            crate::browser::read(cmd, browser_max, browser_timeout)
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };

    crate::capture::set_status(&state, crate::state::HudStatus::Processing);

    let mut headers = HeaderMap::new();
    headers.insert("Authorization", format!("Bearer {}", api_key).parse().unwrap());
    headers.insert("User-Agent", "hyperhud/0.1.0".parse().unwrap());
    headers.insert("x-opencode-session", session_id.parse().unwrap());
    if !site_url.is_empty() {
        headers.insert("HTTP-Referer", site_url.parse().unwrap());
    }
    headers.insert("X-Title", "hyperhud".parse().unwrap());

    let transcript_block = if transcript.trim().is_empty() {
        "(no transcript yet)".to_string()
    } else {
        transcript
    };

    let page_block = page
        .as_ref()
        .map(|p| p.as_prompt_block())
        .unwrap_or_default();
    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        match &page {
            Some(p) => eprintln!(
                "[hyperhud] browser context: {} chars, {}",
                p.text.len(),
                p.title
            ),
            None => eprintln!("[hyperhud] browser context: none"),
        }
    }
    let prompt_text = if page_block.is_empty() {
        format!(
            "Conversation Transcript:\n{}\n\nUser Query: {}",
            transcript_block, query
        )
    } else {
        format!(
            "{}\n\nConversation Transcript:\n{}\n\nUser Query: {}",
            page_block, transcript_block, query
        )
    };

    let user_content = if let Some(frame) = &capture {
        serde_json::json!([
            {
                "type": "text",
                "text": prompt_text
            },
            {
                "type": "image_url",
                "image_url": {
                    "url": format!("data:image/jpeg;base64,{}", frame.jpeg_base64)
                }
            }
        ])
    } else {
        serde_json::json!([
            {
                "type": "text",
                "text": prompt_text
            }
        ])
    };

    let messages = vec![
        serde_json::json!({ "role": "system", "content": system_prompt }),
        serde_json::json!({ "role": "user", "content": user_content }),
    ];

    let mut payload = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": true,
        "max_tokens": max_output_tokens
    });
    if fast_mode {
        // The provider accepts both forms; `thinking` is the one that actually
        // removes the hidden chain-of-thought on this model.
        payload["thinking"] = serde_json::json!({ "type": "disabled" });
        payload["reasoning_effort"] = serde_json::json!("low");
    }

    let started = std::time::Instant::now();
    let client = reqwest::Client::new();
    let resp = client
        .post(&endpoint)
        .headers(headers)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("request failed: {}", e))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        crate::capture::set_status(&state, crate::state::HudStatus::Error(body.clone()));
        return Err(format!("OpenRouter {}: {}", status, body));
    }

    crate::capture::set_status(&state, crate::state::HudStatus::Streaming);

    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::new();
    let mut answer = String::new();

    loop {
        let chunk = match resp.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                crate::capture::set_status(&state, crate::state::HudStatus::Error(e.to_string()));
                return Err(format!("stream error: {}", e));
            }
        };
        buf.extend_from_slice(&chunk);
        let mut consumed = 0usize;
        let mut done = false;
        for (i, &b) in buf.iter().enumerate() {
            if b == b'\n' {
                let line = std::str::from_utf8(&buf[consumed..i]).unwrap_or("");
                consumed = i + 1;
                if let Some(data) = parse_sse_line(line) {
                    if data == "[DONE]" {
                        done = true;
                        break;
                    }
                    if let Some(delta) = parse_delta(data) {
                        let s = state.lock().unwrap();
                        if s.run_gen != my_gen || crate::kill::aborted() {
                            return Ok(()); // superseded or killed
                        }
                        drop(s);
                        if answer.is_empty() && std::env::var_os("HYPERHUD_DEBUG").is_some() {
                            eprintln!("[hyperhud] first token {} ms", started.elapsed().as_millis());
                        }
                        answer.push_str(&delta);
                        let _ = app.emit("hud-token", delta);
                    }
                }
            }
        }
        buf.drain(..consumed);
        if done {
            break;
        }
    }

    if std::env::var_os("HYPERHUD_DEBUG").is_some() {
        eprintln!("[hyperhud] answered in {} ms", started.elapsed().as_millis());
    }
    crate::capture::set_status(&state, crate::state::HudStatus::Idle);

    let exchange = serde_json::json!([
        { "role": "user", "content": query },
        { "role": "assistant", "content": answer }
    ]);
    if let Some(arr) = exchange.as_array() {
        for m in arr {
            crate::capture::push_history(&state, m.clone());
        }
    }

    Ok(())
}

fn parse_sse_line(line: &str) -> Option<&str> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("data:") {
        Some(rest.trim())
    } else {
        None
    }
}

fn parse_delta(data: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(data).ok()?;
    let choices = v.get("choices")?.as_array()?;
    let first = choices.first()?;
    let delta = first.get("delta")?;
    if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    // Hidden deliberation is deliberately not shown: the HUD is for answers,
    // not a transcript of the model thinking to itself.
    None
}

// Proactive read: capture the current screen and ask the model to make sense of
// it without a typed query. Triggered on summon and on new speech. Skipped while
// another request is streaming, and rate-limited so a burst of triggers doesn't
// spam the API.
pub fn spawn_observe(state: SharedState, app: AppHandle, force: bool) {
    let now = now_ms();
    let prompt = {
        let mut s = state.lock().unwrap();
        if !s.config.proactive && !force {
            return;
        }
        if std::env::var_os("HYPERHUD_DEBUG").is_some() {
            eprintln!("[hyperhud] observe force={force}");
        }
        if matches!(
            s.status,
            crate::state::HudStatus::Processing | crate::state::HudStatus::Streaming
        ) {
            return;
        }
        if !force
            && now.saturating_sub(s.last_auto_ms) < s.config.proactive_min_interval_secs * 1000
        {
            return;
        }
        s.last_auto_ms = now;
        s.config.proactive_prompt.clone()
    };

    std::thread::spawn(move || {
        if let Err(e) = crate::capture::capture(&state) {
            eprintln!("[hyperhud] proactive capture failed: {}", e);
            return;
        }
        if let Err(e) = tauri::async_runtime::block_on(ask(state.clone(), app, prompt)) {
            eprintln!("[hyperhud] proactive ask failed: {}", e);
        }
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}