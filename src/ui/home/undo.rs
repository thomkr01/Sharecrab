//! "Undo" after "Remove from history". What was removed has left the disk by then: it is kept in memory only,
//! until the next removal or the end of the program.

use super::*;
use crate::textindex::Known;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Instant;

/// What Ctrl+Z takes back.
pub(in crate::ui) enum Undo {
    Removed(Removed),
    /// Files were deleted last. An earlier removal doesn't come back by surprise.
    Deleted,
}

pub(in crate::ui) struct Removed {
    /// Each with the one that stood after it.
    items: Vec<(Option<u64>, Item)>,
    /// The text of the pictures, once it has left the disk.
    text: mpsc::Receiver<Known>,
    at: Instant,
    /// Those that stayed.
    others: HashSet<u64>,
}

impl Undo {
    /// This one, no longer to be taken back.
    fn take(&mut self, id: u64) -> Option<(Option<u64>, Item)> {
        let Undo::Removed(r) = self else { return None };
        let at = r.items.iter().position(|(_, i)| i.id == id)?;
        let one = r.items.remove(at);
        // (Those that stood before it come back before it.)
        r.items[..at].iter_mut().filter(|(next, _)| *next == one.0).for_each(|(next, _)| *next = Some(id));
        Some(one)
    }

    /// The removed ones, for what still happens to their files.
    pub(in crate::ui) fn items(&mut self) -> impl Iterator<Item = &mut Item> {
        let items = if let Undo::Removed(r) = self { &mut r.items[..] } else { &mut [] };
        items.iter_mut().map(|(_, i)| i)
    }
}

/// Takes these out of the list. Each comes with the id of the next one that stays.
pub(super) fn take_out(items: &mut Vec<Item>, ids: &HashSet<u64>) -> Vec<(Option<u64>, Item)> {
    let (mut out, mut stay) = (Vec::with_capacity(ids.len()), Vec::with_capacity(items.len()));
    let mut waits = 0;
    for item in items.drain(..) {
        if ids.contains(&item.id) {
            out.push((None, item));
        } else {
            out[waits..].iter_mut().for_each(|(next, _)| *next = Some(item.id));
            waits = out.len();
            stay.push(item);
        }
    }
    *items = stay;
    out
}

/// Puts them back where they were: before the one that stood after them, or where their time fits when that one
/// is gone too. What came back.
/// One can be there again already: a backup or ShareX's history brought it, without what was known of it here.
/// `imported`: files that came back under another number.
fn put_back(items: &mut Vec<Item>, removed: Vec<(Option<u64>, Item)>, imported: &HashMap<String, u64>) -> Vec<Item> {
    let there: HashSet<u64> = items.iter().map(|i| i.id).collect();
    let at: HashMap<u64, usize> = items.iter().enumerate().map(|(n, i)| (i.id, n)).collect();
    let mut back = Vec::new();
    let (mut before, mut last, mut lost) = (HashMap::<u64, Vec<Item>>::new(), Vec::new(), Vec::new());
    for (next, item) in removed {
        let known = at.get(&item.id).or_else(|| at.get(imported.get(&crate::os::files::one_name(Path::new(&item.path)))?));
        if let Some(n) = known {
            back.push(joined(&mut items[*n], item));
            continue;
        }
        back.push(item.clone());
        match next {
            Some(next) if there.contains(&next) => before.entry(next).or_default().push(item),
            Some(_) => lost.push(item),
            None => last.push(item),
        }
    }
    let mut all = Vec::with_capacity(items.len() + back.len());
    for item in items.drain(..) {
        all.extend(before.remove(&item.id).into_iter().flatten());
        all.push(item);
    }
    all.extend(last);
    // (The last first, so those of one second stay in their order.)
    for item in lost.into_iter().rev() {
        let at = all.iter().position(|i| i.unix <= item.unix).unwrap_or(all.len());
        all.insert(at, item);
    }
    *items = all;
    back
}

