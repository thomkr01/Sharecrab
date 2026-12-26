//! Release notes, written in Markdown, as text of Sharecrab.

use super::*;

/// A piece of a line of notes, and how it looks.
#[derive(Debug, PartialEq)]
struct Bit {
    at: Range<usize>,
    bold: bool,
    code: bool,
    url: Option<String>,
}

/// A line without its marks (**bold**, `code`, [link](address), a bare address), and what they said.
fn inline(mut s: &str, bold: bool, url: Option<&str>, all: &mut String, bits: &mut Vec<Bit>) {
    let put = |s: &str, code: bool, url: Option<&str>, all: &mut String, bits: &mut Vec<Bit>| {
        let from = all.len();
        all.push_str(s);
        if !s.is_empty() && (bold || code || url.is_some()) {
            bits.push(Bit { at: from..all.len(), bold, code, url: url.map(Into::into) });
        }
    };
    while let Some((i, mark)) = ["**", "`", "[", "https://", "http://"].into_iter().filter_map(|m| Some((s.find(m)?, m))).min() {
        put(&s[..i], false, url, all, bits);
        let rest = &s[i + mark.len()..];
        let after = match mark {
            "**" => rest.split_once("**").filter(|(t, _)| !t.is_empty()).map(|(t, after)| {
                inline(t, true, url, all, bits);
                after
            }),
            "`" => rest.split_once('`').filter(|(t, _)| !t.is_empty()).map(|(t, after)| {
                put(t, true, url, all, bits);
                after
            }),
            "[" => rest.split_once("](").filter(|(t, _)| !t.is_empty() && !t.contains(['[', ']'])).and_then(|(t, u)| {
                let (u, after) = u.split_once(')').filter(|(u, _)| u.starts_with("http"))?;
                inline(t, bold, Some(u), all, bits);
                Some(after)
            }),
            _ if url.is_some() => None,
            _ => {
                let end = rest.find(|c: char| c.is_whitespace() || "<>\"`*".contains(c)).unwrap_or(rest.len());
                let end = rest[..end].trim_end_matches(['.', ',', ';', ':', ')']).len();
                let (u, after) = s[i..].split_at(mark.len() + end);
                (end > 0).then(|| {
                    put(u, false, Some(u), all, bits);
                    after
                })
            }
        };
        s = after.unwrap_or_else(|| {
            // Nothing closes it: it stands for itself.
            put(mark, false, url, all, bits);
            rest
        });
    }
    put(s, false, url, all, bits);
}

/// Release notes, written in Markdown, as Sharecrab shows text: headings, lists, bold, code and links.
pub fn notes(md: &str) -> Div {
    let p = pal();
    let line = |k: usize, s: &str| {
        let (mut all, mut bits) = (String::new(), Vec::new());
        inline(s, false, None, &mut all, &mut bits);
        let looks: Vec<_> = bits
            .iter()
            .map(|b| {
                let look = gpui::HighlightStyle {
                    color: b.url.is_some().then(|| p.accent.into()),
                    font_weight: b.bold.then_some(FontWeight::BOLD),
                    background_color: b.code.then(|| p.button.into()),
                    ..Default::default()
                };
                (b.at.clone(), look)
            })
            .collect();
        let links: (Vec<_>, Vec<_>) = bits.into_iter().filter_map(|b| Some((b.at, b.url?))).unzip();
        let shown = gpui::StyledText::new(all).with_highlights(looks);
        div().min_w_0().child(gpui::InteractiveText::new(("note", k), shown).on_click(links.0, move |i, _, _| open_url(&links.1[i])))
    };
    let shown = |k: usize, l: &str| {
        let s = l.trim();
        let deep = l.len() - l.trim_start().len();
        let title = s.trim_start_matches('#');
        if title.len() < s.len() && title.starts_with(' ') {
            return line(k, title.trim()).font_weight(FontWeight::BOLD).text_size(px(if s.starts_with("###") { BODY } else { 16.0 })).when(k > 0, |d| d.mt(px(8.0)));
        }
        if s.len() > 2 && s.chars().all(|c| c == '-') {
            return rule();
        }
        let item = ["- ", "* ", "+ "].iter().find_map(|m| s.strip_prefix(m)).map(|t| ("\u{2022}", t));
        let item = item.or_else(|| s.split_once(". ").filter(|(n, _)| n.len() < 4 && n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty()).map(|(n, t)| (&s[..n.len() + 1], t)));
        match item {
            Some((dot, t)) => div().flex().items_start().gap(px(7.0)).pl(px(4.0 + 6.0 * deep.min(8) as f32)).child(weak(dot.to_string()).flex_none()).child(line(k, t.trim()).flex_1()),
            None => line(k, s),
        }
    };
    // The lines between two ``` are code, shown as they are.
    let mut code = false;
    let mut all = div().flex().flex_col().gap(px(5.0));
    for (k, l) in md.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        if l.trim().starts_with("```") {
            code = !code;
        } else {
            all = all.child(if code { div().px(px(6.0)).bg(p.button).child(l.to_string()) } else { shown(k, l) });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Release notes: the marks go, what they said stays, and a mark that nothing closes is kept.
    #[test]
    fn notes_lose_their_marks() {
        let read = |s: &str| {
            let (mut all, mut bits) = (String::new(), Vec::new());
            inline(s, false, None, &mut all, &mut bits);
            let said = bits.iter().map(|b| format!("{}{}{}{}", &all[b.at.clone()], if b.bold { " bold" } else { "" }, if b.code { " code" } else { "" }, b.url.as_ref().map(|u| format!(" {u}")).unwrap_or_default())).collect::<Vec<_>>();
            (all, said)
        };
        let is = |s: &str, all: &str, said: &[&str]| assert_eq!(read(s), (all.to_string(), said.iter().map(|s| s.to_string()).collect()), "{s}");
        is("Select **Edit video** now.", "Select Edit video now.", &["Edit video bold"]);
        is("v1 ([0491bc6](https://a.b/c))", "v1 (0491bc6)", &["0491bc6 https://a.b/c"]);
        is("**See [it](https://a.b)**", "See it", &["See  bold", "it bold https://a.b"]);
        is("All: https://a.b/v1...v2.", "All: https://a.b/v1...v2.", &["https://a.b/v1...v2 https://a.b/v1...v2"]);
        is("Run `a **b**`", "Run a **b**", &["a **b** code"]);
        is("[https://a.b](https://a.b)", "https://a.b", &["https:// https://a.b", "a.b https://a.b"]);
        for s in ["2 ** 3", "a ` b", "[x] done", "[x](C:\\y)", "https:// is safe", "**", "", "\u{e6}\u{1F980}**"] {
            is(s, s, &[]);
        }
    }
}
