//! The main window: menu on the left, recent captures on the right, settings windows.

use crate::faults::{self, Code};
use crate::history::{self, Item, Kind};
use crate::textindex::Index;
use crate::textsearch::Search;
pub use crate::icons::Palette;
use crate::icons::{geo::*, *};
use crate::movefiles::{self, Repaired};
pub use crate::plaintext::{human_size, s_of};
use crate::setsearch::{self, Hit};
use crate::settings::{self, Action, Settings};
use crate::style::*;
pub(crate) use crate::style::CARD_ROUND;
use crate::sys::window::{self, hide, show_aside};
use crate::sys::words;
pub(crate) use crate::sys::window::{hwnd_of, raise_window, style_title_bar, visible};
use crate::tasks::{self, Event, Shared};
use crate::thumbs::Thumbs;
use crate::titlebar::{self, after_capture_title, editor_title, sheet, PIN_TITLE, ROOM, UPDATE_TITLE};
use gpui::{
    div, prelude::*, px, AnyElement, AnyWindowHandle, App as Cx, Context, Div, ElementId, Entity, ExternalPaths, FocusHandle, MouseButton, NavigationDirection, SharedString, Stateful, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MENU_WIDTH: f32 = 205.0;
/// The same in a narrow window: only the icons, so the page keeps its room.
const MENU_NARROW: f32 = 72.0;
const NARROW: f32 = 760.0;

/// The least room inside the main window and the editor's. It fits every screen, also a small one at a
/// high scale: at 1280 x 720 and 200 %, 640 x 312 is free.
pub const LEAST: (f32, f32) = (480.0, 240.0);

/// Whether the menu shows only its icons.
fn narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < NARROW
}

/// The menu's width in this window.
fn menu_width(window: &Window) -> f32 {
    if narrow(window) { MENU_NARROW } else { MENU_WIDTH }
}

/// The menu's width as last laid out, in pixels.
pub static MENU_SHOWN_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

const TILE_W: f32 = 205.0;
const TILE_H: f32 = 176.0;
const TILE_GAP: f32 = 13.0;

/// A tile's row with the file name: its place, its height, and how wide the link button at its end is.
const NAME_TOP: f32 = 6.0;

const NAME_SIDE: f32 = 4.0;
const NAME_H: f32 = 18.0;
const LINK_W: f32 = 22.0;

struct Toast {
    text: String,
    error: bool,
    /// It has the button that takes back what it says.
    undo: bool,
    at: Instant,
    /// The upload that it's about: it stays as long as that runs, and says how far it is.
    way: Option<Arc<crate::outgoing::Way>>,
}

impl Toast {
    fn new(text: impl Into<String>, error: bool) -> Toast {
        Toast { text: text.into(), error, undo: false, at: Instant::now(), way: None }
    }

    /// Its words, and how far its upload is. Uploads that wait show nothing of their own: the first one that runs
    /// tells how many there are.
    fn says(&self) -> Option<(String, String)> {
        self.way.as_ref().map_or_else(|| Some((self.text.clone(), String::new())), |way| way.says(&self.text))
    }

    fn is_about(&self, way: &Arc<crate::outgoing::Way>) -> bool {
        self.way.as_ref().is_some_and(|w| Arc::ptr_eq(w, way))
    }

    fn is_over(&self) -> bool {
        self.way.as_ref().map_or_else(|| self.at.elapsed() >= self.lasts(), |way| way.ended())
    }

    /// Errors stay longer, and what can be taken back.
    fn lasts(&self) -> Duration {
        crate::icons::message_stays(self.error || self.undo)
    }
}

/// The history, and how often it was changed or could have been.
#[derive(Default)]
pub struct Items(Vec<Item>, u64);

impl Items {
    pub fn new(items: Vec<Item>) -> Items {
        Items(items, 0)
    }

    /// Another number now: whatever was made from the items has to be made again.
    pub fn version(&self) -> u64 {
        self.1
    }
}

impl std::ops::Deref for Items {
    type Target = Vec<Item>;
    fn deref(&self) -> &Vec<Item> {
        &self.0
    }
}

impl std::ops::DerefMut for Items {
    fn deref_mut(&mut self) -> &mut Vec<Item> {
        self.1 += 1;
        &mut self.0
    }
}

