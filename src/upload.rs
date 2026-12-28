//! Custom uploader: sends a file as a multipart form and reads the link from the answer.
//! Uploads that can be deleted give a delete key too: a word of their host's row (hosts.rs) and
//! the host's own id ("imgur:…"), or "page:" with the address of the host's delete page.

use crate::hosts::{imgur_web, Sends, Service};
use crate::outgoing::Outgoing;
use crate::settings::{Settings, Uploader};
use std::io::{Cursor, Read};
use std::path::Path;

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
pub fn send(s: &Settings, file: &Outgoing) -> Result<Sent, String> {
    or_catbox(s, send_to(s.service, s, file), || send_to(Service::Catbox, s, file))
}

fn send_to(service: Service, s: &Settings, file: &Outgoing) -> Result<Sent, Failure> {
    let form = match service.info().sends {
        Sends::Account(a) => {
            let (link, key) = crate::cloud::upload(s, service, &a, file)?;
            return Ok(Sent { link, key: Some(key), note: None });
        }
        Sends::Form(form) => form,
    };
    let u = (form.uploader)(s)?;
    let text = post_file(&u, file)?;
    let link = link_in(&u, &text)?;
    Ok(Sent { key: (form.key)(s, &u, &link, &text), link, note: None })
}

/// Can this destination be used, or what is still to be set up? (A sign-in shows only when it uploads.)
pub fn ready(service: Service, s: &Settings) -> Result<(), String> {
    match service.info().sends {
        Sends::Form(form) => (form.uploader)(s).map(|_| ()),
        Sends::Account(_) => Ok(()),
    }
}

/// When Imgur refuses its website's Client ID, the file goes to Catbox. No other failure does that.
fn or_catbox(s: &Settings, sent: Result<Sent, Failure>, catbox: impl FnOnce() -> Result<Sent, Failure>) -> Result<Sent, String> {
    match sent {
        Err(Failure { status: Some(status @ (401 | 403 | 429)), .. }) if s.service == Service::Imgur && imgur_web(s) => {
            let refused = format!("Imgur refused the upload ({status})");
            match catbox() {
                Ok(sent) => Ok(Sent { note: Some(format!("{refused}, so the file went to Catbox.")), ..sent }),
                Err(e) => Err(format!("{refused}, and Catbox didn't take it: {}", e.why)),
            }
        }
        other => other.map_err(|e| e.why),
    }
}

/// A value from the server's answer, when it has one.
pub fn read(template: &str, answer: &str) -> Option<String> {
    fill(template, answer).filter(|v| !v.is_empty() && v != "null")
}

/// The key of an upload that is deleted on its host's own page.
pub fn by_page(u: &Uploader, answer: &str) -> Option<String> {
    read(u.delete_template.trim(), answer).filter(|l| l.starts_with("http://") || l.starts_with("https://")).map(|l| format!("page:{l}"))
}

/// Why an upload without a delete key can't be deleted, from its link.
pub fn why_kept(link: &str) -> &'static str {
    let server = link.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("");
    let why = Service::ALL.into_iter().find_map(|v| match v.info().sends {
        Sends::Form(form) => form.kept.filter(|(own, _)| server.strip_suffix(own).is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))).map(|(_, why)| why),
        Sends::Account(_) => None,
    });
    why.unwrap_or("There's no delete key for this upload")
}

/// The delete page an upload's key opens, for hosts that delete only there.
pub fn delete_page(key: &str) -> Option<&str> {
    key.strip_prefix("page:")
}

/// Delete an upload. Ok only when the host says it's gone.
pub fn remove(s: &Settings, key: &str) -> Result<(), String> {
    let (host, id) = key.split_once(':').unwrap_or_default();
    let done = Service::ALL.into_iter().find_map(|v| match v.info().sends {
        Sends::Form(form) => form.deletes.iter().find(|(word, _)| *word == host).map(|(_, delete)| delete(s, id)),
        Sends::Account(a) => (a.key == host).then(|| crate::cloud::remove(s, v, &a, id)),
    });
    done.unwrap_or_else(|| Err("This upload's delete key isn't one Sharecrab knows.".into()))
}

