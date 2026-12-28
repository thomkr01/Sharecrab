//! Uploads to Dropbox, OneDrive and Google Drive, each into the person's own account.
//!
//! Signing in is the standard way for desktop programs (OAuth 2 with PKCE): the browser opens
//! the service's own sign-in page, the service sends the answer back to this computer only
//! (http://localhost:53682), and only a "refresh token" is kept, in Windows' Credential Manager
//! (never in Sharecrab's files). The services want each program registered with them: the person
//! registers a free app once and pastes its key.

use crate::faults::MAYBE_GONE;
use crate::hosts::{Account, Service};
use crate::locks::Mutex;
use crate::outgoing::Outgoing;
use crate::settings::Settings;
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::collections::BTreeMap;
use std::sync::MutexGuard;
use std::time::SystemTime;

/// Where the services send the answer after signing in; registered with the app.
pub const REDIRECT: &str = "http://localhost:53682/";
const PORT: u16 = 53682;

/// The app key the person pasted for a service, and its secret where there is one.
fn keys(s: &Settings, k: &Account) -> (String, String) {
    let typed = |t: crate::hosts::Typed| (t.get)(s).trim().to_string();
    (typed(k.app), k.secret.map(typed).unwrap_or_default())
}

// ---------------------------------------------------------------- small helpers

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn b64url(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..c.len() + 1 {
            out.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
    }
    out
}

fn random(n: usize) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    (0..n).map(|_| A[(crate::naming::random_u64() % A.len() as u64) as usize] as char).collect()
}

/// Why a request failed, in plain words. What the system said is in the log.
pub fn why(e: impl Into<ureq::Error>) -> String {
    use std::io::ErrorKind::*;
    let e = e.into();
    let said = e.to_string();
    let not_proved = said.contains("invalid peer certificate");
    let says = match &e {
        ureq::Error::StatusCode(status) => return format!("the server answered {status}"),
        ureq::Error::HostNotFound => NOT_FOUND,
        ureq::Error::Timeout(_) => TOO_LATE,
        _ if not_proved && ["expired", "not valid yet"].iter().any(|when| said.contains(when)) => WRONG_TIME,
        _ if not_proved => "the server couldn't prove who it is",
        ureq::Error::Io(e) => match e.kind() {
            ConnectionRefused => "the server takes no connection now",
            ConnectionReset | ConnectionAborted | BrokenPipe | NotConnected | UnexpectedEof => "the connection was lost",
            NetworkUnreachable | NetworkDown | HostUnreachable => NOT_FOUND,
            TimedOut => TOO_LATE,
            PermissionDenied => "this PC doesn't let Sharecrab connect. A firewall can be the reason",
            // (Linux, and Windows' four codes: no name of its own for a server that isn't found.)
            _ if said.contains("lookup address") || matches!(e.raw_os_error(), Some(11001..=11004)) => NOT_FOUND,
            _ => return e.to_string(),
        },
        _ => return said,
    };
    crate::applog::line(&format!("Warning: a request failed: {}", crate::faults::plain_cause(&said)));
    says.into()
}

const NOT_FOUND: &str = "the server wasn't found, or this PC has no internet connection";
const WRONG_TIME: &str = "the server couldn't prove who it is. Check the date and time of this PC";
const TOO_LATE: &str = "the server didn't answer in time";

/// A request's answer: status and text, whatever the status.
pub fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, String), String> {
    let (status, text) = whole_answer(r)?;
    Ok((status, text.unwrap_or_default()))
}

/// The same, and why its text broke off.
fn whole_answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Result<String, String>), String> {
    let mut r = r.map_err(why)?;
    Ok((r.status().as_u16(), r.body_mut().read_to_string().map_err(why)))
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or(serde_json::Value::Null)
}

fn field(v: &serde_json::Value, path: &[&str]) -> Option<String> {
    let mut v = v;
    for p in path {
        v = v.get(p)?;
    }
    v.as_str().map(String::from)
}

fn ok(status: u16, text: &str, what: &str) -> Result<serde_json::Value, String> {
    if (200..300).contains(&status) {
        Ok(json(text))
    } else {
        let short: String = text.chars().take(300).collect();
        Err(format!("{what}: the service answered {status} {short}"))
    }
}

/// Send a file's bytes as they are read. With their length: some servers take a request without one for an
/// empty file.
pub fn send(to: ureq::RequestBuilder<ureq::typestate::WithBody>, long: u64, data: impl std::io::Read + 'static) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    to.header("Content-Length", long).send(ureq::SendBody::from_owned_reader(data))
}

/// For everything sent and fetched: a server that can't be reached, or says nothing once it has
/// it all, is given up on. The sending itself takes as long as it takes, and can be stopped.
pub fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| agent_waiting(std::time::Duration::from_secs(120)))
}

fn agent_waiting(answer: std::time::Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(30)))
        .timeout_recv_response(Some(answer))
        // Each piece, not all of them together.
        .timeout_per_read(Some(answer))
        .timeout_per_write(Some(answer))
        // `get` follows them.
        .max_redirects(0)
        .max_redirects_will_error(false)
        // Nothing is kept between uploads.
        .max_idle_connections(0)
        .build()
        .new_agent()
}

/// Fetch an address, and go on to where the server says it is, on a safe connection as long as it began on one.
pub fn get(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)]) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    follow(agent, url, headers, leads_to)
}

/// Fetch a file that a person named by its link, as a browser would: also from an open connection that a safe one
/// sends on to. Nothing of the person's goes along. (Never for what Sharecrab itself runs or trusts.)
pub fn download(url: &str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    follow(agent(), url, &[], leads_anywhere)
}

type Leads = fn(&ureq::http::Response<ureq::Body>, &str) -> Result<Option<url::Url>, ureq::Error>;