pub struct App {
    shared: Arc<Shared>,
    rx: tasks::Events,
    items: Items,
    /// The text in the pictures, and the search in it.
    index: Index,
    search: Search,
    /// Tells the reader of pictures to look what's new. (None: nothing is read.)
    reader: Option<std::sync::mpsc::Sender<()>>,
    /// So many pictures are read, of so many.
    read: (usize, usize),
    /// The files of `items` that are gone, as last looked at (`look_for_files`).
    gone: std::rc::Rc<std::collections::HashSet<String>>,
    /// Those that left the history with their file, each as the file was and before which one it stood. It comes back
    /// when the file does, out of the system's bin.
    binned: Vec<(crate::thumbs::Stamp, bool, Option<u64>, Item)>,
    looked: setup::Looked,
    /// `watch_shown` goes on.
    watches_shown: bool,
    pub(crate) thumbs: Thumbs,
    /// Keys go here while no text box has them.
    focus: FocusHandle,
    page: Page,
    /// The pages (with the part of Settings and the stats filter) seen before, for going back and forward.
    nav: crate::nav::Nav<places::Place>,
    toasts: Vec<Toast>,
    /// What went wrong with nobody told yet, and the last thing told as a Windows notification.
    failure: Vec<String>,
    /// It was said in the window, but a game was in front of that.
    failure_covered: bool,
    /// Something wants the window in front, and a fullscreen program is there.
    front_later: bool,
    /// The question about an update came during a capture: it is asked after it.
    update_later: bool,
    /// The window comes back once the capture is over: an update that it was closed for ended.
    back_later: bool,
    failure_told: Option<(String, Instant)>,
    /// Drawn again shortly: a toast goes, the recording's time runs.
    ticking: bool,
    /// Made for the tray: its first frame, which nobody sees, stays empty and takes no memory.
    unseen: bool,
    /// The glass behind the window, whether it is there now, and why there can be none.
    glass: Option<crate::glass::Live>,
    on_glass: bool,
    /// Whether the desktop was asked to leave the title bar to Sharecrab, for its glass.
    own_bar: bool,
    no_glass: Option<&'static str>,
    /// What hardware is here, as last looked, and whether that goes on (`watch_hardware`).
    here: crate::hardware::Here,
    watching: bool,
    /// Draws the small pictures of the glasses while they are shown.
    glass_samples: pages::GlassSamples,
    recording: bool,
    hotkey_problems: Vec<String>,
    takeover: Option<Takeover>,
    /// The first one is shown.
    ocr: VecDeque<OcrView>,
    clip: Option<ClipView>,
    after_view: VecDeque<AfterView>,
    /// The captures that wait in after-capture windows of their own.
    reviews: Vec<(Arc<image::RgbaImage>, crate::editor::Pending)>,
    /// The first one is shown.
    after_upload: VecDeque<AfterUploadView>,
    /// A newer release (and whether its window was put away).
    update: Option<crate::updates::Release>,
    /// "Install now" was chosen, and waits for work that isn't finished.
    install_waits: bool,
    viewer_checked: bool,
    viewer_restore: Option<String>,
    update_hidden: bool,
    /// What the last update check said (About page).
    update_note: Option<String>,
    /// A downloaded version waiting for Install now.
    update_ready: Option<String>,
    /// The update that installs by itself waits until the viewer of this program is closed.
    waits_for_viewer: bool,
    /// When that was looked at.
    viewer_looked: Option<std::time::Instant>,
    /// Open videos are being closed for the update.
    closing_videos: bool,
    update_checking: bool,
    update_downloading: bool,
    /// GitHub is being asked if the waiting update is still offered.
    update_asked: bool,
    /// When the logo on About was clicked: it plays one turn of the loading animation.
    /// Then when its turn ended: it fades back to the still logo.
    about_spin: Option<std::time::Instant>,
    /// The update window shown on its own (Sharecrab was in the tray), not inside the app's window.
    update_window: Option<AnyWindowHandle>,
    /// Leaving the editor with unsaved edits: where to, while the question is open.
    leaving: Option<Leave>,
    /// Pictures that wait until the editor is done with the one it has.
    next_editors: VecDeque<crate::editor::Editor>,
    /// The version Sharecrab updated itself to, said once its window is open.
    installed_note: Option<String>,
    /// On the way out (`quit`).
    quitting: bool,
    /// All is saved and finished.
    ended: bool,
    /// "Move your old pictures too?": from, to, and what was found.
    move_asked: Option<(Vec<PathBuf>, PathBuf, movefiles::Found)>,
    /// Earlier screenshots folders whose pictures weren't asked about yet.
    move_from: Vec<PathBuf>,
    moving: Option<Moving>,
    /// Told to end by Windows or the setup: no time for questions.
    forced: bool,
    /// The faults that the person hasn't seen yet.
    faults: dialogs::Faults,
    /// What a folder couldn't take, and what waits here for room (see `not_saved`).
    waiting: Option<Waiting>,
    /// Looking every few seconds if there's room for it.
    looking_for_room: bool,
    /// The full folder that was told about while other folders took the captures: once is enough.
    full_told: Option<PathBuf>,
    /// The part of Settings shown (General and capture parts; others are pages of their own).
    settings_part: usize,
    /// The custom theme being made, shown only in its preview until it is saved.
    theme_draft: Option<pages::ThemeDraft>,
    settings_search: String,
    /// What the settings say of themselves, while they're searched.
    settings_found: Vec<setsearch::Entry>,
    before_view: VecDeque<BeforeView>,
    /// What's being asked about deleting.
    deleting: Option<(Gone, Vec<Item>)>,
    /// What Ctrl+Z takes back.
    undo: Option<home::Undo>,
    /// Ends with the last change to the text file (`change_text`).
    text_changes: Option<std::sync::mpsc::Receiver<()>>,
    /// The items whose uploads are being deleted now.
    deleting_online: Vec<u64>,
    editor: Option<Entity<crate::editor::Editor>>,
    /// The editor's own window.
    editor_window: Option<AnyWindowHandle>,
    /// Edited pictures that are being saved.
    saving_edits: Vec<editing::Saving>,
    /// That brought more work on the way out.
    more_to_do: bool,
    /// Pictures on their way to a window.
    opening: usize,
    pins: Vec<AnyWindowHandle>,
    qr: Option<QrView>,
    /// Links whose code is shown after that.
    qr_next: VecDeque<(String, tasks::ByItself)>,
    text_upload: Option<String>,
    /// The "Upload from a link" box, while open.
    link_upload: Option<String>,
    auto_capture: bool,
    import: Option<ImportPrompt>,
    report: Option<dialogs::Report>,
    picks: home::Picks,
    seen: home::Seen,
    filter: String,
    shot: Option<PathBuf>,
    hwnd: isize,
    /// The settings' last and fixed region as last saved (the helper thread can change them).
    saved_regions: (Option<[i32; 4]>, Option<[i32; 4]>),
    /// The settings changed while the person still drags: written a moment later (`keeping`).
    unwritten: Option<gpui::Task<()>>,
    upload_test: Option<pages::Tested>,
    /// The ShareX comparison: running or finished.
    #[cfg(windows)]
    compare: Option<Arc<crate::locks::Mutex<CompareRun>>>,
    #[cfg(windows)]
    compare_start_sharex: bool,
    /// Let the comparison show the test picture on screen for the programs' own screenshots.
    #[cfg(windows)]
    compare_on_screen: bool,
    pub stats_page: crate::stats::StatsPage,
    pub tool_page: crate::toolpage::ToolPage,
}

