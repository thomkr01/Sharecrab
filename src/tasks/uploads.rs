//! Sending captures to the chosen host: one, or several in one go.

use super::*;
use crate::outgoing::{self, Outgoing, Turn};
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn start_upload(shared: Arc<Shared>, item: Item) {
    start_upload_with(shared, item, false, false);
}

/// One upload, once it's its turn. None: it broke off, and that was told, or it was stopped while it waited.
fn send_one(shared: &Arc<Shared>, s: &Settings, item: &Item, says: String, way: &Arc<Way>, turn: Turn) -> Option<Result<crate::upload::Sent, String>> {
    let used = InUse::start(Path::new(&item.path));
    shared.send(Event::Uploading(says, way.clone()));
    let file = match Outgoing::open(Path::new(&item.path), way) {
        Ok(file) => file,
        Err(e) => return Some(Err(e)),
    };
    if !turn.wait() {
        return None;
    }
    // On a thread of its own: once everything is sent, only the server's answer is waited for, and a stop
    // doesn't wait for that.
    let (tell, told) = std::sync::mpsc::channel();
    let (to, up, with) = (shared.clone(), item.clone(), s.clone());
    faults::spawn(Code::Upload, move || {
        let sent = file.as_it_is_now().and_then(|file| crate::upload::send(&with, &file));
        // It's there all the same: its link goes into the history, so it can be deleted, and nowhere else.
        if let Err(std::sync::mpsc::SendError((Ok(sent), _used))) = tell.send((sent, used)) {
            to.send(Event::Uploaded { item: Box::new(up), url: sent.link, key: sent.key, copied: None, quiet: false });
        }
    });
    loop {
        match told.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok((sent, _used)) => return Some(sent),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(_) if way.stopped() => return Some(Err("stopped".into())),
            Err(_) => {}
        }
    }
}

/// The link as the settings want it.
fn shortened(s: &Settings, url: String) -> String {
    if s.shorten_url { faults::attempt(Code::Shorten, || crate::extras::shorten(&url)).unwrap_or(url) } else { url }
}

/// It went to another place than the chosen one: said also when the window is in the tray.
fn say_other_place(shared: &Shared, note: String) {
    crate::applog::line(&note);
    crate::native::message("Uploaded to another place", &note);
    shared.send(Event::Status(note));
}

/// Upload; `delete_after`: the file is deleted from this PC once it's uploaded.
pub fn start_upload_with(shared: Arc<Shared>, item: Item, delete_after: bool, by_itself: super::ByItself) {
    let used = InUse::start(Path::new(&item.path));
    let way = Way::new();
    let turn = Turn::queue(&way);
    spawn_as(Code::Upload, move || {
        let _used = used;
        let s = shared.settings();
        let says = format!("Uploading {} to {}…", item.file_name(), s.service.short());
        match send_one(&shared, &s, &item, says, &way, turn) {
            Some(Ok(crate::upload::Sent { link, key, note })) => {
                let url = shortened(&s, link);
                if s.show_qr {
                    shared.send(Event::ShowQr(url.clone(), by_itself));
                }
                let copied = s.copy_url.then(|| copy_text(&url));
                if s.open_url {
                    open_url(&url);
                }
                if s.share_url {
                    faults::attempt(Code::Share, || share_link(&s, &url));
                }
                if s.after_upload_window {
                    shared.send(Event::AfterUpload(Box::new((item.clone(), url.clone())), by_itself));
                }
                shared.send(Event::Uploaded { item: Box::new(item.clone()), url, key, copied, quiet: false });
                if let Some(note) = note {
                    say_other_place(&shared, note);
                }
                if delete_after {
                    let path = Path::new(&item.path);
                    crate::squeeze::forget(path);
                    let delete = || if way.still_there(path)? { std::fs::remove_file(path) } else { Err(std::io::Error::other("another file was saved at its place meanwhile")) };
                    match Index::new().change(&[path], delete) {
                        Ok(()) => {
                            shared.send(Event::Status(format!("{} deleted from this PC after uploading", item.file_name())));
                            shared.send(Event::FileGone);
                        }
                        Err(e) => faults::report(Code::AfterUpload, e),
                    }
                }
            }
            None => {}
            Some(Err(_)) if way.stopped() => shared.send(Event::Status("Upload stopped.".into())),
            Some(Err(e)) => faults::report(Code::Upload, e),
        }
    });
}

/// After so many failures in a row the others aren't tried: the network or the host is gone.
const FAILURES: usize = 3;

