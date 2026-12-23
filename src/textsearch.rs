//! The search in the gallery and the history: which items fit what is typed, and in which order. The
//! texts come from textindex.rs; the pages only show what is found here.

use crate::history::{Item, Kind};
use std::collections::HashMap;
use std::rc::Rc;

/// What is searched of each picture, as `simple` makes it.
pub type Texts = HashMap<u64, Words>;

#[derive(Clone, Default)]
pub struct Words {
    pub window: String,
    pub text: String,
}

/// The kinds of file a list shows. Empty: all.
pub type Kinds = &'static [Kind];

/// The search as the window uses it. The texts are in memory only as long as they're of use, and what
/// was found is kept until something changes: it's asked for at every draw.
#[derive(Default)]
pub struct Search {
    texts: Texts,
    /// `texts` is what the file holds.
    fresh: bool,
    loading: bool,
    /// How often the texts changed.
    changes: u64,
    found: Option<((String, Kinds, u64, u64), Rc<Vec<usize>>)>,
}

impl Search {
    /// The places of what is found in `items`, which changed `version` times. Every list of captures that
    /// can be searched asks here.
    pub fn find(&mut self, search: &str, kinds: Kinds, items: &[Item], version: u64) -> Rc<Vec<usize>> {
        let this = (search.to_string(), kinds, version, self.changes);
        match &self.found {
            Some((f, places)) if *f == this => places.clone(),
            _ => {
                let places = Rc::new(found(search, kinds, items, &self.texts));
                self.found = Some((this, places.clone()));
                places
            }
        }
    }

    /// Do the texts have to be read from the file (`Index::texts`)? Then `loaded` gets them and this.
    pub fn to_load(&mut self) -> Option<u64> {
        let load = !self.fresh && !self.loading;
        self.loading |= load;
        load.then_some(self.changes)
    }

    /// Not used when anything changed since they were asked for: text that was removed can be in them.
    pub fn loaded(&mut self, since: u64, texts: Texts) {
        self.loading = false;
        if since == self.changes {
            self.texts = texts;
            self.fresh = true;
            self.changes += 1;
        }
    }

    /// The file changed. What's here stays in use until it's read again, while something is searched.
    pub fn stale(&mut self) {
        if self.found.as_ref().is_none_or(|((search, ..), _)| search.trim().is_empty()) {
            self.texts = HashMap::new();
        }
        self.fresh = false;
        self.changes += 1;
    }

    /// The text of these is removed.
    pub fn forget(&mut self, ids: &[u64]) {
        self.texts.retain(|id, _| !ids.contains(id));
        self.stale();
    }

    pub fn let_go(&mut self) {
        self.texts = HashMap::new();
        self.found = None;
        self.stale();
    }
}

/// The items in which every searched word is found. First those it's about: the words are in the window
/// it was taken of or the date, or are `named` in the file's name or the link. Then those that only have
/// them in the text on the screen, or elsewhere in the path or the link. Both as they are in `items`.
fn found(search: &str, kinds: Kinds, items: &[Item], texts: &Texts) -> Vec<usize> {
    let search = simple(search);
    let words: Vec<&str> = search.split_whitespace().collect();
    let (mut about, mut others) = (Vec::new(), Vec::new());
    let none = Words::default();
    for (n, i) in items.iter().enumerate().filter(|(_, i)| kinds.is_empty() || kinds.contains(&i.kind)) {
        let read = texts.get(&i.id).unwrap_or(&none);
        let (name, url) = (simple(&i.file_name()), simple(&i.url));
        let is_about = |w: &&str| read.window.contains(*w) || i.time.contains(*w) || named(&name, w) || named(&url, w);
        if words.iter().all(is_about) {
            about.push(n);
        } else if words.iter().all(|w| is_about(w) || read.text.contains(w) || url.contains(w) || simple(&i.path).contains(w)) {
            others.push(n);
        }
    }
    about.append(&mut others);
    about
}

/// Is this word in a file's name or a link on purpose? They often are random letters, and any few of
/// those are in one of them. So it has to be the start of a word there, or all of it when it's short.
fn named(name: &str, word: &str) -> bool {
    let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    name.match_indices(word).any(|(at, _)| apart(name[..at].chars().next_back()) && (word.chars().count() > 3 || apart(name[at + word.len()..].chars().next())))
}

