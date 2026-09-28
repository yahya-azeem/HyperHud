// Vision fallback for apps with no accessibility tree (browsers, terminals).
// Captures the focused window and asks the configured vision model for the
// pixel coordinates of the described target, mapped back to screen coordinates.

use crate::state::SharedState;

pub fn locate(
    state: &SharedState,
    description: &str,
    app: &str,
    window: &str,
) -> Result<Option<(i32, i32)>, String> {
    let shot = crate::capture::capture_shot(state)?;
    let Some((gx, gy, gw, gh)) = shot.region else {
        return Err("vision fallback needs a focused-window capture".to_string());
    };
    let img_w = shot.frame.width.max(1) as f64;
    let img_h = shot.frame.height.max(1) as f64;

    let (base, key, model, session) = {
        let s = state.lock().unwrap();
        (
            s.config.api_base.clone(),
            s.config.api_key()?,
            s.config.model.clone(),
            s.session_id.clone(),
        )
    };

    let prompt = format!(
        "Screenshot of application '{app}' (window '{window}'), image size {}x{} pixels. \
         Find the UI element that best matches: \"{description}\". \
         Reply with JSON only: {{\"x\": <int>, \"y\": <int>}} with the pixel coordinates of its \
         centre in THIS image, or {{\"x\": null, \"y\": null}} if it is not visible.",
        img_w as i64, img_h as i64
    );
    let body = serde_json::json!({
        "model": model,
        "max_tokens": 1000,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": "You locate UI elements in screenshots. Reply with JSON only." },
            { "role": "user", "content": [
                { "type": "text", "text": prompt },
                { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{}", shot.frame.jpeg_base64) } }
            ]}
        ]
    });

    let resp = tauri::async_runtime::block_on(async {
        reqwest::Client::new()
            .post(format!("{}/chat/completions", base.trim_end_matches('/')))
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .header("User-Agent", "hyperhud/0.1.0")
            .header("x-opencode-session", session)
            .json(&body)
            .send()
            .await
    })
    .map_err(|e| format!("vision request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("vision HTTP {}", resp.status()));
    }
    let v: serde_json::Value = tauri::async_runtime::block_on(resp.json()).map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"].as_str().unwrap_or("");
    eprintln!("[hyperhud] vision raw: {}", content.chars().take(300).collect::<String>());
    let s = match (content.find('{'), content.rfind('}')) {
        (Some(a), Some(b)) if b > a => &content[a..=b],
        _ => content,
    };
    let val: serde_json::Value = serde_json::from_str(s).map_err(|_| "vision JSON".to_string())?;
    let (Some(x), Some(y)) = (
        val.get("x").and_then(|x| x.as_i64()),
        val.get("y").and_then(|y| y.as_i64()),
    ) else {
        return Ok(None);
    };
    let sx = gx + ((x as f64) / img_w * gw as f64).round() as i32;
    let sy = gy + ((y as f64) / img_h * gh as f64).round() as i32;
    Ok(Some((sx, sy)))
}