/// Several that were chosen together, and what came of them.
struct Several {
    items: Vec<Item>,
    next: AtomicUsize,
    /// Each with its place.
    links: Mutex<Vec<(usize, String)>>,
    failed: AtomicUsize,
    /// The first one that failed, and why.
    why: Mutex<Option<(String, String)>>,
    elsewhere: Mutex<Option<String>>,
    /// Of all of them: whether they were stopped.
    way: Arc<Way>,
}

/// Only the first one is kept.
fn first<T>(to: &Mutex<Option<T>>, what: T) {
    to.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(what);
}

impl Several {
    /// Takes one after the other, until none is left. Several threads do.
    fn work(&self, shared: &Arc<Shared>, s: &Settings) {
        while self.failed.load(Ordering::SeqCst) < FAILURES {
            let n = self.next.fetch_add(1, Ordering::SeqCst);
            let Some(item) = self.items.get(n) else { return };
            // (First its own: a stop from here on is seen by that.)
            let way = Way::new();
            if self.way.stopped() {
                return;
            }
            let says = format!("Uploading {} of {} to {}…", n + 1, self.items.len(), s.service.short());
            let Some(Ok(sent)) = send_one(shared, s, item, says, &way, Turn::queue(&way)).map(|sent| sent.map_err(|e| first(&self.why, (item.file_name(), e)))) else {
                // (A file that is gone, or that the host doesn't take, says nothing about the next one.)
                if !way.file_broke() {
                    self.failed.fetch_add(1, Ordering::SeqCst);
                }
                continue;
            };
            self.failed.store(0, Ordering::SeqCst);
            let url = shortened(s, sent.link);
            self.links.lock().unwrap_or_else(|e| e.into_inner()).push((n, url.clone()));
            sent.note.into_iter().for_each(|note| first(&self.elsewhere, note));
            shared.send(Event::Uploaded { item: Box::new(item.clone()), url, key: sent.key, copied: None, quiet: true });
        }
    }
}

/// Pack each folder, then upload the packages together with `items`.
pub fn upload_packed(shared: &Arc<Shared>, folders: Vec<PathBuf>, mut items: Vec<Item>) {
    // (Packing can take minutes: the files that wait for it stay where they are.)
    let _used: Vec<InUse> = items.iter().map(|i| InUse::start(Path::new(&i.path))).collect();
    for folder in folders {
        shared.send(Event::Status(format!("Packing {}\u{2026}", folder.display())));
        match faults::run(Code::Pack, || crate::extras::zip_folder(&folder)) {
            Some(Ok(zip)) => {
                let item = Item {
                    id: history::new_id(),
                    kind: Kind::File,
                    path: zip.to_string_lossy().into_owned(),
                    time: naming::now().text(),
                    unix: naming::unix_time(),
                    url: String::new(),
                    uploads: Vec::new(),
                    source: crate::extras::PACKED.into(),
                    width: 0,
                    height: 0,
                    bytes: std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0),
                    window: String::new(),
                    more: Default::default(),
                };
                shared.send(Event::Captured(item.clone(), None));
                items.push(item);
            }
            Some(Err(e)) => faults::report(Code::Pack, e),
            None => {}
        }
    }
    start_uploads(shared.clone(), items);
}

/// Upload all that was chosen at once.
pub fn start_uploads(shared: Arc<Shared>, mut items: Vec<Item>) {
    match items.len() {
        0 => {}
        1 => start_upload(shared, items.remove(0)),
        _ => start_upload_all(shared, items),
    }
}