/// (The library's own way ends the program when the connection breaks in the middle of such an answer, and sends
/// every header on to another server.)
fn follow(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)], leads: Leads) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let (mut at, mut same_server) = (url.trim().to_string(), true);
    for _ in 0..10 {
        let mut request = agent.get(&at).config().max_redirects(0).max_redirects_will_error(false).build();
        // (Another server gets nothing but which part of a file is wanted.)
        let headers = headers.iter().filter(|h| same_server || h.0.eq_ignore_ascii_case("range"));
        let named = headers.clone().any(|h| h.0.eq_ignore_ascii_case("user-agent"));
        for (k, v) in headers.chain((!named).then_some(&("User-Agent", "Sharecrab"))) {
            request = request.header(*k, *v);
        }
        let answer = request.call()?;
        let Some(to) = leads(&answer, &at)? else { return Ok(answer) };
        if to.origin() != url::Url::parse(&at).map_err(|_| ureq::Error::RedirectFailed)?.origin() {
            same_server = false;
        }
        at = to.into();
    }
    Err(ureq::Error::TooManyRedirects)
}

/// The web address that an answer from `at` sends on to. An error: to none, or away from a safe connection.
pub fn leads_to(answer: &ureq::http::Response<ureq::Body>, at: &str) -> Result<Option<url::Url>, ureq::Error> {
    let to = leads_anywhere(answer, at)?;
    let safe = url::Url::parse(at).is_ok_and(|from| from.scheme() == "https");
    if to.as_ref().is_some_and(|to| safe && to.scheme() != "https") { Err(ureq::Error::RedirectFailed) } else { Ok(to) }
}

/// The same, on any connection.
fn leads_anywhere(answer: &ureq::http::Response<ureq::Body>, at: &str) -> Result<Option<url::Url>, ureq::Error> {
    if !matches!(answer.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return Ok(None);
    }
    let to = url::Url::parse(at).ok().zip(answer.headers().get("location").and_then(|l| l.to_str().ok())).and_then(|(from, l)| from.join(l).ok());
    to.filter(|to| matches!(to.scheme(), "https" | "http")).map(Some).ok_or(ureq::Error::RedirectFailed)
}

pub fn post(url: &str) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
    agent().post(url).config().http_status_as_error(false).build().header("User-Agent", "Sharecrab")
}

// ---------------------------------------------------------------- keeping the sign-in

fn store(svc: Service, token: Option<&str>) -> Result<(), String> {
    keep(svc.short(), token)
}

#[cfg(windows)]
pub use crate::os::secrets::forget_all;
pub use crate::os::secrets::kept;

/// Which secrets there are, as the store answered. None: it is being asked.
static THERE: Mutex<BTreeMap<String, Option<bool>>> = Mutex::new(BTreeMap::new());

fn there() -> MutexGuard<'static, BTreeMap<String, Option<bool>>> {
    THERE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whoever changes a secret has the turn: signing out can't come between a look at it and what is kept then.
static CHANGES: Mutex<()> = Mutex::new(());

/// Keep (or with None forget) a secret. The store can ask the person something, and this waits for it.
pub fn keep(name: &str, token: Option<&str>) -> Result<(), String> {
    let _turn = CHANGES.lock();
    keep_in_turn(name, token)
}

/// Keep `new` in the place of `old`, unless that isn't the kept one any more: the person signed out meanwhile, or
/// signed in anew.
fn renew(name: &str, old: &str, new: &str) -> Result<(), String> {
    let forgotten = || there().get(name) == Some(&Some(false));
    renew_in(old, || kept(name).or_else(|| (!forgotten()).then(|| old.into())), || keep_in_turn(name, Some(new)))
}

/// `kept`: the store's answer, or `old` when it doesn't answer and nobody signed out here.
fn renew_in(old: &str, kept: impl FnOnce() -> Option<String>, keep: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let _turn = CHANGES.lock();
    if kept().as_deref() == Some(old) { keep() } else { Ok(()) }
}

fn keep_in_turn(name: &str, token: Option<&str>) -> Result<(), String> {
    crate::os::secrets::keep(name, token)?;
    there().insert(name.into(), Some(token.is_some()));
    Ok(())
}

/// The page that shows secrets was opened. One that wasn't found can be there now: the store wasn't open or
/// couldn't be reached. `has` asks for those once more; false: there are none.
pub fn ask_again() -> bool {
    let mut there = there();
    let before = there.len();
    there.retain(|_, known| *known != Some(false));
    there.len() < before
}

/// Whether a secret is kept, for a window while it's drawn. The store is asked once, with `off` on another
/// thread: it can be slow. Until it answers there is none.
pub fn has(name: &str, off: impl FnOnce(Box<dyn FnOnce() + Send>)) -> bool {
    has_in(name, crate::os::secrets::has, off)
}

fn has_in(name: &str, ask: impl FnOnce(&str) -> bool + Send + 'static, off: impl FnOnce(Box<dyn FnOnce() + Send>)) -> bool {
    if let Some(known) = there().get(name) {
        return known.unwrap_or(false);
    }
    there().insert(name.into(), None);
    let (tell, told) = std::sync::mpsc::channel();
    let own = name.to_string();
    off(Box::new(move || {
        let has = ask(&own);
        // (Unless one was kept or forgotten meanwhile.)
        there().entry(own).and_modify(|known| _ = known.get_or_insert(has));
        let _ = tell.send(());
    }));
    // (Nearly always it answers at once: then nothing on the page changes a moment later.)
    let _ = told.recv_timeout(std::time::Duration::from_millis(50));
    there().get(name).copied().flatten().unwrap_or(false)
}

pub fn sign_out(svc: Service) -> Result<(), String> {
    store(svc, None)
}

// ---------------------------------------------------------------- signing in

/// JSON for a header, which holds plain letters only: the others as \u and their number.
fn ascii(json: &str) -> String {
    json.encode_utf16().map(|u| if (0x20..0x7F).contains(&u) { char::from(u as u8).to_string() } else { format!("\\u{u:04x}") }).collect()
}

/// How long a connection that says nothing holds a sign-in up.
const SILENT: std::time::Duration = std::time::Duration::from_secs(2);

