//! What happens after a capture: save, copy, upload, remember.

use crate::encode::{jpeg_bytes, png_bytes};
use crate::outgoing::Way;
use crate::faults::{self, Code, Told};
use crate::history::{self, Item, Kind};
use crate::locks::Mutex;
use crate::textindex::Index;
use crate::working::{spawn_as, InUse};
use crate::naming::{self, free_path, NameInfo};
use crate::savefile::{is_full, read_at_most, write_new, write_whole};
use crate::settings::{ImageFormat, Settings};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

mod copying;
mod edits;
mod leftovers;
mod uploads;
pub use copying::*;
pub use edits::{new_picture, save_edit, Done, Edit, Edited};
pub use leftovers::{clean_half_saved, clean_working_files, latest_folders};
pub use uploads::{start_upload, start_upload_with, start_uploads, upload_packed};

pub enum Event {
    /// With the picture, when its preview is shown and it's at hand.
    Captured(Item, Option<RgbaImage>),
    /// A file that was there already, to be uploaded: it goes into the history, and nothing is said.
    Added(Item),
    /// A recording that broke off, and was finished at this start.
    BrokeOff(Item),
    /// `key`: what deletes the upload again; it stays out of the log.
    /// `copied`: whether copying the link worked; none when it was not asked for.
    /// `quiet`: one of several, which are told about together.
    Uploaded { item: Box<Item>, url: String, key: Option<String>, copied: Option<bool>, quiet: bool },
    /// A capture has ended, and the window is back.
    CaptureOver,
    Failed(String),
    /// A task ended by a fault, which has a code (it's in the log already).
    Fault(crate::faults::Fault),
    Status(String),
    Recording(bool),
    ShowWindow,
    /// `ask`: about pictures at stake in the editor. Else they're saved.
    Exit { ask: bool },
    /// The uninstaller asks if the Exit it asked for still goes on, and if something waits here.
    #[cfg(windows)]
    LookAgain,
    /// A file of the history is deleted.
    FileGone,
    HotkeyProblems(Vec<String>),
    /// Text read from a picture (or why it couldn't be read), and whether it was copied.
    OcrText(Result<(String, bool), String>, ByItself),
    /// What the AI service said about a picture.
    Analysis(Result<String, String>, ByItself),
    /// A ShareX setup was brought over.
    ShareXImported(Box<crate::sharex_import::Outcome>),
    /// A capture to finish in the editor first (after-capture step "Open in editor").
    EditCapture(Box<(RgbaImage, crate::editor::Pending)>),
    /// What came of saving an edited picture.
    Edited(Box<Edited>),
    /// Show a picture pinned on top of everything.
    Pin(Box<RgbaImage>),
    /// The after-capture window: the capture and its steps, to change before they run.
    AfterCaptureWindow(Box<(RgbaImage, crate::editor::Pending)>),
    CaptureReviewed(Box<(Arc<RgbaImage>, crate::editor::Pending, std::io::Result<Option<Steps>>)>),
    /// A newer Sharecrab is on GitHub.
    UpdateAvailable(Box<crate::updates::Release>),
    /// A newer Sharecrab is downloaded and waits for Install now.
    UpdateReady(Box<crate::updates::Release>),
    /// Sharecrab was opened: ask about a waiting update, also after "Later".
    AskUpdate,
    /// Show the About page (its update card): the update notification or the tray icon was clicked.
    OpenAbout,
    /// Open this picture in the editor (its toast was clicked).
    EditFile(PathBuf),
    /// Show this picture in the viewer.
    View(PathBuf),
    /// A file mover needs the window's thread.
    Move(crate::movefiles::Job),
    MoveEnded(crate::movefiles::Report),
    /// Go on with the move that wasn't done when Sharecrab ended: from, to.
    MoveOn(Vec<PathBuf>, PathBuf),
    /// What the update check found, in words ("up to date", "couldn't check").
    UpdateStatus(String),
    /// The same, when there's nothing to update to: one that waited was taken back.
    NoUpdate(String),
    /// An upload began or waits for its turn: what it is, and how far.
    Uploading(String, Arc<Way>),
    /// The after-upload window: the file and its link.
    AfterUpload(Box<(Item, String)>, ByItself),
    /// Ask before uploading this file (and whether to delete it after).
    BeforeUpload(Box<(Item, bool)>),
    /// Show a link (or any text) as a QR code.
    ShowQr(String, ByItself),
    /// QR codes read from the screen.
    QrFound(Vec<String>, ByItself),
    /// A colour picked from the screen (#RRGGBB), and whether it was copied.
    ColorPicked(String, bool),
    /// A capture or recording that its folder couldn't take.
    NotSaved(Box<NotSaved>),
    /// Show what's on the clipboard before uploading it (true: bring the window forward).
    ClipboardPreview(bool, Option<(ClipContent, Vec<Option<u64>>)>),
    /// Auto capture switched on or off.
    AutoCapture(bool),
    /// A saved PNG was made smaller in the background. `was`: its size and time before.
    Shrunk { id: u64, bytes: u64, was: (u64, std::time::SystemTime) },
    /// So many pictures are read for the search, of so many.
    PicturesRead(usize, usize),
    /// Open one of the window's pages (from a hotkey).
    OpenPage(crate::action::Place),
    ClosePins,
}

/// It comes from auto capture, which goes on while nobody looks: of its results only the newest one waits.
pub type ByItself = bool;

/// Ask the AI service about a picture; the answer comes as an event.
pub fn start_analysis(shared: Arc<Shared>, img: RgbaImage, by_itself: ByItself) {
    faults::spawn(Code::Analyse, move || {
        shared.send(Event::Status("Asking about the picture\u{2026}".into()));
        let s = shared.settings();
        shared.send(Event::Analysis(crate::analyze::ask(&s, &img), by_itself));
    });
}

/// Read text from a picture on a background thread and report it to the window.
pub fn start_ocr(shared: Arc<Shared>, img: RgbaImage, by_itself: ByItself) {
    faults::spawn(Code::ReadText, move || {
        let s = shared.settings();
        shared.send(Event::Status("Reading the text…".into()));
        let result = crate::ocr::read_text(&img, &s.ocr_language, s.ocr_scale, s.ocr_single_line);
        after_saves(move || {
            let result = result.map(|text| {
                let copied = s.ocr_auto_copy && !text.trim().is_empty() && put_text(&text);
                (text, copied)
            });
            shared.send(Event::OcrText(result, by_itself));
        });
    });
}

pub struct Shared {
    pub settings: Mutex<Settings>,
    pub tx: Mutex<Sender<Event>>,
    /// Tells the window an event waits (the tray helper starts before the window; events sent
    /// before then wait in the queue).
    pub wake: crate::icons::Wake,
}

/// The window's end of `Shared::tx`. When the window's thread breaks off, what waits in it isn't lost.
pub struct Events(Arc<Mutex<Receiver<Event>>>);

static EVENTS: std::sync::OnceLock<Arc<Mutex<Receiver<Event>>>> = std::sync::OnceLock::new();

impl Events {
    pub fn new(rx: Receiver<Event>) -> Events {
        let events = Arc::new(Mutex::new(rx));
        let _ = EVENTS.set(events.clone());
        Events(events)
    }

    pub fn next(&self) -> Option<Event> {
        self.0.lock().ok()?.try_recv().ok()
    }
}

pub fn unread() -> Vec<Event> {
    EVENTS.get().and_then(|e| Some(e.lock().ok()?.try_iter().collect())).unwrap_or_default()
}

static SHARED: std::sync::OnceLock<Arc<Shared>> = std::sync::OnceLock::new();

/// The running program's, for what goes wrong where it isn't at hand.
pub fn is_shared(s: &Arc<Shared>) {
    if SHARED.set(s.clone()).is_ok() {
        let to = s.clone();
        faults::tell_through(move |told| {
            to.send(match told {
                Told::Says(says) => Event::Failed(says),
                Told::Fault(fault) => Event::Fault(fault),
            })
        });
    }
}

pub fn shared() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