/// The custom uploader in a file that somebody made.
pub fn uploader_file(path: &Path) -> Result<Uploader, String> {
    let bytes = std::fs::File::open(path).and_then(|f| crate::savefile::read_at_most(f, 1 << 20)).map_err(|e| e.to_string())?;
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
fn post_file(u: &Uploader, file: &Outgoing) -> Result<String, Failure> {
    let name = &file.name;
    let mime = match Path::new(name).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("avif") => "image/avif",
        Some("jxl") => "image/jxl",
        Some("heic" | "heif") => "image/heic",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("txt") => "text/plain",
        _ => "application/octet-stream",
    };
    // (As browsers write it: a quotation mark would end the name.)
    let quoted = |name: &str| name.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
    let name = quoted(name);
    let boundary = format!("----sharecrab{:016x}", crate::naming::random_u64());
    let mut head: Vec<u8> = Vec::new();
    for (k, v) in &u.arguments {
        if k.is_empty() {
            continue;
        }
        let k = quoted(k);
        head.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let field = if u.file_form_name.trim().is_empty() { "file" } else { u.file_form_name.trim() };
    let field = quoted(field);
    head.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    let tail = format!("\r\n--{boundary}--\r\n").into_bytes();
    let long = head.len() as u64 + file.long + tail.len() as u64;
    let body = Cursor::new(head).chain(file.all()?).chain(Cursor::new(tail));

    let mut req = crate::cloud::agent().post(u.request_url.trim())
        .header("Content-Type", &format!("multipart/form-data; boundary={boundary}"));
    if !u.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
        req = req.header("User-Agent", "Sharecrab");
    }
    for (k, v) in &u.headers {
        // (The form's own type names its boundary.)
        if !k.is_empty() && !k.eq_ignore_ascii_case("content-type") {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    let mut resp = crate::cloud::send(req, long, body).map_err(|e| {
        let status = if let ureq::Error::StatusCode(c) = &e { Some(*c) } else { None };
        // (Too large, or of a kind that the host doesn't take.)
        if let Some(c @ (413 | 415)) = status {
            file.way.breaks(format!("the server answered {c}"));
        }
        Failure { status, why: file.way.over().unwrap_or_else(|| crate::cloud::why(e)) }
    })?;
    let has_it = |why: String| Failure { status: None, why: format!("the server may have the file, but its page with the link can't be read ({why}). Look there before you upload it again") };
    // The answer can be a page elsewhere: the keys go there only when it's the same server.
    if resp.status().is_redirection() {
        let same = |to: &url::Url| url::Url::parse(u.request_url.trim()).is_ok_and(|from| from.origin() == to.origin());
        let status = resp.status().as_u16();
        // (307 and 308 want the whole file again.)
        let to = if matches!(status, 301..=303) {
            let leads = crate::cloud::leads_to(&resp, u.request_url.trim()).ok().flatten();
            leads.ok_or("the server may have the file, but it gives its link at an address that isn't safe to ask. Look there before you upload it again")
        } else {
            Err("the server sends uploads on to another address")
        };
        let to = to.map_err(|why| Failure { status: Some(status), why: why.into() })?;
        let headers: Vec<_> = u.headers.iter().filter(|(k, _)| same(&to) && !k.is_empty()).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        resp = crate::cloud::get(crate::cloud::agent(), to.as_str(), &headers).map_err(|e| has_it(crate::cloud::why(e)))?;
    }
    resp.body_mut().read_to_string().map_err(|e| has_it(crate::cloud::why(e)))
}

fn link_in(u: &Uploader, answer: &str) -> Result<String, String> {
    let template = if u.url_template.trim().is_empty() { "{response}" } else { &u.url_template };
    // (The name of the file can have spaces in it. Plain text with spaces can be a message.)
    let link = fill(template, answer).map(|l| if template.contains("{json:") { l.replace(' ', "%20") } else { l });
    link.filter(|l| is_link(l)).ok_or_else(|| "the server answered, but no link was found in its answer".into())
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
    use crate::hosts::{Form, IMGUR_WEB_ID};
    use crate::outgoing::Way;

    fn form(s: &Settings) -> Form {
        match s.service.info().sends {
            Sends::Form(form) => form,
            Sends::Account(_) => panic!("no form"),
        }
    }

    fn effective(s: &Settings) -> Result<Uploader, String> {
        (form(s).uploader)(s)
    }

    #[test]
    fn json_links() {
        let r = r#"{"data":{"link":"https://x.test/a.png"},"files":[{"url":"u1"}]}"#;
        assert_eq!(fill("{json:data.link}", r).unwrap(), "https://x.test/a.png");
        assert_eq!(fill("{json:files[0].url}", r).unwrap(), "u1");
        let link = |template: &str, answer| link_in(&Uploader { url_template: template.into(), ..Default::default() }, answer).ok();
        assert_eq!(link("", " https://x.test/a.png\n").unwrap(), "https://x.test/a.png");
        assert_eq!(link("{json:url}", r#"{"url":"https://x.test/my file.png"}"#).unwrap(), "https://x.test/my%20file.png");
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
        assert_eq!(post_file(&u, &Outgoing::open(&file, &Way::new()).unwrap()).unwrap(), "ok");
        assert!(asked.join().unwrap()[0].contains("key: abc"));
        let asked = asked_other.join().unwrap();
        assert!(asked[0].starts_with("get /done ") && !asked[0].contains("abc"), "{asked:?}");
        for status in [301, 303, 307, 308] {
            let (at, asked) = answers([format!("HTTP/1.1 {status} X\r\nLocation: done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"), DONE.into()].into_iter().take(if status < 304 { 2 } else { 1 }).collect());
            let sent = post_file(&Uploader { request_url: at, ..u.clone() }, &Outgoing::open(&file, &Way::new()).unwrap());
            assert_eq!(sent.map_err(|e| e.status), if status < 304 { Ok("ok".into()) } else { Err(Some(status)) });
            assert_eq!(asked.join().unwrap().get(1).map(|a| a.starts_with("get /done ") && a.contains("key: abc")), (status < 304).then_some(true));
        }
        // The file is there, but the way to its link can't be taken.
        let (at, asked) = answers(vec!["HTTP/1.1 302 X\r\nLocation: ftp://x.test/done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]);
        assert!(post_file(&Uploader { request_url: at, ..u.clone() }, &Outgoing::open(&file, &Way::new()).unwrap()).unwrap_err().why.contains("before you upload it again"));
        asked.join().unwrap();
        std::fs::remove_file(file).unwrap();
    }

    /// The uploader's own name for the program stands in the place of Sharecrab's, and a name can't end its place in the form.
    #[test]
    fn a_form_is_whole() {
        let file = std::env::temp_dir().join(format!("sharecrab-{}{:x}.txt", if cfg!(unix) { "\"q\"-" } else { "" }, crate::naming::random_u64()));
        std::fs::write(&file, "x").unwrap();
        let (at, asked) = serve(200, "https://x.test/a");
        let own = |k: &str, v: &str| (k.to_string(), v.to_string());
        let u = Uploader { request_url: at, headers: vec![own("User-Agent", "mine"), own("Content-Type", "multipart/form-data")], ..Default::default() };
        post_file(&u, &Outgoing::open(&file, &Way::new()).unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        let asked = asked.join().unwrap().to_ascii_lowercase();
        let (head, form) = asked.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("user-agent: mine") && !head.contains("user-agent: sharecrab"), "{head}");
        assert_eq!(head.matches("content-type:").count(), 1, "{head}");
        assert!(cfg!(windows) || form.contains("filename=\"sharecrab-%22q%22-"), "{form}");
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
        assert!(effective(&s).unwrap().request_url.contains("catbox.moe"));
        s.service = crate::settings::Service::Imgur;
        assert!(effective(&s).is_err());
        s.imgur_client_id = "abc".into();
        assert_eq!(effective(&s).unwrap().headers[0].1, "Client-ID abc");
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
        assert_eq!(post_file(&u, &Outgoing::open(&file, &Way::new()).unwrap()).unwrap(), "https://x.test/a");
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
            let failed = post_file(&Uploader { request_url: at, ..Default::default() }, &Outgoing::open(&file, &Way::new()).unwrap()).unwrap_err();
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
        let key = |s: &Settings, link: &str, answer: &str| (form(s).key)(s, &effective(s).unwrap(), link, answer);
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
    fn why_an_upload_stays() {
        for (link, why) in [("https://files.catbox.moe/a.png", "userhash"), ("https://litter.catbox.moe/a.png", "Litterbox"), ("https://uguu.se/a", "Uguu"), ("https://d.uguu.se/a", "Uguu"), ("https://notuguu.se/a", "no delete key"), ("", "no delete key")] {
            assert!(why_kept(link).contains(why), "{link}");
        }
    }
}
