//! Custom uploader: sends a file as a multipart form and reads the link from the answer.
//! Uploads that can be deleted give a delete key too: "imgur:", "imgur-web:", "catbox:",
//! "dropbox:", "onedrive:" or "gdrive:" with the host's own id, or "page:" with the address of the
//! host's delete page.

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

/// The Client ID of Imgur's own website. Imgur gave it to its site, not to Sharecrab, and can
/// block it: it's used only when `imgur_unofficial` is on and there's no Client ID of one's own.
const IMGUR_WEB_ID: &str = "d70305e7c3ac5c6";
const IMGUR: &str = "https://api.imgur.com/3";
const CATBOX: &str = "https://catbox.moe/user/api.php";

/// A finished upload.
pub struct Sent {
    pub link: String,
    /// What deletes it again (`remove`); None: this upload can't be deleted.
    pub key: Option<String>,
    /// Something to tell about it: it went to another host.
    pub note: Option<String>,
}

/// Why an upload failed, with the server's status when it answered with one.
#[derive(Debug)]
struct Failure {
    status: Option<u16>,
    why: String,
}

impl From<String> for Failure {
    fn from(why: String) -> Failure {
        Failure { status: None, why }
    }
}

/// Upload a file to the chosen destination.
pub fn send(s: &Settings, path: &Path) -> Result<Sent, String> {
    if crate::cloud::kind(s.service).is_some() {
        let (link, key) = crate::cloud::upload(s, s.service, path)?;
        return Ok(Sent { link, key: Some(key), note: None });
    }
    let form = |service: Service| -> Result<Sent, Failure> {
        let s = Settings { service, ..s.clone() };
        let u = effective(&s)?;
        let text = post_file(&u, path)?;
        let link = link_in(&u, &text)?;
        Ok(Sent { key: delete_key(&s, &u, &link, &text), link, note: None })
    };
    or_catbox(s, form(s.service), || form(Service::Catbox))
}

/// Does this upload use the Client ID of Imgur's website?
fn imgur_web(s: &Settings) -> bool {
    s.service == Service::Imgur && s.imgur_unofficial && s.imgur_client_id.trim().is_empty()
}

/// When Imgur refuses its website's Client ID, the file goes to Catbox. No other failure does that.
fn or_catbox(s: &Settings, sent: Result<Sent, Failure>, catbox: impl FnOnce() -> Result<Sent, Failure>) -> Result<Sent, String> {
    match sent {
        Err(Failure { status: Some(status @ (401 | 403 | 429)), .. }) if imgur_web(s) => {
            let refused = format!("Imgur refused the upload ({status})");
            match catbox() {
                Ok(sent) => Ok(Sent { note: Some(format!("{refused}, so the file went to Catbox.")), ..sent }),
                Err(e) => Err(format!("{refused}, and Catbox didn't take it: {}", e.why)),
            }
        }
        other => other.map_err(|e| e.why),
    }
}

/// What deletes this upload again, from the server's answer.
fn delete_key(s: &Settings, u: &Uploader, link: &str, answer: &str) -> Option<String> {
    let read = |template: &str| fill(template, answer).filter(|v| !v.is_empty() && v != "null");
    match s.service {
        Service::Imgur => read("{json:data.deletehash}").map(|h| format!("{}:{h}", if imgur_web(s) { "imgur-web" } else { "imgur" })),
        Service::Catbox if !s.catbox_userhash.trim().is_empty() => link.rsplit('/').next().filter(|f| !f.is_empty()).map(|f| format!("catbox:{f}")),
        Service::Vgyme | Service::Custom if !u.delete_template.trim().is_empty() => {
            read(u.delete_template.trim()).filter(|l| l.starts_with("http://") || l.starts_with("https://")).map(|l| format!("page:{l}"))
        }
        _ => None,
    }
}

/// Why an upload without a delete key can't be deleted, from its link.
pub fn why_kept(link: &str) -> &'static str {
    match link.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("") {
        "files.catbox.moe" => "Catbox only deletes uploads made with a userhash (Destination settings)",
        "litter.catbox.moe" => "Litterbox can't delete; the file goes away by itself",
        h if h == "uguu.se" || h.ends_with(".uguu.se") => "Uguu can't delete; the file goes away by itself",
        _ => "There's no delete key for this upload",
    }
}

/// The delete page an upload's key opens, for hosts that delete only there.
pub fn delete_page(key: &str) -> Option<&str> {
    key.strip_prefix("page:")
}