/// Listen on this port. The try before this one can still have it: it looks for a newer one after each connection.
fn port_once_free(port: u16, longest: std::time::Duration) -> std::io::Result<std::net::TcpListener> {
    let until = std::time::Instant::now() + longest;
    loop {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(100)),
            other => return other,
        }
    }
}

/// `open` the service's sign-in page and wait (up to 3 minutes) for its answer on this computer. Returns what
/// to tell the person. None: a newer try took over, or it was called off on the page.
pub fn sign_in(s: &Settings, svc: Service, k: &Account, open: impl FnOnce(&str)) -> Result<Option<String>, String> {
    let (id, secret) = keys(s, k);
    if id.is_empty() {
        return Err(format!("Paste the {} app key first.", svc.short()));
    }
    // A new try takes over from one that still waits (its page was closed, for one).
    static TRY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let this = TRY.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let listener = port_once_free(PORT, SILENT + std::time::Duration::from_secs(1)).map_err(|e| format!("port {PORT} on this computer is in use: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let verifier = random(64);
    let challenge = {
        use sha2::Digest;
        b64url(&sha2::Sha256::digest(verifier.as_bytes()))
    };
    let state = random(24);
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&scope={}",
        k.authorize,
        enc(&id),
        enc(REDIRECT),
        enc(k.scope)
    );
    url += k.also;
    open(&url);
    let started = std::time::Instant::now();
    let code = loop {
        if TRY.load(std::sync::atomic::Ordering::SeqCst) != this {
            return Ok(None);
        }
        if started.elapsed().as_secs() > 180 {
            // (Left, most likely: its tab was closed.)
            return Ok(Some(format!("The sign-in to {} wasn't finished within 3 minutes.", svc.short())));
        }
        let (stream, _) = match listener.accept() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = stream.set_nonblocking(false);
        // Browsers can open a connection that they don't use.
        let _ = stream.set_read_timeout(Some(SILENT));
        let mut line = String::new();
        let mut reader = BufReader::new(std::io::Read::take(&stream, 16 * 1024));
        let _ = reader.read_line(&mut line);
        let query = line.split_whitespace().nth(1).unwrap_or("").split_once('?').map(|q| q.1).unwrap_or("").to_string();
        let get = |k: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| dec(v));
        let mut w = &stream;
        let page = |msg: &str| format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<html><body style=\"font-family:Segoe UI;background:#222;color:#eee;padding:40px\"><h2>{msg}</h2><p>You can close this tab.</p></body></html>");
        if get("state").as_deref() != Some(state.as_str()) {
            let _ = w.write_all(page("Sharecrab: this answer wasn't meant for it.").as_bytes());
            continue;
        }
        if let Some(c) = get("code") {
            let _ = w.write_all(page("Sharecrab has the answer. Its own window says whether you are signed in.").as_bytes());
            break c;
        }
        let why = get("error_description").or(get("error")).unwrap_or_else(|| "no code".into());
        let _ = w.write_all(page("Sharecrab wasn't signed in.").as_bytes());
        // (Cancelled on the service's page.)
        if get("error").as_deref() == Some("access_denied") {
            return Ok(None);
        }
        return Err(format!("the sign-in was refused: {why}"));
    };
    drop(listener);
    let mut form = vec![("grant_type", "authorization_code".to_string()), ("code", code), ("redirect_uri", REDIRECT.into()), ("client_id", id), ("code_verifier", verifier)];
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    let (st, text) = answer(post(k.token).send_form(form.iter().map(|(a, b)| (*a, b.as_str()))))?;
    let v = ok(st, &text, "signing in")?;
    let refresh = field(&v, &["refresh_token"]).ok_or("the service gave no lasting sign-in (refresh token)")?;
    store(svc, Some(&refresh)).map(|_| Some(format!("Signed in to {}.", svc.short())))
}

/// Lets requests in: an access token, with a new one when that runs out. (It lasts an hour or so, and a long upload
/// takes longer.)
pub struct Pass<'a> {
    fresh: Box<dyn Fn() -> Result<Access, String> + 'a>,
    now: RefCell<Option<Access>>,
}

/// An access token and when it runs out. (By the clock, which goes on while the computer sleeps.)
type Access = (String, SystemTime);

impl<'a> Pass<'a> {
    fn new(fresh: impl Fn() -> Result<Access, String> + 'a) -> Pass<'a> {
        Pass { fresh: Box::new(fresh), now: RefCell::default() }
    }

    /// What the "Authorization" header says now.
    fn header(&self) -> Result<String, String> {
        let mut now = self.now.borrow_mut();
        let lasts = |until: &SystemTime| until.duration_since(SystemTime::now()).is_ok_and(|left| left > SPARE);
        let access = match now.take() {
            Some(kept) if lasts(&kept.1) => kept,
            _ => (self.fresh)()?,
        };
        Ok(format!("Bearer {}", now.insert(access).0))
    }
}

/// A token that lasts no longer than this isn't used for another step.
const SPARE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The token in a service's answer.
fn granted(v: &serde_json::Value) -> Result<Access, String> {
    let lasts = v.get("expires_in").and_then(|s| s.as_u64()).unwrap_or(3600).min(86_400);
    let token = field(v, &["access_token"]).ok_or("the service gave no access")?;
    Ok((token, SystemTime::now() + std::time::Duration::from_secs(lasts)))
}

/// What to say of a sign-in that the desktop's password store holds and didn't give: the person closed its question.
pub fn locked(what: &str) -> String {
    format!("The sign-in to {what} is kept, but the password store didn't give it. Unlock the store, then try again.")
}

/// A fresh access token from the kept sign-in.
fn access(s: &Settings, svc: Service, k: &Account) -> Result<Access, String> {
    let refresh = kept(svc.short()).ok_or_else(|| match crate::os::secrets::has(svc.short()) {
        true => locked(svc.short()),
        false => format!("Not signed in to {} yet: sign in under Settings › Destinations.", svc.short()),
    })?;
    let (id, secret) = keys(s, k);
    let mut form = vec![("grant_type", "refresh_token".to_string()), ("refresh_token", refresh.clone()), ("client_id", id)];
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    let (st, text) = answer(post(k.token).send_form(form.iter().map(|(a, b)| (*a, b.as_str()))))?;
    let v = ok(st, &text, "signing in again")?;
    if let Some(r) = field(&v, &["refresh_token"]) {
        // Some services hand out a new one each time. (This upload goes on without it.)
        if let Err(e) = renew(svc.short(), &refresh, &r) {
            crate::faults::report(crate::faults::Code::SignIn, format!("The new sign-in to {} couldn't be kept: {e}", svc.short()));
        }
    }
    granted(&v)
}

// ---------------------------------------------------------------- uploading

/// Upload a file: a link anyone with it can open, and what `crate::upload::remove` deletes it with.
pub fn upload(s: &Settings, svc: Service, k: &Account, file: &Outgoing) -> Result<(String, String), String> {
    let (link, id) = (k.upload)(&Pass::new(|| access(s, svc, k)), file)?;
    Ok((link, format!("{}:{id}", k.key)))
}

/// Delete an upload, by its id. Dropbox and OneDrive keep it among their deleted files for a while;
/// Google Drive deletes it at once, as files in its bin stay shared.
pub fn remove(s: &Settings, svc: Service, k: &Account, id: &str) -> Result<(), String> {
    let (st, text) = (k.delete)(&Pass::new(|| access(s, svc, k)).header()?, id)?;
    gone(svc.short(), st, &text)
}

/// The file went up, but its link couldn't be made: a second try would put it there twice.
fn no_link(service: &str) -> impl Fn(String) -> String + '_ {
    move |why| format!("The file is in your {service} by now, but it has no link: {why}")
}

