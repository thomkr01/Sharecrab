//! Deleting a capture, here and online.

use super::*;
use crate::sys::words::BIN;
use crate::textindex::Known;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;

/// A file's size and time before it was deleted.
pub(super) type Was = Option<crate::thumbs::Stamp>;

/// How many weren't deleted. One that was gone before isn't one of them, but one on a drive that is gone is.
fn stayed(paths: &[&Path], gone: &[bool], drive_there: impl Fn(&Path) -> bool) -> usize {
    paths.iter().zip(gone).filter(|(path, gone)| !**gone && (path.symlink_metadata().is_ok() || !drive_there(path))).count()
}

impl App {
    pub(in crate::ui) fn delete_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let answer = App::with(cx, |app, yes: bool, _, cx| app.delete_asked(yes, cx));
        let (gone, all) = self.deleting.as_ref()?;
        let (what, yes) = match all.as_slice() {
            [it] => question(*gone, it),
            all => question_of_several(*gone, all),
        };
        Some(ask_delete(what, yes, answer).into_any_element())
    }

    /// The question's answer.
    pub(in crate::ui) fn delete_asked(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some((gone, all)) = self.deleting.take().filter(|_| yes) else { return };
        match gone {
            Gone::Entry => self.remove_with_undo(&all.iter().map(|i| i.id).collect(), cx),
            Gone::Online => all.into_iter().for_each(|it| self.delete_online(it, cx)),
            Gone::File => self.delete_files(all, cx),
        }
    }

    /// The files leave the list once they're gone, unless their line holds what deletes their upload.
    fn delete_files(&mut self, all: Vec<Item>, cx: &mut Context<Self>) {
        let owner = self.hwnd;
        let asked = std::time::Instant::now();
        let used: Vec<_> = all.iter().map(|it| crate::working::InUse::start(Path::new(&it.path))).collect();
        in_background_as(
            cx,
            Code::Delete,
            move || {
                let paths: Vec<&Path> = all.iter().map(|it| Path::new(&it.path)).collect();
                let was: Vec<_> = paths.iter().map(|p| std::fs::metadata(p).and_then(|m| Ok((m.len(), m.modified()?))).ok()).collect();
                let (gone, told) = crate::viewer::recycle(&paths, owner);
                let kept = stayed(&paths, &gone, crate::os::files::drive_there);
                let gone: HashMap<String, (u64, Was)> = all.iter().zip(was).zip(gone).filter(|(_, gone)| *gone).map(|((it, was), _)| (crate::os::files::one_name(Path::new(&it.path)), (it.id, was))).collect();
                (gone, if told { 0 } else { kept }, all.len())
            },
            move |app, done, cx| {
                drop(used);
                let Some((gone, kept, of)) = done else { return };
                // (Of a single one it's seen. Those that couldn't go were told about: these are left, as the person said no to
                // deleting them for good.)
                if kept > 0 && of > 1 {
                    app.toast(format!("{kept} of {of} files weren't deleted."), false);
                }
                if !gone.is_empty() {
                    app.files_deleted(&gone, asked, cx);
                }
            },
        );
    }

    /// `gone`: by their names, which entry each was deleted from, and how the file was. `asked`: when the person said so.
    pub(super) fn files_deleted(&mut self, gone: &HashMap<String, (u64, Was)>, asked: std::time::Instant, cx: &mut Context<Self>) {
        self.undo_ends(asked);
        // (A file can be in the history more than once.)
        let of_them = self.items.iter().filter_map(|i| Some((i, gone.get(&crate::os::files::one_name(Path::new(&i.path)))?)));
        // (All selected entries of it leave, and not only the one that stood for them.)
        let from: HashSet<u64> = gone.values().map(|(id, _)| *id).collect();
        let leaves = |i: &Item| !i.deletable() && (from.contains(&i.id) || self.picks.marked() && self.picks.has(i.id));
        let leave: HashSet<u64> = of_them.clone().filter(|(i, _)| leaves(i)).map(|(i, _)| i.id).collect();
        let stays: HashSet<String> = of_them.clone().filter(|(i, _)| !leave.contains(&i.id)).map(|(i, _)| crate::os::files::one_name(Path::new(&i.path))).collect();
        let (ids, small): (Vec<u64>, Vec<(String, Was)>) = of_them.map(|(i, (_, was))| (i.id, (i.path.clone(), *was))).unzip();
        self.search.forget(&ids);
        let left = self.remove_items(&leave, None, cx);
        self.binned.extend(left.into_iter().filter_map(|(next, i)| {
            let name = crate::os::files::one_name(Path::new(&i.path));
            Some((gone.get(&name)?.1?, stays.contains(&name), next, i))
        }));
        if small.iter().all(|(_, was)| was.is_some()) && !self.looked.goes_on() {
            small.iter().for_each(|(p, _)| self.file_seen(p.clone(), false, cx));
            self.forget_small(small, cx);
            self.forget_text(ids.into_iter().collect(), None, cx);
        } else {
            self.look_for_files(cx);
            self.tidy_thumbs(cx);
        }
    }

    /// "Remove from history". What deletes the upload goes with the entry, so that's asked first.
    pub(super) fn remove_asked(&mut self, all: Vec<Item>, cx: &mut Context<Self>) {
        if all.iter().any(Item::deletable) {
            self.deleting = Some((Gone::Entry, all));
        } else {
            self.remove_with_undo(&all.iter().map(|i| i.id).collect(), cx);
        }
    }

    /// Delete a file's uploads. A link goes only when its host said the upload is gone.
    pub(super) fn delete_online(&mut self, it: Item, cx: &mut Context<Self>) {
        let total = it.uploads.len();
        let (pages, keys): (Vec<String>, Vec<String>) = it.uploads.into_iter().map(|(_, k)| k).filter(|k| !k.is_empty()).partition(|k| crate::upload::delete_page(k).is_some());
        if !pages.is_empty() {
            pages.iter().filter_map(|k| crate::upload::delete_page(k)).for_each(tasks::open_url);
            self.toast("Delete it on the page in your browser. Its link stays here: Sharecrab can't see whether it's deleted.", false);
        }
        if keys.is_empty() {
            return;
        }
        self.toast("Deleting the online copy\u{2026}", false);
        let (s, id) = (self.shared.settings(), it.id);
        self.deleting_online.push(id);
        let work = move || keys.into_iter().map(|k| (crate::upload::remove(&s, &k), k)).collect::<Vec<_>>();
        in_background_as(cx, Code::DeleteOnline, work, move |app, done, _| {
            app.deleting_online.retain(|i| *i != id);
            let mut gone = 0;
            for (r, key) in done.into_iter().flatten() {
                match r {
                    Ok(()) => {
                        gone += 1;
                        app.change_item(id, |it| it.upload_gone(&key));
                    }
                    Err(e) => faults::report(Code::DeleteOnline, e),
                }
            }
            if gone > 0 {
                app.toast(if total == 1 { "Online copy deleted.".to_string() } else { format!("{gone} of {total} online copies deleted.") }, false);
            }
            // The after-upload window goes when its own link is gone.
            let left = |url: &str| app.items.iter().any(|i| i.id == id && (i.url == url || i.uploads.iter().any(|(l, _)| l == url)));
            app.after_upload.retain(|v| v.item.id != id || left(&v.url));
        });
    }

    /// Takes these out of the history: each with the id of the next one that stays. `tell` gets their text once it
    /// has left the disk.
    pub(in crate::ui) fn remove_items(&mut self, ids: &HashSet<u64>, tell: Option<Sender<Known>>, cx: &mut Context<Self>) -> Vec<(Option<u64>, Item)> {
        if !self.items.iter().any(|i| ids.contains(&i.id)) {
            return Vec::new();
        }
        let known = self.looked.new(&self.items) == Some(0);
        let out = take_out(&mut self.items, ids);
        // (Nothing is new by that.)
        if known {
            self.looked.at(&self.items);
        }
        let ids: Vec<u64> = out.iter().map(|(_, it)| it.id).collect();
        self.search.forget(&ids);
        history::remove(&ids);
        self.forget_text(ids.into_iter().collect(), tell, cx);
        out.iter().for_each(|(_, it)| self.thumbs.forget(&it.path, cx));
        let mut left: HashSet<&str> = out.iter().map(|(_, it)| &*it.path).collect();
        self.items.iter().for_each(|i| _ = left.remove(&*i.path));
        self.forget_small(left.into_iter().map(|p| (p.to_string(), None)).collect(), cx);
        out
    }

    /// Their text goes from the disk, to `tell` if somebody may want it back.
    fn forget_text(&mut self, ids: HashSet<u64>, tell: Option<Sender<Known>>, cx: &mut Context<Self>) {
        self.change_text(cx, move |index| {
            let known = index.removed(ids);
            // (Nobody waits for it any more: then it's gone.)
            if let Some(tell) = tell {
                let _ = tell.send(known);
            }
        }, |_, _| {});
    }

    /// Something that changes the text file, which can be long: the window doesn't wait for it. One after the other,
    /// as they were asked for.
    pub(in crate::ui) fn change_text(&mut self, cx: &mut Context<Self>, job: impl FnOnce(&Index) + Send + 'static, then: impl FnOnce(&mut App, &mut Context<App>) + 'static) {
        let index = self.index.clone();
        let (ended, next) = std::sync::mpsc::channel::<()>();
        let before = self.text_changes.replace(next);
        // (On a thread that Sharecrab waits for when it ends.)
        let done = crate::working::spawn_as(Code::Delete, move || {
            // (It has ended too when it broke off.)
            let _ended = ended;
            before.into_iter().for_each(|before| _ = before.recv());
            job(&index);
        });
        let done = faults::background(cx.background_executor(), Code::Background, move || _ = done.join());
        cx.spawn(async move |this, cx| {
            done.await;
            // The search may have read it just before.
            let _ = this.update(cx, |app: &mut App, cx| {
                app.search.stale();
                app.wake_reader();
                then(app, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// What is asked about one capture, and the button that does it.
fn question(gone: Gone, it: &Item) -> (String, &'static str) {
    let name = it.file_name();
    let count = |f: fn(&str) -> bool| it.uploads.iter().filter(|(_, k)| f(k)).count();
    let pages = count(|k| crate::upload::delete_page(k).is_some());
    let kept = count(str::is_empty);
    let direct = it.uploads.len() - pages - kept;
    match gone {
        Gone::File if it.deletable() => (format!("{name} goes to {BIN}. Its online copy stays, and so does its line in the history, to delete that copy later."), "Delete"),
        Gone::File if !it.url.is_empty() => (format!("{name} goes to {BIN}. Its online copy stays online."), "Delete"),
        Gone::File => (format!("{name} goes to {BIN}."), "Delete"),
        Gone::Entry => (format!("If {name} is still online, it stays there, and Sharecrab can't delete it any more."), "Remove"),
        Gone::Online => {
            let mut what = match direct {
                0 => String::new(),
                1 => format!("An online copy of {name} is deleted. Its link stops working. "),
                n => format!("{n} online copies of {name} are deleted. Their links stop working. "),
            };
            if pages > 0 {
                what += &format!("The page that deletes {} of {name} opens in your browser. ", if direct > 0 { "another online copy" } else { "the online copy" });
            }
            if kept > 0 {
                what += "Another online copy can't be deleted and stays online.";
            }
            (what.trim_end().to_string(), if direct > 0 { "Delete" } else { "Open page" })
        }
    }
}

/// The same about several.
fn question_of_several(gone: Gone, all: &[Item]) -> (String, &'static str) {
    let n = all.len();
    let keys = all.iter().filter(|i| i.deletable()).count();
    let online = all.iter().any(|i| !i.url.is_empty());
    match gone {
        Gone::File if keys > 0 => (format!("{n} files go to {BIN}. Their online copies stay. The lines of {keys} stay in the history too, to delete those copies later."), "Delete"),
        Gone::File if online => (format!("{n} files go to {BIN}. Their online copies stay online."), "Delete"),
        Gone::File => (format!("{n} files go to {BIN}."), "Delete"),
        Gone::Entry => (format!("{n} captures leave the history. If {keys} of them {} still online, Sharecrab can't delete {} there any more.", if keys == 1 { "is" } else { "are" }, if keys == 1 { "it" } else { "them" }), "Remove"),
        Gone::Online => (format!("The online copies of {n} captures are deleted. Their links stop working."), "Delete"),
    }
}

#[test]
fn several_are_asked_about_with_their_number() {
    let item = |id: u64, url: &str, key: &str| {
        let mut i: Item = serde_json::from_str(&format!(r#"{{"id":{id},"kind":"File","path":"{id}.png","unix":0}}"#)).unwrap();
        if !url.is_empty() {
            i.uploaded(url.into(), (!key.is_empty()).then(|| key.into()));
        }
        i
    };
    let asks = |gone, all: &[Item]| question_of_several(gone, all).0;
    let (plain, kept, key) = (item(1, "", ""), item(2, "https://x.test/a", ""), item(3, "https://x.test/b", "k"));
    assert_eq!(asks(Gone::File, &[plain.clone(), plain.clone()]), format!("2 files go to {BIN}."));
    assert!(asks(Gone::File, &[plain.clone(), kept.clone()]).ends_with("stay online."));
    assert!(asks(Gone::File, &[plain.clone(), kept, key.clone()]).contains("3 files go") && asks(Gone::Entry, &[plain, key]).contains("If 1 of them is still online"));
}

#[test]
fn files_of_a_drive_that_is_gone_were_not_deleted() {
    let (there, missing) = (std::env::current_exe().unwrap(), Path::new("no-such-file-here"));
    let count = |gone: [bool; 2], drive: bool| stayed(&[&there, missing], &gone, |_| drive);
    assert_eq!([count([false, true], true), count([false, false], true), count([false, false], false), count([true, true], false)], [1, 1, 2, 0]);
}
