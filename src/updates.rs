//! Checking for a newer Sharecrab:
//! ask GitHub's public API for the project's releases (api.github.com/repos/<owner>/<repo>/releases)
//! and offer the newest one (pre-releases are test versions, only taken with "Take
//! test versions too") when it isn't this program's version and was published after this program was
//! built. (Each system only sees its own file of a release, see `install::SETUP`.) Only that request is
//! made: GitHub sees an ordinary visit from this PC with "Sharecrab/<version>" as the program name, nothing else is sent. Downloading happens only
//! when the person says so, or by itself with "Download updates automatically" on: the setup is downloaded in the background and checked against the release's SHA-256.
//! It's installed only when the person chooses Install now (settings and pictures stay).

use crate::faults::{self, Code};
use crate::fetch;
use crate::os::files;
use crate::savefile::{when_free, SHORT_WAIT};
use crate::sums::{expected_sha256, sha256_of};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    /// The release's setup program, when it has one.
    pub setup: Option<String>,
    /// Its SHA-256 fingerprint file ("<setup>.sha256"), when the release has one.
    pub checksum: Option<String>,
    pub notes: String,
    pub prerelease: bool,
    /// When it was published ("2026-12-02T20:38:58Z"; such times sort as text).
    pub published: String,
}

/// When this program was built (UTC, the same form as GitHub's times).
pub const BUILT_AT: &str = match option_env!("SHARECRAB_BUILT_AT") {
    Some(t) => t,
    None => "",
};

/// This program's own SHA-256.
pub fn own_sha256() -> &'static str {
    static OWN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OWN.get_or_init(|| crate::sys::files::own_program().ok().and_then(|p| sha256_of(&p).ok()).unwrap_or_default())
}

/// This version's release notes, as the publisher made them from the commits' Changelog lines
/// (none in a build it didn't make).
pub const NOTES: Option<&str> = option_env!("SHARECRAB_NOTES");

/// What a version brought, read from its release notes: the one big change, then each change with
/// its group (New, Changes or Fixes), the commit links taken off.
#[derive(Debug, Default, PartialEq)]
pub struct WhatsNew {
    pub highlight: Option<String>,
    pub changes: Vec<(&'static str, String)>,
}

pub fn whats_new(md: &str) -> WhatsNew {
    let mut w = WhatsNew::default();
    let mut group = None;
    for l in md.lines().map(str::trim) {
        if let Some(h) = l.strip_prefix("### ") {
            group = ["New", "Changes", "Fixes"].into_iter().find(|g| *g == h.trim());
        } else if l.starts_with('#') {
            group = None;
        } else if let Some(h) = l.strip_prefix("**").and_then(|h| h.strip_suffix("**")).filter(|_| w.changes.is_empty() && group.is_none()) {
            w.highlight = Some(h.to_string());
        } else if let (Some(g), Some(item)) = (group, l.strip_prefix("- ")) {
            // "Text ([1a2b3c4](link), [5d6e7f8](link))": the links are for GitHub, not for here.
            let text = item.rfind(" ([").filter(|_| item.ends_with(')')).map_or(item, |i| &item[..i]);
            w.changes.push((g, text.to_string()));
        }
    }
    w
}

/// `v` is the version this program was built as, or the release it came from. (The program is packed in its
/// setup, so the setup's fingerprint can't tell.)
fn is_this_version(v: &str) -> bool {
    v == crate::VERSION.trim_start_matches(['v', 'V']) || v == shown_version()
}

/// `r` is a newer Sharecrab than this one (`own`): no older version, not this very one, and published
/// after this program was built.
pub fn is_newer(r: &Release, own: &str, built_at: &str) -> bool {
    !newer(own, &r.version) && !is_this_version(&r.version) && r.published.as_str() > built_at
}

/// The repository releases come from: the one the program was built for (Cargo.toml's
/// `repository`, or the one the GitHub build named). It can't be changed in the program, so an
/// update is always the maker's own release, checked against its SHA-256.
pub fn repository(_s: &crate::settings::Settings) -> Option<String> {
    let built = option_env!("SHARECRAB_REPO").filter(|r| !r.trim().is_empty()).unwrap_or(env!("CARGO_PKG_REPOSITORY"));
    let r = built.to_string();
    let r = r.trim_start_matches("https://github.com/").trim_end_matches('/').to_string();
    (r.split('/').count() == 2 && !r.starts_with('/') && !r.ends_with('/')).then_some(r)
}

/// "v1.2.3" / "1.2" as numbers.
fn numbers(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse::<u64>().ok()).collect()
}

/// The test-version part of a version: "0.2.0-beta3" → "beta3", "1.0" → "".
fn pre_part(v: &str) -> String {
    v.trim().trim_start_matches(['v', 'V']).split_once('-').map(|(_, p)| p.split('+').next().unwrap_or("").to_ascii_lowercase()).unwrap_or_default()
}

/// "beta12.3" → [Text("beta"), Num(12), Num(3)], to put test versions in order (alpha < beta < rc,
/// beta2 < beta10).
fn pre_tokens(p: &str) -> Vec<Result<u64, String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut Vec<Result<u64, String>>| {
        if !cur.is_empty() {
            out.push(cur.parse::<u64>().map_err(|_| cur.clone()));
            cur.clear();
        }
    };
    for c in p.chars() {
        if !c.is_ascii_alphanumeric() {
            flush(&mut cur, &mut out);
        } else if cur.chars().last().is_some_and(|l| l.is_ascii_digit() != c.is_ascii_digit()) {
            flush(&mut cur, &mut out);
            cur.push(c);
        } else {
            cur.push(c);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// `a` is newer than `b`: the numbers first; with the same numbers a release is newer than its
/// test versions, and test versions are in order (0.2.0-beta1 < 0.2.0-beta2 < 0.2.0-rc1 < 0.2.0).
pub fn newer(a: &str, b: &str) -> bool {
    let (x, y) = (numbers(a), numbers(b));
    for i in 0..x.len().max(y.len()) {
        let (p, q) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if p != q {
            return p > q;
        }
    }
    let (pa, pb) = (pre_part(a), pre_part(b));
    match (pa.is_empty(), pb.is_empty()) {
        (true, true) => false,
        (true, false) => true,
        (false, true) => false,
        (false, false) => {
            let (ta, tb) = (pre_tokens(&pa), pre_tokens(&pb));
            for i in 0..ta.len().max(tb.len()) {
                let ord = match (ta.get(i), tb.get(i)) {
                    (Some(Ok(m)), Some(Ok(n))) => m.cmp(n),
                    (Some(Err(m)), Some(Err(n))) => m.cmp(n),
                    (Some(Ok(_)), Some(Err(_))) => std::cmp::Ordering::Less,
                    (Some(Err(_)), Some(Ok(_))) => std::cmp::Ordering::Greater,
                    (Some(_), None) => std::cmp::Ordering::Greater,
                    (None, Some(_)) => std::cmp::Ordering::Less,
                    (None, None) => std::cmp::Ordering::Equal,
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord == std::cmp::Ordering::Greater;
                }
            }
            false
        }
    }
}

/// Two releases, each a version and a date, in order: the date counts only for one version.
fn in_order(a: (&str, &str), b: (&str, &str)) -> std::cmp::Ordering {
    newer(a.0, b.0).cmp(&newer(b.0, a.0)).then(a.1.cmp(b.1))
}

/// The setup for this PC (and its .sha256) among a release's files: (lower-case name, address).
/// The first of `install::SETUP_ENDS` that there is. Adapted from ShareX (GitHubUpdateChecker),
/// changed for Rust.
fn pick_setup(assets: &[(String, String)]) -> (Option<String>, Option<String>) {
    let pick = |end: &str| assets.iter().find(|(n, _)| n.ends_with(end)).map(|(_, u)| u.clone());
    let setup = crate::install::SETUP_ENDS.iter().find_map(|end| pick(end));
    let checksum = setup.as_ref().and_then(|u| {
        let name = u.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        pick(&format!("{name}.sha256"))
    });
    (setup, checksum)
}

fn release_from(v: &serde_json::Value) -> Option<Release> {
    let tag = v["tag_name"].as_str()?;
    let assets: Vec<(String, String)> = v["assets"]
        .as_array()
        .map(|list| list.iter().filter_map(|a| Some((a["name"].as_str()?.to_ascii_lowercase(), a["browser_download_url"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let (setup, checksum) = pick_setup(&assets);
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        page: v["html_url"].as_str().unwrap_or("").to_string(),
        setup,
        checksum,
        notes: v["body"].as_str().unwrap_or("").chars().take(4000).collect(),
        prerelease: v["prerelease"].as_bool().unwrap_or(false),
        published: v["published_at"].as_str().or(v["created_at"].as_str()).unwrap_or("").to_string(),
    })
}

/// What a check found.
#[derive(Debug)]
pub enum Found {
    /// A newer Sharecrab.
    Newer(Release),
    /// Nothing newer: `newest` is the most recent release looked at (its tag), and whether
    /// it is this very program.
    UpToDate { newest: String, this_one: bool },
    /// No release (only test versions, or nothing): `newer_test` is a test version newer than
    /// this program, which "Take test versions too" would get.
    NoRelease { newer_test: Option<String> },
}

impl Found {
    /// The version to update to.
    fn offered(&self) -> Option<&str> {
        if let Found::Newer(r) = self { Some(&r.version) } else { None }
    }

    /// What it means, in words, for the About page (which version this is shows on the card above).
    pub fn note(&self) -> String {
        match self {
            Found::Newer(r) => format!("Version {} is available.", r.version),
            Found::NoRelease { newer_test: Some(v) } => format!("There are no new releases on GitHub. Test version {v} is newer: switch on \"Take test versions too\" to get it."),
            Found::UpToDate { .. } | Found::NoRelease { newer_test: None } => "There are no new releases on GitHub.".into(),
        }
    }
}

/// The most recent release of `repo` (test versions too when `pre`). None: there is none yet.
pub fn latest(repo: &str, pre: bool) -> Result<Option<Release>, String> {
    let agent = check_agent();
    match from_api(agent, repo, pre) {
        Ok(r) => Ok(r),
        Err(Api::NotFound) => Err(format!("the GitHub repository {repo} wasn't found (is it public?)")),
        // GitHub allows 60 API questions an hour from one internet connection: when they're used
        // up (or the API fails), the public release pages answer the same question.
        Err(Api::Other(e)) => {
            crate::applog::line(&format!("GitHub API: {e}; reading the release pages instead."));
            from_pages(agent, repo, pre).map_err(|p| format!("{e}, and the release pages couldn't be read ({p})"))
        }
    }
}

/// One connection setup for every check (made once: building it costs more than the check).
fn check_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().new_agent())
}

enum Api {
    NotFound,
    Other(String),
}

fn agent_name() -> String {
    format!("Sharecrab/{}", crate::VERSION)
}

/// A page as text (200 only).
fn get_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let mut resp = crate::cloud::get(agent, url, &[("User-Agent", &agent_name())]).map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        200 => resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().map_err(|e| e.to_string()),
        s => Err(format!("{url} answered {s}")),
    }
}

/// The API's last answer is kept with its ETag: when nothing changed, GitHub answers 304 and
/// doesn't send it again (it still counts as one of the 60 questions an hour).
fn api_cache() -> PathBuf {
    folder().parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir).join("releases-cache.json")
}

