//! The search of Settings: what every setting says of itself, collected while the pages are
//! built, what matches it, the list of results and the mark on the one opened.

use crate::style::*;
use crate::icons::*;
use crate::plaintext::simple;
use gpui::{canvas, div, point, prelude::*, px, Div, ScrollHandle};
use std::cell::{Cell, RefCell};

/// A setting on a page: what it says, and the heading it's under.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The page, by its place in the list of Settings.
    pub page: usize,
    pub title: String,
    pub sub: String,
    pub section: String,
}

/// A result: a setting, or a whole page found by its words.
#[derive(Debug, PartialEq)]
pub enum Hit {
    Setting(usize),
    Page(usize),
}

struct Taking {
    entries: Vec<Entry>,
    page: usize,
}

/// The setting looked for on its page.
#[derive(Clone)]
struct Mark {
    title: String,
    section: String,
    /// It says something under its title (a row inside its box may have the same title).
    described: bool,
    /// The page's scroller, until it has been brought to the setting.
    seek: Option<ScrollHandle>,
}

thread_local! {
    static TAKING: RefCell<Option<Taking>> = const { RefCell::new(None) };
    static MARK: RefCell<Option<Mark>> = const { RefCell::new(None) };
    static MARKS: Cell<u32> = const { Cell::new(0) };
    /// The heading what's being built is under.
    static SECTION: RefCell<String> = const { RefCell::new(String::new()) };
}

/// A setting is being built. While the pages are collected, it's written down.
pub fn note(title: &str, sub: &str) {
    TAKING.with(|t| {
        if let Some(t) = t.borrow_mut().as_mut() {
            t.entries.push(Entry { page: t.page, title: title.to_string(), sub: sub.to_string(), section: SECTION.with(|s| s.borrow().clone()) });
        }
    });
}

/// The settings that follow are under this heading.
pub fn heading(title: &str) {
    SECTION.with(|s| *s.borrow_mut() = title.to_string());
}

/// A page starts: nothing is under a heading yet.
pub fn top() {
    heading("");
}

