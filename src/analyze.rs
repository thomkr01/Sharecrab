//! Analyse a picture with an AI model (ShareX's "Analyze image"): the picture goes to an
//! OpenAI-style chat service (OpenAI, a local Ollama or LM Studio, OpenRouter...) with a question,
//! and the answer is shown. The key is kept in Windows' Credential Manager.

use crate::settings::Settings;
use image::RgbaImage;

pub const KEY_NAME: &str = "AI image analysis";

pub fn has_key() -> bool {
    crate::cloud::kept(KEY_NAME).is_some()
}

pub fn set_key(key: &str) -> Result<(), String> {
    crate::cloud::keep(KEY_NAME, if key.trim().is_empty() { None } else { Some(key.trim()) })
}

/// Ask about a picture; the service's answer.
pub fn ask(s: &Settings, img: &RgbaImage) -> Result<String, String> {
    if s.ai_endpoint.trim().is_empty() || s.ai_model.trim().is_empty() {
        return Err("Set the service and model in Task settings › Analyse pictures.".into());
    }
    // Big pictures are made smaller first (the services shrink them anyway, and pay by size).
    let img = if img.width().max(img.height()) > 2048 {
        image::DynamicImage::ImageRgba8(img.clone()).resize(2048, 2048, image::imageops::FilterType::Lanczos3).to_rgba8()
    } else {
        img.clone()
    };
    let mut png = Vec::new();
    crate::tasks::png_bytes(&img, true, &mut png)?;
    let body = serde_json::json!({
        "model": s.ai_model.trim(),
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": if s.ai_prompt.trim().is_empty() { "Describe this picture." } else { s.ai_prompt.trim() } },
                { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{}", base64(&png)) } }
            ]
        }]
    })
    .to_string();
    let mut req = ureq::post(s.ai_endpoint.trim()).config().http_status_as_error(false)
        .timeout_connect(Some(std::time::Duration::from_secs(30)))
        // A model on this PC can think for minutes.
        .timeout_recv_response(Some(std::time::Duration::from_secs(600)))
        .build().header("Content-Type", "application/json").header("User-Agent", "Sharecrab");
    let key = crate::cloud::kept(KEY_NAME);
    if let Some(k) = &key {
        req = req.header("Authorization", &format!("Bearer {k}"));
    }
    let mut r = req.send(body).map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if !(200..300).contains(&status) {
        let why = v.pointer("/error/message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| text.chars().take(300).collect());
        return Err(format!("the service answered {status}: {why}"));
    }
    v.pointer("/choices/0/message/content").and_then(|c| c.as_str()).map(|c| c.trim().to_string()).ok_or_else(|| "the service's answer had no text".into())
}

fn base64(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_is_standard() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
        assert_eq!(super::base64(b""), "");
    }
}