#[derive(Default)]
#[cfg(windows)]
struct CompareRun {
    running: bool,
    progress: String,
    report: Option<crate::compare::Report>,
}

/// How the main window opens.
pub enum Opens {
    Centered,
    /// For the tray: made, not shown.
    Hidden,
    /// Where it was before an update (x, y, width, height, maximised), and its page.
    At(Vec<f32>, Option<String>),
    /// Behind the shutter of the setup that installed or updated it, with the page from before an update.
    Under(crate::sys::under::Under, Option<String>),
}

/// Do this once nothing of the app is in use: a window moved or sized from here tells the app,
/// which can't hear it while it's busy.
fn outside(cx: &Cx, act: impl FnOnce() + 'static) {
    cx.foreground_executor().spawn(async move { act() }).detach();
}

/// Ask something that waits for the person (a file dialog) off the window's thread, then go on
/// with the answer. Never open one straight from a click: the window would be drawn while it's
/// still busy with that click.
pub fn ask<T: 'static, R: Send + 'static>(cx: &mut Context<T>, question: impl FnOnce() -> Option<R> + Send + 'static, then: impl FnOnce(&mut T, R, &mut Context<T>) + 'static) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // One at a time: the window stays usable behind it.
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    struct Closes;
    impl std::ops::Drop for Closes {
        fn drop(&mut self) {
            OPEN.store(false, Ordering::SeqCst);
        }
    }
    let closes = Closes;
    let question = move || {
        let _closes = closes;
        question()
    };
    in_background(cx, question, then);
}

