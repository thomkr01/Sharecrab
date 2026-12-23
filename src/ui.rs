//! The main window: menu on the left, recent captures on the right, settings windows.

use crate::history::{self, Item, Kind};
use crate::textindex::Index;
use crate::textsearch::Search;
pub use crate::icons::Palette;
use crate::icons::{geo::*, *};
use crate::movefiles::{self, Repaired};
use crate::setsearch::{self, Hit};
use crate::settings::{self, Action, Settings};
use crate::tasks::{self, Event, Shared};
use crate::thumbs::Thumbs;
use gpui::{
    div, prelude::*, px, AnyElement, AnyWindowHandle, App as Cx, Bounds, Context, Div, ElementId, Entity, ExternalPaths, FocusHandle, MouseButton, NavigationDirection, SharedString, Stateful, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a part of Settings shows: a group of the general settings, of the capture settings,
/// or a page of its own.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    General(usize),
    Task(usize),
    Page(Page),
}

/// A part of Settings in its list: icon, name, words the search finds it
/// by, and what it shows.
struct SettingsPart {
    icon: &'static str,
    name: &'static str,
    words: &'static str,
    show: Part,
    /// Another part shown under it, with its own heading.
    also: Option<(Part, &'static str)>,
    /// A line above it in the list.
    gap: bool,
}

const SETTINGS: [SettingsPart; 14] = [
    // The former "... settings" pages first.
    SettingsPart { icon: "\u{E713}", name: "General", words: "tray close start windows notification corner picture toast", show: Part::General(0), also: None, gap: false },
    SettingsPart { icon: "\u{E765}", name: "Hotkeys", words: "keys shortcuts keyboard print screen", show: Part::Page(Page::Hotkeys), also: None, gap: false },
    SettingsPart { icon: "\u{E909}", name: "Destinations", words: "upload imgur catbox litterbox share link", show: Part::Page(Page::Destinations), also: None, gap: false },
    SettingsPart { icon: "\u{E753}", name: "Custom uploader", words: "sxcu custom upload server", show: Part::Page(Page::CustomUploader), also: None, gap: false },
    // Then the rest.
    SettingsPart { icon: "\u{E790}", name: "Appearance", words: "theme dark light look colour custom file opacity transparent glass gallery", show: Part::General(1), also: None, gap: true },
    SettingsPart { icon: "\u{E722}", name: "Capture", words: "pointer cursor mouse delay fullscreen game window see-through shadow fixed region scrolling auto", show: Part::Task(0), also: None, gap: false },
    SettingsPart { icon: "\u{E70F}", name: "After capture", words: "beautify effect actions programs steps", show: Part::Task(1), also: None, gap: false },
    SettingsPart { icon: "\u{E91B}", name: "Image", words: "png jpeg jpg webp quality format smaller", show: Part::Task(2), also: None, gap: false },
    SettingsPart { icon: "\u{E8B7}", name: "Files and folders", words: "screenshots folder subfolder save where file names name pattern random date structure", show: Part::General(2), also: Some((Part::Task(3), "File names")), gap: false },
    SettingsPart { icon: "\u{E714}", name: "Screen recording", words: "video gif mp4 bitrate fps frame webcam sound volume microphone audio ffmpeg converter hdr exact copy replay", show: Part::Task(6), also: None, gap: false },
    SettingsPart { icon: "\u{E8D2}", name: "Text reading", words: "ocr text language read copy search pictures ai analysis openai ollama openrouter analyse key model", show: Part::Task(5), also: Some((Part::Task(4), "AI analysis")), gap: false },
    SettingsPart { icon: "\u{E90F}", name: "Actions toolbar", words: "toolbar buttons bar", show: Part::General(4), also: None, gap: false },
    SettingsPart { icon: "\u{E81C}", name: "Log and backups", words: "log backup export import restore sharex bring transfer", show: Part::General(5), also: Some((Part::General(6), "ShareX")), gap: false },
    SettingsPart { icon: "\u{E946}", name: "About", words: "version updates update github test versions download install notify notification licence star report releases what's new", show: Part::Page(Page::About), also: None, gap: false },
];

/// The name over what Settings shows.
fn settings_title(name: &'static str) -> Div {
    text(name).text_size(px(22.0)).line_height(px(28.0)).mb(px(10.0))
}

/// This page is shown inside Settings.
fn in_settings(p: Page) -> bool {
    matches!(p, Page::AppSettings | Page::TaskSettings) || SETTINGS.iter().any(|c| c.show == Part::Page(p))
}

pub const MENU_WIDTH: f32 = 205.0;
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

/// Where to go once the editor's unsaved edits are answered for.
enum Leave {
    Close,
    /// The first of `next_editors`.
    Next,
    /// Out of Sharecrab.
    Quit,
    /// To the new version.
    Install,
}

/// Which place the main area shows. Home is the picture grid; every menu item with its own
/// page replaces it (the menu's first row leads back home), instead of opening a window on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Home,
    AppSettings,
    TaskSettings,
    Hotkeys,
    Destinations,
    CustomUploader,
    History,
    Stats,
    About,
    Editor,
    Compare,
    Tools,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Home => "Gallery",
            Page::AppSettings => "Settings",
            Page::TaskSettings => "Task settings",
            Page::Hotkeys => "Hotkey settings",
            Page::Destinations => "Destination settings",
            Page::CustomUploader => "Custom uploader settings",
            Page::History => "History",
            Page::Stats => "Stats",
            Page::About => "About",
            Page::Editor => "Image editor",
            Page::Compare => "Compare with ShareX",
            Page::Tools => "Image and file tools",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Home => "\u{EB9F}",
            Page::AppSettings => "\u{E713}",
            Page::TaskSettings => "\u{E8FD}",
            Page::Hotkeys => "\u{E765}",
            Page::Destinations => "\u{E909}",
            Page::CustomUploader => "\u{E753}",
            Page::History => "\u{E81C}",
            Page::Stats => "\u{E9D2}",
            Page::About => "\u{E946}",
            Page::Editor => "\u{E70F}",
            Page::Compare => "\u{E9D9}",
            Page::Tools => "\u{EC7A}",
        }
    }
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

impl Toast {
    /// Errors stay longer.
    fn lasts(&self) -> Duration {
        Duration::from_secs(if self.error { 8 } else { 4 })
    }
}

/// The history, and how often it was changed or could have been.
#[derive(Default)]
struct Items(Vec<Item>, u64);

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
    rx: Receiver<Event>,
    items: Items,
    /// The text in the pictures, and the search in it.
    index: Index,
    search: Search,
    /// Tells the reader of pictures to look what's new. (None: nothing is read.)
    reader: Option<std::sync::mpsc::Sender<()>>,
    /// So many pictures are read, of so many.
    read: (usize, usize),
    /// The files of `items` that are gone, as last looked at (`look_for_files`).
    gone: std::collections::HashSet<String>,
    /// What `gone` was looked up for: how many items, and the newest.
    looked: (usize, Option<u64>),
    pub(crate) thumbs: Thumbs,
    /// Keys go here while no text box has them.
    focus: FocusHandle,
    page: Page,
    /// The pages (and stats filters) seen before, for going back and forward.
    nav: crate::nav::Nav<(Page, crate::stats_filter::Filter)>,
    toasts: Vec<Toast>,
    /// What went wrong with nobody told yet, and the last thing told as a Windows notification.
    failure: Option<String>,
    failure_told: Option<(String, Instant)>,
    /// Drawn again shortly: a toast goes, the recording's time runs.
    ticking: bool,
    /// Made for the tray: its first frame, which nobody sees, stays empty and takes no memory.
    unseen: bool,
    /// Whether glass lies behind the window, and why Windows shows none.
    glass: bool,
    no_glass: Option<&'static str>,
    recording: bool,
    hotkey_problems: Vec<String>,
    takeover: Option<Takeover>,
    ocr: Option<OcrView>,
    clip: Option<ClipView>,
    after_view: std::collections::VecDeque<AfterView>,
    /// The captures that wait in after-capture windows of their own.
    reviews: Vec<(Arc<image::RgbaImage>, crate::editor::Pending)>,
    after_upload: Option<AfterUploadView>,
    /// A newer release (and whether its window was put away).
    update: Option<crate::updates::Release>,
    viewer_checked: bool,
    viewer_restore: Option<String>,
    update_hidden: bool,
    /// What the last update check said (About page).
    update_note: Option<String>,
    /// A downloaded version waiting for Install now.
    update_ready: Option<String>,
    /// Open videos are being closed for the update.
    closing_videos: bool,
    update_checking: bool,
    update_downloading: bool,
    /// When the logo on About was clicked: it plays one turn of the loading animation.
    /// Then when its turn ended: it fades back to the still logo.
    about_spin: Option<std::time::Instant>,
    /// The update window shown on its own (Sharecrab was in the tray), not inside the app's window.
    update_window: Option<AnyWindowHandle>,
    /// Leaving the editor with unsaved edits: where to, while the question is open.
    leaving: Option<Leave>,
    /// Pictures that wait until the editor is done with the one it has.
    next_editors: std::collections::VecDeque<crate::editor::Editor>,
    /// The version Sharecrab updated itself to, said once its window is open.
    installed_note: Option<String>,
    /// On the way out (`quit`).
    quitting: bool,
    /// "Move your old pictures too?": from, to, and what was found.
    move_asked: Option<(Vec<PathBuf>, PathBuf, movefiles::Found)>,
    /// Earlier screenshots folders whose pictures weren't asked about yet.
    move_from: Vec<PathBuf>,
    moving: Option<Moving>,
    /// Told to end by Windows or the setup: no time for questions.
    forced: bool,
    /// What a folder couldn't take, and what waits here for room (see `not_saved`).
    waiting: Option<Waiting>,
    /// Looking every few seconds if there's room for it.
    looking_for_room: bool,
    /// The full folder that was told about while other folders took the captures: once is enough.
    full_told: Option<PathBuf>,
    /// The silent update's setup was started (once).
    update_started: bool,
    /// The part of Settings shown (General and capture parts; others are pages of their own).
    settings_part: usize,
    /// The custom theme being made, shown only in its preview until it is saved.
    theme_draft: Option<pages::ThemeDraft>,
    settings_search: String,
    /// What the settings say of themselves, while they're searched.
    settings_found: Vec<setsearch::Entry>,
    before_view: std::collections::VecDeque<BeforeView>,
    /// What's being asked about deleting.
    deleting: Option<(Gone, Item)>,
    /// The items whose uploads are being deleted now.
    deleting_online: Vec<u64>,
    editor: Option<Entity<crate::editor::Editor>>,
    /// The editor's own window.
    editor_window: Option<AnyWindowHandle>,
    /// Pictures on their way to a window.
    opening: usize,
    pins: Vec<AnyWindowHandle>,
    qr: Option<QrView>,
    text_upload: Option<String>,
    /// The "Upload from a link" box, while open.
    link_upload: Option<String>,
    auto_capture: bool,
    import: Option<ImportPrompt>,
    import_report: Option<(Vec<String>, Vec<String>)>,
    selected: Option<u64>,
    seen: home::Seen,
    filter: String,
    shot: Option<PathBuf>,
    hwnd: isize,
    /// The settings' last region as last saved (the helper thread can change it).
    saved_region: Option<[i32; 4]>,
    upload_test: Option<String>,
    /// The ShareX comparison: running or finished.
    compare: Option<Arc<std::sync::Mutex<CompareRun>>>,
    compare_start_sharex: bool,
    /// Let the comparison show the test picture on screen for the programs' own screenshots.
    compare_on_screen: bool,
    pub stats_page: crate::stats::StatsPage,
    pub tool_page: crate::toolpage::ToolPage,
}

#[derive(Default)]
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
    /// Where it was before an update: x, y, width, height, maximised.
    At(Vec<f32>),
}

/// What every window starts from: the theme's colours and the text's font and size.
pub fn sheet() -> Div {
    let p = pal();
    div().size_full().bg(p.panel).text_color(p.text).font_family(text_font()).text_size(px(BODY)).line_height(px(18.0)).cursor_default()
}

/// Do this once nothing of the app is in use: a window moved or sized from here tells the app,
/// which can't hear it while it's busy.
fn outside(cx: &Cx, act: impl FnOnce() + 'static) {
    cx.foreground_executor().spawn(async move { act() }).detach();
}

/// The window's own handle in Windows.
pub fn hwnd_of(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(w)) => w.hwnd.get(),
        _ => 0,
    }
}

pub(crate) fn visible(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd as _) } != 0
}

/// Off the screen and behind everything, never the window in use: for pictures of the app.
fn show_aside(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW};
    unsafe { SetWindowPos(hwnd as _, HWND_BOTTOM, -20000, -20000, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) };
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
    let question = move || {
        let r = question();
        OPEN.store(false, Ordering::SeqCst);
        r
    };
    in_background(cx, question, then);
}

/// "1 item", "2 items".
pub fn s_of(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Do something long off the window's thread, then go on with what came of it.
pub fn in_background<T: 'static, R: Send + 'static>(cx: &mut Context<T>, question: impl FnOnce() -> Option<R> + Send + 'static, then: impl FnOnce(&mut T, R, &mut Context<T>) + 'static) {
    let answer = cx.background_executor().spawn(async move { question() });
    cx.spawn(async move |this, cx| {
        if let Some(r) = answer.await {
            let _ = this.update(cx, |t, cx| {
                then(t, r, cx);
                cx.notify();
            });
        }
    })
    .detach();
}

/// Open the main window and keep it fed with events.
pub fn start(cx: &mut Cx, shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>, opens: Opens) {
    set_theme(shared.settings().dark_theme);
    set_gradients(shared.settings().gradients);
    set_colour_blind(shared.settings().colour_blind);
    let (w, h) = std::env::var("SHARECRAB_PREVIEW_SIZE")
        .ok()
        .filter(|_| shot.is_some())
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
        .unwrap_or((1180.0, 760.0));
    let aside = shot.is_some() && !matches!(opens, Opens::Hidden);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, gpui::size(px(w), px(h)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(crate::APP_NAME.into()), ..Default::default() }),
        // Made hidden, then put in its place.
        focus: false,
        show: false,
        window_min_size: Some(gpui::size(px(560.0), px(380.0))),
        ..Default::default()
    };
    let unseen = matches!(opens, Opens::Hidden);
    let made = cx.open_window(options, move |window, cx| {
        crate::trace("window and graphics ready");
        cx.new(|cx| App { unseen, ..App::new(window, cx, shared, rx, shot) })
    });
    cx.spawn(async move |cx| match made.await {
        Ok(window) => drop(window.update(cx, |app, window, cx| app.placed((w, h), aside, opens, window, cx))),
        Err(e) => {
            crate::applog::line(&format!("Error: the window couldn't be opened: {e}"));
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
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
    /// The main window is made: put it in its place and start.
    fn placed(&mut self, (w, h): (f32, f32), aside: bool, opens: Opens, window: &mut Window, cx: &mut Context<App>) {
        let hwnd = self.hwnd;
        if matches!(opens, Opens::Hidden) {
            crate::native::center_next_show();
            // (What it shows is drawn once it's opened.)
            cx.notify();
        }
        outside(cx, move || {
            unsafe { crate::native::center_window_sized(hwnd as _, (w, h)) };
            match opens {
                Opens::Hidden => {}
                _ if aside => show_aside(hwnd),
                Opens::Centered => raise_window(hwnd),
                Opens::At(p) => {
                    crate::native::put_back(hwnd, &p);
                    raise_window(hwnd);
                }
            }
        });
        self.begin(window, cx);
    }

    fn new(window: &mut Window, cx: &mut Context<App>, shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>) -> App {
        let hwnd = hwnd_of(window);
        let s = shared.settings();
        style_title_bar(hwnd, s.dark_theme);
        if shot.is_none() {
            // The tray helper is already running (started before the window).
            crate::native::set_main_window(hwnd);
            // Hotkeys in games: listen for key presses now that the window system is running.
            crate::native::listen_keys();
        }
        let mut items = history::load();
        crate::trace("history loaded");
        let mut imported = 0;
        if items.is_empty() && !history::path().exists() {
            items = history::import_previous();
            imported = items.len();
            if shot.is_none() {
                let mut oldest_first = items.clone();
                oldest_first.reverse();
                if let Some(dir) = history::path().parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                history::rewrite(&oldest_first);
            }
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.unix));
        let mut move_says = None;
        if shot.is_none() && movefiles::unfinished(&settings::data_dir()) {
            move_says = match crate::native::alone() {
                Err(other) => Some(format!("Your pictures aren't all moved. Close {other} and start Sharecrab again.")),
                Ok(_alone) => match movefiles::repair(&mut items, &settings::data_dir(), &s.screenshots_root()) {
                    Repaired::Nothing => None,
                    Repaired::Waits(why) => (!movefiles::was_told(&settings::data_dir())).then_some(why),
                    Repaired::Ready { from, to, says } => {
                        shared.send(Event::MoveOn(from, to));
                        says
                    }
                },
            };
        }
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| this.update(cx, |app, cx| app.closing(cx)).unwrap_or(true));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // What had the keyboard is gone: the window has it, so its keys keep working.
        cx.on_focus_lost(window, |_, window, cx| {
            cx.defer_in(window, |app, window, cx| {
                window.focus(&app.focus, cx);
                cx.notify();
            });
        })
        .detach();
        // Windows went dark or light, and GPUI with it: the glass keeps the theme's own look.
        cx.observe_window_appearance(window, |app, window, _| style_title_bar(hwnd_of(window), app.shared.settings().dark_theme)).detach();
        // Back from another program, which may have moved or deleted files.
        cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active() {
                app.look_for_files(cx);
                app.tidy_thumbs(cx);
            }
        })
        .detach();
        let mut app = App {
            gone: Default::default(),
            looked: (0, None),
            thumbs: Thumbs::new(shared.wake.clone()),
            saved_region: s.last_region,
            shared,
            rx,
            items: Items(items, 0),
            index: Index::new(),
            search: Search::default(),
            reader: None,
            read: (0, 0),
            focus,
            page: Page::Home,
            nav: Default::default(),
            toasts: Vec::new(),
            failure: None,
            failure_told: None,
            ticking: false,
            unseen: false,
            glass: false,
            no_glass: crate::glass::missing(),
            recording: false,
            hotkey_problems: Vec::new(),
            takeover: None,
            ocr: None,
            clip: None,
            after_view: Default::default(),
            reviews: Vec::new(),
            after_upload: None,
            update: None,
            viewer_checked: false,
            viewer_restore: None,
            update_hidden: false,
            update_note: None,
            update_ready: crate::updates::pending(),
            closing_videos: false,
            move_asked: None,
            move_from: Vec::new(),
            moving: None,
            update_checking: false,
            update_downloading: false,
            about_spin: None,
            update_window: None,
            leaving: None,
            next_editors: Default::default(),
            installed_note: None,
            quitting: false,
            forced: false,
            waiting: None,
            looking_for_room: false,
            full_told: None,
            update_started: false,
            settings_part: 0,
            theme_draft: pages::ThemeDraft::of_settings(&s),
            settings_search: String::new(),
            settings_found: Vec::new(),
            before_view: Default::default(),
            deleting: None,
            deleting_online: Vec::new(),
            editor: None,
            editor_window: None,
            opening: 0,
            pins: Vec::new(),
            qr: None,
            text_upload: None,
            link_upload: None,
            auto_capture: false,
            import: None,
            import_report: None,
            selected: None,
            seen: Default::default(),
            filter: String::new(),
            shot,
            hwnd,
            upload_test: None,
            compare: None,
            compare_start_sharex: false,
            compare_on_screen: false,
            stats_page: Default::default(),
            tool_page: Default::default(),
        };
        if let Some(says) = move_says {
            app.fail(says);
        }
        // First start next to ShareX: offer to bring its setup over.
        let preview_import = std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("import");
        if (app.shot.is_none() && !app.shared.settings().sharex_import_asked) || preview_import {
            if let Some(dir) = crate::sharex_import::find_local() {
                app.offer_import(crate::sharex_import::read_folder(&dir), true);
            }
        }
        // Preview of a settings window, for checking how it looks.
        match std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() {
            Ok("history") => app.page = Page::History,
            Ok("settings") => app.page = Page::AppSettings,
            Ok("tasks") => app.page = Page::TaskSettings,
            Ok("recording") => {
                app.page = Page::AppSettings;
                app.settings_part = SETTINGS.iter().position(|c| c.show == Part::Task(6)).unwrap_or(0);
            }
            // The Look page, dark or light and with the gradients on or off ("light-flat"), and with a new
            // custom theme being made ("dark-draft"), or one in use that has only a light look
            // ("dark-one"); not saved.
            Ok("look") => {
                app.page = Page::AppSettings;
                app.settings_part = SETTINGS.iter().position(|c| c.show == Part::General(1)).unwrap_or(0);
                let look = std::env::var("SHARECRAB_PREVIEW_LOOK").unwrap_or_default();
                app.edit(cx, |s| {
                    s.dark_theme = !look.starts_with("light");
                    s.gradients = !look.ends_with("flat");
                });
                if look.ends_with("draft") {
                    app.theme_draft = pages::ThemeDraft::new(with_theme(find_theme("neon"), |t| t.to_file("My theme")));
                }
                if look.ends_with("one") {
                    let mut file = with_theme(find_theme("coral"), |t| t.to_file("Beach"));
                    file["only"] = "light".into();
                    app.theme_draft = pages::ThemeDraft::new(file.clone());
                    app.edit(cx, |s| (s.colour_theme, s.custom_theme) = (CUSTOM.into(), Theme::as_saved(&file).to_string()));
                }
            }
            Ok("hotkeys") => app.page = Page::Hotkeys,
            Ok("stats") | Ok("stats-menus") => app.page = Page::Stats,
            // With two filters in use, to check how that looks.
            Ok("stats-filtered") | Ok("stats-back") | Ok("stats-back2") => {
                app.go(Page::Stats);
                let before = app.place();
                app.nav.leave(before);
                app.stats_page.filter.pick(crate::stats_filter::Pick::Program("firefox".into()));
                app.stats_page.filter.pick(crate::stats_filter::Pick::Days(crate::stats::days(2026, 11, 12), crate::stats::days(2026, 11, 24)));
            }
            Ok("compare") => app.page = Page::Compare,
            Ok("about") => app.page = Page::About,
            Ok("update-installed") => app.installed_note = Some(crate::updates::shown_version()),
            Ok("update-popup") => {
                app.update = Some(sample_update());
                app.update_hidden = false;
            }
            Ok("update-alone") => {
                app.update = Some(sample_update());
                // The tray check shows it once the window is hidden.
                app.update_hidden = true;
            }
            Ok("update-downloading") => {
                app.update = Some(sample_update());
                app.update_downloading = true;
                crate::updates::preview_progress(0.42);
                app.open_update_window(cx);
            }
            Ok("about-downloading") => {
                app.page = Page::About;
                crate::updates::preview_progress(0.7);
            }
            Ok("after-upload") => {
                let it = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).cloned();
                if let Some(item) = it {
                    app.after_upload = Some(AfterUploadView { item, url: "https://files.catbox.moe/example.png".into() });
                }
            }
            Ok("after-capture") => app.after_view.push_back(AfterView { img: crate::testimage::make(), pending: crate::editor::Pending { info: Default::default(), window: false, source: "Region".into(), steps: Some(tasks::Steps::from(&settings::Settings::default())) } }),
            Ok("not-saved") => {
                let folder = PathBuf::from(r"D:\Screenshots");
                let img = crate::testimage::make();
                app.waiting = Some(Waiting { full: true, says: tasks::is_full(&folder), folder, captures: vec![(img.clone(), as_it_is("Region")), (img, as_it_is("Region"))], size: 0, files: Vec::new(), open: true, shown: true, then: None });
            }
            Ok("clip-preview") => app.clip = Some(ClipView::new(tasks::ClipContent::Picture(crate::testimage::make()))),
            Ok("clip-text") => app.clip = Some(ClipView::new(tasks::ClipContent::Text("Hello from the clipboard.\nA second line, uploaded as a text file.".into()))),
            Ok("tools") => app.page = Page::Tools,
            Ok(p) if p.starts_with("tools-") => {
                app.page = Page::Tools;
                if let Some(t) = p[6..].parse::<usize>().ok().and_then(|i| crate::toolpage::Tool::ALL.get(i)) {
                    app.tool_page.tool = *t;
                }
                // With files chosen ("a;b"), the gallery up to pick from, or the button pressed.
                if let Ok(f) = std::env::var("SHARECRAB_PREVIEW_FILES") {
                    app.tool_page.set_files(f.split(';').map(PathBuf::from).collect());
                }
                match std::env::var("SHARECRAB_PREVIEW_LOOK").as_deref() {
                    Ok("pick") => app.tool_page.pick(),
                    Ok("run") => app.tool_page.run(app.shared.wake.clone()),
                    _ => {}
                }
            }
            Ok("dest-cloud") => {
                app.page = Page::Destinations;
                if let Ok(mut s) = app.shared.settings.lock() {
                    s.service = settings::Service::GoogleDrive;
                }
            }
            Ok("compare-sample") => {
                // How the results look, with numbers from an earlier run on this PC.
                app.page = Page::Compare;
                app.compare = Some(Arc::new(std::sync::Mutex::new(CompareRun { running: false, progress: String::new(), report: Some(crate::compare::Report::sample()) })));
            }
            Ok("editor") => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                }
            }
            // The editor with turned, selected drawings (and the colour panel open: "editor-colors").
            Ok(w @ ("editor-select" | "editor-colors")) => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                    if let Some(ed) = &app.editor {
                        ed.update(cx, |ed, _| ed.preview_drawing());
                    }
                    if w == "editor-colors" {
                        crate::colorpick::PREVIEW_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            // Leaving the editor with edits not saved: the question.
            Ok("editor-leave") => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                    if let Some(ed) = &app.editor {
                        ed.update(cx, |ed, _| ed.changed = true);
                    }
                    app.ask_leave(Leave::Close);
                }
            }
            _ => {}
        }
        // Preview of the hotkey prompt, for checking how it looks.
        if std::env::var_os("SHARECRAB_PREVIEW_HOTKEY_PROMPT").is_some() {
            app.hotkey_problems = vec!["Print Screen (Capture entire screen)".into(), "Ctrl + Print Screen (Capture region)".into()];
            // "tried" shows the prompt as it looks after a take-over that didn't free every key.
            let tried = std::env::var("SHARECRAB_PREVIEW_HOTKEY_PROMPT").is_ok_and(|v| v == "tried");
            app.takeover = Some(Takeover { snipping: true, sharex: true, tried });
        }
        if imported > 0 && app.shot.is_none() {
            app.toast(format!("Added {imported} earlier captures to your history (files stay where they are)."), false);
        }
        if app.shot.is_none() {
            app.read_pictures();
        }
        crate::trace("app ready");
        app
    }

    /// Start reading the text in pictures, on a thread of its own for as long as Sharecrab runs.
    fn read_pictures(&mut self) {
        let (wake, woken) = std::sync::mpsc::channel();
        let (index, shared) = (self.index.clone(), self.shared.clone());
        let work = move || {
            // Another copy of Sharecrab that was open wrote its own settings over the no.
            if index.was_switched_off() {
                if let Ok(mut s) = shared.settings.lock() {
                    s.search_pictures = false;
                }
            }
            loop {
                let on = shared.settings().search_pictures;
                if let Err(e) = index.switch(on) {
                    shared.send(Event::Failed(text_trouble(on, &e)));
                }
                // (Unless the switch was used meanwhile.)
                if shared.settings().search_pictures == on {
                    break;
                }
            }
            let _ = index.check();
            let last = std::cell::Cell::new((0, 0));
            crate::textread::work(&index, &woken, crate::textread::good_moment, |n, all| {
                if last.replace((n, all)) != (n, all) {
                    shared.send(Event::PicturesRead(n, all));
                }
            });
        };
        self.reader = std::thread::Builder::new().name("text search".into()).spawn(work).ok().map(|_| wake);
    }

    /// There may be a picture to read.
    fn wake_reader(&self) {
        if let Some(r) = &self.reader {
            let _ = r.send(());
        }
    }

    /// A new capture's window, for the search.
    fn keep_window(&mut self, item: &Item) {
        if !item.window.is_empty() {
            // (Without it, it's found by its name and its text.)
            let _ = self.index.window(item);
            self.search.stale();
        }
    }

    /// Do something that changes a picture or takes it from the history: its text goes first.
    fn change_picture<T>(&mut self, path: &Path, what: impl FnOnce() -> T) -> T {
        let name = tasks::one_name(path);
        let ids: Vec<u64> = self.items.iter().filter(|i| tasks::one_name(Path::new(&i.path)) == name).map(|i| i.id).collect();
        self.search.forget(&ids);
        self.index.change(&[path], what)
    }

    /// Once the window is there: events come in as they're sent, and what waited from the start.
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wake = self.shared.wake.clone();
        cx.spawn(async move |this, cx| loop {
            wake.wait().await;
            if this.update(cx, |app, cx| app.woken(cx)).is_err() {
                break;
            }
        })
        .detach();
        // A silent update waits for a quiet moment: looked at again every minute.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(60)).await;
            let looked = this.update(cx, |app, cx| {
                app.tell_failure();
                app.show_waiting(cx);
                app.silent_update(cx);
            });
            if looked.is_err() {
                break;
            }
        })
        .detach();
        // A fresh start with a downloaded update waiting: the update window says so.
        if self.update_ready.is_some() && !self.updates_itself() {
            self.show_update_window(cx);
        }
        if self.shot.is_some() {
            self.take_picture(window, cx);
        }
        self.shared.wake.wake();
    }

    fn woken(&mut self, cx: &mut Context<Self>) {
        self.no_glass = crate::glass::missing();
        self.thumbs.poll(self.shot.is_some() || visible(self.hwnd), cx);
        self.handle_events(cx);
        if self.looked != (self.items.len(), self.items.first().map(|i| i.id)) {
            self.look_for_files(cx);
        }
        self.silent_update(cx);
        // The helper thread can change the last region; kept lazily.
        let s = self.shared.settings();
        if self.shot.is_none() && s.last_region != self.saved_region {
            self.saved_region = s.last_region;
            s.save();
        }
        cx.notify();
    }

    /// Small pictures on the disk go when their picture is changed or gone, or no longer in the history.
    fn tidy_thumbs(&self, cx: &mut Context<Self>) {
        if self.shot.is_none() {
            let paths: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
            cx.background_spawn(async move { crate::thumbs::keep_only(&paths) }).detach();
        }
    }

    /// Which files are gone. Asked in the background: a question to the disk for each picture in
    /// each frame makes scrolling slow.
    fn look_for_files(&mut self, cx: &mut Context<Self>) {
        self.looked = (self.items.len(), self.items.first().map(|i| i.id));
        let paths: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
        let job = cx.background_spawn(async move { paths.into_iter().filter(|p| !Path::new(p).exists()).collect() });
        let index = self.reader.is_some().then(|| self.index.clone());
        cx.spawn(async move |this, cx| {
            let gone = job.await;
            let _ = this.update(cx, |app: &mut App, cx| {
                if app.gone != gone {
                    // Those that are back get their small pictures now.
                    for back in app.gone.difference(&gone) {
                        app.thumbs.forget(back, cx);
                    }
                    app.gone = gone;
                    cx.notify();
                }
            });
            // The text of what was changed or deleted goes, and what's new is read.
            if let Some(index) = index {
                let _ = cx.background_spawn(async move { index.check() }).await;
                let _ = this.update(cx, |app: &mut App, cx| {
                    app.search.stale();
                    app.wake_reader();
                    cx.notify();
                });
            }
        })
        .detach();
    }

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
            // Keep a value the helper may have just changed (last region).
            if s.last_region == before.last_region {
                s.last_region = g.last_region;
            }
            *g = s.clone();
        }
        if (s.dark_theme, &s.colour_theme, &s.custom_theme, s.gradients, s.colour_blind) != (before.dark_theme, &before.colour_theme, &before.custom_theme, before.gradients, before.colour_blind) {
            self.themed(&s, cx);
        }
        if self.shot.is_none() {
            s.save();
        }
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
        if (s.replay, s.replay_mic, s.replay_seconds) != (before.replay, before.replay_mic, before.replay_seconds) {
            crate::native::renew_replay();
        }
        cx.notify();
    }

    /// Every window in this theme.
    fn themed(&mut self, s: &Settings, cx: &mut Context<Self>) {
        let dark = s.dark_theme;
        set_colours(&s.colour_theme, &s.custom_theme);
        set_gradients(s.gradients);
        set_colour_blind(s.colour_blind);
        set_theme(dark);
        crate::native::renew_tray();
        cx.defer(move |cx| {
            for w in cx.windows() {
                let _ = w.update(cx, |_, window, _| style_title_bar(hwnd_of(window), dark));
            }
            cx.refresh_windows();
        });
    }

    /// A change to the stats filter: a step of its own to go back from (two clicks on the
    /// calendar are one).
    pub fn refilter(&mut self, f: impl FnOnce(&mut crate::stats_filter::Filter)) {
        let before = self.place();
        f(&mut self.stats_page.filter);
        if !self.stats_page.filter.same(&before.1) && !before.1.half_done() {
            self.nav.leave(before);
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast { text: text.into(), error, at: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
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

    // ------------------------------------------------------------- closing, the tray

    /// The window's close button. Returns whether the window really goes.
    fn closing(&mut self, cx: &mut Context<Self>) -> bool {
        // (Closing the test build ends it: the hotkeys are the installed one's again.)
        if !cfg!(debug_assertions) && self.shot.is_none() && self.shared.settings().close_to_tray && crate::native::running() {
            // The tray menu has Exit.
            self.hide_to_tray(cx);
            // Closed with X: it opens in the middle of the screen next time.
            crate::native::center_next_show();
            return false;
        }
        self.leave_all(Leave::Quit, cx);
        false
    }

    /// Out of sight at once, and gone when what still runs (a recording, an upload) is finished.
    fn quit(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.quitting, true) {
            return;
        }
        hide(self.hwnd);
        self.close_pins(cx);
        // (It goes on at the next start.)
        if let Some(m) = &self.moving {
            m.control.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if self.shot.is_some() {
            return cx.quit();
        }
        self.shared.settings().save();
        if self.recording || tasks::working() {
            crate::updates::only_setup(crate::updates::FINISHING);
        }
        self.end(cx);
    }

    /// End when all work is done. A capture that no folder takes keeps the window open: `end` again
    /// when that's answered.
    fn end(&mut self, cx: &mut Context<Self>) {
        let done = cx.background_executor().spawn(async {
            crate::native::shutdown();
            tasks::finish_work();
        });
        cx.spawn(async move |this, cx| {
            done.await;
            let _ = this.update(cx, |app, cx| {
                // What it brought goes into the history.
                app.handle_events(cx);
                if app.holds() {
                    // (Also when it can wait: Windows may end Sharecrab meanwhile.)
                    let says = app.waiting.as_ref().map(|w| format!("{} {LOST}", w.says)).unwrap_or_default();
                    app.say_at_next_start(says, cx);
                    if !app.forced {
                        return app.show_waiting(cx);
                    }
                }
                // A recording that had no room for more is kept, and what comes after it is done first.
                if let Some(w) = app.waiting.take().filter(|w| !w.files.is_empty()) {
                    if w.captures.is_empty() {
                        app.say_at_next_start(w.says, cx);
                    }
                    w.files.into_iter().for_each(|f| (f.rest)());
                    return app.end(cx);
                }
                // Questions nobody can answer any more: the files stay, and the next start says so.
                let left: Vec<String> = app.before_view.drain(..).map(|v| v.item.file_name()).collect();
                if !left.is_empty() {
                    let what = if let [one] = &left[..] { format!("{one} was") } else { format!("{} files were", left.len()) };
                    // (The log gets no file names.)
                    crate::applog::line(&format!("Error: closed with {} unanswered upload question{}", left.len(), s_of(left.len())));
                    app.edit(cx, |s| s.at_next_start.push(format!("{what} not uploaded: Sharecrab closed before you answered. Every file is kept.")));
                }
                cx.quit();
            });
        })
        .detach();
    }

    /// Close the window to the tray. The first time ever, a notification says Sharecrab still runs there.
    fn hide_to_tray(&mut self, cx: &mut Context<Self>) {
        hide(self.hwnd);
        self.thumbs.clear(cx);
        self.search.let_go();
        if !self.shared.settings().told_about_tray {
            self.edit(cx, |s| s.told_about_tray = true);
            crate::native::message("Still running in the tray", "Hotkeys keep working. Right-click the tray icon for the menu or to exit.");
        }
    }

    /// Show the main window (it may be hidden in the tray) so a result can be seen.
    fn bring_to_front(&mut self, cx: &Cx) {
        // (On the way out only for what can't be left behind.)
        if self.shot.is_some() || self.quitting && self.waiting.is_none() {
            return;
        }
        let hwnd = self.hwnd;
        outside(cx, move || {
            // Closed with X before: back in the middle of the screen.
            if crate::native::take_center_next() {
                unsafe { crate::native::center_window(hwnd as _) };
            }
            raise_window(hwnd);
        });
    }

    // ------------------------------------------------------------- pictures of the app

    /// `--screenshot`: a picture of the window, then the end. A test build also plays
    /// SHARECRAB_PREVIEW_INPUT first, one step per `;`: `click 100,200`, `rclick x,y`,
    /// `dclick x,y`, `move x,y`, `drag x,y,x,y`, `wheel x,y,lines`, `back x,y`, `key ctrl-z`,
    /// `type some text`, `wait 300` (two clicks on one spot: wait 600 between them). Nothing touches the real pointer or keyboard.
    fn take_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.shot.clone() else { return };
        let hwnd = self.hwnd;
        if std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some() {
            // A check of the tray (main window hidden): the update window comes as at start-up.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let _ = this.update(cx, |app, cx| app.show_update_window(cx));
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = std::fs::write(path.with_extension("hidden-ok"), "ok");
                let _ = this.update(cx, |app, cx| app.quit(cx));
            })
            .detach();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            if cfg!(debug_assertions) {
                for step in std::env::var("SHARECRAB_PREVIEW_INPUT").unwrap_or_default().split(';') {
                    let step = step.trim_start();
                    let wait = step.strip_prefix("wait ").and_then(|n| n.trim().parse().ok()).unwrap_or(120);
                    for event in preview_input(step) {
                        let _ = cx.update(|window, cx| match event {
                            Played::Pointer(what, with, at) => point_at(hwnd, what, with, at, window.scale_factor()),
                            Played::Key(k) => {
                                // (A control is pressed as the key comes up.)
                                let vk = ["enter", "space", "tab", "up", "down", "left", "right"].iter().position(|n| *n == k.key).map(|i| [0x0D, 0x20, 0x09, 0x26, 0x28, 0x25, 0x27][i]);
                                window.dispatch_keystroke(k, cx);
                                if let Some(vk) = vk {
                                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYUP, vk, 0) };
                                }
                            }
                        });
                        cx.background_executor().timer(Duration::from_millis(30)).await;
                    }
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                }
            }
            // The update window on its own, when it's open (the card while an update downloads).
            let alone = this.update(cx, |app, cx| app.update_window.and_then(|w| w.update(cx, |_, window, _| hwnd_of(window)).ok())).ok().flatten();
            let picture = cx.background_executor().spawn(async move {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Some(img) = client_picture(alone.unwrap_or(hwnd)) {
                    let (w, h) = img.dimensions();
                    let _ = img.save(&path);
                    // Layout facts beside the picture (the values check reads them).
                    let menu = MENU_SHOWN_PX.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = std::fs::write(path.with_extension("layout.json"), format!("{{\"menu_width\": {menu}, \"width\": {w}, \"height\": {h}}}"));
                }
            });
            picture.await;
            let _ = this.update(cx, |app, cx| app.quit(cx));
        })
        .detach();
    }

    fn handle_events(&mut self, cx: &mut Context<Self>) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Captured(item) => {
                    let s = self.shared.settings();
                    // A picture: its toast in the corner (instead of the notification).
                    let toasted = s.toast_preview && item.kind == Kind::Image;
                    if toasted {
                        let (path, shared) = (PathBuf::from(&item.path), self.shared.clone());
                        std::thread::spawn(move || {
                            if let Ok(img) = crate::imgtools::open(&path) {
                                crate::toast::show(img, Box::new(move || shared.send(tasks::Event::EditFile(path.clone()))));
                            }
                        });
                    }
                    // A replay is saved in the middle of a game: nothing comes up over it.
                    let in_a_game = item.source == crate::record::REPLAY && crate::gamecap::fullscreen_foreground().is_some();
                    if s.show_notification && item.kind != Kind::File && !toasted && !in_a_game {
                        let title = match item.kind {
                            Kind::Image => "Screenshot saved",
                            Kind::Video => "Recording saved",
                            Kind::Gif => "GIF saved",
                            Kind::File => "File added",
                        };
                        crate::native::announce(title, &item.path);
                    }
                    // The folder has room again.
                    if self.full_told.as_ref().is_some_and(|f| Path::new(&item.path).starts_with(f)) {
                        self.full_told = None;
                    }
                    history::append(&item);
                    self.keep_window(&item);
                    // Saved over one that was there.
                    let same: Vec<String> = self.items.iter().filter(|i| i.path.eq_ignore_ascii_case(&item.path)).map(|i| i.path.clone()).collect();
                    if !same.is_empty() {
                        same.iter().for_each(|p| self.thumbs.forget(p, cx));
                        self.search.let_go();
                        self.tidy_thumbs(cx);
                    }
                    self.items.insert(0, item);
                }
                Event::Uploaded { item, url, key, copied } => {
                    // Removed from the history meanwhile: back again, as its line holds what deletes it.
                    if key.is_some() && !self.items.iter().any(|i| i.id == item.id) {
                        self.items.insert(0, (*item).clone());
                    }
                    if let Some(it) = self.items.iter_mut().find(|i| i.id == item.id) {
                        it.uploaded(url.clone(), key);
                        history::append(it);
                    }
                    let (said, error) = uploaded_text(&url, copied);
                    if error { self.fail(said) } else { self.toast(said, false) }
                }
                Event::Failed(m) => self.fail(m),
                Event::Move(job) => {
                    let mut held = Holding { app: self, old: Vec::new() };
                    job(&mut held);
                    for old in held.old {
                        self.thumbs.forget(&old, cx);
                    }
                }
                Event::MoveEnded(r) => self.move_ended(r, cx),
                Event::MoveOn(from, to) => {
                    if movefiles::same_place(&to, &self.shared.settings().screenshots_root()) {
                        self.start_move(from, to);
                    } else {
                        // Another folder was chosen before that one ended.
                        movefiles::forget(&settings::data_dir());
                        self.move_from.extend(from.into_iter().chain([to]));
                        self.ask_to_move(cx);
                    }
                }
                Event::UpdateFailed(m) => {
                    // The update card goes, and Sharecrab's window tells why.
                    self.update_downloading = false;
                    if let Ok(mut v) = dialogs::UPDATE_INSTALLING.lock() {
                        *v = None;
                    }
                    self.update_hidden = true;
                    self.bring_to_front(cx);
                    self.toast(m, true)
                }
                Event::Status(m) => self.toast(m, false),
                Event::PicturesRead(n, all) => {
                    self.read = (n, all);
                    self.search.stale();
                }
                Event::FileGone => {
                    self.search.let_go();
                    self.look_for_files(cx);
                    self.tidy_thumbs(cx);
                }
                Event::Recording(r) => {
                    // (One that's saved now doesn't end the next one.)
                    self.recording = r || crate::native::recording();
                    if r {
                        self.toast("Recording… press the same hotkey again (or Stop) to finish.", false);
                    }
                }
                // The helper has shown it; it's drawn again after this.
                Event::ShowWindow => {}
                Event::AskUpdate => {
                    if self.offered().is_some() && self.page != Page::About && !self.update_downloading && !self.update_started {
                        self.show_update_window(cx);
                    }
                }
                Event::CaptureOver => {
                    self.tell_failure();
                    self.show_waiting(cx);
                }
                Event::NotSaved(n) => self.not_saved(*n, cx),
                Event::Exit { ask: true } => self.leave_all(Leave::Quit, cx),
                #[cfg(windows)]
                Event::LookAgain => {
                    let asks = |l: &Option<Leave>| matches!(l, Some(Leave::Quit));
                    let on = self.quitting || self.opening > 0 || asks(&self.leaving) || self.waiting.as_ref().is_some_and(|w| asks(&w.then)) || tasks::working();
                    crate::native::ON_THE_WAY_OUT.store(on, std::sync::atomic::Ordering::SeqCst);
                    let waits = self.holds() || self.import.as_ref().is_some_and(|i| i.running);
                    crate::native::SOMETHING_WAITS.store(waits, std::sync::atomic::Ordering::SeqCst);
                }
                // (A picture that's still being opened counts too.)
                Event::Exit { ask: false } if self.opening > 0 => {
                    let shared = self.shared.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(100));
                        shared.send(Event::Exit { ask: false });
                    });
                }
                Event::Exit { ask: false } => {
                    self.forced = true;
                    self.save_all(cx);
                    self.quit(cx);
                }
                Event::Analysis(r) => match r {
                    Ok(text) => {
                        self.ocr = Some(OcrView { title: "What the picture shows", text, copied: false, link: 0 });
                        self.bring_to_front(cx);
                    }
                    Err(e) => self.fail(format!("Couldn't analyse the picture: {e}")),
                },
                Event::OcrText(r) => {
                    match r {
                        Ok((text, _)) if text.trim().is_empty() => self.fail("No text was found in that area.".into()),
                        Ok((text, mut copied)) => {
                            let s = self.shared.settings();
                            let in_game = s.never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some();
                            if in_game {
                                // Popping up now would throw the game out of fullscreen: copy the
                                // text and leave it waiting in the window for later.
                                copied = copied || tasks::copy_text(&text);
                                crate::native::message(
                                    if copied { "Text copied" } else { "Text found" },
                                    &format!("{} — open Sharecrab to see it all.", text.chars().take(80).collect::<String>()),
                                );
                                self.ocr = Some(OcrView { title: "Text from your screenshot", text, copied, link: 0 });
                            } else {
                                self.ocr = Some(OcrView { title: "Text from your screenshot", text, copied, link: 0 });
                                self.bring_to_front(cx);
                            }
                        }
                        Err(e) => self.fail(format!("Couldn't read the text: {e}")),
                    }
                }
                Event::ShareXImported(out) => {
                    let mut out = *out;
                    let before = self.shared.settings().screenshots_root();
                    if let Ok(mut g) = self.shared.settings.lock() {
                        out.onto(&g, &self.items);
                        *g = out.settings.clone();
                    }
                    out.settings.save();
                    self.themed(&out.settings, cx);
                    *self.items = out.items;
                    let mut oldest_first = self.items.clone();
                    oldest_first.reverse();
                    history::rewrite(&oldest_first);
                    crate::native::reload_hotkeys();
                    self.import = None;
                    self.import_report = Some((out.done, out.skipped));
                    self.folder_changed(before, cx);
                }
                // No window comes any more: the capture is saved as it is.
                Event::EditCapture(b) | Event::AfterCaptureWindow(b) if self.quitting => {
                    let (img, pending) = *b;
                    self.save_at_exit(img, pending, cx);
                }
                Event::EditCapture(b) => {
                    let (img, pending) = *b;
                    self.open_editor(crate::editor::Editor::new(img, None, Some(pending)), cx);
                }
                Event::Pin(img) => self.add_pin(*img, cx),
                Event::ShowQr(text) => {
                    self.show_qr(QrView::new(text, false), cx);
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(cx);
                    }
                }
                Event::QrFound(codes) => {
                    if codes.is_empty() {
                        self.fail("No QR code was found in that area.".into());
                    } else {
                        let text = codes.join("\n");
                        let copied = tasks::copy_text(&text);
                        self.ocr = Some(OcrView { title: "QR code", text, copied, link: 0 });
                        if crate::gamecap::fullscreen_foreground().is_none() {
                            self.bring_to_front(cx);
                        }
                    }
                }
                Event::ColorPicked(hex, copied) => {
                    self.toast(if copied { format!("Colour {hex} copied") } else { format!("Colour {hex}: couldn't copy it to the clipboard.") }, !copied);
                    crate::native::message(if copied { "Colour copied" } else { "Colour picked" }, &hex);
                }
                Event::ClosePins => self.close_pins(cx),
                Event::AfterCaptureWindow(b) => {
                    let (img, pending) = *b;
                    if self.shot.is_none() {
                        let img = Arc::new(img);
                        self.reviews.push((img.clone(), pending.clone()));
                        let shared = self.shared.clone();
                        let dark = shared.settings().dark_theme;
                        std::thread::spawn(move || {
                            let steps = pending.steps.clone().unwrap_or_default();
                            let choice = capture_review::ask(&img, &steps, dark);
                            shared.send(Event::CaptureReviewed(Box::new((img, pending, choice))));
                        });
                        continue;
                    }
                    self.after_view.push_back(AfterView { img, pending });
                    self.bring_to_front(cx);
                }
                // (Saved already when Sharecrab was told to end.)
                Event::CaptureReviewed(_) if self.quitting => {}
                Event::CaptureReviewed(b) => {
                    let (img, mut pending, choice) = *b;
                    self.reviews.retain(|(r, _)| !Arc::ptr_eq(r, &img));
                    let img = Arc::unwrap_or_clone(img);
                    match choice {
                        Ok(Some(steps)) => {
                            pending.steps = Some(steps);
                            self.apply_capture(AfterView { img, pending }, cx);
                        }
                        Ok(None) => self.toast("Capture dropped.", false),
                        Err(e) => {
                            self.toast(format!("Could not open GPUI preview. {e}"), true);
                            self.after_view.push_back(AfterView { img, pending });
                            self.bring_to_front(cx);
                        }
                    }
                }
                Event::UpdateReady(r) => {
                    self.update_checking = false;
                    let v = r.version.clone();
                    // (Already asked while it was still downloading.)
                    let told = self.update.as_ref().is_some_and(|u| u.version == v);
                    // Its notes, for the update question.
                    self.update = Some(*r);
                    let new = !told && self.update_ready.as_deref() != Some(v.as_str());
                    // Updating by itself: no window or notice; it installs quietly (see silent_update).
                    if self.updates_itself() {
                        self.update_ready = Some(v);
                        continue;
                    }
                    if new {
                        crate::native::update_notice(&v, true, self.shared.settings().notify_update);
                    }
                    self.update_ready = Some(v);
                    if new && self.page != Page::About {
                        self.show_update_window(cx);
                    }
                }
                Event::EditFile(p) => self.open_editor_file(&p, cx),
                Event::View(p) => {
                    self.opening += 1;
                    let this = cx.weak_entity();
                    cx.defer(move |cx| {
                        let title = crate::viewer::title(&p);
                        own_window(cx, &title, crate::viewer::SIZE, Some(crate::viewer::LEAST), Comes::InFront, move |window, cx| cx.new(|cx| crate::viewer::Viewer::new(p, true, window, cx)));
                        let _ = this.update(cx, |app, _| app.opening -= 1);
                    });
                }
                Event::OpenAbout => {
                    // The About page's update card says the rest (no extra window on top).
                    self.update_hidden = true;
                    self.go(Page::About);
                    self.bring_to_front(cx);
                }
                Event::UpdateStatus(note) => {
                    self.update_checking = false;
                    self.update_note = Some(note);
                }
                Event::UpdateAvailable(r) => {
                    // The hourly check finding the version already told about: nothing new to say
                    // (asked by hand, it's said again).
                    let asked = std::mem::replace(&mut self.update_checking, false);
                    let known = self.update.as_ref().is_some_and(|u| u.version == r.version);
                    self.update_note = Some(format!("Version {} is available.", r.version));
                    if known && !asked {
                        self.update = Some(*r);
                        continue;
                    }
                    // The downloaded version is an older one: not that one any more.
                    if r.setup.is_some() && self.update_ready.as_deref().is_some_and(|v| v != r.version) {
                        self.update_ready = None;
                    }
                    // (Updating by itself, the question in the open window is enough.)
                    if self.page != Page::About && !(self.updates_itself() && visible(self.hwnd)) {
                        crate::native::update_notice(&r.version, false, self.shared.settings().notify_update && !self.updates_itself());
                    }
                    self.update = Some(*r);
                    // Asked from the About page, its button says "Download and install"; otherwise a window tells.
                    if self.page == Page::About {
                        self.update_hidden = true;
                    } else {
                        self.show_update_window(cx);
                    }
                }
                Event::AfterUpload(b) => {
                    let (item, url) = *b;
                    self.after_upload = Some(AfterUploadView { item, url });
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(cx);
                    }
                }
                Event::BeforeUpload(b) => {
                    let (item, delete) = *b;
                    self.before_view.push_back(BeforeView { item, delete });
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(cx);
                    }
                }
                Event::ClipboardPreview(show) => match tasks::read_clipboard() {
                    Some(c) => {
                        self.clip = Some(ClipView::new(c));
                        if show {
                            self.bring_to_front(cx);
                        }
                    }
                    None => self.toast("The clipboard has no picture, file or text to upload.", true),
                },
                Event::OpenPage(a) => match a {
                    settings::Action::OpenHistory => self.go(Page::History),
                    settings::Action::OpenImageHistory => self.go(Page::Home),
                    settings::Action::OpenEditor if self.editor.is_some() => self.show_editor(cx),
                    settings::Action::OpenEditor => home::pick_picture(cx, App::open_editor_file),
                    settings::Action::BorderlessPicker => {
                        self.tool_page.tool = crate::toolpage::Tool::Borderless;
                        self.go(Page::Tools);
                    }
                    settings::Action::VideoConverter => {
                        self.tool_page.tool = crate::toolpage::Tool::VideoConvert;
                        self.go(Page::Tools);
                    }
                    _ => self.go(Page::Tools),
                },
                Event::Shrunk { id, bytes } => {
                    // (Not when it was edited since.)
                    let is = |i: &Item| i.id == id && std::fs::metadata(&i.path).is_ok_and(|m| m.len() == bytes);
                    if let Some(it) = self.items.iter_mut().find(|i| is(i)) {
                        it.bytes = bytes;
                        history::append(it);
                    }
                    self.tidy_thumbs(cx);
                }
                Event::AutoCapture(on) => {
                    self.auto_capture = on;
                    let secs = self.shared.settings().auto_capture_secs;
                    self.toast(if on { format!("Auto capture on: every {secs} s. Same hotkey or menu to stop.") } else { "Auto capture off.".to_string() }, false);
                }
                Event::HotkeyProblems(p) => {
                    if p.is_empty() {
                        if self.takeover.is_some() {
                            self.toast("All hotkeys are Sharecrab's now.", false);
                        }
                        self.takeover = None;
                    } else {
                        // Ask (in a centered window) whether to take the keys back.
                        let tried = self.takeover.as_ref().map(|t| t.tried).unwrap_or(false);
                        self.takeover = Some(Takeover::detect(&p, tried));
                        if self.hwnd != 0 {
                            crate::native::message(
                                "Some hotkeys are taken",
                                "Open Sharecrab to take them over or pick other keys.",
                            );
                        }
                    }
                    self.hotkey_problems = p;
                }
            }
        }
    }

    fn upload_path(&mut self, p: &Path) {
        if p.is_dir() {
            return self.upload_folder(p.to_path_buf());
        }
        if !p.is_file() {
            return;
        }
        let kind = match p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("png" | "jpg" | "jpeg" | "webp" | "bmp") => Kind::Image,
            Some("gif") => Kind::Gif,
            Some("mp4" | "webm" | "mkv") => Kind::Video,
            _ => Kind::File,
        };
        let item = Item {
            id: history::new_id(),
            kind,
            path: p.to_string_lossy().into_owned(),
            time: crate::naming::now().text(),
            unix: crate::naming::unix_time(),
            url: String::new(),
            uploads: Vec::new(),
            source: "Upload".into(),
            width: 0,
            height: 0,
            bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
            window: String::new(),
        };
        history::append(&item);
        self.items.insert(0, item.clone());
        tasks::start_upload(self.shared.clone(), item);
    }

    // ------------------------------------------------------------- right side

    /// Open a page in the main area (the menu item's own place).
    /// The tools page with this video chosen for the converter.
    fn convert_video(&mut self, video: PathBuf) {
        self.tool_page.set_tool(crate::toolpage::Tool::VideoConvert);
        self.tool_page.set_files(vec![video]);
        self.go(Page::Tools);
    }

    fn go(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.go_now(page);
    }

    fn ask_leave(&mut self, l: Leave) {
        self.leaving = Some(l);
    }

    fn go_now(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.tool_page.picking = None;
        if !matches!(page, Page::Destinations | Page::CustomUploader) {
            self.upload_test = None;
        }
        // Another page is asked for: not what was being searched for.
        self.settings_search.clear();
        let now = self.place();
        self.nav.leave(now);
        self.page = page;
    }

    /// What's seen right now.
    fn place(&self) -> (Page, crate::stats_filter::Filter) {
        (self.page, self.stats_page.filter.clone())
    }

    fn show_place(&mut self, (page, filter): (Page, crate::stats_filter::Filter)) {
        self.settings_search.clear();
        self.page = page;
        self.stats_page.filter = filter;
    }

    /// Drop places that can't be returned to: an editor that's closed.
    fn tidy_nav(&mut self) {
        let open = self.editor.is_some();
        self.nav.keep(|p| p.0 != Page::Editor || open);
    }

    /// Back to what was seen before the last click; without any, home.
    fn go_back(&mut self) {
        self.tidy_nav();
        let now = self.place();
        match self.nav.back(now) {
            Some(p) => self.show_place(p),
            None => self.page = Page::Home,
        }
    }

    fn go_forward(&mut self) {
        self.tidy_nav();
        let now = self.place();
        if let Some(p) = self.nav.forward(now) {
            self.show_place(p);
        }
    }

    /// The mouse's back and forward buttons, Alt+Left and Alt+Right and the keyboard's back key.
    fn turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        // Back, with the picker up, closes it.
        if !forward && self.picking_files() {
            self.tool_page.picking = None;
            cx.notify();
            return;
        }
        // An open menu is only closed; a question or result open over the page stays.
        if close_popup(cx) || self.dialog_open() {
            return;
        }
        if forward {
            self.go_forward();
        } else if self.page != Page::Home || self.nav.previous().is_some() {
            self.go_back();
        }
        cx.notify();
    }

    fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" && close_popup(cx) {
            return cx.stop_propagation();
        }
        if self.dialog_key(e, window, cx) {
            cx.notify();
            return cx.stop_propagation();
        }
        if self.theme_key(e, window, cx) {
            cx.notify();
            return cx.stop_propagation();
        }
        match k.key.as_str() {
            "left" | "right" if k.modifiers.alt => self.turn(k.key == "right", cx),
            "browserback" | "back" => self.turn(false, cx),
            "escape" if self.picking_files() => {
                self.tool_page.picking = None;
                cx.notify();
            }
            "escape" if self.page != Page::Home && !self.dialog_open() => {
                self.go_back();
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The part of Settings shown now.
    fn settings_index(&self) -> usize {
        match self.page {
            Page::AppSettings => self.settings_part.min(SETTINGS.len() - 1),
            // Asked for the capture settings: the part last open among them, else Capture.
            Page::TaskSettings => match SETTINGS.get(self.settings_part).map(|c| c.show) {
                Some(Part::Task(_)) => self.settings_part,
                _ => SETTINGS.iter().position(|c| c.show == Part::Task(0)).unwrap_or(0),
            },
            p => SETTINGS.iter().position(|c| c.show == Part::Page(p)).unwrap_or(0),
        }
    }

    fn open_settings(&mut self, i: usize) {
        match SETTINGS[i].show {
            Part::Page(p) => self.go(p),
            _ => {
                self.settings_part = i;
                if self.page != Page::AppSettings {
                    self.go(Page::AppSettings);
                }
            }
        }
    }

    /// The settings matching what's typed, from every page; one opens its page at it.
    fn settings_results(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.settings_found.is_empty() {
            self.settings_found = setsearch::collect(SETTINGS.len(), |i| {
                let part = &SETTINGS[i];
                self.settings_part(part.show, s, window, cx);
                if let Some((more, heading)) = part.also {
                    setsearch::heading(heading);
                    self.settings_part(more, s, window, cx);
                }
            });
        }
        let pages = SETTINGS.map(|c| (c.name, c.words));
        let hits = setsearch::find(&self.settings_search, &pages, &self.settings_found);
        let mut body = col().child(settings_title("Search results"));
        if hits.is_empty() {
            body = body.child(weak("Nothing found."));
        }
        for (n, hit) in hits.into_iter().enumerate() {
            let (page, found, place) = match hit {
                Hit::Setting(k) => {
                    let e = &self.settings_found[k];
                    let name = SETTINGS[e.page].name;
                    let place = if e.section.is_empty() { name.to_string() } else { format!("{name} \u{203A} {}", e.section) };
                    (e.page, Some(e.clone()), place)
                }
                Hit::Page(i) => (i, None, "Page".to_string()),
            };
            let (title, sub) = found.as_ref().map_or_else(|| (SETTINGS[page].name.to_string(), String::new()), |e| (e.title.clone(), e.sub.clone()));
            let open = App::on(cx, move |app, _, cx| app.open_found(page, found.clone(), cx));
            let boxed = setsearch::result_row(card_box(), &title, &sub, &place);
            let accent = pal().accent;
            body = body.child(reach(boxed.id(("found", n))).cursor_pointer().hover(move |d| d.border_color(accent.gamma_multiply(0.6))).on_click(move |_, w, cx| open(w, cx)));
        }
        body
    }

    /// Opens a result's page, at its setting and with it marked for a moment.
    fn open_found(&mut self, page: usize, setting: Option<setsearch::Entry>, cx: &mut Context<Self>) {
        self.settings_search.clear();
        self.open_settings(page);
        let Some(setting) = setting else { return };
        let mark = setsearch::mark(&setting, self.seen.down[page].clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |_, cx| {
                setsearch::unmark(mark);
                cx.notify();
            });
        })
        .detach();
    }

    /// Settings: "Settings", a search box and the list of parts on the
    /// left, the chosen part beside it; while the box has text, what it finds.
    fn settings_view(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let cur = self.settings_index();
        let searching = !self.settings_search.trim().is_empty();
        let mut list = col().gap(px(2.0));
        for (i, c) in SETTINGS.iter().enumerate() {
            if c.gap {
                list = list.child(separator());
            }
            let go = App::on(cx, move |app, _, _| {
                app.settings_search.clear();
                app.open_settings(i);
            });
            list = list.child(page_row(c.name, i as f32 / (SETTINGS.len() - 1) as f32, c.icon, c.name, i == cur && !searching).on_click(move |_, w, cx| go(w, cx)));
        }
        let body = if searching {
            self.settings_results(s, window, cx)
        } else {
            self.settings_found.clear();
            let part = &SETTINGS[cur];
            setsearch::top();
            let mut body = col().child(settings_title(part.name)).child(self.settings_part(part.show, s, window, cx));
            if let Some((more, heading)) = part.also {
                body = body.child(strong(heading).text_size(px(16.0)).mt(px(12.0)).mb(px(6.0))).child(self.settings_part(more, s, window, cx));
            }
            body
        };
        let body = body.gap(px(0.0)).max_w(px(760.0)).pt(px(4.0)).pb(px(16.0));
        // Results start at the top; each part keeps its own place.
        let right = if searching { scroll("settings-results", body) } else { scroll(format!("settings-{cur}"), body).handle(&self.seen.down[cur]) };
        let search = search_field("settings-search", &self.settings_search, "Search settings", None, App::with(cx, |app, t, _, _| app.settings_search = t));
        div()
            .flex()
            .size_full()
            .min_h_0()
            .child(
                col()
                    .flex_none()
                    .w(px(196.0))
                    .h_full()
                    .px(px(6.0))
                    .py(px(8.0))
                    .gap(px(8.0))
                    .border_r_1()
                    .border_color(p.sep)
                    .child(text("Settings").text_size(px(22.0)).line_height(px(28.0)))
                    .child(search)
                    .child(scroll("settings-list", list)),
            )
            .child(div().flex_1().min_w_0().h_full().pl(px(16.0)).child(div().relative().size_full().child(right).child(scrollbar("settings-sideways", &self.seen.sideways).sideways())))
            .into_any_element()
    }

    /// A page: a header with its icon and title, then its contents.
    fn page_view(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let page = self.page;
        if in_settings(page) {
            return self.settings_view(s, window, cx);
        }
        self.tidy_nav();
        let to = self.nav.previous().map(|p| p.0).unwrap_or(Page::Home);
        let label = if to == page { "Back".to_string() } else { format!("Back to {}", to.title()) };
        let tip = if to == page { "Back to how this page was (mouse back button, Esc or Alt+Left)" } else { "Mouse back button, Esc or Alt+Left" };
        let back = App::on(cx, |app, _, _| app.go_back());
        let back = bar_button("back", "\u{E72B}", label).on_click(move |_, w, cx| back(w, cx)).tip(tip);
        let bar = page_bar(page.icon(), page.title().to_string(), vec![back.into_any_element()]);
        // Pages with their own scrolling list use the whole area; the rest scroll as one.
        let whole = matches!(page, Page::History | Page::Editor | Page::Stats);
        let body = self.page_body(page, s, window, cx);
        let body = if whole {
            div().flex_1().min_h_0().w_full().child(body).into_any_element()
        } else {
            scroll(format!("page-{}", page.title()), div().max_w(px(760.0)).pt(px(4.0)).pb(px(16.0)).child(body)).into_any_element()
        };
        under_bar(bar).child(body).into_any_element()
    }

    /// The contents of one page, drawn in the main area in place of the picture grid.
    fn page_body(&mut self, page: Page, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match page {
            Page::History => self.history_page(s, window, cx),
            Page::Stats => {
                let (items, mut stats) = (std::mem::take(&mut self.items), std::mem::take(&mut self.stats_page));
                let out = stats.show(s, &items, window, cx);
                (self.items, self.stats_page) = (items, stats);
                out
            }
            // The comparison is in the test build only.
            Page::Compare if cfg!(debug_assertions) => self.compare_page(window, cx),
            Page::Tools => {
                let mut tools = std::mem::take(&mut self.tool_page);
                let out = tools.show(s, &self.shared.wake, &mut self.thumbs, window, cx);
                self.tool_page = tools;
                out
            }
            Page::Editor => self.editor_page(window, cx),
            _ => div().into_any_element(),
        }
    }

    /// Everything right of the menu.
    fn central(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let stop = self.recording.then(|| {
            let stop = App::on(cx, |app, _, _| app.run(Action::StopRecording));
            strip("recording", "Recording the screen — click here to stop".into(), stop)
        });
        let waits = self.waiting.as_ref().filter(|w| !w.open).map(|w| w.captures.len()).map(|n| {
            let show = App::on(cx, |app, _, cx| app.reopen_waiting(cx));
            strip("waiting", if n == 1 { "1 capture isn't saved yet \u{2014} click here".into() } else { format!("{n} captures aren't saved yet \u{2014} click here") }, show)
        });
        let p = pal();
        let moves = self.moving.as_ref().map(|m| {
            use std::sync::atomic::Ordering::Relaxed;
            let (c, stops) = (m.control.clone(), m.control.stop.load(Relaxed));
            let says = if stops { "Stopping\u{2026}".into() } else { format!("Moving {} of {}", c.done.load(Relaxed), c.total.load(Relaxed)) };
            let stop = btn("Stop").id("stop-moving").enabled(!stops).click(move |_, _| c.stop.store(true, Relaxed));
            row().flex_none().justify_between().px(px(12.0)).py(px(4.0)).mr(px(8.0)).mb(px(8.0)).rounded(px(6.0)).bg(p.tile).child(text(says)).child(stop)
        });
        let body = if self.page == Page::Home {
            self.gallery(s, window, cx)
        } else if self.picking_files() {
            self.pick_view(s, window, cx)
        } else {
            self.page_view(s, window, cx)
        };
        div().flex().flex_col().size_full().min_h_0().children(stop).children(waits).children(moves).child(div().flex_1().min_h_0().w_full().child(body)).into_any_element()
    }

    /// Earlier builds' viewer registration, brought up to date only when the window is in use.
    fn check_viewer(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.viewer_checked || self.shot.is_some() || crate::BENCH.load(std::sync::atomic::Ordering::Relaxed) || !window.is_window_active() {
            return;
        }
        self.viewer_checked = true;
        if !crate::install::is_installed_copy() {
            return;
        }
        // Older versions had a separate registration switch.
        let mut on = self.shared.settings().internal_viewer || crate::associations::registered();
        if on && crate::associations::needs_upgrade() && !crate::associations::toggle(true) {
            on = false;
            self.toast("Viewer registration failed. Turn on the viewer to try again.", true);
        }
        self.edit(cx, |s| s.internal_viewer = on);
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.unseen) {
            return div().into_any_element();
        }
        begin_view(window);
        self.check_viewer(window, cx);
        self.look_for_installed();
        let s = self.shared.settings();
        let p = pal();
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        self.toasts.retain(|t| t.at.elapsed() < t.lasts());
        if (!self.toasts.is_empty() || self.recording || self.moving.is_some()) && !self.ticking {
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
        // (Pictures of the app are of the solid window.)
        let glass = s.glass_opacity < 100 && self.no_glass.is_none() && self.shot.is_none();
        if glass != self.glass {
            self.glass = glass;
            crate::glass::lay(window, glass);
            // Text is drawn the other way from the next frame.
            window.request_animation_frame();
        }
        // On glass the page and the menu each lie on it alone; else the page is under all.
        let (page, side) = if glass { crate::glass::covers(s.glass_opacity, p.dark) } else { (0.0, 1.0) };
        let menu = self.menu(&s, window, cx);
        let central = self.central(&s, window, cx);
        let dialogs = self.dialogs(&s, window, cx);
        let toasts = self.toasts_view(window, cx);
        // As laid out (in pixels), for the values check (mechanics).
        let measure = gpui::canvas(|b, window, _| MENU_SHOWN_PX.store((f32::from(b.size.width) * window.scale_factor()).round() as u32, std::sync::atomic::Ordering::Relaxed), |_, _, _, _| {});
        sheet()
            .when(glass, |d| d.bg(Color32::TRANSPARENT))
            .id("app")
            .relative()
            .flex()
            .border_t_1()
            .border_color(p.sep)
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
                    app.tool_page.add_files(files.paths().to_vec());
                } else {
                    for f in files.paths() {
                        app.upload_path(f);
                    }
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(MENU_WIDTH))
                    .h_full()
                    .child(div().size_full().bg(p.bg.gamma_multiply(side)).border_r_1().border_color(p.edge).pl(px(6.0)).pr(px(1.0)).py(px(8.0)).child(menu))
                    .child(measure.absolute().inset_0()),
            )
            .child(div().flex_1().min_w_0().h_full().bg(p.panel.gamma_multiply(page)).pl(px(8.0)).pr(px(4.0)).pt(px(8.0)).pb(px(4.0)).child(central))
            .children(dialogs)
            .child(toasts)
            .into_any_element()
    }
}

// ------------------------------------------------------------- pictures of the app

enum Played {
    /// A pointer message to the window: which one, what comes with it, and where.
    Pointer(u32, usize, Pos2),
    Key(gpui::Keystroke),
}

/// One step of SHARECRAB_PREVIEW_INPUT as what the window gets.
fn preview_input(step: &str) -> Vec<Played> {
    use gpui::{Keystroke, Modifiers};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP};
    const LEFT: usize = 1;
    let (what, rest) = step.split_once(' ').unwrap_or((step, ""));
    let n: Vec<f32> = rest.split(',').filter_map(|v| v.trim().parse().ok()).collect();
    let nth = |i: usize| n.get(i).copied().unwrap_or(0.0);
    let (a, b) = (pos2(nth(0), nth(1)), pos2(nth(2), nth(3)));
    let moved = Played::Pointer(WM_MOUSEMOVE, 0, a);
    let press = |down, up, with| vec![Played::Pointer(WM_MOUSEMOVE, 0, a), Played::Pointer(down, with, a), Played::Pointer(up, with, a)];
    match what {
        "click" => press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0),
        "dclick" => press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0).into_iter().chain(press(WM_LBUTTONDOWN, WM_LBUTTONUP, 0)).collect(),
        "rclick" => press(WM_RBUTTONDOWN, WM_RBUTTONUP, 0),
        "back" => press(WM_XBUTTONDOWN, WM_XBUTTONUP, 1 << 16),
        "move" => vec![moved],
        "drag" => vec![
            moved,
            Played::Pointer(WM_LBUTTONDOWN, LEFT, a),
            Played::Pointer(WM_MOUSEMOVE, LEFT, a.lerp(b, 0.5)),
            Played::Pointer(WM_MOUSEMOVE, LEFT, b),
            Played::Pointer(WM_LBUTTONUP, 0, b),
        ],
        "wheel" => vec![moved, Played::Pointer(WM_MOUSEWHEEL, ((nth(2) * 120.0) as i16 as u16 as usize) << 16, a)],
        "key" => Keystroke::parse_with_os(rest.trim(), gpui::OperatingSystem::Windows).into_iter().map(Played::Key).collect(),
        "type" => rest.chars().map(|c| Played::Key(Keystroke { modifiers: Modifiers::default(), key: c.to_lowercase().to_string(), key_char: Some(c.to_string()) })).collect(),
        _ => Vec::new(),
    }
}

/// Send the window a pointer message as Windows would; the real pointer stays where it is.
fn point_at(hwnd: isize, what: u32, with: usize, at: Pos2, scale: f32) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL};
    let mut p = windows_sys::Win32::Foundation::POINT { x: (at.x * scale) as i32, y: (at.y * scale) as i32 };
    unsafe {
        // (The wheel's place is given on the screen, the others' inside the window.)
        if what == WM_MOUSEWHEEL {
            ClientToScreen(hwnd as _, &mut p);
        }
        PostMessageW(hwnd as _, what, with, ((p.y as i16 as u16 as isize) << 16) | p.x as i16 as u16 as isize);
    }
}

/// The inside of one of this program's windows as it's drawn (also off the screen).
fn client_picture(hwnd: isize) -> Option<image::RgbaImage> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let (mut r, mut o) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, POINT { x: 0, y: 0 });
    unsafe {
        GetClientRect(hwnd as _, &mut r);
        ClientToScreen(hwnd as _, &mut o);
    }
    crate::capture::print_window(hwnd as _, crate::capture::Rect { x: o.x, y: o.y, w: r.right, h: r.bottom }, false)
}

fn hide(hwnd: isize) {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE) };
}

// ------------------------------------------------------------- rows and cards

/// A line between groups of the menu.
fn separator() -> Div {
    div().flex_none().h(px(1.0)).my(px(5.0)).ml(px(6.0)).mr(px(8.0)).bg(pal().sep)
}

/// A row of the menu, at a place from 0 (top) to 1 (end), which gives its icon's colour; `more`
/// shows that it opens something beside it.
fn menu_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, more: bool) -> Stateful<Div> {
    let p = pal();
    row()
        .id(id)
        .relative()
        .flex_none()
        .w_full()
        .h(px(30.0))
        .pl(px(10.0))
        .pr(px(8.0))
        .gap(px(10.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .hover(move |d| d.bg(p.hover))
        .child(icon(i, 16.0, p.icon_at(at)))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label.to_string())))
        .children(more.then(|| icon("\u{E76C}", 10.0, p.weak)))
}

/// A menu row that opens a page; marked while that page is showing.
fn page_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, current: bool) -> Stateful<Div> {
    let p = pal();
    let r = reach(menu_row(id, at, i, label.trim_end_matches("..."), false));
    if current { r.bg(p.hover).child(div().absolute().left_0().top(px(7.0)).w(px(3.0)).h(px(16.0)).rounded(px(2.0)).bg(p.accent)) } else { r }
}

/// The size of the icons on cards: one of the sizes Windows' icon font is designed on (as Windows'
/// own settings cards use), so its lines fall on whole pixels.
const CARD_ICON: f32 = 20.0;
/// A card's rounding, the room between its parts, its title's size, and where controls under the
/// title start.
pub(crate) const CARD_ROUND: f32 = 6.0;
pub(crate) const CARD_GAP: f32 = 16.0;
pub(crate) const CARD_TITLE: f32 = 14.5;
pub(crate) const CARD_INDENT: f32 = 40.0;
/// A gallery tile's rounding.
const TILE_ROUND: f32 = 4.0;

pub(crate) fn card_box() -> Div {
    let p = pal();
    div().relative().flex_none().w_full().mb(px(CARD_ROUND)).px(px(CARD_GAP)).py(px(12.0)).rounded(px(CARD_ROUND)).bg(p.tile).border_1().border_color(p.sep)
}

pub(crate) fn card_head(i: &str, title: &str, sub: &str) -> Div {
    head(icon(i, CARD_ICON, pal().text).ml(px(2.0)), title, sub)
}

fn head(first: impl IntoElement, title: &str, sub: &str) -> Div {
    let lines = col().flex_1().min_w_0().gap(px(3.0)).child(text(title.to_string()).text_size(px(CARD_TITLE))).children((!sub.is_empty()).then(|| small(sub.to_string()).line_height(px(16.0))));
    row().flex_1().min_w_0().gap(px(18.0)).child(first).child(lines)
}

/// A card: an icon, a title with a line under it, and something on the right.
fn card(i: &str, title: &str, sub: &str, right: impl IntoElement) -> Div {
    setsearch::setting(title, sub, card_box().child(row().gap(px(CARD_GAP)).child(card_head(i, title, sub)).child(row().flex_none().child(right))))
}

/// One setting as a card with an On/Off switch on the right.
pub(crate) fn card_switch(id: &'static str, i: &str, title: &str, sub: &str, on: bool, set: impl Fn(bool, &mut Window, &mut Cx) + 'static) -> Div {
    card(i, title, sub, switch(id, on, set))
}

/// A card whose controls sit under its title (a row of buttons, a list of choices).
pub(crate) fn card_below(i: &str, title: &str, sub: &str, body: impl IntoElement) -> Div {
    setsearch::setting(title, sub, card_box().child(card_head(i, title, sub)).child(div().mt(px(8.0)).pl(px(CARD_INDENT)).child(body)))
}

/// A card that opens something when clicked (the arrow on the right says so).
fn link_card(id: &'static str, i: &str, title: &str, sub: &str, act: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
    let p = pal();
    reach(card(i, title, sub, icon("\u{E8A7}", 14.0, p.weak)).id(id)).cursor_pointer().hover(move |d| d.border_color(p.accent.gamma_multiply(0.6))).on_click(move |_, w, cx| act(w, cx))
}

// ------------------------------------------------------------- windows of their own

/// How a window of its own (the editor, a lone question) comes up.
#[derive(Clone, Copy, PartialEq)]
enum Comes {
    /// Straight in front of every other window, as when Windows opens something.
    InFront,
    /// Shown, but whatever is in use stays so (a game has the screen to itself).
    Behind,
    /// Off the screen, for pictures of the app.
    Aside,
}

// The windows on their way, by title.
thread_local!(static OPENING: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

/// The windows' titles; the uninstaller knows them by these.
pub fn editor_title() -> String {
    format!("{} editor", crate::APP_NAME)
}

pub fn after_capture_title() -> String {
    format!("After capture — {}", crate::APP_NAME)
}

pub const PIN_TITLE: &str = "Pinned picture";

/// Open a window of its own in the middle of the screen the pointer is on. Call it from
/// `cx.defer`: what it draws reads the app. Asked again while it's being opened, nothing more happens.
fn own_window<V: Render>(cx: &mut Cx, title: &str, (w, h): (f32, f32), least: Option<(f32, f32)>, comes: Comes, make: impl FnOnce(&mut Window, &mut Cx) -> Entity<V> + 'static) {
    let title = title.to_string();
    if OPENING.with_borrow(|o| o.contains(&title)) {
        return;
    }
    OPENING.with_borrow_mut(|o| o.push(title.clone()));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, gpui::size(px(w), px(h)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(title.clone().into()), ..Default::default() }),
        // Made hidden, then put in its place.
        focus: false,
        show: false,
        is_resizable: least.is_some(),
        is_minimizable: least.is_some(),
        window_min_size: least.map(|(w, h)| gpui::size(px(w), px(h))),
        ..Default::default()
    };
    let made = cx.open_window(options, |window, cx| {
        style_title_bar(hwnd_of(window), pal().dark);
        make(window, cx)
    });
    cx.spawn(async move |cx| {
        let made = made.await;
        OPENING.with_borrow_mut(|o| o.retain(|t| *t != title));
        let hwnd = match made {
            Ok(win) => match win.update(cx, |_, window, _| hwnd_of(window)) {
                Ok(hwnd) => hwnd,
                // It's closed already.
                Err(_) => return,
            },
            Err(e) => return crate::applog::line(&format!("Error: the window \"{title}\" couldn't be opened: {e}")),
        };
        // Placed here, where nothing of the app is in use: the window tells it of its new size.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
            crate::native::center_window_sized(hwnd as _, (w, h));
            match comes {
                Comes::InFront => raise_window(hwnd),
                Comes::Behind => drop(ShowWindow(hwnd as _, SW_SHOWNOACTIVATE)),
                Comes::Aside => show_aside(hwnd),
            }
        }
    })
    .detach();
}

/// Close a window of its own once it's done with what it's doing.
fn close_window(w: AnyWindowHandle, cx: &mut Cx) {
    cx.defer(move |cx| {
        let _ = w.update(cx, |_, window, _| window.remove_window());
    });
}

// ------------------------------------------------------------- the image editor

/// The editor's own window: the editor, and the question when it's left with unsaved edits.
struct EditorWindow {
    app: Entity<App>,
    focus: FocusHandle,
    _seen: [gpui::Subscription; 2],
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        begin_view(window);
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let app = self.app.clone();
        let (page, question) = app.update(cx, |app, cx| (app.editor_page(window, cx), app.leaving_view(cx)));
        sheet()
            .id("editor-window")
            .relative()
            .track_focus(&self.focus)
            // The question's keys come before the editor's.
            .capture_any_mouse_down(|_, _, _| mouse_used())
            .capture_key_down(move |e, w, cx| {
                if walk(e, w, cx) || !for_control(e, w, cx) && app.update(cx, |app, cx| app.leaving_key(e, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(div().size_full().pl(px(10.0)).pr(px(8.0)).pt(px(8.0)).pb(px(6.0)).child(page))
            .children(question)
    }
}

impl App {
    /// Open a picture in the editor's window, once what it draws is made in the background.
    fn open_editor(&mut self, mut ed: crate::editor::Editor, cx: &mut Context<Self>) {
        // Previews go on with the open editor at once.
        if self.shot.is_some() {
            return self.editor_ready(ed, cx);
        }
        self.opening += 1;
        let make = ed.drawn();
        let job = cx.background_spawn(async move { make() });
        cx.spawn(async move |this, cx| {
            ed.set_drawn(job.await);
            let _ = this.update(cx, |app, cx| {
                app.opening -= 1;
                app.editor_ready(ed, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// One with unsaved edits in the editor is asked about first; more pictures wait their turn.
    fn editor_ready(&mut self, ed: crate::editor::Editor, cx: &mut Context<Self>) {
        let busy = self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake());
        self.next_editors.push_back(ed);
        if busy {
            self.ask_leave(Leave::Next);
        } else {
            self.next_editor(cx);
        }
        // Previews (pictures of the app) show the editor inside the main window.
        if self.shot.is_some() {
            self.go_now(Page::Editor);
        } else {
            self.show_editor(cx);
        }
    }

    fn open_editor_file(&mut self, p: &Path, cx: &mut Context<Self>) {
        if self.shot.is_some() {
            return self.opened(p, crate::viewer::still(p), cx);
        }
        self.opening += 1;
        let path = p.to_path_buf();
        let used = tasks::InUse::start(p);
        let job = cx.background_spawn({
            let path = path.clone();
            async move { crate::viewer::still(&path) }
        });
        cx.spawn(async move |this, cx| {
            let img = job.await;
            let _ = this.update(cx, |app, cx| {
                app.opening -= 1;
                app.opened(&path, img, cx);
                cx.notify();
            });
            drop(used);
        })
        .detach();
    }

    fn opened(&mut self, p: &Path, img: Result<image::RgbaImage, String>, cx: &mut Context<Self>) {
        match img {
            // Kinds that can't hold the edited picture (an SVG): "Save" makes a new picture.
            Ok(img) => self.open_editor(crate::editor::Editor::new(img, saved_as(p).map(|_| p.to_path_buf()), None), cx),
            Err(e) => {
                self.toast(format!("Couldn't open the picture: {e}"), true);
                self.bring_to_front(cx);
            }
        }
    }

    fn put_editor(&mut self, mut ed: crate::editor::Editor, cx: &mut Context<Self>) {
        self.drop_editor(cx);
        let s = self.shared.settings();
        let load = |v: &[[u8; 4]]| v.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect::<Vec<_>>();
        ed.guides = s.editor_guides;
        ed.recent_colors = load(&s.editor_recent_colors);
        ed.favorite_colors = load(&s.editor_favorite_colors);
        let ed = cx.new(|_| ed);
        cx.subscribe(&ed, |app, ed, out, cx| {
            app.editor_says(&ed, out, cx);
            cx.notify();
        })
        .detach();
        self.editor = Some(ed);
    }

    /// The next waiting picture takes the editor. False: none waits.
    fn next_editor(&mut self, cx: &mut Context<Self>) -> bool {
        let next = self.next_editors.pop_front();
        next.map(|ed| self.put_editor(ed, cx)).is_some()
    }

    fn show_qr(&mut self, qr: QrView, cx: &mut Context<Self>) {
        if let Some(pic) = self.qr.replace(qr).and_then(|q| q.pic) {
            pic.free(cx);
        }
    }

    /// The editor goes, with its pictures on the graphics card.
    fn drop_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.editor.take() {
            old.update(cx, |ed, cx| ed.free(cx));
        }
    }

    /// Closed: the next picture opens in its window, or that goes too.
    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.leaving = None;
        if self.next_editor(cx) {
            return self.show_editor(cx);
        }
        self.drop_editor(cx);
        if let Some(w) = self.editor_window.take() {
            close_window(w, cx);
        }
    }

    /// The editor's window ("Sharecrab editor"), beside the main one under the same taskbar icon:
    /// made, or brought forward when it's open. It opens even while the main window sits in the
    /// tray. In front of everything; only a game that has the screen to itself (exclusive
    /// fullscreen, which switching away would knock out) keeps it.
    fn show_editor(&mut self, cx: &mut Context<Self>) {
        if self.shot.is_some() || self.editor.is_none() {
            return;
        }
        let app = cx.entity();
        let comes = if crate::gamecap::exclusive_fullscreen() { Comes::Behind } else { Comes::InFront };
        cx.defer(move |cx| {
            if let Some(w) = app.read(cx).editor_window {
                if comes == Comes::InFront {
                    let _ = w.update(cx, |_, window, _| raise_window(hwnd_of(window)));
                }
                return;
            }
            let owner = app.clone();
            own_window(cx, &editor_title(), (1180.0, 800.0), Some((640.0, 420.0)), comes, move |window, cx| {
                let app = owner.clone();
                let me = window.window_handle();
                // Closed again while its window was being made.
                if app.read(cx).editor.is_none() {
                    close_window(me, cx);
                }
                app.update(cx, |app, _| app.editor_window = app.editor.is_some().then_some(me));
                window.on_window_should_close(cx, move |_, cx| app.update(cx, |app, cx| app.editor_closing(cx)));
                cx.new(|cx| EditorWindow {
                    focus: cx.focus_handle(),
                    _seen: [cx.observe(&owner, |_, _, cx| cx.notify()), cx.on_focus_lost(window, |_: &mut EditorWindow, window, cx| cx.defer_in(window, |view, window, cx| {
                        window.focus(&view.focus, cx);
                        cx.notify();
                    }))],
                    app: owner,
                })
            });
        });
    }

    /// The editor window's close button: closing it with changes that aren't saved asks first.
    fn editor_closing(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.leaving.is_some() || self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake()) {
            if self.leaving.is_none() {
                self.ask_leave(Leave::Close);
            }
            return false;
        }
        if self.next_editor(cx) {
            return false;
        }
        self.drop_editor(cx);
        self.leaving = None;
        self.editor_window = None;
        true
    }

    fn editor_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(ed) = self.editor.clone() else {
            let open = App::on(cx, |_, _, cx| {
                ask(cx, || rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file(), |app, f, cx| app.open_editor_file(&f, cx));
            });
            return col()
                .items_start()
                .child(weak("No picture is open. Right-click a picture and choose \"Edit\", or use Tools › Open in image editor."))
                .child(btn("Open a picture…").click(open))
                .into_any_element();
        };
        // The model can be chosen while a picture is open.
        let s = self.shared.settings();
        ed.update(cx, |ed, _| ed.bg_model = (!s.bg_model.trim().is_empty()).then(|| (PathBuf::from(s.bg_model.trim()), s.bg_gpu)));
        let title = ed.read(cx).title();
        div().flex().flex_col().size_full().min_h_0().gap(px(4.0)).child(weak(title).flex_none()).child(div().flex_1().min_h_0().w_full().child(ed)).into_any_element()
    }

    /// What was chosen in the editor.
    fn editor_says(&mut self, ed: &Entity<crate::editor::Editor>, out: &crate::editor::Outcome, cx: &mut Context<Self>) {
        use crate::editor::Outcome;
        match out {
            Outcome::Remember => {
                let (guides, recent, favorite) = {
                    let e = ed.read(cx);
                    let bytes = |v: &[Color32]| v.iter().map(|c| c.to_srgba_unmultiplied()).collect::<Vec<_>>();
                    (e.guides, bytes(&e.recent_colors), bytes(&e.favorite_colors))
                };
                self.edit(cx, |s| {
                    s.editor_guides = guides;
                    s.editor_recent_colors = recent;
                    s.editor_favorite_colors = favorite;
                });
            }
            // Closing with edits that aren't saved: asked first.
            Outcome::Close if ed.read(cx).at_stake() => self.ask_leave(Leave::Close),
            out => {
                // Closed (saved, or Close without changes): its window goes.
                if !self.editor_outcome(ed, out, cx) {
                    self.close_editor(cx);
                }
            }
        }
    }

    /// Do what was chosen in the editor. Returns whether the editor stays open.
    fn editor_outcome(&mut self, ed: &Entity<crate::editor::Editor>, out: &crate::editor::Outcome, cx: &mut Context<Self>) -> bool {
        use crate::editor::Outcome;
        match out {
            Outcome::Done(img) => {
                let (pending, source, edited, original) = {
                    let e = ed.read(cx);
                    (e.pending.clone(), e.source.clone(), e.unsaved(), e.is_original(img))
                };
                if let Some(mut p) = pending {
                    // (Not `edited`: that's no longer so once a copy was saved or uploaded.)
                    p.info.edited = !original;
                    // A new capture: now run the rest of the after-capture steps with the drawing in it.
                    self.finish_capture(p, img.clone(), edited);
                    false
                } else if let Some(path) = source {
                    let quality = self.shared.settings().jpeg_quality;
                    crate::squeeze::forget(&path);
                    let saved = self.change_picture(&path, || save_picture(img, &path, quality));
                    self.wake_reader();
                    match saved {
                        Ok(bytes) => {
                            // (One file can be in the history more than once.)
                            let name = tasks::one_name(&path);
                            for it in self.items.iter_mut().filter(|i| tasks::one_name(Path::new(&i.path)) == name) {
                                self.thumbs.forget(&it.path, cx);
                                it.bytes = bytes;
                                it.width = img.width();
                                it.height = img.height();
                                history::append(it);
                            }
                            self.tidy_thumbs(cx);
                            // The edited picture is the one on the clipboard now.
                            let copied = tasks::copy_image(img).is_ok();
                            self.toast(format!("Saved {}{}", path.display(), if copied { " and copied" } else { "" }), false);
                            false
                        }
                        Err(error) => {
                            self.still_in_editor(&tasks::Trouble { path, error }, cx);
                            true
                        }
                    }
                } else {
                    // A picture from no file: saved as a new one.
                    !self.save_edited(img, cx)
                }
            }
            Outcome::SaveCopy(img) => {
                if self.save_edited(img, cx) {
                    ed.update(cx, |ed, _| ed.mark_saved());
                }
                true
            }
            Outcome::Copy(img) => {
                match tasks::copy_image(img) {
                    Ok(()) => self.toast("Copied to clipboard", false),
                    Err(e) => self.toast(e, true),
                }
                true
            }
            Outcome::Upload(img) => {
                match self.save_new_picture(img, as_it_is("Edited")) {
                    Ok((item, says)) => {
                        if let Some(s) = says {
                            self.toast(s, true);
                        }
                        ed.update(cx, |ed, _| ed.mark_saved());
                        tasks::start_upload(self.shared.clone(), item);
                    }
                    Err(t) => self.still_in_editor(&t, cx),
                }
                true
            }
            Outcome::Pin(img) => {
                self.add_pin(img.clone(), cx);
                true
            }
            Outcome::Remember => true,
            Outcome::Close => false,
        }
    }

    /// Save the edited picture as a new one and copy it. Returns whether it was saved.
    fn save_edited(&mut self, img: &image::RgbaImage, cx: &mut Context<Self>) -> bool {
        match self.save_new_picture(img, as_it_is("Edited")) {
            Ok((item, says)) => {
                let copied = tasks::copy_image(img).is_ok();
                let wrong = says.is_some();
                self.toast(says.unwrap_or_else(|| format!("Saved as {}{}", item.file_name(), if copied { " and copied" } else { "" })), wrong);
                true
            }
            Err(t) => {
                self.still_in_editor(&t, cx);
                false
            }
        }
    }

    /// The editor's picture couldn't be saved: it stays there.
    fn still_in_editor(&mut self, t: &tasks::Trouble, cx: &mut Context<Self>) {
        let n = tasks::NotSaved::new(t, &self.shared.settings(), "The picture is still open in the editor: save it again when there's room.", tasks::Held::Nothing);
        if n.full {
            self.not_saved(*n, cx);
        } else {
            self.toast(n.says, true);
        }
    }

    /// A capture that waited in the editor: the rest of its after-capture steps, with this picture.
    /// `edited`: drawn on in the editor; it's then always saved, so it's in the gallery.
    fn finish_capture(&self, p: crate::editor::Pending, img: image::RgbaImage, edited: bool) {
        let shared = self.shared.clone();
        let mut steps = p.steps.clone().unwrap_or_else(|| tasks::Steps::from(&shared.settings()));
        if edited {
            steps.save = true;
        }
        tasks::after_saves(move || {
            tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, steps);
        });
    }

    /// The editor has edits that aren't saved and is being left: two buttons, Discard and Save.
    /// Enter or Ctrl+S saves, D discards; Esc or a click beside it stays in the editor.
    fn leaving_view(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let next = matches!(self.leaving.as_ref()?, Leave::Next).then_some(self.next_editors.len()).unwrap_or(0);
        let Some(ed) = self.editor.as_ref() else {
            self.leaving = None;
            return None;
        };
        let ed = ed.read(cx);
        let (title, mut body, no, yes) = match (ed.pending.is_some(), ed.unsaved()) {
            (true, true) => (
                "Keep your edits on this capture?",
                "Discarding the edits still finishes the capture, as it was taken.".to_string(),
                "Discard edits",
                "Save with edits",
            ),
            (true, false) => ("Finish this capture?", "The capture in the editor isn't finished yet.".to_string(), "Discard capture", "Save capture"),
            (false, _) => ("Save your changes?", format!("{} has changes that aren't saved yet.", ed.title()), "Discard changes", "Save changes"),
        };
        match next {
            0 => {}
            1 => body.push_str(" Another picture opens after."),
            n => body.push_str(&format!(" {n} more pictures open after.")),
        }
        let stay = App::on(cx, |app, _, _| app.stay_in_editor());
        let answer = App::with(cx, |app, k: usize, _, cx| app.leave_editor(k == 1, cx));
        Some(over("leave-editor", 440.0, stay, col().child(ask_head("\u{E74E}", title, body)).child(ask_buttons(&[(no, false), (yes, true)], answer))).into_any_element())
    }

    /// The question's keys. Returns whether one is open (the editor then gets none of them).
    fn leaving_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.leaving.is_none() || self.editor.is_none() {
            return false;
        }
        let k = &e.keystroke;
        // Alt+F4 is Windows'.
        if k.modifiers.alt {
            return false;
        }
        if !e.is_held {
            match k.key.as_str() {
                "enter" => self.leave_editor(true, cx),
                "s" if k.modifiers.control => self.leave_editor(true, cx),
                "d" if !k.modifiers.control => self.leave_editor(false, cx),
                "escape" => self.stay_in_editor(),
                _ => {}
            }
        }
        cx.notify();
        true
    }

    /// Not with another picture waiting: that one needs an answer.
    fn stay_in_editor(&mut self) {
        if !matches!(self.leaving, Some(Leave::Next)) {
            self.leaving = None;
        }
    }

    fn leave_editor(&mut self, save: bool, cx: &mut Context<Self>) {
        let (Some(leave), Some(ed)) = (self.leaving.take(), self.editor.clone()) else { return };
        if save {
            // As it is before the typed text is put in: whether it was edited is asked of it later.
            let img = ed.update(cx, |ed, _| ed.finish());
            if self.editor_outcome(&ed, &crate::editor::Outcome::Done(img), cx) {
                // Not saved (the reason is shown): stay, still asking when a picture waits.
                if matches!(leave, Leave::Next) {
                    self.ask_leave(leave);
                }
                return;
            }
        } else {
            // Left as it was: a waiting capture goes on without the edits.
            let e = ed.read(cx);
            if let (Some(p), true) = (e.pending.clone(), e.unsaved()) {
                self.finish_capture(p, e.original_image(), false);
            }
        }
        match leave {
            Leave::Close | Leave::Next => self.close_editor(cx),
            Leave::Quit | Leave::Install => {
                self.drop_editor(cx);
                self.leave_all(leave, cx);
            }
        }
    }

    /// Go on to `Quit` or `Install` when no picture in the editor or waiting for it is at stake.
    fn leave_all(&mut self, to: Leave, cx: &mut Context<Self>) {
        // A picture that's still being opened: a moment later it can be asked about.
        if self.opening > 0 {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let _ = this.update(cx, |app, cx| app.leave_all(to, cx));
            })
            .detach();
            return;
        }
        // It keeps Sharecrab open until it's saved or discarded. (A recording is saved already.)
        if self.holds() {
            if let Some(w) = self.waiting.as_mut() {
                w.then = Some(to);
            }
            self.reopen_waiting(cx);
            return;
        }
        self.close_waiting(cx);
        let waits = if !self.reviews.is_empty() || !self.after_view.is_empty() {
            "A capture still waits for your choice in its window."
        } else if self.import.as_ref().is_some_and(|i| i.running) {
            "Your ShareX setup is still being brought over."
        } else {
            ""
        };
        if !waits.is_empty() {
            self.toast(waits, true);
            self.bring_to_front(cx);
            return;
        }
        while !self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake()) {
            if !self.next_editor(cx) {
                self.close_editor(cx);
                return if matches!(to, Leave::Quit) { self.quit(cx) } else { self.install_now(cx) };
            }
        }
        self.ask_leave(to);
        self.show_editor(cx);
    }

    /// Asked to end by Windows or the setup, with no time for questions: the pictures at stake are saved.
    fn save_all(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.waiting.take() {
            w.files.into_iter().for_each(|f| (f.rest)());
            for (img, pending) in w.captures {
                self.save_at_exit(img, pending, cx);
            }
        }
        let unanswered: Vec<_> = self.reviews.drain(..).chain(self.after_view.drain(..).map(|v| (Arc::new(v.img), v.pending))).collect();
        for (img, pending) in unanswered {
            self.save_at_exit(Arc::unwrap_or_clone(img), pending, cx);
        }
        loop {
            if let Some(ed) = self.editor.clone().filter(|e| e.read(cx).at_stake()) {
                let (img, mut pending) = ed.update(cx, |ed, _| (ed.finish(), ed.pending.clone().unwrap_or_else(|| as_it_is(""))));
                pending.info.edited = !ed.read(cx).is_original(&img);
                self.save_at_exit(img, crate::editor::Pending { source: "Edited".into(), ..pending }, cx);
            }
            if !self.next_editor(cx) {
                return self.close_editor(cx);
            }
        }
    }

    /// Save a picture while Sharecrab ends. When no folder takes it, it waits in the window (see
    /// `end`).
    fn save_at_exit(&mut self, img: image::RgbaImage, pending: crate::editor::Pending, cx: &mut Context<Self>) {
        let s = self.shared.settings();
        match self.save_new_picture(&img, pending.clone()) {
            Ok((_, None)) => {}
            Ok((_, Some(says))) => self.say_at_next_start(says, cx),
            Err(t) => {
                let size = img.as_raw().len() as u64;
                self.not_saved(*tasks::NotSaved::new(&t, &s, "", tasks::Held::Capture(Box::new((img, crate::editor::Pending { steps: as_it_is("").steps, ..pending })), size)), cx);
            }
        }
    }

    fn say_at_next_start(&mut self, says: String, cx: &mut Context<Self>) {
        crate::applog::line(&format!("Error: {says}"));
        self.edit(cx, |s| s.at_next_start.push(says));
    }

    /// Save a picture as a new capture in the screenshots folder and add it to the history. With
    /// what to say when that folder didn't take it and another one did.
    fn save_new_picture(&mut self, img: &image::RgbaImage, taken: crate::editor::Pending) -> Result<(Item, Option<String>), tasks::Trouble> {
        let s = self.shared.settings();
        let (bytes, ext) = tasks::encode(img, &s).map_err(|e| tasks::Trouble { path: s.screenshots_root(), error: std::io::Error::other(e) })?;
        let info = crate::naming::NameInfo { width: img.width(), height: img.height(), ..taken.info };
        let path = tasks::new_path(&s, &info, taken.window, ext);
        let (path, wrong) = tasks::keep(path, &bytes, &tasks::other_folders(), false)?;
        let says = wrong.map(|t| format!("{} {}", t.says(&s), tasks::is_in(&path)));
        let item = Item {
            id: history::new_id(),
            kind: Kind::Image,
            path: path.to_string_lossy().into_owned(),
            time: crate::naming::now().text(),
            unix: crate::naming::unix_time(),
            url: String::new(),
            uploads: Vec::new(),
            source: taken.source,
            width: img.width(),
            height: img.height(),
            bytes: bytes.len() as u64,
            window: info.window(),
        };
        history::append(&item);
        self.keep_window(&item);
        self.items.insert(0, item.clone());
        Ok((item, says))
    }
}

/// The switch of the search in pictures didn't work.
fn text_trouble(on: bool, e: &std::io::Error) -> String {
    match on {
        true => format!("The text in pictures can't be searched: {e}"),
        false => format!("The text that was read in pictures may still be on this PC: {e}. Turn \"Search text in pictures\" on and off again."),
    }
}

/// The format an edited picture is saved over this file in; None: that kind can't hold one.
fn saved_as(path: &Path) -> Option<image::ImageFormat> {
    use image::ImageFormat::*;
    let format = image::ImageFormat::from_path(path).ok()?;
    matches!(format, Png | Jpeg | WebP | Bmp | Tiff | Tga | Qoi).then_some(format)
}

/// Save a picture over a file, in that file's format. Returns the new size in bytes. The file is
/// only touched once the new picture is ready.
fn save_picture(img: &image::RgbaImage, path: &Path, jpeg_quality: u8) -> std::io::Result<u64> {
    let format = saved_as(path).ok_or_else(|| std::io::Error::other("this kind of file can't be saved"))?;
    let bytes = if format == image::ImageFormat::Jpeg {
        tasks::jpeg_bytes(img, jpeg_quality).map_err(std::io::Error::other)?
    } else {
        let mut bytes = std::io::Cursor::new(Vec::new());
        img.write_to(&mut bytes, format).map_err(std::io::Error::other)?;
        bytes.into_inner()
    };
    tasks::write_whole(path, &bytes)?;
    Ok(bytes.len() as u64)
}

/// The About page says "GPL-3.0": the licence in Cargo.toml must stay version 3 only.
#[cfg(test)]
#[test]
fn about_names_the_licence() {
    assert_eq!(env!("CARGO_PKG_LICENSE"), "GPL-3.0-only");
}

/// Every kind offered for saving over really works.
#[cfg(test)]
#[test]
fn edited_pictures_are_saved_over() {
    let img = image::RgbaImage::from_pixel(300, 20, image::Rgba([9, 8, 7, 200]));
    let file = |ext: &str| std::env::temp_dir().join(format!("sharecrab-save-{}.{ext}", std::process::id()));
    for ext in crate::associations::IMAGES {
        let p = file(ext);
        std::fs::write(&p, "before").unwrap();
        match saved_as(&p) {
            Some(_) => {
                assert!(save_picture(&img, &p, 90).is_ok(), "{ext}");
                assert_eq!(crate::viewer::still(&p).unwrap().dimensions(), (300, 20), "{ext}");
            }
            None => {
                assert!(save_picture(&img, &p, 90).is_err());
                assert_eq!(std::fs::read(&p).unwrap(), b"before", "{ext}");
            }
        }
        let _ = std::fs::remove_file(&p);
    }
    assert!(saved_as(&file("jfif")).is_some() && saved_as(&file("svg")).is_none());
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

pub fn human_size(b: u64) -> String {
    let b = b as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} GB", b / 1024.0 / 1024.0 / 1024.0)
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{b} B")
    }
}

/// A made-up new version, for the pictures of the update question.
fn sample_update() -> crate::updates::Release {
    let notes = "## What's new\n\n**Gallery**\n\n- Right-click a picture and choose **Edit** to open it in the image editor, with everything that was in the viewer.\n- Short one.\n  - Under it, with `code`.\n1. First.\n\n## Changes since v0.1.4\n\n- Sharecrab v0.1.5 ([0123abc](https://example.invalid/commit))\n\nEverything I changed: https://example.invalid/compare/v0.1.4...v0.1.5\n\nSHA256: 69F8F7F8FEFADA2BF4BEA15B3D92FADBCB8DE84A5D1DBC839FF9007E86B195B1";
    crate::updates::Release { version: "0.1.5".into(), page: String::new(), setup: Some("https://example.invalid/Sharecrab-Setup.exe".into()), checksum: None, notes: notes.into(), prerelease: false, published: String::new(), sha256: None }
}

/// "Bring over your ShareX setup?" with what was found and what to take.
struct ImportPrompt {
    found: crate::sharex_import::Found,
    choices: crate::sharex_import::Choices,
    running: bool,
    /// Asked by itself at start (offers "Don't ask again").
    automatic: bool,
}

/// A QR code shown for a link or typed text.
struct QrView {
    text: String,
    shown_for: String,
    img: Option<image::RgbaImage>,
    pic: Option<Pic>,
    editable: bool,
}

impl QrView {
    fn new(text: String, editable: bool) -> QrView {
        QrView { text, shown_for: String::from("\u{0}"), img: None, pic: None, editable }
    }
}

/// A red line over the page that something is done with.
fn strip(id: &'static str, says: String, act: impl Fn(&mut Window, &mut gpui::App) + 'static) -> impl IntoElement {
    reach(row().id(id).relative())
        .flex_none()
        .h(px(34.0))
        .px(px(12.0))
        .mr(px(8.0))
        .mb(px(8.0))
        .rounded(px(6.0))
        .bg(Color32::from_rgb(0xB3, 0x26, 0x1E))
        .text_color(Color32::WHITE)
        .cursor_pointer()
        .child("●")
        .child(says)
        .on_click(move |_, w, cx| act(w, cx))
}

/// Said at the next start (after the reason) when there was no room until the end.
const LOST: &str = "A capture was lost when Sharecrab had to close.";

/// What couldn't be saved.
struct Waiting {
    full: bool,
    folder: PathBuf,
    says: String,
    /// They are only here, with the steps that are left.
    captures: Vec<(image::RgbaImage, crate::editor::Pending)>,
    /// What `captures` need on the drive.
    size: u64,
    /// Recordings that had no room for more.
    files: Vec<Partial>,
    /// The question is open (else a line over the page leads back to it).
    open: bool,
    /// The window was brought forward for it.
    shown: bool,
    /// Where Sharecrab was going: on when it's answered.
    then: Option<Leave>,
}

struct Partial {
    files: Vec<(PathBuf, Option<u64>)>,
    rest: Box<dyn FnOnce() + Send>,
}

/// The steps for a picture that is only to be saved.
fn as_it_is(source: &str) -> crate::editor::Pending {
    let steps = tasks::Steps { save: true, ..Default::default() };
    crate::editor::Pending { info: Default::default(), window: false, source: source.into(), steps: Some(steps) }
}

/// The after-capture window's capture.
struct AfterView {
    img: image::RgbaImage,
    pending: crate::editor::Pending,
}

/// What goes when something is deleted.
#[derive(Clone, Copy, PartialEq)]
enum Gone {
    /// The file on this PC.
    File,
    /// Its uploads.
    Online,
    /// Its line in the history.
    Entry,
}

/// The after-upload window's file and link.
struct AfterUploadView {
    item: Item,
    url: String,
}

/// Old pictures on their way to the new screenshots folder.
struct Moving {
    control: Arc<movefiles::Control>,
    from: Vec<PathBuf>,
    to: PathBuf,
}

/// The app, for a file mover.
struct Holding<'a> {
    app: &'a mut App,
    /// The gallery's pictures of these paths aren't needed any more.
    old: Vec<String>,
}

impl movefiles::Held for Holding<'_> {
    fn items(&mut self) -> &mut Vec<Item> {
        &mut self.app.items
    }

    fn asks_about(&self, file: &Path) -> bool {
        let (app, name) = (&self.app, tasks::one_name(file));
        let same = |p: &str| tasks::one_name(Path::new(p)) == name;
        // (An import of a ShareX setup changes the history's paths itself.)
        app.import.as_ref().is_some_and(|i| i.running)
            || app.before_view.iter().any(|v| same(&v.item.path))
            || app.deleting.as_ref().is_some_and(|(_, i)| same(&i.path))
            || app.waiting.iter().flat_map(|w| &w.files).flat_map(|f| &f.files).any(|(p, _)| tasks::one_name(p) == name)
    }

    fn moved(&mut self, old: &Path, new: &Path) {
        if let Some(v) = self.app.after_upload.as_mut().filter(|v| tasks::one_name(Path::new(&v.item.path)) == tasks::one_name(old)) {
            v.item.path = new.to_string_lossy().into_owned();
        }
        self.old.push(old.to_string_lossy().into_owned());
    }
}

/// The before-upload window's file.
struct BeforeView {
    item: Item,
    delete: bool,
}

/// The clipboard upload's preview.
struct ClipView {
    content: tasks::ClipContent,
    /// A text as it's shown, and what's said about it: counted once, it can be very long.
    text: (String, String),
}

impl ClipView {
    fn new(content: tasks::ClipContent) -> ClipView {
        let text = match &content {
            tasks::ClipContent::Text(t) => (t.chars().take(50_000).collect(), format!("Text · {} characters · {} lines · uploaded as a .txt file", t.chars().count(), t.lines().count().max(1))),
            _ => Default::default(),
        };
        ClipView { content, text }
    }
}

/// Where uploads go now, in words.
fn self_dest(shared: &Arc<Shared>) -> String {
    let s = shared.settings();
    s.service.short().to_string()
}

/// The text read from a picture, shown for copying.
struct OcrView {
    title: &'static str,
    text: String,
    copied: bool,
    link: usize,
}

// ------------------------------------------------------------- taking hotkeys back

/// Who holds the keys Sharecrab couldn't register, as far as can be told.
#[derive(Clone, Default)]
struct Takeover {
    /// Windows' Snipping Tool owns Print Screen.
    snipping: bool,
    /// The original ShareX is running (it registers the same keys).
    sharex: bool,
    /// "Take them over" was already tried once.
    tried: bool,
}

impl Takeover {
    fn detect(problems: &[String], tried: bool) -> Takeover {
        let prtsc = problems.iter().any(|p| p.contains("Print Screen"));
        Takeover { snipping: prtsc && snipping_uses_print_screen(), sharex: sharex_running(), tried }
    }
}

#[cfg(windows)]
fn hidden_output(program: &str, args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(0x08000000)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Where Windows 11 keeps the Print Screen → Snipping Tool switch, and the page that shows it.
const PRINT_SCREEN_SETTING: &str = "Accessibility > Keyboard > Use the Print screen key to open screen capture";
const PRINT_SCREEN_SETTING_PAGE: &str = "ms-settings:easeofaccess-keyboard";

#[cfg(windows)]
fn snipping_uses_print_screen() -> bool {
    // On Windows 11 the Snipping Tool takes Print Screen unless this is set to 0.
    !crate::autostart::print_screen_is_free()
}

#[cfg(windows)]
fn sharex_running() -> bool {
    hidden_output("tasklist", &["/FI", "IMAGENAME eq ShareX.exe", "/NH"]).to_ascii_lowercase().contains("sharex.exe")
}

#[cfg(not(windows))]
fn snipping_uses_print_screen() -> bool {
    false
}

#[cfg(not(windows))]
fn sharex_running() -> bool {
    false
}

/// Free the keys: switch off the Snipping Tool's Print Screen key, close the original ShareX,
/// then register Sharecrab's hotkeys again. The result comes back as a HotkeyProblems event.
fn take_over_hotkeys(snipping: bool, sharex: bool) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        if snipping {
            crate::autostart::set_print_screen_free(true);
        }
        if sharex {
            let _ = hidden_output("taskkill", &["/IM", "ShareX.exe"]);
            std::thread::sleep(Duration::from_millis(1500));
            if sharex_running() {
                let _ = hidden_output("taskkill", &["/F", "/IM", "ShareX.exe"]);
            }
        }
        std::thread::sleep(Duration::from_millis(800));
        crate::native::reload_hotkeys();
    });
    #[cfg(not(windows))]
    let _ = (snipping, sharex);
}

/// Colour the window's title bar to match the theme (Windows 10/11).
pub fn style_title_bar(hwnd: isize, dark: bool) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        if hwnd == 0 {
            return;
        }
        let p = palette(dark, theme());
        let on: i32 = p.dark as i32;
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20
        DwmSetWindowAttribute(hwnd as _, 20, &on as *const i32 as _, 4);
        crate::native::show_logo(hwnd);
        // COLORREF is 0x00BBGGRR. DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36.
        let caption: u32 = (p.bg.b() as u32) << 16 | (p.bg.g() as u32) << 8 | p.bg.r() as u32;
        let text: u32 = (p.text.b() as u32) << 16 | (p.text.g() as u32) << 8 | p.text.r() as u32;
        DwmSetWindowAttribute(hwnd as _, 35, &caption as *const u32 as _, 4);
        DwmSetWindowAttribute(hwnd as _, 36, &text as *const u32 as _, 4);
    }
    #[cfg(not(windows))]
    let _ = (hwnd, dark);
}

/// Show a window that was opened hidden, with this much room inside (at 100 %), in the middle of the
/// screen the pointer is on. Not while the app is in use: the window wouldn't hear of its new size.
#[cfg(windows)]
pub fn show_sized(hwnd: isize, size: (f32, f32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOW};
    unsafe {
        crate::native::center_window_sized(hwnd as _, size);
        ShowWindow(hwnd as _, SW_SHOW);
    }
}

/// Bring one of this program's windows to the front (restored if minimised) and give it the focus.
#[cfg(windows)]
pub fn raise_window(hwnd: isize) {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
    };
    unsafe {
        let h = hwnd as _;
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        // Windows only lets the program in use bring a window forward. Joining its input for a
        // moment makes this one count as in use, as when Windows itself opens something.
        let me = GetCurrentThreadId();
        let front = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        let joined = front != 0 && front != me && AttachThreadInput(me, front, 1) != 0;
        // Above every window, then back among them (so it doesn't stay pinned on top).
        SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        BringWindowToTop(h);
        SetForegroundWindow(h);
        SetFocus(h);
        if joined {
            AttachThreadInput(me, front, 0);
        }
    }
}

/// The lone update window's title (Sharecrab's own window is "Sharecrab").
pub const UPDATE_TITLE: &str = if cfg!(debug_assertions) { "DevSharecrab update" } else { "Sharecrab update" };

/// What each choice of "When an update is found" does (settings::UPDATE_WHEN), said under it.
const UPDATE_WHEN_TEXT: [&str; 4] = [
    "Only a dot on the tray icon.",
    "A Windows notification.",
    "Downloads, then tells you. You choose when to install.",
    "Installs unseen. Never during a recording. Tells you when you next open Sharecrab or start Windows.",
];

impl App {
    /// This copy installs updates by itself ("Update silently in the background" on, the installed release).
    fn updates_itself(&self) -> bool {
        let s = self.shared.settings();
        let failed = s.update_failed.is_some() && s.update_failed == self.offered();
        self.shot.is_none() && s.auto_install_update && !failed && crate::updates::can_self_update()
    }

    /// A capture is only in this window, because no folder takes it.
    fn holds(&self) -> bool {
        self.waiting.as_ref().is_some_and(|w| !w.captures.is_empty())
    }

    /// A folder couldn't take a capture or a recording. One question for all of them, and what isn't
    /// saved waits here until there's room.
    fn not_saved(&mut self, n: tasks::NotSaved, cx: &mut Context<Self>) {
        let nothing = matches!(n.held, tasks::Held::Nothing);
        if nothing && self.quitting {
            return self.say_at_next_start(n.says, cx);
        }
        // Another folder took it: asked about once while this one is full, or not at all when the
        // folder just isn't there.
        if nothing && (!n.full || self.waiting.is_some() || self.full_told.as_ref() == Some(&n.folder)) {
            return self.fail(n.says);
        }
        let w = self.waiting.get_or_insert_with(|| Waiting { full: true, folder: PathBuf::new(), says: String::new(), captures: Vec::new(), size: 0, files: Vec::new(), open: false, shown: false, then: None });
        (w.full, w.folder, w.says) = (n.full, n.folder, n.says);
        match n.held {
            tasks::Held::Nothing => {}
            tasks::Held::Capture(c, size) => {
                // A series would fill the memory instead.
                if c.1.source == tasks::AUTO && crate::native::auto_capture_on() {
                    crate::native::run(Action::AutoCapture, false);
                }
                w.captures.push(*c);
                w.size += size;
            }
            tasks::Held::Recording { files, rest } => w.files.push(Partial { files, rest }),
        }
        w.open = true;
        w.shown &= visible(self.hwnd);
        // (On the way out `end` shows it.)
        if !self.quitting {
            self.show_waiting(cx);
        }
        self.look_for_room(cx);
        cx.notify();
    }

    /// Bring the question forward, once. Never over a fullscreen game or a capture: it waits.
    fn show_waiting(&mut self, cx: &Cx) {
        let Some(w) = self.waiting.as_mut().filter(|w| w.open && !w.shown) else { return };
        if crate::native::busy() || crate::gamecap::fullscreen_foreground().is_some() {
            return;
        }
        w.shown = true;
        self.bring_to_front(cx);
    }

    fn reopen_waiting(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.waiting.as_mut() {
            (w.open, w.shown) = (true, false);
        }
        self.show_waiting(cx);
        cx.notify();
    }

    /// The question is closed: captures go on waiting, a recording is kept as it is.
    fn close_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.as_mut() else { return };
        (w.open, w.then) = (false, None);
        w.files.drain(..).for_each(|f| (f.rest)());
        if w.captures.is_empty() {
            self.full_told = w.full.then(|| w.folder.clone());
            self.waiting = None;
        }
        cx.notify();
    }

    /// Every few seconds, for as long as something waits.
    fn look_for_room(&mut self, cx: &mut Context<Self>) {
        if self.waiting.as_ref().is_none_or(|w| w.captures.is_empty() && w.files.is_empty()) || std::mem::replace(&mut self.looking_for_room, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let asked = this.update(cx, |app, _| {
                let w = app.waiting.as_ref().filter(|w| !w.captures.is_empty() || !w.files.is_empty());
                app.looking_for_room = w.is_some();
                w.map(|w| (w.folder.clone(), if w.files.is_empty() { w.size } else { 0 }, !w.captures.is_empty()))
            });
            let Ok(Some((folder, size, other))) = asked else { break };
            let room = cx.background_executor().spawn(async move { tasks::takes(&folder, size) || other && tasks::other_folders().iter().any(|f| tasks::takes(f, size)) }).await;
            if room && this.update(cx, |app, cx| app.save_waiting(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    /// There's room, or another folder: what waited is saved, with the steps that were left.
    fn save_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.take() else { return };
        w.files.into_iter().for_each(|f| (f.rest)());
        if w.captures.is_empty() {
            return self.answered(w.then, cx);
        }
        let (shared, then) = (self.shared.clone(), w.then);
        let (tx, saved) = std::sync::mpsc::channel();
        tasks::spawn(move || {
            let done = w.captures.into_iter().map(|(img, p)| tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, p.steps.unwrap_or_default())).filter(|saved| *saved).count();
            match done {
                0 => {}
                1 => shared.send(Event::Status("Your capture is saved now.".into())),
                n => shared.send(Event::Status(format!("Your {n} captures are saved now."))),
            }
            let _ = tx.send(());
        });
        in_background(cx, move || saved.recv().ok(), move |app, (), cx| {
            app.handle_events(cx);
            // It didn't work after all: it's asked about again, and Exit waits for that.
            match app.waiting.as_mut().filter(|w| !w.captures.is_empty()) {
                Some(w) if !app.quitting => w.then = then,
                _ => app.answered(then, cx),
            }
        });
    }

    /// Another screenshots folder ("": Sharecrab's own). Then it's asked whether earlier captures move too.
    fn change_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        let before = self.shared.settings().screenshots_root();
        self.edit(cx, |s| s.screenshots_folder = folder);
        self.full_told = None;
        let leaves = self.waiting.as_ref().is_some_and(|w| w.then.is_some());
        self.save_waiting(cx);
        if !leaves {
            self.folder_changed(before, cx);
        }
    }

    /// The screenshots folder was another one before: its pictures can move along.
    fn folder_changed(&mut self, before: PathBuf, cx: &mut Context<Self>) {
        let to = self.shared.settings().screenshots_root();
        if before == to {
            return;
        }
        if !self.move_from.contains(&before) {
            self.move_from.push(before);
        }
        match &self.moving {
            // It ends first, unless its folder is the chosen one again.
            Some(m) => m.control.stop.store(m.to != to, std::sync::atomic::Ordering::Relaxed),
            None => self.ask_to_move(cx),
        }
    }

    /// "Move your old pictures too?", when there are any.
    fn ask_to_move(&mut self, cx: &mut Context<Self>) {
        self.move_asked = None;
        let (mut from, to) = (self.move_from.clone(), self.shared.settings().screenshots_root());
        let items = self.items.clone();
        let look = move || {
            from.retain(|f| !movefiles::same_place(f, &to));
            Some((movefiles::look_over(&movefiles::lying_in(&items, &from, &to), &to), from, to))
        };
        in_background(cx, look, |app, (found, from, to), _| {
            // (Changed again meanwhile.)
            if app.quitting || app.moving.is_some() || app.shared.settings().screenshots_root() != to {
                return;
            }
            if found.files == 0 {
                return app.move_from.clear();
            }
            match found.too_little {
                Some((needed, free)) => app.toast(format!("Your old pictures stay where they are. To move them, the new folder needs {} and has {} free.", human_size(needed), human_size(free)), true),
                None => app.move_asked = Some((from, to, found)),
            }
        });
    }

    fn start_move(&mut self, from: Vec<PathBuf>, to: PathBuf) {
        if self.moving.is_some() {
            return;
        }
        let data = settings::data_dir();
        let alone = match crate::native::alone() {
            Ok(a) => a,
            // (The question stays, to try again.)
            Err(other) => return self.toast(format!("Close {other} first."), true),
        };
        self.move_asked = None;
        // One that waited for its drive.
        let mut held = Holding { app: self, old: Vec::new() };
        if let Repaired::Waits(why) = movefiles::repair(&mut held, &data, &to) {
            return self.fail(why);
        }
        self.move_from.clear();
        let control = Arc::new(movefiles::Control::default());
        self.moving = Some(Moving { control: control.clone(), from: from.clone(), to: to.clone() });
        let (ask, end) = (self.shared.clone(), self.shared.clone());
        let mover = movefiles::Mover {
            from,
            to,
            data,
            control,
            ask: Box::new(move |job| ask.send(Event::Move(job))),
            #[cfg(test)]
            copy: false,
        };
        tasks::spawn(move || {
            let report = mover.run();
            drop(alone);
            end.send(Event::MoveEnded(report));
        });
    }

    fn move_ended(&mut self, r: movefiles::Report, cx: &mut Context<Self>) {
        let was = self.moving.take();
        // (No names of folders in the log.)
        crate::applog::line(&format!("Moved {} files to the new folder; {} in use, {} not moved{}", r.moved, r.in_use, r.failed, if r.early.is_some() { ", ended early" } else { "" }));
        self.look_for_files(cx);
        let changed = !self.move_from.is_empty();
        match r.says() {
            Some(_) if matches!(r.early, Some(movefiles::Early::Gone(_))) && movefiles::was_told(&settings::data_dir()) => {}
            Some((says, true)) => self.fail(says),
            // (Stopped for another folder: the next question says enough.)
            Some((says, false)) if !changed || r.early.is_none() => self.toast(says, false),
            _ => {}
        }
        // What is still in this one's old folders is asked about with the next folder, unless a click on
        // Stop said no to that.
        let left = r.early.as_ref().is_some_and(|e| changed || *e != movefiles::Early::Stopped);
        for f in was.filter(|_| left).into_iter().flat_map(|m| m.from) {
            if !self.move_from.contains(&f) {
                self.move_from.push(f);
            }
        }
        if changed {
            self.ask_to_move(cx);
        }
    }

    /// "Discard": all that waits goes, also what there is of a recording, and nothing follows.
    fn discard_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.take() else { return };
        for (file, id) in w.files.into_iter().flat_map(|f| f.files) {
            match self.change_picture(&file, || std::fs::remove_file(&file)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => self.toast(format!("Couldn't delete {}: {e}", file.display()), true),
                _ => id.into_iter().for_each(|id| self.remove_item(id, cx)),
            }
        }
        self.answered(w.then, cx);
    }

    /// Nothing waits any more: on with Exit, if that was asked.
    fn answered(&mut self, then: Option<Leave>, cx: &mut Context<Self>) {
        if self.quitting {
            self.edit(cx, |s| s.at_next_start.retain(|t| !t.ends_with(LOST)));
            hide(self.hwnd);
            self.end(cx);
        } else if let Some(to) = then {
            self.leave_all(to, cx);
        }
        cx.notify();
    }

    /// Something didn't work: said in the window, or as a Windows notification.
    fn fail(&mut self, says: String) {
        self.failure = Some(says.clone());
        self.toast(says, true);
        self.tell_failure();
    }

    /// What went wrong while the window isn't there to say it: a Windows notification, unless those
    /// are off. Never over a fullscreen game: it waits until that's gone.
    fn tell_failure(&mut self) {
        let shown = visible(self.hwnd) && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(self.hwnd as _) } == 0;
        if shown || !self.shared.settings().show_notification {
            self.failure = None;
        // (During a capture the window can be away for a moment.)
        } else if self.failure.is_some() && !crate::native::busy() && crate::gamecap::fullscreen_foreground().is_none() {
            let says = self.failure.take().unwrap_or_default();
            // The same again and again, as by auto capture: once a minute.
            if !self.failure_told.as_ref().is_some_and(|(told, at)| *told == says && at.elapsed().as_secs() < 60) {
                crate::native::failure(&says);
                self.failure_told = Some((says, Instant::now()));
            }
        }
    }

    /// A downloaded update waiting, and Sharecrab updating by itself: installed now if nothing is
    /// going on that it would show on (its window in the tray, no recording, no editor, question or
    /// pinned picture open); otherwise looked at again in a minute.
    fn silent_update(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.update_ready.clone() else { return };
        // Started once: the setup is already replacing this copy.
        if self.update_started || !self.updates_itself() || self.update_downloading {
            return;
        }
        let busy = visible(self.hwnd)
            || self.recording
            || tasks::working()
            || crate::native::busy()
            || self.editor.is_some()
            || self.opening > 0
            || OPENING.with_borrow(|o| !o.is_empty())
            || self.leaving.is_some()
            || self.waiting.is_some()
            || self.move_asked.is_some()
            || !self.reviews.is_empty()
            || !self.after_view.is_empty()
            || !self.before_view.is_empty()
            || !self.pins.is_empty()
            // Another window of its own, as the viewer's.
            || cx.windows().len() > 1
            // A video or GIF, or an edit of one being saved, in a program of its own.
            || crate::updates::held(crate::viewer::OPEN);
        // (A game in front is fine: the install shows nothing and Sharecrab starts again hidden.)
        if busy {
            return;
        }
        // Said the next time the window opens; then the setup replaces this copy and starts
        // the new one in the tray.
        self.edit(cx, |s| s.update_installed = Some(v.clone()));
        if crate::updates::apply_pending(true) {
            self.update_started = true;
            // (The setup asks this copy to end. When it can't install, this one just stays.)
            crate::applog::line(&format!("Updating by itself to {v}"));
        } else {
            // Not installed: no "What's new" waits for it.
            self.edit(cx, |s| s.update_installed = None);
            self.update_ready = None;
            self.update = None;
        }
    }

    /// Once the window is open after an update, "Sharecrab is updated" is said there.
    fn look_for_installed(&mut self) {
        if self.installed_note.is_some() || self.shot.is_some() || !visible(self.hwnd) {
            return;
        }
        let Some(v) = self.shared.settings.lock().ok().and_then(|mut s| s.update_installed.take()) else { return };
        self.shared.settings().save();
        // (The setup may have been stopped before it was done.)
        if !crate::updates::newer(&v, &crate::updates::shown_version()) {
            self.installed_note = Some(v);
        }
    }

    /// The version the update window offers, when there's one to offer.
    fn offered(&self) -> Option<String> {
        match (&self.update_ready, &self.update) {
            (Some(v), _) => Some(v.clone()),
            (None, Some(r)) if r.setup.is_some() => Some(r.version.clone()),
            _ => None,
        }
    }

    /// Install the new version: the downloaded one, or download it first. Sharecrab restarts with it,
    /// where its window is now.
    fn install_update(&mut self, cx: &mut Context<Self>) {
        if crate::updates::held(crate::viewer::OPEN) {
            // The update would stop an open video: it's closed first, and asks if an edit isn't saved.
            if !std::mem::replace(&mut self.closing_videos, true) {
                in_background(cx, || Some(crate::install::close_videos()), |app, closed, cx| {
                    app.closing_videos = false;
                    if closed {
                        app.install_update(cx);
                    } else {
                        app.toast("A video is still open: the update would stop it.", true);
                    }
                });
            }
            return;
        }
        let place = crate::native::place_of(self.hwnd);
        self.edit(cx, |s| s.after_update_window = place);
        self.leave_all(Leave::Install, cx);
        cx.notify();
    }

    fn install_now(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        if !crate::updates::can_self_update() {
            self.update_hidden = true;
            let Some(r) = self.update.clone().filter(|r| r.setup.is_some()) else { return };
            if cfg!(debug_assertions) {
                self.toast("The test build doesn't update: the setup would change the installed Sharecrab.", false);
            } else {
                // Not the installed copy (one run from elsewhere): its setup opens.
                std::thread::spawn(move || match crate::updates::download_and_run(&r) {
                    Ok(()) => shared.send(tasks::Event::Status("The new version's setup is open.".into())),
                    Err(e) => shared.send(tasks::Event::Failed(format!("Couldn't download the update: {e}"))),
                });
            }
            return;
        }
        let Some(version) = self.offered() else { return };
        let download = if self.update_ready.is_some() { None } else { self.update.clone().filter(|r| r.setup.is_some()) };
        // Sharecrab's window closes. The update card shows the download, then the new version's setup
        // shows the install on a card in the same place, closes this copy and starts the new one.
        self.update_downloading = true;
        self.update_hidden = false;
        hide(self.hwnd);
        self.open_update_window(cx);
        std::thread::spawn(move || {
            if let Some(r) = download {
                if let Err(e) = crate::updates::download(&r, &crate::updates::folder()) {
                    return shared.send(tasks::Event::UpdateFailed(format!("Couldn't download the update: {e}")));
                }
            }
            if let Ok(mut v) = dialogs::UPDATE_INSTALLING.lock() {
                *v = Some(version.clone());
            }
            if !crate::updates::apply_pending(false) {
                return shared.send(tasks::Event::UpdateFailed("Couldn't start the update.".into()));
            }
            if let Ok(mut s) = shared.settings.lock() {
                s.update_installed = Some(version);
                s.save();
            }
            // The setup closes this copy once its card is up. Still here long after: the setup stopped
            // before that, and this copy stays, with its window back.
            std::thread::sleep(Duration::from_secs(30));
            // (Or this copy is still finishing its work.)
            while crate::updates::held(crate::updates::FINISHING) {
                std::thread::sleep(Duration::from_secs(1));
            }
            if let Ok(mut s) = shared.settings.lock() {
                s.update_installed = None;
                s.save();
            }
            crate::updates::stopped();
            shared.send(tasks::Event::UpdateFailed("The update didn't go through. Sharecrab keeps the version it has.".into()));
        });
    }

    /// Show the update window now when nothing fullscreen is in front (a game keeps its screen;
    /// the notification and the tray dot tell instead): on its own when Sharecrab is in the tray,
    /// else inside the app, brought forward.
    fn show_update_window(&mut self, cx: &mut Context<Self>) {
        self.update_hidden = false;
        if crate::gamecap::fullscreen_foreground().is_some() {
            return;
        }
        if visible(self.hwnd) {
            if let Some(w) = self.update_window.take() {
                close_window(w, cx);
            }
            self.bring_to_front(cx);
        } else if self.offered().is_some() {
            self.open_update_window(cx);
        }
    }
}

/// The GPUI window runs its own event loop. Only a bounded preview goes over
/// the anonymous pipe. The host retains the original and executes the steps.
#[cfg(windows)]
pub(crate) mod capture_review {
    use super::hwnd_of;
    use crate::icons::{lit, pal, set_theme, Fitted, Room};
    use crate::tasks::Steps;
    use gpui::{
        div, img, prelude::*, px, rgb, size, App, Context, ObjectFit,
        StyledImage, Window, WindowOptions,
    };
    use image::{Frame, RgbaImage};
    use std::io::{self, Read, Write};
    use std::process::{Command, Stdio};

    const MAX: u32 = 1600;
    const APPROVED: i32 = 0x51a0_0000;
    const MASK: i32 = (1 << 20) - 1;

    fn encode(steps: &Steps) -> i32 {
        let mut copy = steps.clone();
        copy.rows()
            .into_iter()
            .enumerate()
            .fold(APPROVED, |mask, (i, (_, v))| mask | (i32::from(*v) << i))
    }
    fn decode(code: i32) -> Option<Steps> {
        if code & !MASK != APPROVED {
            return None;
        }
        let mut steps = Steps::default();
        for (i, (_, v)) in steps.rows().into_iter().enumerate() {
            *v = code & (1 << i) != 0;
        }
        Some(steps)
    }

    fn send(
        mut writer: impl Write,
        original: &RgbaImage,
        steps: &Steps,
        dark: bool,
    ) -> io::Result<()> {
        let (w, h) = original.dimensions();
        let scaled;
        let preview = if w.max(h) > MAX {
            let fit =
                |x: u32| ((u64::from(x) * u64::from(MAX) / u64::from(w.max(h))) as u32).max(1);
            scaled = crate::imgtools::Shrink::default().make(original, (w, h), (fit(w), fit(h)));
            scaled.as_ref().ok_or(io::ErrorKind::InvalidData)?
        } else {
            original
        };
        for n in [
            w,
            h,
            preview.width(),
            preview.height(),
            encode(steps) as u32,
            u32::from(dark),
        ] {
            writer.write_all(&n.to_le_bytes())?;
        }
        writer.write_all(preview.as_raw())
    }

    fn read(mut reader: impl Read) -> Option<Review> {
        let mut next = || {
            let mut bytes = [0; 4];
            reader.read_exact(&mut bytes).ok()?;
            Some(u32::from_le_bytes(bytes))
        };
        let (w, h, pw, ph) = (next()?, next()?, next()?, next()?);
        if pw == 0 || ph == 0 || pw > w.min(MAX) || ph > h.min(MAX) {
            return None;
        }
        let steps = decode(next()? as i32)?;
        let dark = next()? != 0;
        let mut raw = vec![0; (pw * ph * 4) as usize];
        reader.read_exact(&mut raw).ok()?;
        for p in raw.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let frame = Frame::new(RgbaImage::from_raw(pw, ph, raw)?);
        Some(Review {
            image: Fitted::new(crate::icons::frames_to_show(vec![frame]), &Room::default()),
            room: Room::default(),
            w,
            h,
            steps,
            dark,
        })
    }

    pub fn ask(original: &RgbaImage, steps: &Steps, dark: bool) -> io::Result<Option<Steps>> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--capture-review")
            .stdin(Stdio::piped())
            .spawn()?;
        let result = send(child.stdin.take().unwrap(), original, steps, dark);
        let status = child.wait()?;
        result?;
        match status.code() {
            Some(0) => Ok(None),
            Some(code) if decode(code).is_some() => Ok(decode(code)),
            _ => Err(io::Error::other("The GPUI preview could not open.")),
        }
    }

    struct Review {
        image: Fitted,
        room: Room,
        w: u32,
        h: u32,
        steps: Steps,
        dark: bool,
    }
    impl Render for Review {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = pal();
            if !self.image.fits(&self.room) {
                let new = Fitted::new(self.image.full.clone(), &self.room);
                let _ = window.drop_image(std::mem::replace(&mut self.image, new).drawn().clone());
            }
            let view = cx.weak_entity();
            let measure = self.room.measure(move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
            let mut groups = div().id("steps").flex_1().min_h_0().overflow_y_scroll();
            let mut items = self.steps.clone();
            let enabled = items.rows().iter().filter(|(_, on)| **on).count();
            let labels = items.rows();
            for (title, indices) in [
                ("Picture", &[0usize, 1, 2, 4, 5][..]),
                ("Files", &[6, 7, 8, 9, 13][..]),
                ("Clipboard", &[3, 10, 11, 12][..]),
                ("Analysis", &[14, 15, 16][..]),
                ("Sharing", &[17, 18, 19][..]),
            ] {
                let mut grid = div().flex().flex_wrap().w_full().mb_2();
                for &i in indices {
                    let (name, on) = (&labels[i].0, *labels[i].1);
                    let tick = div()
                        .flex_none()
                        .size(px(16.))
                        .rounded_sm()
                        .border_1()
                        .border_color(if on { p.accent } else { p.weak })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| {
                            d.child(div().rounded_sm().size(px(10.)).bg(p.accent))
                        });
                    let cell = div()
                        .id(("step", i))
                        .cursor_pointer()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .bg(if on { p.select } else { p.tile })
                        .hover(move |d| d.bg(if on { lit(p.select, p.text) } else { p.tile_hover }))
                        .child(tick)
                        .child(*name)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            *view.steps.rows()[i].1 ^= true;
                            cx.notify();
                        }));
                    grid = grid.child(div().w(gpui::relative(0.5)).p(px(2.)).child(cell));
                }
                groups = groups
                    .child(div().text_color(p.weak).mb_1().child(title))
                    .child(grid);
            }
            let image = div()
                .flex()
                .flex_col()
                .w(gpui::relative(0.37))
                .h_full()
                .gap_2()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .bg(p.field)
                        .rounded_lg()
                        .overflow_hidden()
                        .child(measure)
                        .child(
                            img(self.image.drawn().clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .text_color(p.weak)
                        .child(format!("{} × {} pixels", self.w, self.h)),
                );
            let mut footer = div().flex().items_center().gap_2().child(
                div()
                    .flex_1()
                    .text_color(p.weak)
                    .child(format!("{enabled} selected for this capture")),
            );
            if self.steps.upload && self.steps.delete_after {
                footer = footer.child(
                    div()
                        .text_color(rgb(if p.dark { 0xffb792 } else { 0xa33c00 }))
                        .child("Deletes local file after upload"),
                );
            }
            for (label, confirm) in [("Cancel", false), ("Continue", true)] {
                footer = footer.child(
                    div()
                        .id(label)
                        .cursor_pointer()
                        .rounded_md()
                        .px_4()
                        .py_2()
                        .bg(if confirm { p.accent } else { p.button })
                        .when(confirm, |d| d.text_color(p.on_accent()))
                        .hover(move |d| d.bg(if confirm { lit(p.accent, p.on_accent()) } else { p.button_hover }))
                        .child(label)
                        .on_click(cx.listener(move |view, _, window, _| {
                            if confirm {
                                std::process::exit(encode(&view.steps));
                            }
                            window.remove_window();
                        })),
                );
            }
            div()
                .size_full()
                .flex()
                .flex_col()
                .p_5()
                .gap_3()
                .font_family("Segoe UI")
                .text_size(px(14.))
                .bg(p.bg)
                .text_color(p.text)
                .child(div().text_size(px(23.)).child("After capture"))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap_4()
                        .child(image)
                        .child(groups),
                )
                .child(footer)
        }
    }

    pub fn run() {
        let Some(review) = read(io::stdin().lock()) else {
            std::process::exit(2)
        };
        crate::icons::run(move |cx: &mut App| {
            set_theme(review.dark);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let options = WindowOptions {
                show: false,
                focus: false,
                window_min_size: Some(size(px(740.), px(430.))),
                ..Default::default()
            };
            let made = cx.open_window(options, move |window, cx| {
                crate::ui::style_title_bar(hwnd_of(window), pal().dark);
                window.set_window_title(&super::after_capture_title());
                cx.new(|_| review)
            });
            cx.spawn(async move |cx| {
                let Ok(made) = made.await else { std::process::exit(2) };
                if let Ok(hwnd) = made.update(cx, |_, window, _| hwnd_of(window)) {
                    crate::ui::show_sized(hwnd, (980., 660.));
                }
            })
            .detach();
        });
    }

    // Run in the packaged executable, including its Windows GUI subsystem.
    pub fn check_input() -> i32 {
        let Some(mut view) = read(io::stdin().lock()) else {
            return 2;
        };
        if view.w == 2
            && view.h == 3
            && view.dark
            && view.steps.rows().into_iter().all(|(_, flag)| *flag)
            && view
                .image
                .full
                .as_bytes(0)
                .is_some_and(|data| data[..4] == [30, 20, 10, 255])
        {
            42
        } else {
            3
        }
    }

    fn check_pipe(original: &RgbaImage, steps: &Steps) -> io::Result<bool> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--check-review-input")
            .stdin(Stdio::piped())
            .spawn()?;
        let sent = send(child.stdin.take().unwrap(), original, steps, true);
        let status = child.wait()?;
        sent?;
        Ok(status.code() == Some(42))
    }

    pub fn self_check() -> bool {
        let mut steps = Steps::default();
        for i in 0..20 {
            *steps.rows()[i].1 = true;
            if decode(encode(&steps)) != Some(steps.clone()) {
                return false;
            }
        }
        let mut bytes = Vec::new();
        let original = RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255]));
        check_pipe(&original, &steps).unwrap_or(false)
            && send(&mut bytes, &original, &steps, true).is_ok()
            && read(bytes.as_slice()).is_some_and(|view| {
                view.w == 2
                    && view.h == 3
                    && view.steps == steps
                    && view
                        .image
                        .full
                        .as_bytes(0)
                        .is_some_and(|data| data[..4] == [30, 20, 10, 255])
            })
            && read(&bytes[..bytes.len() - 1]).is_none()
            && [0, 1, 2, -1].into_iter().all(|code| decode(code).is_none())
    }
}

mod gallerypick;
mod parts;
pub use gallerypick::Picking;
use parts::{bar_button, page_bar, under_bar, with_length};
pub(crate) use parts::{action_row, file_line, preview};

mod home {
    //! The menu, the gallery, the history and the messages in the corner.

    use super::*;
    use crate::thumbs::Thumb;

    /// Where the gallery and the history were scrolled to, and what's pressed.
    #[derive(Default)]
    pub(super) struct Seen {
        gallery: gpui::UniformListScrollHandle,
        history: gpui::UniformListScrollHandle,
        /// How far Settings went sideways.
        pub(super) sideways: gpui::ScrollHandle,
        /// How far down each part of Settings is.
        pub(super) down: [gpui::ScrollHandle; super::SETTINGS.len()],
        pressed: Option<Pos2>,
        /// The capture whose right-click menu is open: it says nothing beside it.
        menu: Option<u64>,
    }

    /// The history's columns (the link gets the rest), and how narrow it gets before it scrolls sideways.
    const HISTORY_COLS: [f32; 4] = [135.0, 230.0, 45.0, 70.0];
    const HISTORY_LEAST: f32 = 780.0;

    type Lines = fn(&mut App, &mut Context<App>) -> Vec<Mi>;

    /// A row of the menu that opens lines beside it, made when they're shown.
    fn opens(cx: &Context<App>, at: f32, icon: &str, label: &'static str, lines: Lines) -> Popup {
        let this = cx.weak_entity();
        popup(label, menu_row("row", at, icon, label, true), move |_, cx| {
            let lines = this.update(cx, lines).unwrap_or_default();
            div().min_w(px(220.0)).child(Menu(lines)).into_any_element()
        })
        .full()
        .beside()
    }

    /// A line of a menu that does something to the app.
    fn line(cx: &Context<App>, label: impl Into<String>, f: impl Fn(&mut App, &mut Context<App>) + 'static) -> Mi {
        mi(label, App::on(cx, move |app, _, cx| f(app, cx)))
    }

    /// A line that runs one of Sharecrab's actions.
    fn runs(cx: &Context<App>, label: &str, a: Action) -> Mi {
        line(cx, label, move |app, _| app.run(a))
    }

    /// A setting to tick; the menu stays open.
    fn box_line(cx: &Context<App>, label: &'static str, on: bool, set: fn(&mut Settings, bool)) -> Mi {
        Mi::Any(check(label, on, label, App::put(cx, set)).into_any_element())
    }

    /// Ask for a picture file, then go on with it.
    pub(super) fn pick_picture(cx: &mut Context<App>, then: fn(&mut App, &Path, &mut Context<App>)) {
        ask(cx, || rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file(), move |app, f, cx| then(app, &f, cx));
    }

    impl App {
        // ------------------------------------------------------------- left menu

        pub(super) fn menu(&mut self, s: &Settings, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            let page = |at: f32, to: Page, icon: &str, label: &'static str, here: bool| {
                let go = App::on(cx, move |app, _, _| {
                    if !here {
                        app.go(to);
                    }
                });
                page_row(label, at, icon, label, here).on_click(move |_, w, cx| go(w, cx))
            };
            let dir = s.screenshots_root();
            let at = |row: u8| row as f32 / 13.0;
            let rows = div()
                .flex()
                .flex_col()
                // Over the room kept for the scroll bar.
                .mr(px(-12.0))
                .child(page(at(0), Page::Home, Page::Home.icon(), Page::Home.title(), self.page == Page::Home))
                .child(page(at(1), Page::History, Page::History.icon(), "History", self.page == Page::History))
                .child(separator())
                .child(opens(cx, at(2), "\u{E722}", "Capture", App::capture_menu))
                .child(opens(cx, at(3), "\u{E898}", "Upload", App::upload_menu))
                .child(opens(cx, at(4), "\u{E945}", "Workflows", App::workflow_menu))
                .child(opens(cx, at(5), "\u{E90F}", "Tools", App::tools_menu))
                .child(separator())
                .child(opens(cx, at(6), "\u{E8B9}", "After capture tasks", App::after_capture_menu))
                .child(opens(cx, at(7), "\u{E753}", "After upload tasks", App::after_upload_menu))
                .child(opens(cx, at(8), "\u{E774}", "Destinations", App::destinations_menu))
                .child(reach(menu_row("folder", at(9), "\u{E8B7}", "Screenshots folder...", false)).on_click(move |_, _, _| {
                    let _ = std::fs::create_dir_all(&dir);
                    tasks::open_path(&dir);
                }))
                .child(page(at(10), Page::Stats, "\u{E9D2}", "Stats...", self.page == Page::Stats))
                .child(separator())
                .child(opens(cx, at(11), "\u{EBE8}", "Debug", App::debug_menu))
                // Settings and About in the last group, beside Debug.
                .child(page(at(12), Page::AppSettings, "\u{E713}", "Settings...", in_settings(self.page) && self.page != Page::About))
                .child(page(at(13), Page::About, "\u{E946}", "About...", self.page == Page::About));
            scroll("menu", rows).into_any_element()
        }

        fn after_capture_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let s = self.shared.settings();
            let thumbnail = row()
                .child(check("thumbnail", s.save_thumbnail, "Save a thumbnail too, width", App::put(cx, |s, v| s.save_thumbnail = v)))
                .child(num("thumbnail-width", s.thumbnail_width as f64, 16.0..=4000.0, App::put(cx, |s, v| s.thumbnail_width = v as u32)).suffix(" px").enabled(s.save_thumbnail).boxed());
            vec![
                box_line(cx, "Show the quick task menu (choose each time)", s.quick_task_menu, |s, v| s.quick_task_menu = v),
                box_line(cx, "Show the after-capture window", s.after_capture_window, |s, v| s.after_capture_window = v),
                box_line(cx, "Beautify", s.beautify_image, |s, v| s.beautify_image = v),
                box_line(cx, "Add image effect", s.add_effects, |s, v| s.add_effects = v),
                Mi::Line,
                box_line(cx, "Copy image to clipboard", s.copy_image, |s, v| s.copy_image = v),
                box_line(cx, "Save image to file", s.save_image, |s, v| s.save_image = v),
                box_line(cx, "Upload image to host", s.upload_image, |s, v| s.upload_image = v),
                box_line(cx, "Copy file path to clipboard", s.copy_file_path, |s, v| s.copy_file_path = v),
                box_line(cx, "Show file in folder", s.open_folder, |s, v| s.open_folder = v),
                box_line(cx, "Copy file to clipboard", s.copy_file, |s, v| s.copy_file = v),
                Mi::Any(thumbnail.into_any_element()),
                box_line(cx, "Save with a \"Save as\" dialog", s.save_as_dialog, |s, v| s.save_as_dialog = v),
                box_line(cx, "Open in image editor", s.open_editor, |s, v| s.open_editor = v),
                box_line(cx, "Pin to screen", s.pin_to_screen, |s, v| s.pin_to_screen = v),
                box_line(cx, "Print", s.print_image, |s, v| s.print_image = v),
                box_line(cx, "Run other programs (actions)", s.run_actions, |s, v| s.run_actions = v),
                box_line(cx, "Copy folder path to clipboard", s.copy_folder_path, |s, v| s.copy_folder_path = v),
                box_line(cx, "Analyse the picture (AI)", s.analyze_image, |s, v| s.analyze_image = v),
                box_line(cx, "Scan for QR codes", s.scan_qr, |s, v| s.scan_qr = v),
                box_line(cx, "Read the text (OCR)", s.do_ocr, |s, v| s.do_ocr = v),
                box_line(cx, "Ask before uploading", s.before_upload_window, |s, v| s.before_upload_window = v),
                box_line(cx, "Delete the file after uploading", s.delete_after_upload, |s, v| s.delete_after_upload = v),
                Mi::Head("Beautify, effect and actions: Settings › After capture".into()),
                Mi::Line,
                box_line(cx, "Play capture sound", s.play_sound, |s, v| s.play_sound = v),
                Mi::Line,
                box_line(cx, "Show a notification", s.show_notification, |s, v| s.show_notification = v),
            ]
        }

        fn after_upload_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            use settings::ShareService;
            let s = self.shared.settings();
            let services = ShareService::ALL.into_iter().map(|v| tick(v.label(), s.share_service == v, App::put(cx, move |s, _| s.share_service = v))).collect();
            let mut out = vec![
                box_line(cx, "Copy URL to clipboard", s.copy_url, |s, v| s.copy_url = v),
                box_line(cx, "Open URL", s.open_url, |s, v| s.open_url = v),
                box_line(cx, "Shorten URL (is.gd)", s.shorten_url, |s, v| s.shorten_url = v),
                box_line(cx, "Show QR code", s.show_qr, |s, v| s.show_qr = v),
                box_line(cx, "Show the after-upload window", s.after_upload_window, |s, v| s.after_upload_window = v),
                box_line(cx, "Share the link with", s.share_url, |s, v| s.share_url = v),
                sub(s.share_service.label(), services),
            ];
            if s.share_service == ShareService::Custom {
                out.push(Mi::Any(field("share-custom", s.share_custom, App::put(cx, |s, v| s.share_custom = v)).hint("https://example.com/share?u={url}").width(260.0).into_any_element()));
            }
            if s.share_service == ShareService::Pushbullet {
                out.push(Mi::Any(field("pushbullet", s.pushbullet_token, App::put(cx, |s, v| s.pushbullet_token = v)).password().hint("Pushbullet access token").width(260.0).into_any_element()));
            }
            out
        }

        fn destinations_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            use settings::Service;
            let s = self.shared.settings();
            let mut out = vec![tick("Keep on this computer only", !s.upload_image, App::put(cx, |s, _| s.upload_image = false)), Mi::Line, Mi::Head("Upload every capture to:".into())];
            for svc in Service::ALL {
                let label = if svc == Service::Custom && !s.uploader.request_url.is_empty() { format!("Custom uploader: {}", s.uploader.name) } else { svc.label().to_string() };
                let needs_setup = (svc == Service::Imgur && s.imgur_client_id.trim().is_empty() && !s.imgur_unofficial) || (svc == Service::Custom && s.uploader.request_url.trim().is_empty());
                let choose = line(cx, label, move |app, cx| {
                    app.edit(cx, |s| {
                        s.service = svc;
                        s.upload_image = true;
                    });
                    if needs_setup {
                        app.go(Page::Destinations);
                    }
                });
                out.push(choose.chosen(s.upload_image && s.service == svc));
            }
            out.extend([Mi::Line, line(cx, "Destination settings…", |app, _| app.go(Page::Destinations))]);
            out
        }

        fn debug_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let mut out = Vec::new();
            // Only in the test build (DevSharecrab): not part of what's published.
            if cfg!(debug_assertions) {
                out.push(line(cx, "Compare with ShareX…", |app, _| app.go(Page::Compare)));
            }
            out.extend([
                line(cx, "Open data folder", |_, _| {
                    let d = settings::data_dir();
                    let _ = std::fs::create_dir_all(&d);
                    tasks::open_path(&d);
                }),
                line(cx, "Open settings file", |app, _| {
                    app.shared.settings().save();
                    tasks::show_in_folder(&Settings::path());
                }),
                Mi::Line,
                line(cx, "Copy a debug report", |app, _| {
                    app.copy(&crate::applog::report(&app.shared.settings()), "Debug report copied: paste it into your message.");
                })
                .hint("Version, Windows, screens, the settings that matter (no keys, passwords or folders) and the log's last lines, ready to paste into a message or a GitHub issue."),
                line(cx, "Save a debug report\u{2026}", |_, cx| {
                    let name = format!("Sharecrab-debug-report-{}.txt", crate::naming::now().text().get(..10).unwrap_or("now"));
                    ask(
                        cx,
                        move || rfd::FileDialog::new().set_file_name(&name).add_filter("Text", &["txt"]).save_file(),
                        |app, f, _| match std::fs::write(&f, crate::applog::report(&app.shared.settings())) {
                            Ok(()) => tasks::show_in_folder(&f),
                            Err(e) => app.toast(format!("Couldn't save the report: {e}"), true),
                        },
                    );
                }),
                line(cx, "Open the log file", |_, _| {
                    let p = crate::applog::path();
                    if p.is_file() {
                        tasks::show_in_folder(&p);
                    } else {
                        let _ = std::fs::create_dir_all(crate::applog::folder());
                        tasks::open_path(&crate::applog::folder());
                    }
                }),
                Mi::Line,
                line(cx, "Re-register hotkeys", |_, _| crate::native::reload_hotkeys()),
            ]);
            out
        }

        fn capture_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let mut out = vec![
                runs(cx, "\u{E7F4}  Fullscreen", Action::Fullscreen),
                runs(cx, "🗔  Active window", Action::ActiveWindow),
                runs(cx, "\u{E977}  Active monitor", Action::ActiveMonitor),
                runs(cx, "\u{F407}  Region", Action::Region),
                runs(cx, "\u{F407}  Region on the live screen", Action::RegionLive),
                runs(cx, "\u{E777}  Last region", Action::LastRegion),
                runs(cx, "\u{E9A6}  Fixed region", Action::CustomRegion),
                runs(cx, "\u{EC8F}  Scrolling capture", Action::ScrollingCapture),
                runs(cx, "\u{E8D2}  Text (OCR)", Action::Ocr),
            ];
            let mut windows: Vec<Mi> = crate::capture::window_list()
                .into_iter()
                .map(|(hwnd, title)| {
                    let shown = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "…" } else { title.clone() };
                    mi(shown, move |_, _| crate::native::run_window(hwnd)).hint(title)
                })
                .collect();
            if windows.is_empty() {
                windows.push(Mi::Head("No windows".into()));
            }
            out.push(sub("🗔  Window", windows));
            let auto = if self.auto_capture { "⏹  Stop auto capture" } else { "\u{E823}  Auto capture" };
            out.extend([runs(cx, auto, Action::AutoCapture).hint("A capture every few seconds (Settings › Capture)"), Mi::Line]);
            if self.recording {
                out.push(runs(cx, "⏹  Stop screen recording", Action::StopRecording));
            } else {
                out.extend([
                    runs(cx, "🎥  Screen recording", Action::RecordVideo),
                    runs(cx, "\u{E8B2}  Screen recording (GIF)", Action::RecordGif),
                    runs(cx, "🗔  Record the active window", Action::RecordActiveWindow).hint("The window that was in front before this menu, without picking an area"),
                ]);
            }
            let now = self.shared.settings().capture_delay_secs;
            let delays = [0.0f32, 1.0, 2.0, 3.0, 5.0, 10.0].map(|d| tick(if d == 0.0 { "No delay".to_string() } else { format!("{d} seconds") }, now == d, App::put(cx, move |s, _| s.capture_delay_secs = d)));
            out.extend([Mi::Line, sub("⏱  Screenshot delay", delays.into())]);
            out
        }

        fn upload_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let last = self.items.iter().find(|i| i.exists()).cloned();
            vec![
                line(cx, "\u{E8A5}  Upload file...", |_, cx| {
                    ask(cx, || rfd::FileDialog::new().set_title("Upload files").pick_files(), |app, files, _| files.iter().for_each(|f| app.upload_path(f)));
                }),
                runs(cx, "📋  Upload from clipboard\u{2026}", Action::ClipboardPreview).hint("Shows what's on the clipboard first; the hotkey can upload it straight away"),
                line(cx, "\u{E70B}  Upload text...", |app, _| app.text_upload = Some(String::new())),
                line(cx, "🔗  Upload from a link...", |app, _| {
                    // A copied link is put in already.
                    let copied = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
                    let copied = copied.trim();
                    app.link_upload = Some(if copied.starts_with("http") && !copied.contains(char::is_whitespace) { copied.to_string() } else { String::new() });
                }),
                line(cx, "📁  Upload folder...", |_, cx| {
                    ask(cx, || rfd::FileDialog::new().set_title("Upload a folder (packed as .zip)").pick_folder(), |app, d, _| app.upload_folder(d));
                }),
                last_line(cx, "\u{E74A}  Upload last capture", last, |app, it, _| tasks::start_upload(app.shared.clone(), it.clone())),
                Mi::Head("Tip: drop files on this window to upload them.".into()),
            ]
        }

        fn workflow_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let mut out: Vec<Mi> = self.shared.settings().hotkeys.iter().map(|hk| runs(cx, &format!("{}    {}", hk.action.label(), hk.text()), hk.action)).collect();
            out.extend([Mi::Line, line(cx, "Edit hotkeys…", |app, _| app.go(Page::Hotkeys))]);
            out
        }

        fn tools_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
            let tool = |label: &str, t: crate::toolpage::Tool| {
                line(cx, label, move |app, _| {
                    app.tool_page.tool = t;
                    app.go(Page::Tools);
                })
            };
            let last = self.items.iter().find(|i| i.exists()).cloned();
            let last_picture = self.items.iter().find(|i| i.kind == Kind::Image && i.exists()).cloned();
            let link = self.items.iter().find(|i| !i.url.is_empty()).cloned();
            vec![
                line(cx, "Image editor…", |app, cx| {
                    if app.editor.is_some() {
                        app.show_editor(cx);
                    } else {
                        pick_picture(cx, App::open_editor_file);
                    }
                }),
                line(cx, "Image and file tools…", |app, _| app.go(Page::Tools)),
                runs(cx, "Screen colour picker", Action::ColorPicker),
                runs(cx, "Monitor test", Action::MonitorTest),
                runs(cx, if crate::screens::highlighter_on() { "Pointer highlighter off" } else { "Pointer highlighter" }, Action::MouseHighlighter),
                runs(cx, "Actions toolbar", Action::ActionsToolbar),
                runs(cx, "Pin a part of the screen", Action::PinRegion),
                runs(cx, "Analyse a part of the screen (AI)", Action::AnalyzeImage),
                runs(cx, "Screen ruler", Action::Ruler).hint("Drag over what to measure; its size is shown and copied"),
                runs(cx, if crate::rulerbar::ruler_open() { "Close the ruler bar" } else { "Ruler bar" }, Action::RulerBar).hint("A ruler that stays on top: drag it, R turns it, the wheel makes it longer"),
                tool("Borderless windows\u{2026}", crate::toolpage::Tool::Borderless),
                tool("Video converter\u{2026}", crate::toolpage::Tool::VideoConvert),
                runs(cx, "Read QR code from screen", Action::QrScan),
                line(cx, "Make a QR code…", |app, cx| app.show_qr(QrView::new(String::new(), true), cx)),
                line(cx, "Pin a picture to the screen…", |_, cx| pick_picture(cx, App::pin_file)),
                runs(cx, "Pin the copied picture", Action::PinClipboard),
                line(cx, "Close all pinned pictures", |app, cx| app.close_pins(cx)).enabled(!self.pins.is_empty()),
                Mi::Line,
                runs(cx, "Capture text from the screen (OCR)", Action::Ocr),
                line(cx, "Read text from a picture file…", |_, cx| pick_picture(cx, App::ocr_file)),
                Mi::Line,
                last_line(cx, "Open last capture", last.clone(), |_, it, _| tasks::open_path(Path::new(&it.path))),
                last_line(cx, "Show last capture in folder", last, |_, it, _| tasks::show_in_folder(Path::new(&it.path))),
                last_line(cx, "Copy last picture again", last_picture, |app, it, cx| app.copy_picture(Path::new(&it.path), cx)),
                last_line(cx, "Copy last link", link, |app, it, _| {
                    app.copy(&it.url, "Link copied");
                }),
            ]
        }

        fn copy_picture(&mut self, p: &Path, cx: &mut Context<Self>) {
            let p = p.to_path_buf();
            in_background(cx, move || Some(crate::imgtools::open(&p).and_then(|i| tasks::copy_image(&i))), |app, done, _| match done {
                Ok(()) => app.toast("Copied to clipboard", false),
                Err(e) => app.toast(e, true),
            });
        }

        fn pin_file(&mut self, p: &Path, cx: &mut Context<Self>) {
            let p = p.to_path_buf();
            in_background(cx, move || Some(crate::imgtools::open(&p)), |app, img, cx| match img {
                Ok(img) => app.add_pin(img, cx),
                Err(e) => app.toast(e, true),
            });
        }

        // ------------------------------------------------------------- the gallery

        pub(super) fn gallery(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            // Preview: what the Capture and Upload menus hold.
            if self.shot.is_some() && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("menus") {
                let mut lines = self.capture_menu(cx);
                lines.extend(self.upload_menu(cx));
                let p = pal();
                return div().flex().child(div().min_w(px(252.0)).p(px(6.0)).rounded(px(6.0)).bg(p.window).border_1().border_color(p.button_hover).child(Menu(lines))).into_any_element();
            }
            if self.items.is_empty() {
                return self.empty_state(s, cx);
            }
            self.captures(s, window, cx)
        }

        /// Every capture as a picture: search, and only the visible rows are drawn.
        fn captures(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            let found = self.found(cx);
            self.thumbs.sharp = s.sharp_gallery;
            // Beside the menu, without the page's edges and the scroll bar.
            let room = f32::from(window.viewport_size().width) - MENU_WIDTH - 24.0;
            let w = tile_width(room);
            let n = self.counted(found.len());
            let bar = wrap()
                .flex_none()
                .mb(px(6.0))
                .child(self.search_box((room - 120.0).clamp(150.0, 260.0), cx))
                .child(weak(n));
            let page = div().flex().flex_col().size_full().min_h_0().child(bar);
            if found.is_empty() {
                return page.child(weak("Nothing matches the search.")).into_any_element();
            }
            let (_, h, cols) = grid(room);
            let count = found.len().div_ceil(cols);
            let rows = cx.processor(move |app, rows: std::ops::Range<usize>, window, cx| {
                rows.map(|r| {
                    let tiles: Vec<_> = found.iter().skip(r * cols).take(cols).filter_map(|i| app.items.get(*i).cloned()).collect();
                    div().flex().gap(px(TILE_GAP)).h(px(h + TILE_GAP)).children(tiles.into_iter().map(|it| app.tile(it, w, h, window, cx)))
                })
                .collect()
            });
            let list = gpui::uniform_list("captures", count, rows).track_scroll(&self.seen.gallery).size_full();
            let at = self.seen.gallery.0.borrow().base_handle.clone();
            page.child(div().relative().flex_1().min_h_0().w_full().child(list).child(scrollbar("captures-bar", &at))).into_any_element()
        }

        fn search_box(&self, width: f32, cx: &Context<Self>) -> Div {
            search_field("filter", &self.filter, "Search names, text and dates", Some(width), App::with(cx, |app, t, _, _| app.filter = t))
        }

        /// The items the search finds, as `textsearch::found` puts them (their places in the list).
        fn found(&mut self, cx: &mut Context<Self>) -> std::rc::Rc<Vec<usize>> {
            let filter = self.filter.clone();
            self.found_for(&filter, cx)
        }

        /// The same for any words typed.
        pub(super) fn found_for(&mut self, filter: &str, cx: &mut Context<Self>) -> std::rc::Rc<Vec<usize>> {
            if !filter.trim().is_empty() {
                if let Some(since) = self.search.to_load() {
                    let index = self.index.clone();
                    in_background(cx, move || Some(index.texts()), move |app, texts, _| app.search.loaded(since, texts));
                }
            }
            self.search.find(filter, &[], &self.items, self.items.1)
        }

        /// How many are shown, of how many.
        fn counted(&self, shown: usize) -> String {
            if shown == self.items.len() { format!("{shown} item{}", s_of(shown)) } else { format!("{shown} of {}", self.items.len()) }
        }

        fn empty_state(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
            let p = pal();
            let keys = row()
                .items_start()
                .gap(px(28.0))
                .w(px(400.0))
                .p(px(16.0))
                .rounded(px(8.0))
                .bg(p.tile)
                .child(col().flex_none().gap(px(8.0)).children(s.hotkeys.iter().map(|hk| strong(hk.text()).text_color(p.accent).whitespace_nowrap())))
                .child(col().min_w_0().gap(px(8.0)).children(s.hotkeys.iter().map(|hk| text(hk.action.label()).truncate())));
            let buttons = row()
                .child(btn("Capture region").size(150.0, 32.0).click(App::on(cx, |app, _, _| app.run(Action::Region))))
                .child(btn("Entire screen").size(150.0, 32.0).click(App::on(cx, |app, _, _| app.run(Action::Fullscreen))))
                .child(btn("Upload a file").size(150.0, 32.0).click(App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().pick_file(), |app, f, _| app.upload_path(&f)))));
            div()
                .size_full()
                .overflow_hidden()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(40.0))
                .child(icon("\u{E722}", 54.0, p.accent))
                .child(strong("No captures yet").text_size(px(22.0)).line_height(px(28.0)).mt(px(12.0)))
                .child(weak("Your screenshots and recordings will appear here.").mt(px(10.0)).mb(px(18.0)))
                .child(keys.flex_none())
                .child(buttons.flex_none().mt(px(18.0)).mb(px(10.0)))
                .child(weak("You can also drop files here to upload them.").text_size(px(13.0)))
                .into_any_element()
        }

        /// A tile's name and picture, with its edge.
        pub(super) fn tile_face(&mut self, it: &Item, w: f32, h: f32, picked: bool, window: &Window) -> Stateful<Div> {
            let p = pal();
            let (pic_w, pic_h) = (w - 6.0, h - 29.0);
            let missing = self.gone.contains(&it.path);
            let mut shown = None;
            if matches!(it.kind, Kind::Image | Kind::Video) && !missing {
                if let Some(Thumb::Ready(pic)) = self.thumbs.get(&it.path, pic_w.max(pic_h) * window.scale_factor()) {
                    let [iw, ih] = pic.size.map(|v| v as f32);
                    let k = (pic_w / iw).min(pic_h / ih);
                    shown = Some(pic.sized(iw * k, ih * k));
                }
            }
            let inside = div().relative().w(px(pic_w)).h(px(pic_h)).flex().flex_col().items_center().justify_center();
            let inside = match shown {
                Some(pic) => inside.child(super::with_length(pic, self.thumbs.facts(&it.path))),
                None => {
                    let (glyph, says) = match it.kind {
                        _ if missing => ("⚠", "File moved or deleted"),
                        Kind::Video => ("▶", "Video"),
                        Kind::Gif => ("\u{E8B2}", "GIF"),
                        Kind::File => ("\u{E8A5}", "File"),
                        Kind::Image => ("…", ""),
                    };
                    let says = weak(says).text_size(px(12.0)).h(px(15.0)).line_height(px(15.0));
                    inside.rounded(px(2.0)).bg(p.bg.gamma_multiply(0.9)).pt(px(6.5)).gap(px(7.5)).child(icon(glyph, 30.0, p.weak)).child(says)
                }
            };
            let online = !it.url.is_empty();
            // In the middle of the tile, unless a long one needs all the room up to the link.
            let name = div()
                .absolute()
                .top(px(NAME_TOP))
                .left(px(NAME_SIDE))
                .right(px(NAME_SIDE))
                .h(px(NAME_H))
                .flex()
                .child(div().flex_1())
                .child(div().min_w_0().text_size(px(13.5)).line_height(px(NAME_H)).truncate().child(it.file_name()))
                .child(div().flex_1().when(online, |d| d.min_w(px(LINK_W + NAME_SIDE))));
            div()
                .id("tile")
                .relative()
                .flex_none()
                .w(px(w))
                .h(px(h))
                .rounded(px(TILE_ROUND))
                .bg(p.tile)
                .hover(move |d| d.bg(p.tile_hover))
                .child(name)
                .child(div().absolute().top(px(26.0)).left(px(3.0)).child(inside))
                // The edge over the picture's corners.
                .child(div().absolute().inset_0().rounded(px(TILE_ROUND)).map(|d| if picked { d.border_2().border_color(p.accent) } else { d.border_1().border_color(p.edge) }))
        }

        /// One picture tile: click to pick, drag out to copy the file wherever it's dropped.
        fn tile(&mut self, it: Item, w: f32, h: f32, window: &Window, cx: &mut Context<Self>) -> Popup {
            let p = pal();
            let face = self.tile_face(&it, w, h, self.selected == Some(it.id), window);
            let missing = self.gone.contains(&it.path);
            let link = (!it.url.is_empty()).then(|| {
                let url = it.url.clone();
                div()
                    .id("copy-link")
                    .absolute()
                    .top(px(NAME_TOP))
                    .right(px(NAME_SIDE))
                    .w(px(LINK_W))
                    .h(px(NAME_H))
                    .rounded(px(4.0))
                    .bg(p.accent)
                    .hover(move |d| d.bg(lit(p.accent, p.on_accent())))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("🔗", 11.0, p.on_accent()))
                    .tip("Copy link")
                    // Not a click on the tile too.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.copy(&url, "Link copied");
                        cx.notify();
                    }))
            });
            let tip = format!(
                "{}\n{} · {}{}{}",
                it.path,
                it.time,
                human_size(it.bytes),
                if it.url.is_empty() { String::new() } else { format!("\n{}", it.url) },
                if missing { "" } else { "\nDrag it out to copy it into a folder, a chat or anywhere else" }
            );
            let (this, id, path) = (cx.weak_entity(), it.id, PathBuf::from(&it.path));
            let touch = pad(
                "touch",
                |_, _, _| {},
                move |t, _, cx| {
                    if t.press != Press::Over {
                        let _ = this.update(cx, |app, cx| app.tile_touched(id, &path, t, cx));
                    }
                },
            );
            // What takes the pointer, over the picture.
            let face = face.child(div().absolute().inset_0().child(touch)).children(link);
            self.with_menu(("item", id), face, tip, it, cx)
        }

        /// Something that stands for a capture: it says `tip`, and has the capture's menu on a right-click.
        fn with_menu(&self, id: impl Into<ElementId>, face: Stateful<Div>, tip: String, it: Item, cx: &Context<Self>) -> Popup {
            let (this, of) = (cx.weak_entity(), it.id);
            let face = face.on_mouse_down(MouseButton::Right, cx.listener(move |app, _, _, cx| {
                app.seen.menu = Some(of);
                cx.notify();
            }));
            popup(id, face.tip(if self.seen.menu == Some(of) { String::new() } else { tip }), move |_, cx| Menu(this.update(cx, |app, cx| app.item_menu(it, cx)).unwrap_or_default()).into_any_element())
                .right_click()
                .closed(App::on(cx, move |app, _, _| {
                    if app.seen.menu == Some(of) {
                        app.seen.menu = None;
                    }
                }))
        }

        fn tile_touched(&mut self, id: u64, path: &Path, t: Touch, cx: &mut Context<Self>) {
            match t.press {
                Press::Down if t.button == MouseButton::Left => self.seen.pressed = Some(t.at),
                Press::Down if t.button == MouseButton::Right => self.selected = Some(id),
                Press::Drag if self.seen.pressed.is_some_and(|from| (t.at - from).length() > 6.0) => {
                    self.seen.pressed = None;
                    if path.exists() {
                        self.drag_out(path.to_path_buf(), cx);
                    }
                }
                Press::Up if self.seen.pressed.take().is_some() && t.rect.contains(t.at) => {
                    self.selected = Some(id);
                    if t.clicks == 2 && path.exists() {
                        tasks::open_path(path);
                    }
                }
                _ => return,
            }
            cx.notify();
        }

        /// Windows' own drag: dropped on a folder or a program, the file is copied there. It lasts
        /// until it's dropped and the window is drawn meanwhile, so it starts once the app is free.
        fn drag_out(&mut self, path: PathBuf, cx: &mut Context<Self>) {
            use crate::dragout::Outcome;
            let hwnd = self.hwnd;
            cx.spawn(async move |this, cx| {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let done = crate::dragout::files(hwnd, &[path]);
                let _ = this.update(cx, |app, cx| {
                    match done {
                        Ok(Outcome::Copied) => app.toast(format!("{name} copied where you dropped it"), false),
                        Ok(Outcome::Linked) => app.toast(format!("Shortcut to {name} made where you dropped it"), false),
                        Ok(Outcome::OnItself | Outcome::Cancelled) => {}
                        Err(e) => app.toast(format!("Couldn't drag it out: {e}"), true),
                    }
                    cx.notify();
                });
            })
            .detach();
        }

        fn item_menu(&mut self, it: Item, cx: &mut Context<Self>) -> Vec<Mi> {
            let exists = it.exists();
            let picture = exists && it.kind == Kind::Image;
            // The link is the online address when uploaded, otherwise the file's place on this PC.
            let online = !it.url.is_empty();
            let deletable = it.deletable();
            let busy = self.deleting_online.contains(&it.id);
            let kept = if online && !deletable { crate::upload::why_kept(&it.url) } else { "" };
            let it = std::rc::Rc::new(it);
            let does = |label: &str, f: fn(&mut App, &Item, &mut Context<App>)| {
                let it = it.clone();
                line(cx, label, move |app, cx| f(app, &it, cx))
            };
            vec![
                does("Open", |_, it, _| tasks::open_path(Path::new(&it.path))).enabled(exists),
                does("Show in folder", |_, it, _| tasks::show_in_folder(Path::new(&it.path))).enabled(exists),
                Mi::Line,
                does("Copy image", |app, it, cx| app.copy_picture(Path::new(&it.path), cx)).enabled(picture),
                does("Edit in image editor", |app, it, cx| app.open_editor_file(Path::new(&it.path), cx)).enabled(picture),
                does("Pin to screen", |app, it, cx| app.pin_file(Path::new(&it.path), cx)).enabled(picture),
                does("Show link as QR code", |app, it, cx| app.show_qr(QrView::new(it.url.clone(), false), cx)).enabled(online),
                does("Read text (OCR)", |app, it, cx| app.ocr_file(Path::new(&it.path), cx)).enabled(picture),
                does("Convert\u{2026}", |app, it, _| app.convert_video(PathBuf::from(&it.path))).enabled(exists && crate::videothumb::is_video(Path::new(&it.path))),
                does("Copy file path", |app, it, _| { app.copy(&it.path, "File path copied"); }),
                does(if online { "Copy link" } else { "Copy link (file location)" }, |app, it, _| { app.copy(if it.url.is_empty() { &it.path } else { &it.url }, "Link copied"); }).enabled(online || exists),
                does(if online { "Open link" } else { "Open link (show in folder)" }, |_, it, _| if it.url.is_empty() { tasks::show_in_folder(Path::new(&it.path)) } else { tasks::open_url(&it.url) }).enabled(online || exists),
                does("Upload", |app, it, _| tasks::start_upload(app.shared.clone(), it.clone())).enabled(exists),
                Mi::Line,
                does("Delete online copy", |app, it, _| app.deleting = Some((Gone::Online, it.clone()))).enabled(deletable && !busy).hint(kept),
                // Its delete key goes with it, so that's asked first.
                does("Remove from history", |app, it, cx| if it.deletable() { app.deleting = Some((Gone::Entry, it.clone())) } else { app.remove_item(it.id, cx) }),
                does("Delete file", |app, it, _| app.deleting = Some((Gone::File, it.clone()))).enabled(exists),
            ]
        }

        pub(super) fn delete_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
            let answer = App::with(cx, |app, yes: bool, _, cx| app.delete_asked(yes, cx));
            let (gone, it) = self.deleting.as_ref()?;
            let name = it.file_name();
            let count = |f: fn(&str) -> bool| it.uploads.iter().filter(|(_, k)| f(k)).count();
            let pages = count(|k| crate::upload::delete_page(k).is_some());
            let kept = count(str::is_empty);
            let direct = it.uploads.len() - pages - kept;
            let (what, yes) = match gone {
                Gone::File if it.deletable() => (format!("{name} goes to the Recycle Bin. Its online copy stays, and so does its line in the history, to delete that copy later."), "Delete"),
                Gone::File if !it.url.is_empty() => (format!("{name} goes to the Recycle Bin. Its online copy stays online."), "Delete"),
                Gone::File => (format!("{name} goes to the Recycle Bin."), "Delete"),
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
        pub(super) fn delete_asked(&mut self, yes: bool, cx: &mut Context<Self>) {
            let Some((gone, it)) = self.deleting.take().filter(|_| yes) else { return };
            let (owner, id) = (self.hwnd, it.id);
            let used = tasks::InUse::start(Path::new(&it.path));
            if matches!(gone, Gone::File) {
                self.search.forget(&self.items.iter().filter(|i| i.path.eq_ignore_ascii_case(&it.path)).map(|i| i.id).collect::<Vec<_>>());
            }
            match gone {
                Gone::Entry => self.remove_item(id, cx),
                Gone::Online => self.delete_online(it, cx),
                // The file leaves the list once it's gone, unless its line holds what deletes its upload.
                Gone::File => in_background(cx, move || crate::viewer::recycle(Path::new(&it.path), owner).then_some(()), move |app, (), cx| {
                    drop(used);
                    if app.items.iter().any(|i| i.id == id && !i.deletable()) {
                        app.remove_item(id, cx);
                    }
                    app.look_for_files(cx);
                    app.tidy_thumbs(cx);
                }),
            }
        }

        /// Delete a file's uploads. A link goes only when its host said the upload is gone.
        fn delete_online(&mut self, it: Item, cx: &mut Context<Self>) {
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
            let work = move || Some(keys.into_iter().map(|k| (crate::upload::remove(&s, &k), k)).collect::<Vec<_>>());
            in_background(cx, work, move |app, done, _| {
                app.deleting_online.retain(|i| *i != id);
                let mut gone = 0;
                for (r, key) in done {
                    match r {
                        Ok(()) => {
                            gone += 1;
                            if let Some(it) = app.items.iter_mut().find(|i| i.id == id) {
                                it.upload_gone(&key);
                                history::append(it);
                            }
                        }
                        Err(e) => app.shared.send(Event::Failed(format!("Couldn't delete the online copy: {e}"))),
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

        pub(super) fn remove_item(&mut self, id: u64, cx: &mut Context<Self>) {
            if let Some(pos) = self.items.iter().position(|i| i.id == id) {
                let it = self.items.remove(pos);
                self.thumbs.forget(&it.path, cx);
                let mut all = self.items.clone();
                all.reverse();
                self.search.forget(&[id]);
                self.change_picture(Path::new(&it.path), || history::rewrite(&all));
                self.tidy_thumbs(cx);
            }
        }

        // ------------------------------------------------------------- history

        pub(super) fn history_page(&mut self, _s: &Settings, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            let found = self.found(cx);
            let items = self.counted(found.len());
            let count = found.len() + 1;
            let rows = cx.processor(move |app, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|n| match n.checked_sub(1) {
                    None => history_row(n, ["When", "Name", "Kind", "Size", "Link"].map(|t| strong(t).into_any_element())),
                    Some(i) => match found.get(i).and_then(|i| app.items.get(*i)).cloned() {
                        Some(it) => app.history_item(n, it, cx),
                        None => div().id(n),
                    },
                })
                .collect()
            });
            let list = gpui::uniform_list("history", count, rows).track_scroll(&self.seen.history).size_full();
            let at = self.seen.history.0.borrow().base_handle.clone();
            div()
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .child(row().flex_none().child(self.search_box(320.0, cx)).child(weak(items)))
                .child(rule().my(px(6.0)))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        // Sideways too in a narrow window.
                        .child(div().id("sideways").size_full().overflow_x_scroll().map(|mut d| {
                            d.style().restrict_scroll_to_axis = Some(true);
                            d
                        }).child(div().h_full().w_full().min_w(px(HISTORY_LEAST)).child(list)))
                        .child(scrollbar("history-bar", &at)),
                )
                .into_any_element()
        }

        fn history_item(&self, n: usize, it: Item, cx: &Context<Self>) -> Stateful<Div> {
            let path = it.path.clone();
            let (open, shown) = (path.clone(), path.clone());
            let name = div().id("name").w_full().truncate().child(it.file_name()).on_click(move |e, _, _| {
                if e.click_count() == 2 {
                    tasks::open_path(Path::new(&open));
                }
            });
            // Where the picture is kept: its online link, or its folder on this PC.
            let place = if !it.url.is_empty() {
                hyperlink(&format!("🌐 {}", short_link(&it.url)), &it.url).tip(it.url.clone()).into_any_element()
            } else if !self.gone.contains(&it.path) {
                let tip = format!("{path}\nClick to show it in its folder");
                link("folder", &format!("📁 {}", folder_words(&path)), move |_, _| tasks::show_in_folder(Path::new(&shown))).tip(tip).into_any_element()
            } else {
                weak("file moved or deleted").into_any_element()
            };
            let (when, kind, size) = (text(it.time.clone()), text(format!("{:?}", it.kind)), text(human_size(it.bytes)));
            let name = self.with_menu("menu", name, path, it, cx).full();
            history_row(n, [when.into_any_element(), name.into_any_element(), kind.into_any_element(), size.into_any_element(), place])
        }

        // ------------------------------------------------------------- messages in the corner

        pub(super) fn toasts_view(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
            let p = pal();
            div()
                .absolute()
                .right(px(14.0))
                .bottom(px(20.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.0))
                .children(self.toasts.iter().map(|t| {
                    div()
                        .max_w(px(404.0))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(p.sep)
                        .bg(if t.error { Color32::from_rgb(0x6B, 0x1F, 0x1F) } else { p.tile_hover })
                        .text_color(if t.error { Color32::WHITE } else { p.text })
                        .child(t.text.clone())
                }))
                .into_any_element()
        }
    }

    /// A line about the newest capture (or link); greyed out without one.
    fn last_line(cx: &Context<App>, label: &str, last: Option<Item>, f: fn(&mut App, &Item, &mut Context<App>)) -> Mi {
        let there = last.is_some();
        line(cx, label, move |app, cx| {
            if let Some(it) = &last {
                f(app, it, cx);
            }
        })
        .enabled(there)
    }

    /// Tiles in this much room: their width and height, and how many side by side.
    pub(super) fn grid(room: f32) -> (f32, f32, usize) {
        let w = tile_width(room);
        let h = if w <= TILE_W { TILE_H } else { w * 0.78 + 26.0 };
        (w, h, (((room + TILE_GAP + 0.5) / (w + TILE_GAP)).floor() as usize).max(1))
    }

    /// How wide a tile is: as many as fit side by side, filling the room exactly.
    fn tile_width(room: f32) -> f32 {
        let n = ((room + TILE_GAP) / (TILE_W + TILE_GAP)).round().max(1.0);
        ((room - (n - 1.0) * TILE_GAP) / n).floor().max(120.0)
    }

    /// A row of the history, every other one a shade lighter.
    fn history_row(n: usize, cells: [AnyElement; 5]) -> Stateful<Div> {
        let shade = Color32::from_rgba_unmultiplied(255, 255, 255, if n % 2 == 1 { 5 } else { 0 });
        div().id(n).flex().items_center().w_full().h(px(24.0)).gap(px(10.0)).bg(shade).whitespace_nowrap().children(cells.into_iter().enumerate().map(|(i, c)| {
            let d = div().child(c);
            match HISTORY_COLS.get(i) {
                Some(w) => d.flex_none().w(px(*w)),
                None => d.flex_1().min_w_0(),
            }
        }))
    }

    /// The last folders of a file without the repeated "Screenshots", e.g. "Sharecrab › 2026-11" or
    /// "From ShareX › 2026-11".
    fn folder_words(path: &str) -> String {
        let Some(dir) = Path::new(path).parent() else { return "folder".into() };
        let mut parts: Vec<String> = dir
            .components()
            .rev()
            .map(|c| c.as_os_str().to_string_lossy().trim_end_matches('\\').to_string())
            .filter(|c| !c.eq_ignore_ascii_case("Screenshots"))
            .take(2)
            .collect();
        parts.reverse();
        if parts.is_empty() { "folder".into() } else { parts.join(" › ") }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn folders_without_the_repeated_one() {
            assert_eq!(folder_words(r"C:\Pics\Sharecrab\Screenshots\2026-11\a.png"), "Sharecrab › 2026-11");
            assert_eq!(folder_words(r"C:\Sharecrab\Screenshots\a.png"), " › Sharecrab");
            assert_eq!(folder_words("a.png"), "folder");
        }

        #[test]
        fn tiles_fill_the_width() {
            for room in [331.0f32, 700.0, 951.0, 2300.0] {
                let w = tile_width(room);
                let cols = ((room + TILE_GAP + 0.5) / (w + TILE_GAP)).floor();
                let left = room - (cols * (w + TILE_GAP) - TILE_GAP);
                assert!((0.0..cols.max(1.0)).contains(&left), "{room}: {w}, {left} left");
            }
        }
    }
}

mod pages {
    //! The parts of Settings.

    use super::*;
    use crate::settings::{Hotkey, ImageFormat};

    /// One of several to choose from, side by side.
    fn pick(cx: &Context<App>, label: impl Into<SharedString>, on: bool, set: impl Fn(&mut Settings) + 'static) -> Btn {
        let set = App::put(cx, move |s, ()| set(s));
        btn(label).choice(on).click(move |w, cx| set((), w, cx))
    }

    /// Every colour theme with its logo and name, the one in use marked.
    fn theme_list(s: &Settings, draft: Option<&ThemeDraft>, cx: &Context<App>, window: &Window) -> Div {
        let p = pal();
        let tile = |id: usize, on: bool| {
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .gap(px(8.0))
                .w(px(116.0))
                .p(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(if on { p.accent } else { p.sep })
                .bg(if on { p.hover } else { p.tile })
                .hover(move |d| d.bg(p.tile_hover))
                .cursor_pointer()
        };
        // A theme of Sharecrab's is used at once; the custom theme being made is closed.
        let own = themes().iter().enumerate().map(|(i, t)| {
            let id = t.id.clone();
            let set = App::on(cx, move |app, _, cx| {
                if app.keep_draft(cx) {
                    app.theme_draft = None;
                    let id = id.clone();
                    app.edit(cx, |s| s.colour_theme = id);
                }
            });
            reach(tile(i, i == chosen_theme()).child(logo(shown(i), 28.0, window)).child(t.name.clone())).on_click(move |_, w, cx| set(w, cx))
        });
        // A new custom theme, made from the theme in use under a name not in the list yet.
        let make = App::on(cx, |app, _, cx| {
            if !app.keep_draft(cx) {
                return;
            }
            let s = app.shared.settings();
            let taken = |name: &str| s.saved_themes.iter().any(|f| serde_json::from_str::<serde_json::Value>(f).is_ok_and(|f| theme_name(&f) == name));
            let name = (1..).map(|n| if n == 1 { "My theme".to_string() } else { format!("My theme {n}") }).find(|n| !taken(n)).unwrap_or_default();
            app.theme_draft = ThemeDraft::new(with_theme(chosen_theme(), |t| t.to_file(&name)));
        });
        let open = custom_file(s).filter(|_| is_custom(theme()));
        // The one being made has a tile of its own until a kept one has its name.
        let kept_name = |name: &str| s.saved_themes.iter().any(|f| serde_json::from_str::<serde_json::Value>(f).is_ok_and(|f| theme_name(&f) == name));
        let new = draft.is_some_and(|d| !kept_name(&theme_name(&d.file)));
        let pen = || div().flex().flex_none().items_center().justify_center().size(px(28.0)).child(icon("\u{E771}", 18.0, p.accent));
        // Custom names are longer: these tiles are wider.
        let custom = tile(themes().len(), new).w(px(176.0)).child(pen()).child(div().min_w_0().truncate().child("New theme"));
        // The saved ones: chosen, they open in the custom theme; the cross deletes one from the list.
        let saved = s.saved_themes.iter().enumerate().map(|(n, text)| {
            let file: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            let mark = match file["logo"].as_str() {
                Some(id) => logo(shown(find_theme(id)), 28.0, window),
                None => pen(),
            };
            // Marked: the one being made, else the one in use.
            let on = match draft {
                Some(d) => theme_name(&d.file) == theme_name(&file),
                None => open.as_ref() == Some(&file),
            };
            // A kept theme is used at once, and opens to be changed.
            let choose = App::on(cx, move |app, _, cx| {
                if !app.keep_draft(cx) {
                    return;
                }
                let Some(text) = app.shared.settings().saved_themes.get(n).cloned() else { return };
                app.theme_draft = serde_json::from_str(&text).ok().and_then(ThemeDraft::new);
                app.edit(cx, |s| {
                    s.custom_theme = text;
                    s.colour_theme = CUSTOM.into();
                });
            });
            let name = theme_name(&file);
            let delete = App::on(cx, {
                let name = name.clone();
                move |app, _, cx| {
                    app.edit(cx, |s| {
                        if n < s.saved_themes.len() {
                            s.saved_themes.remove(n);
                        }
                    });
                    app.toast(format!("\u{201C}{name}\u{201D} is deleted from your custom themes."), false);
                }
            });
            let cross = div()
                .id(SharedString::from(format!("delete-theme-{n}")))
                .flex_none()
                .px(px(3.0))
                .rounded(px(4.0))
                .hover(move |d| d.bg(p.button_hover))
                .tip(format!("Delete \u{201C}{name}\u{201D}"))
                .child(icon("\u{E711}", 11.0, p.weak))
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    delete(w, cx);
                });
            reach(tile(themes().len() + 1 + n, on).w(px(176.0)).child(mark).child(div().flex_1().min_w_0().truncate().child(name)).child(cross)).on_click(move |_, w, cx| choose(w, cx))
        });
        col()
            .gap(px(10.0))
            .child(div().flex().flex_wrap().gap(px(8.0)).children(own))
            .child(small("CUSTOM THEMES").text_color(p.weak))
            .child(div().flex().flex_wrap().gap(px(8.0)).children(saved).child(reach(custom).on_click(move |_, w, cx| make(w, cx))))
    }

    /// Whether this theme file is in the list of custom themes, as it is.
    fn is_saved(s: &Settings, file: &serde_json::Value) -> bool {
        s.saved_themes.iter().any(|t| serde_json::from_str(t).is_ok_and(|t| Theme::as_saved(&t) == *file))
    }

    /// A theme file's name as the list shows it.
    fn theme_name(file: &serde_json::Value) -> String {
        Some(file["name"].as_str().unwrap_or_default().trim()).filter(|n| !n.is_empty()).unwrap_or("Custom").to_string()
    }

    /// The most custom themes the list keeps.
    const SAVED_THEMES: usize = 30;

    /// Changes to a custom theme being made are undone and done again in order; changes to one thing
    /// close together are one step, and a theme that can't be read is no change.
    #[test]
    fn theme_changes_undo_and_redo() {
        let start = with_theme(0, |t| t.to_file("Mine"));
        let mut d = ThemeDraft::new(start.clone()).unwrap();
        let t0 = std::time::Instant::now();
        let colour = |c: &'static str| move |f: &mut serde_json::Value| f["dark"]["accent"] = c.into();
        d.change("accent", colour("#112233"), t0);
        d.change("accent", colour("#445566"), t0 + Duration::from_millis(100));
        d.change("name", |f| f["name"] = "Other".into(), t0 + Duration::from_millis(200));
        d.change("text", |f| f["dark"]["text"] = "nothing".into(), t0 + Duration::from_millis(300));
        assert_eq!((d.undo.len(), d.file["dark"]["accent"].as_str(), theme_name(&d.file).as_str()), (2, Some("#445566"), "Other"));
        d.step(true);
        assert_eq!(theme_name(&d.file), "Mine");
        d.step(true);
        assert_eq!(d.file, start);
        d.step(true);
        assert_eq!((d.file == start, d.redo.len()), (true, 2));
        d.step(false);
        assert_eq!(d.file["dark"]["accent"], "#445566");
        d.change("accent", colour("#778899"), t0 + Duration::from_secs(5));
        assert!(d.redo.is_empty() && d.theme.look(true).accent != with_theme(0, |t| t.look(true).accent));
        // To one look and back: the other one is still there, and one look is what's saved.
        let two = d.file.clone();
        let looks = |n: usize| move |f: &mut serde_json::Value| set_looks(f, n);
        d.change("looks", looks(1), t0 + Duration::from_secs(7));
        assert!(d.theme.only == Some(true) && d.saved()["light"].is_null() && d.saved()["dark"] == two["dark"] && d.saved().get("only").is_none());
        let again = ThemeDraft::new(d.saved()).unwrap();
        assert!(again.theme.only == Some(true) && again.saved() == d.saved() && again.file["light"].is_object());
        d.change("looks", looks(2), t0 + Duration::from_secs(9));
        assert!(d.saved()["dark"].is_null() && d.saved()["light"] == two["light"]);
        d.change("looks", looks(0), t0 + Duration::from_secs(11));
        assert_eq!((&d.file, d.saved()), (&two, two.clone()));
    }

    /// The custom theme's file, when it can be read.
    fn custom_file(s: &Settings) -> Option<serde_json::Value> {
        serde_json::from_str(&s.custom_theme).ok().filter(|f| Theme::parse(f, true).is_ok())
    }

    /// Both looks (0), only the dark one (1) or only the light one (2) in a theme file with both.
    fn set_looks(file: &mut serde_json::Value, n: usize) {
        if let Some(f) = file.as_object_mut() {
            f.remove("only");
            match n {
                0 => {}
                n => _ = f.insert("only".into(), if n == 1 { "dark" } else { "light" }.into()),
            }
        }
    }

    /// The custom theme being made: its file (with both looks, also when it uses one), the theme read from it, and its steps to undo and redo.
    pub(super) struct ThemeDraft {
        file: serde_json::Value,
        theme: Theme,
        undo: Vec<serde_json::Value>,
        redo: Vec<serde_json::Value>,
        /// What the last change was to and when: changes to one thing close together (a drag on the
        /// colour wheel, typing a name) are undone in one step.
        last: Option<(String, std::time::Instant)>,
        /// Its own logo picture, as shown in the list of logos.
        picture: std::cell::RefCell<Option<Arc<gpui::RenderImage>>>,
    }

    impl ThemeDraft {
        pub(super) fn new(file: serde_json::Value) -> Option<ThemeDraft> {
            let file = Theme::with_both_looks(&file);
            let theme = Theme::parse(&file, true).ok()?;
            Some(ThemeDraft { file, theme, undo: Vec::new(), redo: Vec::new(), last: None, picture: Default::default() })
        }

        /// The custom theme in use, open to be changed.
        pub(super) fn of_settings(s: &Settings) -> Option<ThemeDraft> {
            custom_file(s).filter(|_| s.colour_theme == CUSTOM).and_then(ThemeDraft::new)
        }

        /// The file as it is given to others. (The settings keep the look that isn't used, to go back to.)
        fn saved(&self) -> serde_json::Value {
            Theme::as_saved(&self.file)
        }

        /// To another file, read already.
        fn set(&mut self, file: serde_json::Value, theme: Theme) {
            self.file = file;
            self.theme = theme;
            self.picture.replace(None);
        }

        /// One change at `now`, when the theme can still be read.
        fn change(&mut self, what: &str, f: impl FnOnce(&mut serde_json::Value), now: std::time::Instant) {
            let mut file = self.file.clone();
            f(&mut file);
            let file = Theme::with_both_looks(&file);
            let Some(theme) = (file != self.file).then(|| Theme::parse(&file, true).ok()).flatten() else { return };
            let goes_on = self.last.as_ref().is_some_and(|(w, at)| w == what && now.duration_since(*at) < Duration::from_millis(800));
            if !goes_on {
                self.undo.push(self.file.clone());
            }
            self.redo.clear();
            self.last = Some((what.to_string(), now));
            self.set(file, theme);
        }

        /// Undo (`back`) or do again one change.
        fn step(&mut self, back: bool) {
            let Some(file) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return };
            let Ok(theme) = Theme::parse(&file, true) else { return };
            let old = std::mem::replace(&mut self.file, file.clone());
            if back { self.redo.push(old) } else { self.undo.push(old) }
            self.last = None;
            self.set(file, theme);
        }
    }

    /// A change to the custom theme being made; `what` names what it changes.
    fn custom_put<T: 'static>(cx: &Context<App>, what: String, f: impl Fn(&mut serde_json::Value, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
        App::with(cx, move |app, v, _, _| app.draft_change(&what, |file| f(file, v)))
    }

    /// The custom theme: its colours in groups beside a preview of them, its logo, its name and theme files.
    fn custom_colours(s: &Settings, draft: &ThemeDraft, cx: &Context<App>, window: &Window) -> Div {
        let p = pal();
        let file = &draft.file;
        let which = if draft.theme.only.unwrap_or(s.dark_theme) { "dark" } else { "light" };
        let own = draft.theme.look(s.dark_theme);
        let load = |v: &[[u8; 4]]| v.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect::<Vec<_>>();
        let kept = crate::colorpick::Kept { recent: load(&s.editor_recent_colors), favorites: load(&s.editor_favorite_colors) };
        let keep = std::rc::Rc::new(App::put(cx, |s, (recent, favorites): (Vec<Color32>, Vec<Color32>)| {
            let bytes = |v: &[Color32]| v.iter().map(|c| c.to_srgba_unmultiplied()).collect::<Vec<_>>();
            (s.editor_recent_colors, s.editor_favorite_colors) = (bytes(&recent), bytes(&favorites));
        }));
        // One colour: a square of it that opens the colour wheel, what it colours, and its hex or, for
        // text, how well it can be read. `place`: where it is in the file.
        let chip = |label: &str, c: Color32, place: Vec<serde_json::Value>, readable: Option<f32>| {
            let id = format!("custom-{}", place.iter().map(|v| v.to_string().replace('"', "")).collect::<Vec<_>>().join("-"));
            let set = custom_put(cx, id.clone(), move |f, c: Color32| {
                let mut at = &mut *f;
                for key in &place {
                    at = match key {
                        serde_json::Value::Number(n) => &mut at[n.as_u64().unwrap_or(0) as usize],
                        key => &mut at[key.as_str().unwrap_or("")],
                    };
                }
                // Solid: a theme has no see-through colours.
                *at = crate::colorpick::hex(Color32::from_rgb(c.r(), c.g(), c.b())).into();
            });
            let keep = keep.clone();
            let under = match readable {
                Some(r) if r < 4.5 => small(format!("\u{26A0} {:.1}:1, hard to read", (r * 10.0).floor() / 10.0)).text_color(p.red),
                Some(r) => small(format!("{:.1}:1", (r * 10.0).floor() / 10.0)).text_color(p.weak),
                None => small(crate::colorpick::hex(c)).text_color(p.weak),
            };
            row()
                .gap(px(10.0))
                .w(px(172.0))
                .child(crate::colorpick::swatch(id, c, kept.clone(), set, move |r, f, w, cx| keep((r, f), w, cx)))
                .child(col().min_w_0().child(div().truncate().child(label.to_string())).child(under))
        };
        let look = |key: &str, label: &str| {
            let c = own.colour(key);
            let readable = match key {
                "text" | "weak" => Some(own.worst_contrast(c)),
                "accent" => Some(own.worst_contrast(c).min(contrast(own.on_accent(), c))),
                _ => None,
            };
            chip(label, c, vec![which.into(), key.into()], readable)
        };
        let group = |title: &str, chips: Vec<Div>| col().gap(px(8.0)).child(small(title.to_uppercase()).text_color(p.weak)).child(div().flex().flex_wrap().gap_x(px(12.0)).gap_y(px(10.0)).children(chips));
        let groups = col()
            .flex_1()
            .gap(px(18.0))
            .child(group(
                "Backgrounds",
                vec![look("panel", "Window"), look("bg", "Menu and title bar"), look("tile", "Cards"), look("window", "Menus and dialogs"), look("field", "Text boxes")],
            ))
            .child(group("Text", vec![look("text", "Text"), look("weak", "Small text")]))
            .child(group("Accent and buttons", vec![look("accent", "Accent"), look("button", "Buttons"), look("button_hover", "Hovered button")]))
            .child(group("Lines and states", vec![look("sep", "Lines"), look("edge", "Edges"), look("tile_hover", "Hovered card"), look("hover", "Chosen menu item")]))
            .child(group(
                "Menu icons, from top to bottom",
                (0..5).map(|n| chip(&format!("Icon {}", n + 1), own.icons[n * 4], vec![which.into(), "icons".into(), n.into()], Some(own.worst_contrast(own.icons[n * 4])))).collect(),
            ));
        let logos = {
            let chosen = draft.theme.logo_from().clone();
            let tile = |id: String, on: bool| div().id(SharedString::from(id)).p(px(5.0)).rounded(px(8.0)).border_1().border_color(if on { p.accent } else { Color32::TRANSPARENT }).bg(if on { p.hover } else { Color32::TRANSPARENT }).hover(move |d| d.bg(p.tile_hover)).cursor_pointer();
            let presets = themes().iter().enumerate().map(|(i, t)| {
                let set = custom_put(cx, "logo".into(), |f, id: String| {
                    if let Some(f) = f.as_object_mut() {
                        f.remove("logo_picture");
                        f.insert("logo".into(), id.into());
                    }
                });
                let id = t.id.clone();
                reach(tile(format!("logo-{}", t.id), chosen == LogoFrom::Theme(t.id.clone())).tip(t.name.clone()).child(logo(i, 26.0, window))).on_click(move |_, w, cx| set(id.clone(), w, cx))
            });
            // The picture is read and made square away from the window.
            let upload = App::on(cx, |_, _, cx| {
                ask(
                    cx,
                    || rfd::FileDialog::new().set_title("Choose your own logo").add_filter("Drawing or picture", &["svg", "png", "jpg", "jpeg", "webp", "bmp"]).pick_file().map(|f| read_logo(&f)),
                    |app, logo, cx| app.own_logo(logo, cx),
                )
            });
            let mine = matches!(chosen, LogoFrom::Picture(_)).then(|| {
                let picture = draft.picture.borrow_mut().get_or_insert_with(|| draft.theme.logo_picture(26.0, window)).clone();
                tile("logo-own".into(), true).tip("Your own logo").child(div().size(px(26.0)).child(gpui::img(picture).size_full()))
            });
            col()
                .gap(px(8.0))
                .child(small("LOGO").text_color(p.weak))
                .child(div().flex().flex_wrap().gap(px(4.0)).items_center().children(presets).children(mine).child(div().ml(px(8.0)).child(btn("Your own\u{2026}").tip("An SVG drawing or a picture (PNG, JPEG, WebP or BMP), made square").click(upload))))
        };
        let body = col()
            .gap(px(18.0))
            .child(
                row()
                    .gap(px(8.0))
                    .child(field("custom-name", file["name"].as_str().unwrap_or_default().to_string(), custom_put(cx, "name".into(), |f, v: String| f["name"] = v.into())).hint("Name").width(200.0))
                    .child(btn("Save and use").tip("Ctrl+S. Keeps it under its name in Custom themes, in place of one of the same name, and Sharecrab takes its colours.").click(App::on(cx, |app, _, cx| app.save_draft(cx))))
                    .child(dropdown("custom-start", themes().iter().map(|t| t.name.clone()), None, {
                        let name = file["name"].as_str().unwrap_or_default().to_string();
                        custom_put(cx, "start".into(), move |f, i: usize| {
                            let only = f["only"].take();
                            *f = with_theme(i, |t| t.to_file(&name));
                            if !only.is_null() {
                                f["only"] = only;
                            }
                        })
                    })
                    .says("Start again from\u{2026}")
                    .width(150.0))
                    .child(dropdown("custom-looks", ["Dark and light", "Always dark", "Always light"], Some(draft.theme.only.map_or(0, |dark| if dark { 1 } else { 2 })), custom_put(cx, "looks".into(), set_looks)).width(130.0)),
            )
            .child(row().items_start().gap(px(24.0)).child(groups).child(theme_preview(own)))
            .child(logos)
            .child(theme_files(cx));
        card_below(
            "\u{E771}",
            "Custom theme",
            &format!("Your colours for the {which} look, in the preview only until you save. Ctrl+S saves and uses it, Ctrl+Z undoes, Ctrl+Y does again.{}", if draft.theme.only.is_none() { " Switch the look above for the other one." } else { "" }),
            body,
        )
    }

    /// An own logo from a drawing or picture file: a square PNG in base64.
    fn read_logo(path: &std::path::Path) -> Result<String, String> {
        use std::io::Read;
        let mut bytes = Vec::new();
        let drawing = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        std::fs::File::open(path)
            .and_then(|f| f.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())
            .and_then(|n| if n > 8 * 1024 * 1024 { Err("A logo file is at most 8 MB.".to_string()) } else { crate::icons::own_logo(&bytes, drawing) })
    }

    /// A small window in the custom theme's colours: the menu, a card, text, buttons and a text box.
    fn theme_preview(c: Palette) -> Div {
        let item = |glyph: &str, name: &str, at: f32, chosen: bool| {
            let r = row().relative().gap(px(7.0)).h(px(24.0)).px(px(8.0)).rounded(px(4.0)).child(icon(glyph, 13.0, c.icon_at(at))).child(div().text_size(px(SMALL)).text_color(c.text).child(name.to_string()));
            if chosen { r.bg(c.hover).child(div().absolute().left_0().top(px(6.0)).w(px(3.0)).h(px(12.0)).rounded(px(2.0)).bg(c.accent)) } else { r }
        };
        let menu = col().w(px(96.0)).h_full().flex_none().bg(c.bg).border_r_1().border_color(c.edge).p(px(6.0)).gap(px(2.0)).child(item("\u{E91B}", "Gallery", 0.0, false)).child(item("\u{E722}", "Capture", 0.33, true)).child(item("\u{E898}", "Upload", 0.66, false)).child(item("\u{E713}", "Settings", 1.0, false));
        let button = |label: &str, back: Color32, ink: Color32| div().px(px(10.0)).h(px(24.0)).flex().items_center().rounded(px(4.0)).bg(back).text_color(ink).text_size(px(SMALL)).child(label.to_string());
        let card = col()
            .gap(px(2.0))
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(c.tile)
            .child(div().text_size(px(SMALL)).text_color(c.text).child("A card"))
            .child(div().text_size(px(11.0)).text_color(c.weak).child("Small text under it"));
        let page = col()
            .flex_1()
            .h_full()
            .gap(px(8.0))
            .p(px(10.0))
            .bg(c.panel)
            .child(div().text_color(c.text).child("Settings"))
            .child(card)
            .child(div().h(px(24.0)).px(px(8.0)).flex().items_center().rounded(px(4.0)).bg(c.field).border_1().border_color(c.sep).text_size(px(SMALL)).text_color(c.weak).child("Text box"))
            .child(row().gap(px(6.0)).child(button("Save", c.accent, c.on_accent())).child(button("Cancel", c.button, c.text)));
        col()
            .flex_none()
            .gap(px(8.0))
            .child(small("PREVIEW").text_color(pal().weak))
            .child(row().items_start().w(px(260.0)).h(px(200.0)).bg(c.panel).rounded(px(8.0)).overflow_hidden().border_1().border_color(c.edge).child(menu).child(page))
    }

    /// Open, save and the guide for theme files.
    fn theme_files(cx: &Context<App>) -> Div {
        let open = App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().set_title("Open a theme file").add_filter("Sharecrab theme", &["json"]).pick_file(), |app, f, cx| app.open_theme(&f, cx)));
        let save = App::on(cx, |app, _, cx| {
            let Some(theme) = app.theme_draft.as_ref().map(|d| &d.theme) else { return };
            let text = serde_json::to_string_pretty(&theme.to_file(&theme.name)).unwrap_or_default();
            let name: String = theme.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
            ask(
                cx,
                move || rfd::FileDialog::new().set_title("Save as a theme file").set_file_name(format!("{name}.json")).add_filter("Sharecrab theme", &["json"]).save_file(),
                move |app, f, _| match std::fs::write(&f, &text) {
                    Ok(()) => tasks::show_in_folder(&f),
                    Err(e) => app.toast(format!("Couldn't save the theme file: {e}"), true),
                },
            );
        });
        let guide = |_: &mut Window, _: &mut Cx| tasks::open_url(&format!("{}/blob/main/docs/themes.md", env!("CARGO_PKG_REPOSITORY").trim_end_matches('/')));
        row()
            .gap(px(8.0))
            .pt(px(12.0))
            .border_t_1()
            .border_color(pal().sep)
            .child(weak("Share it as a file:"))
            .child(btn("Save as a theme file\u{2026}").click(save))
            .child(btn("Open a theme file\u{2026}").click(open))
            .child(btn("Theme guide").tip("How to make a theme and share it, on GitHub").click(guide))
    }

    impl App {
        fn draft_change(&mut self, what: &str, f: impl FnOnce(&mut serde_json::Value)) {
            if let Some(d) = self.theme_draft.as_mut() {
                d.change(what, f, std::time::Instant::now());
            }
        }

        fn draft_step(&mut self, back: bool) {
            if let Some(d) = self.theme_draft.as_mut() {
                d.step(back);
            }
        }

        /// Ctrl+S, Ctrl+Z and Ctrl+Y (or Ctrl+Shift+Z) while a custom theme is made on the Look page.
        /// Undo and redo are the text box's own while one has the keys.
        pub(super) fn theme_key(&mut self, e: &gpui::KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
            let k = &e.keystroke;
            let look = self.page == Page::AppSettings && SETTINGS.get(self.settings_index()).is_some_and(|c| c.show == Part::General(1));
            if self.theme_draft.is_none() || !look || self.dialog_open() || !k.modifiers.control || k.modifiers.alt || e.is_held {
                return false;
            }
            match k.key.as_str() {
                "s" => self.save_draft(cx),
                "z" if !in_text(window) => self.draft_step(!k.modifiers.shift),
                "y" if !in_text(window) => self.draft_step(false),
                _ => return false,
            }
            true
        }

        /// The custom theme being made, when it was changed or is the one in use, and isn't in the list
        /// as it is, is kept there before something else opens, so it isn't lost. Whether that could be done.
        fn keep_draft(&mut self, cx: &mut Context<Self>) -> bool {
            let s = self.shared.settings();
            let in_use = |d: &ThemeDraft| custom_file(&s).is_some_and(|f| Theme::as_saved(&f) == d.saved());
            // (After a change, the look it doesn't use counts too.)
            let kept = |d: &ThemeDraft| match d.undo.is_empty() {
                true => !in_use(d) || is_saved(&s, &d.saved()),
                false => s.saved_themes.iter().any(|t| serde_json::from_str(t).is_ok_and(|t: serde_json::Value| t == d.file)),
            };
            match &self.theme_draft {
                Some(d) if !kept(d) => self.store_draft(cx),
                _ => true,
            }
        }

        /// Ctrl+S: the custom theme being made is kept in the list and used.
        fn save_draft(&mut self, cx: &mut Context<Self>) {
            let Some(file) = self.theme_draft.as_ref().map(|d| d.file.to_string()) else { return };
            if self.store_draft(cx) {
                self.edit(cx, |s| {
                    s.custom_theme = file;
                    s.colour_theme = CUSTOM.into();
                });
                let name = self.theme_draft.as_ref().map(|d| theme_name(&d.file)).unwrap_or_default();
                self.toast(format!("\u{201C}{name}\u{201D} is saved, and Sharecrab uses it now."), false);
            }
        }

        /// The custom theme being made into the list of custom themes, in place of one of the same name.
        /// Whether it is kept.
        fn store_draft(&mut self, cx: &mut Context<Self>) -> bool {
            let s = self.shared.settings();
            let Some(file) = self.theme_draft.as_ref().map(|d| d.file.clone()) else { return false };
            let name = theme_name(&file);
            let same = |f: &String| serde_json::from_str::<serde_json::Value>(f).is_ok_and(|f| theme_name(&f) == name);
            if !s.saved_themes.iter().any(same) && s.saved_themes.len() >= SAVED_THEMES {
                self.toast(format!("The list holds {SAVED_THEMES} custom themes. Delete one first."), true);
                return false;
            }
            self.edit(cx, |s| match s.saved_themes.iter().position(same) {
                Some(n) => s.saved_themes[n] = file.to_string(),
                None => s.saved_themes.push(file.to_string()),
            });
            true
        }

        /// A theme file becomes the custom theme, when it can be read.
        fn open_theme(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
            use std::io::Read;
            let mut text = String::new();
            let theme = std::fs::File::open(path)
                .and_then(|f| f.take(512 * 1024 + 1).read_to_string(&mut text))
                .map_err(|e| e.to_string())
                .and_then(|n| if n > 512 * 1024 { Err("A theme file is at most 512 KB.".to_string()) } else { Ok(()) })
                // Notepad may put a mark of UTF-8 first.
                .and_then(|()| serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{FEFF}')).map_err(|_| "It isn't a theme file.".to_string()))
                .and_then(|f| Theme::parse(&f, true));
            match theme {
                Ok(theme) => {
                    let file = theme.to_file(&theme.name);
                    // Opened into the one being made (Ctrl+Z goes back), else as a new one.
                    match self.theme_draft {
                        Some(_) => self.draft_change("open", |f| *f = file),
                        None => self.theme_draft = ThemeDraft::new(file),
                    }
                    self.toast(format!("\u{201C}{}\u{201D} is open in the custom theme. Save it to use it.", theme.name), false);
                }
                Err(e) => self.toast(format!("Couldn't open the theme file. {e}"), true),
            }
            cx.notify();
        }

        /// An own logo (from `read_logo`) in the custom theme.
        fn own_logo(&mut self, logo: Result<String, String>, cx: &mut Context<Self>) {
            match logo {
                Ok(data) => {
                    self.draft_change("logo", |file| {
                        if let Some(f) = file.as_object_mut() {
                            f.remove("logo");
                            f.insert("logo_picture".into(), data.into());
                        }
                    });
                    cx.notify();
                }
                Err(e) => self.toast(format!("Couldn't use the logo. {e}"), true),
            }
        }
    }

    /// A card with an On/Off switch that changes a setting.
    fn toggle(cx: &Context<App>, id: &'static str, i: &str, title: &str, sub: &str, on: bool, set: impl Fn(&mut Settings, bool) + 'static) -> Div {
        card_switch(id, i, title, sub, on, App::put(cx, set))
    }

    /// A slider on a card's right: its number is on its left.
    fn side(n: Num) -> Div {
        row().child(n.clone().boxed()).child(n.bare(114.0))
    }

    /// A heading over a group of cards.
    fn heading(title: &str) -> Div {
        setsearch::heading(title);
        strong(title.to_string()).text_size(px(16.0)).mt(px(12.0)).mb(px(6.0))
    }

    impl App {
        pub(super) fn settings_part(&mut self, show: Part, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            let (id, body) = match show {
                Part::General(k) => (("general", k), self.general_part(k, s, window, cx)),
                Part::Task(k) => (("task", k), self.task_part(k, s, cx)),
                Part::Page(p) => (("page", 0), self.page_part(p, s, window, cx)),
            };
            // Narrower than this, it goes sideways (the wheel still scrolls the whole part).
            let mut d = div().id(id).w_full().overflow_x_scroll().track_scroll(&self.seen.sideways).child(body.min_w(px(420.0)));
            d.style().restrict_scroll_to_axis = Some(true);
            d.into_any_element()
        }

        fn opacity_card(&self, s: &Settings, cx: &mut Context<Self>) -> Div {
            let mut says = "How solid the main window is. Below 100 %, what is behind it shows through, blurred. With high contrast or energy saver, Windows shows a plain colour instead.".to_string();
            if let Some(why) = self.no_glass {
                says += &format!(" {why}");
            } else if !crate::glass::readable(&pal(), s.glass_opacity) {
                says += " At this value, some text can be hard to read over a bright or dark window.";
            }
            let n = num("opacity", s.glass_opacity.clamp(crate::glass::LOWEST, 100) as f64, crate::glass::LOWEST as f64..=100.0, App::put(cx, |s, v: f64| s.glass_opacity = v as u32)).suffix(" %");
            card("\u{E790}", "Opacity", &says, side(n))
        }

        fn general_part(&mut self, part: usize, s: &Settings, window: &Window, cx: &mut Context<Self>) -> Div {
            match part {
                0 => self.start_part(s, cx),
                1 => {
                    // A theme with one look has nothing to choose here, unless one with both is being made.
                    let only = with_theme(theme(), |t| t.only.map(|dark| (dark, t.name.clone())));
                    let chooses = only.is_none() || self.theme_draft.as_ref().is_some_and(|d| d.theme.only.is_none());
                    let dark = if chooses { s.dark_theme } else { only.as_ref().is_some_and(|o| o.0) };
                    let says = only.map_or("Dark or light.".to_string(), |(dark, name)| format!("Your theme \u{201C}{name}\u{201D} is always {}. Other themes use this.", if dark { "dark" } else { "light" }));
                    div().child(card(
                        "\u{E708}",
                        "Look",
                        &says,
                        row().child(pick(cx, "🌙 Dark", dark, |s| s.dark_theme = true).enabled(chooses)).child(pick(cx, "☀ Light", !dark, |s| s.dark_theme = false).enabled(chooses)),
                    ))
                .child(card_below("\u{E790}", "Theme", "The colours of Sharecrab, its icons and its logo.", theme_list(s, self.theme_draft.as_ref(), cx, window)))
                // The custom theme is made right under the list it is chosen in.
                .children(self.theme_draft.as_ref().map(|d| custom_colours(s, d, cx, window)))
                .child(toggle(cx, "gradients", "\u{E790}", "Gradients", "Icons go along the logo's colours. Off: one colour, the theme's accent.", s.gradients, |s, v| s.gradients = v))
                .child(toggle(cx, "colour-blind", "\u{E7B3}", "Colour-blind friendly", "The logo and icons step clearly from dark to light, so their colours are told apart without red and green.", s.colour_blind, |s, v| s.colour_blind = v))
                .child(self.opacity_card(s, cx))
                .child(toggle(cx, "sharp-gallery", "\u{E71E}", "Sharper pictures in the gallery", "Its small pictures kept as big as shown (up to 1920 pixels); the cache uses more disk space.", s.sharp_gallery, |s, v| s.sharp_gallery = v))
                }
                2 => {
                    let browse = App::on(cx, |_, _, cx| {
                        ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, cx| app.change_folder(d.display().to_string(), cx));
                    });
                    let own = App::on(cx, |app, _, cx| app.change_folder(String::new(), cx));
                    let folder = row()
                        .child(btn("Browse…").click(browse))
                        .children((!s.screenshots_folder.is_empty()).then(|| btn("Default").tip("Use Sharecrab's own folder again").click(own)));
                    let now = crate::naming::expand_folder(&s.subfolder_pattern, None);
                    let example = format!("A folder per month or day inside it; now: {}", if now.is_empty() { "none" } else { &now });
                    div()
                        .child(card("\u{E8B7}", "Screenshots folder", &s.screenshots_root().display().to_string(), folder))
                        .child(card("\u{E8F4}", "Subfolders", &example, field("subfolders", s.subfolder_pattern.clone(), App::put(cx, |s, v| s.subfolder_pattern = v)).width(120.0)))
                }
                4 => {
                    let show = App::on(cx, |app, _, cx| {
                        app.run(Action::ActionsToolbar);
                        // It opens on its own thread: what the button says is read again shortly.
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(400)).await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                    });
                    let shown = Action::ALL.iter().filter(|a| !matches!(a, Action::Exit | Action::ActionsToolbar | Action::DisableHotkeys));
                    let ticks = shown.map(|&a| {
                        let set = App::put(cx, move |s, on| {
                            s.toolbar_actions.retain(|x| *x != a);
                            if on {
                                s.toolbar_actions.push(a);
                            }
                        });
                        div().w(gpui::relative(0.5)).child(check(a.label(), s.toolbar_actions.contains(&a), a.label(), set))
                    });
                    div()
                        .child(card("\u{E90F}", "Actions toolbar", "A small bar of buttons that stays on top; drag it by its dots, right-click closes it.", btn(if crate::screens::toolbar_open() { "Hide it" } else { "Show it" }).click(show)))
                        .child(card_below("\u{E700}", "Buttons on the toolbar", "Changes show the next time the toolbar opens.", div().flex().flex_wrap().gap_y(px(4.0)).children(ticks)))
                }
                5 => self.backup_part(s, cx),
                _ => {
                    let local = App::on(cx, |app, _, _| match crate::sharex_import::find_local() {
                        Some(dir) => app.offer_import(crate::sharex_import::read_folder(&dir), false),
                        None => app.toast("ShareX isn't set up on this PC. Use a backup from another PC instead.", true),
                    });
                    let file = App::on(cx, |_, _, cx| {
                        let question = || {
                            let f = rfd::FileDialog::new()
                                .set_title("Pick a ShareX backup (ShareX › Application settings › Export backup)")
                                .add_filter("ShareX backup", &["sxb", "zip"])
                                .pick_file()?;
                            Some(crate::sharex_import::read_backup(&f))
                        };
                        ask(cx, question, |app, found, _| app.offer_import(found, false));
                    });
                    let folder = App::on(cx, |_, _, cx| {
                        let question = || Some(crate::sharex_import::read_folder(&rfd::FileDialog::new().set_title("Pick the ShareX folder (it holds ApplicationConfig.json)").pick_folder()?));
                        ask(cx, question, |app, found, _| app.offer_import(found, false));
                    });
                    let buttons = wrap()
                        .child(btn("From this PC's ShareX…").click(local))
                        .child(btn("From another PC: backup file (.sxb)…").click(file))
                        .child(btn("From a copied ShareX folder…").click(folder));
                    div().child(card_below("\u{E8C8}", "Bring over a ShareX setup", "Settings, folders, hotkeys, online destinations, history and saved files.", buttons))
                }
            }
        }

        /// General: the window, the viewer, starting with Windows, what's shown after a capture.
        fn start_part(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
            let help = if crate::install::is_installed_copy() {
                "Open images and videos here. Turn on to choose file types in Windows. Turn off to remove the viewer from Open with."
            } else {
                "Open images and videos here. Install Sharecrab to use this switch for Windows defaults."
            };
            let viewer = App::with(cx, |app, on: bool, _, cx| {
                let guide = if !on && crate::install::is_installed_copy() { crate::associations::restore_guide() } else { None };
                if crate::associations::toggle(on) {
                    app.viewer_restore = guide;
                    app.edit(cx, |s| s.internal_viewer = on);
                } else {
                    app.toast("Windows could not update the viewer registration. Try again.", true);
                }
            });
            let guide = self.viewer_restore.as_ref().map(|guide| {
                col().mb(px(6.0)).children(guide.lines().map(|l| text(l.to_string())))
            });
            // Read every time: Task Manager's Startup apps switch changes the same setting.
            let starts = App::with(cx, |_, on, _, _| crate::autostart::set_enabled(on));
            div()
                // The test build is only there while its window is, and changes nothing in Windows.
                .when(!cfg!(debug_assertions), |d| {
                    d.child(toggle(cx, "to-tray", "\u{E921}", "Keep running in the tray when closed", "Closing the window leaves Sharecrab by the clock, where its hotkeys keep working.", s.close_to_tray, |s, v| s.close_to_tray = v))
                        .child(text("Sharecrab Viewer").text_size(px(18.0)).line_height(px(24.0)).mb(px(6.0)))
                        .child(card_switch("viewer", "\u{E8B9}", "Use the built-in viewer", help, s.internal_viewer, viewer))
                        .children(guide)
                        .child(rule().my(px(8.0)))
                        .child(card_switch("autostart", "\u{E7E8}", "Start with Windows", "It's also in Task Manager › Startup apps, where it can be switched too.", crate::autostart::is_enabled(), starts))
                        .child(toggle(cx, "start-in-tray", "\u{E921}", "Start in the tray", "When it starts with Windows: quietly by the clock. Off: the window opens, in the middle of the screen.", s.start_in_tray, |s, v| s.start_in_tray = v))
                })
                .child(toggle(
                    cx,
                    "corner-picture",
                    "\u{E91B}",
                    "Picture in the corner after a screenshot",
                    "Shown a few seconds, longer while the pointer is on it. Click it to edit, right-click to close. Not shown over a fullscreen or borderless program.",
                    s.toast_preview,
                    |s, v| s.toast_preview = v,
                ))
                .child(toggle(
                    cx,
                    "notification",
                    "\u{EA8F}",
                    "Notification after each capture",
                    "A Windows notification; click it to open the file. Not for screenshots while the picture in the corner is on.",
                    s.show_notification,
                    |s, v| s.show_notification = v,
                ))
        }

        /// The log, and settings and history as one file.
        fn backup_part(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
            let log = App::with(cx, |app, on: bool, _, cx| {
                app.edit(cx, |s| s.disable_logging = !on);
                crate::applog::set_enabled(on);
            });
            let open_log = btn("Open").tip("Open the log folder").click(|_, _| {
                let _ = std::fs::create_dir_all(crate::applog::folder());
                tasks::open_path(&crate::applog::folder());
            });
            let keep_sub = format!("Each save keeps the previous copy plus one a week, as ShareX; this keeps only the newest {} weekly ones.", s.backup_keep);
            let keep = num("backup-keep", s.backup_keep as f64, 1.0..=100.0, App::put(cx, |s, v: f64| s.backup_keep = v as u32)).enabled(s.backup_cleanup);
            let export = App::on(cx, |app, _, cx| {
                let t = crate::naming::now();
                let name = format!("Sharecrab-{:04}-{:02}-{:02}-backup.zip", t.year, t.month, t.day);
                app.shared.settings().save();
                let question = move || {
                    let to = rfd::FileDialog::new().set_title("Save a Sharecrab backup").set_file_name(name).add_filter("Sharecrab backup", &["zip"]).save_file()?;
                    Some((crate::backup::export(&to, true), to))
                };
                ask(cx, question, |app, (done, to), _| match done {
                    Ok(what) => app.toast(format!("Saved {what} to {} — don't share it: it can hold upload keys.", to.display()), false),
                    Err(e) => app.toast(format!("Couldn't save the backup: {e}"), true),
                });
            });
            let import = App::on(cx, |_, _, cx| {
                let question = || rfd::FileDialog::new().set_title("Open a Sharecrab backup").add_filter("Sharecrab backup", &["zip"]).pick_file();
                ask(cx, question, |app, from, cx| match crate::backup::read(&from) {
                    Ok(Some(r)) => app.restore(r, cx),
                    Err(e) => app.toast(format!("Couldn't read the backup: {e}"), true),
                    // Not a Sharecrab backup: maybe one from ShareX.
                    Ok(None) => app.offer_import(crate::sharex_import::read_backup(&from), false),
                });
            });
            let folder = btn("Open backup folder").click(|_, _| {
                let d = crate::backup::dir();
                let _ = std::fs::create_dir_all(&d);
                tasks::open_path(&d);
            });
            div()
                .child(card(
                    "\u{E7C3}",
                    "Keep a log on this PC",
                    "One file a month in Documents\\Sharecrab\\Logs: how Sharecrab started, its hotkeys, captures, uploads and problems. It never leaves this PC.",
                    row().child(open_log).child(switch("log", !s.disable_logging, log)),
                ))
                .child(card("\u{E81C}", "Clean up old weekly backups", &keep_sub, row().child(keep.boxed()).child(switch("backup-cleanup", s.backup_cleanup, App::put(cx, |s, v| s.backup_cleanup = v)))))
                .child(card_below(
                    "\u{E74E}",
                    "Back up or restore",
                    "Settings and history in one file (it can hold upload keys: don't share it).",
                    wrap().child(btn("Export settings and history…").click(export)).child(btn("Open a Sharecrab backup…").click(import)).child(folder),
                ))
        }

        /// Settings and history from a backup; what's in the history already stays.
        fn restore(&mut self, r: crate::backup::Restored, cx: &mut Context<Self>) {
            let what = if r.settings.is_some() { "settings and " } else { "" };
            let before = self.shared.settings().screenshots_root();
            if let Some(mut restored) = r.settings {
                // Answered questions stay answered on this PC.
                restored.sharex_import_asked = true;
                // (An older backup doesn't know the switch.)
                restored.search_pictures &= self.shared.settings().search_pictures;
                self.edit(cx, |s| *s = restored);
            }
            let mut added = 0;
            for it in r.history {
                if !self.items.iter().any(|i| i.id == it.id || i.path.eq_ignore_ascii_case(&it.path)) {
                    self.items.push(it);
                    added += 1;
                }
            }
            self.items.sort_by_key(|i| std::cmp::Reverse(i.unix));
            let mut oldest_first = self.items.clone();
            oldest_first.reverse();
            history::rewrite(&oldest_first);
            self.toast(format!("Backup restored: {what}{added} history item{}.", s_of(added)), false);
            self.folder_changed(before, cx);
        }
    }

    impl App {
        fn task_part(&mut self, part: usize, s: &Settings, cx: &mut Context<Self>) -> Div {
            match part {
                0 => capture_part(s, cx),
                1 => after_part(s, cx),
                2 => {
                    let formats = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP];
                    let format = dropdown("format", formats.map(|f| f.label()), formats.iter().position(|f| *f == s.image_format), App::put(cx, move |s, i: usize| s.image_format = formats[i]));
                    let quality = num("jpeg-quality", s.jpeg_quality as f64, 10.0..=100.0, App::put(cx, |s, v: f64| s.jpeg_quality = v as u8));
                    let jpeg_sub = format!("Off: every screenshot stays a lossless PNG. On: ones bigger than {} KB become a smaller JPEG (ShareX's default, for small uploads).", s.auto_jpeg_kb);
                    let big = num("jpeg-kb", s.auto_jpeg_kb as f64, 64.0..=65536.0, App::put(cx, |s, v: f64| s.auto_jpeg_kb = v as u32)).suffix(" KB").boxed();
                    div()
                        .child(card("\u{E91B}", "Picture format", "PNG and WebP are lossless: every pixel exactly as on the screen.", format))
                        .child(toggle(cx, "shrink-png", "\u{E74E}", "Make saved PNGs smaller in the background", "With oxipng, same pixels: about 19 % smaller here. Squeezed a few seconds later, checked pixel by pixel, then swapped in.", s.shrink_png, |s, v| s.shrink_png = v))
                        .child(toggle(cx, "fast-png", "\u{E945}", "Save PNGs faster", "Same picture, files about 10 % bigger (13 ms instead of 70 ms for a 1440p screenshot).", s.fast_png, |s, v| s.fast_png = v))
                        .child(card("\u{E790}", "JPEG quality", "For JPEG pictures; higher keeps more detail.", side(quality)))
                        .child(card("\u{E8B7}", "Big screenshots as JPEG", &jpeg_sub, row().child(big).child(switch("auto-jpeg", s.auto_jpeg, App::put(cx, |s, v| s.auto_jpeg = v)))))
                        .children(s.auto_jpeg.then(|| toggle(cx, "auto-jpeg-quality", "\u{E9D2}", "Pick the JPEG quality that fits", "Tries 100 down to 70 to stay under the size.", s.auto_jpeg_quality, |s, v| s.auto_jpeg_quality = v)))
                }
                3 => {
                    let info = crate::naming::NameInfo { process: "firefox".into(), title: "Example".into(), width: 1920, height: 1080, ..Default::default() };
                    let name_sub = format!("Now: {}.png", crate::naming::expand(&s.name_pattern, &info, 1));
                    let window_sub = format!("For active-window captures. Now: {}.png", crate::naming::expand(&s.name_pattern_window, &info, 1));
                    let codes = [
                        "%ra{n}  random letters      %rn{n}  random digits",
                        "%y %mo %d  date      %h %mi %s %ms  time      %unix  seconds since 1970",
                        "%pn  program      %t  window title      %width %height  size",
                    ];
                    div()
                        .child(card("\u{E8AC}", "File name", &name_sub, field("name-pattern", s.name_pattern.clone(), App::put(cx, |s, v| s.name_pattern = v)).width(180.0)))
                        .child(card("\u{E737}", "Window capture's file name", &window_sub, field("window-pattern", s.name_pattern_window.clone(), App::put(cx, |s, v| s.name_pattern_window = v)).width(180.0)))
                        .child(card_below("\u{E946}", "Codes for names", "Put these in a name; they're filled in when the file is saved.", col().children(codes.map(small))))
                }
                4 => {
                    let typed = AI_KEY.lock().map(|k| k.clone()).unwrap_or_default();
                    let has = crate::analyze::has_key();
                    let key = row()
                        .child(
                            field("ai-key", typed, |v, _, _| {
                                if let Ok(mut k) = AI_KEY.lock() {
                                    *k = v;
                                }
                            })
                            .password()
                            .hint(if has { "kept (type to replace)" } else { "none" })
                            .width(160.0),
                        )
                        .child(btn("Keep").small().click(App::on(cx, |app, _, _| {
                            // Nothing typed: the key that's kept stays ("Forget" removes it).
                            let Ok(mut k) = AI_KEY.lock() else { return };
                            if !k.trim().is_empty() {
                                match crate::analyze::set_key(&k) {
                                    Ok(()) => k.clear(),
                                    Err(e) => app.toast(format!("Couldn't keep the key: {e}"), true),
                                }
                            }
                        })))
                        .children(has.then(|| {
                            btn("Forget").small().click(App::on(cx, |app, _, _| {
                                if let Err(e) = crate::analyze::set_key("") {
                                    app.toast(format!("Couldn't remove the key: {e}"), true);
                                }
                            }))
                        }));
                    div()
                        .child(card(
                            "\u{E909}",
                            "Service address",
                            "Any OpenAI-style service: OpenAI, OpenRouter, or one on this PC such as Ollama (http://localhost:11434/v1/chat/completions, no key), so nothing leaves the computer.",
                            field("ai-endpoint", s.ai_endpoint.clone(), App::put(cx, |s, v| s.ai_endpoint = v)).width(230.0),
                        ))
                        .child(card("\u{E945}", "Model", "Which of the service's models answers.", field("ai-model", s.ai_model.clone(), App::put(cx, |s, v| s.ai_model = v)).width(180.0)))
                        .child(card("\u{E8BD}", "Question", "What the \"Analyse a part of the screen\" hotkey asks about that part.", field("ai-prompt", s.ai_prompt.clone(), App::put(cx, |s, v| s.ai_prompt = v)).width(230.0)))
                        .child(card("\u{E8D7}", "Key", "Kept in Windows' Credential Manager, never in a file.", key))
                }
                5 => {
                    let (n, all) = self.read;
                    let read = if s.search_pictures && n < all { format!(" {n} of {all} read.") } else { String::new() };
                    let search = format!("Read and kept on this PC, with the title of a new capture's window. Nothing is sent.{read}");
                    let scale = num("ocr-scale", s.ocr_scale as f64, 1.0..=4.0, App::put(cx, |s, v: f64| s.ocr_scale = v as f32)).step(0.5).suffix("×");
                    div()
                        .child(card("\u{E8D2}", "Language", "Like en, de, fr or ja; empty reads in Windows' own language.", field("ocr-language", s.ocr_language.clone(), App::put(cx, |s, v| s.ocr_language = v)).width(90.0)))
                        .child(card("\u{E71E}", "Enlarge first", "Small text is read better from a bigger picture.", side(scale)))
                        .child(toggle(cx, "ocr-one-line", "\u{E8FD}", "Put all text on one line", "Lines joined with spaces.", s.ocr_single_line, |s, v| s.ocr_single_line = v))
                        .child(toggle(cx, "ocr-copy", "\u{E8C8}", "Copy the text right away", "Straight to the clipboard when it's read.", s.ocr_auto_copy, |s, v| s.ocr_auto_copy = v))
                        .child(toggle(cx, "search-pictures", "\u{E721}", "Search text in pictures", &search, s.search_pictures, |s, v| s.search_pictures = v))
                }
                // Pictures of this part show the webcam's and the sound's options too.
                _ if self.shot.is_some() && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("recording") => recording_part(&Settings { webcam: true, record_desktop_audio: true, ..s.clone() }, &self.shared.wake, cx),
                _ => recording_part(s, &self.shared.wake, cx),
            }
        }
    }

    /// The analysis service's key while it's typed.
    static AI_KEY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

    /// How captures are taken.
    fn capture_part(s: &Settings, cx: &mut Context<App>) -> Div {
        let delay = num("delay", s.capture_delay_secs as f64, 0.0..=60.0, App::put(cx, |s, v: f64| s.capture_delay_secs = v as f32)).step(0.1).suffix(" s").boxed();
        let fixed_sub = match s.custom_region {
            Some([x, y, w, h]) => format!("Used by the fixed-region hotkeys: {w}×{h} at ({x}, {y})."),
            None => "Used by the fixed-region hotkeys; picked on screen the first time.".to_string(),
        };
        let place = s.custom_region.map(|r| {
            let parts = ["x ", "y ", "width ", "height "].into_iter().enumerate().map(|(i, t)| {
                let set = App::put(cx, move |s, v: f64| {
                    if let Some(r) = s.custom_region.as_mut() {
                        r[i] = v as i32;
                    }
                });
                num(format!("fixed-{i}"), r[i] as f64, if i > 1 { 2.0 } else { -20_000.0 }..=20_000.0, set).fmt(move |v| format!("{t}{v:.0}")).boxed()
            });
            let last = s.last_region.map(|_| btn("Use the last region").small().click(App::on(cx, |app, _, cx| app.edit(cx, |s| s.custom_region = s.last_region))));
            card_below("\u{E70F}", "Fixed region's place and size", "In screen pixels.", wrap().children(parts).children(last))
        });
        let auto_sub = format!("A capture every {} s{}.", s.auto_capture_secs, if s.auto_capture_last_region { " of the last region" } else { " of the whole screen" });
        let every = num("auto-secs", s.auto_capture_secs as f64, 1.0..=86_400.0, App::put(cx, |s, v: f64| s.auto_capture_secs = v as u32)).suffix(" s").boxed();
        let last = check("auto-last", s.auto_capture_last_region, "last region", App::put(cx, |s, v| s.auto_capture_last_region = v));
        div()
            .child(toggle(cx, "show-cursor", "\u{E962}", "Show the mouse pointer", "In screenshots.", s.show_cursor, |s, v| s.show_cursor = v))
            .child(toggle(
                cx,
                "stay-fullscreen",
                "\u{E740}",
                "Never take me out of fullscreen games",
                "With a fullscreen game in front nothing pops up: captures take the whole game screen, recordings record it, read through the graphics driver (no black screenshots).",
                s.never_leave_fullscreen,
                |s, v| s.never_leave_fullscreen = v,
            ))
            .child(card("\u{E916}", "Delay before capture", "Time to get the screen ready after the hotkey.", delay))
            .child(toggle(
                cx,
                "see-through",
                "\u{E73F}",
                "Capture windows see-through, with their shadow",
                "Active-window captures keep round corners see-through and the shadow around them (PNG). A plain backdrop shows behind the window a moment while it's taken.",
                s.window_transparent,
                |s, v| s.window_transparent = v,
            ))
            .child(toggle(cx, "fixed-region", "\u{E71E}", "Fixed region", &fixed_sub, s.custom_region.is_some(), |s, on| s.custom_region = on.then(|| s.last_region.unwrap_or([0, 0, 800, 600]))))
            .children(place)
            .child(card(
                "\u{E8FD}",
                "Scrolling capture",
                "Who scrolls the page; its bar can switch either way while it runs.",
                row().child(pick(cx, "Sharecrab scrolls", !s.scroll_yourself, |s| s.scroll_yourself = false)).child(pick(cx, "I scroll myself", s.scroll_yourself, |s| s.scroll_yourself = true)),
            ))
            .child(card("\u{E72C}", "Auto capture", &auto_sub, row().child(every).child(last)))
    }

    /// What happens to a capture: Beautify, an effect, other programs.
    fn after_part(s: &Settings, cx: &mut Context<App>) -> Div {
        let pad_sub = format!("Space ({} px), round corners and a colour background around each saved capture, when Beautify is on in After capture tasks. Pins stay as they are.", s.beautify_pad);
        let space = num("beautify-pad", s.beautify_pad as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.beautify_pad = v as u32)).suffix(" px").boxed();
        let corners = num("beautify-corners", s.beautify_radius as f64, 0.0..=200.0, App::put(cx, |s, v: f64| s.beautify_radius = v as f32)).boxed();
        let colours = [0, 1].map(|i| colour(("beautify-colour", i), s.beautify_colours[i], App::put(cx, move |s, c| s.beautify_colours[i] = c)));
        let beautify = wrap().child("Space around").child(space).child("Corners").child(corners).child("Colours").children(colours);
        let effects = crate::imgtools::Effect::ALL;
        let at = s.effect.min(effects.len() - 1);
        let strength = effects[at].has_strength().then(|| {
            let n = num("effect-strength", s.effect_strength as f64, -100.0..=100.0, App::put(cx, |s, v: f64| s.effect_strength = v as f32));
            card("\u{E9D2}", "Effect strength", "How strong the image effect is.", side(n))
        });
        let actions = s.actions.iter().enumerate().map(|(i, a)| {
            // Changes this action (it's still there when the change comes).
            fn at<T: 'static>(cx: &Context<App>, i: usize, f: impl Fn(&mut settings::ExternalAction, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
                App::put(cx, move |s, v| {
                    if let Some(a) = s.actions.get_mut(i) {
                        f(a, v);
                    }
                })
            }
            let choose = App::on(cx, move |_, _, cx| {
                let question = || rfd::FileDialog::new().add_filter("Programs", &["exe", "bat", "cmd"]).pick_file();
                ask(cx, question, move |app, f, cx| {
                    app.edit(cx, |s| {
                        if let Some(a) = s.actions.get_mut(i) {
                            a.program = f.display().to_string();
                        }
                    });
                });
            });
            wrap()
                .child(check(("action-on", i), a.enabled, "", at(cx, i, |a, v| a.enabled = v)))
                .child(field(format!("action-name-{i}"), a.name.clone(), at(cx, i, |a, v| a.name = v)).hint("name").width(100.0))
                .child(field(format!("action-program-{i}"), a.program.clone(), at(cx, i, |a, v| a.program = v)).hint("program").width(210.0))
                .child(btn("Choose…").id(("action-choose", i)).small().click(choose))
                .child(field(format!("action-args-{i}"), a.args.clone(), at(cx, i, |a, v| a.args = v)).hint("\"%input\"").width(100.0))
                .child(check(("action-hidden", i), a.hidden, "hidden", at(cx, i, |a, v| a.hidden = v)))
                .child(btn("Remove").id(("action-remove", i)).small().click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < s.actions.len() { s.actions.remove(i); }))))
        });
        let add = App::on(cx, |app, _, cx| {
            app.edit(cx, |s| s.actions.push(settings::ExternalAction { name: String::new(), program: String::new(), args: "\"%input\"".into(), enabled: true, hidden: false }));
        });
        div()
            .child(card_below("\u{E790}", "Beautify", &pad_sub, beautify))
            .child(card(
                "\u{E91B}",
                "Image effect",
                "Applied to each capture when Image effect is on in After capture tasks.",
                dropdown("capture-effect", effects.iter().map(|e| e.label()), Some(at), App::put(cx, |s, i| s.effect = i)),
            ))
            .children(strength)
            .child(card_below("\u{E768}", "Actions", "Other programs run on each capture; %input is the file. Tick one to use it.", col().children(actions).child(row().child(btn("Add an action").click(add)))))
    }

    /// A colour on a button that opens a small picker: red, green and blue, the hue, and the
    /// saturation and brightness together.
    fn colour(id: impl Into<ElementId>, c: [u8; 3], set: impl Fn([u8; 3], &mut Window, &mut Cx) + 'static) -> Popup {
        let now = Color32::from_rgb(c[0], c[1], c[2]);
        let face = div().w(px(40.0)).h(px(22.0)).rounded(px(4.0)).border_1().border_color(pal().weak).bg(now).cursor_pointer();
        popup(id, face, move |window, cx| {
            const W: f32 = 220.0;
            let set = std::rc::Rc::new(set);
            // The hue is kept here: a grey or a black has none of its own.
            let kept = window.use_keyed_state("hsva", cx, |_, _| crate::colorpick::to_hsva(now));
            if crate::colorpick::from_hsva(*kept.read(cx)) != now {
                kept.update(cx, |k, _| *k = crate::colorpick::to_hsva(now));
            }
            let hsva = *kept.read(cx);
            let [h, s, v, _] = hsva;
            // A press or drag over an area changes what `f` says of where it is there (0..1 both ways).
            let slide = |id: &'static str, spot: (f32, f32), f: fn([f32; 4], f32, f32) -> [f32; 4]| {
                let (kept, set) = (kept.clone(), set.clone());
                pad(
                    id,
                    move |b, r, _| {
                        let at = pos2(r.left() + r.width() * spot.0, r.top() + r.height() * spot.1);
                        b.ring(at, 6.0, 3.0, Color32::BLACK);
                        b.ring(at, 6.0, 1.5, Color32::WHITE);
                    },
                    move |t, w, cx| {
                        if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left {
                            let x = ((t.at.x - t.rect.left()) / t.rect.width()).clamp(0.0, 1.0);
                            let y = ((t.at.y - t.rect.top()) / t.rect.height()).clamp(0.0, 1.0);
                            let new = f(*kept.read(cx), x, y);
                            kept.update(cx, |k, _| *k = new);
                            let c = crate::colorpick::from_hsva(new);
                            set([c.r(), c.g(), c.b()], w, cx);
                        }
                    },
                )
            };
            let fade = |angle: f32, a: Color32, b: Color32| gpui::linear_gradient(angle, gpui::linear_color_stop(a, 0.0), gpui::linear_color_stop(b, 1.0));
            let hue = |k: f32| crate::colorpick::from_hsva([k, 1.0, 1.0, 1.0]);
            let parts = ["R ", "G ", "B "].into_iter().enumerate().map(|(i, t)| {
                let set = set.clone();
                let change = move |v: f64, w: &mut Window, cx: &mut Cx| {
                    let mut c = c;
                    c[i] = v as u8;
                    set(c, w, cx);
                };
                num(format!("part-{i}"), c[i] as f64, 0.0..=255.0, change).fmt(move |v| format!("{t}{v:.0}")).boxed()
            });
            let rainbow = (0..6).map(|i| div().flex_1().h_full().bg(fade(90.0, hue(i as f32 / 6.0), hue((i + 1) as f32 / 6.0))));
            col()
                .w(px(W))
                .child(row().gap(px(4.0)).children(parts).child(btn("📋").small().tip("Click to copy color values").click(move |_, _| { tasks::copy_text(&format!("{}, {}, {}", c[0], c[1], c[2])); })))
                .child(div().h(px(20.0)).rounded(px(3.0)).bg(now))
                .child(div().relative().h(px(18.0)).flex().children(rainbow).child(div().absolute().inset_0().child(slide("hue", (h, 0.5), |[_, s, v, a], x, _| [x, s, v, a]))))
                .child(
                    div()
                        .relative()
                        .h(px(W * 0.8))
                        .bg(fade(90.0, Color32::WHITE, hue(h)))
                        .child(div().absolute().inset_0().bg(fade(180.0, Color32::TRANSPARENT, Color32::BLACK)))
                        .child(div().absolute().inset_0().child(slide("shade", (s, 1.0 - v), |[h, _, _, a], x, y| [h, x, 1.0 - y, a]))),
                )
                .into_any_element()
        })
    }

    // ------------------------------------------------------------- screen recording

    /// Cameras Windows knows, kept for this run (looked up when the webcam is switched on; no camera
    /// is started for that).
    static CAMS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

    /// Microphones Windows knows, kept for this run (looked up when the picker is first shown).
    static MICS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

    /// A list kept in `at`, looked up the first time.
    fn known(at: &std::sync::Mutex<Option<Vec<String>>>, look: fn() -> Vec<String>) -> Vec<String> {
        at.lock().map(|mut l| l.get_or_insert_with(look).clone()).unwrap_or_default()
    }

    /// Looks the list up again.
    fn look_again(cx: &Context<App>, id: &'static str, at: &'static std::sync::Mutex<Option<Vec<String>>>, look: fn() -> Vec<String>) -> Btn {
        btn("Look again").id(id).small().click(App::on(cx, move |_, _, _| {
            let found = look();
            if let Ok(mut l) = at.lock() {
                *l = Some(found);
            }
        }))
    }

    /// Choose one of these words; what's kept is the word, what's shown is its label.
    fn choose(cx: &Context<App>, id: &'static str, all: Vec<(String, String)>, now: &str, set: impl Fn(&mut Settings, String) + 'static) -> Drop {
        let at = all.iter().position(|(v, _)| v == now);
        let (values, labels): (Vec<String>, Vec<String>) = all.into_iter().unzip();
        dropdown(id, labels, at, App::put(cx, move |s, i: usize| set(s, values[i].clone()))).says(now.to_string())
    }

    fn named(v: &str, label: &str) -> (String, String) {
        (v.to_string(), label.to_string())
    }

    /// A label with its control beside it, the controls under each other.
    fn line(label: &'static str, wide: f32, inner: impl IntoElement) -> Div {
        setsearch::setting(label, "", row().relative().child(text(label).flex_none().w(px(wide))).child(div().flex_1().min_w_0().child(inner)))
    }

    fn recording_part(s: &Settings, wake: &crate::icons::Wake, cx: &mut Context<App>) -> Div {
        let found = crate::record::find_ffmpeg(&s.ffmpeg_path);
        let ff_sub = match &found {
            Some(p) => format!("Only for AV1 in the video converter, when the graphics card can't make it. Using {}", p.display()),
            None => "Only for AV1 in the video converter, when the graphics card can't make it. Not found: install it (winget install ffmpeg) or choose ffmpeg.exe.".to_string(),
        };
        let wake = wake.clone();
        let mut codec_sub = "H.264 plays everywhere. H.265 looks better at the same size, but some browsers and apps can't play it.".to_string();
        if crate::rec_native::mf::H265.ask(move || wake.wake()).is_some_and(|by| by.is_none_or(|name| name.contains("software"))) {
            codec_sub += " Without a graphics card that makes H.265, as on this PC, H.264 gives the better picture.";
        }
        let codec = row().children([settings::H264, settings::H265].map(|c| pick(cx, settings::codec_label(c), s.video_codec == c, move |s| s.video_codec = c.into())));
        let browse = App::on(cx, |_, _, cx| {
            ask(cx, || rfd::FileDialog::new().add_filter("ffmpeg", &["exe"]).pick_file(), |app, f, cx| app.edit(cx, |s| s.ffmpeg_path = f.display().to_string()));
        });
        let ffmpeg = row()
            .child(field("ffmpeg-path", s.ffmpeg_path.clone(), App::put(cx, |s, v| s.ffmpeg_path = v)).hint("found automatically").width(160.0))
            .child(btn("Browse…").click(browse));
        const RATES: [u32; 3] = [24, 30, 60];
        let rates = row().children(RATES.map(|n| pick(cx, format!("{n} FPS"), s.record_fps == n, move |s| s.record_fps = n)));
        // An imported setting can have another one.
        let rate_sub = if RATES.contains(&s.record_fps) { "Pictures a second in videos. More is smoother and makes bigger files.".to_string() } else { format!("Pictures a second in videos. Now {}.", s.record_fps) };
        let delay = num("record-delay", s.record_delay_secs as f64, 0.0..=60.0, App::put(cx, |s, v: f64| s.record_delay_secs = v as u32)).fmt(|v| if v < 1.0 { "right away".into() } else { format!("{v:.0} s") });
        let length = num("record-length", s.record_length_secs as f64, 0.0..=86_400.0, App::put(cx, |s, v: f64| s.record_length_secs = v as u32)).fmt(|v| if v < 1.0 { "never".into() } else { format!("{v:.0} s") });
        let hdr = crate::gpu::HdrMode::ALL;
        let hdr_mode = dropdown("hdr", hdr.iter().map(|m| m.label()), hdr.iter().position(|m| *m == s.hdr_mode), App::put(cx, move |s, i: usize| s.hdr_mode = hdr[i])).width(200.0);
        div()
            .child(card("\u{E714}", "Video", &codec_sub, codec))
            .child(card("\u{E916}", "Frame rate", &rate_sub, rates))
            .child(video_quality(s, cx))
            .child(heading("While recording"))
            .child(toggle(cx, "record-cursor", "\u{E962}", "Show the mouse pointer", "In recordings.", s.record_cursor, |s, v| s.record_cursor = v))
            .child(toggle(cx, "record-highlight", "\u{E7B3}", "Highlight the mouse pointer", "A yellow ring around it, orange while a button is held, so clicks can be followed.", s.record_highlight, |s, v| s.record_highlight = v))
            .child(toggle(cx, "record-bar", "\u{E769}", "Recording bar", "A small bar with the time, pause and stop. Kept out of recordings and screenshots; not shown over fullscreen games.", s.record_bar, |s, v| s.record_bar = v))
            .child(card("\u{E916}", "Start after", "A countdown before recording starts.", delay.boxed()))
            .child(card("\u{E71A}", "Stop by itself after", "Recordings end on their own after this long.", length.boxed()))
            .child(card("\u{E706}", "HDR screens", "How an HDR screen's highlights become a normal video's colours.", hdr_mode))
            .child(toggle(cx, "exact-copy", "\u{E91B}", "Exact copy", "Also keep each recording as an animated .webp beside it, every pixel 0 of 255 off (no sound; not for fullscreen games).", s.exact_copy, |s, v| s.exact_copy = v))
            .child(heading("Replay"))
            .child(replay_cards(s, cx))
            .child(heading("Webcam"))
            .child(webcam_cards(s, cx))
            .child(heading("Sound"))
            .child(sound_cards(s, cx))
            .child(heading("GIF"))
            .child(gif_cards(s, cx))
            .child(heading("Video converter"))
            .child(card("\u{E8B7}", "ffmpeg", &ff_sub, ffmpeg))
    }

    /// The last seconds of the main screen, kept to save them afterwards.
    fn replay_cards(s: &Settings, cx: &mut Context<App>) -> Div {
        let keys = match s.hotkeys.iter().find(|h| h.action == Action::SaveReplay) {
            Some(h) if h.key != 0 => Some(h.text()),
            // (They are added when it's first switched on.)
            None if !s.replay_hotkey_added => Some(settings::replay_hotkey().text()),
            _ => None,
        };
        let saves = keys.map_or("Choose keys to save them in Settings \u{203A} Hotkeys.".into(), |k| format!("{k} saves them."));
        let sub = format!("Keeps the last seconds of your main screen and the PC's sound in memory. {saves} Uses up to {} MB.", crate::replay::most_megabytes(s));
        let lengths = wrap().children([(15, "15 s"), (30, "30 s"), (60, "1 minute")].map(|(n, label)| pick(cx, label, s.replay_seconds == n, move |s| s.replay_seconds = n)));
        let on = toggle(cx, "replay", "\u{E81C}", "Replay", &sub, s.replay, |s, on| s.set_replay(on, crate::native::hotkey_free));
        div().child(on.child(div().mt(px(8.0)).pl(px(40.0)).child(lengths)))
    }

    /// The quality of recordings: fitted to the recording, or a fixed bitrate.
    fn video_quality(s: &Settings, cx: &mut Context<App>) -> Div {
        let m = crate::capture::cursor_monitor();
        let sub = if s.auto_bitrate {
            format!("Fitted to the recording; this screen at {} frames: up to {} kbps. Uses the graphics card's encoder when there is one.", s.record_fps, settings::quality_bitrate_kbps(m.w, m.h, s.record_fps, s.video_quality))
        } else {
            "A fixed bitrate (the original's: 10000 kbps). Uses the graphics card's encoder when there is one.".to_string()
        };
        let auto = check("auto-bitrate", s.auto_bitrate, "Automatic", App::put(cx, |s, v| s.auto_bitrate = v)).tip("1080p at 30 frames 10,000 kbps, 1440p at 30 15,500, 1440p at 60 31,000, 4K at 60 70,000. Still or simple pictures use much less.");
        let mut body = wrap().child(auto);
        if s.auto_bitrate {
            for (i, (name, _, _, measured)) in settings::VIDEO_QUALITY.iter().enumerate() {
                body = body.child(pick(cx, *name, s.video_quality == i as u8, move |s| s.video_quality = i as u8).tip(format!("Measured: {measured}. Still or simple pictures use far less.")));
            }
        } else {
            body = body.child(num("native-bitrate", s.native_bitrate_kbps as f64, 500.0..=100_000.0, App::put(cx, |s, v: f64| s.native_bitrate_kbps = v as u32)).nudge(100.0).suffix(" kbps").boxed());
        }
        card_below("\u{E9D2}", "Quality", &sub, body)
    }

    fn webcam_cards(s: &Settings, cx: &mut Context<App>) -> Div {
        let on = toggle(cx, "webcam", "\u{E714}", "Webcam in recordings", "In a corner of videos and GIFs.", s.webcam, |s, v| s.webcam = v);
        if !s.webcam {
            return on;
        }
        let list = known(&CAMS, crate::webcam::cameras);
        let mut all = vec![named("", "First camera")];
        all.extend(list.iter().map(|c| named(c, c)));
        let mut camera = choose(cx, "camera", all, &s.webcam_device, |s, v| s.webcam_device = v).width(150.0);
        if s.webcam_device.is_empty() {
            camera = camera.says("First camera");
        }
        let camera = wrap().child(camera).child(look_again(cx, "cams-again", &CAMS, crate::webcam::cameras)).children(list.is_empty().then(|| small("no camera connected")));
        let corners = wrap().children(crate::webcam::Corner::ALL.map(|c| pick(cx, c.label(), s.webcam_corner == c, move |s| s.webcam_corner = c)));
        let shape = wrap()
            .child(pick(cx, "Rectangle", !s.webcam_round, |s| s.webcam_round = false))
            .child(pick(cx, "Circle", s.webcam_round, |s| s.webcam_round = true))
            .child(check("webcam-mirror", s.webcam_mirror, "Mirrored", App::put(cx, |s, v| s.webcam_mirror = v)));
        let size = num("webcam-width", s.webcam_width as f64, 5.0..=100.0, App::put(cx, |s, v: f64| s.webcam_width = v as u32)).suffix(" % of the width").slider(114.0);
        let edge = num("webcam-margin", s.webcam_margin as f64, 0.0..=500.0, App::put(cx, |s, v: f64| s.webcam_margin = v as u32)).suffix(" px").boxed();
        let wide = 130.0;
        let options = col()
            .ml(px(8.0))
            .pl(px(10.0))
            .border_l_1()
            .border_color(pal().sep)
            .child(line("Camera", wide, camera))
            .child(line("Where", wide, corners))
            .child(line("Shape", wide, shape))
            .child(line("Size", wide, size))
            .child(line("Distance to the edge", wide, row().child(edge)));
        on.child(div().mt(px(8.0)).pl(px(40.0)).child(options))
    }

    fn sound_cards(s: &Settings, cx: &mut Context<App>) -> Div {
        // Replay keeps the desktop sound whatever recordings take.
        let desktop = (s.record_desktop_audio || s.replay).then(|| {
            let n = num("desktop-volume", s.desktop_volume as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.desktop_volume = v as u32)).log().suffix(" %");
            card("\u{E767}", "Desktop volume", "How loud the desktop sound is in recordings and replay.", side(n))
        });
        let list = known(&MICS, crate::audio::microphones);
        let mut all = vec![named("", "None"), named(settings::DEFAULT_MIC, settings::DEFAULT_MIC)];
        all.extend(list.iter().map(|m| named(m, m)));
        let mut mic = choose(cx, "mic", all, &s.record_mic, |s, v| s.set_record_mic(v)).width(260.0);
        if s.record_mic.is_empty() {
            mic = mic.says("None");
        }
        let microphone = wrap().child("Microphone").child(mic).child(look_again(cx, "mics-again", &MICS, crate::audio::microphones)).children(list.is_empty().then(|| weak("none connected")));
        let volume = (!s.record_mic.is_empty()).then(|| {
            let n = num("mic-volume", s.mic_volume as f64, 0.0..=400.0, App::put(cx, |s, v: f64| s.mic_volume = v as u32)).log().suffix(" %");
            row().child(n.slider(114.0)).child("volume")
        });
        // Greyed out without a microphone.
        let chosen = !s.record_mic.is_empty();
        let replay = check("replay-mic", chosen && s.replay_mic, "Also in replay", App::put(cx, |s, v| {
            if !s.record_mic.is_empty() {
                s.replay_mic = v;
            }
        }))
        .when(!chosen, |d| d.opacity(0.4).cursor_default());
        let replay = wrap().child(replay).child(small("Replay then listens as long as it is on."));
        // Only with a sound to save.
        let wav = App::put(cx, |s, v| {
            if s.record_desktop_audio || !s.record_mic.is_empty() {
                s.audio_wav_files = v;
            }
        });
        div()
            .child(toggle(cx, "desktop-sound", "\u{E767}", "Record desktop sound", "What the computer plays, in recordings. Replay always keeps it.", s.record_desktop_audio, |s, v| s.record_desktop_audio = v))
            .children(desktop)
            .child(card_below("\u{E720}", "Microphone", "In recordings, its own track in the MP4 beside the desktop sound.", col().gap(px(6.0)).child(microphone).children(volume).child(replay)))
            .child(card_switch("wav-files", "\u{E74E}", "Each sound as its own file too", "Saved as .wav beside the recording. GIFs have no sound.", s.audio_wav_files, wav))
    }

    fn gif_cards(s: &Settings, cx: &mut Context<App>) -> Div {
        let fps = num("gif-fps", s.gif_fps as f64, 1.0..=60.0, App::put(cx, |s, v: f64| s.gif_fps = v as u32)).suffix(" fps").boxed();
        let reset = App::put(cx, |s, ()| {
            let d = Settings::default();
            s.video_codec = d.video_codec;
            s.record_fps = d.record_fps;
            s.auto_bitrate = d.auto_bitrate;
            s.video_quality = d.video_quality;
            s.native_bitrate_kbps = d.native_bitrate_kbps;
            s.gif_fps = d.gif_fps;
            s.gif_dither = d.gif_dither;
        });
        div()
            .child(card("\u{E916}", "Frame rate", "Pictures a second in GIFs.", fps))
            .child(toggle(cx, "gif-dither", "\u{E71E}", "Dithering", "Mixes the colours between a GIF's 256 with a fine pattern.", s.gif_dither != "none", |s, v| s.gif_dither = if v { Settings::default().gif_dither } else { "none".into() }))
            .child(card("\u{E72C}", "Reset recording options", "The kind of video, frame rates, quality and GIF settings back to how they started.", btn("Reset").click(move |w, cx| reset((), w, cx))))
    }

    // ------------------------------------------------------------- hotkeys, uploads, About

    const KEYS: &[u32] = &[
        0x2C, 0x13, 0x91, 0x2D, 0x24, 0x23, 0x21, 0x22, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A,
        0x7B, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
    ];

    /// For each row, the earlier row with the same keys: only the first one works.
    fn repeats(all: &[Hotkey]) -> Vec<Option<usize>> {
        all.iter().enumerate().map(|(i, hk)| (hk.key != 0).then(|| all[..i].iter().position(|o| o.key != 0 && o.combo() == hk.combo())).flatten()).collect()
    }

    /// Print Screen for Sharecrab instead of Windows' Snipping Tool, read live: it's the same
    /// switch as in Windows Settings.
    fn print_screen_card(cx: &Context<App>) -> Div {
        let set = App::with(cx, |_, free, _, _| {
            crate::autostart::set_print_screen_free(free);
            crate::native::reload_hotkeys();
        });
        let sub = format!("Instead of Windows' Snipping Tool: the same switch as {PRINT_SCREEN_SETTING} in Windows Settings.");
        card_switch("print-screen", "\u{E765}", "Print Screen opens Sharecrab", &sub, crate::autostart::print_screen_is_free(), set)
    }

    fn hotkey_settings(s: &Settings, problems: &[String], cx: &mut Context<App>) -> Div {
        let taken = (!problems.is_empty()).then(|| {
            col()
                .mb(px(8.0))
                .child(label(&format!("⚠ Taken by another program: {}", problems.join(", ")), pal().red))
        });
        /// Changes one row (it's still there when the change comes).
        fn at<T: 'static>(cx: &Context<App>, i: usize, f: impl Fn(&mut Hotkey, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
            App::put(cx, move |s, v| {
                if let Some(h) = s.hotkeys.get_mut(i) {
                    f(h, v);
                }
            })
        }
        let keys: Vec<u32> = std::iter::once(0).chain(KEYS.iter().copied()).collect();
        let key_names: Vec<SharedString> = keys.iter().map(|k| if *k == 0 { "None".into() } else { settings::key_name(*k).into() }).collect();
        // Drawn as columns, each as wide as its widest.
        let mut columns: [Div; 8] = std::array::from_fn(|i| if i < 7 { col().flex_none() } else { col().flex_1().min_w(px(150.0)) });
        for (i, (hk, same)) in s.hotkeys.iter().zip(repeats(&s.hotkeys)).enumerate() {
            let action = dropdown(format!("hotkey-action-{i}"), Action::ALL.iter().map(|a| a.label()), Action::ALL.iter().position(|a| *a == hk.action), at(cx, i, |h, k: usize| h.action = Action::ALL[k])).width(200.0);
            let values = keys.clone();
            let key = dropdown(format!("hotkey-key-{i}"), key_names.clone(), keys.iter().position(|k| *k == hk.key), at(cx, i, move |h, k: usize| h.key = values[k])).width(110.0).says(settings::key_name(hk.key));
            let remove = btn("✖").id(("hotkey-remove", i)).tip("Remove").click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < s.hotkeys.len() { s.hotkeys.remove(i); })));
            let clash = same.map(|first| format!("⚠ Same keys as \"{}\"", s.hotkeys[first].action.label())).unwrap_or_default();
            let cells = [
                setsearch::setting(hk.action.label(), "", div().relative().child(action)).into_any_element(),
                check(("ctrl", i), hk.ctrl, "Ctrl", at(cx, i, |h, v| h.ctrl = v)).into_any_element(),
                check(("alt", i), hk.alt, "Alt", at(cx, i, |h, v| h.alt = v)).into_any_element(),
                check(("shift", i), hk.shift, "Shift", at(cx, i, |h, v| h.shift = v)).into_any_element(),
                check(("win", i), hk.win, "Win", at(cx, i, |h, v| h.win = v)).into_any_element(),
                key.into_any_element(),
                remove.into_any_element(),
                div().id(("hotkey-same", i)).text_size(px(12.0)).line_height(px(13.0)).children(same.is_some().then(|| label(&clash, pal().red))).tip(clash).into_any_element(),
            ];
            columns = std::array::from_fn({
                let mut pairs = columns.into_iter().zip(cells);
                move |_| pairs.next().map(|(c, cell)| c.child(div().h(px(26.0)).flex().flex_col().justify_center().child(cell))).unwrap_or_else(div)
            });
        }
        // A new row starts without keys, so it never clashes with one that already works.
        let add = App::on(cx, |app, _, cx| app.edit(cx, |s| s.hotkeys.push(Hotkey { action: Action::ActiveMonitor, ctrl: false, alt: false, shift: false, win: false, key: 0 })));
        let reset = App::on(cx, |app, _, cx| app.edit(cx, |s| s.hotkeys = settings::default_hotkeys()));
        div()
            .children(taken)
            .child(div().flex().gap(px(8.0)).children(columns))
            .child(row().mt(px(6.0)).child(btn("➕ Add").click(add)).child(btn("Reset to defaults").click(reset)))
            // The test build changes nothing in Windows.
            .children((!cfg!(debug_assertions)).then(|| print_screen_card(cx).mt(px(12.0))))
            .children(crate::native::adminkeys::possible().then(|| {
                toggle(
                    cx,
                    "admin-keys",
                    "\u{E7EF}",
                    "Hotkeys over administrator programs",
                    "For Print Screen and other hotkeys without Ctrl or Alt, when Task Manager or another administrator program is in front. A small helper runs only then. Windows asks for permission once, to set it up.",
                    s.admin_keys,
                    |s, v| s.admin_keys = v,
                )
                .mt(px(12.0))
            }))
    }

    /// One of several under each other, with a dot at the chosen one.
    fn radio(id: impl Into<ElementId>, on: bool, s: &str, set: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
        let p = pal();
        let dot = div().flex().flex_none().items_center().justify_center().size(px(16.0)).rounded(px(8.0)).border_1().border_color(if on { p.accent } else { p.weak }).bg(p.field).children(on.then(|| div().size(px(8.0)).rounded(px(4.0)).bg(p.accent)));
        reach(row().id(id).relative()).gap(px(6.0)).min_h(px(22.0)).cursor_pointer().child(dot).child(text(s.to_string())).on_click(move |_, w, cx| set(w, cx))
    }

    /// Names with values (headers, form fields), under a title that opens and closes them.
    fn kv_list(title: &'static str, list: &[(String, String)], of: fn(&mut Settings) -> &mut Vec<(String, String)>, window: &mut Window, cx: &mut Context<App>) -> Div {
        let open = window.use_keyed_state(title, cx, |_, _| false);
        let shown = *open.read(cx);
        let head = reach(row().id(title).relative()).min_h(px(22.0)).cursor_pointer().child(icon(if shown { "\u{E70D}" } else { "\u{E76C}" }, 10.0, pal().weak)).child(title).on_click(move |_, _, cx| {
            open.update(cx, |o, cx| {
                *o = !*o;
                cx.notify();
            })
        });
        let rows = list.iter().enumerate().map(|(i, (k, v))| {
            let name = App::put(cx, move |s, t| {
                if let Some(e) = of(s).get_mut(i) {
                    e.0 = t;
                }
            });
            let value = App::put(cx, move |s, t| {
                if let Some(e) = of(s).get_mut(i) {
                    e.1 = t;
                }
            });
            row()
                .gap(px(6.0))
                .child(field(format!("{title}-name-{i}"), k.clone(), name).hint("name").width(160.0))
                .child(field(format!("{title}-value-{i}"), v.clone(), value).hint("value").width(250.0))
                .child(btn("✖").id(SharedString::from(format!("{title}-remove-{i}"))).click(App::on(cx, move |app, _, cx| app.edit(cx, |s| if i < of(s).len() { of(s).remove(i); }))))
        });
        let body = shown.then(|| {
            let add = btn("➕ Add").id(SharedString::from(format!("{title}-add"))).small().click(App::on(cx, move |app, _, cx| app.edit(cx, |s| of(s).push((String::new(), String::new())))));
            col().pl(px(18.0)).gap(px(4.0)).children(rows).child(row().child(add))
        });
        col().child(head).children(body)
    }

    impl App {
        fn page_part(&mut self, page: Page, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
            match page {
                Page::Hotkeys => hotkey_settings(s, &self.hotkey_problems, cx),
                Page::Destinations => self.destinations(s, cx),
                Page::CustomUploader => self.uploader_part(s, window, cx),
                Page::About => self.about_part(s, window, cx),
                _ => div(),
            }
        }

        fn destinations(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
            let services = settings::Service::ALL.iter().enumerate().map(|(i, &svc)| setsearch::setting(svc.label(), "", div().relative().child(radio(("service", i), s.service == svc, svc.label(), App::on(cx, move |app, _, cx| app.edit(cx, |s| s.service = svc))))));
            let more = match s.service {
                settings::Service::Imgur => col()
                    .child(row().child("Client ID").child(field("imgur-id", s.imgur_client_id.clone(), App::put(cx, |s, v| s.imgur_client_id = v)).hint("paste your Imgur Client ID").width(270.0)))
                    .child(small("Imgur gives out no new Client IDs. One you made before still works here."))
                    .child(check("imgur-unofficial", s.imgur_unofficial, "Without a Client ID, use the one of Imgur's website (unofficial)", App::put(cx, |s, v| s.imgur_unofficial = v)))
                    .child(small("Imgur didn't give that ID to Sharecrab and can block it at any time. When Imgur refuses it, the file goes to Catbox and Sharecrab tells you.")),
                settings::Service::Litterbox => col().child(wrap().child("Keep files for").children(["1h", "12h", "24h", "72h"].map(|t| pick(cx, t, s.litterbox_time == t, move |s| s.litterbox_time = t.to_string())))),
                settings::Service::Catbox => col()
                    .child(small("Files stay online; anyone with the link can see them."))
                    .child(row().child("Userhash").child(field("catbox-hash", s.catbox_userhash.clone(), App::put(cx, |s, v| s.catbox_userhash = v)).password().hint("optional").width(270.0)))
                    .child(small("The userhash of a free Catbox account. With it, uploads go into that account and Sharecrab can delete them. Without it, they can't be deleted.")),
                settings::Service::Uguu => col().child(small("Files are deleted after about 3 hours.")),
                settings::Service::Vgyme => col().child(small("For pictures only.")),
                settings::Service::Custom => col().child(row().child(btn("Custom uploader settings…").click(App::on(cx, |app, _, _| app.go(Page::CustomUploader))))),
                svc => self.cloud_part(svc, s, cx),
            };
            col()
                .child(weak("Where captures and files go when they're uploaded."))
                .child(setsearch::setting("Upload every capture after it's taken", "", div().relative().child(check("upload-all", s.upload_image, "Upload every capture after it's taken", App::put(cx, |s, v| s.upload_image = v)))))
                .child(gap(0.0))
                .children(services)
                .child(rule())
                .child(more)
                .child(rule())
                .child(self.test_button(s, cx))
        }

        /// Google Drive, Dropbox, OneDrive: the person's own registration, and signing in.
        fn cloud_part(&self, svc: settings::Service, s: &Settings, cx: &Context<Self>) -> Div {
            let Some(k) = crate::cloud::kind(svc) else { return div() };
            let register = k.register;
            let help = format!("Files go into your own {} and get a link anyone with it can open. {} wants each program registered once, free: ", k.name, k.name) + k.how;
            let (key, name, set): (&str, &str, fn(&mut Settings, String)) = match svc {
                settings::Service::Dropbox => (&s.dropbox_app_key, "App key", |s, v| s.dropbox_app_key = v),
                settings::Service::OneDrive => (&s.onedrive_client_id, "Application (client) ID", |s, v| s.onedrive_client_id = v),
                _ => (&s.gdrive_client_id, "Client ID", |s, v| s.gdrive_client_id = v),
            };
            let secret = (svc == settings::Service::GoogleDrive)
                .then(|| row().child("Client secret").child(field("cloud-secret", s.gdrive_client_secret.clone(), App::put(cx, |s, v| s.gdrive_client_secret = v)).password().width(330.0)));
            let account = if crate::cloud::signed_in(svc) {
                row().child(label(&format!("✔ Signed in to {}", k.name), pal().accent)).child(btn("Sign out").small().click(App::on(cx, move |_, _, _| crate::cloud::sign_out(svc))))
            } else {
                let sign_in = App::on(cx, move |app, _, _| {
                    let (shared, s) = (app.shared.clone(), app.shared.settings());
                    app.toast(format!("Sign in to {} in your browser…", k.name), false);
                    std::thread::spawn(move || {
                        shared.send(match crate::cloud::sign_in(&s, svc) {
                            Ok(false) => return,
                            Ok(true) => Event::Status(format!("Signed in to {}.", svc.short())),
                            Err(e) => Event::Failed(format!("Signing in to {} didn't work: {e}", svc.short())),
                        });
                    });
                });
                row().child(btn(format!("Sign in to {}…", k.name)).tip("Opens the sign-in page in your browser; come back here when it says you're signed in.").click(sign_in))
            };
            col()
                .child(small(help))
                .child(
                    row()
                        .child(btn(format!("Open the {} page", k.name)).small().click(move |_, _| tasks::open_url(register)))
                        .child(btn("Copy the redirect address").small().click(App::on(cx, |app, _, _| { app.copy(crate::cloud::REDIRECT, "Address copied"); }))),
                )
                .child(row().child(name.to_string()).child(field(format!("cloud-{}", svc.short()), key, App::put(cx, set)).width(330.0)))
                .children(secret)
                .child(account)
        }

        /// Upload a tiny picture to the chosen destination and show the link.
        fn test_button(&self, s: &Settings, cx: &Context<Self>) -> Div {
            let test = App::on(cx, |app, _, cx| {
                let s = app.shared.settings();
                let ready = if crate::cloud::kind(s.service).is_some() { Ok(()) } else { crate::upload::effective(&s).map(|_| ()) };
                if let Err(e) = ready {
                    app.upload_test = Some(e);
                    return;
                }
                app.upload_test = Some("Testing…".into());
                let work = move || {
                    let p = std::env::temp_dir().join("sharecrab-test.png");
                    let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([79, 195, 247, 255]));
                    Some(match img.save(&p).map_err(|e| e.to_string()).and_then(|_| crate::upload::send(&s, &p)) {
                        Ok(sent) => {
                            // The tiny picture goes again where that can be done from here.
                            let after = match sent.key {
                                Some(k) if crate::upload::delete_page(&k).is_some() => "The test picture stays online: its host deletes only on a web page.".to_string(),
                                Some(k) => match crate::upload::remove(&s, &k) {
                                    Ok(()) => "The test picture is deleted again.".to_string(),
                                    Err(e) => format!("The test picture couldn't be deleted: {e}"),
                                },
                                None => format!("{}.", crate::upload::why_kept(&sent.link)),
                            };
                            Ok(format!("Test worked: {} {after} {}", sent.link, sent.note.unwrap_or_default()).trim_end().to_string())
                        }
                        Err(e) => Err(format!("Test failed: {e}")),
                    })
                };
                in_background(cx, work, |app, done: Result<String, String>, _| {
                    // Beside the button, unless the page was left meanwhile, and as a message.
                    if app.upload_test.is_some() {
                        app.upload_test = Some(done.clone().unwrap_or_else(|e| e));
                    }
                    app.shared.send(done.map_or_else(Event::Failed, Event::Status));
                });
            });
            wrap().child(btn(format!("Test {} with a tiny picture", s.service.short())).id("test-upload").click(test)).children(self.upload_test.clone().map(weak))
        }

        fn uploader_part(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
            let import = App::on(cx, |_, _, cx| {
                ask(cx, || rfd::FileDialog::new().add_filter("Custom uploader", &["sxcu", "json"]).pick_file(), |app, f, cx| {
                    match std::fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|t| crate::upload::import_sxcu(&t)) {
                        Ok(u) => {
                            app.toast(format!("Imported \"{}\"", u.name), false);
                            app.edit(cx, |s| {
                                s.custom_uploaders.retain(|x| x.name != u.name);
                                s.custom_uploaders.push(u.clone());
                                s.uploader = u;
                                s.service = settings::Service::Custom;
                            });
                        }
                        Err(e) => app.toast(format!("Couldn't import: {e}"), true),
                    }
                });
            });
            let now = &s.uploader;
            let saved = (s.custom_uploaders.len() > 1).then(|| {
                let at = s.custom_uploaders.iter().position(|u| u.name == now.name && u.request_url == now.request_url);
                let pick = App::put(cx, |s, i: usize| {
                    if let Some(u) = s.custom_uploaders.get(i) {
                        s.uploader = u.clone();
                    }
                });
                row().child("Saved uploaders").child(dropdown("custom-list", s.custom_uploaders.iter().map(|u| u.name.clone()), at, pick).width(260.0).says(now.name.clone()))
            });
            let url = App::put(cx, |s, v: String| {
                s.uploader.request_url = v;
            });
            let wide = 110.0;
            let usable = (s.service != settings::Service::Custom && !now.request_url.is_empty())
                .then(|| row().child(btn("Use this uploader for uploads").click(App::on(cx, |app, _, cx| app.edit(cx, |s| s.service = settings::Service::Custom)))));
            col()
                .child(row().child(btn("📂 Import a ShareX uploader file (.sxcu)…").click(import)))
                .children(saved)
                .child(gap(0.0))
                .child(weak("Send captures to your own server or any service that accepts a file upload (HTTP POST)."))
                .child(check("upload-all", s.upload_image, "Upload every capture after it's taken", App::put(cx, |s, v| s.upload_image = v)))
                .child(line("Name", wide, field("up-name", now.name.clone(), App::put(cx, |s, v| s.uploader.name = v)).width(310.0)))
                .child(line("Request URL", wide, field("up-url", now.request_url.clone(), url).hint("https://example.com/upload").width(310.0)))
                .child(line("File form name", wide, field("up-form", now.file_form_name.clone(), App::put(cx, |s, v| s.uploader.file_form_name = v)).width(130.0)))
                .child(line("Link from answer", wide, field("up-link", now.url_template.clone(), App::put(cx, |s, v| s.uploader.url_template = v)).width(310.0)))
                .child(line("Delete link", wide, field("up-delete", now.delete_template.clone(), App::put(cx, |s, v| s.uploader.delete_template = v)).hint("optional").width(310.0)))
                .child(small("Use {response} for the whole answer, or {json:data.link} to read a field of a JSON answer. The delete link is the page that deletes the upload, for servers that give one."))
                .child(kv_list("Headers", &now.headers, |s| &mut s.uploader.headers, window, cx))
                .child(kv_list("Extra form fields", &now.arguments, |s| &mut s.uploader.arguments, window, cx))
                .child(rule())
                .children(usable)
                .children((s.service == settings::Service::Custom).then(|| self.test_button(s, cx)))
        }

        /// About: the program and its version, updates, and GitHub.
        fn about_part(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
            let built = |v: Option<&str>| v.filter(|c| !c.is_empty()).map(|c| format!(" \u{B7} {c}")).unwrap_or_default();
            let version = format!("Version: {}{}{}", crate::updates::shown_version(), built(option_env!("SHARECRAB_COMMIT")), built(option_env!("SHARECRAB_BUILT")));
            let size = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
            let about = format!("{version} \u{B7} {}", human_size(size));
            let copy = App::on(cx, move |app, _, _| {
                app.copy(&format!("{} {version}", crate::APP_NAME), "Version copied.");
            });
            let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
            let links = [
                ("star", "\u{E734}", "Star it on GitHub", "If Sharecrab is useful to you, it helps others find it.", repo.to_string()),
                ("report", "\u{EBE8}", "Report a problem or ask for something", "Tell what happened or what you'd like; it's read and answered there.", format!("{repo}/issues")),
                ("releases", "\u{E8F1}", "Releases and what's new", "Every version with its download and notes.", format!("{repo}/releases")),
                ("licence", "\u{E7C3}", "Licence: GPL-3.0", "The GNU General Public License. The full text is on GitHub.", format!("{repo}/blob/main/LICENSE")),
                ("credits", "\u{E8FD}", "Third-party licences", "The open-source libraries in Sharecrab and their licences.", format!("{repo}/blob/main/CREDITS.md")),
            ];
            div()
                .child(div().mt(px(8.0)).mb(px(14.0)).child(self.about_mark(window, cx)))
                .child({
                    // This version's changes again, when it has notes.
                    let new = crate::updates::NOTES.filter(|n| !crate::updates::whats_new(n).changes.is_empty()).map(|_| {
                        btn("What's new").id("whats-new").click(App::on(cx, |app, _, _| app.installed_note = Some(crate::updates::shown_version())))
                    });
                    card("\u{E8B7}", crate::APP_NAME, &about, row().gap(px(8.0)).children(new).child(btn("Copy").click(copy)))
                })
                .child(self.update_card(cx))
                .child({
                    let when = s.update_when();
                    let pick = App::put(cx, |s, k: usize| s.set_update_when(k));
                    card("\u{E896}", "When an update is found", UPDATE_WHEN_TEXT[when], dropdown("update-when", settings::UPDATE_WHEN, Some(when), pick).width(250.0))
                })
                .child(toggle(
                    cx,
                    "test-versions",
                    "\u{E945}",
                    "Take test versions too",
                    "Versions tried out before a release: new things arrive early, and so may bugs. With this off, only releases are downloaded.",
                    s.check_prerelease,
                    |s, v| s.check_prerelease = v,
                ))
                .children(self.uninstall_card(cx))
                .child(heading("GitHub"))
                .children(links.map(|(id, i, title, sub, url)| link_card(id, i, title, sub, move |_, _| tasks::open_url(&url))))
                .child(small(format!("Data folder: {}", settings::data_dir().display())).mt(px(14.0)))
        }

        /// Uninstalling, for the installed copy only: its setup opens on the same card and asks first.
        fn uninstall_card(&self, cx: &mut Context<Self>) -> Option<Div> {
            let preview = cfg!(debug_assertions) && std::env::var_os("SHARECRAB_PREVIEW_UNINSTALL").is_some();
            if !crate::install::is_installed_copy() && !preview {
                return None;
            }
            let start = App::on(cx, move |app, _, _| match std::env::current_exe().and_then(|me| std::process::Command::new(me).arg("--uninstall").spawn()) {
                Ok(_) => {}
                Err(e) => app.toast(format!("Couldn't open the uninstaller: {e}"), true),
            });
            Some(div().child(card("\u{E74D}", "Uninstall Sharecrab", "Removes Sharecrab from this PC. Your pictures and recordings are kept.", btn("Uninstall").click(start))))
        }

        /// The wordmark on About. Its C is the logo as the loading animation stands still. A click on it (a hidden one: the
        /// pointer stays an arrow) turns it once round, from that picture back to it, slowly at both ends.
        /// Not with Windows animations off.
        fn about_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
            // As wide as this, or as the page in a narrow window (the menus and the margins beside it take the rest).
            const WIDTH: f32 = 260.0;
            const BESIDE: f32 = 445.0;
            let width = (f32::from(window.viewport_size().width) - BESIDE).clamp(100.0, WIDTH);
            let turn = match self.about_spin {
                Some(began) if began.elapsed().as_secs_f32() < crate::icons::TURN => {
                    window.request_animation_frame();
                    crate::icons::turn_at(began.elapsed().as_secs_f32())
                }
                _ => {
                    self.about_spin = None;
                    0.0
                }
            };
            let start = cx.listener(|app, _, _, cx| {
                if app.about_spin.is_none() && crate::icons::animations_on() {
                    app.about_spin = Some(std::time::Instant::now());
                    cx.notify();
                }
            });
            crate::icons::wordmark("about-mark", width, window, cx, |side, window, cx| crate::icons::logo_pose("about-logo", side, turn, window, cx).id("about-logo").on_click(start).into_any_element())
        }

        /// What's known about updates, and the button for the next step.
        fn update_card(&mut self, cx: &mut Context<Self>) -> Div {
            let downloading = crate::updates::progress();
            let offered = self.offered();
            let status = if let Some((v, frac)) = &downloading {
                match frac {
                    Some(f) => format!("Downloading: {v} \u{B7} {}%", (f * 100.0).round() as u32),
                    None => format!("Downloading: {v}\u{2026}"),
                }
            } else if self.update_downloading {
                "Downloading the update\u{2026} Sharecrab restarts by itself when it's ready.".to_string()
            } else if self.update_checking {
                "Checking\u{2026}".to_string()
            } else if let Some(v) = &self.update_ready {
                format!("Version {v} is downloaded. Install now restarts Sharecrab with it.")
            } else if let Some(v) = &offered {
                format!("Version {v} is available.")
            } else {
                self.update_note.clone().unwrap_or_else(|| "Checked on GitHub every hour.".to_string())
            };
            let busy = self.update_checking || self.update_downloading || downloading.is_some();
            let button = if offered.is_some() {
                // Filled blue, like the other main buttons.
                btn(if self.update_ready.is_some() { "Install now" } else { "Download and install" }).main().click(App::on(cx, |app, _, cx| app.install_update(cx)))
            } else {
                btn("Check for updates").click(App::on(cx, |app, _, _| {
                    app.update_checking = true;
                    let shared = app.shared.clone();
                    std::thread::spawn(move || crate::updates::look(&shared, false));
                }))
            }
            .enabled(!busy);
            card("\u{E895}", "Updates", &status, button)
        }
    }

    impl App {
        /// Measure ShareX and Sharecrab side by side on this PC and show who does better where
        /// (the test build only).
        pub(super) fn compare_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            use crate::compare::{Better, Has, AREAS};
            let p = pal();
            let (running, progress, report) = self.compare.as_ref().and_then(|s| s.lock().ok().map(|s| (s.running, s.progress.clone(), s.report.clone()))).unwrap_or_default();
            let sharex_running = !crate::compare::sharex_running().is_empty();
            let option = |id: &'static str, ok: bool, on: bool, says: &'static str, at: fn(&mut App) -> &mut bool| {
                let c = check(id, on, says, App::with(cx, move |app, v, _, _| if ok { *at(app) = v }));
                if ok { c } else { c.opacity(0.4).cursor_default() }
            };
            let run = App::on(cx, move |app, _, _| {
                let st = Arc::new(std::sync::Mutex::new(CompareRun { running: true, ..Default::default() }));
                app.compare = Some(st.clone());
                let start = app.compare_start_sharex && !sharex_running;
                let on_screen = app.compare_on_screen;
                let wake = app.shared.wake.clone();
                std::thread::spawn(move || {
                    let say = |t: &str| {
                        if let Ok(mut s) = st.lock() {
                            s.progress = t.to_string();
                        }
                        wake.wake();
                    };
                    let report = crate::compare::run(start, on_screen, &say);
                    if let Ok(mut s) = st.lock() {
                        s.report = Some(report);
                        s.running = false;
                    }
                    wake.wake();
                });
            });
            let show = report.clone().map(|r| {
                btn("Show the report…").tip("The report sits in one folder with the chart picture, screenshot, recordings and GIFs").click(App::on(cx, move |app, _, _| {
                    // Kept with the pictures and videos it shows (they're replaced by the next run).
                    let dir = r.folder.clone().unwrap_or_else(|| settings::data_dir().join("ShareX comparison"));
                    let _ = std::fs::create_dir_all(&dir);
                    let p = dir.join("report.md");
                    match std::fs::write(&p, r.markdown()) {
                        Ok(()) => tasks::show_in_folder(&p),
                        Err(e) => app.toast(format!("Couldn't save the report: {e}"), true),
                    }
                }))
            });
            let page = col()
                .child(weak(
                    "Measures both programs on this PC: storage, speed, memory and processor use, picture quality and features. \
                     It works in the background, so you can keep using the PC: a fixed test picture is saved and recorded by both programs' \
                     encoders without being shown, and a few seconds of your screen are recorded quietly. It takes about half a minute. \
                     Everything it makes is kept in one folder and replaced by the next run.",
                ))
                .child(
                    option("start-sharex", !sharex_running && !running, self.compare_start_sharex, "Also start ShareX once to time its start (it's closed again afterwards)", |app| &mut app.compare_start_sharex)
                        .mt(px(4.0))
                        .tip(if sharex_running || running { "ShareX is running already: its memory and processor use are read from it as it is." } else { "" }),
                )
                .child(option("on-screen", !running, self.compare_on_screen, "Also screenshot the test picture on screen with both programs (fills the screen for a few seconds; any key or click stops it)", |app| {
                    &mut app.compare_on_screen
                }))
                .child(
                    wrap()
                        .child(btn("Run the comparison").main().enabled(!running).click(run))
                        .children(show)
                        // No spinner: its animation would count as Sharecrab's processor use.
                        .children(running.then(|| weak(progress))),
                );
            let Some(report) = report else { return page.into_any_element() };
            let (c, x, e, u) = report.tally();
            let copied = report.clone();
            let copy = App::on(cx, move |app, _, _| {
                let mut files: Vec<PathBuf> = copied.folder.iter().map(|d| d.join("report.md")).collect();
                files.extend(copied.media.iter().map(|(_, p)| p.clone()));
                match tasks::copy_text_and_files(&copied.markdown(), &files) {
                    Ok(()) => app.toast("Comparison copied, pictures and videos included.", false),
                    Err(e) => app.toast(format!("Couldn't copy: {e}"), true),
                }
            });
            let green = pal().green;
            let mut page = page
                .child(strong(format!("Sharecrab better: {c}   ·   ShareX better: {x}   ·   even: {e}   ·   one side only: {u}")).text_size(px(15.0)).mt(px(6.0)))
                .child(
                    wrap()
                        .child(small(format!("Measured {}", report.when)))
                        // Everything (tables, charts as text bars, what isn't verified) as text to paste anywhere.
                        .child(btn("📋 Copy all").small().tip("Copies the whole comparison: as text where you paste text, and with the chart picture, screenshot, recordings and GIFs where you paste files (a folder, a chat, an e-mail)").click(copy)),
                );
            if !report.charts.is_empty() {
                page = page.child(section("Charts")).child(small("Each pair measured on this PC. The better bar is green.")).children(report.charts.iter().map(|c| compare_chart(c, green)));
            }
            if !report.formats.is_empty() {
                let titles = ["Format", "File", "Compression", "Save time", "Exact pixels", "Closeness", "Colour error (ΔE)"];
                let rows = report.formats.iter().map(|f| {
                    vec![
                        text(f.name.clone()).into_any_element(),
                        text(human_size(f.bytes)).into_any_element(),
                        text(format!("{:.1} : 1", f.ratio)).into_any_element(),
                        text(format!("{:.0} ms", f.ms)).into_any_element(),
                        text(format!("{:.2} %", f.exact * 100.0)).text_color(if f.exact >= 1.0 { green } else { pal().red }).into_any_element(),
                        text(crate::compare::psnr_text(f.psnr)).into_any_element(),
                        text(format!("{:.2}", f.de)).into_any_element(),
                    ]
                });
                page = page
                    .child(section("The test picture in each format"))
                    .child(small("Saved by Sharecrab's own code; JPEG 90 is what ShareX switches to for big screenshots. Compression: how many times smaller than the raw picture."))
                    .child(table(&[0.16, 0.12, 0.14, 0.12, 0.14, 0.13, 0.19], std::iter::once(titles.map(|t| strong(t).into_any_element()).into()).chain(rows)));
            }
            if !report.media.is_empty() {
                page = page.child(section("Pictures and videos from the test"));
                for (i, (what, path)) in report.media.iter().enumerate() {
                    let size = std::fs::metadata(path).map(|m| human_size(m.len())).unwrap_or_else(|_| "gone".into());
                    let path = path.clone();
                    page = page.child(wrap().child(text(what.clone())).child(weak(size)).child(btn("Open").id(("media", i)).small().click(move |_, _| tasks::open_path(&path))));
                }
                if let Some(d) = report.folder.clone() {
                    page = page.child(row().child(btn("Open the folder").small().click(move |_, _| tasks::open_path(&d))));
                }
            }
            for area in AREAS {
                let rows: Vec<_> = report.rows.iter().filter(|r| r.area == area).collect();
                if rows.is_empty() {
                    continue;
                }
                let rows = rows.into_iter().enumerate().map(|(i, r)| {
                    let col = match r.better {
                        Better::Sharecrab => green,
                        Better::ShareX => pal().red,
                        _ => p.weak,
                    };
                    vec![
                        text(r.aspect.clone()).id(SharedString::from(format!("{area}-{i}"))).tip(r.how.clone()).into_any_element(),
                        text(r.sharex.clone()).into_any_element(),
                        text(r.sharecrab.clone()).into_any_element(),
                        strong(r.better.label()).whitespace_nowrap().text_color(col).into_any_element(),
                    ]
                });
                let titles = ["What", "ShareX", "Sharecrab", "Better"].map(|t| strong(t).into_any_element()).into();
                page = page.child(section(area)).child(table(&[0.3, 0.26, 0.26, 0.18], std::iter::once(titles).chain(rows)));
            }
            let n = |h: Has| report.features.iter().filter(|f| f.1 == h).count();
            let title = format!("All {} ShareX actions: {} in Sharecrab, {} partly, {} missing", report.features.len(), n(Has::Hotkey) + n(Has::InApp), n(Has::Partly), n(Has::Missing));
            let features = fold("cmp-features", title, false, window, cx, || {
                let rows = report.features.iter().map(|(name, has, note)| {
                    let col = match has {
                        Has::Hotkey | Has::InApp => green,
                        Has::Partly => p.weak,
                        Has::Missing => pal().red,
                    };
                    vec![text(*name).into_any_element(), text(has.label()).text_color(col).into_any_element(), weak(*note).into_any_element()]
                });
                table(&[0.36, 0.2, 0.44], rows)
            });
            let unverified = fold("cmp-unverified", format!("Not verified yet ({})", crate::compare::UNVERIFIED.len()), true, window, cx, || {
                col().children(crate::compare::UNVERIFIED.iter().map(|(what, why)| flowing(&[(what, p.text, true), (why, p.weak, false)])))
            });
            page.child(features.mt(px(8.0)))
                .children(report.notes.iter().map(|n| small(n.clone())))
                .child(section("Where Sharecrab stands on everything else"))
                .child(small("Points the tables above can't settle by measuring both programs: better, on par, worse, or honestly unknown."))
                .children(crate::compare::STANDING.iter().map(|(what, v, why)| {
                    let col = match *v {
                        "better" => green,
                        "worse" => pal().red,
                        _ => p.weak,
                    };
                    flowing(&[(v, col, true), (what, p.text, true), (why, p.weak, false)])
                }))
                .child(unverified.mt(px(6.0)))
                .into_any_element()
        }
    }

    fn section(s: &'static str) -> Div {
        text(s).text_size(px(18.0)).line_height(px(24.0)).mt(px(8.0))
    }

    /// Lines of cells, every other one marked; `wide` is each column's share of the width.
    fn table(wide: &[f32], rows: impl Iterator<Item = Vec<AnyElement>>) -> Div {
        div().flex().flex_col().children(rows.enumerate().map(|(i, cells)| {
            let cells = cells.into_iter().zip(wide).map(|(c, w)| div().w(gpui::relative(*w)).min_w_0().child(c));
            row().gap(px(14.0)).px(px(4.0)).py(px(3.0)).bg(if i % 2 == 1 { pal().tile } else { Color32::TRANSPARENT }).children(cells)
        }))
    }

    /// Pieces of one text, each with its colour and whether it's bold, going on over the lines.
    fn flowing(parts: &[(&str, Color32, bool)]) -> Div {
        let mut all = String::new();
        let mut looks = Vec::new();
        for (s, c, bold) in parts {
            let from = all.len();
            all.push_str(s);
            looks.push((from..all.len(), gpui::HighlightStyle { color: Some((*c).into()), font_weight: bold.then_some(gpui::FontWeight::BOLD), ..Default::default() }));
            all.push_str("  ");
        }
        div().min_w_0().child(gpui::StyledText::new(all).with_highlights(looks))
    }

    /// A title that shows or hides what's under it.
    fn fold(id: &'static str, title: String, open: bool, window: &mut Window, cx: &mut Cx, inside: impl FnOnce() -> Div) -> Div {
        let st = window.use_keyed_state(id, cx, |_, _| open);
        let open = *st.read(cx);
        let head = row().id(id).cursor_pointer().child(icon(if open { "\u{E70D}" } else { "\u{E76C}" }, 10.0, pal().weak)).child(text(title));
        let head = reach(head.relative()).on_click(move |_, _, cx| {
            st.update(cx, |s, cx| {
                *s = !*s;
                cx.notify();
            })
        });
        col().child(head).children(open.then(|| inside().pl(px(18.0))))
    }

    /// One chart: its title, then a bar for ShareX and one for Sharecrab, scaled to the larger.
    fn compare_chart(c: &crate::compare::Chart, green: Color32) -> Div {
        use crate::compare::Better;
        let (p, better) = (pal(), c.better());
        let hint = if c.lower_better { "smaller is better" } else { "bigger is better" };
        let max = c.sharex.max(c.sharecrab).max(1e-9);
        let bars = [("ShareX", c.sharex, Better::ShareX), ("Sharecrab", c.sharecrab, Better::Sharecrab)].map(|(name, v, side)| {
            let best = better == side;
            let bar = div().h_full().rounded(px(3.0)).w(gpui::relative((v / max) as f32)).min_w(px(if v > 0.0 { 3.0 } else { 0.0 })).bg(if best { green } else { p.weak.gamma_multiply(0.7) });
            let value = if best { strong(c.value(v)).text_color(green) } else { text(c.value(v)) };
            row()
                .child(weak(name).flex_none().w(px(72.0)))
                .child(div().flex_1().min_w(px(40.0)).h(px(16.0)).rounded(px(3.0)).bg(p.weak.gamma_multiply(0.12)).child(bar))
                .child(value.flex_none().w(px(90.0)).whitespace_nowrap())
        });
        col().max_w(px(720.0)).my(px(4.0)).child(wrap().child(strong(c.title.clone())).child(small(format!("{} · {hint}", c.area)))).children(bars)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn repeated_hotkeys_point_at_the_first() {
            let hk = |key, ctrl| Hotkey { action: Action::Region, ctrl, alt: false, shift: false, win: false, key };
            // Rows without keys never clash.
            assert_eq!(repeats(&[hk(0x2C, true), hk(0, true), hk(0x2C, false), hk(0x2C, true), hk(0, true), hk(0x2C, true)]), [None, None, None, Some(0), None, Some(0)]);
        }
    }
}

mod dialogs {
    //! Questions and results over the page, and the small windows of their own.

    use super::*;
    use crate::sharex_import::FileAction;
    use gpui::{Pixels, Point, WeakEntity, WindowKind};

    const UPDATE_SIZE: (f32, f32) = (460.0, 270.0);

    impl App {
        /// Whether a question or result is open over the page (going back waits for it).
        pub(super) fn dialog_open(&self) -> bool {
            self.takeover.is_some()
                || self.ocr.is_some()
                || self.clip.is_some()
                || !self.after_view.is_empty()
                || self.after_upload.is_some()
                || self.leaving.is_some()
                || self.installed_note.is_some()
                || self.update_over_page()
                || self.deleting.is_some()
                || self.move_asked.is_some()
                || self.waiting.as_ref().is_some_and(|w| w.open)
                || self.over_questions()
        }

        /// One of those in front of the questions that Esc answers.
        fn over_questions(&self) -> bool {
            !self.before_view.is_empty() || self.qr.is_some() || self.text_upload.is_some() || self.link_upload.is_some() || self.import_report.is_some() || self.import.is_some()
        }

        /// What's open over the page, the one in front last.
        pub(super) fn dialogs(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
            let all = [
                self.takeover_view(cx),
                self.ocr_view(cx),
                self.clip_view(window, cx),
                self.after_capture_view(window, cx),
                self.after_upload_view(window, cx),
                // Pictures of the app show the editor, and its question, inside the main window.
                if self.shot.is_some() { self.leaving_view(cx) } else { None },
                self.installed_view(cx),
                self.update_view(cx),
                self.before_upload_view(s, window, cx),
                self.qr_view(window, cx),
                self.text_upload_view(cx),
                self.link_upload_view(cx),
                self.import_report_view(cx),
                self.import_view(window, cx),
                self.delete_view(cx),
                self.move_view(cx),
                self.waiting_view(cx),
            ];
            all.into_iter().flatten().collect()
        }

        fn leave_pictures(&mut self) {
            self.move_asked = None;
            self.move_from.clear();
        }

        fn move_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
            let (from, to, found) = self.move_asked.as_ref()?;
            let says = format!("{} file{}, {}, from {} to {}", found.files, s_of(found.files), human_size(found.bytes), from.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(" and "), to.display());
            let answer = App::with(cx, |app, k: usize, _, _| match app.move_asked.as_ref().filter(|_| k == 1).map(|(from, to, _)| (from.clone(), to.clone())) {
                Some((from, to)) => app.start_move(from, to),
                None => app.leave_pictures(),
            });
            let body = col().child(ask_head("\u{E8B7}", "Move your old pictures too?", says)).child(ask_buttons(&[("Leave", false), ("Move", true)], answer));
            Some(over("move-pictures", 480.0, |_, _| {}, body).into_any_element())
        }

        /// No room for a capture or a recording: where to make some, another folder, or let it go.
        fn waiting_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
            let w = self.waiting.as_ref().filter(|w| w.open)?;
            let when = if w.full { "there's room" } else { "the folder works again" };
            let says = match w.captures.len() {
                0 => w.says.clone(),
                1 => format!("{} Your capture waits here, and is saved as soon as {when}.", w.says),
                n => format!("{} Your {n} captures wait here, and are saved as soon as {when}.", w.says),
            };
            let folder = w.folder.clone();
            let change = App::on(cx, |_, _, cx| {
                ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, cx| app.change_folder(d.display().to_string(), cx))
            });
            let held = w.captures.len() + w.files.len();
            let discard = (held > 0).then(|| {
                let label = if held == 1 { "Discard".into() } else { format!("Discard all {held}") };
                btn(label).id("discard").size(120.0, 32.0).click(App::on(cx, |app, _, cx| app.discard_waiting(cx)))
            });
            let buttons = row()
                .justify_between()
                .mt(px(12.0))
                .child(row().gap(px(10.0)).child(btn("Open folder").size(120.0, 32.0).click(move |_, _| tasks::open_path(&folder))).child(btn("Change folder").main().size(140.0, 32.0).click(change)))
                .children(discard);
            let title = if w.full { "The drive is full" } else { "Not saved yet" };
            Some(dialog("not-saved", title, 520.0, App::on(cx, |app, _, cx| app.close_waiting(cx)), col().child(text(says)).child(buttons)).into_any_element())
        }

        /// The keys of what's open over the page. Esc answers the update questions (and the editor's);
        /// the others wait for a button. Returns whether one took the key.
        pub(super) fn dialog_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
            if self.waiting.as_ref().is_some_and(|w| w.open) {
                if e.keystroke.key == "escape" && !e.is_held {
                    self.close_waiting(cx);
                    return true;
                }
                return false;
            }
            if self.move_asked.is_some() && e.keystroke.key == "escape" {
                self.leave_pictures();
                return true;
            }
            if self.deleting.is_some() {
                let yes = e.keystroke.key == "enter";
                let takes = (yes || e.keystroke.key == "escape") && !for_control(e, window, cx);
                if takes && !e.is_held && !e.keystroke.modifiers.modified() {
                    self.delete_asked(yes, cx);
                }
                return takes;
            }
            if self.over_questions() {
                return false;
            }
            if e.keystroke.key == "escape" {
                if self.update_over_page() {
                    self.update_hidden = true;
                    return true;
                }
                if self.installed_note.take().is_some() {
                    return true;
                }
            }
            self.shot.is_some() && self.leaving_key(e, cx)
        }

        /// Say how something went: what was done, or why it couldn't be.
        fn say(&mut self, r: Result<String, String>) {
            match r {
                Ok(m) => self.toast(m, false),
                Err(e) => self.toast(e, true),
            }
        }

        /// Ask where to save a picture, and save it there.
        fn save_as(&mut self, img: Arc<image::RgbaImage>, name: &'static str, cx: &mut Context<Self>) {
            let save = move || {
                let to = rfd::FileDialog::new().add_filter("PNG picture", &["png"]).set_file_name(name).save_file()?;
                Some(img.save(&to).map(|_| format!("Saved {}", to.display())).map_err(|e| e.to_string()))
            };
            ask(cx, save, |app, r, _| app.say(r));
        }

        // ------------------------------------------------------------- hotkeys taken by another program

        /// Hotkeys are held by another program; offer to take them over.
        fn takeover_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let t = self.takeover.clone()?;
            let p = pal();
            let mut who = Vec::new();
            if t.snipping {
                who.push("the Windows Snipping Tool (Print Screen key)");
            }
            if t.sharex {
                who.push("ShareX, which is still running");
            }
            let why = if who.is_empty() {
                "Another program is using them. Sharecrab can try to take them back, or you can pick other keys.".to_string()
            } else {
                format!("They're held by {}. Sharecrab can take them over for you.", who.join(" and "))
            };
            let settings = |_: &mut Window, _: &mut Cx| tasks::open_url_any(PRINT_SCREEN_SETTING_PAGE);
            let mut body = col()
                .items_center()
                .text_center()
                .child(strong("Hotkeys taken by another program").text_size(px(16.0)))
                .child(icon("\u{E765}", 34.0, p.accent).my(px(4.0)))
                .child(strong("These shortcuts can't be used right now:"))
                .children(self.hotkey_problems.iter().map(|s| text(s.clone()).text_color(p.accent)))
                .child(weak(why).max_w_full().mt(px(6.0)));
            if t.tried {
                body = body
                    .child(text("Some keys are still taken. Windows may only free Print Screen after you sign out once, or switch this setting off:").max_w_full().text_color(pal().red).mt(px(4.0)))
                    .child(reach(div().id("setting").relative()).max_w_full().text_color(p.accent).cursor_pointer().hover(|d| d.underline()).child(PRINT_SCREEN_SETTING).on_click(move |_, w, cx| settings(w, cx)).tip("Opens this page in Windows Settings"));
            }
            let wide = if t.tried { 104.0 } else { 130.0 };
            let take = App::on(cx, move |app, _, _| {
                if let Some(t) = app.takeover.as_mut() {
                    t.tried = true;
                }
                app.toast("Taking the hotkeys over…", false);
                take_over_hotkeys(t.snipping, t.sharex);
            });
            let pick = App::on(cx, |app, _, _| {
                app.go(Page::Hotkeys);
                app.takeover = None;
            });
            let mut buttons = row().justify_center().mt(px(10.0)).child(btn("Take them over").main().size(wide, 30.0).click(take));
            if t.tried {
                buttons = buttons.child(btn("Windows settings").size(wide, 30.0).tip(format!("Opens {PRINT_SCREEN_SETTING}.\nSwitch it off so Print Screen is free for Sharecrab.")).click(settings));
            }
            buttons = buttons.child(btn("Pick other keys").size(wide, 30.0).click(pick)).child(btn("Not now").size(wide, 30.0).click(App::on(cx, |app, _, _| app.takeover = None)));
            Some(over("takeover", if t.tried { 500.0 } else { 440.0 }, |_, _| {}, body.child(buttons)).into_any_element())
        }

        // ------------------------------------------------------------- bringing a ShareX setup over

        /// Offer to bring over a ShareX setup found in a folder or backup file.
        pub(super) fn offer_import(&mut self, found: Result<crate::sharex_import::Found, String>, automatic: bool) {
            match found {
                Ok(found) => {
                    let mut choices = crate::sharex_import::Choices::default();
                    // A backup from another PC points at folders that may not exist here.
                    choices.use_folder = found.folder.is_some();
                    // Suggested: move ShareX's screenshots folder over to Sharecrab's (a rename, with a
                    // link left behind). Other places are left where they are unless changed.
                    if let Some(shots) = found.folder.as_ref().map(|f| f.join("Screenshots")) {
                        if found.locations.iter().any(|l| l.path == shots) {
                            choices.transfer.push((shots, FileAction::Move));
                        }
                    }
                    self.import = Some(ImportPrompt { found, choices, running: false, automatic });
                }
                Err(e) => self.toast(format!("Couldn't read that ShareX setup: {e}"), true),
            }
        }

        fn import_report_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let (done, skipped) = self.import_report.as_ref()?;
            let mut list = col().children(done.iter().map(|d| label(&format!("✔ {d}"), pal().text)));
            if !skipped.is_empty() {
                list = list.child(strong("Not brought over:").mt(px(6.0))).children(skipped.iter().map(|k| weak(format!("• {k}"))));
            }
            let body = col().child(scroll("import-report-list", list).most(360.0)).child(row().justify_center().mt(px(6.0)).child(btn("Done").size(120.0, 30.0).click(App::on(cx, |app, _, _| app.import_report = None))));
            Some(dialog("import-report", "Your ShareX setup is here", 480.0, App::on(cx, |app, _, _| app.import_report = None), body).into_any_element())
        }

        fn import_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let im = self.import.as_mut()?;
            let moving_shots = im.found.folder.as_ref().map(|f| f.join("Screenshots")).is_some_and(|s| action_for(&im.choices.transfer, &s) == FileAction::Move);
            if moving_shots {
                // The folder becomes Sharecrab's, so new captures simply go there.
                im.choices.use_folder = false;
            }
            let p = pal();
            let (f, c) = (&im.found, &im.choices);
            let tick = |id: &'static str, ok: bool, on: bool, s: &'static str, set: fn(&mut crate::sharex_import::Choices, bool)| {
                if !ok {
                    return check(id, on, s, |_, _, _| {}).opacity(0.4).cursor_default();
                }
                check(id, on, s, App::with(cx, move |app, v, _, _| {
                    if let Some(im) = app.import.as_mut() {
                        set(&mut im.choices, v);
                    }
                }))
            };
            let mut body = col()
                .child(strong("Bring over your ShareX setup?").text_size(px(16.0)))
                .child(weak(format!("Found ShareX at {}", f.label)))
                .child(text(format!("It has: {}.", f.summary())).mb(px(6.0)))
                .child(tick("import-settings", f.app.is_some(), c.settings, "Settings: capture, image, file names, recording, text reading", |c, v| c.settings = v));
            body = if moving_shots {
                body.child(label(&format!("✔ New captures go to Sharecrab's folder ({}), together with your moved ShareX screenshots", c.own_folder.display()), p.accent))
            } else {
                body.child(tick("import-folder", f.app.is_some() && c.settings && f.folder.is_some(), c.use_folder, "Keep saving new captures in ShareX's screenshots folder", |c, v| c.use_folder = v))
            };
            body = body
                .child(tick("import-hotkeys", f.hotkeys.is_some(), c.hotkeys, "Hotkeys", |c, v| c.hotkeys = v))
                .child(tick("import-destinations", f.uploaders.is_some(), c.destinations, "Online destinations and custom uploaders", |c, v| c.destinations = v))
                .child(tick("import-history", f.history_db.is_some(), c.history, "History and saved files, with their online links", |c, v| c.history = v))
                .child(gap(0.0));
            if f.locations.is_empty() {
                body = body.child(weak("No saved files were found on this PC."));
            } else {
                body = body.child(strong("Places where ShareX saved files:"));
                for (i, loc) in f.locations.iter().enumerate() {
                    let path = loc.path.display().to_string();
                    let all = [FileAction::Leave, FileAction::Copy, FileAction::Move];
                    let now = action_for(&c.transfer, &loc.path);
                    let at = loc.path.clone();
                    let pick = App::with(cx, move |app, k: usize, _, _| {
                        if let Some(im) = app.import.as_mut() {
                            set_action(&mut im.choices.transfer, &at, all[k]);
                        }
                    });
                    let what = div().id(("place", i)).w(px(280.0)).min_w_0().child(div().w(px(280.0)).truncate().child(path.clone())).child(small(format!("{} files, {} · {}", loc.files, human_size(loc.bytes), loc.why))).tip(path);
                    body = body.child(row().child(what).child(dropdown(format!("place-{i}"), all.map(|a| a.label()), all.iter().position(|a| *a == now), pick).width(170.0)));
                }
                let copy_bytes: u64 = f.locations.iter().filter(|l| action_for(&c.transfer, &l.path) == FileAction::Copy).map(|l| l.bytes).sum();
                let moving = c.transfer.iter().any(|t| t.1 == FileAction::Move);
                if c.transfer.is_empty() {
                    body = body.child(small("Files stay where they are and still show in your history."));
                }
                if copy_bytes > 0 {
                    body = body.child(small(format!("Copy: {} more disk space; ShareX keeps its own files.", human_size(copy_bytes))));
                }
                if moving {
                    body = body
                        .child(small("Move: the folder is renamed into Sharecrab (instant, no extra space). The files are no longer in two places."))
                        .child(tick("import-link", true, c.leave_link, "Leave a link at the old place so pinned folders, shortcuts and ShareX keep working", |c, v| c.leave_link = v));
                    if !c.leave_link {
                        body = body.child(small("Without it, pins and shortcuts to the old folder break and ShareX loses these files.").text_color(pal().red));
                    }
                }
            }
            body = if im.running {
                body.child(row().mt(px(8.0)).child(spinner(window)).child("Bringing it over…"))
            } else {
                let mut buttons = row().justify_center().mt(px(8.0)).child(btn("Bring it over").main().size(140.0, 30.0).click(App::on(cx, |app, _, _| app.bring_over()))).child(btn("Not now").size(140.0, 30.0).click(App::on(cx, |app, _, _| app.import = None)));
                if im.automatic {
                    buttons = buttons.child(btn("Don't ask again").size(140.0, 30.0).click(App::on(cx, |app, _, cx| {
                        app.edit(cx, |s| s.sharex_import_asked = true);
                        app.import = None;
                    })));
                }
                body.child(buttons)
            };
            Some(over("import", 470.0, |_, _| {}, body).into_any_element())
        }

        fn bring_over(&mut self) {
            let Some(im) = self.import.as_mut() else { return };
            im.running = true;
            let (found, choices, history, shared) = (im.found.clone(), im.choices.clone(), self.items.clone(), self.shared.clone());
            tasks::spawn(move || {
                let out = crate::sharex_import::apply(&found, choices, &shared.settings(), &history);
                shared.send(Event::ShareXImported(Box::new(out)));
            });
        }

        // ------------------------------------------------------------- QR codes, uploading text, links and folders

        fn qr_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let q = self.qr.as_mut()?;
            if q.text != q.shown_for {
                q.shown_for = q.text.clone();
                q.img = if q.text.is_empty() { None } else { crate::extras::qr_image(&q.text, 8).ok() };
                if let Some(old) = q.pic.take() {
                    old.free(cx);
                }
                // Made in the size it's shown, so its squares stay sharp.
                let side = (QR_SIDE * window.scale_factor()).round() as u32;
                q.pic = q.img.as_ref().map(|img| Pic::exact(&image::imageops::resize(img, side, side, image::imageops::FilterType::Nearest)));
            }
            let top = if q.editable {
                let set = App::with(cx, |app, t, _, _| {
                    if let Some(q) = app.qr.as_mut() {
                        q.text = t;
                    }
                });
                field("qr-text", q.text.clone(), set).hint("Type a link or any text").rows(2, 8).into_any_element()
            } else {
                weak(q.text.clone()).into_any_element()
            };
            let there = q.img.is_some();
            let copy = App::on(cx, |app, _, _| {
                if let Some(img) = app.qr.as_ref().and_then(|q| q.img.as_ref()) {
                    let r = tasks::copy_image(img).map(|_| "QR code copied".to_string());
                    app.say(r);
                }
            });
            let save = App::on(cx, |app, _, cx| {
                if let Some(img) = app.qr.as_ref().and_then(|q| q.img.clone()) {
                    app.save_as(Arc::new(img), "qr-code.png", cx);
                }
            });
            let copy_text = App::on(cx, |app, _, _| {
                if let Some(text) = app.qr.as_ref().map(|q| q.text.clone()) {
                    app.copy(&text, "Text copied");
                }
            });
            let body = col()
                .child(top)
                .child(row().justify_center().child(match &q.pic {
                    Some(p) => p.sized(QR_SIDE, QR_SIDE),
                    None => weak(if q.text.is_empty() { "Type something to make a QR code." } else { "This is too long for a QR code." }),
                }))
                .child(row().child(btn("Copy picture").enabled(there).click(copy)).child(btn("Save…").enabled(there).click(save)).child(btn("Copy text").click(copy_text)));
            let close = App::on(cx, |app, _, cx| {
                if let Some(pic) = app.qr.take().and_then(|q| q.pic) {
                    pic.free(cx);
                }
            });
            Some(dialog("qr", "QR code", 320.0, close, body).into_any_element())
        }

        fn text_upload_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let t = self.text_upload.clone()?;
            let send = App::on(cx, |app, _, _| match crate::extras::text_file(app.text_upload.as_deref().unwrap_or_default()) {
                Ok(p) => {
                    app.text_upload = None;
                    app.upload_path(&p);
                }
                Err(e) => app.toast(e, true),
            });
            let body = col()
                .child(weak("Uploaded as a .txt file to your chosen destination."))
                .child(field("text-upload-text", t.clone(), App::with(cx, |app, t, _, _| app.text_upload = app.text_upload.is_some().then_some(t))).rows(10, 20))
                .child(row().child(btn("Upload").enabled(!t.trim().is_empty()).click(send)));
            Some(dialog("text-upload", "Upload text", 460.0, App::on(cx, |app, _, _| app.text_upload = None), body).into_any_element())
        }

        fn link_upload_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
            let link = self.link_upload.clone()?;
            let ok = is_link(&link);
            let body = col()
                .child(weak("The file the link points to is saved in your screenshots folder and uploaded to your chosen destination (up to 200 MB)."))
                .child(
                    div()
                        // Enter in the box uploads; leaving the box doesn't.
                        .capture_key_down(cx.listener(|app, e: &gpui::KeyDownEvent, _, cx| {
                            if e.keystroke.key == "enter" && app.link_upload.as_deref().is_some_and(is_link) {
                                app.send_link();
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(field("link-upload-link", link, App::with(cx, |app, t, _, _| app.link_upload = app.link_upload.is_some().then_some(t))).hint("https://\u{2026}")),
                )
                .child(row().child(btn("Upload").enabled(ok).click(App::on(cx, |app, _, _| app.send_link()))));
            Some(dialog("link-upload", "Upload from a link", 460.0, App::on(cx, |app, _, _| app.link_upload = None), body).into_any_element())
        }

        fn send_link(&mut self) {
            if let Some(l) = self.link_upload.take() {
                tasks::upload_from_link(self.shared.clone(), l.trim().to_string());
            }
        }

        pub(super) fn upload_folder(&mut self, dir: PathBuf) {
            let shared = self.shared.clone();
            self.toast(format!("Packing {}…", dir.display()), false);
            tasks::spawn(move || match crate::extras::zip_folder(&dir) {
                Ok(zip) => {
                    let item = Item {
                        id: history::new_id(),
                        kind: Kind::File,
                        path: zip.to_string_lossy().into_owned(),
                        time: crate::naming::now().text(),
                        unix: crate::naming::unix_time(),
                        url: String::new(),
                        uploads: Vec::new(),
                        source: "Folder upload".into(),
                        width: 0,
                        height: 0,
                        bytes: std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0),
                        window: String::new(),
                    };
                    shared.send(Event::Captured(item.clone()));
                    tasks::start_upload(shared, item);
                }
                Err(e) => shared.send(Event::Failed(format!("Couldn't pack the folder: {e}"))),
            });
        }

        pub(super) fn ocr_file(&mut self, p: &Path, cx: &mut Context<Self>) {
            let p = p.to_path_buf();
            in_background(cx, move || Some(crate::imgtools::open(&p)), |app, img, _| match img {
                Ok(img) => tasks::start_ocr(app.shared.clone(), img),
                Err(e) => app.toast(format!("Couldn't open the picture: {e}"), true),
            });
        }

        // ------------------------------------------------------------- updates

        /// The update question is shown inside the app's window.
        fn update_over_page(&self) -> bool {
            !self.update_hidden && self.page != Page::About && self.update_window.is_none() && self.offered().is_some()
        }

        fn update_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let body = self.update_body(cx).filter(|_| self.update_over_page())?;
            Some(over("update-popup", 440.0, App::on(cx, |app, _, _| app.update_hidden = true), body).into_any_element())
        }

        /// The update question's inside: what's new, Later and Install now. None once it's put away.
        fn update_body(&self, cx: &Context<Self>) -> Option<Div> {
            let version = self.offered().filter(|_| !self.update_hidden)?;
            let notes = self.update.as_ref().filter(|r| r.version == version).map(|r| r.notes.clone()).unwrap_or_default();
            let said = format!("Version {version} is out; you have {}. Your settings and pictures are kept.", crate::updates::shown_version());
            let mut body = col().child(ask_head("\u{E896}", "Sharecrab has a new version", said));
            if !notes.trim().is_empty() {
                body = body.child(div().flex().flex_col().min_h_0().mt(px(6.0)).child(scroll("update-notes", crate::icons::notes(&notes).text_size(px(SMALL))).most(110.0)));
            }
            let answer = App::with(cx, |app, k: usize, _, cx| if k == 1 { app.install_update(cx) } else { app.update_hidden = true });
            Some(body.child(ask_buttons(&[("Later", false), ("Install now", true)], answer)))
        }

        /// The update question as a window of its own, for when Sharecrab is in the tray.
        pub(super) fn open_update_window(&mut self, cx: &mut Context<Self>) {
            let app = cx.entity();
            let comes = if self.shot.is_some() { Comes::Aside } else { Comes::InFront };
            cx.defer(move |cx| {
                if let Some(w) = app.read(cx).update_window {
                    if comes == Comes::InFront {
                        let _ = w.update(cx, |_, window, _| raise_window(hwnd_of(window)));
                    }
                    return;
                }
                own_window(cx, UPDATE_TITLE, UPDATE_SIZE, None, comes, move |window, cx| {
                    let me = window.window_handle();
                    app.update(cx, |app, _| app.update_window = Some(me));
                    let closing = app.clone();
                    window.on_window_should_close(cx, move |_, cx| {
                        closing.update(cx, |app, _| app.update_hidden = true);
                        true
                    });
                    cx.new(|cx| {
                        cx.on_release(move |w: &mut UpdateWindow, cx| {
                            w.app.update(cx, |app, cx| {
                                if app.update_window == Some(me) {
                                    app.update_window = None;
                                    cx.notify();
                                }
                            })
                        })
                        .detach();
                        UpdateWindow { _seen: cx.observe(&app, |_, _, cx| cx.notify()), app, card: false }
                    })
                });
            });
        }

        /// After an update, once the window is open (and again from About): what this version brought,
        /// one card per change of its release notes. A build without notes says only that it's updated.
        fn installed_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let v = self.installed_note.as_ref()?;
            let answer = App::with(cx, |app, k: usize, _, _| {
                if k == 0 {
                    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
                    tasks::open_url(&format!("{repo}/releases"));
                }
                app.installed_note = None;
            });
            let away = App::on(cx, |app, _, _| app.installed_note = None);
            let new = crate::updates::NOTES.map(crate::updates::whats_new).filter(|w| !w.changes.is_empty());
            let Some(new) = new else {
                let said = format!("Sharecrab is updated to version {v}. Your settings and pictures are kept.");
                let body = col().child(ask_head("\u{E930}", "Sharecrab is up to date", said)).child(ask_buttons(&[("See what's new", false), ("OK", true)], answer));
                return Some(over("update-installed", 420.0, away, body).into_any_element());
            };
            let mut body = col().child(ask_head("\u{E930}", format!("What's new in {v}"), format!("Sharecrab {v} is installed. Your settings and pictures are kept.")));
            if let Some(h) = new.highlight {
                body = body.child(strong(h).text_center().mt(px(10.0)));
            }
            let (mut list, mut shown) = (col(), None);
            for (group, text) in new.changes {
                if shown != Some(group) {
                    shown = Some(group);
                    list = list.child(strong(group).mt(px(12.0)).mb(px(6.0)));
                }
                let i = match group {
                    "New" => "\u{E710}",
                    "Changes" => "\u{E70F}",
                    _ => "\u{E90F}",
                };
                list = list.child(card(i, &text, "", div()));
            }
            // A long list scrolls; the buttons stay in sight under it.
            let body = body.child(scroll("whats-new-list", list).most(460.0)).child(ask_buttons(&[("All releases", false), ("OK", true)], answer));
            Some(over("update-installed", 480.0, away, body).into_any_element())
        }

        // ------------------------------------------------------------- before and after a capture or upload

        /// The after-upload window: the file, its link, and what to do with it.
        fn after_upload_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let v = self.after_upload.as_ref()?;
            let button = |s: &'static str, act: fn(&mut App, &Item, &str)| {
                btn(s).click(App::on(cx, move |app, _, _| {
                    if let Some((item, url)) = app.after_upload.as_ref().map(|v| (v.item.clone(), v.url.clone())) {
                        act(app, &item, &url);
                    }
                }))
            };
            let there = v.item.exists();
            let buttons = wrap()
                .mt(px(6.0))
                .child(button("Copy link", |app, _, url| { app.copy(url, "Link copied"); }))
                .child(button("Open link", |_, _, url| tasks::open_url(url)))
                .child(button("QR code", |app, _, url| app.qr = Some(QrView::new(url.into(), false))))
                .child(button("Open file", |_, item, _| tasks::open_path(Path::new(&item.path))).enabled(there))
                .child(button("Show in folder", |_, item, _| tasks::show_in_folder(Path::new(&item.path))).enabled(there))
                .child({
                    let this = cx.weak_entity();
                    let url = v.url.clone();
                    menu_button("share", "Share \u{25BE}", move || {
                        let one = |svc: settings::ShareService| {
                            let (this, url) = (this.clone(), url.clone());
                            mi(svc.label(), move |_, cx| {
                                let _ = this.update(cx, |app, _| {
                                    let (shared, url) = (app.shared.clone(), url.clone());
                                    // Pushbullet's answer can take a while.
                                    tasks::spawn(move || {
                                        if let Err(e) = tasks::share_link_with(&shared.settings(), svc, &url) {
                                            shared.send(Event::Failed(format!("Couldn't share the link: {e}")));
                                        }
                                    });
                                });
                            })
                        };
                        settings::ShareService::ALL.into_iter().map(one).collect()
                    })
                })
                .children(self.items.iter().find(|i| i.id == v.item.id && !self.deleting_online.contains(&i.id) && i.uploads.iter().any(|(l, k)| *l == v.url && !k.is_empty())).map(|_| {
                    btn("Delete online copy").click(App::on(cx, |app, _, _| {
                        let id = app.after_upload.as_ref().map(|v| v.item.id);
                        app.deleting = app.items.iter().find(|i| Some(i.id) == id).map(|i| (Gone::Online, i.clone()));
                    }))
                }))
                .child(btn("Close").id("close-upload").click(App::on(cx, |app, _, _| app.after_upload = None)));
            let body = col()
                .children((v.item.kind == Kind::Image).then(|| picture(Source::File(&v.item), (540.0, 260.0), window, cx)))
                .child(small(v.item.file_name()))
                .child(read_only(field("after-upload-link", v.url.clone(), |_, _, _| {})))
                .child(buttons);
            Some(dialog("after-upload", "Uploaded", 540.0, App::on(cx, |app, _, _| app.after_upload = None), body).into_any_element())
        }

        pub(super) fn apply_capture(&mut self, v: AfterView, cx: &mut Context<Self>) {
            let steps = v.pending.steps.clone().unwrap_or_default();
            if steps.pin {
                self.add_pin(v.img.clone(), cx);
            }
            if steps.annotate {
                self.open_editor(crate::editor::Editor::new(v.img, None, Some(v.pending)), cx);
            } else {
                let shared = self.shared.clone();
                let p = v.pending;
                tasks::spawn(move || {
                    tasks::after_capture_with(&shared, v.img, p.info, p.window, &p.source, steps);
                });
            }
        }

        /// When the review window couldn't open, and for pictures of the app: the capture and its
        /// steps, changed before they run.
        fn after_capture_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let v = self.after_view.front_mut()?;
            let mut body = col().child(picture(Source::Image(&v.img), (600.0, 260.0), window, cx)).child(small(format!("{} × {} pixels · tick what happens to it", v.img.width(), v.img.height())));
            if let Some(steps) = v.pending.steps.as_mut() {
                let mut columns = [(); 3].map(|_| col().gap(px(4.0)));
                for (i, (name, on)) in steps.rows().into_iter().enumerate() {
                    let set = App::with(cx, move |app, on, _, _| {
                        if let Some(s) = app.after_view.front_mut().and_then(|v| v.pending.steps.as_mut()) {
                            *s.rows()[i].1 = on;
                        }
                    });
                    columns[i % 3].extend([check(("step", i), *on, name, set).into_any_element()]);
                }
                body = body.child(div().flex().gap(px(14.0)).children(columns));
            }
            let go = App::on(cx, |app, _, cx| {
                if let Some(v) = app.after_view.pop_front() {
                    app.apply_capture(v, cx);
                }
            });
            let body = body.child(row().mt(px(8.0)).child(btn("Continue").main().size(110.0, 28.0).click(go)).child(btn("Cancel").size(90.0, 28.0).click(App::on(cx, |app, _, _| app.drop_capture()))));
            Some(dialog("after-capture", "After capture", 600.0, App::on(cx, |app, _, _| app.drop_capture()), body).into_any_element())
        }

        fn drop_capture(&mut self) {
            self.after_view.pop_front();
            self.toast("Capture dropped.", false);
        }

        /// The before-upload window: the file that's about to go, to say yes or no.
        fn before_upload_view(&self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let v = self.before_view.front()?;
            let answer = App::with(cx, |app, k: usize, _, _| {
                if k == 0 {
                    app.keep_file();
                } else if let Some(v) = app.before_view.pop_front() {
                    tasks::start_upload_with(app.shared.clone(), v.item, v.delete);
                }
            });
            let body = col()
                .children((v.item.kind == Kind::Image).then(|| picture(Source::File(&v.item), (520.0, 280.0), window, cx)))
                .child(text(format!("{} · {}", v.item.file_name(), human_size(v.item.bytes))))
                .child(small(format!("to {}{}", s.service.short(), if v.delete { ", then deleted from this PC" } else { "" })))
                .child(ask_buttons(&[("Don't upload", false), ("Upload", true)], answer));
            Some(dialog("before-upload", "Upload this?", 520.0, App::on(cx, |app, _, _| app.keep_file()), body).into_any_element())
        }

        fn keep_file(&mut self) {
            self.before_view.pop_front();
            self.toast("Not uploaded; the file is kept.", false);
        }

        /// What's on the clipboard, shown before it's uploaded.
        fn clip_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
            let v = self.clip.as_ref()?;
            let body = match &v.content {
                tasks::ClipContent::Picture(img) => col().child(weak(format!("Picture · {} × {} pixels", img.width(), img.height()))).child(picture(Source::Image(img), (580.0, 380.0), window, cx)),
                tasks::ClipContent::Text(_) => {
                    let (shown, said) = v.text.clone();
                    col()
                        .child(weak(said))
                        .child(read_only(field("clip-text", shown, |_, _, _| {}).rows(1, 18)).font_family("Consolas"))
                }
                tasks::ClipContent::Files(list) => {
                    let sizes: Vec<u64> = list.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).collect();
                    let rows = list.iter().zip(&sizes).enumerate().map(|(i, (p, size))| {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        row().id(("clip-file", i)).child(text(name)).child(small(human_size(*size)).flex_none()).tip(p.display().to_string())
                    });
                    col().child(weak(format!("{} file{} · {}", list.len(), if list.len() == 1 { "" } else { "s" }, human_size(sizes.iter().sum())))).child(scroll("clip-files", col().children(rows)).most(340.0))
                }
            };
            let upload = App::on(cx, |app, _, _| {
                if let Some(v) = app.clip.take() {
                    tasks::upload_content(&app.shared, v.content);
                    app.toast("Uploading…", false);
                }
            });
            let buttons = row()
                .mt(px(8.0))
                .child(btn("Upload").main().size(110.0, 28.0).click(upload))
                .child(btn("Cancel").size(90.0, 28.0).click(App::on(cx, |app, _, _| app.clip = None)))
                .child(small(format!("to {}", self_dest(&self.shared))));
            Some(dialog("clip", "Upload from the clipboard", 580.0, App::on(cx, |app, _, _| app.clip = None), body.child(buttons)).into_any_element())
        }

        /// The text that was read, ready to copy, search or translate.
        fn ocr_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
            let v = self.ocr.as_ref()?;
            let lines = v.text.lines().count().max(1);
            let words = v.text.split_whitespace().count();
            let said = format!("{lines} line{} · {words} word{}{}", if lines == 1 { "" } else { "s" }, if words == 1 { "" } else { "s" }, if v.copied { " · already copied" } else { "" });
            let typed = App::with(cx, |app, t, _, _| {
                if let Some(v) = app.ocr.as_mut() {
                    v.text = t;
                    v.copied = false;
                }
            });
            let copy = App::on(cx, |app, _, _| {
                if let Some(text) = app.ocr.as_ref().map(|v| v.text.clone()) {
                    let copied = app.copy(&text, "Text copied");
                    app.ocr.as_mut().into_iter().for_each(|v| v.copied = copied);
                }
            });
            let pick = App::with(cx, |app, k, _, _| {
                if let Some(v) = app.ocr.as_mut() {
                    v.link = k;
                }
            });
            let open = App::on(cx, |app, _, _| {
                if let Some(v) = &app.ocr {
                    tasks::open_url(&crate::ocr::service_url(crate::ocr::SERVICE_LINKS[v.link].1, &v.text));
                }
            });
            let body = col().child(weak(said)).child(field("ocr-text", v.text.clone(), typed).rows(8, 16)).child(
                row()
                    .mt(px(6.0))
                    .child(btn("Copy text").main().size(110.0, 28.0).click(copy))
                    .child(dropdown("ocr-link", crate::ocr::SERVICE_LINKS.map(|l| l.0), Some(v.link), pick).width(160.0))
                    .child(btn("Open").click(open)),
            );
            Some(dialog("ocr", v.title, 520.0, App::on(cx, |app, _, _| app.ocr = None), body).into_any_element())
        }

        // ------------------------------------------------------------- pin to screen

        /// Keep a picture on the screen, in front of everything, in a window of its own.
        pub(super) fn add_pin(&mut self, img: image::RgbaImage, cx: &mut Context<Self>) {
            let aside = self.shot.is_some();
            let img = Arc::new(img);
            let of = img.clone();
            let made = cx.background_executor().spawn(async move { Pic::new(&of) });
            cx.spawn(async move |this, cx| {
                let pic = made.await;
                let options = WindowOptions {
                    titlebar: Some(TitlebarOptions { title: Some(super::PIN_TITLE.into()), ..Default::default() }),
                    kind: WindowKind::PopUp,
                    focus: false,
                    show: false,
                    is_resizable: false,
                    is_minimizable: false,
                    ..Default::default()
                };
                let opened = cx.open_window(options, |window, cx| {
                    let me = window.window_handle();
                    let _ = this.update(cx, |app, _| app.pins.push(me));
                    cx.new(|cx| {
                        cx.on_release(move |pin: &mut Pin, cx| {
                            let _ = pin.app.update(cx, |app, _| app.pins.retain(|p| *p != me));
                        })
                        .detach();
                        Pin { app: this, img, pic, scale: 1.0, dpi: window.scale_factor(), hwnd: hwnd_of(window), held: None, focus: cx.focus_handle() }
                    })
                });
                // Placed here, where nothing of the app is in use: the window tells it of its new size.
                match opened.await {
                    Ok(w) => {
                        let place = w.update(cx, |pin, window, cx| {
                            window.focus(&pin.focus, cx);
                            pin.scale = first_scale(pin.img.dimensions(), screen_of(pin.hwnd));
                            (pin.hwnd, pin.size())
                        });
                        if let Ok((hwnd, size)) = place {
                            show_pin(hwnd, size, aside);
                        }
                    }
                    Err(e) => crate::applog::line(&format!("Error: a pinned picture couldn't be opened: {e}")),
                }
            })
            .detach();
        }

        pub(super) fn close_pins(&mut self, cx: &mut Context<Self>) {
            for w in std::mem::take(&mut self.pins) {
                close_window(w, cx);
            }
        }
    }

    // ------------------------------------------------------------- parts of the questions

    /// How big a QR code is shown.
    const QR_SIDE: f32 = 260.0;

    fn is_link(s: &str) -> bool {
        s.trim().starts_with("http://") || s.trim().starts_with("https://")
    }

    /// What's to happen to a place where ShareX saved files.
    fn action_for(transfer: &[(PathBuf, FileAction)], place: &Path) -> FileAction {
        transfer.iter().find(|t| t.0 == place).map(|t| t.1).unwrap_or(FileAction::Leave)
    }

    fn set_action(transfer: &mut Vec<(PathBuf, FileAction)>, place: &Path, a: FileAction) {
        transfer.retain(|t| t.0 != place);
        if a != FileAction::Leave {
            transfer.push((place.into(), a));
        }
    }

    /// Text to select and copy, not to change.
    fn read_only(f: Field) -> Div {
        div().w_full().capture_key_down(|e, _, cx| {
            let k = &e.keystroke;
            let copying = k.modifiers.control && matches!(k.key.as_str(), "a" | "c");
            if !copying && !matches!(k.key.as_str(), "left" | "right" | "up" | "down" | "home" | "end" | "tab" | "escape") {
                cx.stop_propagation();
            }
        })
        .child(f)
    }

    /// Something is being done: an arc going round.
    fn spinner(window: &mut Window) -> Div {
        window.request_animation_frame();
        let ms = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() % 1257;
        let turn = ms as f32 / 200.0;
        div().flex_none().size(px(16.0)).child(
            gpui::canvas(|_, _, _| {}, move |b, _, window, cx| {
                let c = Rect::from(b).center();
                let arc: Vec<Pos2> = (0..=16).map(|i| c + Vec2::angled(turn + i as f32 * 0.28) * 6.5).collect();
                Brush { window, cx }.path(&arc, false, 2.0, pal().text);
            })
            .size_full(),
        )
    }

    enum Source<'a> {
        File(&'a Item),
        Image(&'a image::RgbaImage),
    }

    /// A question's picture, once it's made.
    struct Shown(Option<Pic>);

    /// The picture of a question, centred, at most this big. It's made once, off the window's thread
    /// (its place is kept meanwhile), and leaves the graphics card when the question goes.
    fn picture(from: Source, (w, h): (f32, f32), window: &mut Window, cx: &mut Cx) -> Div {
        let (id, size): (ElementId, _) = match from {
            Source::File(i) => (("file-picture", i.id).into(), (i.width, i.height)),
            Source::Image(i) => (("picture", i.as_raw().as_ptr() as usize).into(), i.dimensions()),
        };
        let st = window.use_keyed_state(id, cx, |_, cx: &mut Context<Shown>| {
            let made = match from {
                Source::File(i) => {
                    let path = i.path.clone();
                    cx.background_executor().spawn(async move { crate::imgtools::open(Path::new(&path)).ok().map(|i| shrunk(i.into(), 1600)) })
                }
                Source::Image(i) => {
                    let i = image::DynamicImage::ImageRgba8(i.clone());
                    cx.background_executor().spawn(async move { Some(shrunk(i, 4096)) })
                }
            };
            cx.spawn(async move |this, cx| {
                let pic = made.await;
                let _ = this.update(cx, |s, cx| {
                    s.0 = pic;
                    cx.notify();
                });
            })
            .detach();
            cx.on_release(|s, cx| {
                if let Some(p) = &s.0 {
                    p.free(cx);
                }
            })
            .detach();
            Shown(None)
        });
        let k = (w / size.0.max(1) as f32).min(h / size.1.max(1) as f32).min(1.0);
        row().justify_center().child(match &st.read(cx).0 {
            Some(p) => p.fit(w, h),
            None => gap(size.1 as f32 * k),
        })
    }

    /// No bigger than this across or down: the graphics card has a size limit.
    fn shrunk(img: image::DynamicImage, most: u32) -> Pic {
        let img = if img.width().max(img.height()) > most { img.resize(most, most, image::imageops::FilterType::Lanczos3) } else { img };
        Pic::new(&img.to_rgba8())
    }

    // ------------------------------------------------------------- the update window on its own

    struct UpdateWindow {
        app: Entity<App>,
        _seen: gpui::Subscription,
        /// Made a bare card for the download.
        card: bool,
    }

    /// The version being installed, once its download is done.
    pub(super) static UPDATE_INSTALLING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    /// The update window while it downloads: only the banner card, this big.
    const UPDATE_CARD: (f32, f32) = (520.0, 250.0);

    impl Render for UpdateWindow {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (body, filling) = self.app.update(cx, |app, cx| (app.update_body(cx), app.update_downloading));
            if body.is_none() {
                // Answered, or said elsewhere.
                window.defer(cx, |window, _| window.remove_window());
            } else if filling {
                // (The download's progress isn't told to the window: it looks at each frame.)
                window.request_animation_frame();
                let downloading = crate::updates::progress();
                let installing = UPDATE_INSTALLING.lock().ok().and_then(|v| v.clone());
                let progress = match (&downloading, &installing) {
                    (_, Some(_)) => Some(1.0),
                    (Some((_, f)), None) => *f,
                    _ => None,
                };
                let line = match (downloading, installing) {
                    (_, Some(v)) => format!("Installing {v}\u{2026}"),
                    (Some((v, Some(f))), None) => format!("Downloading {v} \u{B7} {}%", (f * 100.0).round() as u32),
                    (Some((v, None)), None) => format!("Downloading {v}\u{2026}"),
                    (None, None) => "Downloading\u{2026}".to_string(),
                };
                // Only the README banner, with the turning logo as its C and the download as a bar along its
                // bottom: the window becomes the card.
                let hwnd = hwnd_of(window);
                // (Once it's shown: its first placing gives it the size of a window with a title bar.)
                // (Made a card after this frame: a new size given while it's drawn doesn't reach the window's
                // layout, and the card would keep the question's size.)
                if !self.card && visible(hwnd) {
                    self.card = true;
                    outside(cx, move || crate::native::as_card(hwnd, UPDATE_CARD));
                }
                let room = window.viewport_size();
                let banner = crate::icons::banner(
                    crate::icons::Banner { key: "update-banner", width: f32::from(room.width), height: f32::from(room.height), title: Some("Update in progress"), line: Some(line), progress, ..Default::default() },
                    window,
                    cx,
                );
                // It moves with the pointer, as by a title bar.
                return banner.on_mouse_down(MouseButton::Left, move |_, _, _| crate::native::drag_window(hwnd)).into_any_element();
            }
            // (Long notes get the room that's left.)
            sheet().p(px(18.0)).children(body.map(|b| b.h_full())).into_any_element()
        }
    }

    // ------------------------------------------------------------- a picture pinned to the screen

    struct Pin {
        app: WeakEntity<App>,
        img: Arc<image::RgbaImage>,
        pic: Pic,
        /// Screen pixels for each of the picture's.
        scale: f32,
        /// The screen's scale it was last sized on.
        dpi: f32,
        hwnd: isize,
        /// Where it was pressed, until it's dragged or let go.
        held: Option<Point<Pixels>>,
        focus: FocusHandle,
    }

    impl Pin {
        /// The window's size in screen pixels.
        fn size(&self) -> (i32, i32) {
            let side = |v: u32| ((v as f32 * self.scale).round() as i32).max(1);
            (side(self.img.width()), side(self.img.height()))
        }

        /// Give the window its size, once the app is done with what it's doing.
        fn resize(&self, cx: &mut Context<Self>) {
            let (hwnd, (w, h)) = (self.hwnd, self.size());
            cx.foreground_executor()
                .spawn(async move {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
                    unsafe { SetWindowPos(hwnd as _, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
                })
                .detach();
            cx.notify();
        }

        fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            let hwnd = self.hwnd;
            cx.spawn_in(window, async move |this, cx| {
                let picked = pin_menu(hwnd);
                let _ = this.update_in(cx, |pin, window, cx| match picked {
                    1 => {
                        let _ = tasks::copy_image(&pin.img);
                    }
                    2 => {
                        let img = pin.img.clone();
                        let _ = pin.app.update(cx, |app, cx| app.save_as(img, "pinned.png", cx));
                    }
                    3 => {
                        pin.scale = 1.0;
                        pin.resize(cx);
                    }
                    4 => window.remove_window(),
                    _ => {}
                });
            })
            .detach();
        }
    }

    impl Render for Pin {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // On a screen with another scale Windows resizes it: back to its own pixels.
            if self.dpi != window.scale_factor() {
                self.dpi = window.scale_factor();
                self.resize(cx);
            }
            let size = window.viewport_size();
            sheet()
                .id("pin")
                .relative()
                .overflow_hidden()
                .track_focus(&self.focus)
                .on_key_down(|e, window, _| {
                    if e.keystroke.key == "escape" {
                        window.remove_window();
                    }
                })
                .on_mouse_down(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseDownEvent, _, _| pin.held = Some(e.position)))
                .on_mouse_move(cx.listener(|pin, e: &gpui::MouseMoveEvent, _, _| {
                    let Some(from) = pin.held.filter(|_| e.pressed_button == Some(MouseButton::Left)) else { return };
                    if Pos2::from(from).distance(e.position.into()) > 4.0 {
                        pin.held = None;
                        drag_window(pin.hwnd);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|pin, e: &gpui::MouseUpEvent, window, _| {
                    pin.held = None;
                    if e.click_count == 2 {
                        window.remove_window();
                    }
                }))
                .on_mouse_up(MouseButton::Right, cx.listener(|pin, _, window, cx| pin.menu(window, cx)))
                .on_scroll(cx.listener(|pin, e: &gpui::ScrollEvent, window, cx| {
                    // The wheel only: a finger's swipe would zoom on and on.
                    if e.source == gpui::ScrollSource::Touch {
                        return;
                    }
                    let by = f32::from(e.delta.pixel_delta(window.line_height()).y);
                    if by != 0.0 {
                        pin.scale = zoomed(pin.scale, by > 0.0);
                        pin.resize(cx);
                    }
                }))
                .child(self.pic.sized(size.width.into(), size.height.into()))
                .child(div().absolute().inset_0().border_1().border_color(pal().accent))
                .tip("Drag to move · scroll to zoom · double-click or Esc to close")
        }
    }

    fn zoomed(scale: f32, up: bool) -> f32 {
        (scale * if up { 1.1 } else { 1.0 / 1.1 }).clamp(0.05, 4.0)
    }

    /// Large pictures start smaller so they fit on the screen.
    fn first_scale((w, h): (u32, u32), screen: crate::capture::Rect) -> f32 {
        (screen.w as f32 * 0.6 / w as f32).min(screen.h as f32 * 0.6 / h as f32).clamp(0.1, 1.0)
    }

    /// The screen a window is on.
    fn screen_of(hwnd: isize) -> crate::capture::Rect {
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _, &mut r) };
        crate::capture::monitor_list().into_iter().map(|(m, _)| m).find(|m| m.contains(r.left, r.top)).unwrap_or_else(crate::capture::cursor_monitor)
    }

    /// Only the picture, without a frame, in front of every window, where Windows puts new ones.
    fn show_pin(hwnd: isize, (w, h): (i32, i32), aside: bool) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_SHOWWINDOW, WS_CLIPSIBLINGS, WS_POPUP};
        unsafe {
            SetWindowLongPtrW(hwnd as _, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS) as isize);
            SetWindowPos(hwnd as _, HWND_TOPMOST, 0, 0, w, h, SWP_NOMOVE | SWP_FRAMECHANGED | if aside { SWP_NOACTIVATE } else { SWP_SHOWWINDOW });
            if aside {
                show_aside(hwnd);
            } else {
                SetForegroundWindow(hwnd as _);
            }
        }
    }

    /// Windows moves the window with the pointer until the button is let go.
    fn drag_window(hwnd: isize) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCAPTION, SC_MOVE, WM_SYSCOMMAND};
        unsafe {
            ReleaseCapture();
            PostMessageW(hwnd as _, WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize, 0);
        }
    }

    /// A pinned picture's menu: one of Windows' own, as it can be bigger than the window. Returns which
    /// was chosen, from 1 (0: none). It waits for the answer, so never call it while the app is in use.
    fn pin_menu(hwnd: isize) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenu, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON};
        let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        unsafe {
            crate::native::match_windows_menu_theme();
            let menu = CreatePopupMenu();
            for (i, s) in ["Copy", "Save as…", "Actual size", "Close"].into_iter().enumerate() {
                let s: Vec<u16> = s.encode_utf16().chain([0]).collect();
                AppendMenuW(menu, MF_STRING, i + 1, s.as_ptr());
            }
            GetCursorPos(&mut at);
            let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd as _, std::ptr::null());
            DestroyMenu(menu);
            picked
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_pin_starts_within_its_screen_and_zooms_within_limits() {
            let screen = crate::capture::Rect { x: 0, y: 0, w: 1920, h: 1080 };
            assert_eq!(first_scale((300, 200), screen), 1.0);
            assert!((first_scale((3840, 1000), screen) - 0.3).abs() < 1e-6);
            assert_eq!(first_scale((100_000, 10), screen), 0.1);
            assert!((zoomed(1.0, true) - 1.1).abs() < 1e-6);
            assert_eq!(zoomed(3.9, true), 4.0);
            assert_eq!(zoomed(0.05, false), 0.05);
        }

        #[test]
        fn a_place_left_alone_is_not_transferred() {
            let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
            let mut t = Vec::new();
            set_action(&mut t, &a, FileAction::Copy);
            set_action(&mut t, &b, FileAction::Move);
            set_action(&mut t, &a, FileAction::Move);
            assert_eq!(t.len(), 2);
            assert!(action_for(&t, &a) == FileAction::Move);
            set_action(&mut t, &a, FileAction::Leave);
            assert!(t.len() == 1 && action_for(&t, &a) == FileAction::Leave);
        }

        #[test]
        fn only_web_links_upload() {
            assert!(is_link(" https://example.com/a.png "));
            assert!(!is_link("example.com/a.png"));
        }
    }
}
