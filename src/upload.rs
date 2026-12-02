//! Custom uploader: sends a file as a multipart form and reads the link from the answer.

use crate::settings::{Service, Settings, Uploader};
use std::path::Path;

/// Uploads that Stop uploads has ended: each upload notes the count when it starts.
static STOPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// End every upload that's running (they fail with "stopped").
pub fn stop_all() {
    STOPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Bytes on their way up, which stop when Stop uploads is used.
pub struct Stoppable {
    data: std::io::Cursor<Vec<u8>>,
    started: u64,
}

impl Stoppable {
    pub fn new(data: Vec<u8>) -> Stoppable {
        Stoppable { data: std::io::Cursor::new(data), started: STOPS.load(std::sync::atomic::Ordering::SeqCst) }
    }
}

impl std::io::Read for Stoppable {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if STOPS.load(std::sync::atomic::Ordering::SeqCst) != self.started {
            return Err(std::io::Error::other("stopped"));
        }
        // Small pieces, so a stop is noticed quickly.
        let n = buf.len().min(64 * 1024);
        self.data.read(&mut buf[..n])
    }
}

/// Upload a file to the chosen destination and get its link.
pub fn send(s: &Settings, path: &Path) -> Result<String, String> {
    if crate::cloud::kind(s.service).is_some() {
        return crate::cloud::upload(s, s.service, path);
    }
    upload_file(&effective(s)?, path)
}

/// The uploader to use for the chosen service.
pub fn effective(s: &Settings) -> Result<Uploader, String> {
    let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
    let u = match s.service {
        Service::Custom => {
            if s.uploader.request_url.trim().is_empty() {
                return Err("The custom uploader isn't set up yet: open Custom uploader settings.".into());
            }
            s.uploader.clone()
        }
        Service::Catbox => Uploader {
            enabled: true,
            name: "Catbox".into(),
            request_url: "https://catbox.moe/user/api.php".into(),
            file_form_name: "fileToUpload".into(),
            headers: vec![],
            arguments: vec![kv("reqtype", "fileupload")],
            url_template: "{response}".into(),
        },
        Service::Litterbox => {
            let time = ["1h", "12h", "24h", "72h"].iter().find(|t| **t == s.litterbox_time).copied().unwrap_or("24h");
            Uploader {
                enabled: true,
                name: "Litterbox".into(),
                request_url: "https://litterbox.catbox.moe/resources/internals/api.php".into(),
                file_form_name: "fileToUpload".into(),
                headers: vec![],
                arguments: vec![kv("reqtype", "fileupload"), kv("time", time)],
                url_template: "{response}".into(),
            }
        }
        Service::Imgur => {
            let id = s.imgur_client_id.trim();
            if id.is_empty() {
                return Err("Imgur needs a free Client ID: see apidocs.imgur.com (register an app at api.imgur.com/oauth2/addclient) and paste it in Destination settings.".into());
            }
            // Same address and answer field the original uses (UploadersLib: api.imgur.com/3/upload, data.link).
            Uploader {
                enabled: true,
                name: "Imgur".into(),
                request_url: "https://api.imgur.com/3/upload".into(),
                file_form_name: "image".into(),
                headers: vec![kv("Authorization", &format!("Client-ID {id}"))],
                arguments: vec![],
                url_template: "{json:data.link}".into(),
            }
        }
        // The original's Uguu address returns the link as plain text.
        Service::Uguu => Uploader {
            enabled: true,
            name: "Uguu".into(),
            request_url: "https://uguu.se/upload.php?output=text".into(),
            file_form_name: "files[]".into(),
            headers: vec![],
            arguments: vec![],
            url_template: "{response}".into(),
        },
        Service::Dropbox | Service::OneDrive | Service::GoogleDrive => {
            return Err("this destination uploads through its own sign-in, not a form".into());
        }
        Service::Vgyme => Uploader {
            enabled: true,
            name: "vgy.me".into(),
            request_url: "https://vgy.me/upload".into(),
            file_form_name: "file".into(),
            headers: vec![],
            // With a vgy.me user key the picture goes into that account.
            arguments: if s.vgyme_user_key.trim().is_empty() { vec![] } else { vec![kv("userkey", s.vgyme_user_key.trim())] },
            url_template: "{json:image}".into(),
        },
    };
    Ok(u)
}