/// Delete an upload. Ok only when the host says it's gone.
pub fn remove(s: &Settings, key: &str) -> Result<(), String> {
    remove_at(s, key, IMGUR, CATBOX)
}

fn remove_at(s: &Settings, key: &str, imgur: &str, catbox: &str) -> Result<(), String> {
    let (host, id) = key.split_once(':').unwrap_or_default();
    let own = s.imgur_client_id.trim();
    let client = match host {
        "imgur-web" => IMGUR_WEB_ID,
        "imgur" if own.is_empty() => return Err("Imgur needs the Client ID it was uploaded with: paste it in Destination settings.".into()),
        "imgur" => own,
        "catbox" => {
            let hash = s.catbox_userhash.trim();
            if hash.is_empty() {
                return Err("Catbox needs the userhash it was uploaded with: paste it in Destination settings.".into());
            }
            let (status, text) = crate::cloud::answer(crate::cloud::post(catbox).send_form([("reqtype", "deletefiles"), ("userhash", hash), ("files", id)]))?;
            if (200..300).contains(&status) && text.to_ascii_lowercase().contains("successfully deleted") {
                return Ok(());
            }
            return Err(format!("Catbox answered {status} {}", text.trim().replace(hash, "\u{2026}").chars().take(200).collect::<String>()));
        }
        _ => return crate::cloud::remove(s, host, id),
    };
    let request = crate::cloud::agent().delete(format!("{imgur}/image/{id}")).config().http_status_as_error(false).build().header("User-Agent", "Sharecrab");
    let (status, text) = crate::cloud::answer(request.header("Authorization", &format!("Client-ID {client}")).call())?;
    if (200..300).contains(&status) && fill("{json:success}", &text).as_deref() == Some("true") {
        return Ok(());
    }
    // Not Imgur's whole answer: it repeats the delete key.
    Err(match status {
        404 => "Imgur didn't find it; it may be deleted already".into(),
        _ => format!("Imgur answered {status}"),
    })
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
            name: "Catbox".into(),
            request_url: CATBOX.into(),
            file_form_name: "fileToUpload".into(),
            headers: vec![],
            arguments: {
                let mut a = vec![kv("reqtype", "fileupload")];
                if !s.catbox_userhash.trim().is_empty() {
                    a.push(kv("userhash", s.catbox_userhash.trim()));
                }
                a
            },
            url_template: "{response}".into(),
            ..Default::default()
        },
        Service::Litterbox => {
            let time = ["1h", "12h", "24h", "72h"].iter().find(|t| **t == s.litterbox_time).copied().unwrap_or("24h");
            Uploader {
                name: "Litterbox".into(),
                request_url: "https://litterbox.catbox.moe/resources/internals/api.php".into(),
                file_form_name: "fileToUpload".into(),
                headers: vec![],
                arguments: vec![kv("reqtype", "fileupload"), kv("time", time)],
                url_template: "{response}".into(),
                ..Default::default()
            }
        }
        Service::Imgur => {
            let id = if imgur_web(s) { IMGUR_WEB_ID } else { s.imgur_client_id.trim() };
            if id.is_empty() {
                return Err("Imgur needs a Client ID, and gives out no new ones: paste one you have in Destination settings, or switch on the unofficial way there.".into());
            }
            // Same address and answer field the original uses (UploadersLib: api.imgur.com/3/upload, data.link).
            Uploader {
                name: "Imgur".into(),
                request_url: format!("{IMGUR}/upload"),
                file_form_name: "image".into(),
                headers: vec![kv("Authorization", &format!("Client-ID {id}"))],
                arguments: vec![],
                url_template: "{json:data.link}".into(),
                ..Default::default()
            }
        }
        // The original's Uguu address returns the link as plain text.
        Service::Uguu => Uploader {
            name: "Uguu".into(),
            request_url: "https://uguu.se/upload.php?output=text".into(),
            file_form_name: "files[]".into(),
            headers: vec![],
            arguments: vec![],
            url_template: "{response}".into(),
            ..Default::default()
        },
        Service::Dropbox | Service::OneDrive | Service::GoogleDrive => {
            return Err("this destination uploads through its own sign-in, not a form".into());
        }
        Service::Vgyme => Uploader {
            name: "vgy.me".into(),
            request_url: "https://vgy.me/upload".into(),
            file_form_name: "file".into(),
            headers: vec![],
            // With a vgy.me user key the picture goes into that account.
            arguments: if s.vgyme_user_key.trim().is_empty() { vec![] } else { vec![kv("userkey", s.vgyme_user_key.trim())] },
            url_template: "{json:image}".into(),
            delete_template: "{json:delete}".into(),
        },
    };
    Ok(u)
}