/// Held while the settings are written.
pub static WRITES: Mutex<()> = Mutex::new(());
/// A write of them is asked for beside the window and hasn't begun.
pub static WAITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Shared {
    pub fn send(&self, e: Event) {
        // The local log keeps what happened; nothing leaves this PC.
        match &e {
            Event::Failed(m) => crate::applog::line(&format!("Error: {m}")),
            Event::Captured(it, _) => crate::applog::line(&format!("{} saved: {}", it.source, it.path)),
            Event::BrokeOff(it) => crate::applog::line(&format!("{} finished after it broke off: {}", it.source, it.path)),
            Event::Uploaded { url, .. } => crate::applog::line(&format!("Upload completed: {url}")),
            Event::Recording(on) => crate::applog::line(if *on { "Screen recording started." } else { "Screen recording stopped." }),
            _ => {}
        }
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(e);
        }
        self.wake.wake();
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Write the settings as they are once those before are written: no older copy comes after a newer one. (Their
    /// drive can be slow: `settings` isn't held for so long, as each drawing of the window asks for them.)
    pub fn save(&self) {
        let _only = WRITES.lock();
        WAITS.store(false, std::sync::atomic::Ordering::SeqCst);
        self.settings().save();
    }

    /// Change the settings elsewhere than in the window (`App::edit`), and write them.
    pub fn change(&self, f: impl FnOnce(&mut Settings)) {
        if let Ok(mut s) = self.settings.lock() {
            f(&mut s);
        }
        self.save();
    }
}

/// Encode with the chosen format. When
/// "auto use JPEG" is on and the format isn't JPEG, a result bigger than size_kb * 1000 bytes is
/// re-saved as JPEG — at the set quality, or (auto quality) starting at 100 and stepping down by
/// 2 until it fits or reaches 70.
/// Adapted from ShareX (TaskHelpers.PrepareImage), changed for Rust.
pub fn encode(img: &RgbaImage, s: &Settings) -> Result<(Vec<u8>, &'static str), String> {
    let mut buf = Vec::new();
    let limit = s.auto_jpeg_kb as u64 * 1000;
    let ext = match s.image_format {
        ImageFormat::Png => {
            png_bytes(img, s.fast_png, &mut buf)?;
            // (It doesn't become a JPEG only because it was saved the quick way.)
            if s.fast_png && s.auto_jpeg && buf.len() as u64 > limit {
                buf.clear();
                png_bytes(img, false, &mut buf)?;
            }
            "png"
        }
        ImageFormat::Jpeg => {
            return Ok((jpeg_bytes(img, s.jpeg_quality)?, "jpg"));
        }
        ImageFormat::WebP => {
            buf = crate::webpfile::file(crate::cores::usable(crate::cores::MOST), img, 4, img.dimensions())?;
            "webp"
        }
    };
    if s.auto_jpeg && buf.len() as u64 > limit {
        let jpg = if s.auto_jpeg_quality {
            jpeg_auto_quality(img, limit)?
        } else {
            jpeg_bytes(img, s.jpeg_quality)?
        };
        return Ok((jpg, "jpg"));
    }
    Ok((buf, ext))
}

/// The same, and as a PNG when the chosen kind can't hold this picture (WebP and JPEG have a largest size):
/// a capture isn't lost to that.
pub fn encode_somehow(img: &RgbaImage, s: &Settings) -> Option<(Vec<u8>, &'static str)> {
    let first = faults::caught(Code::Format, || encode(img, s));
    if let Some(Ok(done)) = first {
        return Some(done);
    }
    let png = Settings { image_format: ImageFormat::Png, auto_jpeg: false, ..s.clone() };
    let done = faults::attempt(Code::Capture, || encode(img, &png))?;
    // (The encoder's own words say nothing to a person.)
    if let Some(Err(why)) = first {
        faults::log(Code::Format, why);
    }
    faults::told(Code::Format);
    Some(done)
}

/// The best quality of 100, 98 and so on that fits, or 70 when none does. Lower ones are smaller (a few
/// bytes apart, not always), so four or five tries are enough.
/// (The steps are those of ShareX, SkiaImageHelpers.SaveJPEGAutoQuality.)
fn jpeg_auto_quality(img: &RgbaImage, limit: u64) -> Result<Vec<u8>, String> {
    const LOWEST: u8 = 15;
    let with = |step: u8| jpeg_bytes(img, 100 - 2 * step);
    let (mut from, mut to, mut fits) = (0, LOWEST, None);
    while from < to {
        let middle = (from + to) / 2;
        let done = with(middle)?;
        if done.len() as u64 <= limit {
            (to, fits) = (middle, Some(done));
        } else {
            from = middle + 1;
        }
    }
    fits.map_or_else(|| with(LOWEST), Ok)
}

/// A free file path in this month's folder.
/// What's on the clipboard to upload.
pub enum ClipContent {
    Picture(RgbaImage),
    Files(Vec<PathBuf>),
    Text(String),
}

impl ClipContent {
    /// How large each of the files is. None: a folder, which is packed before it goes up.
    pub fn sizes(&self) -> Vec<Option<u64>> {
        let size = |p: &PathBuf| std::fs::metadata(p).map_or(Some(0), |m| (!m.is_dir()).then(|| m.len()));
        if let ClipContent::Files(list) = self { list.iter().map(size).collect() } else { Vec::new() }
    }
}

/// What the clipboard holds: a picture first, then copied files, then text (text that is the path
/// of a file counts as that file).
pub fn read_clipboard() -> Option<ClipContent> {
    from_clipboard(clip_content)
}

/// Read the clipboard, for two seconds at most: the program that copied may have to make its data
/// first, and one that hangs would hold up every capture that waits to be saved. Not on the window's
/// thread, which would stand still for as long.
pub fn from_clipboard<T: Send + 'static>(read: impl FnOnce(arboard::Clipboard) -> Option<T> + Send + 'static) -> Option<T> {
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(arboard::Clipboard::new().ok().and_then(read)));
    wait.recv_timeout(std::time::Duration::from_secs(2)).ok()?
}

fn clip_content(mut cb: arboard::Clipboard) -> Option<ClipContent> {
    if let Ok(img) = cb.get_image() {
        if let Some(rgba) = RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned()) {
            return Some(ClipContent::Picture(rgba));
        }
    }
    if let Ok(files) = cb.get().file_list() {
        // (File managers also give the places as text: that isn't what was copied.)
        if !files.is_empty() {
            return Some(ClipContent::Files(files));
        }
    }
    let text = cb.get_text().ok().filter(|t| !t.trim().is_empty())?;
    let p = PathBuf::from(text.trim().trim_matches('"'));
    // (Of a folder only the text goes up: it can be the whole drive.)
    if p.is_absolute() && p.is_file() {
        return Some(ClipContent::Files(vec![p]));
    }
    Some(ClipContent::Text(text))
}

/// The newest capture being saved.
static LAST_SAVE: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static SAVES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// So many captures wait to be saved at most, as each one holds its picture.
const MOST_SAVES: usize = 4;

struct Save;

impl Drop for Save {
    fn drop(&mut self) {
        SAVES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Save a capture on another thread, after all captures before it: they come onto the clipboard and
/// into the history in the order they were taken.
pub fn save_in_order(job: impl FnOnce() + Send + 'static) {
    if SAVES.load(std::sync::atomic::Ordering::SeqCst) >= MOST_SAVES {
        saves_done();
    }
    save_later(job);
}

/// The same for the window's thread, which never waits.
pub fn save_later(job: impl FnOnce() + Send + 'static) {
    SAVES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let one = Save;
    after_saves_as(Code::Capture, move || {
        let _one = one;
        job();
    });
}

/// Do something with the clipboard on another thread, once every capture taken before it is there.
pub fn after_saves(job: impl FnOnce() + Send + 'static) {
    after_saves_as(Code::Action, job);
}

fn after_saves_as(code: Code, job: impl FnOnce() + Send + 'static) {
    let mut last = LAST_SAVE.lock().unwrap_or_else(|e| e.into_inner());
    let before = last.take();
    *last = Some(spawn_as(code, move || {
        if let Some(b) = before {
            let _ = b.join();
        }
        job();
    }));
}

/// A capture is still being saved.
pub fn saving() -> bool {
    SAVES.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// Wait until every capture is saved.
pub fn saves_done() {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    after_saves(move || drop(done));
    let _ = wait.recv();
}

/// Upload what was on the clipboard: a picture goes through the usual after-capture steps (and is
/// uploaded even when uploading is off), files are uploaded as they are, folders packed, text is saved as a .txt
/// file in the screenshots folder and uploaded.
pub fn upload_content(shared: &Arc<Shared>, c: ClipContent) {
    let shared = shared.clone();
    spawn_as(Code::Upload, move || upload_content_here(&shared, c));
}

/// Files as they are, and folders packed. (Beside the window: their drive can be slow.)
pub fn upload_files(shared: &Arc<Shared>, all: Vec<PathBuf>, source: &'static str) {
    let shared = shared.clone();
    spawn_as(Code::Upload, move || upload_files_here(&shared, all, source));
}

fn upload_files_here(shared: &Arc<Shared>, all: Vec<PathBuf>, source: &str) {
    let (there, not): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| p.exists());
    if let Some(first) = not.first() {
        shared.send(Event::Failed(gone(first, not.len())));
    }
    let (folders, files): (Vec<_>, Vec<_>) = there.into_iter().partition(|p| p.is_dir());
    // (The history keeps a path as text: another name would be looked for.)
    let (files, odd): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| p.to_str().is_some());
    if let Some(first) = odd.first() {
        shared.send(Event::Failed(format!("Not uploaded, as its name has letters that aren't valid text: {}. Rename it first.", and_more(first, odd.len()))));
    }
    let items = files.iter().map(|p| from_outside(p, source)).collect::<Vec<_>>();
    items.iter().for_each(|i| shared.send(Event::Added(i.clone())));
    upload_packed(shared, folders, items);
}

/// A file from outside, for the history.
pub fn from_outside(p: &Path, source: &str) -> Item {
    Item {
        id: history::new_id(),
        kind: Kind::of(p),
        path: p.to_string_lossy().into_owned(),
        time: naming::now().text(),
        unix: naming::unix_time(),
        url: String::new(),
        uploads: Vec::new(),
        source: source.into(),
        width: 0,
        height: 0,
        bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        window: String::new(),
        more: Default::default(),
    }
}

/// The same on this thread.
pub fn upload_content_here(shared: &Arc<Shared>, c: ClipContent) {
    match c {
        ClipContent::Picture(rgba) => {
            // This one is uploaded even if uploading is off.
            let steps = Steps { upload: true, ..Steps::from(&shared.settings()) };
            after_capture_with(shared, rgba, NameInfo::default(), false, "Clipboard", steps);
        }
        ClipContent::Files(list) => upload_files_here(shared, list, "Clipboard"),
        ClipContent::Text(text) => {
            let s = shared.settings();
            let p = new_path(&s, &NameInfo::default(), false, "txt");
            match keep(p, text.as_bytes(), &other_folders(), false) {
                Ok((p, trouble)) => {
                    if let Some(e) = trouble {
                        shared.send(Event::NotSaved(NotSaved::new(&e, &s, &is_in("text", &p), Held::Nothing)));
                    }
                    let item = from_outside(&p, "Clipboard");
                    shared.send(Event::Added(item.clone()));
                    start_upload(shared.clone(), item);
                }
                Err(e) => faults::report(e.code(), e.says(&s)),
            }
        }
    }
}

/// What is said of files that were to be uploaded and aren't there any more.
pub fn gone(first: &Path, all: usize) -> String {
    format!("Not uploaded, as it isn't there any more: {}", and_more(first, all))
}

fn and_more(first: &Path, all: usize) -> String {
    if all > 1 { format!("{} and {} more", first.display(), all - 1) } else { first.display().to_string() }
}

/// The small copy saved beside a capture: `thumbnail_width` wide, the
/// height in proportion, never bigger than the picture, named "<name>-thumbnail". Its path.
pub fn save_thumbnail(img: &RgbaImage, beside: &Path, s: &Settings) -> Result<PathBuf, String> {
    let w = s.thumbnail_width.clamp(1, img.width().max(1));
    let h = ((img.height() as u64 * w as u64) / img.width().max(1) as u64).max(1) as u32;
    let small = crate::shrink::resize(img, w, h, image::imageops::FilterType::Lanczos3);
    let stem = beside.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = beside.extension().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| "png".into());
    let to = naming::named(beside.parent().unwrap_or(Path::new("")), &stem, "-thumbnail", &ext);
    // In the kind its ending says: a big capture may have become a JPEG by itself, or a PNG.
    let is = |kinds: &[&str]| kinds.iter().any(|k| ext.eq_ignore_ascii_case(k));
    let image_format = if is(&["jpg", "jpeg"]) { ImageFormat::Jpeg } else if is(&["png"]) { ImageFormat::Png } else { s.image_format };
    let (bytes, _) = encode(&small, &Settings { auto_jpeg: false, image_format, ..s.clone() })?;
    write_new(to, &bytes).map_err(|e| e.to_string())
}

