//! The main window: menu on the left, recent captures on the right, settings windows.

use crate::history::{self, Item, Kind};
use crate::textindex::Index;
use crate::textsearch::Search;
pub use crate::icons::Palette;
use crate::icons::{geo::*, *};
use crate::movefiles::{self, Repaired};
use crate::setsearch::{self, Hit};
use crate::settings::{self, Action, Settings};
use crate::style::*;
pub(crate) use crate::style::CARD_ROUND;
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

pub const MENU_WIDTH: f32 = 205.0;

/// With glass, the menu is a pane of its own with space around it.
const GLASS_MENU: f32 = MENU_WIDTH + 14.0;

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
    /// The glass behind the window, whether it is there now, and why there can be none.
    glass: Option<crate::glass::Live>,
    on_glass: bool,
    no_glass: Option<&'static str>,
    /// Draws the small pictures of the glasses while they are shown.
    glass_samples: pages::GlassSamples,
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
        if (s.dark_theme, &s.colour_theme, &s.custom_theme, s.gradients, s.colour_blind, &s.glass_tone) != (before.dark_theme, &before.colour_theme, &before.custom_theme, before.gradients, before.colour_blind, &before.glass_tone) {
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

    /// The main window's glass, made and let go as the settings say. The colours to draw the window
    /// in while the glass is there; none: it is solid. (Pictures of the app are too.)
    fn glass_behind(&mut self, s: &Settings, window: &mut Window) -> Option<Palette> {
        use crate::glass;
        let dress = (s.glass && self.no_glass.is_none() && self.shot.is_none()).then(|| glass::dress(&glass::in_use(s), &palette(glass::dark(s), theme()), GLASS_MENU - 5.0, window.scale_factor()));
        match (&mut self.glass, &dress) {
            (Some(live), Some(d)) => live.look(d.look.clone()),
            (None, Some(d)) => {
                let wake = self.shared.wake.clone();
                self.glass = glass::Live::new(self.hwnd, d.look.clone(), move || wake.wake());
            }
            (_, None) => {
                // (Its layer goes only after the window was drawn solid.)
                if let Some(old) = self.glass.take() {
                    window.on_next_frame(move |_, _| drop(old));
                }
            }
        }
        let on = self.glass.as_ref().is_some_and(|g| g.state() == glass::State::Shown);
        if on != self.on_glass {
            self.on_glass = on;
            glass::open(window, on);
            style_title_bar(self.hwnd, self.window_dark());
            // Text is drawn the other way from the next frame.
            window.request_animation_frame();
        }
        dress.filter(|_| on).map(|d| d.palette)
    }

    /// How wide the menu is now, with the space around it.
    fn menu_width(&self) -> f32 {
        if self.on_glass { GLASS_MENU } else { MENU_WIDTH }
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
        let glass = self.glass_behind(&s, window);
        let lent = glass.map(|g| lend(g, s.dark_theme));
        let glass = lent.is_some();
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
        let samples = s.glass && self.no_glass.is_none() && self.page == Page::AppSettings && SETTINGS.get(self.settings_index()).is_some_and(|c| c.show == Part::General(1));
        self.glass_samples.tidy(samples, cx);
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
                    .w(px(self.menu_width()))
                    .h_full()
                    .child(
                        div()
                            .size_full()
                            .map(|d| if glass { d.pl(px(SPACE_XXL)).pr(px(7.0)).py(px(SPACE_XXL)) } else { d.bg(p.bg).border_r_1().border_color(p.edge).pl(px(SPACE_S)).pr(px(1.0)).py(px(SPACE_M)) })
                            .child(menu),
                    )
                    .child(measure.absolute().inset_0()),
            )
            .child(div().flex_1().min_w_0().h_full().when(!glass, |d| d.bg(p.panel)).pl(px(SPACE_M)).pr(px(SPACE_XS)).pt(px(SPACE_M)).pb(px(SPACE_XS)).child(central))
            .children(dialogs)
            .child(toasts)
            .children(lent)
            .into_any_element()
    }
}

fn hide(hwnd: isize) {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE) };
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

#[cfg(windows)]
mod aftercapture;
/// The GPUI window runs its own event loop. Only a bounded preview goes over
/// the anonymous pipe. The host retains the original and executes the steps.
#[cfg(windows)]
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
mod events;
mod preview_input;
mod cards;
mod own_windows;
mod editing;
mod state;
mod takeover;
mod updating;
mod waiting;

use settings_list::*;
use places::*;
use preview_input::*;
pub(crate) use cards::*;
pub use own_windows::*;
use editing::*;
use state::*;
use takeover::*;
pub use updating::*;

mod home;
mod pages;
mod dialogs;