/// The custom uploader in a file that somebody made.
pub fn uploader_file(path: &Path) -> Result<Uploader, String> {
    let bytes = std::fs::File::open(path).and_then(|f| crate::tasks::read_at_most(f, 1 << 20)).map_err(|e| e.to_string())?;
    import_sxcu(&String::from_utf8(bytes).map_err(|e| e.to_string())?)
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
    // (Older files call it RequestType.)
    let method = Some(get("RequestMethod")).filter(|m| !m.is_empty()).unwrap_or_else(|| get("RequestType"));
    if !method.is_empty() && !method.eq_ignore_ascii_case("post") {
        return Err(format!("this uploader sends with {method}; only POST is supported"));
    }
    let pairs = |k: &str| -> Vec<(String, String)> {
        v.get(k)
            .and_then(|o| o.as_object())
            .map(|o| o.iter().map(|(a, b)| (a.clone(), b.as_str().map(String::from).unwrap_or_else(|| b.to_string()))).collect())
            .unwrap_or_default()
    };
    // Older files write $json:a.b$ instead of {json:a.b}.
    let template = |k: &str| {
        let template = get(k);
        if !template.contains("$json:") {
            return template;
        }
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
        out
    };
    let link = template("URL");
    // Taken along as it is, each of these would give uploads that fail, or a wrong link.
    if !pairs("Parameters").is_empty() {
        return Err("this uploader has \"Parameters\", which aren't supported".into());
    }
    let sent = pairs("Headers").into_iter().chain(pairs("Arguments")).map(|(_, v)| (v, false));
    for (text, answer) in sent.chain([(url.clone(), false), (link.clone(), true)]) {
        if let Some(what) = foreign(&text, answer) {
            return Err(format!("this uploader uses {{{what}}}, which isn't supported"));
        }
    }
    Ok(Uploader {
        name: if get("Name").is_empty() { "Imported uploader".into() } else { get("Name") },
        request_url: url,
        file_form_name: if get("FileFormName").is_empty() { "file".into() } else { get("FileFormName") },
        headers: pairs("Headers"),
        arguments: pairs("Arguments"),
        url_template: if link.is_empty() { "{response}".into() } else { link },
        delete_template: template("DeletionURL"),
    })
}

/// What ShareX would fill in here and Sharecrab doesn't: `{filename}`, `{regex:1}` and the like.
/// Older files write `$filename$`. `answer`: made from the server's answer, where `{json:…}` and `{response}` are known.
fn foreign(text: &str, answer: bool) -> Option<&str> {
    const SHAREX: [&str; 12] = ["response", "responseurl", "header", "json", "xml", "regex", "filename", "input", "random", "select", "prompt", "base64"];
    let older = text.split('$').skip(1).step_by(2);
    text.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|(token, _)| token).chain(older).find(|token| {
        let word = token.split(':').next().unwrap_or("");
        SHAREX.contains(&word) && !(answer && (*token == "response" || word == "json"))
    })
}