#[test]
fn a_thumbnail_replaces_nothing() {
    let dir = std::env::temp_dir().join(format!("sharecrab-small-{:x}", naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("photo-thumbnail.png"), "mine").unwrap();
    let made = save_thumbnail(&RgbaImage::new(40, 20), &dir.join("photo.png"), &Settings::default()).unwrap();
    assert!(made.is_file() && std::fs::read(dir.join("photo-thumbnail.png")).unwrap() == b"mine");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Share a link with the chosen service: its share page
/// opens in the browser (or the mail program), or Pushbullet gets it.
pub fn share_link(s: &Settings, url: &str) -> Result<(), String> {
    share_link_with(s, s.share_service, url)
}

pub fn share_link_with(s: &Settings, service: crate::settings::ShareService, url: &str) -> Result<(), String> {
    service.share(s, url, open_url_any)
}

/// The after-capture steps for one capture: the settings', or what the quick task menu or the
/// after-capture window chose. In the order they run.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Steps {
    pub beautify: bool,
    pub effects: bool,
    pub annotate: bool,
    pub copy_image: bool,
    pub pin: bool,
    pub print: bool,
    pub save: bool,
    pub save_dialog: bool,
    pub thumbnail: bool,
    pub actions: bool,
    pub copy_file: bool,
    pub copy_file_path: bool,
    pub copy_folder_path: bool,
    pub show_in_folder: bool,
    pub analyze: bool,
    pub qr: bool,
    pub ocr: bool,
    pub before_upload: bool,
    pub upload: bool,
    pub delete_after: bool,
}

impl Steps {
    pub fn from(s: &Settings) -> Steps {
        Steps {
            beautify: s.beautify_image,
            effects: s.add_effects,
            annotate: s.open_editor,
            copy_image: s.copy_image,
            pin: s.pin_to_screen && crate::sys::can_have(crate::sys::Depends::Pin),
            print: s.print_image && crate::sys::can_have(crate::sys::Depends::Print),
            save: s.save_image,
            save_dialog: s.save_image && s.save_as_dialog,
            thumbnail: s.save_thumbnail,
            actions: s.run_actions,
            copy_file: s.copy_file,
            copy_file_path: s.copy_file_path,
            copy_folder_path: s.copy_folder_path,
            show_in_folder: s.open_folder,
            analyze: s.analyze_image,
            qr: s.scan_qr,
            ocr: s.do_ocr,
            before_upload: s.before_upload_window,
            upload: s.upload_image,
            delete_after: s.delete_after_upload,
        }
    }

    fn needs_file(&self) -> bool {
        self.save || self.upload || self.print || self.actions || self.copy_file || self.copy_file_path || self.copy_folder_path || self.show_in_folder
    }

    /// For a capture that no window may come up for: in a game, or one of a series. One that only a window would
    /// have kept is saved.
    pub fn unseen(self, s: &Settings) -> Steps {
        let shown = self.annotate || self.pin || self.show_in_folder || s.after_capture_window || s.quick_task_menu;
        let mut steps = Steps { annotate: false, pin: false, save_dialog: false, show_in_folder: false, ..self };
        steps.save |= shown && !steps.copy_image && !steps.needs_file();
        steps
    }

    /// Each step with its words, for ticking.
    pub fn rows(&mut self) -> [(&'static str, &mut bool); 20] {
        [
            ("Beautify", &mut self.beautify),
            ("Add image effect", &mut self.effects),
            ("Open in image editor", &mut self.annotate),
            ("Copy image to clipboard", &mut self.copy_image),
            (crate::sys::Depends::Pin.name(), &mut self.pin),
            (crate::sys::Depends::Print.name(), &mut self.print),
            ("Save image to file", &mut self.save),
            ("Save with a \"Save as\" dialog", &mut self.save_dialog),
            ("Save a thumbnail too", &mut self.thumbnail),
            ("Run other programs (actions)", &mut self.actions),
            ("Copy file to clipboard", &mut self.copy_file),
            ("Copy file path", &mut self.copy_file_path),
            ("Copy folder path", &mut self.copy_folder_path),
            ("Show file in folder", &mut self.show_in_folder),
            ("Analyse the picture (AI)", &mut self.analyze),
            ("Scan for QR codes", &mut self.qr),
            ("Read the text (OCR)", &mut self.ocr),
            ("Ask before uploading", &mut self.before_upload),
            ("Upload", &mut self.upload),
            ("Delete the file after uploading", &mut self.delete_after),
        ]
    }
}

/// The quick task menu's choices: words and steps. Adapted from ShareX (its default quick tasks), changed for Rust.
pub fn quick_tasks() -> Vec<(&'static str, Steps)> {
    let st = |f: &dyn Fn(&mut Steps)| {
        let mut s = Steps::default();
        f(&mut s);
        s
    };
    vec![
        ("Save, upload, copy URL", st(&|s| (s.save, s.upload) = (true, true))),
        ("Save, copy image", st(&|s| (s.save, s.copy_image) = (true, true))),
        ("Save, copy image file", st(&|s| (s.save, s.copy_file) = (true, true))),
        ("Annotate, save, upload, copy URL", st(&|s| (s.annotate, s.save, s.upload) = (true, true, true))),
        ("Annotate, save, copy image", st(&|s| (s.annotate, s.save, s.copy_image) = (true, true, true))),
        ("Annotate, save, copy image file", st(&|s| (s.annotate, s.save, s.copy_file) = (true, true, true))),
        ("Upload, copy URL", st(&|s| s.upload = true)),
        ("Save", st(&|s| s.save = true)),
        ("Copy image", st(&|s| s.copy_image = true)),
        ("Annotate", st(&|s| s.annotate = true)),
    ]
}

/// The steps that change the picture itself (before it's copied or saved). One that breaks off leaves it as
/// it was.
pub fn image_steps(img: RgbaImage, st: &Steps, s: &Settings) -> RgbaImage {
    let mut img = img;
    if st.beautify {
        let [a, b] = s.beautify_colours;
        img = faults::run(Code::Effects, || crate::imgtools::beautify(&img, s.beautify_pad, s.beautify_radius, a, b)).unwrap_or(img);
    }
    if st.effects {
        let e = crate::imgtools::Effect::ALL[s.effect.min(crate::imgtools::Effect::ALL.len() - 1)];
        img = faults::run(Code::Effects, || crate::imgtools::effect(&img, e, s.effect_strength)).unwrap_or(img);
    }
    img
}

/// A program that Sharecrab started and leaves to itself. Once it has ended somebody has to ask how:
/// until then Linux keeps it in its list.
pub struct Started(Option<std::process::Child>);

impl Started {
    pub fn new(cmd: &mut std::process::Command) -> std::io::Result<Started> {
        cmd.spawn().map(|child| Started(Some(child)))
    }

    pub fn kill(&mut self) -> std::io::Result<()> {
        self.0.as_mut().map_or(Ok(()), |child| child.kill())
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = std::thread::Builder::new().spawn(move || child.wait());
        }
    }
}

/// Run the enabled actions (other programs) on a file. How many were started, or which ones weren't.
pub fn run_actions(s: &Settings, file: &Path) -> Result<usize, (String, String)> {
    let (mut n, mut failed, mut causes) = (0, Vec::new(), Vec::new());
    for a in s.actions.iter().filter(|a| a.enabled && !a.program.trim().is_empty()) {
        let (program, args) = a.command(file);
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&args);
        #[cfg(windows)]
        if a.hidden {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match Started::new(&mut cmd) {
            Ok(_) => n += 1,
            Err(e) => {
                failed.push(format!("{}: {e}", a.name));
                causes.push(e.to_string());
            }
        }
    }
    if failed.is_empty() { Ok(n) } else { Err((failed.join("; "), causes.join("; "))) }
}

/// A name for a new file, without its ending. Only one that has a number in it takes the next one.
fn file_name(pattern: &str, info: &NameInfo) -> String {
    let number = if naming::has_number(pattern) { crate::namecount::take(&crate::settings::data_dir()) } else { 0 };
    naming::expand(pattern, info, number)
}

pub fn new_path(s: &Settings, info: &NameInfo, window_capture: bool, ext: &str) -> PathBuf {
    new_path_with(s, info, window_capture, ext, |_| Vec::new())
}

/// The same for a file that others are made with: they are free too.
pub fn new_path_with(s: &Settings, info: &NameInfo, window_capture: bool, ext: &str, beside: impl Fn(&Path) -> Vec<PathBuf>) -> PathBuf {
    let dir = s.screenshots_root().join(naming::expand_folder(&s.subfolder_pattern, info.at));
    let _ = std::fs::create_dir_all(&dir);
    // TaskHelpers.GetFileName: the active-window pattern is used when a window title is known.
    let pattern = if window_capture && !info.title.trim().is_empty() && !s.name_pattern_window.is_empty() {
        &s.name_pattern_window
    } else {
        &s.name_pattern
    };
    naming::free_with(&dir, &naming::with_room(&dir, &file_name(pattern, info)), ext, beside)
}

/// Paths for files of these sizes that belong together: only the size in the name differs, not a random part or
/// the number. (So several can be the same.)
pub fn paths_together(s: &Settings, info: &NameInfo, sizes: &[(u32, u32)], ext: &str) -> Vec<PathBuf> {
    const SIZE: [(&str, &str); 2] = [("%width", "\u{FDD0}"), ("%height", "\u{FDD1}")];
    let dir = s.screenshots_root().join(naming::expand_folder(&s.subfolder_pattern, info.at));
    let _ = std::fs::create_dir_all(&dir);
    let name = file_name(&SIZE.iter().fold(s.name_pattern.clone(), |name, (token, place)| name.replace(token, place)), info);
    let name = |(w, h): &(u32, u32)| naming::with_room(&dir, &name.replace(SIZE[0].1, &w.to_string()).replace(SIZE[1].1, &h.to_string()));
    sizes.iter().map(|size| dir.join(format!("{}.{ext}", name(size)))).collect()
}

/// Ask where to save a file. A name typed without its ending gets it: not every system's window adds it.
pub fn ask_where(window: rfd::FileDialog, ext: &str) -> Option<PathBuf> {
    window.save_file().map(|p| with_ending(p, ext))
}

/// A name typed in "Save as", with the ending of what's in the file.
fn with_ending(path: PathBuf, ext: &str) -> PathBuf {
    let has = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if has == ext || has == "jpeg" && ext == "jpg" {
        return path;
    }
    // (Windows asked about replacing the name as it was typed, not this one.)
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    free_path(path.parent().unwrap_or(Path::new("")), &name, ext)
}

/// Why a file couldn't be saved.
#[derive(Debug)]
pub struct Trouble {
    pub path: PathBuf,
    pub error: std::io::Error,
}

impl Trouble {
    pub fn code(&self) -> Code {
        Code::unsaved(self.full())
    }

    fn full(&self) -> bool {
        matches!(self.error.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded)
    }

    /// The drive (or the shared folder) isn't there.
    fn gone(&self) -> bool {
        self.path.has_root() && !crate::sys::files::drive_there(&self.path)
    }

    /// The folder to name: the chosen one, not the month's inside it.
    fn folder(&self, s: &Settings) -> PathBuf {
        chosen_folder(&self.path, s)
    }

    pub fn says(&self, s: &Settings) -> String {
        let folder = self.folder(s);
        if self.full() {
            is_full(&folder)
        } else if self.gone() {
            format!("The drive of {} isn't connected.", folder.display())
        } else {
            format!("Couldn't save {}: {}.", self.path.display(), self.error)
        }
    }
}

pub fn chosen_folder(file: &Path, s: &Settings) -> PathBuf {
    let root = s.screenshots_root();
    if file.starts_with(&root) { root } else { file.parent().unwrap_or(file).to_path_buf() }
}

/// What the window says about it, and what it keeps until there's room.
pub struct NotSaved {
    pub full: bool,
    /// The folder that couldn't take it.
    pub folder: PathBuf,
    pub says: String,
    pub held: Held,
}

pub enum Held {
    Nothing,
    /// A capture that is only here, with the steps that are left, and its file's size.
    Capture(Box<(RgbaImage, crate::editor::Pending)>, u64),
    /// What there is of a recording: its files, their places in the history (when they can be played)
    /// and what comes after it (copy, upload).
    Recording { files: Vec<(PathBuf, Option<u64>)>, rest: Box<dyn FnOnce() + Send> },
}

impl NotSaved {
    pub fn code(&self) -> Code {
        Code::unsaved(self.full)
    }

    pub fn new(t: &Trouble, s: &Settings, then: &str, held: Held) -> Box<Self> {
        Box::new(NotSaved { full: t.full(), folder: t.folder(s), says: format!("{} {then}", t.says(s)).trim_end().to_string(), held })
    }
}

/// Save a capture. When its folder can't take it (as on a drive that is gone), the first of
/// `others` that can does. `replace`: the person chose this very file in "Save as". Where it is now, and what went wrong with its own folder.
pub fn keep(path: PathBuf, bytes: &[u8], others: &[PathBuf], replace: bool) -> Result<(PathBuf, Option<Trouble>), Trouble> {
    let over = || write_whole(&path, bytes).map(|()| path.clone());
    let first = if replace { Index::new().change(&[&path], over) } else { write_new(path.clone(), bytes) };
    let e = match first {
        Ok(path) => return Ok((path, None)),
        Err(e) => e,
    };
    let e = Trouble { path: path.clone(), error: e };
    let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
    for dir in others {
        let _ = std::fs::create_dir_all(dir);
        let to = free_path(dir, &part(path.file_stem()), &part(path.extension()));
        if let Ok(to) = write_new(to, bytes) {
            return Ok((to, Some(e)));
        }
    }
    Err(e)
}

/// Where a capture or a text is when another folder took it.
pub fn is_in(what: &str, path: &Path) -> String {
    format!("The {what} is in {} instead.", path.parent().unwrap_or(path).display())
}

/// Where captures go when their own folder can't take them.
pub fn other_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    std::iter::once(crate::settings::own_screenshots()).chain(home.map(|h| h.join("Pictures"))).collect()
}

