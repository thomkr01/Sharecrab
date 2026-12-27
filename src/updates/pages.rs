//! What GitHub's public pages say about the releases, for when its interface refuses.

use super::{get_text, in_order, pick_setup, Release};

/// "&lt;p&gt;Hi&lt;br&gt;there" → "Hi\nthere": the HTML of a feed entry as the Markdown it was made from.
pub(super) fn html_text(s: &str) -> String {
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
pub(super) fn feed_entries(feed: &str) -> Vec<(String, String, String)> {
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
pub(super) fn page_assets(html: &str, repo: &str, tag: &str) -> Vec<(String, String)> {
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
pub(super) fn from_pages(agent: &ureq::Agent, repo: &str, pre: bool) -> Result<Option<Release>, String> {
    let feed = get_text(agent, &format!("https://github.com/{repo}/releases.atom"))?;
    let entries = feed_entries(&feed);
    for (tag, when, notes) in entries.iter().take(10).cloned() {
        let page_url = format!("https://github.com/{repo}/releases/tag/{tag}");
        let page = get_text(agent, &page_url)?;
        let prerelease = page.contains(">Pre-release</span>");
        if prerelease && !pre {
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
    if entries.len() >= 10 {
        return Err("none of the newest ten releases is for this PC".into());
    }
    Ok(None)
}