fn from_api(agent: &ureq::Agent, repo: &str, pre: bool) -> Result<Option<Release>, Api> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=100");
    let cache: serde_json::Value = std::fs::read_to_string(api_cache()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let cached = (cache["url"].as_str() == Some(url.as_str())).then(|| (cache["etag"].as_str().unwrap_or(""), cache["body"].as_str().unwrap_or("")));
    let name = agent_name();
    let mut headers = vec![("User-Agent", name.as_str()), ("Accept", "application/vnd.github+json")];
    if let Some((etag, _)) = cached.filter(|(e, b)| !e.is_empty() && !b.is_empty()) {
        headers.push(("If-None-Match", etag));
    }
    let mut resp = crate::cloud::get(agent, &url, &headers).map_err(|e| Api::Other(e.to_string()))?;
    let status = resp.status().as_u16();
    let header = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = match status {
        304 => cached.map(|(_, b)| b.to_string()).ok_or_else(|| Api::Other("GitHub answered 304 without a kept answer".into()))?,
        200 => {
            let etag = header("etag").unwrap_or_default();
            let body = resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().map_err(|e| Api::Other(e.to_string()))?;
            let _ = std::fs::create_dir_all(api_cache().parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(api_cache(), serde_json::json!({"url": url, "etag": etag, "body": body}).to_string());
            body
        }
        404 => return Err(Api::NotFound),
        403 | 429 if header("x-ratelimit-remaining").as_deref() == Some("0") || status == 429 => {
            return Err(Api::Other("GitHub's limit of 60 checks an hour from this internet connection is used up".into()))
        }
        s => return Err(Api::Other(format!("GitHub answered {s}"))),
    };
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| Api::Other(e.to_string()))?;
    Ok(newest_of(&v, pre))
}

/// "&lt;p&gt;Hi&lt;br&gt;there" → "Hi\nthere": the HTML of a feed entry as the Markdown it was made from.
fn html_text(s: &str) -> String {
    let plain = |s: &str| s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    let s = plain(s);
    // GitHub writes a line break as "<br>" plus the newline itself: one line break.
    let s = s.replace("\r\n", "\n").replace("<br>\n", "\n").replace("<br>", "\n").replace("<br/>", "\n").replace("</p>", "\n");
    let mut out = String::new();
    let mut link = String::new();
    // The lists open here, with the number of their last item (none: dots), and inside a code block?
    let (mut lists, mut block) = (Vec::<Option<usize>>::new(), false);
    for (i, part) in s.split('<').enumerate() {
        let (tag, text) = if i == 0 { ("", part) } else { part.split_once('>').unwrap_or((part, "")) };
        match tag.split_whitespace().next().unwrap_or("") {
            "h1" | "h2" => out += "## ",
            "h3" | "h4" | "h5" | "h6" => out += "### ",
            "strong" | "/strong" | "b" | "/b" => out += "**",
            "pre" | "/pre" => {
                block = tag.starts_with("pre");
                out += "\n```\n";
            }
            "code" | "/code" if !block => out.push('`'),
            "ul" => lists.push(None),
            "ol" => lists.push(Some(0)),
            "/ul" | "/ol" => {
                lists.pop();
            }
            "li" => {
                out += &"  ".repeat(lists.len().saturating_sub(1));
                match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        out += &format!("{n}. ");
                    }
                    _ => out += "- ",
                }
            }
            "a" => {
                link = between(tag, "href=\"", "\"").unwrap_or("").to_string();
                out.push('[');
            }
            "/a" => out += &format!("]({link})"),
            _ => {}
        }
        // A list item can hold a paragraph, which starts on a line of its own.
        out += if out.ends_with("- ") || out.ends_with(". ") && text.trim().is_empty() { text.trim_start() } else { text };
    }
    plain(out.trim())
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(&s[i..j])
}

/// The releases in GitHub's releases.atom feed: (tag, when, notes), the newest version first.
/// (`when` is its last change: a file taken off an old release makes that the latest.)
fn feed_entries(feed: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = feed
        .split("<entry>")
        .skip(1)
        .filter_map(|e| {
            let tag = between(e, "<id>", "</id>")?.rsplit('/').next()?.to_string();
            let when = between(e, "<updated>", "</updated>").unwrap_or("").to_string();
            let notes = e.find("<content").and_then(|i| between(&e[i..], ">", "</content>")).map(html_text).unwrap_or_default();
            Some((tag, when, notes))
        })
        .collect();
    out.sort_by(|a, b| in_order((&b.0, &b.1), (&a.0, &a.1)));
    out
}

/// The files of a release, from its expanded_assets page: (lower-case name, download address).
fn page_assets(html: &str, repo: &str, tag: &str) -> Vec<(String, String)> {
    let mark = format!("/{repo}/releases/download/{tag}/");
    let mut out: Vec<(String, String)> = Vec::new();
    for part in html.split(&mark).skip(1) {
        let name: String = part.chars().take_while(|c| !matches!(c, '"' | '\'' | '<' | '>' | ' ')).collect();
        if !name.is_empty() && !out.iter().any(|(n, _)| *n == name.to_ascii_lowercase()) {
            out.push((name.to_ascii_lowercase(), format!("https://github.com{mark}{name}")));
        }
    }
    out
}

/// The same answer from GitHub's public pages (no hourly limit): the feed for the releases and
/// their times, each release's page for whether it's a pre-release, and its file list.
fn from_pages(agent: &ureq::Agent, repo: &str, pre: bool) -> Result<Option<Release>, String> {
    let feed = get_text(agent, &format!("https://github.com/{repo}/releases.atom"))?;
    let entries = feed_entries(&feed);
    let mut tests = 0;
    for (tag, when, notes) in entries.iter().take(10).cloned() {
        let page_url = format!("https://github.com/{repo}/releases/tag/{tag}");
        let page = get_text(agent, &page_url)?;
        let prerelease = page.contains(">Pre-release</span>");
        if prerelease && !pre {
            tests += 1;
            continue;
        }
        let files = get_text(agent, &format!("https://github.com/{repo}/releases/expanded_assets/{tag}"))?;
        let (setup, checksum) = pick_setup(&page_assets(&files, repo, &tag));
        // Made for another system only.
        if setup.is_none() {
            continue;
        }
        return Ok(Some(Release { version: tag.trim_start_matches(['v', 'V']).to_string(), page: page_url, setup, checksum, notes, prerelease, published: when }));
    }
    // (The feed holds no more than ten: a release can be behind them.)
    if tests >= 10 {
        return Err("only test versions among the newest ten".into());
    }
    Ok(None)
}

/// The newest release of a list that has a file for this system: drafts left out,
/// pre-releases (test versions) only when `pre`.
fn newest_of(list: &serde_json::Value, pre: bool) -> Option<Release> {
    list.as_array()?
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter_map(release_from)
        .filter(|r| r.setup.is_some() && (pre || !r.prerelease))
        .max_by(|a, b| in_order((&a.version, &a.published), (&b.version, &b.published)))
}