/// A quick PNG for the clipboard when no saved PNG is at hand. PNG is lossless, so "fast" only
/// means less squeezing, never fewer details. Opaque pictures (every screenshot) go as RGB; a
/// picture with real transparency (from the editor) keeps it.
fn clipboard_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity((img.width() * img.height()) as usize);
    png_bytes(img, true, &mut buf)?;
    Ok(buf)
}

/// BITMAPINFOHEADER + 24-bit bottom-up rows (each padded to 4 bytes): the classic CF_DIB.
/// It has no see-through parts: they are on white, as in a JPEG.
#[cfg(any(windows, test))]
fn dib24(img: &RgbaImage) -> Vec<u8> {
    let on_white = (!crate::pngfile::opaque(img)).then(|| crate::imgtools::flatten(img, image::Rgba([255; 4])));
    let img = on_white.as_ref().unwrap_or(img);
    let (w, h) = (img.width() as usize, img.height() as usize);
    let stride = (w * 3 + 3) & !3;
    // (The rows end with nothing up to a multiple of four bytes.)
    let mut out = vec![0; 40 + stride * h];
    let (head, rows) = out.split_at_mut(40);
    // Positive height: from the bottom up, what Word expects. One plane, 24 bits, not packed (BI_RGB).
    let says = [40u32, w as u32, h as u32, 1 | 24 << 16, 0, (stride * h) as u32];
    head.as_chunks_mut::<4>().0.iter_mut().zip(says).for_each(|(to, v)| *to = v.to_le_bytes());
    crate::cores::rows(rows, stride, |first, rows| {
        for (y, to) in rows.chunks_exact_mut(stride).enumerate() {
            let from = &img.as_raw()[(h - 1 - first - y) * w * 4..][..w * 4];
            to.as_chunks_mut::<3>().0.iter_mut().zip(from.as_chunks::<4>().0).for_each(|(to, p)| *to = [p[2], p[1], p[0]]);
        }
    });
    out
}

#[cfg(windows)]
mod win_clipboard {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    pub enum Format {
        Dib,
        Png,
        /// UTF-16 text ending in a zero.
        Text,
        /// A DROPFILES list of files (pasted as files in Explorer, chat apps, mail...).
        Files,
    }

    pub fn set(items: &[(Format, &[u8])]) -> Result<(), String> {
        unsafe {
            // Another program may hold the clipboard for a moment: try a few times.
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(std::ptr::null_mut()) != 0 {
                    opened = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if !opened {
                return Err("the clipboard is busy".into());
            }
            EmptyClipboard();
            let png_name: Vec<u16> = "PNG\0".encode_utf16().collect();
            let mut ok = true;
            for (format, data) in items {
                let id = match format {
                    Format::Dib => 8, // CF_DIB
                    Format::Png => RegisterClipboardFormatW(png_name.as_ptr()),
                    Format::Text => 13, // CF_UNICODETEXT
                    Format::Files => 15, // CF_HDROP
                };
                let mem = GlobalAlloc(GMEM_MOVEABLE, data.len());
                if mem.is_null() {
                    ok = false;
                    continue;
                }
                let ptr = GlobalLock(mem) as *mut u8;
                if ptr.is_null() {
                    GlobalFree(mem);
                    ok = false;
                    continue;
                }
                std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
                GlobalUnlock(mem);
                // On success the clipboard owns the memory.
                if SetClipboardData(id, mem as HANDLE).is_null() {
                    GlobalFree(mem);
                    ok = false;
                }
            }
            CloseClipboard();
            if ok { Ok(()) } else { Err("not every picture format could be put on the clipboard".into()) }
        }
    }
}

/// Text and files on the clipboard together: a text box pastes the text, a folder, chat or
/// mail pastes the files (pictures, videos, the report).
#[cfg(windows)]
pub fn copy_text_and_files(text: &str, files: &[std::path::PathBuf]) -> Result<(), String> {
    crate::working::TEXTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut t: Vec<u8> = text.encode_utf16().chain(std::iter::once(0)).flat_map(|c| c.to_le_bytes()).collect();
    t.shrink_to_fit();
    // DROPFILES: offset of the list (20), a point and two flags (wide = 1), then each
    // path in UTF-16 ending in a zero, and one more zero at the end.
    let mut drop = Vec::new();
    drop.extend_from_slice(&20u32.to_le_bytes());
    drop.extend_from_slice(&[0u8; 8]);
    drop.extend_from_slice(&0u32.to_le_bytes());
    drop.extend_from_slice(&1u32.to_le_bytes());
    for f in files.iter().filter(|f| f.exists()) {
        for c in f.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)) {
            drop.extend_from_slice(&c.to_le_bytes());
        }
    }
    drop.extend_from_slice(&0u16.to_le_bytes());
    win_clipboard::set(&[(win_clipboard::Format::Text, &t), (win_clipboard::Format::Files, &drop)])
}

/// Whether the text is on the clipboard now: say "copied" only then.
pub fn copy_text(text: &str) -> bool {
    crate::working::TEXTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    put_text(text)
}

/// The same as a step of `after_saves`: what was asked for after it comes after it, so it isn't counted (`texts`).
pub fn put_text(text: &str) -> bool {
    copied(Code::CopyText, crate::sys::clipboard::text(text))
}

/// (Who asked says it to the person.)
fn copied<E: std::fmt::Display>(code: Code, done: Result<(), E>) -> bool {
    done.map_err(|e| faults::log(code, e)).is_ok()
}

/// The files themselves on the clipboard, ready to paste into a folder, chat or e-mail.
pub fn copy_files(paths: &[&Path]) -> bool {
    crate::working::TEXTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    put_files(paths)
}

/// As `put_text`.
fn put_files(paths: &[&Path]) -> bool {
    copied(Code::CopyText, crate::sys::clipboard::files(paths))
}

/// Open something with its default handler: the default file manager for folders, the default
/// viewer/player for files, the default browser for links.
pub fn open_path(p: &Path) {
    if !crate::viewer::open_preferred(p) {
        crate::opener::open(p.as_os_str());
    }
}

/// The system couldn't open this file, folder or link.
pub fn not_opened(target: &std::ffi::OsStr) {
    faults::say(why_not_opened(target));
}

fn why_not_opened(target: &std::ffi::OsStr) -> String {
    let path = Path::new(target);
    if !path.is_absolute() {
        return "Couldn't open the link: no program was found for it.".into();
    }
    let name = path.file_name().unwrap_or(target).to_string_lossy();
    if path.exists() { format!("Couldn't open {name}: no program was found for it.") } else { format!("Couldn't open {name}: it was moved or deleted.") }
}

/// The "open folder and select" call of the default file manager.
pub fn show_in_folder(p: &Path) {
    crate::opener::show_in_folder(p);
}

/// The source of the pictures that auto capture takes.
pub const AUTO: &str = "Auto capture";

/// Run the after-capture tasks for a picture of auto capture.
pub fn after_auto_capture(shared: &Arc<Shared>, img: RgbaImage, info: NameInfo) {
    let s = shared.settings();
    let steps = Steps::from(&s);
    let folder = steps.show_in_folder;
    after_capture_with(shared, img, info, false, AUTO, Steps { show_in_folder: folder, ..steps.unseen(&s) });
}

