//! Deleting a capture, here and online.

use super::*;
use crate::sys::words::BIN;

impl App {
    pub(in crate::ui) fn delete_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let answer = App::with(cx, |app, yes: bool, _, cx| app.delete_asked(yes, cx));
        let (gone, it) = self.deleting.as_ref()?;
        let name = it.file_name();
        let count = |f: fn(&str) -> bool| it.uploads.iter().filter(|(_, k)| f(k)).count();
        let pages = count(|k| crate::upload::delete_page(k).is_some());
        let kept = count(str::is_empty);
        let direct = it.uploads.len() - pages - kept;
        let (what, yes) = match gone {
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
        };
        Some(ask_delete(what, yes, answer).into_any_element())
    }

    /// The question's answer.
    pub(in crate::ui) fn delete_asked(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some((gone, it)) = self.deleting.take().filter(|_| yes) else { return };
        let (owner, id) = (self.hwnd, it.id);
        let used = crate::working::InUse::start(Path::new(&it.path));
        match gone {
            Gone::Entry => self.remove_item(id, cx),
            Gone::Online => self.delete_online(it, cx),
            // The file leaves the list once it's gone, unless its line holds what deletes its upload.
            Gone::File => in_background_as(
                cx,
                Code::Delete,
                move || {
                    let was = std::fs::metadata(&it.path).and_then(|m| Ok((m.len(), m.modified()?))).ok();
                    crate::viewer::recycle(Path::new(&it.path), owner).then_some((it, was))
                },
                move |app, done, cx| {
                    drop(used);
                    let Some((it, was)) = done.flatten() else { return };
                    let name = crate::os::files::one_name(Path::new(&it.path));
                    let (ids, paths): (Vec<u64>, Vec<String>) =
                        app.items.iter().filter(|i| crate::os::files::one_name(Path::new(&i.path)) == name).map(|i| (i.id, i.path.clone())).unzip();
                    app.search.forget(&ids);
                    if app.items.iter().any(|i| i.id == id && !i.deletable()) {
                        app.remove_item(id, cx);
                    }
                    match was.filter(|_| !app.looked.goes_on()) {
                        Some(was) => {
                            paths.iter().for_each(|p| app.file_seen(p.clone(), false, cx));
                            app.forget_small(paths, Some(was), cx);
                            app.forget_text(ids, cx);
                        }
                        None => {
                            app.look_for_files(cx);
                            app.tidy_thumbs(cx);
                        }
                    }
                },
            ),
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
                        if let Some(it) = app.items.iter_mut().find(|i| i.id == id) {
                            it.upload_gone(&key);
                            history::append(it);
                        }
                    }
                    Err(e) => faults::report(Code::DeleteOnline, e),
                }
            }
            if gone > 0 {
                app.toast(if total == 1 { "Online copy deleted.".to_string() } else { format!("{gone} of {total} online copies deleted.") }, false);
            }
            // The after-upload window closes when its own link is gone.
            let left = |url: &str| app.items.iter().any(|i| i.id == id && (i.url == url || i.uploads.iter().any(|(l, _)| l == url)));
            if app.after_upload.as_ref().is_some_and(|v| v.item.id == id && !left(&v.url)) {
                app.after_upload = None;
            }
        });
    }

    pub(in crate::ui) fn remove_item(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(pos) = self.items.iter().position(|i| i.id == id) {
            let known = self.looked.new(&self.items) == Some(0);
            let it = self.items.remove(pos);
            // (Nothing is new by that.)
            if known {
                self.looked.at(&self.items);
            }
            self.thumbs.forget(&it.path, cx);
            self.search.forget(&[id]);
            history::remove(id);
            self.forget_text(vec![id], cx);
            if !self.items.iter().any(|i| i.path == it.path) {
                self.forget_small(vec![it.path], None, cx);
            }
        }
    }

    /// Their text goes from the disk. (That file can be long: the window doesn't wait for it.)
    fn forget_text(&self, ids: Vec<u64>, cx: &mut Context<Self>) {
        let index = self.index.clone();
        // (On a thread that Sharecrab waits for when it ends.)
        let gone = crate::working::spawn_as(Code::Delete, move || index.removed(ids.into_iter().collect()));
        let gone = faults::background(cx.background_executor(), Code::Background, move || _ = gone.join());
        cx.spawn(async move |this, cx| {
            gone.await;
            // The search may have read it just before.
            let _ = this.update(cx, |app: &mut App, cx| {
                app.search.stale();
                app.wake_reader();
                cx.notify();
            });
        })
        .detach();
    }
}