/// Send the file; the server's answer.
fn post_file(u: &Uploader, path: &Path) -> Result<String, Failure> {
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
        Some("heic" | "heif") => "image/heic",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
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

    let mut req = crate::cloud::agent().post(u.request_url.trim())
        .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .header("User-Agent", "Sharecrab");
    for (k, v) in &u.headers {
        if !k.is_empty() {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    let mut resp = crate::cloud::send(req, body).map_err(|e| Failure {
        status: if let ureq::Error::StatusCode(c) = &e { Some(*c) } else { None },
        why: if STOPS.load(std::sync::atomic::Ordering::SeqCst) > 0 && e.to_string().contains("stopped") { "stopped".into() } else { e.to_string() },
    })?;
    // The answer can be a page elsewhere: the keys go there only when it's the same server.
    if resp.status().is_redirection() {
        let same = |to: &url::Url| url::Url::parse(u.request_url.trim()).is_ok_and(|from| from.origin() == to.origin());
        // (307 and 308 want the whole file again.)
        let to = crate::cloud::leads_to(&resp, u.request_url.trim()).ok().flatten().filter(|_| matches!(resp.status().as_u16(), 301..=303));
        let to = to.ok_or_else(|| Failure { status: Some(resp.status().as_u16()), why: "the server sends uploads on to another address".into() })?;
        let headers: Vec<_> = u.headers.iter().filter(|(k, _)| same(&to) && !k.is_empty()).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        resp = crate::cloud::get(crate::cloud::agent(), to.as_str(), &headers).map_err(|e| e.to_string())?;
    }
    Ok(resp.body_mut().read_to_string().map_err(|e| e.to_string())?)
}

fn link_in(u: &Uploader, answer: &str) -> Result<String, String> {
    let template = if u.url_template.trim().is_empty() { "{response}" } else { &u.url_template };
    fill(template, answer).filter(|l| is_link(l)).ok_or_else(|| "the server answered, but no link was found in its answer".into())
}

pub fn is_link(text: &str) -> bool {
    text.split_once("://").is_some_and(|(kind, rest)| matches!(kind, "http" | "https") && !rest.is_empty()) && !text.contains(char::is_whitespace)
}

/// The template with the answer's values, or None when the answer doesn't have all it asks for.
fn fill(template: &str, response: &str) -> Option<String> {
    let (text, whole) = filled(template, response);
    whole.then(|| text.trim().to_string())
}

/// Fill `{json:a.b.0.c}` and `{response}` in the template from the server's answer, and whether
/// all of it was there.
fn filled(template: &str, response: &str) -> (String, bool) {
    let mut whole = true;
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
            match json.as_ref().and_then(|j| json_path(j, path)) {
                Some(v) => out += &v,
                None => whole = false,
            }
        } else {
            whole = false;
            out += &rest[start..start + end + 1];
        }
        rest = &rest[start + end + 1..];
    }
    out += rest;
    (out, whole)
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
pub mod tests {
    use super::*;

    #[test]
    fn json_links() {
        let r = r#"{"data":{"link":"https://x.test/a.png"},"files":[{"url":"u1"}]}"#;
        assert_eq!(fill("{json:data.link}", r).unwrap(), "https://x.test/a.png");
        assert_eq!(fill("{json:files[0].url}", r).unwrap(), "u1");
        let link = |template: &str, answer| link_in(&Uploader { url_template: template.into(), ..Default::default() }, answer).ok();
        assert_eq!(link("", " https://x.test/a.png\n").unwrap(), "https://x.test/a.png");
        // "Delete the file after uploading" trusts this: only a whole link is one.
        for (template, answer) in [("", "<html>Log in</html>"), ("", "https://x.test/a b"), ("", ""), ("https://x.test/{json:id}", r), ("{json:files[0].url}", r), ("{regex:1}", r)] {
            assert_eq!(link(template, answer), None, "{template} {answer}");
        }
    }

    /// Text with a JSON text in it, and so on for many layers, is an error or a value: it once ended the program.
    #[test]
    fn many_layers_of_json_are_read_or_refused() {
        let mut text = String::from("1");
        for _ in 0..400 {
            let all = format!("{}{text}{}", "[".repeat(120), "]".repeat(120)).replace('\\', "\\u005c").replace('"', "\\u0022");
            text = format!(r#"{{"$serde_json::private::RawValue":"{all}"}}"#);
        }
        assert!(import_sxcu(&text).is_err());
        assert_eq!(fill("{json:url}", &text), None);
    }

    #[test]
    fn an_upload_key_goes_to_no_other_server() {
        use crate::cloud::tests::{answers, DONE};
        let file = std::env::temp_dir().join(format!("sharecrab-moved-{:x}.txt", crate::naming::random_u64()));
        std::fs::write(&file, "x").unwrap();
        let (other, asked_other) = answers(vec![DONE.into()]);
        let (at, asked) = answers(vec![format!("HTTP/1.1 302 X\r\nLocation: {other}/done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")]);
        let u = Uploader { request_url: at, headers: vec![("Key".into(), "abc".into())], ..Default::default() };
        assert_eq!(post_file(&u, &file).unwrap(), "ok");
        assert!(asked.join().unwrap()[0].contains("key: abc"));
        let asked = asked_other.join().unwrap();
        assert!(asked[0].starts_with("get /done ") && !asked[0].contains("abc"), "{asked:?}");
        for status in [301, 303, 307, 308] {
            let (at, asked) = answers([format!("HTTP/1.1 {status} X\r\nLocation: done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"), DONE.into()].into_iter().take(if status < 304 { 2 } else { 1 }).collect());
            let sent = post_file(&Uploader { request_url: at, ..u.clone() }, &file);
            assert_eq!(sent.map_err(|e| e.status), if status < 304 { Ok("ok".into()) } else { Err(Some(status)) });
            assert_eq!(asked.join().unwrap().get(1).map(|a| a.starts_with("get /done ") && a.contains("key: abc")), (status < 304).then_some(true));
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_far_too_big_uploader_file_is_refused() {
        let file = std::env::temp_dir().join(format!("sharecrab-uploader-{}.sxcu", crate::naming::random_u64()));
        let with = |spaces: usize| {
            std::fs::write(&file, format!(r#"{{"RequestURL":"https://x.test/up"}}{}"#, " ".repeat(spaces))).unwrap();
            uploader_file(&file)
        };
        assert_eq!(with(1000).unwrap().request_url, "https://x.test/up");
        assert_eq!(with(1 << 20).unwrap_err(), "it's bigger than 1 MB");
        std::fs::remove_file(&file).unwrap();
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
        assert_eq!(u.delete_template, "");
        let old = r#"{"RequestURL":"https://x.test","URL":"$json:link$","DeletionURL":"https://x.test/del/$json:id$"}"#;
        let u = super::import_sxcu(old).unwrap();
        assert_eq!((u.url_template.as_str(), u.delete_template.as_str()), ("{json:link}", "https://x.test/del/{json:id}"));
        // What can't be done is said, not left out. (JSON in an argument is only text.)
        for part in [r#""RequestMethod":"PUT""#, r#""Parameters":{"a":"1"}"#, r#""Arguments":{"n":"{filename}"}"#, r#""Arguments":{"n":"$filename$"}"#, r#""RequestType":"GET""#, r#""URL":"{regex:1}""#] {
            assert!(super::import_sxcu(&format!(r#"{{"RequestURL":"https://x.test",{part}}}"#)).is_err(), "{part}");
        }
        assert!(super::import_sxcu(r#"{"RequestURL":"https://x.test","Arguments":{"o":"{\"a\":1}"}}"#).is_ok());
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

    /// A server on this computer that answers one request, and gives back what it was asked.
    pub fn serve(status: u16, text: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(std::time::Duration::from_millis(400))).unwrap();
            let (mut got, mut buf) = (Vec::new(), [0u8; 65536]);
            while let Ok(n @ 1..) = c.read(&mut buf) {
                got.extend_from_slice(&buf[..n]);
            }
            write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        (at, asked)
    }

    /// The request said its length, and that much came.
    pub fn whole(asked: &str) {
        let (head, body) = asked.split_once("\r\n\r\n").unwrap();
        let head = head.to_ascii_lowercase();
        assert!(head.contains(&format!("content-length: {}", body.len())) && !head.contains("transfer-encoding"), "{head}");
    }

    /// The form of one's own server, with all that goes into it.
    #[test]
    fn a_form_is_sent_with_its_length() {
        let file = std::env::temp_dir().join(format!("sharecrab-form-{:x}.txt", crate::naming::random_u64()));
        std::fs::write(&file, vec![b'x'; 200_000]).unwrap();
        let (at, asked) = serve(200, "https://x.test/a");
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let u = Uploader { request_url: at, headers: vec![pair("Key", "abc")], arguments: vec![pair("album", "9")], ..Default::default() };
        assert_eq!(post_file(&u, &file).unwrap(), "https://x.test/a");
        let asked = asked.join().unwrap();
        whole(&asked);
        assert!(asked.to_ascii_lowercase().contains("key: abc") && asked.contains("name=\"album\"\r\n\r\n9\r\n") && asked.contains(&"x".repeat(200_000)));
        std::fs::remove_file(file).unwrap();
    }

    fn unofficial() -> Settings {
        Settings { service: Service::Imgur, imgur_unofficial: true, ..Default::default() }
    }

    #[test]
    fn imgur_website_id_only_when_chosen() {
        let mut s = unofficial();
        assert!(effective(&s).unwrap().headers[0].1.contains(IMGUR_WEB_ID));
        s.imgur_client_id = "abc".into();
        assert_eq!(effective(&s).unwrap().headers[0].1, "Client-ID abc", "one's own ID goes first");
        let d = Settings::default();
        assert!(!d.imgur_unofficial && d.service == Service::Catbox);
    }

    #[test]
    fn only_a_refused_website_id_goes_to_catbox() {
        let file = std::env::temp_dir().join(format!("sharecrab-upload-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let own = Settings { imgur_client_id: "abc".into(), ..unofficial() };
        let catbox = Settings { service: Service::Catbox, ..unofficial() };
        for (s, status, moves) in [(unofficial(), 401, true), (unofficial(), 403, true), (unofficial(), 429, true), (unofficial(), 400, false), (unofficial(), 500, false), (own, 429, false), (catbox, 403, false)] {
            let (at, asked) = serve(status, "no");
            let failed = post_file(&Uploader { request_url: at, ..Default::default() }, &file).unwrap_err();
            asked.join().unwrap();
            assert_eq!(failed.status, Some(status));
            let r = or_catbox(&s, Err(failed), || Ok(Sent { link: "c".into(), key: None, note: None }));
            assert_eq!(r.is_ok(), moves, "{:?} {status}", s.service);
            if let Ok(sent) = r {
                assert!(sent.link == "c" && sent.note.unwrap().contains("Catbox"));
            }
        }
        // No answer at all isn't a refusal.
        let r = or_catbox(&unofficial(), Err("no network".to_string().into()), || unreachable!());
        assert_eq!(r.err().unwrap(), "no network");
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn delete_keys() {
        let key = |s: &Settings, link: &str, answer: &str| delete_key(s, &effective(s).unwrap(), link, answer);
        let imgur = r#"{"data":{"link":"https://i.imgur.com/a.png","deletehash":"h1"},"success":true}"#;
        assert_eq!(key(&unofficial(), "", imgur).unwrap(), "imgur-web:h1");
        assert_eq!(key(&Settings { imgur_client_id: "abc".into(), ..unofficial() }, "", imgur).unwrap(), "imgur:h1");
        let mut s = Settings::default();
        let link = "https://files.catbox.moe/ab12.png";
        assert_eq!(key(&s, link, link), None, "an upload without an account can't be deleted");
        s.catbox_userhash = " me ".into();
        assert_eq!(key(&s, link, link).unwrap(), "catbox:ab12.png");
        assert!(effective(&s).unwrap().arguments.contains(&("userhash".into(), "me".into())));
        s.service = Service::Vgyme;
        assert_eq!(key(&s, "", r#"{"image":"i","delete":"https://vgy.me/delete/x"}"#).unwrap(), "page:https://vgy.me/delete/x");
        s.service = Service::Custom;
        s.uploader = Uploader { request_url: "https://x.test".into(), delete_template: "https://x.test/del/{json:id}".into(), ..Default::default() };
        assert_eq!(key(&s, "", r#"{"id":7}"#).unwrap(), "page:https://x.test/del/7");
        assert_eq!(key(&s, "", "{}"), None, "half an address isn't one");
        s.uploader.delete_template = "{response}".into();
        assert_eq!(key(&s, "", "file:///c:/x"), None, "only web pages");
    }

    #[test]
    fn deleting() {
        let mut s = unofficial();
        let (at, asked) = serve(200, r#"{"data":true,"success":true,"status":200}"#);
        remove_at(&s, "imgur-web:h1", &at, "").unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("DELETE /image/h1 ") && asked.contains(IMGUR_WEB_ID), "{asked}");
        for (status, text) in [(404, ""), (403, r#"{"data":{"request":"/3/image/h1"}}"#), (200, r#"{"success":false}"#), (200, "<html>")] {
            let (at, asked) = serve(status, text);
            let e = remove_at(&s, "imgur-web:h1", &at, "").unwrap_err();
            assert!(!e.contains("h1"), "the key stays out of messages: {e}");
            asked.join().unwrap();
        }
        assert!(remove_at(&s, "imgur:h1", "", "").is_err(), "one's own ID is gone");
        assert!(remove_at(&s, "catbox:a.png", "", "").is_err(), "no userhash");
        s.catbox_userhash = "hash9".into();
        let (at, asked) = serve(200, "Files successfully deleted.");
        remove_at(&s, "catbox:a.png", "", &at).unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.ends_with("reqtype=deletefiles&userhash=hash9&files=a.png"), "{asked}");
        let (at, asked) = serve(200, "No such file for hash9");
        assert!(!remove_at(&s, "catbox:a.png", "", &at).unwrap_err().contains("hash9"));
        asked.join().unwrap();
        assert!(remove_at(&s, "nonsense", "", "").is_err());
    }
}