/// A setting's box: written down, and marked when it's the one looked for. Give it `relative`.
pub fn setting(title: &str, sub: &str, d: Div) -> Div {
    note(title, sub);
    // Not told by what it says under its title: that can change while the page is open.
    let looked_for = |m: &Mark| m.title == title && m.described != sub.is_empty() && SECTION.with(|s| *s.borrow() == m.section);
    if TAKING.with(|t| t.borrow().is_some()) || !MARK.with(|m| m.borrow().as_ref().is_some_and(looked_for)) {
        return d;
    }
    // Where it is is known once it's laid out: the page is scrolled to it then, once.
    let bring = canvas(
        |at, window, _| {
            let Some(page) = MARK.with(|m| m.borrow_mut().as_mut().and_then(|m| m.seek.take())) else { return };
            let off = page.offset();
            let y = (off.y - (at.top() - page.bounds().top()) + px(8.0)).max(-page.max_offset().y).min(px(0.0));
            if y != off.y {
                page.set_offset(point(off.x, y));
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    );
    d.child(bring.absolute().inset_0()).child(div().absolute().inset_0().rounded(px(ROUND)).border_2().border_color(pal().accent))
}

/// Marks a setting and brings its page to it. What's given back takes the mark away again.
pub fn mark(setting: &Entry, page: ScrollHandle) -> u32 {
    let mark = Mark { title: setting.title.clone(), section: setting.section.clone(), described: !setting.sub.is_empty(), seek: Some(page) };
    MARK.with(|m| *m.borrow_mut() = Some(mark));
    MARKS.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

/// Takes the mark away, unless another has been made since.
pub fn unmark(which: u32) {
    if MARKS.with(|n| n.get()) == which {
        MARK.with(|m| *m.borrow_mut() = None);
    }
}

/// What the pages say: `build` builds each, and what's built writes itself down.
pub fn collect(pages: usize, mut build: impl FnMut(usize)) -> Vec<Entry> {
    TAKING.with(|t| *t.borrow_mut() = Some(Taking { entries: Vec::new(), page: 0 }));
    for page in 0..pages {
        TAKING.with(|t| {
            if let Some(t) = t.borrow_mut().as_mut() {
                t.page = page;
            }
        });
        top();
        build(page);
    }
    let all = TAKING.with(|t| t.borrow_mut().take()).map(|t| t.entries).unwrap_or_default();
    // A row inside a setting's box can have the box's own title: the box is enough.
    let mut kept: Vec<Entry> = Vec::new();
    for e in &all {
        let same = |o: &Entry| o.page == e.page && o.title == e.title && o.section == e.section;
        let better = e.sub.is_empty() && all.iter().any(|o| same(o) && !o.sub.is_empty());
        if !better && !kept.iter().any(same) {
            kept.push(e.clone());
        }
    }
    kept
}

/// What has every word typed, small letters and accents alike as in the gallery's search: titles first, then descriptions, then the pages (name and
/// words) none of whose settings matched.
pub fn find(typed: &str, pages: &[(&str, &str)], entries: &[Entry]) -> Vec<Hit> {
    // (Either way to write it finds it.)
    let turned = |text: &str| text.replace("colour", "color").replace("grey", "gray").replace("centre", "center").replace("licence", "license").replace("analys", "analyz");
    let typed = simple(typed);
    let words: Vec<(&str, String)> = typed.split_whitespace().map(|w| (w, turned(w))).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let all = |text: String| {
        let text = simple(&text);
        let other = turned(&text);
        words.iter().all(|(w, turned)| text.contains(w) || other.contains(turned))
    };
    let titles: Vec<usize> = (0..entries.len()).filter(|&i| all(entries[i].title.clone())).collect();
    let subs: Vec<usize> = (0..entries.len()).filter(|&i| !titles.contains(&i) && all(format!("{} {}", entries[i].title, entries[i].sub))).collect();
    let settings: Vec<usize> = titles.into_iter().chain(subs).collect();
    let others = (0..pages.len()).filter(|&p| !settings.iter().any(|&i| entries[i].page == p) && all(format!("{} {}", pages[p].0, pages[p].1)));
    let others: Vec<Hit> = others.map(Hit::Page).collect();
    settings.into_iter().map(Hit::Setting).chain(others).collect()
}

/// A result's row: what it is, and where, with an arrow. `boxed` is an empty card.
pub fn result_row(boxed: Div, title: &str, sub: &str, place: &str) -> Div {
    let p = pal();
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(text(title.to_string()).text_size(px(14.5)))
        .children((!sub.is_empty()).then(|| small(sub.to_string()).line_height(px(16.0))));
    boxed.child(row().gap(px(16.0)).child(words).child(row().flex_none().gap(px(8.0)).child(small(place.to_string())).child(icon("\u{E76C}", 12.0, p.weak))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(page: usize, title: &str, sub: &str) -> Entry {
        Entry { page, title: title.into(), sub: sub.into(), section: String::new() }
    }

    #[test]
    fn titles_come_before_descriptions_and_pages() {
        let pages = [("Screen recording", "sound volume"), ("Appearance", "theme glass")];
        let entries = [entry(0, "Record desktop sound", "What the computer plays."), entry(0, "Recording bar", "Time and SOUND."), entry(1, "Opacity", "How solid the window is.")];
        assert_eq!(find("Sóund", &pages, &entries), [Hit::Setting(0), Hit::Setting(1)]);
        assert_eq!(find(" Sound ", &pages, &entries), [Hit::Setting(0), Hit::Setting(1)]);
        // Only a page's words: the page. Every word has to be there.
        assert_eq!(find("glass", &pages, &entries), [Hit::Page(1)]);
        assert_eq!(find("desktop sound", &pages, &entries), [Hit::Setting(0)]);
        assert_eq!(find("desktop glass", &pages, &entries), []);
        assert_eq!(find("  ", &pages, &entries), []);
        // Both ways to write it, and each beginning of them.
        for typed in ["col", "colou", "colour", "color", "grey"] {
            assert_eq!(find(typed, &[], &[entry(0, "Colour-blind friendly", "In gray")]), [Hit::Setting(0)], "{typed}");
        }
        assert_eq!(find("analyze", &[], &[entry(0, "Analyse a part of the screen (AI)", "")]), [Hit::Setting(0)]);
    }

    #[test]
    fn pages_write_their_settings_down_while_built() {
        note("Not collecting", "");
        let found = collect(2, |page| {
            if page == 1 {
                heading("Sound");
                note("Microphone", "");
                note("Microphone", "Its own track.");
            } else {
                note("Video", "H.264");
                note("Video", "H.264");
                heading("GIF");
                note("Video", "Another.");
            }
        });
        let under = |page, title: &str, sub: &str, section: &str| Entry { section: section.into(), ..entry(page, title, sub) };
        assert_eq!(found, [under(0, "Video", "H.264", ""), under(0, "Video", "Another.", "GIF"), under(1, "Microphone", "Its own track.", "Sound")]);
    }
}