/// The files that ShareX's import brought since then, where they are and where ShareX had them. (`others` were there
/// before: two entries of one file stay two.)
fn imported(items: &[Item], others: &HashSet<u64>) -> HashMap<String, u64> {
    let new = items.iter().filter(|i| ["ShareX", "Imported"].contains(&i.source.as_str()) && !others.contains(&i.id));
    new.flat_map(|i| history::places(i).map(|p| (p, i.id))).collect()
}

/// `there` gets what the removed one knew. A link that only `there` has is newer.
fn joined(there: &mut Item, removed: Item) -> Item {
    let links = |i: &Item| if i.uploads.is_empty() { vec![(i.url.clone(), String::new())] } else { i.uploads.clone() };
    let (own, old) = (links(there), links(&removed));
    if there.id == removed.id {
        *there = removed;
    } else {
        (there.url, there.uploads) = (removed.url, removed.uploads);
    }
    for (link, key) in own.into_iter().filter(|(link, _)| !link.is_empty()) {
        match there.uploads.iter_mut().find(|(l, _)| *l == link) {
            Some((_, k)) if k.is_empty() => *k = key,
            Some(_) => {}
            None if key.is_empty() && old.iter().any(|(l, _)| *l == link) => {}
            None => there.uploaded(link, Some(key).filter(|k| !k.is_empty())),
        }
    }
    there.clone()
}

impl App {
    /// Takes them out of the history, with a way back.
    pub(super) fn remove_with_undo(&mut self, ids: &HashSet<u64>, cx: &mut Context<Self>) {
        let (tell, text) = mpsc::channel();
        let items = self.remove_items(ids, Some(tell), cx);
        let n = items.len();
        if n == 0 {
            return;
        }
        self.undo = Some(Undo::Removed(Removed { items, text, at: Instant::now(), others: self.items.iter().map(|i| i.id).collect() }));
        self.toasts.retain(|t| !t.undo);
        self.toast(if n == 1 { "Removed from history".to_string() } else { format!("{n} removed from history") }, false);
        self.toasts.iter_mut().last().into_iter().for_each(|t| t.undo = true);
    }

    /// Files were deleted: Ctrl+Z is about them now, unless something was removed after that was asked for.
    pub(super) fn undo_ends(&mut self, asked: Instant) {
        if matches!(&self.undo, Some(Undo::Removed(r)) if r.at > asked) {
            return;
        }
        self.undo = Some(Undo::Deleted);
        self.toasts.retain(|t| !t.undo);
    }