pub fn dropbox(pass: &Pass, file: &Outgoing) -> Result<(String, String), String> {
    if file.long > 150 * 1024 * 1024 {
        return Err(file.way.breaks("Dropbox takes up to 150 MB in one go".into()));
    }
    // Strict: the same file again is a file of its own, so deleting one leaves the other.
    let arg = serde_json::json!({ "path": format!("/{}", file.name), "mode": "add", "autorename": true, "strict_conflict": true }).to_string();
    let to = post("https://content.dropboxapi.com/2/files/upload").header("Authorization", pass.header()?).header("Content-Type", "application/octet-stream").header("Dropbox-API-Arg", ascii(&arg));
    let (st, text) = answer(send(to, file.long, file.all()?))?;
    let v = ok(st, &text, "uploading")?;
    let at = field(&v, &["path_lower"]).ok_or("Dropbox didn't say where the file went")?;
    // The id, not the path: the file keeps it when it's renamed, and no other file gets it.
    let id = field(&v, &["id"]).ok_or("Dropbox didn't say where the file went")?;
    let link = || {
        let body = serde_json::json!({ "path": at }).to_string();
        let (st, text) = answer(post("https://api.dropboxapi.com/2/sharing/create_shared_link_with_settings").header("Authorization", pass.header()?).header("Content-Type", "application/json").send(body))?;
        let v = json(&text);
        if (200..300).contains(&st) {
            return field(&v, &["url"]).ok_or("Dropbox gave none".into());
        }
        // There's a link already: use it.
        field(&v, &["error", "shared_link_already_exists", "metadata", "url"]).ok_or_else(|| format!("Dropbox answered {st} {text}"))
    };
    Ok((link().map_err(no_link("Dropbox"))?, id))
}

pub fn dropbox_delete(auth: &str, id: &str) -> Result<(u16, String), String> {
    let body = serde_json::json!({ "path": id }).to_string();
    answer(post("https://api.dropboxapi.com/2/files/delete_v2").header("Authorization", auth).header("Content-Type", "application/json").send(body))
}

/// The seconds before each new try when a piece was cut off. They begin again once more of the file is there.
const WAITS: &[u64] = &[1, 2, 4, 8, 15];

/// How much of a file an upload address has.
enum Has {
    Until(u64),
    /// All of it, with the service's answer about the finished file.
    All(serde_json::Value),
    /// It knows nothing of the upload any more.
    Nothing,
}

type Asks = fn(&str, &Outgoing) -> Result<Has, String>;

/// Send a file in pieces to an address that remembers what it has. When a piece is cut off or the service is
/// busy, `has` asks for the place to go on from. (Never for an upload that begins anew: that could make two files.)
fn in_pieces(file: &Outgoing, to: &str, piece: u64, waits: &[u64], has: Asks) -> Result<serde_json::Value, String> {
    let (mut from, mut most, mut tries) = (0u64, 0u64, 0usize);
    loop {
        let end = from.saturating_add(piece).min(file.long);
        let mut put = agent().put(to).config().http_status_as_error(false).build();
        // (OneDrive wants it with each piece, also when that is the whole file.)
        if end > from {
            put = put.header("Content-Range", format!("bytes {from}-{}/{}", end - 1, file.long));
        }
        let mut longer = 0;
        let why = match send(put, end - from, file.part(from, end)?) {
            Err(e) => self::why(e),
            Ok(r) => {
                longer = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.trim().parse().ok()).unwrap_or(0).min(60);
                match whole_answer(Ok(r))? {
                    // (Only a middle piece is "accepted".)
                    (200 | 201, Ok(text)) if end == file.long => return Ok(json(&text)),
                    (200..300, _) if end < file.long => {
                        from = end;
                        if end > most {
                            (most, tries) = (end, 0);
                        }
                        continue;
                    }
                    // Busy, a part that it has already, or not all of it yet.
                    (status @ (202 | 308 | 408 | 416 | 429 | 500..), Ok(text)) => ok(status.max(300), &text, "uploading").err().unwrap_or_default(),
                    (status, Ok(text)) => return ok(status, &text, "uploading"),
                    // (It can be there already.)
                    (_, Err(e)) => e,
                }
            }
        };
        from = loop {
            if let Some(over) = file.way.over() {
                return Err(over);
            }
            let Some(wait) = waits.get(tries) else { return Err(why) };
            tries += 1;
            file.way.pause(std::time::Duration::from_secs(longer.max(*wait)));
            match has(to, file) {
                Ok(Has::All(v)) => return Ok(v),
                Ok(Has::Until(at)) if at < file.long => break at,
                Ok(Has::Nothing) if end == file.long => return Err(format!("{why}. The file may be there all the same: look there before you upload it again")),
                Ok(Has::Nothing) => return Err(why),
                Ok(Has::Until(_)) | Err(_) => {}
            }
        };
        if from > most {
            (most, tries) = (from, 0);
        }
    }
}