/// Read a ShareX custom uploader file (.sxcu, JSON) into our uploader settings.
pub fn import_sxcu(text: &str) -> Result<Uploader, String> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not a valid uploader file: {e}"))?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let url = get("RequestURL");
    if url.is_empty() {
        return Err("the file has no RequestURL".into());
    }
    let body = get("Body");
    if !body.is_empty() && body != "MultipartFormData" {
        return Err(format!("this uploader sends \"{body}\"; only file-form uploaders are supported"));
    }
    let pairs = |k: &str| -> Vec<(String, String)> {
        v.get(k)
            .and_then(|o| o.as_object())
            .map(|o| o.iter().map(|(a, b)| (a.clone(), b.as_str().map(String::from).unwrap_or_else(|| b.to_string()))).collect())
            .unwrap_or_default()
    };
    // Older files write $json:a.b$ instead of {json:a.b}.
    let mut template = get("URL");
    if template.contains("$json:") {
        let mut out = String::new();
        let mut parts = template.split('$');
        if let Some(first) = parts.next() {
            out += first;
        }
        for (i, p) in parts.enumerate() {
            if i % 2 == 0 && p.starts_with("json:") {
                out += &format!("{{{p}}}");
            } else if i % 2 == 0 {
                out += &format!("${p}$");
            } else {
                out += p;
            }
        }
        template = out;
    }
    Ok(Uploader {
        enabled: true,
        name: if get("Name").is_empty() { "Imported uploader".into() } else { get("Name") },
        request_url: url,
        file_form_name: if get("FileFormName").is_empty() { "file".into() } else { get("FileFormName") },
        headers: pairs("Headers"),
        arguments: pairs("Arguments"),
        url_template: if template.is_empty() { "{response}".into() } else { template },
    })
}

pub fn upload_file(u: &Uploader, path: &Path) -> Result<String, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let mime = match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("mp4") => "video/mp4",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    };
    let boundary = format!("----sharecrab{:016x}", crate::naming::random_u64());
    let mut body: Vec<u8> = Vec::with_capacity(data.len() + 512);
    for (k, v) in &u.arguments {
        if k.is_empty() {
            continue;
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let field = if u.file_form_name.trim().is_empty() { "file" } else { u.file_form_name.trim() };
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let mut req = ureq::post(u.request_url.trim())
        .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .header("User-Agent", "Sharecrab");
    for (k, v) in &u.headers {
        if !k.is_empty() {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    let mut resp = req.send(crate::cloud::body(body)).map_err(|e| if STOPS.load(std::sync::atomic::Ordering::SeqCst) > 0 && e.to_string().contains("stopped") { "stopped".to_string() } else { e.to_string() })?;
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let url = extract_url(&u.url_template, &text);
    if url.trim().is_empty() {
        Err("the server answered, but no link was found in its answer".into())
    } else {
        Ok(url.trim().to_string())
    }
}

/// Fill `{json:a.b.0.c}` and `{response}` in the template from the server's answer.
pub fn extract_url(template: &str, response: &str) -> String {
    let template = if template.trim().is_empty() { "{response}" } else { template };
    let json: Option<serde_json::Value> = serde_json::from_str(response).ok();
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out += &rest[..start];
        let Some(end) = rest[start..].find('}') else {
            out += &rest[start..];
            rest = "";
            break;
        };
        let token = &rest[start + 1..start + end];
        if token == "response" {
            out += response.trim();
        } else if let Some(path) = token.strip_prefix("json:") {
            if let Some(v) = json.as_ref().and_then(|j| json_path(j, path)) {
                out += &v;
            }
        } else {
            out += &rest[start..start + end + 1];
        }
        rest = &rest[start + end + 1..];
    }
    out += rest;
    out
}

fn json_path(v: &serde_json::Value, path: &str) -> Option<String> {
    let mut cur = v;
    for part in path.trim_start_matches("$.").split(['.', '[', ']']).filter(|p| !p.is_empty()) {
        cur = match part.parse::<usize>() {
            Ok(i) if cur.is_array() => cur.get(i)?,
            _ => cur.get(part)?,
        };
    }
    Some(match cur {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_links() {
        let r = r#"{"data":{"link":"https://x.test/a.png"},"files":[{"url":"u1"}]}"#;
        assert_eq!(super::extract_url("{json:data.link}", r), "https://x.test/a.png");
        assert_eq!(super::extract_url("{json:files[0].url}", r), "u1");
        assert_eq!(super::extract_url("", " plain "), "plain");
    }

    #[test]
    fn sxcu_import() {
        let f = r#"{"Name":"Mine","RequestMethod":"POST","RequestURL":"https://x.test/up","Body":"MultipartFormData",
            "FileFormName":"img","Headers":{"Key":"abc"},"Arguments":{"a":"1"},"URL":"{json:data.url}"}"#;
        let u = super::import_sxcu(f).unwrap();
        assert_eq!(u.request_url, "https://x.test/up");
        assert_eq!(u.file_form_name, "img");
        assert_eq!(u.headers, vec![("Key".to_string(), "abc".to_string())]);
        assert_eq!(u.url_template, "{json:data.url}");
        let old = r#"{"RequestURL":"https://x.test","URL":"$json:link$"}"#;
        assert_eq!(super::import_sxcu(old).unwrap().url_template, "{json:link}");
    }

    #[test]
    fn services() {
        let mut s = crate::settings::Settings::default();
        assert!(super::effective(&s).unwrap().request_url.contains("catbox.moe"));
        s.service = crate::settings::Service::Imgur;
        assert!(super::effective(&s).is_err());
        s.imgur_client_id = "abc".into();
        assert_eq!(super::effective(&s).unwrap().headers[0].1, "Client-ID abc");
    }
}