/// Upload these, and copy all their links together. What is done with the link of a single upload (a QR code,
/// opening or sharing it, a window) isn't done for each of many.
fn start_upload_all(shared: Arc<Shared>, items: Vec<Item>) {
    let used: Vec<InUse> = items.iter().map(|i| InUse::start(Path::new(&i.path))).collect();
    let all = items.len();
    let several = Arc::new(Several { items, next: AtomicUsize::new(0), links: Mutex::default(), failed: AtomicUsize::new(0), why: Mutex::default(), elsewhere: Mutex::default(), way: Way::new() });
    spawn_as(Code::Upload, move || {
        let _used = used;
        let s = shared.settings();
        let others: Vec<_> = (1..outgoing::MOST.min(all)).map(|_| {
            let (several, shared, s) = (several.clone(), shared.clone(), s.clone());
            spawn_as(Code::Upload, move || several.work(&shared, &s))
        }).collect();
        several.work(&shared, &s);
        // (One that broke off was told.)
        others.into_iter().for_each(|other| _ = other.join());
        let mut links = std::mem::take(&mut *several.links.lock().unwrap_or_else(|e| e.into_inner()));
        links.sort_unstable();
        let links: Vec<String> = links.into_iter().map(|l| l.1).collect();
        let copied = (s.copy_url && !links.is_empty()).then(|| copy_text(&links.join("\n")));
        let stopped = several.way.stopped();
        shared.send(Event::Status(uploaded_of(links.len(), all, copied, stopped)));
        several.elsewhere.lock().unwrap_or_else(|e| e.into_inner()).take().into_iter().for_each(|note| say_other_place(&shared, note));
        let why = several.why.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((name, why)) = why.filter(|_| !stopped) {
            faults::report_as(Code::Upload, not_uploaded(&name, &why, all - links.len()), why);
        }
    });
}

/// Which file couldn't be uploaded, and how many more.
fn not_uploaded(name: &str, why: &str, failed: usize) -> String {
    let more = if failed > 1 { format!(" and {} more", failed - 1) } else { String::new() };
    format!("Couldn't upload {name}{more}: {why}")
}

/// What is said after several uploads: only what was done.
fn uploaded_of(done: usize, all: usize, copied: Option<bool>, stopped: bool) -> String {
    let links = match copied {
        Some(true) if done == 1 => ", link copied",
        Some(true) => ", links copied",
        Some(false) => ", but the links couldn't be copied",
        None => "",
    };
    let start = if stopped { "Upload stopped: " } else { "" };
    if done == all { format!("{start}{all} files uploaded{links}") } else { format!("{start}{done} of {all} files uploaded{links}") }
}

#[test]
fn several_uploads_say_only_what_was_done() {
    assert_eq!(uploaded_of(3, 3, Some(true), false), "3 files uploaded, links copied");
    assert_eq!(uploaded_of(1, 3, Some(true), false), "1 of 3 files uploaded, link copied");
    assert_eq!(uploaded_of(2, 3, Some(false), false), "2 of 3 files uploaded, but the links couldn't be copied");
    assert_eq!(uploaded_of(0, 3, None, true), "Upload stopped: 0 of 3 files uploaded");
    assert_eq!(not_uploaded("a.mp4", "it is too large", 1), "Couldn't upload a.mp4: it is too large");
    assert_eq!(not_uploaded("a.mp4", "it is too large", 3), "Couldn't upload a.mp4 and 2 more: it is too large");
}

/// Files that were deleted while they waited don't stop the others.
#[test]
fn deleted_files_stop_no_others() {
    // (The first six are gone.)
    several_of_eight(|n| n >= 6, vec![200; 2]);
}

/// Nor do files that the host finds too large.
#[test]
fn refused_files_stop_no_others() {
    several_of_eight(|_| true, vec![413, 413, 413, 413, 413, 413, 200, 200]);
}

/// Two of these eight go up.
#[cfg(test)]
fn several_of_eight(there: impl Fn(u64) -> bool, answers: Vec<u16>) {
    let _alone = crate::outgoing::tests::line_alone();
    let dir = std::env::temp_dir().join(format!("sharecrab-several-{:x}", crate::naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let link = "https://x.test/a";
    let answer = |status: u16| format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{link}", link.len());
    let (at, _asked) = crate::cloud::tests::answers(answers.into_iter().map(answer).collect());
    let s = Settings {
        service: crate::settings::Service::Custom,
        uploader: crate::settings::Uploader { request_url: at, ..Default::default() },
        copy_url: false,
        shorten_url: false,
        ..Default::default()
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let shared = Arc::new(Shared { settings: Mutex::new(s), tx: Mutex::new(tx), wake: Default::default() });
    let item = |n: u64| {
        let path = dir.join(format!("{n}.txt"));
        if there(n) {
            std::fs::write(&path, "x").unwrap();
        }
        let item: Item = serde_json::from_str(&format!(r#"{{"id":{n},"kind":"File","path":"x","unix":0}}"#)).unwrap();
        Item { path: path.to_string_lossy().into_owned(), ..item }
    };
    start_upload_all(shared, (0..8).map(item).collect());
    let mut up = 0;
    loop {
        match rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
            Event::Uploaded { .. } => up += 1,
            Event::Status(says) => break assert_eq!((up, &*says), (2, "2 of 8 files uploaded")),
            _ => {}
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