fn onedrive_has(to: &str, _: &Outgoing) -> Result<Has, String> {
    match get(agent(), to, &[]) {
        Err(ureq::Error::StatusCode(404 | 410)) => Ok(Has::Nothing),
        other => {
            let (_, text) = answer(other)?;
            let missing = json(&text);
            let starts = missing.get("nextExpectedRanges").and_then(|r| r.as_array()).into_iter().flatten().filter_map(|r| r.as_str()?.split('-').next()?.parse().ok());
            starts.min().map(Has::Until).ok_or_else(|| "OneDrive didn't say what it has".into())
        }
    }
}

fn google_has(to: &str, file: &Outgoing) -> Result<Has, String> {
    let ask = agent().put(to).config().http_status_as_error(false).build().header("Content-Range", format!("bytes */{}", file.long));
    let r = ask.send_empty().map_err(why)?;
    let until = r.headers().get("range").and_then(|v| v.to_str().ok()?.rsplit('-').next()?.parse::<u64>().ok());
    match whole_answer(Ok(r))? {
        (200 | 201, text) => Ok(Has::All(json(&text?))),
        // (Without the header it has nothing yet.)
        (308, _) => Ok(Has::Until(until.map_or(0, |last| last.saturating_add(1)))),
        (404 | 410, _) => Ok(Has::Nothing),
        (status, _) => Err(format!("Google Drive answered {status}")),
    }
}

pub fn onedrive(pass: &Pass, file: &Outgoing) -> Result<(String, String), String> {
    onedrive_at("https://graph.microsoft.com", pass, file)
}

fn onedrive_at(server: &str, pass: &Pass, file: &Outgoing) -> Result<(String, String), String> {
    let base = format!("{server}/v1.0/me/drive/special/approot");
    let id = if file.long <= 4 * 1024 * 1024 {
        let url = format!("{base}:/{}:/content?@microsoft.graph.conflictBehavior=rename", enc(&file.name));
        let (st, text) = answer(send(agent().put(&url).config().http_status_as_error(false).build().header("Authorization", pass.header()?), file.long, file.all()?))?;
        field(&ok(st, &text, "uploading")?, &["id"])
    } else {
        // Bigger files go in pieces (multiples of 320 KiB).
        let url = format!("{base}:/{}:/createUploadSession", enc(&file.name));
        let body = serde_json::json!({ "item": { "@microsoft.graph.conflictBehavior": "rename" } }).to_string();
        let (st, text) = answer(post(&url).header("Authorization", pass.header()?).header("Content-Type", "application/json").send(body))?;
        let to = field(&ok(st, &text, "starting the upload")?, &["uploadUrl"]).ok_or("OneDrive gave no upload address")?;
        let last = in_pieces(file, &to, 32 * 320 * 1024, WAITS, onedrive_has)?;
        field(&last, &["id"])
    }
    .ok_or("OneDrive didn't say where the file went")?;
    let link = || {
        let body = serde_json::json!({ "type": "view", "scope": "anonymous" }).to_string();
        let (st, text) = answer(post(&format!("{server}/v1.0/me/drive/items/{id}/createLink")).header("Authorization", pass.header()?).header("Content-Type", "application/json").send(body))?;
        field(&ok(st, &text, "making the link")?, &["link", "webUrl"]).ok_or("OneDrive gave none".into())
    };
    Ok((link().map_err(no_link("OneDrive"))?, id))
}

pub fn google_drive(pass: &Pass, file: &Outgoing) -> Result<(String, String), String> {
    google_drive_at("https://www.googleapis.com", pass, file)
}

fn google_drive_at(server: &str, pass: &Pass, file: &Outgoing) -> Result<(String, String), String> {
    let meta = serde_json::json!({ "name": file.name }).to_string();
    let (st, text, place) = {
        let mut r = post(&format!("{server}/upload/drive/v3/files?uploadType=resumable"))
            .header("Authorization", pass.header()?)
            .header("Content-Type", "application/json; charset=UTF-8")
            .send(meta)
            .map_err(why)?;
        let place = r.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap_or_default(), place)
    };
    ok(st, &text, "starting the upload")?;
    let place = place.ok_or("Google Drive gave no upload address")?;
    let id = field(&in_pieces(file, &place, file.long, WAITS, google_has)?, &["id"]).ok_or("Google Drive didn't say where the file went")?;
    let share = || {
        let body = serde_json::json!({ "role": "reader", "type": "anyone" }).to_string();
        let (st, text) = answer(post(&format!("{server}/drive/v3/files/{id}/permissions")).header("Authorization", pass.header()?).header("Content-Type", "application/json").send(body))?;
        ok(st, &text, "sharing the file")
    };
    share().map_err(no_link("Google Drive"))?;
    Ok((format!("https://drive.google.com/file/d/{id}/view"), id))
}

/// Delete a file at the address of a service's files.
pub fn delete_at(files: &str, auth: &str, id: &str) -> Result<(u16, String), String> {
    answer(agent().delete(format!("{files}/{}", enc(id))).config().http_status_as_error(false).build().header("Authorization", auth).call())
}