/// Is there a newer release than this program?
pub fn check(s: &crate::settings::Settings) -> Result<Found, String> {
    let repo = repository(s).ok_or("no GitHub repository set (Settings \u{203A} Updates)")?;
    let version = shown_version();
    Ok(match latest(&repo, s.check_prerelease)? {
        Some(r) if is_newer(&r, &version, BUILT_AT) => Found::Newer(r),
        Some(r) => Found::UpToDate { this_one: is_this_version(&r.version), newest: r.version },
        None => {
            let t = if s.check_prerelease { None } else { latest(&repo, true)? };
            Found::NoRelease { newer_test: t.filter(|r| is_newer(r, &version, BUILT_AT)).map(|r| r.version) }
        }
    })
}

/// This copy can update itself: it's the installed release build (the builder's DevSharecrab and
/// copies run from elsewhere only say that there's a new version).
pub fn can_self_update() -> bool {
    !cfg!(debug_assertions) && crate::install::is_installed_copy()
}

/// Look for a newer release and say what was found; with automatic updates on, download it to be
/// installed when the person chooses Install now.
/// `background`: the hourly check, which may download by itself ("Download updates
/// automatically"); a check asked for by hand only looks, and the button then offers Download and
/// install (with its filling bar).
pub fn look(shared: &crate::tasks::Shared, background: bool) {
    use crate::tasks::Event;
    let s = shared.settings();
    let opened = background && OPENED.swap(false, std::sync::atomic::Ordering::SeqCst);
    let found = check(&s);
    if let Ok(found) = &found {
        drop_others(&folder(), found.offered());
    }
    match found {
        Ok(Found::Newer(r)) => {
            crate::applog::line(&format!("Update available: {} ({})", r.version, r.page));
            // Just opened: the question comes at once, and the download goes on meanwhile.
            if opened && can_self_update() && crate::native::wait_until_shown() {
                shared.send(Event::UpdateAvailable(Box::new(r.clone())));
            }
            if background && (s.auto_download_update || s.auto_install_update) && can_self_update() && r.setup.is_some() {
                // Already downloaded and checked this run: nothing to read or download again.
                static READY: crate::locks::Mutex<Option<String>> = crate::locks::Mutex::new(None);
                if READY.lock().ok().is_some_and(|v| v.as_deref() == Some(r.version.as_str())) && same_file(&r, &folder()) != Some(false) {
                    shared.send(Event::UpdateReady(Box::new(r)));
                    return;
                }
                match download(&r, &folder()) {
                    Ok(f) => {
                        if let Ok(mut v) = READY.lock() {
                            *v = Some(r.version.clone());
                        }
                        crate::applog::line(&format!("Update {} downloaded: {}", r.version, f.display()));
                        prepare(&f);
                        shared.send(Event::UpdateReady(Box::new(r)));
                        return;
                    }
                    // (By itself: the question about the update comes all the same.)
                    Err(e) => faults::log(Code::Download, format!("{}: {e}", r.version)),
                }
            }
            shared.send(Event::UpdateAvailable(Box::new(r)));
        }
        Ok(found) => {
            if let Found::UpToDate { newest, this_one: true, .. } = &found {
                remember_release(own_sha256(), newest);
            }
            let note = found.note();
            crate::applog::line(&format!("Update check: {note}"));
            shared.send(Event::NoUpdate(note));
        }
        Err(e) => {
            crate::applog::line(&format!("Update check failed: {e}"));
            shared.send(Event::UpdateStatus(format!("Couldn't check for updates: {e}")));
        }
    }
}

/// The thread that checks, once it runs.
static CHECKER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

/// The person opened Sharecrab: a new version found by the next check is asked about at once. (The
/// hourly check in between never brings the window forward.)
static OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn opened() {
    OPENED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Check now instead of at the next hour: the window was opened.
pub fn check_now() {
    if let Some(t) = CHECKER.get() {
        t.unpark();
    }
}

/// Check soon after start, every hour and when the window opens (check_now). Each check is one
/// small question to GitHub (answered "not modified" when nothing changed), made at background
/// priority so it never competes with what the person is doing.
/// `shown`: started with its window open, so the first check is made right away.
pub fn start(shared: std::sync::Arc<crate::tasks::Shared>, shown: bool) {
    // The builder's test copy (DevSharecrab) never checks by itself: its update window would
    // pop up beside the installed Sharecrab's.
    if cfg!(debug_assertions) || !crate::sys::can_have(crate::sys::Depends::Updates) {
        return;
    }
    if shown {
        opened();
    }
    std::thread::spawn(move || {
        // Background priority (processor, disk and memory) for this thread: a check never shows
        // as a peak beside a game or a recording.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
        let _ = CHECKER.set(std::thread::current());
        // Soon after every start (a fresh start shows the update window when there is one), then
        // every hour.
        std::thread::park_timeout(Duration::from_millis(if shown { 500 } else { 5000 }));
        loop {
            let s = shared.settings();
            if (s.auto_check_update || s.auto_download_update || s.auto_install_update) && repository(&s).is_some() {
                faults::run(Code::Background, || look(&shared, true));
            }
            // At most one check a minute, however often the window opens (GitHub allows 60 an hour).
            std::thread::sleep(Duration::from_secs(60));
            std::thread::park_timeout(Duration::from_secs(3540));
        }
    });
}

/// Held by a Sharecrab that an update started, once its window or its tray icon is there. (Under the shutter
/// that window is still out of sight, and `ANSWERS` waits until it's shown.)
pub const UP: &str = "SharecrabUp";
/// And this one once its window has run for a second.
pub const ANSWERS: &str = "SharecrabAnswers";

/// The update runs: its setup holds this name.
pub fn setup_name() -> String {
    format!("{}Update", crate::APP_NAME)
}

/// What the new version says before it's known to run, kept for the version from before.
pub struct Kept {
    settings: Option<Vec<u8>>,
    release: Option<Vec<u8>>,
}

impl Kept {
    pub fn now() -> Kept {
        Kept { settings: std::fs::read(settings_file()).ok(), release: std::fs::read(release_file()).ok() }
    }

    /// As it was, with the note that the release `setup` couldn't be installed. (Not through
    /// `Settings`: the version from before may write them another way.)
    pub fn put_back(self, setup: &Path) {
        if let Some(b) = self.release {
            let _ = crate::savefile::write_whole(&release_file(), &b);
        }
        let Some(mut s) = self.settings.and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).filter(|s| s.is_object()) else { return };
        s["update_failed"] = release_of_setup(setup).unwrap_or_else(|| crate::VERSION.into()).into();
        s["update_installed"] = serde_json::Value::Null;
        if let Ok(text) = serde_json::to_vec_pretty(&s) {
            let _ = crate::savefile::write_whole(&settings_file(), &text);
        }
    }
}

fn settings_file() -> PathBuf {
    crate::settings::data_dir().join("settings.json")
}

/// The program from the setup `from` is the installed one now: which release it is, and what's new,
/// said when its window opens.
pub fn note_installed(from: &Path) {
    let tag = release_of_setup(from);
    if let Some(tag) = &tag {
        remember_release(own_sha256(), tag);
    }
    let mut s = crate::settings::Settings::load();
    s.update_installed = Some(tag.unwrap_or_else(|| crate::VERSION.into()));
    s.update_failed = None;
    s.save();
}