/// In small letters and without accents, as both what is searched and what is searched for: the
/// reader sometimes takes one accent for another.
pub fn simple(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        out.push_str(match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
            'æ' => "ae",
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
            'ð' | 'ď' | 'đ' => "d",
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
            'ĥ' | 'ħ' => "h",
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
            'ĵ' => "j",
            'ķ' => "k",
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
            'ñ' | 'ń' | 'ņ' | 'ň' => "n",
            'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
            'œ' => "oe",
            'ŕ' | 'ŗ' | 'ř' => "r",
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
            'ß' => "ss",
            'þ' => "th",
            'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
            'ŵ' => "w",
            'ý' | 'ÿ' | 'ŷ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            // An accent of its own, after its letter.
            '\u{300}'..='\u{36f}' => "",
            c => {
                out.push(c);
                continue;
            }
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn words(window: &str, text: &str) -> Words {
        Words { window: simple(window), text: simple(text) }
    }

    /// What it's a picture of comes before what's only written in it, and the newest first in both.
    #[test]
    fn the_window_comes_first() {
        let item = |id: u64, path: &str, url: &str| {
            let mut i = serde_json::from_value::<Item>(serde_json::json!({"id": id, "kind": "Image", "path": path, "unix": 1, "url": url})).unwrap();
            i.time = format!("2026-12-{:02} 10:00:00", 30 - id);
            i
        };
        let mut items = [
            item(1, "C:/Blocks/browser_a.png", ""),
            item(2, "C:/x/javaw_b.png", "https://x.test/one"),
            item(3, "C:/x/browser_c.png", ""),
            item(4, "C:/x/blocks_d.png", ""),
            item(5, "C:/x/browser_e.png", ""),
            item(6, "C:/x/browser_f.png", "https://x.test/blocks"),
            item(7, "C:/x/javaw_g.mp4", ""),
        ];
        let texts = HashMap::from([
            (1, words("browser News", "Weather")),
            (2, words("javaw Blocks 1.21 Ünderground", "")),
            (3, words("browser News", "Projects\nBlocks\nGarden")),
            (5, words("", "Blocks for sale")),
            (7, words("javaw Blocks 1.21", "")),
        ]);
        for (search, ids) in [
            ("", vec![0, 1, 2, 3, 4, 5, 6]),
            // In the window, a name, a link; then in the text and the folder.
            ("blocks", vec![1, 3, 5, 6, 0, 2, 4]),
            ("BLOCKS 1.21", vec![1, 6]),
            ("underground", vec![1]),
            // One word about the window and one in its text is weaker than both about it.
            ("news garden", vec![2]),
            ("browser blocks", vec![5, 0, 2, 4]),
            ("blocks 2026-12-28", vec![1]),
            ("2026-12-27 blocks", vec![2]),
            ("blocks nowhere", vec![]),
        ] {
            assert_eq!(found(search, &[], &items, &texts), ids, "{search}");
        }
        // A list of some kinds only.
        items[6].kind = Kind::Video;
        assert_eq!(found("blocks", &[Kind::Video], &items, &texts), [6]);
        assert_eq!(found("", &[Kind::Video, Kind::Gif], &items, &texts), [6]);
        assert_eq!(found("blocks", &[Kind::Image], &items, &texts), [1, 3, 5, 0, 2, 4]);
    }

    /// Random letters in a name or a link say nothing about the picture.
    #[test]
    fn random_names_come_later() {
        for (name, word, is) in [
            ("2buztmvke7.png", "mvke", false), ("mc7buztmvk.png", "mc", false), ("firefox_mc7buztmvk.png", "mc", false), ("abc7buztmc.png", "mc", false),
            ("mc_server.png", "mc", true), ("my mc (2).png", "mc", true), ("minecraft_2buztmvke7.png", "mine", true), ("minecraft_2buztmvke7.png", "craft", false),
            ("mcmc mc.png", "mc", true), ("https://x.test/amc4.png", "mc", false), ("https://mc.test/a4.png", "mc", true), ("2026-12-22 a.png", "12-22", true),
            ("ølmc.png", "mc", false), ("", "mc", false),
        ] {
            assert_eq!(named(name, word), is, "{word} in {name}");
        }
        let item = |id: u64, name: &str, url: &str| serde_json::from_value::<Item>(serde_json::json!({"id": id, "kind": "Image", "path": format!("C:/x/{name}"), "unix": 1, "url": url})).unwrap();
        let items = [item(1, "2BuZMcvKE7.png", ""), item(2, "a.png", "https://x.test/aMC4.png"), item(3, "b.png", ""), item(4, "MC_server.png", ""), item(5, "c.png", "")];
        let texts = HashMap::from([(3, words("browser News", "MC")), (5, words("javaw MC 1.21", ""))]);
        // All of them are still found.
        assert_eq!(found("mc", &[], &items, &texts), [3, 4, 0, 1, 2]);
    }

    #[test]
    fn found_by_text() {
        let item = |id, path: &str| serde_json::from_value::<Item>(serde_json::json!({"id": id, "kind": "Image", "path": path, "unix": 1, "url": "https://x.test/Abc"})).unwrap();
        let mut items = vec![item(1, "C:/x/firefox_1.png"), item(2, "C:/x/2.png")];
        items[1].time = "2026-12-22 20:09:00".into();
        let texts = HashMap::from([(1, words("", "Blåbær og\nRØD grøt")), (2, words("", "Faktura\nCafe\u{301} Straße"))]);
        for (search, ids) in [
            ("", vec![0, 1]), (" ", vec![0, 1]), ("firefox", vec![0]), ("blabaer", vec![0]), ("rød BLÅBÆR", vec![0]), ("grot firefox", vec![0]),
            ("faktura 2026-12-22", vec![1]), ("café strasse", vec![1]), ("abc", vec![0, 1]), ("blåbær faktura", vec![]),
        ] {
            assert_eq!(found(search, &[], &items, &texts), ids, "{search}");
        }
    }

    /// Removed text leaves the memory too, also when it was just being read from the file.
    #[test]
    fn the_search_in_the_window() {
        let items: Vec<Item> = [1, 2].map(|id| serde_json::from_value(serde_json::json!({"id": id, "kind": "Image", "path": format!("{id}.png"), "unix": 1})).unwrap()).into();
        let texts = || HashMap::from([(1, words("", "secret")), (2, words("other", ""))]);
        let mut s = Search::default();
        assert!(s.find("secret", &[], &items, 0).is_empty());
        let since = s.to_load().unwrap();
        assert!(s.to_load().is_none());
        s.loaded(since, texts());
        assert!(s.to_load().is_none() && *s.find("secret", &[], &items, 0) == [0]);
        assert!(Rc::ptr_eq(&s.find("secret", &[], &items, 0), &s.find("secret", &[], &items, 0)));
        assert!(s.find("secret", &[], &items[1..], 1).is_empty());
        s.stale();
        assert_eq!(*s.find("secret", &[], &items, 1), [0]);
        let since = s.to_load().unwrap();
        s.forget(&[1]);
        s.loaded(since, texts());
        assert!(s.find("secret", &[], &items, 1).is_empty() && *s.find("other", &[], &items, 1) == [1]);
        assert!(s.to_load().is_some());
        s.let_go();
        assert!(s.texts.is_empty() && s.find("other", &[], &items, 1).is_empty());
    }

    /// Time of one search: cargo test --release -- --ignored text_search_speed --nocapture
    #[test]
    #[ignore]
    fn text_search_speed() {
        let items: Vec<Item> = (0..5000).map(|i| serde_json::from_value(serde_json::json!({"id": i, "kind": "Image", "path": format!("C:/Users/x/Documents/Sharecrab/Screenshots/2026-12/firefox_{i}.png"), "unix": 1})).unwrap()).collect();
        let texts: Texts = (0..5000).map(|i| (i, words("browser Some page or other", &format!("Lorem ipsum {i} dolor sit amet ").repeat(100)))).collect();
        let t = Instant::now();
        let n = found("nowhere dolor", &[], &items, &texts).len();
        eprintln!("{n} found in {:?}", t.elapsed());
    }
}