/// Run these after-capture steps on a capture (the editor, pinning, the quick task menu and the
/// after-capture window have been dealt with before). False: it isn't saved.
pub fn after_capture_with(shared: &Arc<Shared>, img: RgbaImage, info: NameInfo, window_capture: bool, source: &str, st: Steps) -> bool {
    let s = shared.settings();
    let img = image_steps(img, &st, &s);
    let info = NameInfo { width: img.width(), height: img.height(), ..info };
    if st.analyze {
        start_analysis(shared.clone(), img.clone(), source == AUTO);
    }
    let codes = if st.qr { faults::run(Code::ReadText, || crate::extras::qr_read(&img)).unwrap_or_default() } else { Vec::new() };
    // (The window copies what they say, so the picture is copied before.)
    let tell_codes = || {
        if !codes.is_empty() {
            shared.send(Event::QrFound(codes.clone(), source == AUTO));
        }
    };
    if st.ocr {
        start_ocr(shared.clone(), img.clone(), source == AUTO);
    }
    if !st.needs_file() {
        if st.copy_image && faults::attempt(Code::CopyPicture, || copy_image(&img)).is_some() {
            const COPIED: &str = "Copied to clipboard";
            shared.send(Event::Status(COPIED.into()));
            // (No file is saved, so nothing else says that it worked when the window is closed.)
            if s.show_notification && source != AUTO && crate::native::running() {
                crate::native::message(crate::APP_NAME, COPIED);
            }
        }
        tell_codes();
        return true;
    }
    // Squeezed soon after it's saved, it needs no time for that now. (An upload would take the larger file.)
    let quick = Settings { fast_png: s.fast_png || s.shrink_png && st.save && !st.upload, ..s.clone() };
    let Some((bytes, ext)) = encode_somehow(&img, &quick) else {
        tell_codes();
        return false;
    };
    if st.copy_image {
        // The saved PNG goes on the clipboard as it is: encoded once, small, quick to paste.
        let saved_png = (ext == "png").then_some(&bytes[..]);
        faults::attempt(Code::CopyPicture, || copy_image_with(&img, saved_png));
    }
    // (What they say is copied last, after the file or its path.)
    let path = if st.save && st.save_dialog {
        // After-capture step "Save image to file with dialog".
        let suggested = new_path(&s, &info, window_capture, ext);
        let window = rfd::FileDialog::new()
            .set_title("Save the capture")
            .set_directory(suggested.parent().unwrap_or(Path::new(".")))
            .set_file_name(suggested.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            .add_filter(format!("{} picture", ext.to_uppercase()), &[ext]);
        match ask_where(window, ext) {
            Some(p) => p,
            None => {
                shared.send(Event::Status("Not saved (Save as was cancelled).".into()));
                tell_codes();
                return true;
            }
        }
    } else if st.save {
        new_path(&s, &info, window_capture, ext)
    } else {
        let dir = crate::sys::files::working_folder().join("Sharecrab");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(format!("{}.{ext}", file_name(&s.name_pattern, &info)))
    };
    let path = match keep(path, &bytes, &other_folders(), st.save && st.save_dialog) {
        Ok((path, None)) => path,
        Ok((path, Some(e))) => {
            shared.send(Event::NotSaved(NotSaved::new(&e, &s, &is_in("capture", &path), Held::Nothing)));
            path
        }
        Err(e) => {
            tell_codes();
            // Nowhere to put it: the window keeps it, with the steps that are left.
            let steps = Steps { beautify: false, effects: false, annotate: false, copy_image: false, pin: false, save_dialog: false, analyze: false, qr: false, ocr: false, ..st };
            let kept = (img, crate::editor::Pending { info, window: window_capture, source: source.into(), steps: Some(steps), held: None });
            shared.send(Event::NotSaved(NotSaved::new(&e, &s, "", Held::Capture(Box::new(kept), bytes.len() as u64))));
            return false;
        }
    };
    let t = naming::now();
    let item = Item {
        id: history::new_id(),
        kind: Kind::Image,
        path: path.to_string_lossy().into_owned(),
        time: t.text(),
        unix: naming::unix_time(),
        url: String::new(),
        uploads: Vec::new(),
        source: source.to_string(),
        width: img.width(),
        height: img.height(),
        bytes: bytes.len() as u64,
        window: info.window(),
        more: Default::default(),
    };
    if st.thumbnail && st.save {
        faults::attempt(Code::Thumbnail, || save_thumbnail(&img, &path, &s));
    }
    let copy = |what: fn(&str) -> bool, of: &str| {
        if faults::run(Code::CopyText, || what(of)) == Some(false) {
            faults::told(Code::CopyText);
        }
    };
    if st.copy_file_path {
        copy(put_text, &item.path);
    }
    if st.copy_folder_path {
        copy(put_text, &path.parent().unwrap_or(&path).display().to_string());
    }
    if st.copy_file {
        copy(|file| put_files(&[Path::new(file)]), &item.path);
    }
    tell_codes();
    if st.show_in_folder {
        show_in_folder(&path);
    }
    if st.print {
        crate::opener::print(&path, &img);
    }
    if st.actions {
        match run_actions(&s, &path) {
            Ok(0) => shared.send(Event::Status("No action is switched on (Settings \u{203A} After capture).".into())),
            Ok(_) => {}
            Err((why, cause)) => faults::report_as(Code::External, why, cause),
        }
    }
    if st.upload {
        upload_step(shared, &st, item.clone());
    }
    // Squeezing waits when the file may be deleted after uploading.
    let (id, squeeze) = (item.id, s.shrink_png && st.save && ext == "png" && !(st.upload && st.delete_after));
    // (Another format can show its see-through parts in another way: that one is read from its file.)
    let as_saved = s.toast_preview && (ext == "png" || crate::pngfile::opaque(&img));
    shared.send(Event::Captured(item, as_saved.then_some(img)));
    if squeeze {
        crate::squeeze::later(shared, id, &path);
    }
    true
}

/// Fetch what a link points to (up to 200 MB), keep it in the screenshots folder, and upload it
/// to the chosen destination.
pub fn upload_from_link(shared: Arc<Shared>, link: String) {
    spawn_as(Code::Fetch, move || {
        shared.send(Event::Status(format!("Fetching {link}\u{2026}")));
        let s = shared.settings();
        match fetch_link(&s, &link) {
            Ok(path) => {
                let item = Item {
                    id: history::new_id(),
                    kind: Kind::of(&path),
                    bytes: std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    path: path.to_string_lossy().into_owned(),
                    time: naming::now().text(),
                    unix: naming::unix_time(),
                    url: String::new(),
                    uploads: Vec::new(),
                    source: "Link".into(),
                    width: 0,
                    height: 0,
                    window: String::new(),
                    more: Default::default(),
                };
                shared.send(Event::Captured(item.clone(), None));
                start_upload(shared, item);
            }
            Err((code, e)) => faults::report(code, e),
        }
    });
}

/// What is there, and a name and an ending for it.
fn fetched(link: &str) -> Result<(String, String, Vec<u8>), String> {
    let mut resp = crate::cloud::download(link).map_err(|e| e.to_string())?;
    let kind = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let (name, ext) = naming::of_link(link, &kind);
    let data = read_at_most(resp.body_mut().as_reader(), 200 << 20).map_err(|e| e.to_string())?;
    Ok((name, ext, data))
}

fn fetch_link(s: &Settings, link: &str) -> Result<PathBuf, (Code, String)> {
    let (name, ext, data) = fetched(link).map_err(|e| (Code::Fetch, e))?;
    let unsaved = |e: std::io::Error| {
        let e = Trouble { path: s.screenshots_root(), error: e };
        (e.code(), e.says(s))
    };
    let dir = s.screenshots_root().join(naming::expand_folder(&s.subfolder_pattern, None));
    std::fs::create_dir_all(&dir).map_err(unsaved)?;
    // (Another file of this name can be on its way.)
    write_new(free_path(&dir, &name, &ext), &data).map_err(unsaved)
}

/// The upload step of a new capture or recording: asks first when that is chosen.
pub fn upload_step(shared: &Arc<Shared>, st: &Steps, item: Item) {
    if st.before_upload {
        shared.send(Event::BeforeUpload(Box::new((item, st.delete_after))));
    } else {
        let by_itself = item.source == AUTO;
        start_upload_with(shared.clone(), item, st.delete_after, by_itself);
    }
}

/// Open any address the system understands (for example `ms-settings:` pages).
pub fn open_url_any(url: &str) {
    crate::opener::open(std::ffi::OsStr::new(url));
}

pub fn open_url(url: &str) {
    if url.starts_with("http://") || url.starts_with("https://") {
        open_url_any(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It would hold back a picture that was asked for before it.
    #[test]
    fn only_what_is_copied_beside_the_queue_counts() {
        const NAME: &str = "tasks::tests::only_what_is_copied_beside_the_queue_counts";
        let Some(home) = crate::oldfiles::in_a_folder_of_its_own(NAME) else { return };
        let texts = || crate::working::TEXTS.load(std::sync::atomic::Ordering::SeqCst);
        let settings = Settings { screenshots_folder: home.join("shots").to_string_lossy().into(), ..Default::default() };
        let shared = Arc::new(Shared { settings: Mutex::new(settings), tx: Mutex::new(std::sync::mpsc::channel().0), wake: Default::default() });
        let before = texts();
        after_capture_with(&shared, RgbaImage::new(4, 4), NameInfo::default(), false, "Region", Steps { save: true, copy_file_path: true, ..Default::default() });
        crate::actions::picked_colour(&shared, [1, 2, 3]);
        saves_done();
        assert_eq!(texts(), before);
        copy_files(&[Path::new("/nowhere/a.png")]);
        assert_ne!(texts(), before);
    }

    #[cfg(windows)]
    #[test]
    fn a_programs_folder_is_known_in_any_case() {
        for name in ["%WINDIR%", "%WinDir%", "%windir%", "%AppData%"] {
            let a = crate::settings::ExternalAction { name: String::new(), program: format!(r"{name}\x.exe"), args: String::new(), enabled: true, hidden: false };
            assert!(!a.command(std::path::Path::new("a.png")).0.contains('%'), "{name}");
        }
    }

    #[test]
    fn a_text_copied_since_stays() {
        assert_eq!(copy_image_after(&RgbaImage::new(4, 4), None, texts().wrapping_sub(1)), Ok(false));
    }

    /// An action really runs on a saved capture (hidden, so nothing shows): a copy of the file
    /// appears where the action put it.
    #[cfg(windows)]
    #[test]
    fn actions_run_for_real() {
        let dir = std::env::temp_dir().join(format!("sharecrab-action-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shot 1.png");
        std::fs::write(&file, b"picture").unwrap();
        let mut s = Settings::default();
        s.actions = vec![crate::settings::ExternalAction { name: "copy".into(), program: r"%windir%\System32\cmd.exe".into(), args: r#"/c copy "%input" "%input.bak""#.into(), enabled: true, hidden: true }];
        assert_eq!(run_actions(&s, &file).unwrap(), 1);
        let copy = dir.join("shot 1.png.bak");
        for _ in 0..50 {
            // (It's there before it is whole.)
            if std::fs::read(&copy).is_ok_and(|b| b == b"picture") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(std::fs::read(&copy).unwrap(), b"picture");
        s.actions[0].enabled = false;
        assert_eq!(run_actions(&s, &file).unwrap(), 0, "switched off: not run");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An action that has ended is in the system's list no more.
    #[cfg(target_os = "linux")]
    #[test]
    fn actions_leave_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("sharecrab-action-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, told) = (dir.join("shot 1.png"), dir.join("shot 1.png.pid"));
        let action = crate::settings::ExternalAction { name: "tell".into(), program: "/bin/sh".into(), args: r#"-c "echo $$ > '%input.pid'""#.into(), enabled: true, hidden: true };
        // (One that can't start holds up none after it.)
        let gone = crate::settings::ExternalAction { name: "gone".into(), program: dir.join("gone").to_string_lossy().into(), ..action.clone() };
        assert!(run_actions(&Settings { actions: vec![gone, action], ..Default::default() }, &file).unwrap_err().0.starts_with("gone: "));
        let within = |what: &dyn Fn() -> bool| (0..100).any(|_| what() || { std::thread::sleep(std::time::Duration::from_millis(50)); false });
        let id = || std::fs::read_to_string(&told).unwrap_or_default().trim().to_string();
        assert!(within(&|| !id().is_empty()));
        assert!(within(&|| !Path::new("/proc").join(id()).exists()), "it stays in the list");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A capture that isn't saved waits for its upload where nobody else can look.
    #[cfg(target_os = "linux")]
    #[test]
    fn unsaved_captures_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (shared, rx) = shared(Settings::default());
        assert!(after_capture_with(&shared, RgbaImage::new(4, 4), NameInfo::default(), false, "Region", Steps { actions: true, ..Default::default() }));
        let item = rx.try_iter().find_map(|e| if let Event::Captured(i, _) = e { Some(i) } else { None }).unwrap();
        let file = Path::new(&item.path);
        assert!(file.exists() && file.ancestors().skip(1).filter(|f| f.is_dir()).any(|f| f.metadata().unwrap().permissions().mode() & 0o077 == 0), "{file:?}");
        std::fs::remove_file(file).unwrap();
    }

    /// Printing is set up for the kinds Sharecrab saves: Windows has a "print" verb for them (its
    /// Print Pictures dialog). Nothing is printed.
    #[cfg(windows)]
    #[test]
    fn print_is_set_up() {
        for ext in ["png", "jpg"] {
            let c = crate::opener::print_command(ext);
            eprintln!(".{ext} prints with {c:?}");
            assert!(c.is_some_and(|c| !c.is_empty()), ".{ext} has no print command");
        }
    }

    /// Several files from the clipboard go up as one group: their links are copied together.
    #[test]
    fn copied_files_go_up_together() {
        let _alone = crate::outgoing::tests::line_alone();
        let dir = std::env::temp_dir().join(format!("sharecrab-copied-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = "https://x.test/a";
        let answer = format!("HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{link}", link.len());
        let (at, _asked) = crate::cloud::tests::answers(vec![answer; 2]);
        let (shared, rx) = shared(Settings {
            service: crate::settings::Service::Custom,
            uploader: crate::settings::Uploader { request_url: at, ..Default::default() },
            copy_url: false,
            shorten_url: false,
            ..Default::default()
        });
        let files: Vec<_> = ["a.txt", "b.txt"].map(|n| dir.join(n)).into();
        files.iter().for_each(|f| std::fs::write(f, "x").unwrap());
        upload_content_here(&shared, ClipContent::Files(files));
        let mut together = Vec::new();
        while together.len() < 2 {
            if let Event::Uploaded { quiet, .. } = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
                together.push(quiet);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(together, [true; 2]);
    }

    fn shared(settings: Settings) -> (Arc<Shared>, std::sync::mpsc::Receiver<Event>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Arc::new(Shared { settings: Mutex::new(settings), tx: Mutex::new(tx), wake: Default::default() }), rx)
    }

    /// Another screenshots folder is for new captures: the history still finds the earlier ones.
    #[test]
    fn another_folder_keeps_the_history() {
        let dir = std::env::temp_dir().join(format!("sharecrab-folders-{}", crate::naming::random_u64()));
        let mut lines = String::new();
        for folder in ["first", "second"] {
            let s = Settings { screenshots_folder: dir.join(folder).display().to_string(), ..Default::default() };
            let (path, wrong) = keep(new_path(&s, &NameInfo::default(), false, "png"), b"one", &[], false).unwrap();
            assert!(wrong.is_none() && path.starts_with(dir.join(folder)));
            lines += &format!("{}\n", serde_json::json!({ "id": history::new_id(), "kind": "Image", "path": path, "unix": 1 }));
        }
        let kept = history::parse(&lines);
        assert!(kept.len() == 2 && kept.iter().all(|i| i.exists()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A full drive and one that isn't there are told apart, and the chosen folder is named.
    #[test]
    fn why_it_was_not_saved() {
        let dir = std::env::temp_dir().join(format!("sharecrab-full-{}", crate::naming::random_u64()));
        let (full, spare) = (dir.join("full"), dir.join("spare"));
        std::fs::create_dir_all(full.join("2026-12")).unwrap();
        std::fs::write(full.join("drive is full"), "").unwrap();
        let s = Settings { screenshots_folder: full.display().to_string(), ..Default::default() };
        let one = full.join("2026-12").join("a.png");
        let (path, wrong) = keep(one.clone(), b"one", &[spare.clone()], false).unwrap();
        assert_eq!(path, spare.join("a.png"));
        assert_eq!(wrong.unwrap().says(&s), is_full(&full));
        assert!(crate::savefile::nearly_full(&full.join("2026-12")) && !crate::savefile::nearly_full(&spare));
        let e = keep(one.clone(), b"one", &[], false).unwrap_err();
        assert!(e.full() && e.folder(&s) == full && !one.exists());
        std::fs::remove_file(full.join("drive is full")).unwrap();
        assert_eq!(keep(one.clone(), b"one", &[], false).unwrap().0, one);
        std::fs::remove_dir_all(dir).unwrap();
        // What the system says for a full drive, and a drive letter that nothing has.
        assert!(Trouble { path: one, error: std::io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 }) }.full());
        let letter = ('D'..='Z').rev().map(|c| format!("{c}:\\")).find(|r| !Path::new(r).exists());
        if let Some(root) = if cfg!(windows) { letter } else { Some("/media/nobody/USB".into()) } {
            let e = keep(Path::new(&root).join("Shots").join("a.png"), b"one", &[], false).unwrap_err();
            assert!(!e.full() && e.says(&s).ends_with("isn't connected."), "{}", e.says(&s));
        }
    }

    /// Captures of one moment get the same name from a pattern with the time: none is lost.
    #[test]
    fn captures_of_one_moment_are_all_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-same-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let start = std::sync::Barrier::new(8);
        let kept: std::collections::HashSet<PathBuf> = std::thread::scope(|t| {
            let all: Vec<_> = (0..8u8)
                .map(|n| {
                    let (start, path) = (&start, dir.join("12-00-00.png"));
                    t.spawn(move || {
                        start.wait();
                        let (path, _) = keep(path, &[n; 9], &[], false).unwrap();
                        assert_eq!(std::fs::read(&path).unwrap(), [n; 9]);
                        path
                    })
                })
                .collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!((kept.len(), std::fs::read_dir(&dir).unwrap().count()), (8, 8));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A capture goes to the first folder that takes it, and never over another file.
    #[test]
    fn captures_are_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-keep-{}", crate::naming::random_u64()));
        let (gone, spare) = (dir.join("gone"), dir.join("spare"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&gone, "a file, not a folder").unwrap();
        let (path, wrong) = keep(dir.join("a.png"), b"one", &[], false).unwrap();
        assert!(path == dir.join("a.png") && wrong.is_none());
        for name in ["a.png", "a (1).png"] {
            let (path, wrong) = keep(gone.join("a.png"), b"two", &[gone.join("too"), spare.clone()], false).unwrap();
            assert_eq!(path, spare.join(name));
            assert!(wrong.unwrap().path.starts_with(&gone) && std::fs::read(path).unwrap() == b"two");
        }
        assert!(keep(gone.join("a.png"), b"two", &[gone.join("too")], false).is_err());
        // "Save as" over a file that's there.
        let (path, wrong) = keep(dir.join("a.png"), b"three", &[], true).unwrap();
        assert!(path == dir.join("a.png") && wrong.is_none());
        assert_eq!(std::fs::read(dir.join("a.png")).unwrap(), b"three");
        // Nothing half done stays behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count() + std::fs::read_dir(&spare).unwrap().count(), 3 + 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Asked first, with what was chosen for the file after it; nothing goes before the answer.
    #[test]
    fn thumbnails_are_what_their_ending_says() {
        let dir = std::env::temp_dir().join(format!("sharecrab-small-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = RgbaImage::from_pixel(40, 20, image::Rgba([200, 10, 10, 255]));
        for (name, kind) in [("a.jpg", image::ImageFormat::Jpeg), ("c.JPEG", image::ImageFormat::Jpeg), ("b.png", image::ImageFormat::Png)] {
            let to = save_thumbnail(&img, &dir.join(name), &Settings { image_format: ImageFormat::WebP, ..Default::default() }).unwrap();
            assert_eq!(image::guess_format(&std::fs::read(&to).unwrap()).unwrap(), kind, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_old_working_files_go() {
        let temp = std::env::temp_dir().join(format!("sharecrab-old-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(temp.join("Sharecrab")).unwrap();
        let file = |name: &str, days: u64| {
            let p = temp.join(name);
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 3600)).unwrap();
            p
        };
        let gone = [file("sharecrab-gif-1.tmp", 8), file("Sharecrab/text_ab.txt", 8), file("Sharecrab/sharecrab-1f.tmp", 8), file("Sharecrab-uninstall-1.exe", 8), file("sharecrab-can-123.mp4", 1), file("sharecrab-made-1f.mp4", 2)];
        let kept = [file("sharecrab-gif-2.tmp", 6), file("Sharecrab/2026-12-01.png", 99), file("Sharecrab/a.zip", 99), file("sharecrab-12.mp4", 99), file("sharecrab-can-123.mp4.png", 99), file("sharecrab-can-dance.mp4", 99), file("sharecrab-can-7.mp4", 0), file("sharecrab-made-2f.mp4", 0), file("other.tmp", 99)];
        let needed = file("sharecrab-gif-3.tmp", 30);
        clean_working_files(&temp, std::slice::from_ref(&needed));
        assert!(needed.exists());
        assert!(gone.iter().all(|p| !p.exists()) && kept.iter().all(|p| p.exists()));
        // Half saved in a folder for captures.
        let gone = [file("a.png", 2), file("sharecrab-1f.tmp", 2), file("sharecrab-ab12.tmp", 5), file("d.png.tmp", 4)];
        // (Beside no picture, as another program made it, and one that is being made.)
        let kept = [file("b.jpg", 2), file("e.png.tmp", 2), file("d copy.png", 3), file("d copy.png.tmp", 4), file("c.png.tmp", 0), file("sharecrab-2f.tmp", 0), file("c.png", 0), file("d.png", 3), file("sharecrab-notes.tmp", 2), file("e.txt", 2)];
        std::fs::write(&kept[0], "a picture").unwrap();
        std::fs::write(&kept[3], "notes").unwrap();
        std::fs::File::options().write(true).open(&kept[3]).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(4 * 24 * 3600)).unwrap();
        clean_half_saved(&temp);
        assert!(gone.iter().all(|p| !p.exists()) && kept.iter().all(|p| p.exists()));
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn old_unsaved_captures_go() {
        let dir = std::env::temp_dir().join(format!("sharecrab-unsaved-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("saved")).unwrap();
        let mut items = Vec::new();
        // The days since it was taken, and since it was changed.
        let mut file = |name: &str, kind: Kind, taken: u64, changed: u64| {
            let p = dir.join(name);
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(changed * 24 * 3600)).unwrap();
            let line = serde_json::json!({"id": items.len() + 1, "kind": kind, "path": p, "unix": naming::unix_time() - taken * 24 * 3600, "width": 9});
            items.extend(history::parse(&line.to_string()));
            p
        };
        let gone = file("a.png", Kind::Image, 8, 8);
        // Drawn on right after it was taken.
        let at_once = file("at once.png", Kind::Image, 8, 8);
        std::fs::File::options().write(true).open(&at_once).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600 - 20)).unwrap();
        let used = file("used.png", Kind::Image, 8, 8);
        let packed = file("packed.zip", Kind::File, 8, 8);
        // A package with the name of one that is gone since long.
        file("packed.zip", Kind::File, 20, 8);
        let kept = [file("new.png", Kind::Image, 6, 6), file("drawn on.png", Kind::Image, 30, 20), file("alone.png", Kind::Image, 30, 20), file("saved/b.png", Kind::Image, 99, 99), file("c.zip", Kind::File, 99, 99)];
        items.iter_mut().filter(|i| i.path.ends_with("packed.zip")).for_each(|i| i.source = crate::extras::PACKED.into());
        // Drawn on, and uploaded once more after that. The first line of one was removed from the history.
        items.retain(|i| !i.path.ends_with("alone.png"));
        for (id, path) in [(98, &kept[1]), (99, &kept[2])] {
            let again = serde_json::json!({"id": id, "kind": Kind::Image, "path": path, "unix": naming::unix_time() - 10 * 24 * 3600});
            items.extend(history::parse(&again.to_string()));
        }
        let editor = InUse::start(&used);
        leftovers::clean_unsaved(&dir, &items);
        assert!(!gone.exists() && !packed.exists() && used.exists() && at_once.exists() && kept.iter().all(|p| p.exists()));
        drop(editor);
        leftovers::clean_unsaved(&dir, &items);
        assert!(!used.exists() && kept.iter().all(|p| p.exists()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_names_have_the_right_ending() {
        let of = |n: &str, ext| with_ending(PathBuf::from(n), ext).to_string_lossy().into_owned();
        assert_eq!(of("a.png", "png"), "a.png");
        assert_eq!(of("a.JPEG", "jpg"), "a.JPEG");
        assert_eq!(of("a", "png"), "a.png");
        assert_eq!(of("v1.2", "png"), "v1.2.png");
        assert_eq!(of("a.jpg", "png"), "a.jpg.png");
    }

    /// What can't be opened is told, with why.
    #[test]
    fn says_what_did_not_open() {
        let here = std::env::temp_dir().join(format!("sharecrab-open-{}.xyz", crate::naming::random_u64()));
        let name = here.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(why_not_opened(here.as_os_str()), format!("Couldn't open {name}: it was moved or deleted."));
        std::fs::write(&here, "x").unwrap();
        assert_eq!(why_not_opened(here.as_os_str()), format!("Couldn't open {name}: no program was found for it."));
        std::fs::remove_file(&here).unwrap();
        assert!(why_not_opened("https://example.com/a.png".as_ref()).contains("the link"));
    }

    /// A picture file from the clipboard is a picture in the history, not just a file.
    #[test]
    fn copied_files_keep_their_kind() {
        // (Nothing is sent: the uploader has no address.)
        let dir = std::env::temp_dir().join(format!("sharecrab-copied-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = ["a.png", "b.mp4", "c.txt"].map(|f| dir.join(f));
        files.iter().for_each(|f| std::fs::write(f, "x").unwrap());
        let (shared, rx) = shared(Settings { service: crate::settings::Service::Custom, ..Default::default() });
        upload_content_here(&shared, ClipContent::Files(files.to_vec()));
        let kinds: Vec<Kind> = rx.try_iter().filter_map(|e| if let Event::Added(i) = e { Some(i.kind) } else { None }).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(kinds == [Kind::Image, Kind::Video, Kind::File]);
    }

    /// The videos of one press have one name, also with a random part, and each its own size.
    #[test]
    fn files_of_one_press_have_one_name() {
        let root = std::env::temp_dir().join(format!("sharecrab-together-{}", crate::naming::random_u64()));
        let s = Settings { screenshots_folder: root.display().to_string(), name_pattern: "%ra{10}_%widthx%height".into(), ..Default::default() };
        let names: Vec<_> = paths_together(&s, &NameInfo::default(), &[(640, 360), (800, 600)], "mp4").iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!((&names[0][10..], &names[1][10..]), ("_640x360.mp4", "_800x600.mp4"));
        assert_eq!(names[0][..10], names[1][..10]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn upload_step_asks() {
        let s = Settings { before_upload_window: true, delete_after_upload: true, ..Default::default() };
        let (st, (shared, rx)) = (Steps::from(&s), shared(s));
        upload_step(&shared, &st, history::parse(r#"{"id":7,"path":"C:/x/clip.mp4","kind":"Video","unix":1}"#).remove(0));
        let Ok(Event::BeforeUpload(asked)) = rx.try_recv() else { panic!("not asked") };
        assert_eq!((asked.0.id, asked.1), (7, true));
        assert!(rx.try_recv().is_err());
    }

    /// Every after-capture step has its switch, the quick task menu offers its
    /// choices, the picture steps change the picture, and an action's command line is right.
    #[test]
    fn after_capture_steps() {
        let mut s = Settings::default();
        let base = Steps::from(&s);
        assert!(base.copy_image && base.save && !base.upload, "ShareX's defaults: copy and save");
        for flip in [
            |s: &mut Settings| s.beautify_image = true,
            |s: &mut Settings| s.add_effects = true,
            |s: &mut Settings| s.run_actions = true,
            |s: &mut Settings| s.copy_folder_path = true,
            |s: &mut Settings| s.analyze_image = true,
            |s: &mut Settings| s.scan_qr = true,
            |s: &mut Settings| s.do_ocr = true,
            |s: &mut Settings| s.before_upload_window = true,
            |s: &mut Settings| s.delete_after_upload = true,
            |s: &mut Settings| s.save_thumbnail = true,
        ] {
            let mut t = Settings::default();
            flip(&mut t);
            assert_ne!(Steps::from(&t), base, "each switch reaches its step");
        }
        assert_eq!(Steps::from(&Settings { print_image: true, ..Default::default() }).print, crate::sys::can_have(crate::sys::Depends::Print), "only where it can print");
        let mut st = base.clone();
        assert_eq!(st.rows().len(), 20);
        let quick = quick_tasks();
        assert_eq!(quick.len(), 10);
        assert!(quick[0].1.save && quick[0].1.upload && !quick[0].1.annotate);
        assert!(quick[9].1.annotate && !quick[9].1.save);
        // Beautify adds space around; an effect changes the pixels.
        let img = crate::testimage::make();
        s.beautify_pad = 40;
        let b = image_steps(img.clone(), &Steps { beautify: true, ..Default::default() }, &s);
        assert_eq!((b.width(), b.height()), (img.width() + 80, img.height() + 80));
        s.effect = 0; // grey
        let g = image_steps(img.clone(), &Steps { effects: true, ..Default::default() }, &s);
        assert!(g.pixels().all(|p| p[0] == p[1] && p[1] == p[2]), "grey");
        assert_eq!(image_steps(img.clone(), &Steps::default(), &s), img, "untouched without them");
        // Actions: %input becomes the file, quotes keep spaces together, %WinDir% is expanded (Windows takes it in any case).
        let a = crate::settings::ExternalAction { name: "x".into(), program: if cfg!(windows) { r"%WinDir%\notepad.exe" } else { "%home%/notepad.exe" }.into(), args: r#"/a "%input" --b"#.into(), enabled: true, hidden: false };
        let (prog, args) = a.command(Path::new(r"C:\My Pictures\shot 1.png"));
        assert!(prog.ends_with("notepad.exe") && !prog.contains('%'), "{prog}");
        assert_eq!(args, vec!["/a".to_string(), r"C:\My Pictures\shot 1.png".into(), "--b".into()]);
    }

    /// In a game and with auto capture, no editor and no pin comes up.
    #[test]
    fn a_picture_that_no_window_may_show_is_saved() {
        let s = Settings::default();
        let saved = Steps { save: true, ..Default::default() };
        for only in [Steps { annotate: true, ..Default::default() }, Steps { pin: true, ..Default::default() }, Steps { show_in_folder: true, ..Default::default() }, Steps { save_dialog: true, ..saved.clone() }] {
            assert_eq!(only.unseen(&s), saved);
        }
        let copied = Steps { copy_image: true, ..Default::default() };
        assert_eq!(Steps { annotate: true, ..copied.clone() }.unseen(&s), copied);
        assert_eq!(Steps::default().unseen(&s), Steps::default(), "nothing was asked for");
        let asks = Settings { after_capture_window: true, ..Default::default() };
        assert_eq!(Steps::default().unseen(&asks), saved);
    }

    /// Captures are saved one after the other, in the order they were taken, also when the first is
    /// the slowest; and taking them doesn't wait for that.
    #[test]
    fn saves_keep_their_order() {
        let (done, order) = std::sync::mpsc::channel();
        // (The first one waits until all are taken: this would hang if taking them waited for it.)
        let (go, first) = std::sync::mpsc::channel::<()>();
        let mut first = Some(first);
        for (n, ms) in [(1, 0), (2, 50), (3, 0)] {
            let (done, first) = (done.clone(), first.take());
            save_in_order(move || {
                first.into_iter().for_each(|go| go.recv().unwrap());
                std::thread::sleep(std::time::Duration::from_millis(ms));
                done.send(n).unwrap();
            });
        }
        assert!(saving() && crate::working::working());
        go.send(()).unwrap();
        // One that fails doesn't stop those after it.
        save_in_order(|| std::panic::resume_unwind(Box::new(())));
        save_in_order(move || done.send(4).unwrap());
        saves_done();
        assert_eq!(order.iter().collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(!saving());
    }

    fn noise(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = (crate::naming::random_u64() ^ (x as u64 * 31 + y as u64)) as u32;
            image::Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, 255])
        })
    }

    /// What goes on the clipboard now versus before (on a real screenshot; the clipboard itself
    /// isn't touched).
    #[cfg(windows)]
    #[test]
    fn clipboard_content_is_smaller_and_quicker() {
        let m = crate::capture::cursor_monitor();
        let Some(img) = crate::capture::grab(m, false) else { return };
        // Before: an RGBA PNG at default compression + a 32-bit picture with alpha.
        let t = std::time::Instant::now();
        let mut old_png = Vec::new();
        {
            use image::ImageEncoder;
            image::codecs::png::PngEncoder::new(&mut old_png)
                .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let old_time = t.elapsed();
        let old_total = old_png.len() + (img.width() * img.height() * 4) as usize;
        // Now: the PNG that was saved anyway (no extra work) + a 24-bit picture.
        let s = Settings::default();
        let (saved, _) = encode(&img, &s).unwrap();
        let t = std::time::Instant::now();
        let dib = dib24(&img);
        let new_time = t.elapsed();
        let new_total = saved.len() + dib.len();
        eprintln!(
            "before: {:.1} MB, {:?} extra work · now: {:.1} MB, {:?} extra work · PNG {:.1} → {:.1} MB",
            old_total as f64 / 1e6,
            old_time,
            new_total as f64 / 1e6,
            new_time,
            old_png.len() as f64 / 1e6,
            saved.len() as f64 / 1e6
        );
        assert!(new_total < old_total);
        assert!(saved.len() <= old_png.len());
        let stride = ((img.width() * 3 + 3) & !3) as usize;
        assert_eq!(dib.len(), 40 + stride * img.height() as usize);
    }

    /// Everything put on the clipboard is pixel-for-pixel the capture: nothing is lost.
    #[test]
    fn clipboard_is_pixel_exact() {
        let img = noise(321, 123); // odd width: DIB rows get padding
        let s = Settings::default();
        let (saved, _) = encode(&img, &s).unwrap();
        for png in [saved, clipboard_png(&img).unwrap()] {
            let back = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(back.as_raw(), img.as_raw());
        }
        let dib = dib24(&img);
        let (w, h) = (img.width() as usize, img.height() as usize);
        let stride = (w * 3 + 3) & !3;
        let head = [40u32.to_le_bytes(), 321u32.to_le_bytes(), 123u32.to_le_bytes(), [1, 0, 24, 0], [0; 4], ((stride * h) as u32).to_le_bytes()].concat();
        assert!(dib.starts_with(&head) && dib[head.len()..40].iter().all(|b| *b == 0));
        for y in 0..h {
            let row = &dib[40 + (h - 1 - y) * stride..][..w * 3];
            for x in 0..w {
                let p = img.get_pixel(x as u32, y as u32);
                assert_eq!(&row[x * 3..x * 3 + 3], &[p[2], p[1], p[0]]);
            }
        }
        // A picture with transparency keeps it.
        let mut clear = img.clone();
        clear.get_pixel_mut(0, 0)[3] = 0;
        let back = image::load_from_memory(&clipboard_png(&clear).unwrap()).unwrap().to_rgba8();
        assert_eq!(back.as_raw(), clear.as_raw());
    }

    /// Both PNG modes keep every pixel, see-through parts included.
    #[test]
    fn png_modes_are_lossless() {
        let mut img = noise(97, 61);
        for fast in [false, true] {
            let mut buf = Vec::new();
            png_bytes(&img, fast, &mut buf).unwrap();
            assert_eq!(image::load_from_memory(&buf).unwrap().to_rgba8().as_raw(), img.as_raw());
        }
        img.get_pixel_mut(3, 3)[3] = 40;
        let mut buf = Vec::new();
        png_bytes(&img, true, &mut buf).unwrap();
        assert_eq!(image::load_from_memory(&buf).unwrap().to_rgba8().as_raw(), img.as_raw());
    }

    /// Coloured lines one pixel wide keep their colour below quality 90 too, and a picture too
    /// tall for a JPEG says so.
    #[test]
    fn jpegs_keep_full_colour() {
        let img = RgbaImage::from_fn(64, 64, |x, _| image::Rgba(if x % 2 == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }));
        for q in [75, 90] {
            let back = image::load_from_memory(&jpeg_bytes(&img, q).unwrap()).unwrap().to_rgba8();
            let worst = img.as_raw().iter().zip(back.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst < 40, "quality {q}: off by {worst}");
        }
        // Small plain ones too: the reader before zune-jpeg 0.5.17 lost their lowest rows.
        for (w, h) in [(1, 9), (16, 16), (17, 9), (64, 64), (200, 100)] {
            let img = RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
            assert!(image::load_from_memory(&jpeg_bytes(&img, 90).unwrap()).unwrap().to_rgba8() == img, "{w}×{h}");
        }
        // Its code tables are made for the picture: smaller than with the standard ones.
        let img = crate::testimage::make();
        let mut plain = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 90).encode_image(&img).unwrap();
        assert!(jpeg_bytes(&img, 90).unwrap().len() < plain.len());
        assert!(jpeg_bytes(&RgbaImage::new(1, 65501), 90).unwrap_err().contains("65500"));
    }

    /// Windows' own reader, which its Photos and Paint use, shows the same picture.
    #[cfg(windows)]
    #[test]
    fn windows_opens_our_jpegs() {
        use windows::Graphics::Imaging::*;
        use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
        let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
        // (Odd sizes: the last blocks aren't full.)
        let img = image::imageops::crop_imm(&crate::testimage::make(), 0, 0, 333, 217).to_image();
        for q in [1, 75, 90, 100] {
            let jpg = jpeg_bytes(&img, q).unwrap();
            let read = || -> windows::core::Result<(u32, u32, Vec<u8>)> {
                let stream = InMemoryRandomAccessStream::new()?;
                let to = DataWriter::CreateDataWriter(&stream)?;
                to.WriteBytes(&jpg)?;
                to.StoreAsync()?.join()?;
                stream.Seek(0)?;
                let picture = BitmapDecoder::CreateAsync(&stream)?.join()?;
                let pixels = picture.GetPixelDataTransformedAsync(BitmapPixelFormat::Rgba8, BitmapAlphaMode::Ignore, &BitmapTransform::new()?, ExifOrientationMode::IgnoreExifOrientation, ColorManagementMode::DoNotColorManage)?.join()?;
                Ok((picture.PixelWidth()?, picture.PixelHeight()?, pixels.DetachPixelData()?.to_vec()))
            };
            let (w, h, theirs) = read().unwrap();
            assert_eq!((w, h), img.dimensions(), "quality {q}");
            let ours = image::load_from_memory(&jpg).unwrap().to_rgba8();
            let worst = ours.pixels().zip(theirs.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(move |i| a[i].abs_diff(b[i]))).max().unwrap();
            assert!(worst <= 4, "quality {q}: off by {worst}");
        }
    }

    #[test]
    fn auto_jpeg_rule() {
        let img = noise(200, 200); // ~120 KB as PNG
        let mut s = Settings::default();
        s.auto_jpeg_kb = 50;
        // Off by default: even a big screenshot stays a lossless PNG.
        assert_eq!(encode(&img, &s).unwrap().1, "png");
        s.auto_jpeg = true;
        let (b, ext) = encode(&img, &s).unwrap();
        assert_eq!(ext, "jpg");
        assert!(b.starts_with(&[0xFF, 0xD8]));
        s.auto_jpeg_quality = true;
        let (_, ext) = encode(&img, &s).unwrap();
        assert_eq!(ext, "jpg");
        s.auto_jpeg = false;
        assert_eq!(encode(&img, &s).unwrap().1, "png");
        // WebP is also switched to JPEG when too big (format != JPEG).
        s.auto_jpeg = true;
        s.image_format = ImageFormat::WebP;
        assert_eq!(encode(&img, &s).unwrap().1, "jpg");
        // Small pictures stay as they are.
        s.image_format = ImageFormat::Png;
        assert_eq!(encode(&noise(8, 8), &s).unwrap().1, "png");
        // Nor does one become a JPEG because it's saved the quick way, which takes more room.
        let img = crate::testimage::make();
        let size = |fast_png| encode(&img, &Settings { fast_png, ..Settings::default() }).unwrap().0.len();
        let fits = size(false).div_ceil(1000);
        assert!(size(true) > fits * 1000);
        for (auto_jpeg_kb, kind) in [(fits, "png"), (fits - 1, "jpg")] {
            assert_eq!(encode(&img, &Settings { fast_png: true, auto_jpeg_kb: auto_jpeg_kb as u32, ..s.clone() }).unwrap().1, kind);
        }
    }

    #[test]
    fn a_text_in_another_folder_is_told() {
        let dir = std::env::temp_dir().join(format!("sharecrab-text-{:x}", naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("drive is full"), "").unwrap();
        let (shared, rx) = shared(Settings { screenshots_folder: dir.display().to_string(), service: crate::settings::Service::Custom, ..Default::default() });
        upload_content_here(&shared, ClipContent::Text("words".into()));
        let mut told = false;
        for e in rx.try_iter() {
            match e {
                Event::NotSaved(_) => told = true,
                Event::Added(i) => std::fs::remove_file(i.path).unwrap(),
                _ => {}
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(told);
    }
}