/// After a start: once no setup runs any more, what an update left goes.
pub fn tidy() {
    if !can_self_update() {
        return;
    }
    // (A setup that still runs can't be deleted. Its fingerprint is gone already: see `clear`.)
    let left: Vec<PathBuf> = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| is_left(f)).collect();
    std::thread::spawn(move || {
        for _ in 0..600 {
            if !held(&setup_name()) {
                for f in left.iter().filter(|f| is_left(f)) {
                    // (The setup itself still puts away what it unpacked.)
                    let _ = sharecrab_swap::insist(|| std::fs::remove_file(f));
                }
                // (The version from before is deleted only once this one has run for a while.)
                std::thread::sleep(Duration::from_secs(10));
                crate::install::finish_update();
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// A setup without its fingerprint: nothing installs it.
fn is_left(f: &Path) -> bool {
    f.to_string_lossy().ends_with(crate::install::SETUP.1) && !PathBuf::from(format!("{}.sha256", f.display())).exists()
}

/// Which GitHub release this program is, once known: "<sha256> <tag>" in
/// release.txt beside `folder`, written when an update installs (its file is named after
/// the tag) or when a check finds the newest release is this very program.
fn release_file() -> PathBuf {
    folder().parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir).join("release.txt")
}

/// Remember that the program with fingerprint `sha` is release `tag`.
pub fn remember_release(sha: &str, tag: &str) {
    let f = release_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, format!("{sha} {tag}"));
}

/// The release in a "<sha256> <tag>" note, when it's about the program with fingerprint `own`.
fn release_in(note: &str, own: &str) -> Option<String> {
    let (sha, tag) = note.trim().split_once(' ')?;
    (sha.eq_ignore_ascii_case(own) && !tag.trim().is_empty()).then(|| tag.trim().to_string())
}

/// The version to show: this program's GitHub release when known ("0.1-beta3"), else the
/// version it was built as.
pub fn shown_version() -> String {
    std::fs::read_to_string(release_file()).ok().and_then(|n| release_in(&n, own_sha256())).unwrap_or_else(|| crate::VERSION.to_string())
}

/// The release a setup file is, from its name ("Sharecrab-Setup-0.1-beta3.exe" → "0.1-beta3").
pub fn release_of_setup(p: &Path) -> Option<String> {
    version_of(&p.file_name()?.to_string_lossy())
}

/// Where downloaded updates wait for Install now.
pub fn folder() -> PathBuf {
    crate::sys::files::program_folder().join("Updates")
}

/// The name of a version's downloaded setup: "0.1-beta2" → "Sharecrab-Setup-0.1-beta2.exe".
fn setup_file(version: &str) -> String {
    let (start, end) = crate::install::SETUP;
    format!("{start}{version}{end}")
}

/// "Sharecrab-Setup-0.1-beta2.exe" → "0.1-beta2".
fn version_of(name: &str) -> Option<String> {
    let (start, end) = crate::install::SETUP;
    name.strip_prefix(start)?.strip_suffix(end).filter(|v| !v.is_empty()).map(Into::into)
}

/// What has arrived of a setup, until it is whole. It bears the fingerprint that the whole file must have, so a
/// release that is made again under its old name doesn't go on in the older one's.
fn part_file(version: &str, sum: &str) -> String {
    format!("{}.{sum}.part", setup_file(version))
}

/// The version whose part this is.
fn part_of(name: &str) -> Option<String> {
    version_of(name.strip_suffix(".part")?.rsplit_once('.')?.0)
}

/// Delete the files with such names.
fn drop_files(dir: &Path, goes: impl Fn(&str) -> bool) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if goes(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Every downloaded setup goes, with its fingerprint and what has arrived of one.
#[cfg(any(windows, test))]
pub fn remove_downloads(dir: &Path) {
    drop_files(dir, |name| part_of(name).or_else(|| version_of(name.strip_suffix(".sha256").unwrap_or(name))).is_some());
}

/// The downloaded update waiting to be installed, if there is one: intact (checked again against
/// the fingerprint saved with it; a changed file is thrown away) and not this very program. The
/// newest version wins; of one version, the latest download.
pub fn pending_in(dir: &Path, own: &str) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf, std::time::SystemTime)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(v) = version_of(&name) else { continue };
        let f = e.path();
        let sum = std::fs::read_to_string(dir.join(format!("{name}.sha256"))).ok().and_then(|t| expected_sha256(&t));
        if sum.is_none() || sha256_of(&f).ok() != sum {
            let _ = std::fs::remove_file(&f);
            continue;
        }
        if is_this_version(&v) || newer(own, &v) {
            continue;
        }
        let when = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().is_none_or(|b| newer(&v, &b.0) || !newer(&b.0, &v) && when > b.2) {
            best = Some((v, f, when));
        }
    }
    best.map(|(v, f, _)| (v, f))
}

pub fn pending() -> Option<String> {
    // (Not between a new setup and its fingerprint. `shown_version` reads the whole program: only for a setup.)
    let _one = CHOOSING.lock();
    std::fs::read_dir(folder()).ok()?.flatten().find(|e| version_of(&e.file_name().to_string_lossy()).is_some())?;
    can_self_update().then(|| pending_in(&folder(), &shown_version()).map(|(v, _)| v)).flatten()
}

/// Held while a downloaded setup is saved, chosen or started, and while older ones are deleted.
static CHOOSING: crate::locks::Mutex<()> = crate::locks::Mutex::new(());

/// Delete the downloaded setups of other releases than `version`: its setup is here now, or it's the only one
/// that is still offered (none: a release can be taken back). (Windows
/// keeps one that runs. Its fingerprint stays with it, and the next download tries again.)
fn drop_others(dir: &Path, version: Option<&str>) {
    let _one = CHOOSING.lock();
    if STARTED.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    drop_files(dir, |file| part_of(file).is_some_and(|v| Some(v.as_str()) != version));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let setup = name.strip_suffix(".sha256").unwrap_or(&name);
        if version_of(setup).is_none_or(|v| Some(v.as_str()) == version) {
            continue;
        }
        let f = dir.join(setup);
        if std::fs::remove_file(&f).is_ok() || !f.exists() {
            let _ = std::fs::remove_file(dir.join(format!("{setup}.sha256")));
        }
    }
}

