//! Analyse a picture with an AI model: the picture goes to an
//! OpenAI-style chat service (OpenAI, a local Ollama or LM Studio, OpenRouter...) with a question,
//! and the answer is shown. The key is kept in Windows' Credential Manager.

use crate::settings::Settings;
use image::RgbaImage;

pub const KEY_NAME: &str = "AI image analysis";

pub fn set_key(key: &str) -> Result<(), String> {
    crate::cloud::keep(KEY_NAME, if key.trim().is_empty() { None } else { Some(key.trim()) })
}

/// Ask about a picture; the service's answer.
pub fn ask(s: &Settings, img: &RgbaImage) -> Result<String, String> {
    if s.ai_endpoint.trim().is_empty() || s.ai_model.trim().is_empty() {
        return Err("Set the service and model in Settings › Text reading.".into());
    }
    // Big pictures are made smaller first (the services shrink them anyway, and pay by size).
    let img = if img.width().max(img.height()) > 2048 {
        crate::shrink::within(img, 2048, image::imageops::FilterType::Lanczos3)
    } else {
        img.clone()
    };
    let mut png = Vec::new();
    crate::encode::png_bytes(&img, true, &mut png)?;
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
    let key = crate::cloud::kept(KEY_NAME);
    if key.is_none() && crate::os::secrets::has(KEY_NAME) {
        return Err(crate::cloud::locked("the service"));
    }
    answered(s.ai_endpoint.trim(), key, body, SILENT)
}

/// How long the service can say nothing, before its answer or in the middle of it. A model on this PC can think
/// for minutes, and some services begin their answer before they think.
const SILENT: std::time::Duration = std::time::Duration::from_secs(600);

fn answered(at: &str, key: Option<String>, body: String, silent: std::time::Duration) -> Result<String, String> {
    let mut req = crate::cloud::post(at).config().timeout_recv_response(Some(silent)).timeout_per_read(Some(silent)).build().header("Content-Type", "application/json");
    if let Some(k) = &key {
        req = req.header("Authorization", &format!("Bearer {k}"));
    }
    let mut r = req.send(body).map_err(crate::cloud::why)?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().map_err(crate::cloud::why)?;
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

    /// A service that goes silent in the middle of its answer is given up on, and a whole answer is read.
    #[test]
    fn a_silent_service_is_given_up_on() {
        use std::io::{Read, Write};
        // (The limit is short only where the service stays silent.)
        let ask = |answer: &'static str, limit: u64| {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = format!("http://{}/", server.local_addr().unwrap());
            let taken = std::thread::spawn(move || {
                let (mut c, _) = server.accept().unwrap();
                assert!(c.read(&mut [0; 4096]).unwrap() > 0);
                c.write_all(answer.as_bytes()).unwrap();
                // (Until the other side goes.)
                while let Ok(1..) = c.read(&mut [0; 4096]) {}
            });
            let start = std::time::Instant::now();
            let said = super::answered(&at, None, "{}".into(), std::time::Duration::from_millis(limit));
            assert!(start.elapsed().as_secs() < 60);
            taken.join().unwrap();
            said
        };
        assert!(ask("", 300).unwrap_err().contains("didn't answer in time"));
        assert!(ask("HTTP/1.1 200 X\r\nContent-Length: 51\r\n\r\n{\"choices\":", 300).unwrap_err().contains("didn't answer in time"));
        assert_eq!(ask("HTTP/1.1 200 X\r\nContent-Length: 47\r\n\r\n{\"choices\":[{\"message\":{\"content\":\" A cat \"}}]}", 60_000).unwrap(), "A cat");
    }
}
