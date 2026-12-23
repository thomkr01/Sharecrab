//! The search in the gallery and the history: which items fit what is typed, and in which order. The
//! texts come from textindex.rs; the pages only show what is found here.

use crate::history::Item;
use std::collections::HashMap;
use std::rc::Rc;

/// The search as the window uses it. The texts are in memory only as long as they're of use, and what
/// was found is kept until something changes: it's asked for at every draw.
#[derive(Default)]
pub struct Search {
    texts: HashMap<u64, String>,
    /// `texts` is what the file holds.
    fresh: bool,
    loading: bool,
    /// How often the texts changed.
    changes: u64,
    found: Option<((String, u64, u64), Rc<Vec<usize>>)>,
}

impl Search {
    /// The places of what is found in `items`, which changed `version` times.
    pub fn find(&mut self, search: &str, items: &[Item], version: u64) -> Rc<Vec<usize>> {
        let this = (search.to_string(), version, self.changes);
        match &self.found {
            Some((f, places)) if *f == this => places.clone(),
            _ => {
                let places = Rc::new(found(search, items, &self.texts));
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
    pub fn loaded(&mut self, since: u64, texts: HashMap<u64, String>) {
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

/// The items in which every searched word is found: in the path, the date, the link or the text.
pub fn found(search: &str, items: &[Item], texts: &HashMap<u64, String>) -> Vec<usize> {
    let search = simple(search);
    let words: Vec<&str> = search.split_whitespace().collect();
    let fits = |i: &Item| {
        let own = [simple(&i.path), i.time.clone(), simple(&i.url)];
        words.iter().all(|w| own.iter().any(|t| t.contains(w)) || texts.get(&i.id).is_some_and(|t| t.contains(w)))
    };
    items.iter().enumerate().filter(|(_, i)| words.is_empty() || fits(i)).map(|(n, _)| n).collect()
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

    #[test]
    fn found_by_text() {
        let item = |id, path: &str| serde_json::from_value::<Item>(serde_json::json!({"id": id, "kind": "Image", "path": path, "unix": 1, "url": "https://x.test/Abc"})).unwrap();
        let mut items = vec![item(1, "C:/x/firefox_1.png"), item(2, "C:/x/2.png")];
        items[1].time = "2026-12-22 20:09:00".into();
        let texts = HashMap::from([(1, simple("Blåbær og\nRØD grøt")), (2, simple("Faktura\nCafe\u{301} Straße"))]);
        for (search, ids) in [
            ("", vec![0, 1]), (" ", vec![0, 1]), ("firefox", vec![0]), ("blabaer", vec![0]), ("rød BLÅBÆR", vec![0]), ("grot firefox", vec![0]),
            ("faktura 2026-12-22", vec![1]), ("café strasse", vec![1]), ("abc", vec![0, 1]), ("blåbær faktura", vec![]),
        ] {
            assert_eq!(found(search, &items, &texts), ids, "{search}");
        }
    }

    /// Removed text leaves the memory too, also when it was just being read from the file.
    #[test]
    fn the_search_in_the_window() {
        let items: Vec<Item> = [1, 2].map(|id| serde_json::from_value(serde_json::json!({"id": id, "kind": "Image", "path": format!("{id}.png"), "unix": 1})).unwrap()).into();
        let texts = || HashMap::from([(1, "secret".to_string()), (2, "other".to_string())]);
        let mut s = Search::default();
        assert!(s.find("secret", &items, 0).is_empty());
        let since = s.to_load().unwrap();
        assert!(s.to_load().is_none());
        s.loaded(since, texts());
        assert!(s.to_load().is_none() && *s.find("secret", &items, 0) == [0]);
        assert!(Rc::ptr_eq(&s.find("secret", &items, 0), &s.find("secret", &items, 0)));
        assert!(s.find("secret", &items[1..], 1).is_empty());
        s.stale();
        assert_eq!(*s.find("secret", &items, 1), [0]);
        let since = s.to_load().unwrap();
        s.forget(&[1]);
        s.loaded(since, texts());
        assert!(s.find("secret", &items, 1).is_empty() && *s.find("other", &items, 1) == [1]);
        assert!(s.to_load().is_some());
        s.let_go();
        assert!(s.texts.is_empty() && s.find("other", &items, 1).is_empty());
    }

    /// Time of one search: cargo test --release -- --ignored text_search_speed --nocapture
    #[test]
    #[ignore]
    fn text_search_speed() {
        let items: Vec<Item> = (0..5000).map(|i| serde_json::from_value(serde_json::json!({"id": i, "kind": "Image", "path": format!("C:/Users/x/Documents/Sharecrab/Screenshots/2026-12/firefox_{i}.png"), "unix": 1})).unwrap()).collect();
        let texts: HashMap<u64, String> = (0..5000).map(|i| (i, simple(&format!("Lorem ipsum {i} dolor sit amet ").repeat(100)))).collect();
        let t = Instant::now();
        let n = found("nowhere dolor", &items, &texts).len();
        eprintln!("{n} found in {:?}", t.elapsed());
    }
}