/// "Not found" isn't "deleted": the file can still be online in another account.
fn gone(name: &str, status: u16, text: &str) -> Result<(), String> {
    if status == 404 || status == 409 && text.contains("not_found") {
        return Err(format!("{name} didn't find it. It {MAYBE_GONE}, or it's in another account than the one signed in"));
    }
    ok(status, text, "deleting").map(|_| ())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::outgoing::Way;

    /// Nobody has to read "io: Connection refused (os error 111)".
    #[test]
    fn a_failed_request_is_told_in_words() {
        use std::io::{Error, ErrorKind};
        // (A port that was free a moment ago.)
        let at = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(why(get(agent(), &format!("http://{at}"), &[]).unwrap_err()), "the server takes no connection now");
        assert_eq!(why(Error::other("failed to lookup address information for a.example: Name or service not known")), NOT_FOUND);
        assert_eq!(why(Error::from(ErrorKind::BrokenPipe)), "the connection was lost");
        assert_eq!(why(Error::new(ErrorKind::InvalidData, "invalid peer certificate: certificate expired: the time is wrong")), WRONG_TIME);
        assert_eq!(why(Error::new(ErrorKind::InvalidData, "invalid peer certificate: UnknownIssuer")), "the server couldn't prove who it is");
        assert_eq!(why(Error::other("the file can't be read")), "the file can't be read");
        assert_eq!(why(ureq::Error::StatusCode(503)), "the server answered 503");
    }

    /// A server on this computer: an answer for each request, and what it was asked.
    pub fn answers(list: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let one = |text: String| {
                let (mut c, _) = l.accept().unwrap();
                c.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
                let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
                while let Ok(n @ 1..) = std::io::Read::read(&mut c, &mut buf) {
                    got.extend_from_slice(&buf[..n]);
                }
                std::io::Write::write_all(&mut c, text.as_bytes()).unwrap();
                String::from_utf8_lossy(&got).to_ascii_lowercase()
            };
            list.into_iter().map(one).collect()
        });
        (at, asked)
    }

    pub const DONE: &str = "HTTP/1.1 200 X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    /// The connection breaks in the middle of an answer that leads elsewhere, and the address is known already.
    #[test]
    fn a_redirect_can_be_cut_off() {
        let (at, asked) = answers(vec!["HTTP/1.1 302 X\r\nLocation: /b?c=1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".into(), DONE.into()]);
        assert_eq!(get(agent(), &at, &[("key", "abc")]).unwrap().body_mut().read_to_string().unwrap(), "ok");
        let asked = asked.join().unwrap();
        assert!(asked[1].starts_with("get /b?c=1 ") && asked[1].contains("key: abc"), "{asked:?}");
        // Another server learns which part of the file is wanted, and nothing else.
        let (other, asked) = answers(vec![DONE.into()]);
        let (at, _) = answers(vec![format!("HTTP/1.1 302 X\r\nLocation: {other}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")]);
        assert_eq!(get(agent(), &at, &[("key", "abc"), ("Range", "bytes=5-")]).unwrap().status(), 200);
        let asked = asked.join().unwrap();
        assert!(asked[0].contains("range: bytes=5-") && !asked[0].contains("abc"), "{asked:?}");
    }

    /// Every kind of it, an address without its server, several after each other, and one that never ends.
    #[test]
    fn redirects_are_followed() {
        let sends = |status: u16, to: &str| format!("HTTP/1.1 {status} X\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let kinds = [301, 302, 303, 307, 308];
        let (at, asked) = answers(kinds.iter().map(|s| sends(*s, &format!("to-{s}"))).chain([DONE.into()]).collect());
        assert_eq!(get(agent(), &format!("{at}/a/b"), &[]).unwrap().status(), 200);
        let asked: Vec<_> = asked.join().unwrap().iter().map(|a| a.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(asked, ["get /a/b", "get /a/to-301", "get /a/to-302", "get /a/to-303", "get /a/to-307", "get /a/to-308"]);
        let (at, asked) = answers(vec![sends(302, "/again"); 10]);
        assert!(matches!(get(agent(), &at, &[]), Err(ureq::Error::TooManyRedirects)));
        asked.join().unwrap();
        // Never from a safe connection to an open one, nor to anything but the web, nor to nowhere.
        let way = |leads: Leads, from: &str, to: &str| {
            let answer = ureq::http::Response::builder().status(302).header("location", to).body(ureq::Body::builder().data("")).unwrap();
            leads(&answer, from).ok().flatten().map(String::from)
        };
        let leads = |from, to| way(leads_to, from, to);
        assert_eq!(leads("https://a.test/x", "//b.test/y").as_deref(), Some("https://b.test/y"));
        assert_eq!(leads("http://a.test/x", "https://a.test/y").as_deref(), Some("https://a.test/y"));
        for (from, to) in [("https://a.test", "http://a.test"), ("http://a.test", "file:///etc/passwd"), ("http://a.test", "http://")] {
            assert_eq!(leads(from, to), None, "{to}");
        }
        // A plain download goes on to an open connection, and to nothing but the web either.
        assert_eq!(way(leads_anywhere, "https://a.test/x", "http://b.test/y").as_deref(), Some("http://b.test/y"));
        assert_eq!(way(leads_anywhere, "https://a.test", "file:///etc/passwd"), None);
        let (at, asked) = answers(vec![sends(301, "b.png"), DONE.into()]);
        assert_eq!(download(&at).unwrap().status(), 200);
        assert!(asked.join().unwrap()[1].starts_with("get /b.png "));
    }

    #[test]
    fn keys_go_to_no_other_server() {
        let (other, asked_other) = answers(vec![DONE.into()]);
        let (at, asked) = answers(vec![format!("HTTP/1.1 302 X\r\nLocation: {other}/b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")]);
        assert!(get(agent(), &at, &[("key", "abc")]).is_ok());
        assert!(asked.join().unwrap()[0].contains("key: abc"));
        assert!(!asked_other.join().unwrap()[0].contains("abc"));
    }

    /// A second sign-in waits for the port as long as the first one can be busy with a silent connection.
    #[test]
    fn the_next_sign_in_gets_the_port() {
        let ms = std::time::Duration::from_millis;
        // (Another test can take the port in between.)
        let gets = || {
            let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = first.local_addr().unwrap().port();
            assert!(port_once_free(port, ms(150)).is_err(), "it is taken for good");
            crate::savefile::tests::let_go_later(first);
            port_once_free(port, ms(5000)).is_ok()
        };
        assert!((0..3).any(|_| gets()));
    }

    #[test]
    fn odd_percent_signs_are_text() {
        assert_eq!(dec("a%20b+c%C3%A9"), "a b c\u{e9}");
        assert_eq!(dec("%a\u{e9}%"), "%a\u{e9}%");
    }

    /// A server that takes everything and says nothing doesn't hold an upload for ever.
    #[test]
    fn a_silent_server_is_given_up_on() {
        use std::io::Read;
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let taken = std::thread::spawn(move || {
            let (mut c, _) = server.accept().unwrap();
            let (mut all, mut buf) = (0, [0; 4096]);
            while let Ok(n @ 1..) = c.read(&mut buf) {
                all += n;
            }
            all
        });
        let start = std::time::Instant::now();
        let r = send(agent_waiting(std::time::Duration::from_millis(300)).post(&url), 50_000, std::io::Cursor::new(vec![7; 50_000]));
        assert!(matches!(r, Err(ureq::Error::Timeout(_))), "{r:?}");
        assert!(start.elapsed().as_secs() < 5);
        drop(r);
        assert!(taken.join().unwrap() > 50_000, "it had everything");
    }

    /// The store doesn't answer: the window goes on, asks no second time, and has the answer once it comes.
    #[test]
    fn a_slow_store_holds_nothing_up() {
        let (answer, waits) = std::sync::mpsc::channel();
        let (over, ended) = std::sync::mpsc::channel();
        let off = |job: Box<dyn FnOnce() + Send>| {
            std::thread::spawn(move || {
                job();
                over.send(()).unwrap();
            });
        };
        let start = std::time::Instant::now();
        assert!(!has_in("a slow one", move |_| waits.recv().unwrap(), off));
        assert!(start.elapsed().as_secs() < 5);
        let has = |name| has_in(name, |_| panic!("asked again"), |job| job());
        assert!(!has("a slow one"));
        answer.send(true).unwrap();
        ended.recv().unwrap();
        assert!(has("a slow one"));
        // At once, and kept while it is asked.
        assert!(has_in("a quick one", |_| true, |job| job()));
        assert!(has_in("a new one", |name| there().insert(name.into(), Some(true)).is_none(), |job| job()));
    }

    /// The person signed out while an upload renewed its sign-in, or signed in to another account.
    #[test]
    fn a_new_key_comes_only_for_the_one_that_is_kept() {
        for (now, renewed) in [(Some("old"), true), (None, false), (Some("another account's"), false)] {
            let mut kept = false;
            renew_in("old", || now.map(String::from), || { kept = true; Ok(()) }).unwrap();
            assert_eq!(kept, renewed, "{now:?}");
        }
    }

    /// The store was closed at the first look: each drawing doesn't ask again, but opening the page does.
    #[test]
    fn a_closed_store_is_asked_again() {
        let has = |answer: Option<bool>| has_in("in a closed store", move |_| answer.expect("asked again"), |job| job());
        assert!(!has(Some(false)) && !has(None));
        assert!(ask_again());
        assert!(has(Some(true)));
        // What was found stays.
        ask_again();
        assert!(has(None));
    }

    /// A request says how long the file is, also one of its parts.
    #[test]
    fn a_file_is_sent_with_its_length() {
        let bytes = |to, bytes: Vec<u8>| send(to, bytes.len() as u64, std::io::Cursor::new(bytes));
        let part = |url: &str| bytes(agent().put(url).header("Content-Range", "bytes 0-4/9"), b"12345".to_vec());
        for way in [&part as &dyn Fn(&str) -> _, &|url| bytes(post(url), vec![b'x'; 300_000]), &|url| bytes(post(url), Vec::new())] {
            let (at, asked) = crate::upload::tests::serve(200, "fine");
            assert_eq!(answer(way(&at)).unwrap(), (200, "fine".into()));
            crate::upload::tests::whole(&asked.join().unwrap());
        }
    }

    fn says(status: u16, header: &str, text: &str) -> String {
        format!("HTTP/1.1 {status} X\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())
    }

    /// Send 250 bytes in pieces to a server with these answers ("" cuts the connection): what came of it, and for each
    /// request its kind, its range and how many bytes of the file came.
    fn pieces_to(piece: u64, waits: &[u64], has: Asks, answered: &[String]) -> (Result<serde_json::Value, String>, Vec<String>) {
        let bytes: Vec<u8> = (0..250).map(|i| b'a' + (i % 23) as u8).collect();
        crate::outgoing::tests::with_file(&bytes, |path| {
            let (at, asked) = answers(answered.to_vec());
            let sent = in_pieces(&Outgoing::open(path, &Way::new()).unwrap(), &at, piece, waits, has);
            let short = |request: &String| {
                let (head, body) = request.split_once("\r\n\r\n").unwrap();
                let range = head.lines().find_map(|l| l.strip_prefix("content-range: bytes ")).unwrap_or("all");
                let from = range.split('-').next().unwrap().parse().unwrap_or(0);
                assert!(bytes[from..].starts_with(body.as_bytes()), "other bytes than those of {range}");
                format!("{} {range} {}", &head[..3], body.len())
            };
            (sent, asked.join().unwrap().iter().map(short).collect())
        })
    }

    #[test]
    fn a_piece_that_is_cut_off_is_sent_again() {
        let (next, busy) = (|from: &str| says(200, "", &format!(r#"{{"nextExpectedRanges":["{from}"]}}"#)), says(503, "Retry-After: 0\r\n", "busy"));
        let taken = says(202, "", "{}");
        let done = says(201, "", r#"{"id":"x1"}"#);
        let cut = String::new;
        let list = [taken.clone(), cut(), next("100-249"), busy.clone(), cut(), next("100-"), taken.clone(), done.clone()];
        let (sent, asked) = pieces_to(100, &[0, 0, 0], onedrive_has, &list);
        assert_eq!(sent.unwrap()["id"], "x1");
        assert_eq!(asked, ["put 0-99/250 100", "put 100-199/250 100", "get all 0", "put 100-199/250 100", "get all 0", "get all 0", "put 100-199/250 100", "put 200-249/250 50"]);
        // A service that forgets a piece each time isn't asked for ever.
        let forgets = [taken.clone(), busy.clone(), next("0-")];
        let (sent, asked) = pieces_to(100, &[0, 0], onedrive_has, &[&forgets[..], &forgets[..], &forgets[..2]].concat());
        assert!(sent.unwrap_err().contains("503") && asked.len() == 8);
        // Google gets it in one go, and says itself how far it came.
        let (sent, asked) = pieces_to(250, &[0], google_has, &[cut(), says(308, "Range: bytes=0-99\r\n", ""), done.clone()]);
        assert_eq!(sent.unwrap()["id"], "x1");
        assert_eq!(asked, ["put 0-249/250 250", "put */250 0", "put 100-249/250 150"]);
        // It had nothing yet, and then everything: only its answer was lost.
        let (sent, asked) = pieces_to(250, &[0, 0], google_has, &[busy.clone(), says(308, "", ""), done[..done.len() - 5].to_string(), done.clone()]);
        assert_eq!(sent.unwrap()["id"], "x1");
        assert_eq!(asked, ["put 0-249/250 250", "put */250 0", "put 0-249/250 250", "put */250 0"]);
    }

    /// The sign-in runs out while a file goes up: the link is made with a new one. One that lasts is used again.
    #[test]
    fn a_long_upload_signs_in_again() {
        let file = vec![b'a'; 4 * 1024 * 1024 + 1];
        crate::outgoing::tests::with_file(&file, |path| {
            for (lasts, second) in [(1, "two"), (3600, "one")] {
                for google in [false, true] {
                    let token = |name: &str| says(200, "", &format!(r#"{{"access_token":"{name}","expires_in":{lasts}}}"#));
                    let (upload, sent) = answers(vec![says(201, "", r#"{"id":"x1"}"#)]);
                    let start = if google { says(200, &format!("Location: {upload}\r\n"), "") } else { says(200, "", &format!(r#"{{"uploadUrl":"{upload}"}}"#)) };
                    let mut list = vec![token("one"), start, token("two"), says(200, "", r#"{"link":{"webUrl":"https://example.test/x1"}}"#)];
                    if second == "one" {
                        list.remove(2);
                    }
                    let (at, asked) = answers(list);
                    let pass = Pass::new(|| granted(&ok(200, &answer(post(&at).send("token please"))?.1, "signing in")?));
                    let file = Outgoing::open(path, &Way::new()).unwrap();
                    let done = if google { google_drive_at(&at, &pass, &file) } else { onedrive_at(&at, &pass, &file) };
                    assert_eq!(done.unwrap().1, "x1");
                    let used: Vec<_> = asked.join().unwrap().iter().filter_map(|r| Some(r.split_once("authorization: bearer ")?.1.lines().next()?.to_string())).collect();
                    assert_eq!(used, ["one", second], "google: {google}");
                    let sent = sent.join().unwrap();
                    assert!(!sent[0].contains("bearer") && sent[0].contains("content-range: bytes 0-4194304/4194305"));
                }
            }
        });
    }

    #[test]
    fn an_upload_that_cannot_go_on_ends() {
        let next = says(200, "", r#"{"nextExpectedRanges":["0-"]}"#);
        let busy = says(503, "", "busy");
        // Busy for good, refused, forgotten on the way, and forgotten after the last piece.
        let (sent, asked) = pieces_to(100, &[0, 0], onedrive_has, &[busy.clone(), next.clone(), busy.clone(), next.clone(), busy.clone()]);
        assert!(sent.unwrap_err().contains("503 busy") && asked.len() == 5);
        let (sent, asked) = pieces_to(100, &[0, 0], onedrive_has, &[says(403, "", "no")]);
        assert!(sent.unwrap_err().contains("403 no") && asked.len() == 1);
        let (sent, _) = pieces_to(100, &[0, 0], onedrive_has, &[busy.clone(), says(404, "", "")]);
        assert!(!sent.unwrap_err().contains("may be there"));
        let (sent, _) = pieces_to(250, &[0, 0], onedrive_has, &[String::new(), says(404, "", "")]);
        assert!(sent.unwrap_err().contains("may be there all the same"));
        // Stopped: nothing is sent again.
        let sent = crate::outgoing::tests::with_file(b"12345", |path| in_pieces(&Outgoing::open(path, &crate::outgoing::tests::stopped()).unwrap(), "http://127.0.0.1:9/", 5, &[60], google_has));
        assert_eq!(sent.unwrap_err(), "stopped");
    }

    #[test]
    fn file_names_fit_in_a_header() {
        let name = r#"{"path":"/Skjermbilde på \u{1F600}.png"}"#.replace("\\u{1F600}", "\u{1F600}");
        let sent = ascii(&name);
        assert!(sent.is_ascii() && sent.contains("p\\u00e5 \\ud83d\\ude00"), "{sent}");
        let read = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
        assert_eq!(read(&sent), read(&name));
    }

    #[test]
    fn only_a_yes_is_deleted() {
        assert!(gone("OneDrive", 204, "").is_ok() && gone("Dropbox", 200, "{}").is_ok());
        assert!(gone("Google Drive", 404, "").unwrap_err().contains("another account"));
        assert!(gone("Dropbox", 409, r#"{"error_summary":"path_lookup/not_found/.."}"#).unwrap_err().contains("another account"));
        assert!(gone("Dropbox", 409, r#"{"error_summary":"path_write/no_write_permission/"}"#).is_err());
    }

    #[test]
    fn pieces() {
        // RFC 7636's example: this verifier has this challenge.
        use sha2::Digest;
        assert_eq!(b64url(&sha2::Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(enc("http://localhost:53682/"), "http%3A%2F%2Flocalhost%3A53682%2F");
        assert_eq!(dec("a%20b+c%2F"), "a b c/");
        let v = random(64);
        assert_eq!(v.len(), 64);
        assert_ne!(v, random(64));
    }
}
