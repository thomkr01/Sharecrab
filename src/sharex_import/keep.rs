//! What an import brought becomes Sharecrab's.

use super::Outcome;
use crate::history::{places, Item};
use crate::settings::Settings;
use serde_json::Value;

impl Outcome {
    /// Make it Sharecrab's: into the settings, and into the history that has `items` now.
    pub fn keep(&mut self, settings: &crate::locks::Mutex<Settings>, items: &[Item]) {
        if let Ok(mut g) = settings.lock() {
            self.onto(&g, items);
            *g = self.settings.clone();
        }
        self.settings.save();
        // Only the lines that the import changed or added are written.
        let line = |i: &Item| serde_json::to_string(i).unwrap_or_default();
        let was: std::collections::HashMap<u64, String> = items.iter().map(|i| (i.id, line(i))).collect();
        let changed: Vec<Item> = self.items.iter().filter(|i| was.get(&i.id) != Some(&line(i))).cloned().collect();
        crate::history::change(move |all| crate::history::put(all, changed.clone()));
    }

    /// What the import changed, on top of what the settings and the history are by now: captures
    /// and choices made while it ran stay.
    pub fn onto(&mut self, now: &Settings, items: &[Item]) {
        let fields = |s: &Settings| serde_json::to_value(s).ok();
        if let (Some(from), Some(Value::Object(new)), Some(mut all)) = (fields(&self.from.0), fields(&self.settings), fields(now)) {
            for (k, v) in new {
                if from[&k] != v {
                    all[&k] = v;
                }
            }
            if let Ok(s) = serde_json::from_value(all) {
                self.settings = s;
            }
        }
        let was: std::collections::HashMap<u64, &Item> = self.from.1.iter().map(|i| (i.id, i)).collect();
        let mut out: std::collections::HashMap<u64, Item> = std::mem::take(&mut self.items).into_iter().map(|i| (i.id, i)).collect();
        for i in items {
            let mut i = i.clone();
            if let (Some(new), Some(was)) = (out.remove(&i.id), was.get(&i.id)) {
                if new.path != was.path {
                    i.path = new.path;
                }
                if i.url.is_empty() && was.url.is_empty() {
                    (i.url, i.uploads) = (new.url, new.uploads);
                } else if (&i.url, &i.uploads) == (&new.url, &was.uploads) {
                    // (Its delete page.)
                    i.uploads = new.uploads;
                }
                i.more.extend(new.more);
            }
            self.items.push(i);
        }
        // Those that weren't in the history before; one that was, and is gone now, was removed.
        let mut new: Vec<Item> = out.into_values().filter(|i| !was.contains_key(&i.id)).collect();
        // (ShareX's files can have come in by themselves meanwhile, at the first start: these get what the import knows.
        // One from before the import keeps its own: it can be a picture that was edited since.)
        let there: std::collections::HashMap<String, usize> = self.items.iter().enumerate().filter(|(_, i)| !was.contains_key(&i.id)).flat_map(|(n, i)| places(i).map(move |p| (p, n))).collect();
        new.retain(|i| {
            let Some(n) = places(i).find_map(|p| there.get(&p)) else { return true };
            let known = &mut self.items[*n];
            known.path = i.path.clone();
            if known.url.is_empty() {
                (known.url, known.uploads) = (i.url.clone(), i.uploads.clone());
            }
            known.more.extend(i.more.clone());
            false
        });
        self.items.extend(new);
        self.items.sort_by_key(|i| std::cmp::Reverse(i.unix));
    }
}