/// Empty the updates folder (after an update ran, whether it worked or not).
pub fn clear() {
    if let Ok(list) = std::fs::read_dir(folder()) {
        for e in list.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Held by a Sharecrab that was asked to exit and still finishes a recording, a capture or an upload.
pub const FINISHING: &str = "SharecrabFinishing";
/// Seconds that it gets. (A capture, a recording and the work after them may take 3 minutes each.)
pub const FINISHING_TAKES: u64 = 550;

pub use crate::sys::once::{held, only_setup};

static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The update was started, and its setup hasn't stopped.
pub fn started() -> bool {
    STARTED.load(std::sync::atomic::Ordering::SeqCst)
}

/// The setup stopped before it was done: the update can be started again.
pub fn stopped() {
    STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Have the downloaded setup put its program beside this one and try it, so that the update itself is
/// only a swap. Not done: the update does it.
pub fn prepare(setup: &Path) {
    let _one = PREPARING.lock();
    let mut cmd = match crate::install::starts(setup) {
        Ok(cmd) => cmd,
        Err(e) => return crate::applog::line(&format!("Error: the update can't be opened: {e}")),
    };
    cmd.arg("--prepare");
    // Nobody waits for it.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, windows_sys::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS);
    let why = match cmd.stderr(std::process::Stdio::piped()).output() {
        Ok(done) if done.status.success() => return crate::applog::line("The update is ready beside this version"),
        Ok(done) => String::from_utf8_lossy(&done.stderr).trim().to_string(),
        Err(e) => e.to_string(),
    };
    crate::applog::line(&format!("The update isn't ready beside this version yet: {why}"));
}

static PREPARING: crate::locks::Mutex<()> = crate::locks::Mutex::new(());

/// The new version is just being put beside this one: starting the update would wait for it.
pub fn preparing() -> bool {
    matches!(PREPARING.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// Why no waiting update was started.
pub enum NotStarted {
    /// It isn't offered any more: its release was taken back. A newer one can be there instead.
    Gone(Option<Box<Release>>),
    /// It can't be known now if it's still offered.
    Unknown,
    /// Its setup runs already.
    Already,
    Failed,
}

/// The last question whether the waiting update is still offered: when, and the version that is.
static ASKED: crate::locks::Mutex<Option<(std::time::Instant, Option<String>)>> = crate::locks::Mutex::new(None);

/// A silent update that got no answer asks again only after a while.
pub fn asked_a_moment_ago() -> bool {
    ASKED.lock().is_ok_and(|a| a.as_ref().is_some_and(|(at, still)| still.is_none() && at.elapsed() < Duration::from_secs(600)))
}

/// GitHub has just said that it still offers this version.
pub fn surely_offered(version: &str) -> bool {
    ASKED.lock().is_ok_and(|a| a.as_ref().is_some_and(|(at, still)| still.as_deref() == Some(version) && at.elapsed() < Duration::from_secs(60)))
}

/// Ask GitHub if it still offers this version, and the very file that was downloaded: what it doesn't goes.
pub fn still_offered(shared: &crate::tasks::Shared, version: &str) -> Result<(), NotStarted> {
    let said = match check(&shared.settings()) {
        Ok(found) => {
            drop_others(&folder(), found.offered());
            match found {
                Found::Newer(r) => match same_file(&r, &folder()).filter(|_| r.version == version) {
                    Some(true) => Ok(()),
                    None if r.version == version => Err(NotStarted::Unknown),
                    _ => Err(NotStarted::Gone(Some(Box::new(r)))),
                },
                _ => Err(NotStarted::Gone(None)),
            }
        }
        Err(e) => {
            faults::log(Code::Update, format!("is it still offered? {e}"));
            Err(NotStarted::Unknown)
        }
    };
    if let Ok(mut asked) = ASKED.lock() {
        *asked = match &said {
            Err(NotStarted::Gone(None)) => None,
            said => Some((std::time::Instant::now(), said.is_ok().then(|| version.to_string()))),
        };
    }
    said
}

/// The downloaded setup is the one that the release has now: a release can be made again under its old name. Else
/// it's deleted. None: no answer.
fn same_file(r: &Release, dir: &Path) -> Option<bool> {
    let name = setup_file(&r.version);
    let saved = dir.join(format!("{name}.sha256"));
    let Some(here) = std::fs::read_to_string(&saved).ok().and_then(|t| expected_sha256(&t)).filter(|_| dir.join(&name).is_file()) else { return Some(false) };
    let there = expected_sha256(&get_text(check_agent(), r.checksum.as_ref()?).ok()?)?;
    if here == there {
        return Some(true);
    }
    let _one = CHOOSING.lock();
    // (Its fingerprint first: without it, nothing installs the setup.)
    let _ = std::fs::remove_file(saved);
    let _ = std::fs::remove_file(dir.join(name));
    Some(false)
}

/// Start the waiting update to this version, once: it closes this copy and starts the new one.
/// `silent`: installed by itself while in the tray; Sharecrab starts again in the tray.
pub fn apply_pending(version: &str, silent: bool) -> Result<std::process::Child, NotStarted> {
    if !can_self_update() {
        return Err(NotStarted::Gone(None));
    }
    let _ready = PREPARING.lock();
    let _one = CHOOSING.lock();
    // "Install now" hides the window while its setup starts: that is no quiet moment for a second one.
    if started() {
        return Err(NotStarted::Already);
    }
    let (v, f) = pending_in(&folder(), &shown_version()).filter(|(v, _)| v == version).ok_or(NotStarted::Gone(None))?;
    let setup = crate::install::starts(&f).and_then(|mut cmd| {
        cmd.arg("--update");
        if silent {
            cmd.arg("--tray");
        }
        cmd.spawn().map_err(|e| e.to_string())
    });
    STARTED.store(setup.is_ok(), std::sync::atomic::Ordering::SeqCst);
    crate::applog::line(&match &setup {
        Ok(_) => format!("Update {v}: installing"),
        Err(e) => format!("Update {v}: couldn't start its setup: {e}"),
    });
    setup.map_err(|_| NotStarted::Failed)
}

/// The download under way, for the About page's filling bar: its version, bytes so far and the
/// whole size (0 when GitHub doesn't say).
static DOWNLOADING: crate::locks::Mutex<Option<String>> = crate::locks::Mutex::new(None);
static DOWNLOAD_DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DOWNLOAD_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The update being downloaded and how far along it is (0..1; None while the size is unknown).
pub fn progress() -> Option<(String, Option<f32>)> {
    use std::sync::atomic::Ordering::Relaxed;
    let v = DOWNLOADING.lock().ok()?.clone()?;
    let (done, total) = (DOWNLOAD_DONE.load(Relaxed), DOWNLOAD_TOTAL.load(Relaxed));
    Some((v, (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0) as f32)))
}

/// A download 70% along, for an off-screen picture of the About page (the check's previews).
pub fn preview_progress(f: f32) {
    std::mem::forget(Downloading::start("0.1-beta8", 1000));
    DOWNLOAD_DONE.store((f * 1000.0) as u64, std::sync::atomic::Ordering::Relaxed);
}

/// Clears the download's progress however the download ends.
struct Downloading;
impl Downloading {
    fn start(version: &str, total: u64) -> Downloading {
        DOWNLOAD_DONE.store(0, std::sync::atomic::Ordering::Relaxed);
        DOWNLOAD_TOTAL.store(total, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut g) = DOWNLOADING.lock() {
            *g = Some(version.to_string());
        }
        Downloading
    }
}
impl Drop for Downloading {
    fn drop(&mut self) {
        if let Ok(mut g) = DOWNLOADING.lock() {
            *g = None;
        }
    }
}

/// The most that a setup can have.
const LARGEST: u64 = 500 << 20;

/// Why the file is no setup, or not the very one that the release names. None: it is.
fn refused(file: &Path, want: &str) -> std::io::Result<Option<String>> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(file)?.take(4096).read_to_end(&mut start)?;
    if start.len() < 4096 || !start.starts_with(crate::install::SETUP_STARTS) {
        return Ok(Some(crate::install::NO_SETUP.into()));
    }
    let got = sha256_of(file)?;
    Ok((got != want).then(|| format!("the download doesn't match the release's SHA-256 fingerprint (got {got}, expected {want}); nothing was started")))
}

/// Download the release's setup into the temp folder and start it (it shows its install window).
#[cfg(windows)]
pub fn download_and_run(r: &Release) -> Result<(), String> {
    let to = download(r, &std::env::temp_dir())?;
    std::process::Command::new(&to).spawn().map_err(|e| e.to_string())?;
    crate::applog::line(&format!("Update {} downloaded and started: {}", r.version, to.display()));
    Ok(())
}

/// Download the release's setup into `dir` (`setup_file`), checked against the
/// release's SHA-256, with that fingerprint saved beside it. Already there and intact: kept. Broken off before,
/// also by an earlier start of Sharecrab: it goes on from there.
pub fn download(r: &Release, dir: &Path) -> Result<PathBuf, String> {
    // (It may take hours, and ends only when nothing arrives.)
    download_through(crate::cloud::agent(), r, dir)
}

fn download_through(agent: &ureq::Agent, r: &Release, dir: &Path) -> Result<PathBuf, String> {
    // One at a time: "Install now" during the download in the background waits for that one.
    static ONE: crate::locks::Mutex<()> = crate::locks::Mutex::new(());
    let _one = ONE.lock();
    let url = r.setup.as_ref().ok_or("this release has no file for this system")?;
    let name = setup_file(&r.version);
    let (to, sum_file) = (dir.join(&name), dir.join(format!("{name}.sha256")));
    if let (Ok(here), Some(want)) = (sha256_of(&to), std::fs::read_to_string(&sum_file).ok().and_then(|t| expected_sha256(&t))) {
        if here == want && same_file(r, dir) == Some(true) {
            drop_others(dir, Some(&r.version));
            return Ok(to);
        }
    }
    // The release's fingerprint must match: a damaged or swapped file is never started.
    let sum_url = r.checksum.as_ref().ok_or("this release has no SHA-256 fingerprint")?;
    let want = expected_sha256(&get_text(agent, sum_url)?).ok_or("the release's .sha256 file can't be read")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = part_file(&r.version, &want);
    drop_files(dir, |file| part_of(file).is_some() && file != name);
    let part = dir.join(name);
    let _shown = Downloading::start(&r.version, 0);
    loop {
        let went_on = fetch::arrived(&part) > 0;
        let shown = |done, total| {
            DOWNLOAD_DONE.store(done, std::sync::atomic::Ordering::Relaxed);
            DOWNLOAD_TOTAL.store(total, std::sync::atomic::Ordering::Relaxed);
        };
        fetch::rest(&fetch::From { agent, url, program: &agent_name(), most: LARGEST }, &part, &shown)?;
        // (One that can't be read now stays for the next time.)
        let Some(why) = when_free(SHORT_WAIT, files::used_or_refused, || refused(&part, &want)).map_err(|e| e.to_string())? else { break };
        crate::applog::line(&format!("Update {} refused: {why}", r.version));
        std::fs::remove_file(&part).map_err(|e| e.to_string())?;
        // (What was there from an earlier try can be what's damaged: once more, all of it.)
        if !went_on {
            return Err(why);
        }
    }
    crate::applog::line(&format!("Update {} SHA-256 checked: {want}", r.version));
    {
        let _one = CHOOSING.lock();
        // (A virus scanner can still look at it. Refused all the same: the part stays for the next time.)
        when_free(SHORT_WAIT, files::used_or_refused, || files::replace(&part, &to)).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::write(&sum_file, want) {
            // Half of it is of no use.
            let _ = std::fs::remove_file(&sum_file);
            let _ = std::fs::remove_file(&to);
            return Err(e.to_string());
        }
    }
    drop_others(dir, Some(&r.version));
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// This system's file of a release, then the other one's.
    const FILES: [&str; 2] = if cfg!(windows) { ["Sharecrab-Setup.exe", "sharecrab-0.5.0-linux-x86_64.tar.gz"] } else { ["sharecrab-0.5.0-linux-x86_64.tar.gz", "Sharecrab-Setup.exe"] };

    /// A release holds the files of all systems, and may lack the one for this system.
    #[test]
    fn each_system_takes_only_its_own_file() {
        let assets = |files: &[&str]| files.iter().flat_map(|f| [f.to_string(), format!("{f}.sha256")]).map(|f| (f.to_ascii_lowercase(), format!("https://e/{f}"))).collect::<Vec<_>>();
        let [own, other] = FILES;
        let right = (Some(format!("https://e/{own}")), Some(format!("https://e/{own}.sha256")));
        assert_eq!(pick_setup(&assets(&[own, other])), right);
        assert_eq!(pick_setup(&assets(&[other, own])), right);
        assert_eq!(pick_setup(&assets(&[other])), (None, None));
        assert_eq!(version_of(other), None);
    }

    /// The publisher's notes (Format-Notes in Build-and-Publish.cmd) become one card per change.
    #[test]
    fn whats_new_from_the_notes() {
        let md = "## What's new\n\n**Themes for everyone**\n\n### New\n\n- A popup says what's new ([03f49b0](https://github.com/a/b/commit/03f49b0), [0a0ccd0](https://github.com/a/b/commit/0a0ccd0))\n\n### Fixes\n\n- Icons keep (their) colour ([62da228](https://github.com/a/b/commit/62da228))\n";
        let w = whats_new(md);
        assert_eq!(w.highlight.as_deref(), Some("Themes for everyone"));
        assert_eq!(w.changes, vec![("New", "A popup says what's new".to_string()), ("Fixes", "Icons keep (their) colour".to_string())]);
        assert_eq!(whats_new("## What's new\n\n### Changes\n\n- Plain line\n"), WhatsNew { highlight: None, changes: vec![("Changes", "Plain line".into())] });
    }

    #[test]
    fn one_setup_at_a_time() {
        let name = format!("SharecrabTest{}", std::process::id());
        assert!(!held(&name));
        assert!(only_setup(&name));
        assert!(held(&name));
        assert!(!only_setup(&name), "a second one while the first runs");
    }

    #[test]
    fn test_versions() {
        assert!(newer("0.2.0-beta2", "0.2.0-beta1"));
        assert!(newer("0.2.0-beta10", "0.2.0-beta9"));
        assert!(newer("0.2.0-rc1", "0.2.0-beta3"));
        assert!(newer("0.2.0", "0.2.0-rc1"));
        assert!(!newer("0.2.0-beta1", "0.2.0"));
        assert!(!newer("v0.1-beta2", "0.1.0"), "a test of 0.1 comes before 0.1.0");
        assert!(newer("v0.2-beta1", "0.1.0"));
        assert!(!newer("0.2.0-beta1", "0.2.0-beta1"));
    }

    /// The person's repository has only pre-releases (test versions): they count only with "Take
    /// test versions too", and the newest one is taken.
    #[test]
    fn only_test_versions() {
        let list = serde_json::json!([
            {"tag_name": "v0.1-beta1", "prerelease": true, "draft": false, "html_url": "x", "body": "", "published_at": "2026-12-02T15:57:16Z", "assets": []},
            {"tag_name": "v0.1-beta2", "prerelease": true, "draft": false, "html_url": "x", "body": "", "published_at": "2026-12-02T20:38:58Z", "assets": [
                {"name": FILES[0], "browser_download_url": format!("https://e/v0.1-beta2/{}", FILES[0])},
                {"name": format!("{}.sha256", FILES[0]), "browser_download_url": format!("https://e/v0.1-beta2/{}.sha256", FILES[0])}]},
            {"tag_name": "v0.2-beta1", "prerelease": true, "draft": false, "html_url": "x", "body": "", "published_at": "2026-12-05T00:00:00Z", "assets": [{"name": FILES[1], "browser_download_url": "https://e/other"}]},
            {"tag_name": "v9.0.0", "prerelease": false, "draft": true, "html_url": "x", "body": "", "published_at": "2027-01-01T00:00:00Z", "assets": []}
        ]);
        assert_eq!(newest_of(&list, false), None, "no release, drafts don't count");
        let r = newest_of(&list, true).unwrap();
        assert_eq!(r.version, "0.1-beta2", "the most recent one for this system");
        assert!(r.checksum.is_some_and(|c| c.ends_with(".sha256")));
        // An old version that was published again isn't the newest.
        let one = |v: &str, when: &str| serde_json::json!({"tag_name": v, "published_at": when, "assets": [{"name": FILES[0], "browser_download_url": "https://e/x"}]});
        let list = serde_json::json!([one("v0.3.4", "2026-12-24T00:00:00Z"), one("v0.4.10", "2026-12-23T00:00:00Z"), one("v0.4.9", "2026-12-22T00:00:00Z")]);
        assert_eq!(newest_of(&list, false).unwrap().version, "0.4.10");
    }

    /// Newer means published after this program was built, unless it's this very program.
    #[test]
    fn newer_by_date() {
        let mut r = Release { version: "0.1-beta3".into(), page: String::new(), setup: None, checksum: None, notes: String::new(), prerelease: true, published: "2026-12-03T10:00:00Z".into() };
        assert!(is_newer(&r, "0.1-beta2", "2026-12-02T21:00:00Z"), "published after this was built");
        assert!(!is_newer(&r, "0.1-beta2", "2026-12-03T11:00:00Z"), "this was built after it");
        assert!(!is_newer(&r, "0.1", "2026-12-02T21:00:00Z"), "an older version, whatever its date");
        r.version = crate::VERSION.into();
        assert!(!is_newer(&r, crate::VERSION, "2026-12-02T21:00:00Z"), "this very version");
        assert!(BUILT_AT.len() == 20 && BUILT_AT.ends_with('Z'), "{BUILT_AT}");
    }

    /// What the About page says.
    #[test]
    fn notes() {
        for f in [Found::UpToDate { newest: "0.1-beta2".into(), this_one: true }, Found::UpToDate { newest: "0.1-beta2".into(), this_one: false }] {
            assert_eq!(f.note(), "There are no new releases on GitHub.");
        }
        let tip = Found::NoRelease { newer_test: Some("0.1-beta3".into()) }.note();
        assert!(tip.contains("switch on"), "{tip}");
        assert!(!Found::NoRelease { newer_test: None }.note().contains("switch on"));
    }

    /// A server for one file of 200,000 bytes and its fingerprint. `answers` does what it likes with each question for
    /// the file: it gets the place it is asked to begin at. Also gives those places.
    fn file_server(answers: impl Fn(usize, &mut std::net::TcpStream, &[u8]) + Send + Sync + 'static) -> (Release, Vec<u8>, std::sync::Arc<crate::locks::Mutex<Vec<usize>>>) {
        use std::io::{Read, Write};
        let file: Vec<u8> = crate::install::SETUP_STARTS.iter().copied().chain((0u32..).map(|n| (n.wrapping_mul(n) >> 7) as u8)).take(200_000).collect();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", server.local_addr().unwrap());
        let asked = std::sync::Arc::new(crate::locks::Mutex::new(Vec::new()));
        let (body, places) = (file.clone(), asked.clone());
        let answer = move |mut one: std::net::TcpStream| {
            let mut text = [0; 2048];
            let n = one.read(&mut text).unwrap_or(0);
            let text = String::from_utf8_lossy(&text[..n]).to_ascii_lowercase();
            if text.starts_with("get /sum") {
                let _ = one.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{}", sha256_hex(&body)).as_bytes());
                return;
            }
            let from = text.split_once("range: bytes=").and_then(|(_, r)| r.split('-').next()?.parse().ok()).unwrap_or(0);
            places.lock().unwrap().push(from);
            if from >= body.len() {
                let _ = one.write_all(b"HTTP/1.1 416 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                return;
            }
            answers(from, &mut one, &body);
        };
        // (A question isn't kept waiting by the one before it.)
        std::thread::spawn(move || std::thread::scope(|s| server.incoming().flatten().for_each(|one| _ = s.spawn(|| answer(one)))));
        let release = Release { version: "9.0".into(), page: String::new(), setup: Some(format!("{at}/file")), checksum: Some(format!("{at}/sum")), notes: String::new(), prerelease: false, published: String::new() };
        (release, file, asked)
    }

    /// The start of an answer with everything from this place on.
    fn from_place(from: usize, all: usize) -> String {
        let part = if from > 0 { format!("206 X\r\nContent-Range: bytes {from}-{}/{all}", all - 1) } else { "200 OK".into() };
        format!("HTTP/1.1 {part}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", all - from)
    }

    /// Gives up after so long a silence.
    fn waiting(silence: Duration) -> ureq::Agent {
        ureq::Agent::config_builder().timeout_recv_response(Some(silence)).timeout_per_read(Some(silence)).build().new_agent()
    }

    /// Taking Sharecrab off leaves no download behind, also none that broke off, and touches nothing else.
    #[test]
    fn no_download_stays() {
        let d = new_folder();
        for name in [setup_file("9.0"), format!("{}.sha256", setup_file("9.0")), part_file("9.1", &"a".repeat(64)), "mine.exe".into()] {
            std::fs::write(d.join(name), "x").unwrap();
        }
        remove_downloads(&d);
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(left, ["mine.exe"]);
    }

    fn new_folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("sharecrab-upd-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Only a silence ends a download, not the time that all of it takes.
    #[test]
    fn a_slow_download_ends_well() {
        use std::io::Write;
        let limits = crate::cloud::agent().config().timeouts();
        assert!(limits.global.is_none() && limits.per_call.is_none() && limits.recv_body.is_none(), "{limits:?}");
        assert!(crate::cloud::agent().config().timeout_per_read().is_some());
        let (release, file, asked) = file_server(|from, to, body| {
            let _ = to.write_all(from_place(from, body.len()).as_bytes());
            for piece in body[from..].chunks(4_000) {
                std::thread::sleep(Duration::from_millis(100));
                let _ = to.write_all(piece);
            }
        });
        let (d, silence) = (new_folder(), Duration::from_secs(4));
        let start = std::time::Instant::now();
        let got = download_through(&waiting(silence), &release, &d).unwrap();
        assert!(start.elapsed() > silence, "slower than the limit");
        assert_eq!((std::fs::read(got).unwrap() == file, asked.lock().unwrap().clone()), (true, vec![0]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The connection breaks again and again: nothing is downloaded twice.
    #[test]
    fn a_download_goes_on_where_it_stopped() {
        use std::io::Write;
        let on = std::sync::atomic::AtomicBool::new(true);
        let (release, file, asked) = file_server(move |from, to, body| {
            if on.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = to.write_all(from_place(from, body.len()).as_bytes());
                let _ = to.write_all(&body[from..body.len().min(from + 70_000)]);
            }
            // After the second time, one question gets no answer.
            on.store(from != 70_000, std::sync::atomic::Ordering::SeqCst);
        });
        let d = new_folder();
        assert!(std::fs::read(download(&release, &d).unwrap()).unwrap() == file);
        assert_eq!(*asked.lock().unwrap(), [0, 70_000, 140_000, 140_000]);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "the setup and its fingerprint");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A server that says nothing more is given up on. What came stays, and the next try goes on from there.
    #[test]
    fn what_has_arrived_is_kept() {
        use std::io::Write;
        let silent = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let is_silent = silent.clone();
        let (release, file, asked) = file_server(move |from, to, body| {
            let stops = is_silent.load(std::sync::atomic::Ordering::SeqCst);
            let _ = to.write_all(from_place(from, body.len()).as_bytes());
            let _ = to.write_all(&body[from..if stops { 90_000 } else { body.len() }]);
            if stops {
                // (Until the other side gives up.)
                let _ = std::io::Read::read(to, &mut [0]);
            }
        });
        let d = new_folder();
        let get = || download_through(&waiting(Duration::from_secs(1)), &release, &d);
        let part = d.join(part_file("9.0", &sha256_hex(&file)));
        assert!(get().is_err());
        assert_eq!((fetch::arrived(&part), pending_in(&d, "0.4.5")), (90_000, None), "half a file is no update");
        drop_others(&d, Some("9.0"));
        silent.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(std::fs::read(get().unwrap()).unwrap() == file);
        assert_eq!(*asked.lock().unwrap(), [0, 90_000, 90_000, 90_000, 90_000]);
        assert!(!part.exists());
        // What isn't of this file is noticed, and all of it is fetched again.
        for wrong in [vec![7; 50_000], vec![7; 200_000], vec![7; 300_000]] {
            std::fs::remove_file(d.join(setup_file("9.0"))).unwrap();
            std::fs::write(&part, wrong).unwrap();
            assert!(std::fs::read(get().unwrap()).unwrap() == file);
            assert_eq!(asked.lock().unwrap().last(), Some(&0));
        }
        // All of it had arrived, only the check was missing.
        std::fs::rename(d.join(setup_file("9.0")), &part).unwrap();
        assert!(std::fs::read(get().unwrap()).unwrap() == file);
        assert_eq!(asked.lock().unwrap().last(), Some(&file.len()));
        // The part of a version that isn't offered any more goes.
        std::fs::write(&part, "a").unwrap();
        drop_others(&d, Some("9.1"));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Neither another version's part, nor that of this version's file before it was made again.
    #[test]
    fn only_a_part_of_this_file_goes_on() {
        use std::io::Write;
        let (release, file, asked) = file_server(|from, to, body| {
            let _ = to.write_all(from_place(from, body.len()).as_bytes()).and_then(|()| to.write_all(&body[from..]));
        });
        let d = new_folder();
        for other in [part_file("8.9", &sha256_hex(&file)), part_file("9.0", &"0".repeat(64))] {
            std::fs::write(d.join(other), &file[..50_000]).unwrap();
        }
        assert!(std::fs::read(download(&release, &d).unwrap()).unwrap() == file);
        assert_eq!(*asked.lock().unwrap(), [0]);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "the setup and its fingerprint");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A whole file with another fingerprint leaves nothing, so the next try begins clean.
    #[test]
    fn a_wrong_file_leaves_nothing() {
        use std::io::Write;
        let (release, file, asked) = file_server(|from, to, body| {
            let mut wrong = body.to_vec();
            wrong[100_000] ^= 1;
            let _ = to.write_all(from_place(from, body.len()).as_bytes()).and_then(|()| to.write_all(&wrong[from..]));
        });
        let d = new_folder();
        for _ in 0..2 {
            assert!(download(&release, &d).unwrap_err().contains("fingerprint"));
            assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        }
        // Also when only the end of it came now: then all of it once more.
        std::fs::write(d.join(part_file("9.0", &sha256_hex(&file))), &file[..50_000]).unwrap();
        assert!(download(&release, &d).unwrap_err().contains("fingerprint"));
        assert_eq!((std::fs::read_dir(&d).unwrap().count(), asked.lock().unwrap().clone()), (0, vec![0, 0, 50_000, 0]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The server always sends all of the file: what was there isn't put before it.
    #[test]
    fn a_server_that_only_sends_whole_files() {
        use std::io::Write;
        let sent = std::sync::atomic::AtomicUsize::new(0);
        let (release, file, asked) = file_server(move |_, to, body| {
            // The first two times it breaks off, the second time earlier.
            let until = [90_000, 70_000, body.len()][sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst).min(2)];
            let _ = to.write_all(from_place(0, body.len()).as_bytes()).and_then(|()| to.write_all(&body[..until]));
        });
        let d = new_folder();
        assert!(std::fs::read(download(&release, &d).unwrap()).unwrap() == file);
        assert_eq!(*asked.lock().unwrap(), [0, 90_000, 70_000]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The project's own repository answers without an error (it had only test versions when
    /// this was written, which GitHub's "latest" reported as not found).
    /// Asks GitHub's API, which allows 60 questions an hour from one connection (shared with the
    /// person's own Sharecrab): run on purpose with --ignored.
    #[test]
    #[ignore]
    fn reads_the_project_repository() {
        let repo = repository(&crate::settings::Settings::default()).unwrap();
        match (latest(&repo, false), latest(&repo, true)) {
            (Ok(rel), Ok(any)) => eprintln!("{repo}: release {:?}, with test versions {:?}", rel.map(|r| r.version), any.map(|r| r.version)),
            (a, b) if format!("{a:?}{b:?}").contains("wasn't found") => panic!("{a:?} {b:?}"),
            (a, b) => eprintln!("GitHub not reachable: {a:?} {b:?}"),
        }
    }

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("v1.0", "0.9.9"));
        assert!(newer("1.0.1", "1.0"));
        assert!(!newer("1.0.0", "1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn fingerprints() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let h = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert_eq!(expected_sha256(&format!("{h}\r\n")).as_deref(), Some(sha256_hex(b"abc").as_str()));
        assert_eq!(expected_sha256(&format!("{h}  Sharecrab-Setup.exe\n")).as_deref(), Some(sha256_hex(b"abc").as_str()));
        assert_eq!(expected_sha256("not a hash"), None);
    }

    /// A downloaded update waits only while it's intact and isn't this very program.
    #[test]
    fn pending_updates() {
        let d = std::env::temp_dir().join(format!("sharecrab-upd-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |v: &str, body: &[u8], sum: &str| {
            std::fs::write(d.join(setup_file(v)), body).unwrap();
            std::fs::write(d.join(format!("{}.sha256", setup_file(v))), sum).unwrap();
        };
        put(crate::VERSION, b"MZ this one", &sha256_hex(b"MZ this one"));
        assert_eq!(pending_in(&d, "0.1-beta2"), None, "already this version");
        put("0.1-beta3", b"MZ other", "0000000000000000000000000000000000000000000000000000000000000000");
        assert_eq!(pending_in(&d, "0.1-beta2"), None, "fingerprint doesn't match");
        assert!(!d.join(setup_file("0.1-beta3")).exists(), "a changed file is thrown away");
        put("0.1-beta4", b"MZ newer", &sha256_hex(b"MZ newer"));
        assert_eq!(pending_in(&d, "0.1-beta2").map(|(v, _)| v).as_deref(), Some("0.1-beta4"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The address of a release's fingerprint: that of `file`, for each one that asks.
    fn says_sum_of(file: &[u8]) -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, sum) = (server.local_addr().unwrap(), sha256_hex(file));
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut asked in server.incoming().flatten() {
                let _ = asked.read(&mut [0; 2048]);
                let _ = asked.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{sum}").as_bytes());
            }
        });
        format!("http://{at}/sum")
    }

    /// A downloaded version whose release was taken back is never installed. Without an answer it stays.
    #[test]
    fn a_release_that_was_taken_back() {
        let d = std::env::temp_dir().join(format!("sharecrab-upd-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        for v in ["9.1", "9.2"] {
            std::fs::write(d.join(setup_file(v)), v).unwrap();
            std::fs::write(d.join(format!("{}.sha256", setup_file(v))), sha256_hex(v.as_bytes())).unwrap();
        }
        let waits = || pending_in(&d, "9.0").map(|(v, _)| v);
        let release = |v: &str| Release { version: v.into(), page: String::new(), setup: None, checksum: None, notes: String::new(), prerelease: false, published: String::new() };
        assert_eq!(waits().as_deref(), Some("9.2"));
        drop_others(&d, Found::Newer(release("9.1")).offered());
        assert_eq!(waits().as_deref(), Some("9.1"), "9.2 was taken back");
        drop_others(&d, Found::UpToDate { newest: "9.0".into(), this_one: true }.offered());
        assert_eq!(waits(), None);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "with their fingerprints");
        // Made again under the same name, with another file. (No answer: it stays, but isn't sure.)
        let sum = |at: String| Release { checksum: Some(at), ..release("9.1") };
        let there = sum(says_sum_of(b"another"));
        std::fs::write(d.join(setup_file("9.1")), "9.1").unwrap();
        std::fs::write(d.join(format!("{}.sha256", setup_file("9.1"))), sha256_hex(b"9.1")).unwrap();
        assert!(same_file(&sum("http://127.0.0.1:1/sum".into()), &d).is_none() && waits().is_some());
        assert!(same_file(&there, &d) == Some(false) && waits().is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// What comes from the internet is kept only when its fingerprint is the release's, and only when
    /// it is a file for this system.
    #[test]
    fn a_download_is_checked() {
        use std::io::{Read, Write};
        let good = [crate::install::SETUP_STARTS, &[7; 5000]].concat();
        let files = [("/good", good.clone()), ("/other", vec![7; 5000]), ("/sum", sha256_hex(&good).into_bytes()), ("/wrong", "0".repeat(64).into_bytes())];
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut asked in server.incoming().flatten() {
                let mut text = [0; 2048];
                let n = asked.read(&mut text).unwrap_or(0);
                let path = String::from_utf8_lossy(&text[..n]).split(' ').nth(1).unwrap_or_default().to_string();
                let body = files.iter().find(|f| f.0 == path).map(|f| f.1.clone()).unwrap_or_default();
                let _ = asked.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = asked.write_all(&body);
            }
        });
        let d = std::env::temp_dir().join(format!("sharecrab-upd-{}", crate::naming::random_u64()));
        let get = |file: &str, sum: &str| {
            let (setup, checksum) = (Some(format!("{at}{file}")), (!sum.is_empty()).then(|| format!("{at}{sum}")));
            download(&Release { version: "9.0".into(), page: String::new(), setup, checksum, notes: String::new(), prerelease: false, published: String::new() }, &d)
        };
        assert!(get("/other", "/sum").unwrap_err().contains("isn't"));
        assert!(get("/good", "/wrong").unwrap_err().contains("fingerprint"));
        assert!(get("/good", "").unwrap_err().contains("no SHA-256"));
        assert_eq!(pending_in(&d, "0.4.5"), None);
        assert_eq!(get("/good", "/sum").unwrap(), d.join(setup_file("9.0")));
        assert_eq!(pending_in(&d, "0.4.5").map(|(v, _)| v).as_deref(), Some("9.0"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Only the newest downloaded update is kept, and only once it's there and right.
    #[cfg(windows)]
    #[test]
    fn an_older_download_goes_when_the_newer_one_is_ready() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = std::env::temp_dir().join(format!("sharecrab-upd-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |v: &str| {
            std::fs::write(d.join(format!("Sharecrab-Setup-{v}.exe")), v).unwrap();
            std::fs::write(d.join(format!("Sharecrab-Setup-{v}.exe.sha256")), sha256_hex(v.as_bytes())).unwrap();
        };
        let left = || {
            let mut l: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
            l.sort();
            l
        };
        let release = |v: &str| Release { version: v.into(), page: String::new(), setup: Some("http://127.0.0.1:9/none".into()), checksum: None, notes: String::new(), prerelease: false, published: String::new() };
        put("0.4.6");
        put("0.4.7");
        std::fs::write(d.join("other.txt"), "x").unwrap();
        assert!(download(&release("0.4.8"), &d).is_err());
        assert_eq!(left().len(), 5, "a download that failed takes nothing away");
        // One that runs can't be deleted.
        let runs = std::fs::OpenOptions::new().read(true).share_mode(1).open(d.join("Sharecrab-Setup-0.4.6.exe")).unwrap();
        put("0.4.8");
        let ready = Release { checksum: Some(says_sum_of(b"0.4.8")), ..release("0.4.8") };
        assert!(download(&ready, &d).is_ok());
        assert_eq!(left(), ["Sharecrab-Setup-0.4.6.exe", "Sharecrab-Setup-0.4.6.exe.sha256", "Sharecrab-Setup-0.4.8.exe", "Sharecrab-Setup-0.4.8.exe.sha256", "other.txt"]);
        assert_eq!(pending_in(&d, "0.4.5").map(|(v, _)| v).as_deref(), Some("0.4.8"));
        drop(runs);
        assert!(download(&ready, &d).is_ok());
        assert_eq!(left(), ["Sharecrab-Setup-0.4.8.exe", "Sharecrab-Setup-0.4.8.exe.sha256", "other.txt"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn release_notes_name_this_program() {
        assert_eq!(release_in("ABC 0.1-beta3\r\n", "abc").as_deref(), Some("0.1-beta3"));
        assert_eq!(release_in("abc 0.1-beta3", "def"), None, "another program");
        assert_eq!(release_of_setup(&Path::new("x").join(setup_file("0.1-beta3"))).as_deref(), Some("0.1-beta3"));
        assert_eq!(release_of_setup(Path::new("x/Sharecrab-Setup.exe")), None);
    }

    /// The release pages, read as when the API's hourly limit is used up (as the person met it).
    #[test]
    fn reads_release_pages() {
        let feed = r#"<feed><entry>
    <id>tag:github.com,2008:Repository/1480657312/v0.1-beta3</id>
    <updated>2026-12-02T22:13:52Z</updated>
    <content type="html">&lt;p&gt;Font change.&lt;br&gt;
SHA256: B06F&lt;/p&gt;</content></entry><entry>
    <id>tag:github.com,2008:Repository/1480657312/v0.1-beta4</id>
    <updated>2026-12-02T22:28:02Z</updated>
    <content type="html">&lt;p&gt;Updater changes.&lt;/p&gt;</content></entry></feed>"#;
        let e = feed_entries(feed);
        assert_eq!(e[0].0, "v0.1-beta4", "newest first");
        assert_eq!(e[1].2, "Font change.\nSHA256: B06F");
        // The old ones were changed after the newest came out.
        let entry = |v: &str, when: &str| format!("<entry><id>tag:github.com,2008:Repository/1/{v}</id><updated>2026-12-23T{when}Z</updated></entry>");
        let feed = entry("v0.3.4", "22:12:40") + &entry("v0.4.8", "21:51:16") + &entry("v0.4.10", "21:50:00") + &entry("v0.4.7", "22:12:08");
        assert_eq!(feed_entries(&feed).iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["v0.4.10", "v0.4.8", "v0.4.7", "v0.3.4"]);
        let made = html_text("&lt;h2&gt;What&#39;s new&lt;/h2&gt;\n&lt;ul&gt;\n&lt;li&gt;\n&lt;p&gt;&lt;strong&gt;A&lt;/strong&gt; &amp;amp; b &amp;lt; c&lt;/p&gt;\n&lt;/li&gt;\n&lt;li&gt;&lt;a class=&quot;x&quot; href=&quot;https://a.b/c&quot;&gt;&lt;tt&gt;v1&lt;/tt&gt;&lt;/a&gt;&lt;/li&gt;\n&lt;/ul&gt;");
        let lines: Vec<&str> = made.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines, ["## What's new", "- **A** & b < c", "- [v1](https://a.b/c)"]);
        let made = html_text("&lt;ol&gt;\n&lt;li&gt;One\n&lt;ul&gt;\n&lt;li&gt;In it&lt;/li&gt;\n&lt;/ul&gt;\n&lt;/li&gt;\n&lt;li&gt;\n&lt;p&gt;Two&lt;/p&gt;\n&lt;/li&gt;\n&lt;/ol&gt;\n&lt;pre&gt;&lt;code&gt;a **b**\n  c&lt;/code&gt;&lt;/pre&gt;");
        let lines: Vec<&str> = made.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines, ["1. One", "  - In it", "2. Two", "```", "a **b**", "  c", "```"]);
        let at = format!("/thomkr01/Sharecrab/releases/download/v0.1-beta4/{}", FILES[0]);
        let html = format!(r#"<a href="{at}" rel="nofollow"><a href="{at}.sha256">"#);
        let (setup, sum) = pick_setup(&page_assets(&html, "thomkr01/Sharecrab", "v0.1-beta4"));
        assert_eq!(setup.as_deref(), Some(format!("https://github.com{at}").as_str()));
        assert!(sum.is_some_and(|s| s.ends_with(&format!("{}.sha256", FILES[0]))));
    }

    /// The real pages of the project (github.com, not the rate-limited API).
    #[test]
    fn reads_the_project_release_pages() {
        let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().new_agent();
        match from_pages(&agent, "thomkr01/Sharecrab", true) {
            Ok(Some(r)) => {
                eprintln!("from the pages: {} pre-release {} published {} setup {:?}", r.version, r.prerelease, r.published, r.setup);
                assert!(r.setup.is_some() && r.checksum.is_some(), "{r:?}");
            }
            Ok(None) => eprintln!("no releases on the pages"),
            Err(e) => eprintln!("github.com not reachable: {e}"),
        }
    }

    #[test]
    fn repository_names() {
        let mut s = crate::settings::Settings::default();
        assert_eq!(repository(&s).as_deref(), Some("thomkr01/Sharecrab"), "the project's own");
        // A repository written into the settings file is ignored: updates come only from there.
        s.update_repo = "someone/else".into();
        assert_eq!(repository(&s).as_deref(), Some("thomkr01/Sharecrab"));
    }

    /// The same request, against ShareX's public repository: its latest
    /// release is read, with a version and its setup program.
    #[test]
    #[ignore]
    fn reads_a_real_release() {
        match latest("ShareX/ShareX", false) {
            Ok(None) => panic!("ShareX has releases"),
            Ok(Some(r)) => {
                assert!(r.published.starts_with("20"), "{r:?}");
                eprintln!("ShareX's latest release: {} {:?} {}", r.version, r.setup, r.page);
                assert!(!numbers(&r.version).is_empty(), "{r:?}");
                assert!(r.setup.is_some_and(|u| u.to_ascii_lowercase().contains("setup") && u.to_ascii_lowercase().ends_with(".exe")));
            }
            // No internet here: nothing to check.
            Err(e) => eprintln!("GitHub not reachable: {e}"),
        }
    }
}

#[cfg(test)]
mod hourly_check_cost {
    /// How much a check costs: the first, then one like every hourly check after it (asks GitHub
    /// with the kept answer; the fingerprint is remembered). Uses the network, so run by hand.
    #[test]
    #[ignore]
    fn an_hourly_check_is_cheap() {
        let t = std::time::Instant::now();
        let a = super::latest("thomkr01/Sharecrab", false).expect("first check");
        let first = t.elapsed();
        let t = std::time::Instant::now();
        let b = super::latest("thomkr01/Sharecrab", false).expect("second check");
        let second = t.elapsed();
        println!("first {first:?}, again {second:?}, newest {:?}", b.as_ref().map(|r| &r.version));
        assert_eq!(a.map(|r| r.version), b.map(|r| r.version));
    }
}