    /// Something about a capture that ended just now. One that was removed meanwhile knows it too, if it comes back.
    /// Where it's in the history.
    pub(in crate::ui) fn change_item(&mut self, id: u64, change: impl FnOnce(&mut Item)) -> Option<&Item> {
        if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
            change(it);
            history::append(it);
            return Some(it);
        }
        self.undo.iter_mut().flat_map(|u| u.items()).find(|i| i.id == id).map(change);
        None
    }

    /// This one is needed in the history, as it was when `item` was made: it comes back when it was removed.
    pub(in crate::ui) fn needed(&mut self, item: &Item, cx: &mut Context<Self>) {
        if !self.items.iter().any(|i| i.id == item.id) {
            let one = self.undo.as_mut().and_then(|u| u.take(item.id));
            // (The others that were removed with it can still come back, and so can their text.)
            let (tell, rest) = mpsc::channel();
            let text = match &mut self.undo {
                Some(Undo::Removed(r)) if one.is_some() => Some(std::mem::replace(&mut r.text, rest)),
                _ => None,
            };
            // (Removed long ago: where its time fits.)
            // (Under its own number, by which its new link is added.)
            self.come_back(vec![one.unwrap_or_else(|| (Some(0), item.clone()))], &HashMap::new(), text, tell, cx);
            if self.undo.as_mut().is_some_and(|u| matches!(u, Undo::Removed(r) if r.items.is_empty())) {
                self.undo = None;
                self.toasts.retain(|t| !t.undo);
            }
        }
    }

    /// These files are where they were before they were deleted, and as they were: their captures come back.
    pub(in crate::ui) fn out_of_the_bin(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        let (back, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.binned).into_iter().partition(|(.., i)| ids.contains(&i.id));
        self.binned = stay;
        // (One that was taken in again meanwhile is there already. Another entry of it that stayed is no such one.)
        let there: HashSet<_> = self.items.iter().map(|i| crate::os::files::one_name(Path::new(&i.path))).collect();
        let back: Vec<_> = back.into_iter().filter(|(_, stayed, _, i)| *stayed || !there.contains(&crate::os::files::one_name(Path::new(&i.path)))).map(|(.., next, i)| (next, i)).collect();
        if !back.is_empty() {
            self.come_back(back, &HashMap::new(), None, mpsc::channel().0, cx);
        }
    }

    /// Into the list, the history's file and all copies of it, and the text of their pictures. `rest` gets the text of
    /// the others. How many came back.
    fn come_back(&mut self, removed: Vec<(Option<u64>, Item)>, imported: &HashMap<String, u64>, text: Option<mpsc::Receiver<Known>>, rest: mpsc::Sender<Known>, cx: &mut Context<Self>) -> usize {
        let back = put_back(&mut self.items, removed, imported);
        history::put_back(&back.iter().map(|i| i.id).collect(), &self.items);
        let n = back.len();
        // (After the text has left the disk: else that would take it again.)
        self.change_text(cx, move |index| {
            let mut known = text.and_then(|t| t.recv().ok()).unwrap_or_default();
            // (What doesn't come back is read from the picture again.)
            if let Err(e) = index.put_back(&mut known, &back) {
                crate::applog::line(&format!("Error: the text of pictures couldn't be put back: {e}"));
            }
            let _ = rest.send(known);
        }, |app, cx| {
            // (Files can have gone meanwhile, or changed.)
            app.look_for_files(cx);
        });
        n
    }

    /// "Undo", or Ctrl+Z. Whether there was something to say or do.
    pub(in crate::ui) fn undo_removal(&mut self, cx: &mut Context<Self>) -> bool {
        let Removed { items, text, others, .. } = match self.undo.take() {
            None => return false,
            Some(Undo::Deleted) => {
                self.toast(format!("Deleted files are in {}. You can restore them there.", crate::sys::words::BIN), false);
                self.undo = Some(Undo::Deleted);
                return true;
            }
            Some(Undo::Removed(r)) => r,
        };
        self.toasts.retain(|t| !t.undo);
        let imported = imported(&self.items, &others);
        let n = self.come_back(items, &imported, Some(text), mpsc::channel().0, cx);
        self.toast(if n == 1 { "Back in the history".to_string() } else { format!("{n} back in the history") }, false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(ids: &[u64]) -> Vec<Item> {
        ids.iter().map(|id| serde_json::from_str(&format!(r#"{{"id":{id},"kind":"File","path":"{id}","unix":{id}}}"#)).unwrap()).collect()
    }

    fn ids(items: &[Item]) -> Vec<u64> {
        items.iter().map(|i| i.id).collect()
    }

    #[test]
    fn all_come_back_to_their_places() {
        for out in [&[9][..], &[1], &[5, 4], &[9, 7, 6, 2, 1], &[9, 8, 7, 6, 5, 4, 3, 2, 1], &[33]] {
            let mut list = items(&[9, 8, 7, 6, 5, 4, 3, 2, 1]);
            let removed = take_out(&mut list, &out.iter().copied().collect());
            assert!(ids(&list).iter().all(|id| !out.contains(id)) && list.len() + removed.len() == 9);
            // Something is captured before it's undone.
            list.insert(0, items(&[10]).remove(0));
            put_back(&mut list, removed, &HashMap::new());
            let back = ids(&list);
            assert_eq!(back, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1], "{out:?}");
        }
    }

    #[test]
    fn the_next_one_can_be_gone_too() {
        let mut list = items(&[9, 8, 7, 6, 5]);
        let removed = take_out(&mut list, &[8, 7].into());
        // The next one was deleted, and one is there again (from a backup).
        list.retain(|i| i.id != 6);
        list.insert(0, items(&[8]).remove(0));
        assert_eq!(ids(&put_back(&mut list, removed, &HashMap::new())), [8, 7]);
        assert_eq!(ids(&list), [8, 9, 7, 5]);
    }

    #[test]
    fn many_go_and_come_back() {
        let all: Vec<u64> = (0..100_000).rev().collect();
        let mut list = items(&all);
        let removed = take_out(&mut list, &all.iter().copied().filter(|id| id % 2 == 0).collect());
        assert_eq!((list.len(), removed.len()), (50_000, 50_000));
        put_back(&mut list, removed, &HashMap::new());
        assert_eq!(ids(&list), all);
    }

    /// The backup is from before the upload, or there was another one since.
    #[test]
    fn a_backup_takes_no_link_away() {
        let mut list = items(&[1]);
        list[0].uploaded("https://x.test/a".into(), Some("key".into()));
        let removed = take_out(&mut list, &[1].into());
        list.extend(items(&[1]));
        put_back(&mut list, removed.clone(), &HashMap::new());
        assert!(list.len() == 1 && list[0].deletable() && list[0].url == "https://x.test/a");
        list[0] = items(&[1]).remove(0);
        list[0].uploaded("https://x.test/b".into(), None);
        put_back(&mut list, removed, &HashMap::new());
        assert!(list[0].url == "https://x.test/b" && list[0].uploads.len() == 2);
    }

    /// Its file was moved out of ShareX's folder meanwhile, as a new entry.
    #[test]
    fn a_moved_file_comes_back_once() {
        let mut list = items(&[2, 1]);
        list[1].uploaded("https://x.test/a".into(), None);
        let removed = take_out(&mut list, &[1].into());
        let mut new = items(&[7]).remove(0);
        new.source = "ShareX".into();
        let new_path = new.path.clone();
        new.path = "1".into();
        new.moved_to(Path::new(&new_path));
        list.push(new);
        let places = imported(&list, &[2].into());
        put_back(&mut list, removed, &places);
        assert_eq!(ids(&list), [2, 7]);
        assert!(list[1].path == "7" && list[1].url == "https://x.test/a");
        // Two entries of one file are two.
        let mut list = items(&[4, 3]);
        list[0].path = list[1].path.clone();
        let removed = take_out(&mut list, &[3].into());
        list[0].source = "ShareX".into();
        let places = imported(&list, &[4].into());
        put_back(&mut list, removed, &places);
        assert_eq!(ids(&list), [4, 3]);
    }

    /// Asked for before, and ended after something else was removed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_late_deletion_leaves_a_newer_undo() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            *app.items = items(&[3, 2, 1]);
            let asked = Instant::now();
            app.remove_with_undo(&[1].into(), cx);
            app.files_deleted(&[("2".to_string(), (2, None))].into(), asked, cx);
            assert!(matches!(app.undo, Some(Undo::Removed(_))) && ids(&app.items) == [3]);
            app.files_deleted(&[("3".to_string(), (3, None))].into(), Instant::now(), cx);
            assert!(matches!(app.undo, Some(Undo::Deleted)));
        });
    }

    /// Its upload ended after it was removed: it's in the copies of the history again too, and the others can still come back.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_needed_one_comes_back_whole() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            *app.items = items(&[73, 72, 71]);
            app.items.iter().rev().for_each(|i| _ = history::append(i));
            app.remove_with_undo(&[72, 71].into(), cx);
            let one = items(&[72]).remove(0);
            app.needed(&one, cx);
            assert_eq!(ids(&app.items), [73, 72]);
            // (The line of the removal is what the copies go by.)
            let text = std::fs::read_to_string(history::path()).unwrap();
            let last = text.lines().rfind(|l| l.contains("\"id\":72,"));
            assert!(last.is_some_and(|l| !l.contains("\"path\":\"\"")), "{text}");
            assert!(app.undo_removal(cx));
            assert_eq!(ids(&app.items), [73, 72, 71]);
        });
    }

    /// A copy of its file came from ShareX's folder before: it's another one.
    #[cfg(target_os = "linux")]
    #[test]
    fn one_that_has_a_copy_comes_back_itself() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            *app.items = items(&[82, 81]);
            app.items[0].more.insert(history::SHAREX_PATH.into(), "81".into());
            app.remove_with_undo(&[81].into(), cx);
            assert!(app.undo_removal(cx));
            assert_eq!(ids(&app.items), [82, 81]);
            // The same while it is uploaded: its link finds it, also when its file was moved meanwhile.
            app.remove_with_undo(&[81, 82].into(), cx);
            app.items.push(items(&[83]).remove(0));
            app.items[0].more.insert(history::SHAREX_PATH.into(), "81".into());
            app.needed(&items(&[81]).remove(0), cx);
            app.change_item(81, |i| i.uploaded("https://x.test/a".into(), Some("key".into())));
            assert!(app.items.iter().any(|i| i.id == 81 && i.deletable()));
        });
    }

    /// It is from before the last upload.
    #[test]
    fn a_backup_brings_no_older_link_forward() {
        let mut list = items(&[1]);
        list[0].uploaded("https://x.test/a".into(), Some("a".into()));
        let backup = list[0].clone();
        list[0].uploaded("https://x.test/b".into(), Some("b".into()));
        let removed = take_out(&mut list, &[1].into());
        list.push(backup);
        put_back(&mut list, removed, &HashMap::new());
        assert_eq!(list[0].url, "https://x.test/b");
    }

    /// ShareX's import brought it back where it was.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_was_imported_again_comes_back_once() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            *app.items = items(&[92, 91]);
            app.remove_with_undo(&[91].into(), cx);
            // ShareX's import lists the same file under a new number.
            let mut new = items(&[93]).remove(0);
            (new.path, new.source) = ("91".into(), "Imported".into());
            app.items.push(new);
            assert!(app.undo_removal(cx));
            assert_eq!(app.items.iter().filter(|i| i.path == "91").count(), 1);
        });
    }

    /// The later one of two comes back first, as its upload ended.
    #[test]
    fn one_that_came_back_before_keeps_the_order() {
        let mut list = items(&[4, 3, 2, 1]);
        let out = take_out(&mut list, &[4, 3, 2].into());
        let mut undo = Undo::Removed(Removed { items: out, text: mpsc::channel().1, at: Instant::now(), others: [1].into() });
        for id in [3, 2] {
            let one = undo.take(id).unwrap();
            put_back(&mut list, vec![one], &HashMap::new());
        }
        let Undo::Removed(rest) = undo else { unreachable!() };
        put_back(&mut list, rest.items, &HashMap::new());
        assert_eq!(ids(&list), [4, 3, 2, 1]);
    }

    /// The one after them is gone too, and all are of one second.
    #[test]
    fn those_of_one_second_come_back_in_their_order() {
        let mut list = items(&[4, 3, 2, 1]);
        list.iter_mut().for_each(|i| i.unix = 7);
        let out = take_out(&mut list, &[4, 3].into());
        list.retain(|i| i.id != 2);
        put_back(&mut list, out, &HashMap::new());
        assert_eq!(ids(&list), [4, 3, 1]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn one_of_two_entries_comes_out_of_the_bin() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            let file = std::env::temp_dir().join(format!("sharecrab-bin-{:x}.pdf", crate::naming::random_u64()));
            std::fs::write(&file, "x").unwrap();
            let path = file.to_string_lossy().into_owned();
            *app.items = items(&[96, 95]);
            app.items.iter_mut().for_each(|i| i.path = path.clone());
            let was = crate::thumbs::stamp(&path);
            app.files_deleted(&[(path, (96, was))].into(), Instant::now(), cx);
            assert_eq!(ids(&app.items), [95]);
            app.out_of_the_bin(&[96], cx);
            std::fs::remove_file(&file).unwrap();
            assert_eq!(ids(&app.items), [96, 95]);
        });
    }
}