/// Do something long off the window's thread, then go on with what came of it.
pub fn in_background<T: 'static, R: Send + 'static>(cx: &mut Context<T>, question: impl FnOnce() -> Option<R> + Send + 'static, then: impl FnOnce(&mut T, R, &mut Context<T>) + 'static) {
    in_background_as(cx, Code::Background, question, |t, r, cx| {
        if let Some(r) = r.flatten() {
            then(t, r, cx);
        }
    });
}

/// The same with a code. `then` comes in any case: None when the job broke off, which the person knows by then.
pub fn in_background_as<T: 'static, R: Send + 'static>(cx: &mut Context<T>, code: Code, job: impl FnOnce() -> R + Send + 'static, then: impl FnOnce(&mut T, Option<R>, &mut Context<T>) + 'static) {
    let answer = faults::background(cx.background_executor(), code, job);
    cx.spawn(async move |this, cx| {
        let r = answer.await;
        let _ = this.update(cx, |t, cx| {
            then(t, r, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Copy this picture off the window's thread and in its turn, then say so.
fn copy_a_picture(cx: &mut Context<App>, says: &'static str, picture: impl FnOnce() -> Result<image::RgbaImage, String> + Send + 'static) {
    let copied = tasks::copy_in_turn(picture);
    let done = move || {
        // (None: it broke off, which was told.)
        let copied = copied()?;
        faults::attempt(Code::CopyPicture, || copied)
    };
    in_background(cx, done, move |app, copied, _| {
        if copied {
            app.toast(says, false);
        }
    });
}

/// Open the main window and keep it fed with events.
pub fn start(cx: &mut Cx, shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>, opens: Opens) {
    set_theme(shared.settings().dark_theme);
    set_gradients(shared.settings().gradients);
    set_colour_blind(shared.settings().colour_blind);
    let size = std::env::var("SHARECRAB_PREVIEW_SIZE")
        .ok()
        .filter(|_| shot.is_some())
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
        .unwrap_or(ROOM);
    open(cx, size, shared, rx, shot, opens);
}

/// `own_bar`: Sharecrab draws its title bar, for which there is room in this size.
fn main_window((w, h): (f32, f32), own_bar: bool, cx: &mut Cx) -> WindowOptions {
    let least = titlebar::with_bar(LEAST, own_bar);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window::middle(gpui::size(px(w), px(h)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(crate::APP_NAME.into()), appears_transparent: own_bar, ..Default::default() }),
        // Made hidden, then put in its place.
        focus: false,
        show: false,
        window_min_size: Some(gpui::size(px(least.0), px(least.1))),
        ..Default::default()
    }
}

/// The one window stays, hidden or shown.
#[cfg(windows)]
fn open(cx: &mut Cx, size: (f32, f32), shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>, opens: Opens) {
    let unseen = matches!(opens, Opens::Hidden);
    let aside = shot.is_some() && !unseen;
    // (Pictures of the app show what is inside the system's own bar.)
    let own_bar = shot.is_none();
    let size = titlebar::with_bar(size, own_bar);
    let options = main_window(size, own_bar, cx);
    let made = cx.open_window(options, move |window, cx| {
        crate::trace("window and graphics ready");
        cx.new(|cx| {
            let mut app = App { unseen, ..App::new(hwnd_of(window), cx, shared, rx, shot) };
            app.hook(window, cx);
            app
        })
    });
    cx.spawn(async move |cx| match made.await {
        Ok(window) => drop(window.update(cx, |app, window, cx| app.placed(size, aside, opens, window, cx))),
        Err(e) => {
            crate::applog::line(&format!("Error: the window couldn't be opened: {e}"));
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// The app is there without a window: each time it's shown it gets a new one.
#[cfg(not(windows))]
fn open(cx: &mut Cx, size: (f32, f32), shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>, opens: Opens) {
    // Sharecrab goes on without a window.
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    match &opens {
        Opens::At(p, _) => window::open_at(p),
        Opens::Under(under, _) => window::open_under(*under),
        _ => {}
    }
    let settings = shared.clone();
    let app = cx.new(|cx| App::new(window::MAIN, cx, shared, rx, shot));
    let kept = app.clone();
    let opened = move |window: &mut Window, cx: &mut Cx| {
        kept.update(cx, |app, cx| app.hook(window, cx));
        kept.clone()
    };
    let own_bar = move || window::own_bar(&settings.settings());
    window::keep_main(move |cx| main_window(titlebar::with_bar(size, own_bar()), own_bar(), cx), opened);
    if let Opens::At(_, Some(page)) | Opens::Under(_, Some(page)) = &opens {
        app.update(cx, |app, _| app.open_named(page));
    }
    let hidden = matches!(opens, Opens::Hidden);
    app.update(cx, |app, cx| app.begin(!hidden, cx));
    if std::env::args_os().any(|a| a == "--after-update") {
        // The update waits for this, and then that the window's loop has run for a second.
        cx.spawn(async move |cx| {
            if hidden {
                window::try_one(cx).await;
            }
            while !hidden && !visible(window::MAIN) {
                cx.background_executor().timer(Duration::from_millis(20)).await;
            }
            crate::updates::only_setup(crate::updates::UP);
            cx.background_executor().timer(LOOP_PROVEN).await;
            crate::updates::only_setup(crate::updates::ANSWERS);
        })
        .detach();
    }
    if hidden {
        window::ask_the_desktop();
    } else {
        raise_window(window::MAIN);
    }
}

/// What an upload's message says, and whether something went wrong: only what was done.
fn uploaded_text(url: &str, copied: Option<bool>) -> (String, bool) {
    match copied {
        Some(true) => (format!("Uploaded — link copied: {url}"), false),
        Some(false) => (format!("Uploaded, but the link couldn't be copied: {url}"), true),
        None => (format!("Uploaded: {url}"), false),
    }
}

#[test]
fn an_upload_says_only_what_was_done() {
    assert_eq!(uploaded_text("u", None), ("Uploaded: u".into(), false));
    assert_eq!(uploaded_text("u", Some(true)), ("Uploaded — link copied: u".into(), false));
    assert_eq!(uploaded_text("u", Some(false)), ("Uploaded, but the link couldn't be copied: u".into(), true));
}

impl App {
    // ------------------------------------------------------------- what controls do

    /// What a button does to the app: `btn("Copy").click(App::on(cx, |app, window, cx| ...))`.
    pub fn on(cx: &Context<Self>, f: impl Fn(&mut App, &mut Window, &mut Context<App>) + 'static) -> impl Fn(&mut Window, &mut Cx) + 'static {
        let this = cx.weak_entity();
        move |window, cx| {
            let _ = this.update(cx, |app, cx| {
                f(app, window, cx);
                cx.notify();
            });
        }
    }

    /// The same for a control that gives a value (a switch, text box, slider, dropdown).
    pub fn with<T: 'static>(cx: &Context<Self>, f: impl Fn(&mut App, T, &mut Window, &mut Context<App>) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
        let this = cx.weak_entity();
        move |v, window, cx| {
            let _ = this.update(cx, |app, cx| {
                f(app, v, window, cx);
                cx.notify();
            });
        }
    }

    /// A control that changes a setting: `switch("tray", s.close_to_tray, App::put(cx, |s, v| s.close_to_tray = v))`.
    pub fn put<T: 'static>(cx: &Context<Self>, f: impl Fn(&mut Settings, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
        // Its own copy, as `edit` takes what it does only once.
        let f = std::rc::Rc::new(f);
        Self::with(cx, move |app, v, _, cx| app.edit(cx, |s| f(s, v)))
    }

    /// Change the settings: kept, saved, and whatever they change is done. The only way they change.
    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        let before = self.shared.settings();
        let mut s = before.clone();
        f(&mut s);
        s.keep_uploader(&before.uploader);
        if s == before {
            return;
        }
        if let Ok(mut g) = self.shared.settings.lock() {
            // Keep what other threads may have just changed (`Shared::change` and the captures), such as replay, which
            // goes off by itself when the desktop's sharing is ended.
            macro_rules! keep {
                ($($name:ident)*) => { $(if s.$name == before.$name { s.$name = g.$name.clone(); })* };
            }
            keep!(last_region custom_region replay hotkeys toolbar_actions toolbar_open toolbar_place editor_format update_failed admin_keys admin_keys_asked);
            *g = s.clone();
        }
        if (s.dark_theme, &s.colour_theme, &s.custom_theme, s.gradients, s.colour_blind, &s.glass_tone) != (before.dark_theme, &before.colour_theme, &before.custom_theme, before.gradients, before.colour_blind, &before.glass_tone) {
            self.themed(&s, cx);
        }
        self.keep_settings(cx);
        if s.search_pictures != before.search_pictures && self.shot.is_none() {
            if let Err(e) = self.index.switch(s.search_pictures) {
                self.toast(text_trouble(s.search_pictures, &e), true);
            }
            self.search.let_go();
            self.read = (0, 0);
            self.wake_reader();
        }
        if s.hotkeys != before.hotkeys || s.admin_keys != before.admin_keys {
            crate::native::reload_hotkeys();
        }
        let replay = |s: &Settings| (s.replay, s.replay_all_screens, s.replay_mic, s.replay_seconds);
        if replay(&s) != replay(&before) {
            crate::native::renew_replay();
        }
        if s.auto_capture_secs != before.auto_capture_secs {
            crate::native::renew_auto_capture(&self.shared);
        }
        if s.disable_logging != before.disable_logging {
            crate::applog::set_enabled(!s.disable_logging);
        }
        cx.notify();
    }

    /// The main window's glass, made and let go as the settings say. The look, and the colours to draw
    /// the window in, while the glass is there; none: it is solid. (Pictures of the app are too.)
    fn glass_behind(&mut self, s: &Settings, window: &mut Window) -> Option<crate::glass::Dress> {
        use crate::glass;
        let dress = (s.glass && self.no_glass.is_none() && self.shot.is_none()).then(|| glass::dress(&glass::in_use(s).drawn(), &palette(glass::dark(s), theme()), window.scale_factor()));
        self.glass.take_if(|g| !g.is_of(window));
        match (&mut self.glass, &dress) {
            // (With lenses, the glass is told when the rows lie in their places: `render`.)
            (Some(live), Some(d)) => {
                if d.lens.is_none() || !self.on_glass {
                    live.look(d.look.clone());
                }
            }
            (None, Some(d)) => {
                let wake = self.shared.wake.clone();
                self.glass = glass::Live::new(window, d.look.clone(), move || wake.wake());
            }
            (_, None) => {
                // (Its layer goes only after the window was drawn solid.)
                if let Some(old) = self.glass.take() {
                    window.on_next_frame(move |_, _| drop(old));
                }
            }
        }
        // Asked for before the glass is there, so the bar changes only once.
        if dress.is_some() != self.own_bar {
            self.own_bar = dress.is_some();
            window::own_title_bar(window, self.own_bar);
        }
        let on = self.glass.as_ref().is_some_and(|g| g.state() == glass::State::Shown);
        if on != self.on_glass {
            self.on_glass = on;
            glass::open(window, on);
            style_title_bar(self.hwnd, self.window_dark());
            // Text is drawn the other way from the next frame.
            window.request_animation_frame();
        }
        dress.filter(|_| on)
    }

    /// How much of the window's width lies beside the page: the menu, and the glass around the sheet.
    fn beside_page(&self, window: &Window) -> f32 {
        menu_width(window) + if self.on_glass { SPACE_M + 2.0 } else { 0.0 }
    }

    /// Whether the main window is dark: its glass can be other than Sharecrab.
    fn window_dark(&self) -> bool {
        let s = self.shared.settings();
        if self.on_glass { crate::glass::dark(&s) } else { s.dark_theme }
    }

    /// Every window in this theme.
    fn themed(&mut self, s: &Settings, cx: &mut Context<Self>) {
        let dark = s.dark_theme;
        let (main, main_dark) = (self.hwnd, self.window_dark());
        set_colours(&s.colour_theme, &s.custom_theme);
        set_gradients(s.gradients);
        set_colour_blind(s.colour_blind);
        set_theme(dark);
        crate::native::renew_tray();
        cx.defer(move |cx| {
            for w in cx.windows() {
                // (The viewer is always dark.)
                let dark = dark || w.downcast::<crate::viewer::Viewer>().is_some();
                let _ = w.update(cx, |_, window, _| style_title_bar(hwnd_of(window), if hwnd_of(window) == main { main_dark } else { dark }));
            }
            cx.refresh_windows();
        });
    }

    /// A change to the stats filter: a step of its own to go back from (two clicks on the
    /// calendar are one).
    pub fn refilter(&mut self, f: impl FnOnce(&mut crate::stats_filter::Filter)) {
        let before = self.place();
        f(&mut self.stats_page.filter);
        if !self.stats_page.filter.same(&before.filter) && !before.filter.half_done() {
            self.nav.leave(before);
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast::new(text, error));
        // (Those of uploads go by themselves.)
        let mut others = (0..self.toasts.len()).filter(|i| self.toasts[*i].way.is_none());
        if let (Some(oldest), 4..) = (others.next(), others.count()) {
            self.toasts.remove(oldest);
        }
    }

    /// Messages that were there long enough go, and the windows are drawn again shortly for what still changes.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.toasts.retain(|t| !t.is_over());
        if (!self.toasts.is_empty() || self.moving.is_some()) && !self.ticking {
            self.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let _ = this.update(cx, |app, cx| {
                    app.ticking = false;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Text to the clipboard, and `said` once it's really there.
    fn copy(&mut self, text: &str, said: impl Into<String>) -> bool {
        let copied = tasks::copy_text(text);
        self.toast(if copied { said.into() } else { "Couldn't copy to the clipboard.".into() }, !copied);
        copied
    }

    fn run(&mut self, a: Action) {
        if crate::native::running() {
            crate::native::run(a, true);
        } else {
            self.toast("Capturing isn't available in this mode.", true);
        }
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.unseen) {
            return div().into_any_element();
        }
        begin_view(window);
        self.thumbs.begin();
        self.watch_shown(cx);
        self.check_viewer(window, cx);
        self.look_for_installed();
        self.write_let_go(cx);
        let s = self.shared.settings();
        let glass = self.glass_behind(&s, window);
        let panes = glass.as_ref().and_then(|g| crate::glass::panes(&g.look, 0.0));
        let round = glass.as_ref().map(|g| g.round);
        let lenses = glass.as_ref().and_then(|g| Some((g.look.clone(), g.lens?)));
        crate::glass::lens::begin(lenses.is_some());
        let this = cx.entity();
        let lenses = lenses.map(|(look, lens)| {
            let lay = move |_, (), window: &mut Window, cx: &mut Cx| {
                let look = crate::glass::lens::laid(look, lens, window.scale_factor());
                this.update(cx, |app, _| {
                    if let Some(glass) = &mut app.glass {
                        glass.look(look);
                    }
                });
            };
            gpui::canvas(|_, _, _| {}, lay).absolute().size_0()
        });
        let lent = glass.map(|g| lend(g.palette, s.dark_theme));
        let glass = lent.is_some();
        let p = pal();
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        self.tick(cx);
        let samples = s.glass && self.no_glass.is_none() && self.page == Page::AppSettings && SETTINGS.get(self.settings_index()).is_some_and(|c| c.show == Part::General(1));
        self.glass_samples.tidy(samples, cx);
        self.watch_hardware(cx);
        let menu = self.menu(&s, window, cx);
        let central = self.central(&s, window, cx);
        let dialogs = self.dialogs(&s, window, cx);
        let toasts = self.toasts_view(window, cx);
        // As laid out (in pixels), for the values check (mechanics).
        let measure = gpui::canvas(|b, window, _| MENU_SHOWN_PX.store((f32::from(b.size.width) * window.scale_factor()).round() as u32, std::sync::atomic::Ordering::Relaxed), |_, _, _, _| {});
        let page = sheet()
            .when(glass, |d| d.bg(Color32::TRANSPARENT))
            .id("app")
            .relative()
            .flex()
            .when(!glass, |d| d.border_t_1().border_color(p.sep))
            .track_focus(&self.focus)
            .capture_key_down(|e, w, cx| {
                if walk(e, w, cx) {
                    cx.stop_propagation();
                }
            })
            .capture_any_mouse_down(|_, _, _| mouse_used())
            .on_key_down(cx.listener(|app, e, window, cx| app.key(e, window, cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|app, _, _, cx| app.turn(false, cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), cx.listener(|app, _, _, cx| app.turn(true, cx)))
            .on_drop(cx.listener(|app, files: &ExternalPaths, _, cx| {
                // A picture dragged from the gallery and let go over Sharecrab itself: nothing happens.
                if crate::dragout::take_own_drop() {
                    return;
                }
                if app.page == Page::Tools {
                    // On the tools page, dropped files are what the tool works on.
                    if let Some(says) = app.tool_page.add_files(files.paths().to_vec()) {
                        app.toast(says, true);
                    }
                } else {
                    app.upload_paths(files.paths());
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(menu_width(window)))
                    .h_full()
                    .child(
                        div()
                            .size_full()
                            // (On glass, its first row is level with the page's, below the sheet's line.)
                            .map(|d| if glass { d.pl(px(SPACE_M)).pr(px(SPACE_M)).pt(px(SPACE_S + 1.0)).pb(px(SPACE_M)) } else { d.bg(p.bg).border_r_1().border_color(p.edge).pl(px(SPACE_S)).pr(px(1.0)).py(px(SPACE_M)) })
                            .child(menu),
                    )
                    .child(measure.absolute().inset_0()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .bg(p.panel)
                    // On glass, the page is a sheet with the glass around it.
                    .when_some(round, |d, round| d.mr(px(SPACE_M)).mb(px(SPACE_M)).rounded(px(round)).border_1().border_color(p.edge))
                    .pl(px(SPACE_M))
                    .pr(px(SPACE_XS))
                    .pt(px(SPACE_M))
                    .pb(px(SPACE_XS))
                    .child(central),
            )
            .children(lenses)
            .children(dialogs)
            .child(toasts)
            .children(lent);
        let bar = titlebar::Bar::Main { on_glass: glass };
        let all = if self.shot.is_none() { window::framed(crate::APP_NAME, bar, page, window) } else { page.into_any_element() };
        let all = match panes {
            Some(panes) => div().relative().size_full().child(panes).child(all).into_any_element(),
            None => all,
        };
        #[cfg(target_os = "linux")]
        let all = crate::sys::shutter::over(all, window);
        all
    }
}

/// The About page says "GPL-3.0": the licence in Cargo.toml must stay version 3 only.
#[cfg(test)]
#[test]
fn about_names_the_licence() {
    assert_eq!(env!("CARGO_PKG_LICENSE"), "GPL-3.0-only");
}

/// A link without "https://" and cut to a readable length.
fn short_link(url: &str) -> String {
    let s = url.trim_start_matches("https://").trim_start_matches("http://");
    if s.chars().count() > 34 {
        format!("{}…", s.chars().take(33).collect::<String>())
    } else {
        s.to_string()
    }
}

/// A made-up new version, for the pictures of the update question.
fn sample_update() -> crate::updates::Release {
    let notes = "## What's new\n\n**Gallery**\n\n- Right-click a picture and choose **Edit** to open it in the image editor, with everything that was in the viewer.\n- Short one.\n  - Under it, with `code`.\n1. First.\n\n## Changes since v0.1.4\n\n- Sharecrab v0.1.5 ([0123abc](https://example.invalid/commit))\n\nEverything I changed: https://example.invalid/compare/v0.1.4...v0.1.5\n\nSHA256: 69F8F7F8FEFADA2BF4BEA15B3D92FADBCB8DE84A5D1DBC839FF9007E86B195B1";
    crate::updates::Release { version: "0.1.5".into(), page: String::new(), setup: Some("https://example.invalid/Sharecrab-Setup.exe".into()), checksum: None, notes: notes.into(), prerelease: false, published: String::new() }
}

mod aftercapture;
/// The GPUI window runs its own event loop. Only a bounded preview goes over
/// the anonymous pipe. The host retains the original and executes the steps.
pub(crate) mod capture_review;
mod gallerypick;
mod parts;

pub use gallerypick::Picking;
use parts::{bar_button, page_bar, panel, under_bar, with_length};
pub(crate) use parts::{action_row, file_line, preview};

mod settings_list;
mod places;
mod setup;
mod lifecycle;
mod keeping;
mod events;
#[cfg(windows)]
mod preview_input;
mod cards;
mod connected;
mod own_windows;
mod editing;
mod state;
mod takeover;
mod updating;
mod waiting;
#[cfg(all(test, target_os = "linux"))]
mod ways_out;

use settings_list::*;
use places::*;
#[cfg(windows)]
use preview_input::*;
pub(crate) use cards::*;
use own_windows::*;
use editing::*;
use state::*;
use takeover::*;
use updating::*;

mod home;
mod pages;
mod dialogs;
