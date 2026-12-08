//! The main window: menu on the left, recent captures on the right, settings windows.

use crate::history::{self, Item, Kind};
use crate::settings::{self, Action, Hotkey, ImageFormat, Settings};
use crate::tasks::{self, Event, Shared};
use crate::thumbs::{Thumb, Thumbs};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RectAlign, Sense, Stroke, StrokeKind,
    Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub tile: Color32,
    pub tile_hover: Color32,
    pub sep: Color32,
    pub hover: Color32,
    pub accent: Color32,
    /// The page beside the menu (a shade lighter than the menu, as ShareX 22.5).
    pub panel: Color32,
    /// The thin dark line between the menu and the page, and around the gallery tiles.
    pub edge: Color32,
    /// The menu's icons.
    pub icon: Color32,
}

const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x22, 0x22, 0x22),
    text: Color32::from_rgb(0xE8, 0xE8, 0xE8),
    weak: Color32::from_rgb(0xA0, 0xA0, 0xA0),
    tile: Color32::from_rgb(0x2E, 0x2E, 0x2E),
    tile_hover: Color32::from_rgb(0x38, 0x38, 0x38),
    sep: Color32::from_rgb(0x33, 0x33, 0x33),
    hover: Color32::from_rgb(0x30, 0x30, 0x30),
    accent: Color32::from_rgb(0x4F, 0xC3, 0xF7),
    panel: Color32::from_rgb(0x27, 0x27, 0x27),
    edge: Color32::from_rgb(0x1F, 0x1F, 0x1F),
    icon: Color32::from_rgb(0x1E, 0xA5, 0xF0),
};

const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xF3, 0xF3, 0xF3),
    text: Color32::from_rgb(0x1E, 0x1E, 0x1E),
    weak: Color32::from_rgb(0x60, 0x60, 0x60),
    tile: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    tile_hover: Color32::from_rgb(0xE8, 0xF4, 0xFC),
    sep: Color32::from_rgb(0xD4, 0xD4, 0xD4),
    hover: Color32::from_rgb(0xE4, 0xE4, 0xE4),
    accent: Color32::from_rgb(0x00, 0x78, 0xD4),
    panel: Color32::from_rgb(0xFA, 0xFA, 0xFA),
    edge: Color32::from_rgb(0xDA, 0xDA, 0xDA),
    icon: Color32::from_rgb(0x00, 0x78, 0xD4),
};

/// What a part of Settings shows: a group of the general settings, of the capture settings,
/// or a page of its own.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    General(usize),
    Task(usize),
    Page(Page),
}

/// A part of Settings in its list (as RustyFiles has them): icon, name, words the search finds it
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
    SettingsPart { icon: "\u{E713}", name: "General", words: "tray close start windows print screen notification corner picture toast", show: Part::General(0), also: None, gap: false },
    SettingsPart { icon: "\u{E765}", name: "Hotkeys", words: "keys shortcuts keyboard print screen", show: Part::Page(Page::Hotkeys), also: None, gap: false },
    SettingsPart { icon: "\u{E909}", name: "Destinations", words: "upload imgur catbox litterbox share link", show: Part::Page(Page::Destinations), also: None, gap: false },
    SettingsPart { icon: "\u{E753}", name: "Custom uploader", words: "sxcu custom upload server", show: Part::Page(Page::CustomUploader), also: None, gap: false },
    // Then the rest.
    SettingsPart { icon: "\u{E790}", name: "Appearance", words: "theme dark light look colour", show: Part::General(1), also: None, gap: true },
    SettingsPart { icon: "\u{E722}", name: "Capture", words: "pointer cursor mouse delay fullscreen game window see-through shadow fixed region scrolling auto", show: Part::Task(0), also: None, gap: false },
    SettingsPart { icon: "\u{E70F}", name: "After capture", words: "beautify effect actions programs steps", show: Part::Task(1), also: None, gap: false },
    SettingsPart { icon: "\u{E91B}", name: "Image", words: "png jpeg jpg webp quality format gallery smaller", show: Part::Task(2), also: None, gap: false },
    SettingsPart { icon: "\u{E8B7}", name: "Files and folders", words: "screenshots folder subfolder save where file names name pattern random date structure", show: Part::General(2), also: Some((Part::Task(3), "File names")), gap: false },
    SettingsPart { icon: "\u{E714}", name: "Screen recording", words: "video gif mp4 bitrate fps frame webcam sound microphone audio ffmpeg hdr exact copy", show: Part::Task(6), also: None, gap: false },
    SettingsPart { icon: "\u{E8D2}", name: "Text reading", words: "ocr text language read copy ai analysis openai ollama openrouter analyse key model", show: Part::Task(5), also: Some((Part::Task(4), "AI analysis")), gap: false },
    SettingsPart { icon: "\u{E90F}", name: "Actions toolbar", words: "toolbar buttons bar", show: Part::General(4), also: None, gap: false },
    SettingsPart { icon: "\u{E81C}", name: "Log and backups", words: "log backup export import restore sharex bring transfer", show: Part::General(5), also: Some((Part::General(6), "ShareX")), gap: false },
    SettingsPart { icon: "\u{E946}", name: "About", words: "version updates update github test versions download install licence star report releases", show: Part::Page(Page::About), also: None, gap: false },
];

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

/// Where to go once the editor's unsaved edits are answered for.
enum Leave {
    Close,
    /// Another picture to open in the editor.
    Open(Box<crate::editor::Editor>),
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

pub struct App {
    shared: Arc<Shared>,
    rx: Receiver<Event>,
    items: Vec<Item>,
    thumbs: Thumbs,
    page: Page,
    /// The pages (and stats filters) seen before, for going back and forward.
    nav: crate::nav::Nav<(Page, crate::stats_filter::Filter)>,
    toasts: Vec<Toast>,
    recording: bool,
    hotkey_problems: Vec<String>,
    takeover: Option<Takeover>,
    ocr: Option<OcrView>,
    clip: Option<ClipView>,
    after_view: Option<AfterView>,
    after_upload: Option<AfterUploadView>,
    /// A newer release (and whether its window was put away).
    update: Option<crate::updates::Release>,
    update_hidden: bool,
    /// What the last update check said (About page).
    update_note: Option<String>,
    /// A downloaded version waiting for Install now.
    update_ready: Option<String>,
    update_checking: bool,
    update_downloading: bool,
    /// The update window shown on its own (Sharecrab was in the tray), not inside the app's window.
    update_alone: bool,
    /// Leaving the editor with unsaved edits: where to, while the question is open.
    leaving: Option<Leave>,
    /// The question has been drawn once (the click or key that opened it doesn't answer it).
    leaving_seen: bool,
    /// The version Sharecrab updated itself to, said once its window is open.
    installed_note: Option<String>,
    /// The silent update's setup was started (once).
    update_started: bool,
    /// The lone update window was brought in front.
    update_raised: bool,
    /// Bring the editor's window forward on the next frame.
    editor_focus: bool,
    /// The editor window (0 until it's made).
    editor_hwnd: isize,
    /// The start's check for a waiting update was made.
    startup_update_shown: bool,
    /// The part of Settings shown (General and capture parts; others are pages of their own).
    settings_part: usize,
    settings_search: String,
    toasts_pending: Vec<String>,
    before_view: Option<BeforeView>,
    editor: Option<crate::editor::Editor>,
    pins: Vec<Pin>,
    next_pin: u64,
    qr: Option<QrView>,
    text_upload: Option<String>,
    /// The "Upload from a link" box, while open.
    link_upload: Option<String>,
    auto_capture: bool,
    import: Option<ImportPrompt>,
    import_report: Option<(Vec<String>, Vec<String>)>,
    selected: Option<u64>,
    filter: String,
    shot: Option<(PathBuf, u32, Arc<std::sync::atomic::AtomicBool>)>,
    allow_close: bool,
    main_hwnd: isize,
    told_about_tray: bool,
    upload_test: Option<String>,
    autostart: Option<bool>,
    /// The ShareX comparison: running or finished.
    compare: Option<Arc<std::sync::Mutex<CompareRun>>>,
    compare_start_sharex: bool,
    /// Let the comparison show the test picture on screen for the programs' own screenshots.
    compare_on_screen: bool,
    /// Frames drawn while the window must stay hidden (started for the tray).
    hidden_frames: Option<u32>,
    stats_page: crate::stats::StatsPage,
    tool_page: crate::toolpage::ToolPage,
}

#[derive(Default)]
struct CompareRun {
    running: bool,
    progress: String,
    report: Option<crate::compare::Report>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>) -> App {
        let ctx = cc.egui_ctx.clone();
        let mut main_hwnd = 0isize;
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    main_hwnd = w.hwnd.get();
                }
            }
        }
        let s = shared.settings();
        apply_fonts(&ctx);
        apply_theme(&ctx, s.dark_theme);
        style_title_bar(main_hwnd, s.dark_theme);
        #[cfg(windows)]
        if shot.is_none() {
            // The tray helper is already running (started before the window).
            crate::native::set_main_window(main_hwnd);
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
        let mut app = App {
            shared,
            rx,
            items,
            thumbs: Thumbs::new(ctx),
            page: Page::Home,
            nav: Default::default(),
            toasts: Vec::new(),
            recording: false,
            hotkey_problems: Vec::new(),
            takeover: None,
            ocr: None,
            clip: None,
            after_view: None,
            after_upload: None,
            update: None,
            update_hidden: false,
            update_note: None,
            update_ready: crate::updates::pending(),
            update_checking: false,
            update_downloading: false,
            update_alone: false,
            leaving: None,
            leaving_seen: false,
            installed_note: None,
            update_started: false,
            update_raised: false,
            editor_focus: false,
            editor_hwnd: 0,
            startup_update_shown: false,
            settings_part: 0,
            settings_search: String::new(),
            toasts_pending: Vec::new(),
            before_view: None,
            editor: None,
            pins: Vec::new(),
            next_pin: 1,
            qr: None,
            text_upload: None,
            link_upload: None,
            auto_capture: false,
            import: None,
            import_report: None,
            selected: None,
            filter: String::new(),
            shot: shot.map(|p| (p, 0, Arc::new(std::sync::atomic::AtomicBool::new(false)))),
            allow_close: false,
            main_hwnd,
            told_about_tray: false,
            upload_test: None,
            autostart: None,
            compare: None,
            compare_start_sharex: false,
            compare_on_screen: false,
            hidden_frames: None,
            stats_page: Default::default(),
            tool_page: Default::default(),
        };
        if crate::START_HIDDEN.load(std::sync::atomic::Ordering::SeqCst) {
            // Invisible (cloaked) until it's hidden properly after eframe's first frame.
            cloak_window(main_hwnd, true);
            app.hidden_frames = Some(0);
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
            Ok("update-installed") => app.installed_note = Some("0.3.0".into()),
            Ok("update-popup") => {
                app.update = Some(crate::updates::Release { version: "0.1.5".into(), page: String::new(), setup: Some("https://example.invalid/Sharecrab-Setup.exe".into()), checksum: None, notes: "What's new in this version.".into(), prerelease: false, published: String::new(), sha256: None });
                app.update_hidden = false;
            }
            Ok("update-alone") => {
                app.update = Some(crate::updates::Release { version: "0.1.5".into(), page: String::new(), setup: Some("https://example.invalid/Sharecrab-Setup.exe".into()), checksum: None, notes: "What's new in this version.".into(), prerelease: false, published: String::new(), sha256: None });
                app.update_hidden = false;
                app.update_alone = true;
                // The tray check: shown later, once hidden.
                app.update_hidden = std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some();
            }
            Ok("about-downloading") => {
                app.page = Page::About;
                crate::updates::preview_progress(0.7);
            }
            Ok("after-upload") => {
                let it = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).cloned();
                if let Some(item) = it {
                    app.after_upload = Some(AfterUploadView { item, url: "https://files.catbox.moe/example.png".into(), tex: None });
                }
            }
            Ok("after-capture") => app.after_view = Some(AfterView { img: crate::testimage::make(), pending: crate::editor::Pending { info: Default::default(), window: false, source: "Region".into(), steps: Some(tasks::Steps::from(&settings::Settings::default())) }, tex: None }),
            Ok("clip-preview") => app.clip = Some(ClipView { content: tasks::ClipContent::Picture(crate::testimage::make()), tex: None }),
            Ok("clip-text") => app.clip = Some(ClipView { content: tasks::ClipContent::Text("Hello from the clipboard.\nA second line, uploaded as a text file.".into()), tex: None }),
            Ok("tools") => app.page = Page::Tools,
            Ok(p) if p.starts_with("tools-") => {
                app.page = Page::Tools;
                if let Some(t) = p[6..].parse::<usize>().ok().and_then(|i| crate::toolpage::Tool::ALL.get(i)) {
                    app.tool_page.tool = *t;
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
                    app.open_editor_file(&p);
                }
            }
            // The editor with turned, selected drawings (and the colour panel open: "editor-colors").
            Ok(w @ ("editor-select" | "editor-colors")) => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p);
                    if let Some(ed) = app.editor.as_mut() {
                        ed.preview_drawing();
                    }
                    if w == "editor-colors" {
                        crate::colorpick::PREVIEW_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            // Leaving the editor with edits not saved: the question.
            Ok("editor-leave") => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p);
                    if let Some(ed) = app.editor.as_mut() {
                        ed.changed = true;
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
        crate::trace("app ready");
        app
    }

    fn pal(&self, s: &Settings) -> Palette {
        if s.dark_theme {
            DARK
        } else {
            LIGHT
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast { text: text.into(), error, at: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn run(&mut self, a: Action) {
        #[cfg(windows)]
        {
            if crate::native::running() {
                crate::native::run(a, true);
            } else {
                self.toast("Capturing isn't available in this mode.", true);
            }
        }
        #[cfg(not(windows))]
        {
            let _ = a;
            self.toast("Capturing works on Windows only in this version.", true);
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Captured(item) => {
                    let s = self.shared.settings();
                    #[cfg(windows)]
                    // A picture: its toast in the corner (instead of the notification, as ShareX).
                    #[cfg(windows)]
                    let toasted = s.toast_preview && item.kind == Kind::Image;
                    #[cfg(not(windows))]
                    let toasted = false;
                    #[cfg(windows)]
                    if toasted {
                        let (path, shared) = (PathBuf::from(&item.path), self.shared.clone());
                        std::thread::spawn(move || {
                            if let Ok(img) = image::open(&path) {
                                crate::toast::show(img.to_rgba8(), Box::new(move || shared.send(tasks::Event::EditFile(path.clone()))));
                            }
                        });
                    }
                    if s.show_notification && item.kind != Kind::File && !toasted {
                        let title = match item.kind {
                            Kind::Image => "Screenshot saved",
                            Kind::Video => "Recording saved",
                            Kind::Gif => "GIF saved",
                            Kind::File => "File added",
                        };
                        crate::native::announce(title, &item.path);
                    }
                    let _ = s;
                    history::append(&item);
                    self.items.insert(0, item);
                }
                Event::Uploaded { id, url } => {
                    if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
                        it.url = url.clone();
                        history::append(it);
                    }
                    self.toast(format!("Uploaded — link copied: {url}"), false);
                }
                Event::Failed(m) => {
                    self.update_downloading = false;
                    self.toast(m, true)
                }
                Event::Status(m) => self.toast(m, false),
                Event::Recording(r) => {
                    self.recording = r;
                    if r {
                        self.toast("Recording… press the same hotkey again (or Stop) to finish.", false);
                    }
                }
                Event::ShowWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Event::Exit => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Event::Analysis(r) => match r {
                    Ok(text) => {
                        self.ocr = Some(OcrView { title: "What the picture shows", text, copied: false, link: 0 });
                        self.bring_to_front(ctx);
                    }
                    Err(e) => self.toast(format!("Couldn't analyse the picture: {e}"), true),
                },
                Event::OcrText(r) => {
                    match r {
                        Ok(text) if text.trim().is_empty() => self.toast("No text was found in that area.", true),
                        Ok(text) => {
                            let s = self.shared.settings();
                            let in_game = s.never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some();
                            let mut copied = s.ocr_auto_copy;
                            if in_game {
                                // Popping up now would throw the game out of fullscreen: copy the
                                // text and leave it waiting in the window for later.
                                if !copied {
                                    tasks::copy_text(&text);
                                    copied = true;
                                }
                                #[cfg(windows)]
                                crate::native::message(
                                    "Text copied",
                                    &format!("{} — open Sharecrab to see it all.", text.chars().take(80).collect::<String>()),
                                );
                                self.ocr = Some(OcrView { title: "Text from your screenshot", text, copied, link: 0 });
                            } else {
                                self.ocr = Some(OcrView { title: "Text from your screenshot", text, copied, link: 0 });
                                self.bring_to_front(ctx);
                            }
                        }
                        Err(e) => self.toast(format!("Couldn't read the text: {e}"), true),
                    }
                }
                Event::ShareXImported(out) => {
                    let out = *out;
                    if let Ok(mut g) = self.shared.settings.lock() {
                        *g = out.settings.clone();
                    }
                    out.settings.save();
                    apply_theme(ctx, out.settings.dark_theme);
                    self.items = out.items;
                    let mut oldest_first = self.items.clone();
                    oldest_first.reverse();
                    history::rewrite(&oldest_first);
                    #[cfg(windows)]
                    crate::native::reload_hotkeys();
                    self.import = None;
                    self.import_report = Some((out.done, out.skipped));
                }
                Event::EditCapture(b) => {
                    let (img, pending) = *b;
                    self.open_editor(crate::editor::Editor::new(img, None, Some(pending)));
                }
                Event::Pin(img) => self.add_pin(ctx, *img),
                Event::ShowQr(text) => {
                    self.qr = Some(QrView::new(text, false));
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(ctx);
                    }
                }
                Event::QrFound(codes) => {
                    if codes.is_empty() {
                        self.toast("No QR code was found in that area.", true);
                    } else {
                        let text = codes.join("\n");
                        tasks::copy_text(&text);
                        self.ocr = Some(OcrView { title: "QR code", text, copied: true, link: 0 });
                        if crate::gamecap::fullscreen_foreground().is_none() {
                            self.bring_to_front(ctx);
                        }
                    }
                }
                Event::ColorPicked(hex) => {
                    self.toast(format!("Colour {hex} copied"), false);
                    #[cfg(windows)]
                    crate::native::message("Colour copied", &hex);
                }
                Event::ClosePins => self.pins.clear(),
                Event::AfterCaptureWindow(b) => {
                    let (img, pending) = *b;
                    self.after_view = Some(AfterView { img, pending, tex: None });
                    self.bring_to_front(ctx);
                }
                Event::UpdateReady(v) => {
                    self.update_checking = false;
                    let new = self.update_ready.as_deref() != Some(v.as_str());
                    // Updating by itself: no window or notice; it installs quietly (see silent_update).
                    if self.updates_itself() {
                        self.update_ready = Some(v);
                        ctx.request_repaint();
                        continue;
                    }
                    if new {
                        #[cfg(windows)]
                        crate::native::update_notice(&v, true);
                    }
                    self.update_ready = Some(v);
                    if new && self.page != Page::About {
                        self.show_update_window(ctx);
                    }
                }
                Event::EditFile(p) => {
                    self.open_editor_file(&p);
                    self.bring_to_front(ctx);
                }
                Event::OpenAbout => {
                    // The About page's update card says the rest (no extra window on top).
                    self.update_hidden = true;
                    self.go(Page::About);
                    self.bring_to_front(ctx);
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
                    #[cfg(windows)]
                    if self.page != Page::About {
                        crate::native::update_notice(&r.version, false);
                    }
                    self.update = Some(*r);
                    // Asked from the About page, its button says "Download and install"; otherwise a window tells.
                    if self.page == Page::About {
                        self.update_hidden = true;
                    } else {
                        self.show_update_window(ctx);
                    }
                }
                Event::AfterUpload(b) => {
                    let (item, url) = *b;
                    self.after_upload = Some(AfterUploadView { item, url, tex: None });
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(ctx);
                    }
                }
                Event::BeforeUpload(b) => {
                    let (item, delete) = *b;
                    self.before_view = Some(BeforeView { item, delete, tex: None });
                    if crate::gamecap::fullscreen_foreground().is_none() {
                        self.bring_to_front(ctx);
                    }
                }
                Event::ClipboardPreview(show) => match tasks::read_clipboard() {
                    Some(c) => {
                        self.clip = Some(ClipView { content: c, tex: None });
                        if show {
                            self.bring_to_front(ctx);
                        }
                    }
                    None => self.toast("The clipboard has no picture, file or text to upload.", true),
                },
                Event::OpenPage(a) => match a {
                    settings::Action::OpenHistory => self.go(Page::History),
                    settings::Action::OpenImageHistory => self.go(Page::Home),
                    settings::Action::OpenEditor if self.editor.is_some() => self.editor_focus = true,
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
                    if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
                        it.bytes = bytes;
                        history::append(it);
                    }
                }
                Event::AutoCapture(on) => {
                    self.auto_capture = on;
                    let secs = self.shared.settings().auto_capture_secs;
                    self.toast(if on { format!("Auto capture on: every {secs} s. Same hotkey or menu to stop.") } else { "Auto capture off.".to_string() }, false);
                }
                Event::HotkeyProblems(p) => {
                    #[cfg(windows)]
                    let yields = crate::native::yields_hotkeys();
                    #[cfg(not(windows))]
                    let yields = false;
                    if p.is_empty() || yields {
                        if self.takeover.is_some() {
                            self.toast("All hotkeys are Sharecrab's now.", false);
                        }
                        self.takeover = None;
                    } else {
                        // Ask (in a centered window) whether to take the keys back.
                        let tried = self.takeover.as_ref().map(|t| t.tried).unwrap_or(false);
                        self.takeover = Some(Takeover::detect(&p, tried));
                        #[cfg(windows)]
                        if self.main_hwnd != 0 {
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

    fn hide_to_tray(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            if self.main_hwnd != 0 {
                ShowWindow(self.main_hwnd as _, SW_HIDE);
            }
            if !self.told_about_tray {
                self.told_about_tray = true;
                crate::native::message("Still running in the tray", "Hotkeys keep working. Right-click the tray icon for the menu or to exit.");
            }
        }
    }
}

pub const ICONS: &str = "icons";

/// Keep a window from being drawn on screen at all (DWM cloaking), or allow it again.
fn cloak_window(hwnd: isize, on: bool) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
        if hwnd != 0 {
            let v: i32 = on as i32;
            DwmSetWindowAttribute(hwnd as _, DWMWA_CLOAK as u32, &v as *const i32 as _, 4);
        }
    }
    #[cfg(not(windows))]
    let _ = (hwnd, on);
}

/// Colour the window's title bar to match the theme (Windows 10/11).
pub fn style_title_bar(hwnd: isize, dark: bool) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        if hwnd == 0 {
            return;
        }
        let on: i32 = dark as i32;
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20
        DwmSetWindowAttribute(hwnd as _, 20, &on as *const i32 as _, 4);
        let p = if dark { DARK } else { LIGHT };
        // COLORREF is 0x00BBGGRR. DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36.
        let caption: u32 = (p.bg.b() as u32) << 16 | (p.bg.g() as u32) << 8 | p.bg.r() as u32;
        let text: u32 = (p.text.b() as u32) << 16 | (p.text.g() as u32) << 8 | p.text.r() as u32;
        DwmSetWindowAttribute(hwnd as _, 35, &caption as *const u32 as _, 4);
        DwmSetWindowAttribute(hwnd as _, 36, &text as *const u32 as _, 4);
    }
    #[cfg(not(windows))]
    let _ = (hwnd, dark);
}

/// Arial for text (Segoe UI without it) and Segoe MDL2 Assets for menu icons when present.
pub fn apply_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut defs = FontDefinitions::default();
    let fonts_dir = std::env::var_os("WINDIR")
        .map(|w| PathBuf::from(w).join("Fonts"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));
    let load = |name: &str| std::fs::read(fonts_dir.join(name)).ok();
    let defaults = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut prop: Vec<String> = Vec::new();
    // Arial: plain and easy to read, small text included (the person chose it over Segoe UI);
    // Segoe UI when it's missing.
    if let Some(b) = load("arial.ttf").or_else(|| load("segoeui.ttf")) {
        defs.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(b)));
        prop.push("segoe".into());
    }
    prop.extend(defaults.iter().cloned());
    if let Some(b) = load("seguisym.ttf") {
        defs.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(b)));
        prop.push("symbols".into());
        if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
            mono.push("symbols".into());
        }
    }
    let mut icons: Vec<String> = Vec::new();
    for f in ["segmdl2.ttf", "SegoeIcons.ttf"] {
        if let Some(b) = load(f) {
            defs.font_data.insert("mdl2".into(), Arc::new(FontData::from_owned(b)));
            icons.push("mdl2".into());
            break;
        }
    }
    icons.extend(prop.iter().cloned());
    defs.families.insert(FontFamily::Proportional, prop);
    defs.families.insert(FontFamily::Name(ICONS.into()), icons);
    ctx.set_fonts(defs);
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = if dark { DARK } else { LIGHT };
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = if dark { Color32::from_rgb(0x2A, 0x2A, 0x2A) } else { Color32::WHITE };
    v.extreme_bg_color = if dark { Color32::from_rgb(0x1A, 0x1A, 0x1A) } else { Color32::WHITE };
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.accent.gamma_multiply(0.6);
    v.hyperlink_color = p.accent;
    v.window_corner_radius = CornerRadius::same(8);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.5));
    });
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Started for the tray: eframe makes the window visible after its first frame; hide it
        // again right after, so it isn't open (Task Manager listed it as an open window).
        if let Some(n) = self.hidden_frames.as_mut() {
            *n += 1;
            let n = *n;
            crate::trace(&format!("hidden start: frame {n}"));
            if n >= 2 {
                // Through eframe, so its idea of the window matches; repeated for a few frames
                // because its own "show after the first frame" can land late.
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            if n >= 6 {
                cloak_window(self.main_hwnd, false);
                self.hidden_frames = None;
            } else {
                ctx.request_repaint();
            }
        }
        self.handle_events(ctx);
        // A fresh start with a downloaded update waiting: the update window says so.
        if !self.startup_update_shown && self.hidden_frames.is_none() {
            self.startup_update_shown = true;
            if self.update_ready.is_some() && !self.updates_itself() {
                self.show_update_window(ctx);
            }
        }
        self.silent_update(ctx);
        // Pinned pictures and the lone update window must keep drawing while the main window sits in the tray.
        // The editor's own window too.
        if !self.pins.is_empty() || self.editor.is_some() || (self.update_alone && !self.update_hidden) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.thumbs.poll(&ctx);
        let before = self.shared.settings();
        let mut s = before.clone();

        // Close button hides to the tray; the tray menu has Exit.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            #[cfg(windows)]
            if s.close_to_tray && crate::native::running() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_to_tray();
                // Closed with X: it opens in the middle of the screen next time.
                crate::native::center_next_show();
            }
        }

        // Files dropped on the window are uploaded.
        let mut dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        // A picture dragged from the gallery and let go over Sharecrab itself: nothing happens.
        #[cfg(windows)]
        if !dropped.is_empty() && crate::dragout::take_own_drop() {
            dropped.clear();
        }
        if self.page == Page::Tools {
            // On the tools page, dropped files are what the tool works on.
            self.tool_page.add_files(dropped);
        } else {
            for p in dropped {
                self.upload_path(&p);
            }
        }

        let pal = self.pal(&s);
        let menu = egui::Panel::left("menu")
            .exact_size(MENU_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(pal.bg).inner_margin(Margin { left: 6, right: 2, top: 8, bottom: 8 }))
            .show(ui, |ui| self.menu(ui, &mut s, pal));
        // ShareX 22.5's dividers: a 1 px dark line between the menu and the page, and a lighter one
        // under the title bar.
        {
            let m = menu.response.rect;
            ui.painter().line_segment([Pos2::new(m.right() - 0.5, m.top()), Pos2::new(m.right() - 0.5, m.bottom())], Stroke::new(1.0, pal.edge));
        }
        // As laid out (in pixels), for the values check (mechanics).
        MENU_SHOWN_PX.store((menu.response.rect.width() * ctx.pixels_per_point()).round() as u32, std::sync::atomic::Ordering::Relaxed);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(pal.panel).inner_margin(Margin { left: 8, right: 4, top: 8, bottom: 4 }))
            .show(ui, |ui| self.central(ui, &mut s, pal));
        let top = ctx.content_rect();
        ui.painter()
            .line_segment([Pos2::new(top.left(), top.top() + 0.5), Pos2::new(top.right(), top.top() + 0.5)], Stroke::new(1.0, pal.sep));

        self.windows(&ctx, &mut s, pal);
        self.draw_toasts(&ctx, pal);

        if s != before {
            if s.dark_theme != before.dark_theme {
                apply_theme(&ctx, s.dark_theme);
                style_title_bar(self.main_hwnd, s.dark_theme);
            }
            let hotkeys_changed = s.hotkeys != before.hotkeys;
            if let Ok(mut g) = self.shared.settings.lock() {
                // Keep a value the helper may have just changed (last region).
                if s.last_region == before.last_region {
                    s.last_region = g.last_region;
                }
                *g = s.clone();
            }
            if self.shot.is_none() {
                s.save();
            }
            #[cfg(windows)]
            if hotkeys_changed {
                crate::native::reload_hotkeys();
            }
            let _ = hotkeys_changed;
        } else if self.shot.is_none() {
            // The helper thread can change the last region; persist it lazily.
            let cur = self.shared.settings();
            if cur.last_region != before.last_region {
                cur.save();
            }
        }

        if !self.toasts.is_empty() || self.recording {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.screenshot_mode(&ctx);
    }

    /// Off-screen checks press the mouse's back button once or twice here.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some((_, frame, _)) = &self.shot else { return };
        let presses: &[u32] = match std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() {
            Ok("stats-back") => &[50],
            Ok("stats-back2") => &[50, 60],
            _ => return,
        };
        if presses.contains(&(*frame as u32)) {
            for pressed in [true, false] {
                raw.events.push(egui::Event::PointerButton { pos: Pos2::new(400.0, 300.0), button: egui::PointerButton::Extra1, pressed, modifiers: Default::default() });
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.shot.is_none() {
            self.shared.settings().save();
        }
        #[cfg(windows)]
        crate::native::shutdown();
    }
}

impl App {
    fn screenshot_mode(&mut self, ctx: &egui::Context) {
        let Some((path, frames, done)) = self.shot.as_mut() else {
            return;
        };
        *frames += 1;
        ctx.request_repaint();
        // A check of the tray (main window hidden): survived this many frames, say so and end.
        if std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some() {
            // The update window comes once the main window is hidden (as at start-up).
            if *frames == 20 {
                self.update_hidden = false;
            }
            if *frames == 60 {
                let _ = std::fs::write(path.with_extension("hidden-ok"), "ok");
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        if *frames == 120 {
            let path = path.clone();
            let done2 = done.clone();
            let ctx2 = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.size;
                let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
                    let _ = buf.save(&path);
                }
                // Layout facts beside the picture (the values check reads them).
                let menu = MENU_SHOWN_PX.load(std::sync::atomic::Ordering::Relaxed);
                let _ = std::fs::write(path.with_extension("layout.json"), format!("{{\"menu_width\": {menu}, \"width\": {w}, \"height\": {h}}}"));
                done2.store(true, std::sync::atomic::Ordering::SeqCst);
                ctx2.request_repaint();
            })));
        }
        if done.load(std::sync::atomic::Ordering::SeqCst) || *frames > 1200 {
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // ------------------------------------------------------------- left menu

    fn menu(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.menu_items(ui, s, pal);
    }

    fn menu_items(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if page_row(ui, pal, Page::Home.icon(), Page::Home.title(), self.page == Page::Home).clicked() {
                self.go(Page::Home);
            }
            if page_row(ui, pal, Page::History.icon(), "History", self.page == Page::History).clicked() {
                self.go(Page::History);
            }
            separator(ui, pal);
            self.sub(ui, pal, "\u{E722}", "Capture", |app, ui| app.capture_menu(ui, s));
            self.sub(ui, pal, "\u{E898}", "Upload", |app, ui| app.upload_menu(ui));
            self.sub(ui, pal, "\u{E945}", "Workflows", |app, ui| app.workflow_menu(ui, s));
            self.sub(ui, pal, "\u{E90F}", "Tools", |app, ui| app.tools_menu(ui));
            separator(ui, pal);
            self.sub(ui, pal, "\u{E8B9}", "After capture tasks", |_, ui| {
                ui.checkbox(&mut s.quick_task_menu, "Show the quick task menu (choose each time)");
                ui.checkbox(&mut s.after_capture_window, "Show the after-capture window");
                ui.checkbox(&mut s.beautify_image, "Beautify");
                ui.checkbox(&mut s.add_effects, "Add image effect");
                ui.separator();
                ui.checkbox(&mut s.copy_image, "Copy image to clipboard");
                ui.checkbox(&mut s.save_image, "Save image to file");
                ui.checkbox(&mut s.upload_image, "Upload image to host");
                ui.checkbox(&mut s.copy_file_path, "Copy file path to clipboard");
                ui.checkbox(&mut s.open_folder, "Show file in folder");
                ui.checkbox(&mut s.copy_file, "Copy file to clipboard");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.save_thumbnail, "Save a thumbnail too, width");
                    ui.add_enabled(s.save_thumbnail, egui::DragValue::new(&mut s.thumbnail_width).range(16..=4000).suffix(" px"));
                });
                ui.checkbox(&mut s.save_as_dialog, "Save with a \"Save as\" dialog");
                ui.checkbox(&mut s.open_editor, "Open in image editor");
                ui.checkbox(&mut s.pin_to_screen, "Pin to screen");
                ui.checkbox(&mut s.print_image, "Print");
                ui.checkbox(&mut s.run_actions, "Run other programs (actions)");
                ui.checkbox(&mut s.copy_folder_path, "Copy folder path to clipboard");
                ui.checkbox(&mut s.analyze_image, "Analyse the picture (AI)");
                ui.checkbox(&mut s.scan_qr, "Scan for QR codes");
                ui.checkbox(&mut s.do_ocr, "Read the text (OCR)");
                ui.checkbox(&mut s.before_upload_window, "Ask before uploading");
                ui.checkbox(&mut s.delete_after_upload, "Delete the file after uploading");
                ui.label(egui::RichText::new("Beautify, effect and actions: Task settings").small());
                ui.separator();
                ui.checkbox(&mut s.play_sound, "Play capture sound");
                ui.separator();
                ui.checkbox(&mut s.show_notification, "Show a notification");
            });
            self.sub(ui, pal, "\u{E753}", "After upload tasks", |_, ui| {
                ui.checkbox(&mut s.copy_url, "Copy URL to clipboard");
                ui.checkbox(&mut s.open_url, "Open URL");
                ui.checkbox(&mut s.shorten_url, "Shorten URL (is.gd)");
                ui.checkbox(&mut s.show_qr, "Show QR code");
                ui.checkbox(&mut s.after_upload_window, "Show the after-upload window");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.share_url, "Share the link with");
                    egui::ComboBox::from_id_salt("share-service").selected_text(s.share_service.label()).show_ui(ui, |ui| {
                        for svc in settings::ShareService::ALL {
                            ui.selectable_value(&mut s.share_service, svc, svc.label());
                        }
                    });
                });
                if s.share_service == settings::ShareService::Custom {
                    ui.add(egui::TextEdit::singleline(&mut s.share_custom).hint_text("https://example.com/share?u={url}").desired_width(260.0));
                }
                if s.share_service == settings::ShareService::Pushbullet {
                    ui.add(egui::TextEdit::singleline(&mut s.pushbullet_token).password(true).hint_text("Pushbullet access token").desired_width(260.0));
                }
            });
            self.sub(ui, pal, "\u{E774}", "Destinations", |app, ui| {
                ui.radio_value(&mut s.upload_image, false, "Keep on this computer only");
                ui.separator();
                ui.label(egui::RichText::new("Upload every capture to:").small());
                for svc in settings::Service::ALL {
                    let label = if svc == settings::Service::Custom && !s.uploader.request_url.is_empty() {
                        format!("Custom uploader: {}", s.uploader.name)
                    } else {
                        svc.label().to_string()
                    };
                    let chosen = s.upload_image && s.service == svc;
                    if ui.radio(chosen, label).clicked() {
                        s.service = svc;
                        s.upload_image = true;
                        let needs_setup = (svc == settings::Service::Imgur && s.imgur_client_id.trim().is_empty())
                            || (svc == settings::Service::Custom && s.uploader.request_url.trim().is_empty());
                        if needs_setup {
                            app.go(Page::Destinations);
                        }
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Destination settings…").clicked() {
                    app.go(Page::Destinations);
                    ui.close();
                }
            });
            if row(ui, pal, "\u{E8B7}", "Screenshots folder...", false).clicked() {
                let dir = s.screenshots_root();
                let _ = std::fs::create_dir_all(&dir);
                tasks::open_path(&dir);
            }
            if page_row(ui, pal, "\u{E9D2}", "Stats...", self.page == Page::Stats).clicked() {
                self.go(Page::Stats);
            }
            separator(ui, pal);
            self.sub(ui, pal, "\u{EBE8}", "Debug", |app, ui| {
                // Only in the test build (SharecrabDev): not part of what's published.
                if cfg!(debug_assertions) && ui.button("Compare with ShareX…").clicked() {
                    app.go(Page::Compare);
                    ui.close();
                }
                if ui.button("Open data folder").clicked() {
                    let d = settings::data_dir();
                    let _ = std::fs::create_dir_all(&d);
                    tasks::open_path(&d);
                    ui.close();
                }
                if ui.button("Open settings file").clicked() {
                    s.save();
                    tasks::show_in_folder(&Settings::path());
                    ui.close();
                }
                ui.separator();
                if ui.button("Copy a debug report").on_hover_text("Version, Windows, screens, the settings that matter (no keys, passwords or folders) and the log's last lines, ready to paste into a message or a GitHub issue.").clicked() {
                    tasks::copy_text(&crate::applog::report(s));
                    app.toast("Debug report copied: paste it into your message.", false);
                    ui.close();
                }
                if ui.button("Save a debug report\u{2026}").clicked() {
                    let name = format!("Sharecrab-debug-report-{}.txt", crate::naming::now().text().get(..10).unwrap_or("now"));
                    if let Some(f) = rfd::FileDialog::new().set_file_name(&name).add_filter("Text", &["txt"]).save_file() {
                        match std::fs::write(&f, crate::applog::report(s)) {
                            Ok(()) => tasks::show_in_folder(&f),
                            Err(e) => app.toast(format!("Couldn't save the report: {e}"), true),
                        }
                    }
                    ui.close();
                }
                if ui.button("Open the log file").clicked() {
                    let p = crate::applog::path();
                    if p.is_file() {
                        tasks::show_in_folder(&p);
                    } else {
                        let _ = std::fs::create_dir_all(crate::applog::folder());
                        tasks::open_path(&crate::applog::folder());
                    }
                    ui.close();
                }
                ui.separator();
                if ui.button("Re-register hotkeys").clicked() {
                    #[cfg(windows)]
                    crate::native::reload_hotkeys();
                    ui.close();
                }
            });
            // Settings and About in the last group, beside Debug (as ShareX's last group).
            let here = in_settings(self.page) && self.page != Page::About;
            if page_row(ui, pal, "\u{E713}", "Settings...", here).clicked() && !here {
                self.go(Page::AppSettings);
            }
            if page_row(ui, pal, "\u{E946}", "About...", self.page == Page::About).clicked() && self.page != Page::About {
                self.go(Page::About);
            }
        });
    }

    fn sub(
        &mut self,
        ui: &mut egui::Ui,
        pal: Palette,
        icon: &str,
        label: &str,
        add: impl FnOnce(&mut App, &mut egui::Ui),
    ) {
        let resp = row(ui, pal, icon, label, true);
        egui::Popup::menu(&resp).align(RectAlign::RIGHT_START).gap(2.0).show(|ui| {
            ui.set_min_width(220.0);
            add(self, ui);
        });
    }

    fn capture_menu(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        let items = [
            (Action::Fullscreen, "🖵  Fullscreen"),
            (Action::ActiveWindow, "🗔  Active window"),
            (Action::ActiveMonitor, "🖥  Active monitor"),
            (Action::Region, "⬚  Region"),
            (Action::RegionLive, "\u{2B1A}  Region on the live screen"),
            (Action::LastRegion, "↺  Last region"),
            (Action::CustomRegion, "⛶  Fixed region"),
            (Action::ScrollingCapture, "⇳  Scrolling capture"),
            (Action::Ocr, "🔤  Text (OCR)"),
        ];
        for (a, label) in items {
            if crate::icons::button(ui, label).clicked() {
                ui.close();
                self.run(a);
            }
        }
        #[cfg(windows)]
        crate::icons::menu_button(ui, "🗔  Window", |ui| {
            let list = crate::capture::window_list();
            if list.is_empty() {
                ui.label("No windows");
            }
            for (hwnd, title) in list {
                let shown: String = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "…" } else { title.clone() };
                if ui.button(shown).on_hover_text(&title).clicked() {
                    ui.close();
                    crate::native::run_window(hwnd);
                }
            }
        });
        let auto = if self.auto_capture { "⏹  Stop auto capture" } else { "⏲  Auto capture" };
        if crate::icons::button(ui, auto).on_hover_text("A capture every few seconds (Task settings › Auto capture)").clicked() {
            ui.close();
            self.run(Action::AutoCapture);
        }
        ui.separator();
        if self.recording {
            if crate::icons::button(ui, "⏹  Stop screen recording").clicked() {
                ui.close();
                self.run(Action::StopRecording);
            }
        } else {
            if crate::icons::button(ui, "🎥  Screen recording").clicked() {
                ui.close();
                self.run(Action::RecordVideo);
            }
            if crate::icons::button(ui, "🎞  Screen recording (GIF)").clicked() {
                ui.close();
                self.run(Action::RecordGif);
            }
            if crate::icons::button(ui, "🗔  Record the active window").on_hover_text("The window that was in front before this menu, without picking an area").clicked() {
                ui.close();
                self.run(Action::RecordActiveWindow);
            }
        }
        ui.separator();
        crate::icons::menu_button(ui, "⏱  Screenshot delay", |ui| {
            for d in [0.0f32, 1.0, 2.0, 3.0, 5.0, 10.0] {
                ui.radio_value(&mut s.capture_delay_secs, d, if d == 0.0 { "No delay".to_string() } else { format!("{d} seconds") });
            }
        });
    }

    fn upload_menu(&mut self, ui: &mut egui::Ui) {
        if crate::icons::button(ui, "📄  Upload file...").clicked() {
            ui.close();
            if let Some(files) = rfd::FileDialog::new().set_title("Upload files").pick_files() {
                for f in files {
                    self.upload_path(&f);
                }
            }
        }
        if crate::icons::button(ui, "📋  Upload from clipboard\u{2026}").on_hover_text("Shows what's on the clipboard first; the hotkey can upload it straight away").clicked() {
            ui.close();
            self.run(Action::ClipboardPreview);
        }
        if crate::icons::button(ui, "📝  Upload text...").clicked() {
            ui.close();
            self.text_upload = Some(String::new());
        }
        if crate::icons::button(ui, "🔗  Upload from a link...").clicked() {
            ui.close();
            // A copied link is put in already.
            let copied = arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default();
            let copied = copied.trim();
            self.link_upload = Some(if copied.starts_with("http") && !copied.contains(char::is_whitespace) { copied.to_string() } else { String::new() });
        }
        if crate::icons::button(ui, "📁  Upload folder...").clicked() {
            ui.close();
            if let Some(d) = rfd::FileDialog::new().set_title("Upload a folder (packed as .zip)").pick_folder() {
                self.upload_folder(d);
            }
        }
        let last = self.items.iter().find(|i| i.exists()).cloned();
        if crate::icons::enabled(ui, last.is_some(), "⬆  Upload last capture").clicked() {
            ui.close();
            if let Some(it) = last {
                tasks::start_upload(self.shared.clone(), it);
            }
        }
        ui.label(egui::RichText::new("Tip: drop files on this window to upload them.").small().weak());
    }

    fn workflow_menu(&mut self, ui: &mut egui::Ui, s: &Settings) {
        for hk in s.hotkeys.clone() {
            let text = format!("{}    {}", hk.action.label(), hk.text());
            if ui.button(text).clicked() {
                ui.close();
                self.run(hk.action);
            }
        }
        ui.separator();
        if ui.button("Edit hotkeys…").clicked() {
            ui.close();
            self.go(Page::Hotkeys);
        }
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Image editor…").clicked() {
            ui.close();
            if self.editor.is_some() {
                self.editor_focus = true;
            } else if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file() {
                self.open_editor_file(&f);
            }
        }
        if ui.button("Image and file tools…").clicked() {
            ui.close();
            self.go(Page::Tools);
        }
        if ui.button("Screen colour picker").clicked() {
            ui.close();
            self.run(Action::ColorPicker);
        }
        if ui.button("Monitor test").clicked() {
            ui.close();
            self.run(Action::MonitorTest);
        }
        if ui.button(if cfg!(windows) && crate::screens::highlighter_on() { "Pointer highlighter off" } else { "Pointer highlighter" }).clicked() {
            ui.close();
            self.run(Action::MouseHighlighter);
        }
        if ui.button("Actions toolbar").clicked() {
            ui.close();
            self.run(Action::ActionsToolbar);
        }
        if ui.button("Pin a part of the screen").clicked() {
            ui.close();
            self.run(Action::PinRegion);
        }
        if ui.button("Analyse a part of the screen (AI)").clicked() {
            ui.close();
            self.run(Action::AnalyzeImage);
        }
        if ui.button("Screen ruler").on_hover_text("Drag over what to measure; its size is shown and copied").clicked() {
            ui.close();
            self.run(Action::Ruler);
        }
        if ui.button(if cfg!(windows) && crate::rulerbar::ruler_open() { "Close the ruler bar" } else { "Ruler bar" }).on_hover_text("A ruler that stays on top: drag it, R turns it, the wheel makes it longer").clicked() {
            ui.close();
            self.run(Action::RulerBar);
        }
        if ui.button("Borderless windows\u{2026}").clicked() {
            ui.close();
            self.tool_page.tool = crate::toolpage::Tool::Borderless;
            self.go(Page::Tools);
        }
        if ui.button("Video converter\u{2026}").clicked() {
            ui.close();
            self.tool_page.tool = crate::toolpage::Tool::VideoConvert;
            self.go(Page::Tools);
        }
        if ui.button("Read QR code from screen").clicked() {
            ui.close();
            self.run(Action::QrScan);
        }
        if ui.button("Make a QR code…").clicked() {
            ui.close();
            self.qr = Some(QrView::new(String::new(), true));
        }
        if ui.button("Pin a picture to the screen…").clicked() {
            ui.close();
            if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file() {
                match image::open(&f) {
                    Ok(img) => {
                        let ctx = ui.ctx().clone();
                        self.add_pin(&ctx, img.to_rgba8());
                    }
                    Err(e) => self.toast(e.to_string(), true),
                }
            }
        }
        if ui.button("Pin the copied picture").clicked() {
            ui.close();
            self.run(Action::PinClipboard);
        }
        if ui.add_enabled(!self.pins.is_empty(), egui::Button::new("Close all pinned pictures")).clicked() {
            ui.close();
            self.pins.clear();
        }
        ui.separator();
        if ui.button("Capture text from the screen (OCR)").clicked() {
            ui.close();
            self.run(Action::Ocr);
        }
        if ui.button("Read text from a picture file…").clicked() {
            ui.close();
            if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file() {
                self.ocr_file(&f);
            }
        }
        ui.separator();
        let last = self.items.iter().find(|i| i.exists()).cloned();
        let has = last.is_some();
        if ui.add_enabled(has, egui::Button::new("Open last capture")).clicked() {
            ui.close();
            if let Some(it) = &last {
                tasks::open_path(Path::new(&it.path));
            }
        }
        if ui.add_enabled(has, egui::Button::new("Show last capture in folder")).clicked() {
            ui.close();
            if let Some(it) = &last {
                tasks::show_in_folder(Path::new(&it.path));
            }
        }
        if ui.add_enabled(has, egui::Button::new("Copy last picture again")).clicked() {
            ui.close();
            if let Some(it) = &last {
                match image::open(&it.path) {
                    Ok(img) => match tasks::copy_image(&img.to_rgba8()) {
                        Ok(()) => self.toast("Copied to clipboard", false),
                        Err(e) => self.toast(e, true),
                    },
                    Err(e) => self.toast(e.to_string(), true),
                }
            }
        }
        let link = self.items.iter().find(|i| !i.url.is_empty()).map(|i| i.url.clone());
        if ui.add_enabled(link.is_some(), egui::Button::new("Copy last link")).clicked() {
            ui.close();
            if let Some(l) = link {
                tasks::copy_text(&l);
                self.toast("Link copied", false);
            }
        }
    }

    fn upload_path(&mut self, p: &Path) {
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
            source: "Upload".into(),
            width: 0,
            height: 0,
            bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
        };
        history::append(&item);
        self.items.insert(0, item.clone());
        tasks::start_upload(self.shared.clone(), item);
    }

    // ------------------------------------------------------------- right side

    /// Open a page in the main area (the menu item's own place).
    fn go(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.go_now(page);
    }

    fn ask_leave(&mut self, l: Leave) {
        self.leaving = Some(l);
        self.leaving_seen = false;
    }

    /// Open a picture in the editor's window; one with unsaved edits there is asked about first.
    fn open_editor(&mut self, ed: crate::editor::Editor) {
        if self.editor.as_ref().is_some_and(|e| e.unsaved() || e.pending.is_some()) {
            self.ask_leave(Leave::Open(Box::new(ed)));
        } else {
            self.editor = Some(ed);
        }
        self.editor_focus = true;
        // Previews (pictures of the app) show the editor inside the main window.
        if self.shot.is_some() {
            self.go_now(Page::Editor);
        }
    }

    fn go_now(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        if !matches!(page, Page::Destinations | Page::CustomUploader) {
            self.upload_test = None;
        }
        let now = self.place();
        self.nav.leave(now);
        self.page = page;
    }

    /// What's seen right now.
    fn place(&self) -> (Page, crate::stats_filter::Filter) {
        (self.page, self.stats_page.filter.clone())
    }

    fn show_place(&mut self, (page, filter): (Page, crate::stats_filter::Filter)) {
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

    /// The mouse's back and forward buttons, Alt+Left and Alt+Right, the keyboard's back key, and
    /// Esc. An open menu is only closed.
    fn navigate(&mut self, ctx: &egui::Context) {
        use egui::{Key, PointerButton};
        let (back, forward, esc) = ctx.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Extra1) || i.key_pressed(Key::BrowserBack) || (i.modifiers.alt && i.key_pressed(Key::ArrowLeft)),
                i.pointer.button_pressed(PointerButton::Extra2) || (i.modifiers.alt && i.key_pressed(Key::ArrowRight)),
                i.key_pressed(Key::Escape),
            )
        });
        if !(back || forward || esc) {
            return;
        }
        if egui::Popup::is_any_open(ctx) {
            egui::Popup::close_all(ctx);
            return;
        }
        // A question or result is open over the page.
        if self.ocr.is_some() || self.import.is_some() || self.takeover.is_some() || self.leaving.is_some() {
            return;
        }
        if forward {
            self.go_forward();
        } else if back && (self.page != Page::Home || self.nav.previous().is_some()) {
            self.go_back();
        } else if esc && self.page != Page::Home && !ctx.egui_wants_keyboard_input() {
            self.go_back();
        }
    }

    /// A page: a header with its icon and title, then its contents.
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

    /// Settings as RustyFiles has them: "Settings", a search box and the list of parts on the
    /// left, the chosen part beside it.
    fn settings_view(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        let cur = self.settings_index();
        let list = Rect::from_min_size(area.min, egui::vec2(196.0, area.height()));
        let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list.shrink2(egui::vec2(6.0, 4.0))).layout(egui::Layout::top_down(egui::Align::Min)));
        list_ui.add_space(4.0);
        list_ui.label(egui::RichText::new("Settings").size(22.0));
        list_ui.add_space(10.0);
        list_ui.horizontal(|ui| {
            ui.label(egui::RichText::new("\u{E721}").family(egui::FontFamily::Name(ICONS.into())).size(13.0).color(pal.weak));
            ui.add(egui::TextEdit::singleline(&mut self.settings_search).hint_text("Search settings").desired_width(f32::INFINITY));
        });
        list_ui.add_space(8.0);
        let q = self.settings_search.trim().to_lowercase();
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("settings-list").auto_shrink([false, false]).show(&mut list_ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, c) in SETTINGS.iter().enumerate() {
                if !q.is_empty() && !c.name.to_lowercase().contains(&q) && !c.words.contains(q.as_str()) {
                    continue;
                }
                if c.gap && q.is_empty() {
                    separator(ui, pal);
                }
                if page_row(ui, pal, c.icon, c.name, i == cur).clicked() && i != cur {
                    open = Some(i);
                }
            }
        });
        if let Some(i) = open {
            self.open_settings(i);
            return;
        }
        ui.painter().line_segment([Pos2::new(list.right(), list.top()), Pos2::new(list.right(), list.bottom())], Stroke::new(1.0, pal.sep));
        let body = Rect::from_min_max(Pos2::new(list.right() + 16.0, area.top()), area.max);
        let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        let part = &SETTINGS[cur];
        egui::ScrollArea::both().id_salt(("settings", cur)).auto_shrink([false, false]).show(&mut body_ui, |ui| {
            ui.set_max_width((ui.available_width() - 12.0).min(760.0));
            ui.add_space(4.0);
            ui.label(egui::RichText::new(part.name).size(22.0));
            ui.add_space(10.0);
            let show = |app: &mut Self, ui: &mut egui::Ui, s: &mut Settings, p: Part| match p {
                Part::General(k) => app.app_settings_body(ui, s, pal, k),
                Part::Task(k) => task_settings(ui, s, pal, k),
                Part::Page(p) => app.page_body(ui, p, s, pal),
            };
            show(self, ui, s, part.show);
            if let Some((more, heading)) = part.also {
                ui.add_space(12.0);
                ui.label(egui::RichText::new(heading).size(16.0).strong());
                ui.add_space(4.0);
                show(self, ui, s, more);
            }
            ui.add_space(16.0);
        });
    }

    fn page_view(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        let page = self.page;
        if in_settings(page) {
            self.settings_view(ui, s, pal);
            return;
        }
        let in_settings = false;
        let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
        crate::icons::line(
            ui.painter(),
            bar.left() + 12.0,
            bar.left() + 32.0,
            bar.center().y,
            (if in_settings { "\u{E713}" } else { page.icon() }, FontId::new(20.0, egui::FontFamily::Name(ICONS.into())), pal.accent),
            (if in_settings { "Settings" } else { page.title() }, FontId::proportional(22.0), pal.text),
        );
        self.tidy_nav();
        let to = self.nav.previous().map(|p| p.0).unwrap_or(Page::Home);
        let label = if to == page { "Back".to_string() } else { format!("Back to {}", to.title()) };
        let font = FontId::proportional(13.0);
        let w = ui.painter().layout_no_wrap(label.clone(), font.clone(), pal.text).size().x + 46.0;
        let button = Rect::from_min_size(Pos2::new(bar.right() - 8.0 - w, bar.top() + 2.0), egui::vec2(w, 28.0));
        let resp = ui.interact(button, ui.scope_id().with("back"), Sense::click());
        ui.painter().rect_filled(button, CornerRadius::same(6), if resp.hovered() { pal.tile_hover } else { pal.tile });
        crate::icons::line(
            ui.painter(),
            button.left() + 18.0,
            button.left() + 34.0,
            button.center().y,
            ("\u{E72B}", FontId::new(12.0, egui::FontFamily::Name(ICONS.into())), pal.text),
            (&label, font, pal.text),
        );
        let tip = if to == page { "Back to how this page was (mouse back button, Esc or Alt+Left)" } else { "Mouse back button, Esc or Alt+Left" };
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
            self.go_back();
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 8.0, 9.0), Sense::hover());
        ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0, pal.sep));
        if self.page != page {
            return;
        }
        // Pages with their own scrolling list use the whole area; the rest scroll as one.
        if matches!(page, Page::History | Page::Editor | Page::Stats) {
            self.page_body(ui, page, s, pal);
        } else {
            egui::ScrollArea::vertical().id_salt(("page", page.title())).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width((ui.available_width() - 12.0).min(760.0));
                ui.add_space(4.0);
                self.page_body(ui, page, s, pal);
                ui.add_space(16.0);
            });
        }
    }

    fn central(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        self.navigate(&ui.ctx().clone());
        // Preview: what the Capture and Upload menus hold, drawn as Windows lists them.
        if self.shot.is_some() && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("menus") {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(240.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                    ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    self.capture_menu(ui, s);
                    self.upload_menu(ui);
                });
            });
            return;
        }
        if self.recording {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width() - 8.0, 34.0), Sense::click());
            ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(0xB3, 0x26, 0x1E));
            let font = FontId::proportional(14.0);
            crate::icons::line(
                ui.painter(),
                rect.left() + 18.0,
                rect.left() + 30.0,
                rect.center().y,
                ("●", font.clone(), Color32::WHITE),
                ("Recording the screen — click here to stop", font, Color32::WHITE),
            );
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.run(Action::StopRecording);
            }
            ui.add_space(8.0);
        }
        if self.page != Page::Home {
            self.page_view(ui, s, pal);
            return;
        }
        if self.items.is_empty() {
            self.empty_state(ui, s, pal);
            return;
        }
        self.captures(ui, s, pal);
    }

    /// Every capture as a picture: search, size, and only the visible rows are drawn.
    fn captures(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        let found = self.found();
        self.thumbs.sharp = s.sharp_gallery;
        let room = ui.available_width() - 12.0;
        // "As fits" and "3 per row" fill the width exactly.
        let filling = |n: f32| ((room - (n - 1.0) * TILE_GAP) / n).floor().max(120.0);
        let fits = filling(((room + TILE_GAP) / (TILE_W + TILE_GAP)).round().max(1.0));
        let w = match s.captures_size {
            x if x > 0.0 => x.min(room.max(120.0)),
            x if x < 0.0 => filling(3.0),
            _ => fits,
        };
        ui.horizontal_wrapped(|ui| {
            self.search_box(ui, (room - 420.0).clamp(150.0, 260.0), pal);
            let n = if found.len() == self.items.len() { format!("{n} items", n = found.len()) } else { format!("{} of {}", found.len(), self.items.len()) };
            ui.label(egui::RichText::new(n).color(pal.weak));
            ui.add_space(6.0);
            let mut size = w;
            if ui.add(egui::Slider::new(&mut size, 120.0..=520.0).show_value(false)).on_hover_text("Picture size").changed() {
                s.captures_size = size;
            }
            if ui.selectable_label(s.captures_size == 0.0, "As fits").clicked() {
                s.captures_size = 0.0;
            }
            if ui.selectable_label(s.captures_size < 0.0, "3 per row").clicked() {
                s.captures_size = -1.0;
            }
        });
        ui.add_space(6.0);
        if found.is_empty() {
            ui.label(egui::RichText::new("Nothing matches the search.").color(pal.weak));
            return;
        }
        let h = if w <= TILE_W { TILE_H } else { w * 0.78 + 26.0 };
        let cols = (((room + TILE_GAP + 0.5) / (w + TILE_GAP)).floor() as usize).max(1);
        let mut remove = None;
        ui.spacing_mut().item_spacing.y = TILE_GAP;
        egui::ScrollArea::vertical().id_salt("captures").auto_shrink([false, false]).show_rows(ui, h, found.len().div_ceil(cols), |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = TILE_GAP;
                    for i in found.iter().skip(row * cols).take(cols) {
                        let Some(it) = self.items.get(*i).cloned() else { continue };
                        if let Some(r) = self.tile(ui, &it, w, h, pal) {
                            remove = Some(r);
                        }
                    }
                });
            }
        });
        if let Some((id, delete_file)) = remove {
            self.remove_item(id, delete_file);
        }
    }

    /// The search field, its magnifier in the middle of its height.
    fn search_box(&mut self, ui: &mut egui::Ui, width: f32, pal: Palette) {
        let r = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Search names, dates and links").desired_width(width).margin(Margin { left: 30, right: 8, top: 4, bottom: 4 }));
        let font = FontId::proportional(13.0);
        let at = Pos2::new(r.rect.left() + 16.0, r.rect.center().y + crate::icons::cap_offset(ui.painter(), &font));
        crate::icons::draw(ui.painter(), at, "\u{E721}", FontId::new(13.0, egui::FontFamily::Name(ICONS.into())), pal.weak);
    }

    /// The items the search finds, newest first (their places in the list).
    fn found(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        let fits = |i: &Item| f.is_empty() || i.path.to_lowercase().contains(&f) || i.time.contains(&f) || i.url.to_lowercase().contains(&f);
        self.items.iter().enumerate().filter(|(_, i)| fits(i)).map(|(n, _)| n).collect()
    }

    fn empty_state(&mut self, ui: &mut egui::Ui, s: &Settings, pal: Palette) {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("\u{E722}").family(egui::FontFamily::Name(ICONS.into())).size(54.0).color(pal.accent));
            ui.add_space(6.0);
            ui.label(egui::RichText::new("No captures yet").size(22.0).strong());
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Your screenshots and recordings will appear here.").color(pal.weak));
            ui.add_space(18.0);
            let card_w = 400.0;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - card_w) / 2.0).max(0.0));
                Frame::new().fill(pal.tile).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(16)).show(ui, |ui| {
                    ui.set_width(card_w - 32.0);
                    egui::Grid::new("keys").num_columns(2).spacing([28.0, 8.0]).show(ui, |ui| {
                        for hk in &s.hotkeys {
                            ui.label(egui::RichText::new(hk.text()).strong().color(pal.accent));
                            ui.label(hk.action.label());
                            ui.end_row();
                        }
                    });
                });
            });
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                let w = 3.0 * 150.0 + 16.0;
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                if ui.add_sized([150.0, 32.0], egui::Button::new("Capture region")).clicked() {
                    self.run(Action::Region);
                }
                if ui.add_sized([150.0, 32.0], egui::Button::new("Entire screen")).clicked() {
                    self.run(Action::Fullscreen);
                }
                if ui.add_sized([150.0, 32.0], egui::Button::new("Upload a file")).clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_file() {
                        self.upload_path(&f);
                    }
                }
            });
            ui.add_space(10.0);
            ui.label(egui::RichText::new("You can also drop files here to upload them.").size(13.0).color(pal.weak));
        });
    }

    /// One picture tile. Returns a removal request.
    fn tile(&mut self, ui: &mut egui::Ui, it: &Item, w: f32, h: f32, pal: Palette) -> Option<(u64, bool)> {
        // Click to pick, drag out to copy the file wherever it's dropped.
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click_and_drag());
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let hovered = resp.hovered();
        let selected = self.selected == Some(it.id);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(4), if hovered { pal.tile_hover } else { pal.tile });
        if selected {
            painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(2.0, pal.accent), StrokeKind::Inside);
        } else {
            painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, pal.edge), StrokeKind::Inside);
        }
        let title_h = 26.0;
        let name = it.file_name();
        let font = FontId::proportional(13.5);
        let galley = painter.layout_no_wrap(name.clone(), font.clone(), pal.text);
        let name_shown = if galley.size().x > w - 8.0 { elide(&name, ui, &font, w - 8.0) } else { name.clone() };
        painter.text(
            Pos2::new(rect.center().x, rect.top() + title_h / 2.0 + 1.0),
            Align2::CENTER_CENTER,
            name_shown,
            font,
            pal.text,
        );
        let pic = Rect::from_min_max(
            Pos2::new(rect.left() + 3.0, rect.top() + title_h),
            Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0),
        );
        let missing = !it.exists();
        let mut drew = false;
        if it.kind == Kind::Image && !missing {
            let shown = pic.width().max(pic.height()) * ui.ctx().pixels_per_point();
            if let Some(Thumb::Ready(tex, size)) = self.thumbs.get(&it.path, shown) {
                let (iw, ih) = (size[0] as f32, size[1] as f32);
                let scale = (pic.width() / iw).min(pic.height() / ih);
                let sz = egui::vec2(iw * scale, ih * scale);
                let r = Rect::from_center_size(pic.center(), sz);
                painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                drew = true;
            }
        }
        if !drew {
            let (glyph, text) = if missing {
                ("⚠", "File moved or deleted")
            } else {
                match it.kind {
                    Kind::Video => ("▶", "Video"),
                    Kind::Gif => ("🎞", "GIF"),
                    Kind::File => ("📄", "File"),
                    Kind::Image => ("…", ""),
                }
            };
            painter.rect_filled(pic, CornerRadius::same(2), pal.bg.gamma_multiply(0.9));
            crate::icons::draw(&painter, pic.center() - egui::vec2(0.0, 8.0), glyph, FontId::proportional(30.0), pal.weak);
            painter.text(pic.center() + egui::vec2(0.0, 22.0), Align2::CENTER_CENTER, text, FontId::proportional(12.0), pal.weak);
        }
        if !it.url.is_empty() {
            let badge = Rect::from_min_size(Pos2::new(pic.right() - 26.0, pic.top() + 4.0), egui::vec2(22.0, 18.0));
            painter.rect_filled(badge, CornerRadius::same(4), pal.accent);
            crate::icons::draw(&painter, badge.center(), "🔗", FontId::proportional(11.0), Color32::WHITE);
        }
        let resp = resp.on_hover_text(format!(
            "{}\n{} · {}{}{}",
            it.path,
            it.time,
            human_size(it.bytes),
            if it.url.is_empty() { String::new() } else { format!("\n{}", it.url) },
            if missing { "" } else { "\nDrag it out to copy it into a folder, a chat or anywhere else" }
        ));
        #[cfg(windows)]
        if resp.drag_started() && !missing {
            // Windows' own drag: dropped on a folder or a program, the file is copied there.
            match crate::dragout::files(self.main_hwnd, &[std::path::PathBuf::from(&it.path)]) {
                Ok(crate::dragout::Outcome::Copied) => self.toast(format!("{} copied where you dropped it", it.file_name()), false),
                Ok(crate::dragout::Outcome::Linked) => self.toast(format!("Shortcut to {} made where you dropped it", it.file_name()), false),
                Ok(crate::dragout::Outcome::OnItself | crate::dragout::Outcome::Cancelled) => {}
                Err(e) => self.toast(format!("Couldn't drag it out: {e}"), true),
            }
            // Windows' drag took the mouse button's release: start again from a clean pointer.
            ui.ctx().input_mut(|i| i.pointer = Default::default());
            return None;
        }
        if resp.clicked() {
            self.selected = Some(it.id);
        }
        if resp.double_clicked() && !missing {
            tasks::open_path(Path::new(&it.path));
        }
        let mut out = None;
        resp.context_menu(|ui| {
            self.selected = Some(it.id);
            out = self.item_menu(ui, it);
        });
        out
    }

    fn item_menu(&mut self, ui: &mut egui::Ui, it: &Item) -> Option<(u64, bool)> {
        let p = Path::new(&it.path);
        let exists = it.exists();
        if ui.add_enabled(exists, egui::Button::new("Open")).clicked() {
            tasks::open_path(p);
            ui.close();
        }
        if ui.add_enabled(exists, egui::Button::new("Show in folder")).clicked() {
            tasks::show_in_folder(p);
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(exists && it.kind == Kind::Image, egui::Button::new("Copy image")).clicked() {
            ui.close();
            match image::open(p).map_err(|e| e.to_string()).and_then(|i| tasks::copy_image(&i.to_rgba8())) {
                Ok(()) => self.toast("Copied to clipboard", false),
                Err(e) => self.toast(e, true),
            }
        }
        if ui.add_enabled(exists && it.kind == Kind::Image, egui::Button::new("Edit in image editor")).clicked() {
            ui.close();
            self.open_editor_file(p);
        }
        if ui.add_enabled(exists && it.kind == Kind::Image, egui::Button::new("Pin to screen")).clicked() {
            ui.close();
            match image::open(p) {
                Ok(img) => {
                    let ctx = ui.ctx().clone();
                    self.add_pin(&ctx, img.to_rgba8());
                }
                Err(e) => self.toast(e.to_string(), true),
            }
        }
        if ui.add_enabled(!it.url.is_empty(), egui::Button::new("Show link as QR code")).clicked() {
            ui.close();
            self.qr = Some(QrView::new(it.url.clone(), false));
        }
        if ui.add_enabled(exists && it.kind == Kind::Image, egui::Button::new("Read text (OCR)")).clicked() {
            ui.close();
            self.ocr_file(p);
        }
        if ui.button("Copy file path").clicked() {
            tasks::copy_text(&it.path);
            ui.close();
        }
        // The link is the online address when uploaded, otherwise the file's place on this PC.
        let online = !it.url.is_empty();
        if ui.add_enabled(online || exists, egui::Button::new(if online { "Copy link" } else { "Copy link (file location)" })).clicked() {
            tasks::copy_text(if online { &it.url } else { &it.path });
            ui.close();
        }
        if ui.add_enabled(online || exists, egui::Button::new(if online { "Open link" } else { "Open link (show in folder)" })).clicked() {
            if online {
                tasks::open_url(&it.url);
            } else {
                tasks::show_in_folder(p);
            }
            ui.close();
        }
        if ui.add_enabled(exists, egui::Button::new("Upload")).clicked() {
            tasks::start_upload(self.shared.clone(), it.clone());
            ui.close();
        }
        ui.separator();
        let mut out = None;
        if ui.button("Remove from history").clicked() {
            out = Some((it.id, false));
            ui.close();
        }
        if ui.add_enabled(exists, egui::Button::new("Delete file")).clicked() {
            out = Some((it.id, true));
            ui.close();
        }
        out
    }

    fn remove_item(&mut self, id: u64, delete_file: bool) {
        if let Some(pos) = self.items.iter().position(|i| i.id == id) {
            let it = self.items.remove(pos);
            if delete_file {
                let _ = std::fs::remove_file(&it.path);
            }
            self.thumbs.forget(&it.path);
            let mut all = self.items.clone();
            all.reverse();
            history::rewrite(&all);
        }
    }

    // ------------------------------------------------------------- windows

    /// Centered prompt: hotkeys are held by another program; offer to take them over.
    fn takeover_prompt(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(t) = self.takeover.clone() else {
            return;
        };
        // Dim the window behind the prompt.
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("takeover-dim"))
            .fixed_pos(screen.min)
            .order(egui::Order::Middle)
            .interactable(true)
            .show(ctx, |ui| {
                ui.painter().rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(140));
                ui.allocate_rect(screen, Sense::click());
            });
        let mut close = false;
        let mut take = false;
        let mut pick = false;
        let mut open_settings = false;
        egui::Window::new("Hotkeys taken by another program")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("\u{E765}").family(egui::FontFamily::Name(ICONS.into())).size(34.0).color(pal.accent));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("These shortcuts can't be used right now:").strong());
                    for p in &self.hotkey_problems {
                        ui.label(egui::RichText::new(p).color(pal.accent));
                    }
                    ui.add_space(6.0);
                    let mut who = Vec::new();
                    if t.snipping {
                        who.push("the Windows Snipping Tool (Print Screen key)");
                    }
                    if t.sharex {
                        who.push("ShareX, which is still running");
                    }
                    let text = if who.is_empty() {
                        "Another program is using them. Sharecrab can try to take them back, or you can pick other keys.".to_string()
                    } else {
                        format!("They're held by {}. Sharecrab can take them over for you.", who.join(" and "))
                    };
                    ui.label(egui::RichText::new(text).color(pal.weak));
                    if t.tried {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(
                                "Some keys are still taken. Windows may only free Print Screen after you sign out once, or switch this setting off:",
                            )
                            .color(Color32::from_rgb(0xE5, 0x73, 0x73)),
                        );
                        if ui
                            .link(egui::RichText::new(PRINT_SCREEN_SETTING).color(pal.accent))
                            .on_hover_text("Opens this page in Windows Settings")
                            .clicked()
                        {
                            open_settings = true;
                        }
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let w = if t.tried { 4.0 * 104.0 + 24.0 } else { 3.0 * 130.0 + 16.0 };
                        let bw = if t.tried { 104.0 } else { 130.0 };
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        if ui.add_sized([bw, 30.0], egui::Button::new(egui::RichText::new("Take them over").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                            take = true;
                        }
                        if t.tried
                            && ui
                                .add_sized([bw, 30.0], egui::Button::new("Windows settings"))
                                .on_hover_text(format!("Opens {PRINT_SCREEN_SETTING}.\nSwitch it off so Print Screen is free for Sharecrab."))
                                .clicked()
                        {
                            open_settings = true;
                        }
                        if ui.add_sized([bw, 30.0], egui::Button::new("Pick other keys")).clicked() {
                            pick = true;
                        }
                        if ui.add_sized([bw, 30.0], egui::Button::new("Not now")).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if take {
            if let Some(t) = self.takeover.as_mut() {
                t.tried = true;
            }
            self.toast("Taking the hotkeys over…", false);
            take_over_hotkeys(t.snipping, t.sharex);
        }
        if open_settings {
            tasks::open_url_any(PRINT_SCREEN_SETTING_PAGE);
        }
        if pick {
            self.go(Page::Hotkeys);
            close = true;
        }
        if close {
            self.takeover = None;
        }
    }

    fn windows(&mut self, ctx: &egui::Context, s: &mut Settings, pal: Palette) {
        self.takeover_prompt(ctx, pal);
        self.ocr_window(ctx, pal);
        self.clip_window(ctx, pal);
        self.after_window(ctx, pal);
        self.after_upload_window(ctx, pal);
        self.editor_window(ctx, s, pal);
        self.installed_window(ctx, pal);
        self.update_window(ctx, s, pal);
        self.before_upload_window(ctx, pal);
        self.qr_window(ctx, pal);
        self.text_upload_window(ctx, pal);
        self.link_upload_window(ctx, pal);
        self.show_pins(ctx, pal);
        self.import_window(ctx, s, pal);
    }

    /// The contents of one page, drawn in the main area in place of the picture grid.
    fn page_body(&mut self, ui: &mut egui::Ui, page: Page, s: &mut Settings, pal: Palette) {
        match page {
            Page::Home => {}
            Page::AppSettings => self.app_settings_body(ui, s, pal, 0),
            Page::TaskSettings => task_settings(ui, s, pal, 0),
            Page::Hotkeys => hotkey_settings(ui, s, &self.hotkey_problems, pal),
            Page::Destinations => {
                ui.label(egui::RichText::new("Where captures and files go when they're uploaded.").color(pal.weak));
                ui.checkbox(&mut s.upload_image, "Upload every capture after it's taken");
                ui.add_space(4.0);
                for svc in settings::Service::ALL {
                    ui.radio_value(&mut s.service, svc, svc.label());
                }
                ui.separator();
                match s.service {
                    settings::Service::Imgur => {
                        ui.horizontal(|ui| {
                            ui.label("Client ID");
                            ui.add(egui::TextEdit::singleline(&mut s.imgur_client_id).hint_text("paste your Imgur Client ID").desired_width(260.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Free from Imgur: sign in, register an app (\"Anonymous usage without user authorization\"), copy its Client ID.").small().color(pal.weak));
                        });
                        ui.horizontal(|ui| {
                            if ui.small_button("Imgur API guide").on_hover_text("apidocs.imgur.com: how to get a Client ID").clicked() {
                                tasks::open_url("https://apidocs.imgur.com/");
                            }
                            if ui.small_button("Register an app").on_hover_text("api.imgur.com/oauth2/addclient (sign in to Imgur first)").clicked() {
                                tasks::open_url("https://api.imgur.com/oauth2/addclient");
                            }
                        });
                    }
                    settings::Service::Litterbox => {
                        ui.horizontal(|ui| {
                            ui.label("Keep files for");
                            for t in ["1h", "12h", "24h", "72h"] {
                                ui.selectable_value(&mut s.litterbox_time, t.to_string(), t);
                            }
                        });
                    }
                    settings::Service::Catbox => {
                        ui.label(egui::RichText::new("Files stay online; anyone with the link can see them.").small().color(pal.weak));
                    }
                    settings::Service::Uguu => {
                        ui.label(egui::RichText::new("Files are deleted after about 3 hours.").small().color(pal.weak));
                    }
                    settings::Service::Vgyme => {
                        ui.label(egui::RichText::new("For pictures only.").small().color(pal.weak));
                    }
                    settings::Service::Custom => {
                        if ui.button("Custom uploader settings…").clicked() {
                            self.go(Page::CustomUploader);
                        }
                    }
                    svc => self.cloud_settings(ui, s, svc, pal),
                }
                ui.separator();
                self.test_button(ui, s, pal);
            }
            Page::CustomUploader => {
                if crate::icons::button(ui, "📂 Import a ShareX uploader file (.sxcu)…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Custom uploader", &["sxcu", "json"]).pick_file() {
                        match std::fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|t| crate::upload::import_sxcu(&t)) {
                            Ok(u) => {
                                self.toast(format!("Imported \"{}\"", u.name), false);
                                s.custom_uploaders.retain(|x| x.name != u.name);
                                s.custom_uploaders.push(u.clone());
                                s.uploader = u;
                                s.service = settings::Service::Custom;
                            }
                            Err(e) => self.toast(format!("Couldn't import: {e}"), true),
                        }
                    }
                }
                if s.custom_uploaders.len() > 1 {
                    ui.horizontal(|ui| {
                        ui.label("Saved uploaders");
                        let mut pick: Option<settings::Uploader> = None;
                        egui::ComboBox::from_id_salt("custom-list").width(260.0).selected_text(s.uploader.name.clone()).show_ui(ui, |ui| {
                            for u in &s.custom_uploaders {
                                if ui.selectable_label(u.name == s.uploader.name && u.request_url == s.uploader.request_url, &u.name).clicked() {
                                    pick = Some(u.clone());
                                }
                            }
                        });
                        if let Some(u) = pick {
                            s.uploader = u;
                        }
                    });
                }
                ui.add_space(4.0);
                uploader_settings(ui, s, pal);
                ui.separator();
                if s.service != settings::Service::Custom && !s.uploader.request_url.is_empty() {
                    if ui.button("Use this uploader for uploads").clicked() {
                        s.service = settings::Service::Custom;
                    }
                }
                self.test_button(ui, s, pal);
            }
            Page::History => self.history_window(ui, pal),
            Page::Stats => {
                let items = std::mem::take(&mut self.items);
                let before = self.place();
                self.stats_page.show(ui, &pal, &items, s);
                // A filter is a step of its own to go back from (two clicks on the calendar are one).
                if !self.stats_page.filter.same(&before.1) && !before.1.half_done() {
                    self.nav.leave(before);
                }
                self.items = items;
            }
            // The comparison is in the test build only.
            Page::Compare if cfg!(debug_assertions) => self.compare_page(ui, pal),
            Page::Compare => {}
            Page::Tools => self.tool_page.show(ui, s),
            Page::Editor => {
                if self.shot.is_some() || self.editor.is_none() {
                    self.editor_page(ui, s, pal);
                } else {
                    ui.label(egui::RichText::new("The image editor is open in its own window.").color(pal.weak));
                    if ui.button("Show the editor").clicked() {
                        self.editor_focus = true;
                    }
                }
            }
            Page::About => self.about_page(ui, s, pal),
        }
    }

    /// About, as RustyFiles has it: the program and its version, updates, and GitHub.
    fn about_page(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("\u{E722}").family(egui::FontFamily::Name(ICONS.into())).size(34.0).color(pal.accent));
                ui.label(egui::RichText::new(crate::APP_NAME).size(28.0).strong());
            });
            ui.add_space(10.0);
            let version = format!(
                "Version: {}{}{}",
                crate::updates::shown_version(),
                option_env!("SHARECRAB_COMMIT").filter(|c| !c.is_empty()).map(|c| format!(" \u{B7} {c}")).unwrap_or_default(),
                option_env!("SHARECRAB_BUILT").filter(|c| !c.is_empty()).map(|c| format!(" \u{B7} {c}")).unwrap_or_default(),
            );
            let size = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
            if about_card(ui, pal, "\u{E8B7}", crate::APP_NAME, &format!("{version} \u{B7} {}", human_size(size)), |ui| ui.button("Copy").clicked()) {
                tasks::copy_text(&format!("{} {version}", crate::APP_NAME));
                self.toast("Version copied.", false);
            }
            // Updates.
            let downloading = crate::updates::progress();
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
            } else if let Some(r) = self.update.as_ref().filter(|r| r.setup.is_some()) {
                format!("Version {} is available.", r.version)
            } else {
                self.update_note.clone().unwrap_or_else(|| "Checked on GitHub every hour.".to_string())
            };
            let ready = self.update_ready.is_some();
            let available = self.update.as_ref().filter(|r| r.setup.is_some()).cloned();
            let busy = self.update_checking || self.update_downloading || downloading.is_some();
            // The card fills from the left as the download goes, gliding to each new amount.
            let fill = downloading.as_ref().map(|(_, f)| f.unwrap_or(0.0));
            if downloading.is_some() {
                ui.ctx().request_repaint_after(Duration::from_millis(30));
            }
            let shown = ui.ctx().animate_value_with_time(ui.scope_id().with("update-progress"), fill.unwrap_or(0.0), 0.4);
            let clicked = about_card_filled(ui, pal, if downloading.is_some() { "\u{E896}" } else { "\u{E895}" }, "Updates", &status, fill.map(|_| shown), |ui| {
                if ready || available.is_some() {
                    // Filled blue, like the other main buttons.
                    let label = if ready { "Install now" } else { "Download and install" };
                    let b = egui::Button::new(egui::RichText::new(label).strong().color(Color32::WHITE)).fill(ui.visuals().selection.bg_fill);
                    ui.add_enabled(!busy, b).clicked()
                } else {
                    ui.add_enabled(!busy, egui::Button::new("Check for updates")).clicked()
                }
            });
            if clicked && (ready || available.is_some()) {
                self.install_update(&ui.ctx().clone(), s);
            } else if clicked {
                self.update_checking = true;
                let shared = self.shared.clone();
                std::thread::spawn(move || crate::updates::look(&shared, false));
            }
            let mut auto = s.auto_download_update;
            about_card(ui, pal, "\u{E896}", "Download updates automatically", "Checked every hour and downloaded in the background, ready to install.", |ui| {
                switch(ui, pal, &mut auto);
            });
            s.auto_download_update = auto;
            let mut beta = s.check_prerelease;
            about_card(ui, pal, "\u{E945}", "Take test versions too", "Versions tried out before a release: new things arrive early, and so may bugs. With this off, only releases are downloaded.", |ui| {
                switch(ui, pal, &mut beta);
            });
            s.check_prerelease = beta;
            let mut itself = s.auto_install_update;
            about_card(ui, pal, "\u{E895}", "Update silently in the background", UPDATE_ITSELF_TEXT, |ui| {
                switch(ui, pal, &mut itself);
            });
            s.auto_install_update = itself;
            ui.add_space(14.0);
            ui.label(egui::RichText::new("GitHub").size(16.0).strong());
            ui.add_space(4.0);
            let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
            for (icon, title, sub, url) in [
                ("\u{E734}", "Star it on GitHub", "If Sharecrab is useful to you, it helps others find it.".to_string(), repo.to_string()),
                ("\u{EBE8}", "Report a problem or ask for something", "Tell what happened or what you'd like; it's read and answered there.".to_string(), format!("{repo}/issues")),
                ("\u{E8F1}", "Releases and what's new", "Every version with its download and notes.".to_string(), format!("{repo}/releases")),
                ("\u{E7C3}", "Code and licence", format!("Free software under the GNU GPL, version 3 or later ({}). Built with 206 open-source parts under MIT, Apache-2.0, BSD, Zlib and similar licences.", env!("CARGO_PKG_LICENSE")), repo.to_string()),
            ] {
                if about_link_card(ui, pal, icon, title, &sub) {
                    tasks::open_url(&url);
                }
            }
            ui.add_space(14.0);
            ui.label(egui::RichText::new(format!("Data folder: {}", settings::data_dir().display())).small().color(pal.weak));
            ui.add_space(10.0);
        });
    }

    /// Measure ShareX and Sharecrab side by side on this PC and show who does better where.
    fn compare_page(&mut self, ui: &mut egui::Ui, pal: Palette) {
        use crate::compare::{Better, Has, AREAS};
        let state = self.compare.clone();
        let running = state.as_ref().and_then(|s| s.lock().ok().map(|s| s.running)).unwrap_or(false);
        ui.label(
            egui::RichText::new(
                "Measures both programs on this PC: storage, speed, memory and processor use, picture quality and features. \
                 It works in the background, so you can keep using the PC: a fixed test picture is saved and recorded by both programs' \
                 encoders without being shown, and a few seconds of your screen are recorded quietly. It takes about half a minute. \
                 Everything it makes is kept in one folder and replaced by the next run.",
            )
            .color(pal.weak),
        );
        ui.add_space(4.0);
        let sharex_running = !crate::compare::sharex_running().is_empty();
        ui.add_enabled(
            !sharex_running && !running,
            egui::Checkbox::new(&mut self.compare_start_sharex, "Also start ShareX once to time its start (it's closed again afterwards)"),
        )
        .on_disabled_hover_text("ShareX is running already: its memory and processor use are read from it as it is.");
        ui.add_enabled(
            !running,
            egui::Checkbox::new(&mut self.compare_on_screen, "Also screenshot the test picture on screen with both programs (fills the screen for a few seconds; any key or click stops it)"),
        );
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new(egui::RichText::new("Run the comparison").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                let st = Arc::new(std::sync::Mutex::new(CompareRun { running: true, ..Default::default() }));
                self.compare = Some(st.clone());
                let start = self.compare_start_sharex && !sharex_running;
                let on_screen = self.compare_on_screen;
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let say = |t: &str| {
                        if let Ok(mut s) = st.lock() {
                            s.progress = t.to_string();
                        }
                        ctx.request_repaint();
                    };
                    let report = crate::compare::run(start, on_screen, &say);
                    if let Ok(mut s) = st.lock() {
                        s.report = Some(report);
                        s.running = false;
                    }
                    ctx.request_repaint();
                });
            }
            let report = state.as_ref().and_then(|s| s.lock().ok().and_then(|s| s.report.clone()));
            if let Some(r) = &report {
                if ui.button("Show the report…").on_hover_text("The report sits in one folder with the chart picture, screenshot, recordings and GIFs").clicked() {
                    // Kept with the pictures and videos it shows (they're replaced by the next run).
                    let dir = r.folder.clone().unwrap_or_else(|| settings::data_dir().join("ShareX comparison"));
                    let _ = std::fs::create_dir_all(&dir);
                    let p = dir.join("report.md");
                    match std::fs::write(&p, r.markdown()) {
                        Ok(()) => tasks::show_in_folder(&p),
                        Err(e) => self.toast(format!("Couldn't save the report: {e}"), true),
                    }
                }
            }
            if running {
                // No spinner: its animation would count as Sharecrab's processor use.
                let p = state.as_ref().and_then(|s| s.lock().ok().map(|s| s.progress.clone())).unwrap_or_default();
                ui.label(egui::RichText::new(p).color(pal.weak));
            }
        });
        let Some(report) = state.as_ref().and_then(|s| s.lock().ok().and_then(|s| s.report.clone())) else {
            return;
        };
        ui.add_space(6.0);
        let (c, x, e, u) = report.tally();
        ui.label(
            egui::RichText::new(format!("Sharecrab better: {c}   ·   ShareX better: {x}   ·   even: {e}   ·   one side only: {u}"))
                .strong()
                .size(15.0),
        );
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Measured {}", report.when)).small().color(pal.weak));
            // Everything (tables, charts as text bars, what isn't verified) as text to paste anywhere.
            if crate::icons::small_button(ui, "📋 Copy all")
                .on_hover_text("Copies the whole comparison: as text where you paste text, and with the chart picture, screenshot, recordings and GIFs where you paste files (a folder, a chat, an e-mail)")
                .clicked()
            {
                let mut files: Vec<PathBuf> = report.folder.iter().map(|d| d.join("report.md")).collect();
                files.extend(report.media.iter().map(|(_, p)| p.clone()));
                match tasks::copy_text_and_files(&report.markdown(), &files) {
                    Ok(()) => self.toast("Comparison copied, pictures and videos included.", false),
                    Err(e) => self.toast(format!("Couldn't copy: {e}"), true),
                }
            }
        });
        let green = Color32::from_rgb(0x66, 0xBB, 0x6A);
        let red = Color32::from_rgb(0xE5, 0x73, 0x73);
        egui::ScrollArea::vertical().id_salt("compare").auto_shrink([false, false]).show(ui, |ui| {
            if !report.charts.is_empty() {
                ui.add_space(8.0);
                ui.heading("Charts");
                ui.label(egui::RichText::new("Each pair measured on this PC. The better bar is green.").small().color(pal.weak));
                let width = (ui.available_width() - 20.0).clamp(300.0, 720.0);
                for c in &report.charts {
                    ui.add_space(4.0);
                    ui.allocate_ui_with_layout(egui::vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(width);
                        compare_chart(ui, c, pal, green);
                    });
                    ui.add_space(4.0);
                }
            }
            if !report.formats.is_empty() {
                ui.add_space(8.0);
                ui.heading("The test picture in each format");
                ui.label(egui::RichText::new("Saved by Sharecrab's own code; JPEG 90 is what ShareX switches to for big screenshots. Compression: how many times smaller than the raw picture.").small().color(pal.weak));
                egui::Grid::new("cmp-formats").num_columns(7).striped(true).spacing([14.0, 6.0]).show(ui, |ui| {
                    for h in ["Format", "File", "Compression", "Save time", "Exact pixels", "Closeness", "Colour error (ΔE)"] {
                        ui.label(egui::RichText::new(h).strong());
                    }
                    ui.end_row();
                    for f in &report.formats {
                        ui.label(&f.name);
                        ui.label(human_size(f.bytes));
                        ui.label(format!("{:.1} : 1", f.ratio));
                        ui.label(format!("{:.0} ms", f.ms));
                        let col = if f.exact >= 1.0 { green } else { red };
                        ui.label(egui::RichText::new(format!("{:.2} %", f.exact * 100.0)).color(col));
                        ui.label(crate::compare::psnr_text(f.psnr));
                        ui.label(format!("{:.2}", f.de));
                        ui.end_row();
                    }
                });
            }
            if !report.media.is_empty() {
                ui.add_space(8.0);
                ui.heading("Pictures and videos from the test");
                for (what, p) in &report.media {
                    ui.horizontal(|ui| {
                        let size = std::fs::metadata(p).map(|m| human_size(m.len())).unwrap_or_else(|_| "gone".into());
                        ui.label(what.as_str());
                        ui.label(egui::RichText::new(size).color(pal.weak));
                        if ui.small_button("Open").clicked() {
                            tasks::open_path(p);
                        }
                    });
                }
                if let Some(d) = &report.folder {
                    if ui.small_button("Open the folder").clicked() {
                        tasks::open_path(d);
                    }
                }
            }
            for area in AREAS {
                let rows: Vec<_> = report.rows.iter().filter(|r| r.area == area).collect();
                if rows.is_empty() {
                    continue;
                }
                ui.add_space(8.0);
                ui.heading(area);
                egui::Grid::new(("cmp", area)).num_columns(4).striped(true).min_col_width(110.0).spacing([14.0, 6.0]).show(ui, |ui| {
                    ui.label(egui::RichText::new("What").strong());
                    ui.label(egui::RichText::new("ShareX").strong());
                    ui.label(egui::RichText::new("Sharecrab").strong());
                    ui.label(egui::RichText::new("Better").strong());
                    ui.end_row();
                    for r in rows {
                        ui.label(&r.aspect).on_hover_text(&r.how);
                        ui.add(egui::Label::new(&r.sharex).wrap());
                        ui.add(egui::Label::new(&r.sharecrab).wrap());
                        let col = match r.better {
                            Better::Sharecrab => green,
                            Better::ShareX => red,
                            _ => pal.weak,
                        };
                        ui.label(egui::RichText::new(r.better.label()).color(col).strong());
                        ui.end_row();
                    }
                });
            }
            ui.add_space(8.0);
            let n = |h: Has| report.features.iter().filter(|f| f.1 == h).count();
            egui::CollapsingHeader::new(format!(
                "All {} ShareX actions: {} in Sharecrab, {} partly, {} missing",
                report.features.len(),
                n(Has::Hotkey) + n(Has::InApp),
                n(Has::Partly),
                n(Has::Missing)
            ))
            .id_salt("cmp-features")
            .show(ui, |ui| {
                egui::Grid::new("cmp-feature-grid").num_columns(3).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                    for (name, has, note) in &report.features {
                        ui.label(*name);
                        let col = match has {
                            Has::Hotkey | Has::InApp => green,
                            Has::Partly => pal.weak,
                            Has::Missing => red,
                        };
                        ui.label(egui::RichText::new(has.label()).color(col));
                        ui.label(egui::RichText::new(*note).color(pal.weak));
                        ui.end_row();
                    }
                });
            });
            for n in &report.notes {
                ui.label(egui::RichText::new(n).small().color(pal.weak));
            }
            ui.add_space(6.0);
            ui.heading("Where Sharecrab stands on everything else");
            ui.label(egui::RichText::new("Points the tables above can't settle by measuring both programs: better, on par, worse, or honestly unknown.").small().color(pal.weak));
            for (what, v, why) in crate::compare::STANDING {
                ui.horizontal_wrapped(|ui| {
                    let col = match *v {
                        "better" => green,
                        "worse" => red,
                        _ => pal.weak,
                    };
                    ui.label(egui::RichText::new(*v).color(col).strong());
                    ui.label(egui::RichText::new(*what).strong());
                    ui.label(egui::RichText::new(*why).color(pal.weak));
                });
            }
            ui.add_space(6.0);
            egui::CollapsingHeader::new(format!("Not verified yet ({})", crate::compare::UNVERIFIED.len()))
                .id_salt("cmp-unverified")
                .default_open(true)
                .show(ui, |ui| {
                    for (what, why) in crate::compare::UNVERIFIED {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(*what).strong());
                            ui.label(egui::RichText::new(*why).color(pal.weak));
                        });
                    }
                });
        });
    }


}

/// One chart: its title, then a bar for ShareX and one for Sharecrab, scaled to the larger.
fn compare_chart(ui: &mut egui::Ui, c: &crate::compare::Chart, pal: Palette, green: Color32) {
    use crate::compare::Better;
    let better = c.better();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&c.title).strong());
        let hint = if c.lower_better { "smaller is better" } else { "bigger is better" };
        ui.label(egui::RichText::new(format!("{} · {hint}", c.area)).small().color(pal.weak));
    });
    let max = c.sharex.max(c.sharecrab).max(1e-9);
    let label_w = 72.0;
    let value_w = 90.0;
    let bar_space = (ui.available_width() - label_w - value_w - 12.0).max(40.0);
    for (name, v, side) in [("ShareX", c.sharex, Better::ShareX), ("Sharecrab", c.sharecrab, Better::Sharecrab)] {
        ui.horizontal(|ui| {
            ui.add_sized([label_w, 18.0], egui::Label::new(egui::RichText::new(name).color(pal.weak)));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_space, 16.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(3), pal.weak.gamma_multiply(0.12));
            let w = ((v / max) as f32 * rect.width()).max(if v > 0.0 { 3.0 } else { 0.0 });
            let fill = if better == side { green } else { pal.weak.gamma_multiply(0.7) };
            ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height())), CornerRadius::same(3), fill);
            let text = egui::RichText::new(c.value(v));
            ui.label(if better == side { text.color(green).strong() } else { text });
        });
    }
}

impl App {
    fn app_settings_body(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette, part: usize) {
        // As the About page: one card per setting. Settings shows one part at a time.
        if part == 0 {
        settings_switch(ui, pal, "\u{E921}", "Keep running in the tray when closed", "Closing the window leaves Sharecrab by the clock, where its hotkeys keep working.", &mut s.close_to_tray);
        #[cfg(windows)]
        {
            // Read every time: Task Manager's Startup apps switch changes the same setting.
            let mut v = crate::autostart::is_enabled();
            if settings_switch(ui, pal, "\u{E7E8}", "Start with Windows", "It's also in Task Manager › Startup apps, where it can be switched too.", &mut v) {
                crate::autostart::set_enabled(v);
            }
            settings_switch(ui, pal, "\u{E921}", "Start in the tray", "When it starts with Windows: quietly by the clock. Off: the window opens, in the middle of the screen.", &mut s.start_in_tray);
            self.autostart = Some(v);
            // Also read live: it's the same switch as in Windows Settings.
            let mut free = crate::autostart::print_screen_is_free();
            let sub = format!("Instead of Windows' Snipping Tool: the same switch as {PRINT_SCREEN_SETTING} in Windows Settings.");
            if settings_switch(ui, pal, "\u{E765}", "Print Screen opens Sharecrab", &sub, &mut free) {
                crate::autostart::set_print_screen_free(free);
                crate::native::reload_hotkeys();
            }
        }
        settings_switch(
            ui,
            pal,
            "\u{E91B}",
            "Picture in the corner after a screenshot",
            "Shown a few seconds, longer while the pointer is on it. Click it to edit, right-click to close. It never takes the focus, so a fullscreen game stays fullscreen.",
            &mut s.toast_preview,
        );
        settings_switch(ui, pal, "\u{EA8F}", "Notification after each capture", "A Windows notification; click it to open the file. Not for screenshots while the picture in the corner is on.", &mut s.show_notification);

        }
        if part == 1 {
        about_card(ui, pal, "\u{E790}", "Theme", "Dark or light.", |ui| {
            if crate::icons::selectable(ui, !s.dark_theme, "☀ Light").clicked() {
                s.dark_theme = false;
            }
            if crate::icons::selectable(ui, s.dark_theme, "🌙 Dark").clicked() {
                s.dark_theme = true;
            }
        });

        }
        if part == 2 {
        let shown = s.screenshots_root().display().to_string();
        about_card(ui, pal, "\u{E8B7}", "Screenshots folder", &shown, |ui| {
            if !s.screenshots_folder.is_empty() && ui.button("Default").on_hover_text("Use Sharecrab's own folder again").clicked() {
                s.screenshots_folder.clear();
            }
            if ui.button("Browse…").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    s.screenshots_folder = d.display().to_string();
                }
            }
        });
        let example = format!("A folder per month or day inside it; now: {}", crate::naming::expand_folder(&s.subfolder_pattern));
        about_card(ui, pal, "\u{E8F4}", "Subfolders", &example, |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.subfolder_pattern).desired_width(110.0));
        });

        }
        if part == 3 {
        settings_switch(ui, pal, "\u{E896}", "Download updates automatically", "Checked every hour and downloaded in the background, ready to install.", &mut s.auto_download_update);
        settings_switch(ui, pal, "\u{E895}", "Update silently in the background", UPDATE_ITSELF_TEXT, &mut s.auto_install_update);
        settings_switch(ui, pal, "\u{E945}", "Take test versions too", "Versions tried out before a release: new things arrive early, and so may bugs.", &mut s.check_prerelease);

        }
        if part == 4 {
        #[cfg(windows)]
        let open = crate::screens::toolbar_open();
        #[cfg(not(windows))]
        let open = false;
        let toggle = about_card(ui, pal, "\u{E90F}", "Actions toolbar", "A small bar of buttons that stays on top; drag it by its dots, right-click closes it.", |ui| {
            ui.button(if open { "Hide it" } else { "Show it" }).clicked()
        });
        if toggle {
            self.run(Action::ActionsToolbar);
        }
        settings_card_below(ui, pal, "\u{E700}", "Buttons on the toolbar", "Changes show the next time the toolbar opens.", |ui| {
            egui::Grid::new("bar-actions").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                for (i, a) in Action::ALL.iter().filter(|a| !matches!(a, Action::Exit | Action::ActionsToolbar | Action::DisableHotkeys)).enumerate() {
                    let mut on = s.toolbar_actions.contains(a);
                    if ui.checkbox(&mut on, a.label()).changed() {
                        if on {
                            s.toolbar_actions.push(*a);
                        } else {
                            s.toolbar_actions.retain(|x| x != a);
                        }
                    }
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        });

        }
        if part == 5 {
        let mut log_on = !s.disable_logging;
        let log_changed = about_card(ui, pal, "\u{E7C3}", "Keep a log on this PC", "One file a month in Documents\\Sharecrab\\Logs: how Sharecrab started, its hotkeys, captures, uploads and problems. It never leaves this PC.", |ui| {
            let changed = switch(ui, pal, &mut log_on).changed();
            if ui.button("Open").on_hover_text("Open the log folder").clicked() {
                let _ = std::fs::create_dir_all(crate::applog::folder());
                tasks::open_path(&crate::applog::folder());
            }
            changed
        });
        if log_changed {
            s.disable_logging = !log_on;
            crate::applog::set_enabled(log_on);
        }
        let keep_sub = format!("Each save keeps the previous copy plus one a week, as ShareX; this keeps only the newest {} weekly ones.", s.backup_keep);
        about_card(ui, pal, "\u{E81C}", "Clean up old weekly backups", &keep_sub, |ui| {
            switch(ui, pal, &mut s.backup_cleanup);
            ui.add_enabled(s.backup_cleanup, egui::DragValue::new(&mut s.backup_keep).range(1..=100));
        });
        settings_card_below(ui, pal, "\u{E74E}", "Back up or restore", "Settings and history in one file (it can hold upload keys: don't share it).", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Export settings and history…").clicked() {
                    let t = crate::naming::now();
                    let name = format!("Sharecrab-{:04}-{:02}-{:02}-backup.zip", t.year, t.month, t.day);
                    s.save();
                    if let Some(to) = rfd::FileDialog::new()
                        .set_title("Save a Sharecrab backup")
                        .set_file_name(name)
                        .add_filter("Sharecrab backup", &["zip"])
                        .save_file()
                    {
                        match crate::backup::export(&to, true) {
                            Ok(what) => self.toast(
                                format!("Saved {what} to {} — don't share it: it can hold upload keys.", to.display()),
                                false,
                            ),
                            Err(e) => self.toast(format!("Couldn't save the backup: {e}"), true),
                        }
                    }
                }
                if ui.button("Import a backup…").clicked() {
                    if let Some(from) = rfd::FileDialog::new()
                        .set_title("Open a Sharecrab or ShareX backup")
                        .add_filter("Backups", &["zip", "sxb"])
                        .pick_file()
                    {
                        match crate::backup::read(&from) {
                            Ok(Some(r)) => {
                                if let Some(mut restored) = r.settings {
                                    // Answered questions stay answered on this PC.
                                    restored.sharex_import_asked = true;
                                    *s = restored;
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
                                self.toast(format!("Backup restored: settings and {added} history items."), false);
                            }
                            // Not a Sharecrab backup: maybe one from ShareX.
                            Ok(None) | Err(_) => self.offer_import(crate::sharex_import::read_backup(&from), false),
                        }
                    }
                }
                if ui.button("Open backup folder").clicked() {
                    let d = crate::backup::dir();
                    let _ = std::fs::create_dir_all(&d);
                    tasks::open_path(&d);
                }
            });
        });

        }
        if part == 6 {
        settings_card_below(ui, pal, "\u{E8C8}", "Bring over a ShareX setup", "Settings, folders, hotkeys, online destinations, history and saved files.", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("From this PC's ShareX…").clicked() {
                    match crate::sharex_import::find_local() {
                        Some(dir) => self.offer_import(crate::sharex_import::read_folder(&dir), false),
                        None => self.toast("ShareX isn't set up on this PC. Use a backup from another PC instead.", true),
                    }
                }
                if ui.button("From another PC: backup file (.sxb)…").clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .set_title("Pick a ShareX backup (ShareX › Application settings › Export backup)")
                        .add_filter("ShareX backup", &["sxb", "zip"])
                        .pick_file()
                    {
                        self.offer_import(crate::sharex_import::read_backup(&f), false);
                    }
                }
                if ui.button("From a copied ShareX folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().set_title("Pick the ShareX folder (it holds ApplicationConfig.json)").pick_folder() {
                        self.offer_import(crate::sharex_import::read_folder(&d), false);
                    }
                }
            });
        });
        }
    }

    /// Offer to bring over a ShareX setup found in a folder or backup file.
    fn offer_import(&mut self, found: Result<crate::sharex_import::Found, String>, automatic: bool) {
        match found {
            Ok(found) => {
                let mut choices = crate::sharex_import::Choices::default();
                // A backup from another PC points at folders that may not exist here.
                choices.use_folder = found.folder.is_some();
                // Suggested: move ShareX's screenshots folder over to Sharecrab's (a rename, with a
                // link left behind). Other places are left where they are unless changed.
                if let Some(shots) = found.folder.as_ref().map(|f| f.join("Screenshots")) {
                    if found.locations.iter().any(|l| l.path == shots) {
                        choices.transfer.push((shots, crate::sharex_import::FileAction::Move));
                    }
                }
                self.import = Some(ImportPrompt { found, choices, running: false, automatic });
            }
            Err(e) => self.toast(format!("Couldn't read that ShareX setup: {e}"), true),
        }
    }

    fn import_window(&mut self, ctx: &egui::Context, s: &mut Settings, pal: Palette) {
        if let Some((done, skipped)) = self.import_report.clone() {
            let mut open = true;
            let mut close = false;
            egui::Window::new("Your ShareX setup is here")
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .order(egui::Order::Foreground)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    ui.set_width(480.0);
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        for d in &done {
                            crate::icons::label(ui, &format!("✔ {d}"), None);
                        }
                        if !skipped.is_empty() {
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new("Not brought over:").strong());
                            for k in &skipped {
                                ui.label(egui::RichText::new(format!("• {k}")).color(pal.weak));
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        if ui.add_sized([120.0, 30.0], egui::Button::new("Done")).clicked() {
                            close = true;
                        }
                    });
                });
            if !open || close {
                self.import_report = None;
            }
        }

        let Some(p) = self.import.as_mut() else {
            return;
        };
        let mut start = false;
        let mut later = false;
        let mut never = false;
        egui::Window::new("Bring over your ShareX setup?")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                ui.set_width(470.0);
                ui.label(egui::RichText::new(format!("Found ShareX at {}", p.found.label)).color(pal.weak));
                ui.label(format!("It has: {}.", p.found.summary()));
                ui.add_space(6.0);
                let c = &mut p.choices;
                ui.add_enabled(p.found.app.is_some(), egui::Checkbox::new(&mut c.settings, "Settings: capture, image, file names, recording, text reading"));
                let shots = p.found.folder.as_ref().map(|f| f.join("Screenshots"));
                let moving_shots = shots
                    .as_ref()
                    .is_some_and(|s| c.transfer.iter().any(|t| &t.0 == s && t.1 == crate::sharex_import::FileAction::Move));
                if moving_shots {
                    // The folder becomes Sharecrab's, so new captures simply go there.
                    c.use_folder = false;
                    crate::icons::label(
                        ui,
                        &format!(
                            "✔ New captures go to Sharecrab's folder ({}), together with your moved ShareX screenshots",
                            c.own_folder.display()
                        ),
                        Some(pal.accent),
                    );
                } else {
                    ui.add_enabled(
                        p.found.app.is_some() && c.settings && p.found.folder.is_some(),
                        egui::Checkbox::new(&mut c.use_folder, "Keep saving new captures in ShareX's screenshots folder"),
                    );
                }
                ui.add_enabled(p.found.hotkeys.is_some(), egui::Checkbox::new(&mut c.hotkeys, "Hotkeys"));
                ui.add_enabled(p.found.uploaders.is_some(), egui::Checkbox::new(&mut c.destinations, "Online destinations and custom uploaders"));
                ui.add_enabled(p.found.history_db.is_some(), egui::Checkbox::new(&mut c.history, "History and saved files, with their online links"));
                ui.add_space(6.0);
                if p.found.locations.is_empty() {
                    ui.label(egui::RichText::new("No saved files were found on this PC.").color(pal.weak));
                } else {
                    use crate::sharex_import::FileAction;
                    ui.label(egui::RichText::new("Places where ShareX saved files:").strong());
                    for loc in &p.found.locations {
                        let current = c.transfer.iter().find(|t| t.0 == loc.path).map(|t| t.1).unwrap_or(FileAction::Leave);
                        let mut pick = current;
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(egui::vec2(280.0, 36.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_width(280.0);
                                ui.add(egui::Label::new(loc.path.display().to_string()).truncate())
                                    .on_hover_text(loc.path.display().to_string());
                                ui.label(
                                    egui::RichText::new(format!("{} files, {} · {}", loc.files, human_size(loc.bytes), loc.why))
                                        .small()
                                        .color(pal.weak),
                                );
                            });
                            egui::ComboBox::from_id_salt(("place", loc.path.display().to_string()))
                                .width(170.0)
                                .selected_text(pick.label())
                                .show_ui(ui, |ui| {
                                    for a in [FileAction::Leave, FileAction::Copy, FileAction::Move] {
                                        ui.selectable_value(&mut pick, a, a.label());
                                    }
                                });
                        });
                        if pick != current {
                            c.transfer.retain(|t| t.0 != loc.path);
                            if pick != FileAction::Leave {
                                c.transfer.push((loc.path.clone(), pick));
                            }
                        }
                    }
                    let copy_bytes: u64 = p
                        .found
                        .locations
                        .iter()
                        .filter(|l| c.transfer.iter().any(|t| t.0 == l.path && t.1 == FileAction::Copy))
                        .map(|l| l.bytes)
                        .sum();
                    let moving = c.transfer.iter().any(|t| t.1 == FileAction::Move);
                    let mut notes = Vec::new();
                    if c.transfer.is_empty() {
                        notes.push("Files stay where they are and still show in your history.".to_string());
                    }
                    if copy_bytes > 0 {
                        notes.push(format!("Copy: {} more disk space; ShareX keeps its own files.", human_size(copy_bytes)));
                    }
                    if moving {
                        notes.push(
                            "Move: the folder is renamed into Sharecrab (instant, no extra space). The files are no longer in two places."
                                .to_string(),
                        );
                    }
                    for n in notes {
                        ui.label(egui::RichText::new(n).small().color(pal.weak));
                    }
                    if moving {
                        ui.checkbox(
                            &mut c.leave_link,
                            "Leave a link at the old place so pinned folders, shortcuts and ShareX keep working",
                        );
                        if !c.leave_link {
                            ui.label(
                                egui::RichText::new("Without it, pins and shortcuts to the old folder break and ShareX loses these files.")
                                    .small()
                                    .color(Color32::from_rgb(0xE5, 0x73, 0x73)),
                            );
                        }
                    }
                }
                ui.add_space(8.0);
                if p.running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Bringing it over…");
                    });
                } else {
                    ui.horizontal(|ui| {
                        let n = if p.automatic { 3.0 } else { 2.0 };
                        let w = n * 140.0 + (n - 1.0) * 8.0;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        if ui.add_sized([140.0, 30.0], egui::Button::new(egui::RichText::new("Bring it over").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                            start = true;
                        }
                        if ui.add_sized([140.0, 30.0], egui::Button::new("Not now")).clicked() {
                            later = true;
                        }
                        if p.automatic && ui.add_sized([140.0, 30.0], egui::Button::new("Don't ask again")).clicked() {
                            never = true;
                        }
                    });
                }
            });
        if start {
            p.running = true;
            let found = p.found.clone();
            let choices = p.choices.clone();
            let current = s.clone();
            let history = self.items.clone();
            let shared = self.shared.clone();
            std::thread::spawn(move || {
                let out = crate::sharex_import::apply(&found, choices, &current, &history);
                shared.send(Event::ShareXImported(Box::new(out)));
            });
        }
        if later {
            self.import = None;
        }
        if never {
            s.sharex_import_asked = true;
            self.import = None;
        }
    }

    // ------------------------------------------------------------- editor

    fn open_editor_file(&mut self, p: &Path) {
        match image::open(p) {
            Ok(img) => {
                self.open_editor(crate::editor::Editor::new(img.to_rgba8(), Some(p.to_path_buf()), None));
            }
            Err(e) => self.toast(format!("Couldn't open the picture: {e}"), true),
        }
    }

    fn editor_page(&mut self, ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
        if let Some(ed) = self.editor.as_mut() {
            ed.bg_model = (!s.bg_model.trim().is_empty()).then(|| (PathBuf::from(s.bg_model.trim()), s.bg_gpu));
            ed.guides = s.editor_guides;
            let load = |v: &[[u8; 4]]| v.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect::<Vec<_>>();
            ed.recent_colors = load(&s.editor_recent_colors);
            ed.favorite_colors = load(&s.editor_favorite_colors);
        }
        let Some(mut ed) = self.editor.take() else {
            ui.label(egui::RichText::new("No picture is open. Right-click a picture and choose \"Edit\", or use Tools › Open in image editor.").color(pal.weak));
            if ui.button("Open a picture…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file() {
                    self.open_editor_file(&f);
                }
            }
            return;
        };
        ui.label(egui::RichText::new(ed.title()).color(pal.weak));
        ed.keys_off = self.leaving.is_some();
        let out = ed.ui(ui, pal.accent, pal.weak);
        s.editor_guides = ed.guides;
        s.editor_recent_colors = ed.recent_colors.iter().map(|c| c.to_srgba_unmultiplied()).collect();
        s.editor_favorite_colors = ed.favorite_colors.iter().map(|c| c.to_srgba_unmultiplied()).collect();
        let keep = match out {
            None => true,
            // Closing with edits that aren't saved: asked first.
            Some(crate::editor::Outcome::Close) if ed.unsaved() => {
                self.ask_leave(Leave::Close);
                true
            }
            Some(o) => {
                let ctx = ui.ctx().clone();
                self.editor_outcome(&mut ed, o, s, &ctx)
            }
        };
        // Closed (saved, or Close without changes): its window goes.
        if keep {
            self.editor = Some(ed);
        }
    }

    /// Do what was chosen in the editor. Returns whether the editor stays open.
    fn editor_outcome(&mut self, ed: &mut crate::editor::Editor, out: crate::editor::Outcome, s: &Settings, ctx: &egui::Context) -> bool {
        use crate::editor::Outcome;
        match out {
            Outcome::Done(img) => {
                if let Some(p) = ed.pending.clone() {
                    // A new capture: now run the rest of the after-capture steps with the drawing in it.
                    self.finish_capture(p, img, ed.unsaved());
                    false
                } else if let Some(path) = ed.source.clone() {
                    match save_picture(&img, &path) {
                        Ok(bytes) => {
                            self.thumbs.forget(&path.to_string_lossy());
                            if let Some(it) = self.items.iter_mut().find(|i| Path::new(&i.path) == path) {
                                it.bytes = bytes;
                                it.width = img.width();
                                it.height = img.height();
                            }
                            // The edited picture is the one on the clipboard now.
                            let copied = tasks::copy_image(&img).is_ok();
                            self.toast(format!("Saved {}{}", path.display(), if copied { " and copied" } else { "" }), false);
                            false
                        }
                        Err(e) => {
                            self.toast(format!("Couldn't save: {e}"), true);
                            true
                        }
                    }
                } else {
                    // A picture from no file: saved as a new one.
                    match self.save_new_picture(&img, s, "Edited") {
                        Ok(item) => {
                            let copied = tasks::copy_image(&img).is_ok();
                            self.toast(format!("Saved as {}{}", item.file_name(), if copied { " and copied" } else { "" }), false);
                            false
                        }
                        Err(e) => {
                            self.toast(e, true);
                            true
                        }
                    }
                }
            }
            Outcome::SaveCopy(img) => {
                match self.save_new_picture(&img, s, "Edited") {
                    Ok(item) => {
                        ed.mark_saved();
                        let copied = tasks::copy_image(&img).is_ok();
                        self.toast(format!("Saved as {}{}", item.file_name(), if copied { " and copied" } else { "" }), false);
                    }
                    Err(e) => self.toast(e, true),
                }
                true
            }
            Outcome::Copy(img) => {
                match tasks::copy_image(&img) {
                    Ok(()) => self.toast("Copied to clipboard", false),
                    Err(e) => self.toast(e, true),
                }
                true
            }
            Outcome::Upload(img) => {
                match self.save_new_picture(&img, s, "Edited") {
                    Ok(item) => {
                        ed.mark_saved();
                        tasks::start_upload(self.shared.clone(), item);
                    }
                    Err(e) => self.toast(e, true),
                }
                true
            }
            Outcome::Pin(img) => {
                self.add_pin(ctx, img);
                true
            }
            Outcome::Close => false,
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
        std::thread::spawn(move || tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, steps));
    }

    /// The image editor in its own window ("Sharecrab editor"), beside the main one under the same
    /// taskbar icon; it opens even while the main window sits in the tray. Closing it with changes
    /// that aren't saved asks first.
    fn editor_window(&mut self, ctx: &egui::Context, s: &mut Settings, pal: Palette) {
        // Pictures of the app (previews) show the editor inside the main window.
        if self.shot.is_some() {
            self.leaving_window(ctx, s, pal);
            return;
        }
        if self.editor.is_none() {
            self.leaving = None;
            self.editor_hwnd = 0;
            return;
        }
        let title = format!("{} editor", crate::APP_NAME);
        let (w, h) = (1180.0, 800.0);
        // In front of everything, as when Windows opens something; only a game that has the
        // screen to itself (exclusive fullscreen, which switching away would knock out) keeps it.
        #[cfg(windows)]
        let game = crate::gamecap::exclusive_fullscreen();
        #[cfg(not(windows))]
        let game = false;
        let mut vb = egui::ViewportBuilder::default().with_title(title.clone()).with_inner_size([w, h]).with_min_inner_size([640.0, 420.0]).with_icon(app_icon()).with_taskbar(true);
        if self.editor_hwnd == 0 {
            // Opens in the middle of the screen the pointer is on.
            #[cfg(windows)]
            {
                let m = crate::capture::cursor_monitor();
                let scale = crate::capture::monitor_list().into_iter().find(|(r, _)| r.contains(m.x + 1, m.y + 1)).map(|(_, d)| d as f32 / 96.0).unwrap_or(1.0);
                vb = vb.with_position([(m.x as f32 + m.w as f32 / 2.0) / scale - w / 2.0, (m.y as f32 + m.h as f32 / 2.0) / scale - h / 2.0]);
            }
            vb = vb.with_active(!game);
        }
        let id = egui::ViewportId::from_hash_of("image-editor");
        let dark = s.dark_theme;
        if !window_made(ctx, id, vb.clone()) {
            return;
        }
        ctx.show_viewport_immediate(id, vb, |ui, _class| {
            let vctx = ui.ctx().clone();
            if vctx.input(|i| i.viewport().close_requested()) {
                if self.editor.as_ref().is_some_and(|e| e.unsaved()) {
                    vctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    if self.leaving.is_none() {
                        self.ask_leave(Leave::Close);
                    }
                } else {
                    self.editor = None;
                    self.leaving = None;
                }
            }
            // The window, once made: in the app's colours and straight in front of every other
            // window (unless a fullscreen game is in front).
            #[cfg(windows)]
            if self.editor_hwnd == 0 {
                if let Some(hwnd) = own_window_by_title(&title) {
                    style_title_bar(hwnd, dark);
                    if !game {
                        raise_window(hwnd);
                    }
                    self.editor_hwnd = hwnd;
                    self.editor_focus = false;
                }
            }
            #[cfg(not(windows))]
            let _ = dark;
            // Asked to show it again (already open): straight to the front.
            if std::mem::take(&mut self.editor_focus) && !game {
                vctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                vctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                vctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                #[cfg(windows)]
                if self.editor_hwnd != 0 {
                    raise_window(self.editor_hwnd);
                }
            }
            if self.editor.is_some() {
                egui::CentralPanel::default()
                    .frame(Frame::NONE.fill(pal.panel).inner_margin(Margin { left: 10, right: 8, top: 8, bottom: 6 }))
                    .show(ui, |ui| self.editor_page(ui, s, pal));
                self.leaving_window(&vctx, s, pal);
            }
        });
    }

    /// The editor has edits that aren't saved and is being left: two buttons, Discard and Save.
    /// Enter or Ctrl+S saves, D discards; Esc or a click beside it stays in the editor.
    fn leaving_window(&mut self, ctx: &egui::Context, s: &mut Settings, pal: Palette) {
        let Some(leave) = self.leaving.as_ref() else { return };
        let Some(ed) = self.editor.as_ref() else {
            self.leaving = None;
            return;
        };
        let opening = matches!(leave, Leave::Open(_));
        let edited = ed.unsaved();
        let (title, mut text, no, yes) = match (ed.pending.is_some(), edited) {
            (true, true) => (
                "Keep your edits on this capture?",
                "Discarding the edits still finishes the capture, as it was taken.".to_string(),
                "Discard edits",
                "Save with edits",
            ),
            (true, false) => ("Finish this capture?", "The capture in the editor isn't finished yet.".to_string(), "Discard capture", "Save capture"),
            (false, _) => ("Save your changes?", format!("{} has changes that aren't saved yet.", ed.title()), "Discard changes", "Save changes"),
        };
        if opening {
            text.push_str(" Another picture opens after.");
        }
        let buttons = [(no, false), (yes, true)];
        let (picked, close) = ask_modal(ctx, "leave-editor", pal, 440.0, |ui| {
            ask_head(ui, pal, "\u{E74E}", title, &text);
            ui.add_space(14.0);
            ask_buttons(ui, &buttons)
        });
        let seen = std::mem::replace(&mut self.leaving_seen, true);
        let (key_yes, key_no) = ctx.input(|i| (i.key_pressed(egui::Key::Enter) || (i.modifiers.command && i.key_pressed(egui::Key::S)), !i.modifiers.command && i.key_pressed(egui::Key::D)));
        // 0 discard, 1 save, 2 stay.
        let answer = match picked {
            Some(0) => Some(0),
            Some(_) => Some(1),
            None if !seen => None,
            None if key_yes => Some(1),
            None if key_no => Some(0),
            None if close && !opening => Some(2),
            None => None,
        };
        let Some(answer) = answer else { return };
        let Some(leave) = self.leaving.take() else { return };
        let Some(mut ed) = self.editor.take() else { return };
        match answer {
            2 => {
                self.editor = Some(ed);
                return;
            }
            1 => {
                let img = ed.finish();
                if self.editor_outcome(&mut ed, crate::editor::Outcome::Done(img), s, ctx) {
                    // Not saved (the reason is shown): stay, still asking when a picture waits.
                    self.editor = Some(ed);
                    if opening {
                        self.ask_leave(leave);
                    }
                    return;
                }
            }
            _ => {
                // Left as it was: a waiting capture goes on without the edits.
                if let (Some(p), true) = (ed.pending.clone(), edited) {
                    self.finish_capture(p, ed.original_image(), false);
                }
            }
        }
        // Closed: the window goes. Another picture: it opens in the window.
        if let Leave::Open(next) = leave {
            self.editor = Some(*next);
            self.editor_focus = true;
        }
    }

    /// Save a picture as a new capture in the screenshots folder and add it to the history.
    fn save_new_picture(&mut self, img: &image::RgbaImage, s: &Settings, source: &str) -> Result<Item, String> {
        let (bytes, ext) = tasks::encode(img, s)?;
        let info = crate::naming::NameInfo { width: img.width(), height: img.height(), ..Default::default() };
        let path = tasks::new_path(s, &info, false, ext);
        std::fs::write(&path, &bytes).map_err(|e| format!("Couldn't save: {e}"))?;
        let item = Item {
            id: history::new_id(),
            kind: Kind::Image,
            path: path.to_string_lossy().into_owned(),
            time: crate::naming::now().text(),
            unix: crate::naming::unix_time(),
            url: String::new(),
            source: source.into(),
            width: img.width(),
            height: img.height(),
            bytes: bytes.len() as u64,
        };
        history::append(&item);
        self.items.insert(0, item.clone());
        Ok(item)
    }

    // ------------------------------------------------------------- pin to screen

    fn add_pin(&mut self, ctx: &egui::Context, img: image::RgbaImage) {
        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
        let tex = ctx.load_texture(format!("pin-{}", self.next_pin), ci, crate::ui::PICTURE_TEXTURE);
        // Large pictures start smaller so they fit on screen.
        let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(egui::vec2(1920.0, 1080.0)) * ctx.pixels_per_point();
        let fit = (monitor.x * 0.6 / img.width() as f32).min(monitor.y * 0.6 / img.height() as f32).min(1.0);
        self.pins.push(Pin { id: self.next_pin, img: Arc::new(img), tex, scale: fit.max(0.1), open: true });
        self.next_pin += 1;
    }

    fn show_pins(&mut self, ctx: &egui::Context, pal: Palette) {
        if self.pins.is_empty() {
            return;
        }
        let ppp = ctx.pixels_per_point();
        let mut save_req: Option<Arc<image::RgbaImage>> = None;
        for pin in &mut self.pins {
            let size = egui::vec2(pin.img.width() as f32 * pin.scale / ppp, pin.img.height() as f32 * pin.scale / ppp);
            let id = egui::ViewportId::from_hash_of(("pin", pin.id));
            let builder = egui::ViewportBuilder::default()
                .with_title("Pinned picture")
                .with_decorations(false)
                .with_always_on_top()
                .with_resizable(false)
                .with_taskbar(false)
                .with_inner_size(size);
            let accent = pal.accent;
            ctx.show_viewport_immediate(id, builder, |ui, _class| {
                let rect = ui.max_rect();
                ui.painter().image(pin.tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, accent), StrokeKind::Inside);
                let resp = ui.interact(rect, egui::Id::unique(("pin", pin.id)), Sense::click_and_drag());
                if resp.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if resp.double_clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) || ui.input(|i| i.viewport().close_requested()) {
                    pin.open = false;
                }
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if resp.hovered() && scroll != 0.0 {
                    pin.scale = (pin.scale * if scroll > 0.0 { 1.1 } else { 1.0 / 1.1 }).clamp(0.05, 4.0);
                    let new = egui::vec2(pin.img.width() as f32 * pin.scale / ppp, pin.img.height() as f32 * pin.scale / ppp);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(new));
                }
                resp.on_hover_text("Drag to move · scroll to zoom · double-click or Esc to close").context_menu(|ui| {
                    if ui.button("Copy").clicked() {
                        let _ = tasks::copy_image(&pin.img);
                        ui.close();
                    }
                    if ui.button("Save as…").clicked() {
                        save_req = Some(pin.img.clone());
                        ui.close();
                    }
                    if ui.button("Actual size").clicked() {
                        pin.scale = 1.0;
                        let new = egui::vec2(pin.img.width() as f32 / ppp, pin.img.height() as f32 / ppp);
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(new));
                        ui.close();
                    }
                    if ui.button("Close").clicked() {
                        pin.open = false;
                        ui.close();
                    }
                });
            });
        }
        self.pins.retain(|p| p.open);
        if let Some(img) = save_req {
            if let Some(to) = rfd::FileDialog::new().add_filter("PNG picture", &["png"]).set_file_name("pinned.png").save_file() {
                match img.save(&to) {
                    Ok(()) => self.toast(format!("Saved {}", to.display()), false),
                    Err(e) => self.toast(e.to_string(), true),
                }
            }
        }
    }

    // ------------------------------------------------------------- QR codes and text upload

    fn qr_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(q) = self.qr.as_mut() else { return };
        if q.text != q.shown_for {
            q.shown_for = q.text.clone();
            q.img = if q.text.is_empty() { None } else { crate::extras::qr_image(&q.text, 8).ok() };
            q.tex = q.img.as_ref().map(|img| {
                let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                ctx.load_texture("qr", ci, egui::TextureOptions::NEAREST)
            });
        }
        let mut open = true;
        let mut msg: Option<(String, bool)> = None;
        egui::Window::new("QR code")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                if q.editable {
                    ui.add(egui::TextEdit::multiline(&mut q.text).hint_text("Type a link or any text").desired_rows(2).desired_width(f32::INFINITY));
                } else {
                    ui.label(egui::RichText::new(&q.text).color(pal.weak));
                }
                ui.vertical_centered(|ui| match &q.tex {
                    Some(t) => {
                        ui.add(egui::Image::new((t.id(), egui::vec2(260.0, 260.0))));
                    }
                    None => {
                        ui.label(egui::RichText::new("Type something to make a QR code.").color(pal.weak));
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(q.img.is_some(), egui::Button::new("Copy picture")).clicked() {
                        if let Some(img) = &q.img {
                            msg = Some(match tasks::copy_image(img) {
                                Ok(()) => ("QR code copied".into(), false),
                                Err(e) => (e, true),
                            });
                        }
                    }
                    if ui.add_enabled(q.img.is_some(), egui::Button::new("Save…")).clicked() {
                        if let (Some(img), Some(to)) = (&q.img, rfd::FileDialog::new().add_filter("PNG picture", &["png"]).set_file_name("qr-code.png").save_file()) {
                            msg = Some(match img.save(&to) {
                                Ok(()) => (format!("Saved {}", to.display()), false),
                                Err(e) => (e.to_string(), true),
                            });
                        }
                    }
                    if ui.button("Copy text").clicked() {
                        tasks::copy_text(&q.text);
                        msg = Some(("Text copied".into(), false));
                    }
                });
            });
        if let Some((m, err)) = msg {
            self.toast(m, err);
        }
        if !open {
            self.qr = None;
        }
    }

    fn text_upload_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(text) = self.text_upload.as_mut() else { return };
        let mut open = true;
        let mut send = false;
        egui::Window::new("Upload text")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(egui::RichText::new("Uploaded as a .txt file to your chosen destination.").color(pal.weak));
                ui.add(egui::TextEdit::multiline(text).desired_rows(10).desired_width(f32::INFINITY));
                if ui.add_enabled(!text.trim().is_empty(), egui::Button::new("Upload")).clicked() {
                    send = true;
                }
            });
        if send {
            let t = self.text_upload.take().unwrap_or_default();
            match crate::extras::text_file(&t) {
                Ok(p) => self.upload_path(&p),
                Err(e) => self.toast(e, true),
            }
        } else if !open {
            self.text_upload = None;
        }
    }

    fn link_upload_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(link) = self.link_upload.as_mut() else { return };
        let mut open = true;
        let mut send = false;
        egui::Window::new("Upload from a link")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(egui::RichText::new("The file the link points to is saved in your screenshots folder and uploaded to your chosen destination (up to 200 MB).").color(pal.weak));
                let r = ui.add(egui::TextEdit::singleline(link).hint_text("https://{2026}").desired_width(f32::INFINITY));
                let ok = link.trim().starts_with("http://") || link.trim().starts_with("https://");
                if ui.add_enabled(ok, egui::Button::new("Upload")).clicked() || (ok && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    send = true;
                }
            });
        if send {
            let l = self.link_upload.take().unwrap_or_default();
            tasks::upload_from_link(self.shared.clone(), l.trim().to_string());
        } else if !open {
            self.link_upload = None;
        }
    }

    fn upload_folder(&mut self, dir: PathBuf) {
        let shared = self.shared.clone();
        self.toast(format!("Packing {}…", dir.display()), false);
        std::thread::spawn(move || match crate::extras::zip_folder(&dir) {
            Ok(zip) => {
                let item = Item {
                    id: history::new_id(),
                    kind: Kind::File,
                    path: zip.to_string_lossy().into_owned(),
                    time: crate::naming::now().text(),
                    unix: crate::naming::unix_time(),
                    url: String::new(),
                    source: "Folder upload".into(),
                    width: 0,
                    height: 0,
                    bytes: std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0),
                };
                shared.send(Event::Captured(item.clone()));
                tasks::start_upload(shared, item);
            }
            Err(e) => shared.send(Event::Failed(format!("Couldn't pack the folder: {e}"))),
        });
    }

    fn ocr_file(&mut self, p: &Path) {
        match image::open(p) {
            Ok(img) => tasks::start_ocr(self.shared.clone(), img.to_rgba8()),
            Err(e) => self.toast(format!("Couldn't open the picture: {e}"), true),
        }
    }

    /// Show the main window (it may be hidden in the tray) so a result can be seen.
    fn bring_to_front(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        unsafe {
            if self.main_hwnd != 0 {
                // Closed with X before: back in the middle of the screen.
                if crate::native::take_center_next() {
                    crate::native::center_window(self.main_hwnd as _);
                }
                // In front of every window, as when Windows opens something.
                raise_window(self.main_hwnd);
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Install the new version: the downloaded one, or download it first (the About page's card
    /// fills as it comes). Sharecrab restarts with it, where its window is now.
    fn install_update(&mut self, ctx: &egui::Context, s: &mut Settings) {
        let (outer, inner, maxed) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect, i.viewport().maximized.unwrap_or(false)));
        if let (Some(o), Some(n)) = (outer, inner) {
            s.after_update_window = Some(vec![o.min.x, o.min.y, n.width(), n.height(), if maxed { 1.0 } else { 0.0 }]);
            s.save();
        }
        self.update_hidden = true;
        if let Some(v) = self.update_ready.clone() {
            #[cfg(windows)]
            if crate::updates::apply_pending(false) {
                s.update_installed = Some(v);
                s.save();
                crate::native::ask_to_exit();
            }
            return;
        }
        let Some(r) = self.update.clone().filter(|r| r.setup.is_some()) else { return };
        if crate::updates::can_self_update() {
            // Download (the About page, or the lone update window, shows it filling), then the
            // same quiet update as at a start.
            self.update_downloading = true;
            if self.update_alone {
                self.update_hidden = false;
            } else {
                self.go(Page::About);
            }
            let shared = self.shared.clone();
            std::thread::spawn(move || match crate::updates::download(&r, &crate::updates::folder()) {
                Ok(_) => {
                    #[cfg(windows)]
                    if crate::updates::apply_pending(false) {
                        let mut s = shared.settings();
                        s.update_installed = Some(r.version.clone());
                        s.save();
                        crate::native::ask_to_exit();
                        return;
                    }
                    shared.send(tasks::Event::Failed("Couldn't start the update.".into()));
                }
                Err(e) => shared.send(tasks::Event::Failed(format!("Couldn't download the update: {e}"))),
            });
        } else {
            // Not the installed copy (the builder's test copy, or one run from elsewhere): its setup opens.
            let shared = self.shared.clone();
            std::thread::spawn(move || match crate::updates::download_and_run(&r) {
                Ok(()) => shared.send(tasks::Event::Status("The new version's setup is open.".into())),
                Err(e) => shared.send(tasks::Event::Failed(format!("Couldn't download the update: {e}"))),
            });
        }
    }

    /// A newer Sharecrab: a centered window says so, with Later and Install now. Inside the app's
    /// window when it's open; on its own, in the middle of the screen, when Sharecrab is in the tray.
    fn update_window(&mut self, ctx: &egui::Context, s: &mut Settings, pal: Palette) {
        if self.update_hidden || (self.page == Page::About && !self.update_alone) {
            return;
        }
        let version = match (&self.update_ready, &self.update) {
            (Some(v), _) => v.clone(),
            (None, Some(r)) if r.setup.is_some() => r.version.clone(),
            _ => return,
        };
        let notes = self.update.as_ref().map(|r| r.notes.clone()).unwrap_or_default();
        let (mut go, mut later) = (false, false);
        if self.update_alone {
            // Keep drawing while the app's own window stays hidden.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            let (w, h) = (460.0, 270.0);
            let mut vb = egui::ViewportBuilder::default().with_title(UPDATE_TITLE).with_inner_size([w, h]).with_resizable(false).with_minimize_button(false).with_maximize_button(false);
            #[cfg(windows)]
            {
                // The middle of the screen the pointer is on.
                let m = crate::capture::cursor_monitor();
                let scale = crate::capture::monitor_list().into_iter().find(|(r, _)| r.contains(m.x + 1, m.y + 1)).map(|(_, d)| d as f32 / 96.0).unwrap_or(1.0);
                vb = vb.with_position([(m.x as f32 + m.w as f32 / 2.0) / scale - w / 2.0, (m.y as f32 + m.h as f32 / 2.0) / scale - h / 2.0]);
            }
            let downloading = self.update_downloading;
            // Pictures and checks of the app: far off screen, never in front.
            if self.shot.is_some() {
                vb = vb.with_position([-20000.0, -20000.0]).with_active(false);
                self.update_raised = true;
            }
            let id = egui::ViewportId::from_hash_of("update-alone");
            if !window_made(ctx, id, vb.clone()) {
                return;
            }
            // Once made: straight in front of every window.
            #[cfg(windows)]
            if !std::mem::replace(&mut self.update_raised, true) {
                if let Some(h) = own_window_by_title(UPDATE_TITLE) {
                    style_title_bar(h, s.dark_theme);
                    raise_window(h);
                } else {
                    self.update_raised = false;
                }
            }
            ctx.show_viewport_immediate(id, vb, |ctx, _| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    later = true;
                }
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(pal.panel).inner_margin(egui::Margin::same(18))).show(ctx, |ui| {
                    let (g, l) = update_popup_body(ui, pal, &version, &notes, downloading);
                    go |= g;
                    later |= l;
                });
                if downloading {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            });
        } else {
            // The same kind of question as the others (Esc or a click beside it: Later).
            let ((g, l), away) = ask_modal(ctx, "update-popup", pal, 440.0, |ui| update_popup_body(ui, pal, &version, &notes, false));
            go |= g;
            later |= l || away;
        }
        if go {
            self.install_update(ctx, s);
        } else if later {
            self.update_hidden = true;
            self.update_alone = false;
        }
    }

    /// Show the update window now when nothing fullscreen is in front (a game keeps its screen;
    /// the notification and the tray dot tell instead).
    fn show_update_window(&mut self, ctx: &egui::Context) {
        self.update_hidden = false;
        self.update_raised = false;
        #[cfg(windows)]
        if crate::gamecap::fullscreen_foreground().is_none() {
            // In the tray: the window on its own; open: inside the app, brought forward.
            let shown = self.main_hwnd != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.main_hwnd as _) } != 0;
            if shown {
                self.update_alone = false;
                self.bring_to_front(ctx);
            } else {
                self.update_alone = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint();
            }
        }
        #[cfg(not(windows))]
        let _ = ctx;
    }

    /// ShareX's after-upload window: the file, its link, and what to do with it.
    fn after_upload_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(view) = self.after_upload.as_mut() else { return };
        let mut open = true;
        let mut close = false;
        egui::Window::new("Uploaded")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(540.0);
                if view.tex.is_none() && view.item.kind == Kind::Image {
                    if let Ok(img) = image::open(&view.item.path) {
                        let img = if img.width().max(img.height()) > 1600 { img.resize(1600, 1600, image::imageops::FilterType::Lanczos3) } else { img }.to_rgba8();
                        view.tex = Some(ctx.load_texture("after-upload", egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()), crate::ui::PICTURE_TEXTURE));
                    }
                }
                if let Some(tex) = &view.tex {
                    let [w, h] = tex.size().map(|v| v as f32);
                    let k = (540.0 / w).min(260.0 / h).min(1.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Image::new((tex.id(), egui::vec2(w * k, h * k))));
                    });
                }
                ui.label(egui::RichText::new(view.item.file_name()).small().color(pal.weak));
                let mut link = view.url.clone();
                ui.add(egui::TextEdit::singleline(&mut link).desired_width(f32::INFINITY));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Copy link").clicked() {
                        tasks::copy_text(&view.url);
                    }
                    if ui.button("Open link").clicked() {
                        tasks::open_url(&view.url);
                    }
                    if ui.button("QR code").clicked() {
                        self.qr = Some(QrView::new(view.url.clone(), false));
                    }
                    if ui.button("Open file").clicked() {
                        tasks::open_path(Path::new(&view.item.path));
                    }
                    if ui.button("Show in folder").clicked() {
                        tasks::show_in_folder(Path::new(&view.item.path));
                    }
                    crate::icons::menu_button(ui, "Share \u{25BE}", |ui| {
                        let s = self.shared.settings();
                        for svc in settings::ShareService::ALL {
                            if ui.button(svc.label()).clicked() {
                                ui.close();
                                if let Err(e) = tasks::share_link_with(&s, svc, &view.url) {
                                    self.toasts_pending.push(format!("Couldn't share the link: {e}"));
                                }
                            }
                        }
                    });
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
        for msg in std::mem::take(&mut self.toasts_pending) {
            self.toast(msg, true);
        }
        if close || !open {
            self.after_upload = None;
        }
    }

    /// ShareX's after-capture window: the capture and its steps, changed before they run.
    fn after_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(view) = self.after_view.as_mut() else { return };
        let (mut go, mut cancel) = (false, false);
        let mut open = true;
        egui::Window::new("After capture")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(600.0);
                let img = &view.img;
                let tex = view.tex.get_or_insert_with(|| {
                    let shown = if img.width().max(img.height()) > 2048 { image::DynamicImage::ImageRgba8(img.clone()).resize(2048, 2048, image::imageops::FilterType::Lanczos3).to_rgba8() } else { img.clone() };
                    ctx.load_texture("after-capture", egui::ColorImage::from_rgba_unmultiplied([shown.width() as usize, shown.height() as usize], shown.as_raw()), crate::ui::PICTURE_TEXTURE)
                });
                let (w, h) = (img.width() as f32, img.height() as f32);
                let k = (600.0 / w).min(260.0 / h).min(1.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((tex.id(), egui::vec2(w * k, h * k))));
                });
                ui.label(egui::RichText::new(format!("{} \u{00D7} {} pixels \u{00B7} tick what happens to it", img.width(), img.height())).small().color(pal.weak));
                if let Some(steps) = view.pending.steps.as_mut() {
                    egui::Grid::new("after-steps").num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
                        for (i, (label, on)) in steps.rows().into_iter().enumerate() {
                            ui.checkbox(on, label);
                            if i % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_sized([110.0, 28.0], egui::Button::new(egui::RichText::new("Continue").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                        go = true;
                    }
                    if ui.add_sized([90.0, 28.0], egui::Button::new("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if go {
            if let Some(v) = self.after_view.take() {
                let steps = v.pending.steps.clone().unwrap_or_default();
                if steps.pin {
                    self.add_pin(ctx, v.img.clone());
                }
                if steps.annotate {
                    self.open_editor(crate::editor::Editor::new(v.img, None, Some(v.pending)));
                } else {
                    let shared = self.shared.clone();
                    let p = v.pending;
                    std::thread::spawn(move || tasks::after_capture_with(&shared, v.img, p.info, p.window, &p.source, steps));
                }
            }
        } else if cancel || !open {
            self.after_view = None;
            self.toast("Capture dropped.", false);
        }
    }

    /// ShareX's before-upload window: the file that's about to go, to say yes or no.
    fn before_upload_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(view) = self.before_view.as_mut() else { return };
        let (mut go, mut cancel) = (false, false);
        let mut open = true;
        egui::Window::new("Upload this?")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                if view.tex.is_none() && view.item.kind == Kind::Image {
                    if let Ok(img) = image::open(&view.item.path) {
                        let img = if img.width().max(img.height()) > 1600 { img.resize(1600, 1600, image::imageops::FilterType::Lanczos3) } else { img }.to_rgba8();
                        view.tex = Some(ctx.load_texture("before-upload", egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()), crate::ui::PICTURE_TEXTURE));
                    }
                }
                if let Some(tex) = &view.tex {
                    let [w, h] = tex.size().map(|v| v as f32);
                    let k = (520.0 / w).min(280.0 / h).min(1.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Image::new((tex.id(), egui::vec2(w * k, h * k))));
                    });
                }
                ui.label(format!("{} \u{00B7} {}", view.item.file_name(), human_size(view.item.bytes)));
                ui.label(egui::RichText::new(format!("to {}{}", self.shared.settings().service.short(), if view.delete { ", then deleted from this PC" } else { "" })).small().color(pal.weak));
                ui.add_space(8.0);
                match ask_buttons(ui, &[("Don't upload", false), ("Upload", true)]) {
                    Some(0) => cancel = true,
                    Some(_) => go = true,
                    None => {}
                }
            });
        if go {
            if let Some(v) = self.before_view.take() {
                tasks::start_upload_with(self.shared.clone(), v.item, v.delete);
            }
        } else if cancel || !open {
            self.before_view = None;
            self.toast("Not uploaded; the file is kept.", false);
        }
    }

    /// What's on the clipboard, shown before it's uploaded (ShareX's clipboard upload with the
    /// content viewer).
    fn clip_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(view) = self.clip.as_mut() else {
            return;
        };
        let mut open = true;
        let (mut upload, mut cancel) = (false, false);
        egui::Window::new("Upload from the clipboard")
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(580.0);
                match &view.content {
                    tasks::ClipContent::Picture(img) => {
                        ui.label(egui::RichText::new(format!("Picture \u{00B7} {} \u{00D7} {} pixels", img.width(), img.height())).color(pal.weak));
                        let tex = view.tex.get_or_insert_with(|| {
                            // Big pictures are shown smaller (the graphics card has a size limit).
                            let shown = if img.width().max(img.height()) > 4096 { image::DynamicImage::ImageRgba8(img.clone()).resize(4096, 4096, image::imageops::FilterType::Lanczos3).to_rgba8() } else { img.clone() };
                            ctx.load_texture("clipboard-preview", egui::ColorImage::from_rgba_unmultiplied([shown.width() as usize, shown.height() as usize], shown.as_raw()), crate::ui::PICTURE_TEXTURE)
                        });
                        let (w, h) = (img.width() as f32, img.height() as f32);
                        let k = (580.0 / w).min(380.0 / h).min(1.0);
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Image::new((tex.id(), egui::vec2(w * k, h * k))));
                        });
                    }
                    tasks::ClipContent::Text(text) => {
                        ui.label(egui::RichText::new(format!("Text \u{00B7} {} characters \u{00B7} {} lines \u{00B7} uploaded as a .txt file", text.chars().count(), text.lines().count().max(1))).color(pal.weak));
                        let shown: String = text.chars().take(50_000).collect();
                        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(shown).monospace()).wrap().selectable(true));
                        });
                    }
                    tasks::ClipContent::Files(list) => {
                        let total: u64 = list.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).sum();
                        ui.label(egui::RichText::new(format!("{} file{} \u{00B7} {}", list.len(), if list.len() == 1 { "" } else { "s" }, human_size(total))).color(pal.weak));
                        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                            for p in list {
                                ui.horizontal(|ui| {
                                    ui.label(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                                    ui.label(egui::RichText::new(human_size(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))).small().color(pal.weak));
                                })
                                .response
                                .on_hover_text(p.display().to_string());
                            }
                        });
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add_sized([110.0, 28.0], egui::Button::new(egui::RichText::new("Upload").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                        upload = true;
                    }
                    if ui.add_sized([90.0, 28.0], egui::Button::new("Cancel")).clicked() {
                        cancel = true;
                    }
                    ui.label(egui::RichText::new(format!("to {}", self_dest(&self.shared))).small().color(pal.weak));
                });
            });
        if upload {
            if let Some(v) = self.clip.take() {
                tasks::upload_content(&self.shared, v.content);
                self.toast("Uploading\u{2026}", false);
            }
        } else if cancel || !open {
            self.clip = None;
        }
    }

    /// Centered window with the text that was read, ready to copy, search or translate.
    fn ocr_window(&mut self, ctx: &egui::Context, pal: Palette) {
        let Some(view) = self.ocr.as_mut() else {
            return;
        };
        let mut open = true;
        let mut copy = false;
        let mut go = false;
        egui::Window::new(view.title)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .order(egui::Order::Foreground)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                let lines = view.text.lines().count().max(1);
                let words = view.text.split_whitespace().count();
                ui.label(
                    egui::RichText::new(format!(
                        "{lines} line{} · {words} word{}{}",
                        if lines == 1 { "" } else { "s" },
                        if words == 1 { "" } else { "s" },
                        if view.copied { " · already copied" } else { "" }
                    ))
                    .color(pal.weak),
                );
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut view.text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(8)
                            .font(egui::TextStyle::Body),
                    );
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_sized([110.0, 28.0], egui::Button::new(egui::RichText::new("Copy text").strong()).fill(pal.accent.gamma_multiply(0.55))).clicked() {
                        copy = true;
                    }
                    ui.add_space(8.0);
                    egui::ComboBox::from_id_salt("ocr-link")
                        .width(160.0)
                        .selected_text(crate::ocr::SERVICE_LINKS[view.link.min(5)].0)
                        .show_ui(ui, |ui| {
                            for (i, (name, _)) in crate::ocr::SERVICE_LINKS.iter().enumerate() {
                                ui.selectable_value(&mut view.link, i, *name);
                            }
                        });
                    if ui.button("Open").clicked() {
                        go = true;
                    }
                });
            });
        if go {
            let (_, tpl) = crate::ocr::SERVICE_LINKS[view.link.min(5)];
            tasks::open_url(&crate::ocr::service_url(tpl, &view.text));
        }
        if copy {
            tasks::copy_text(&view.text);
            view.copied = true;
            self.toast("Text copied", false);
        }
        if !open {
            self.ocr = None;
        }
    }

    /// A sign-in service: its app key, how to get one, and signing in or out.
    fn cloud_settings(&mut self, ui: &mut egui::Ui, s: &mut Settings, svc: settings::Service, pal: Palette) {
        let Some(k) = crate::cloud::kind(svc) else { return };
        ui.label(egui::RichText::new(format!("Files go into your own {} and get a link anyone with it can open. {} wants each program registered once, free: ", k.name, k.name) + k.how).small().color(pal.weak));
        ui.horizontal(|ui| {
            if ui.small_button(format!("Open the {} page", k.name)).clicked() {
                tasks::open_url(k.register);
            }
            if ui.small_button("Copy the redirect address").clicked() {
                tasks::copy_text(crate::cloud::REDIRECT);
            }
        });
        let key = match svc {
            settings::Service::Dropbox => (&mut s.dropbox_app_key, "App key"),
            settings::Service::OneDrive => (&mut s.onedrive_client_id, "Application (client) ID"),
            _ => (&mut s.gdrive_client_id, "Client ID"),
        };
        ui.horizontal(|ui| {
            ui.label(key.1);
            ui.add(egui::TextEdit::singleline(key.0).desired_width(320.0));
        });
        if svc == settings::Service::GoogleDrive {
            ui.horizontal(|ui| {
                ui.label("Client secret");
                ui.add(egui::TextEdit::singleline(&mut s.gdrive_client_secret).password(true).desired_width(320.0));
            });
        }
        ui.horizontal(|ui| {
            if crate::cloud::signed_in(svc) {
                crate::icons::label(ui, &format!("✔ Signed in to {}", k.name), Some(pal.accent));
                if ui.small_button("Sign out").clicked() {
                    crate::cloud::sign_out(svc);
                }
            } else if ui.button(format!("Sign in to {}…", k.name)).on_hover_text("Opens the sign-in page in your browser; come back here when it says you're signed in.").clicked() {
                let (shared, s) = (self.shared.clone(), s.clone());
                self.toast(format!("Sign in to {} in your browser…", k.name), false);
                std::thread::spawn(move || {
                    shared.send(match crate::cloud::sign_in(&s, svc) {
                        Ok(()) => Event::Status(format!("Signed in to {}.", svc.short())),
                        Err(e) => Event::Failed(format!("Signing in to {} didn't work: {e}", svc.short())),
                    });
                });
            }
        });
    }

    /// Upload a tiny picture to the chosen destination and show the link.
    fn test_button(&mut self, ui: &mut egui::Ui, s: &Settings, pal: Palette) {
        ui.horizontal(|ui| {
            if ui.button(format!("Test {} with a tiny picture", s.service.short())).clicked() {
                let ready = if crate::cloud::kind(s.service).is_some() { Ok(()) } else { crate::upload::effective(s).map(|_| ()) };
                match ready {
                    Ok(()) => {
                        self.upload_test = Some("Testing…".into());
                        let shared = self.shared.clone();
                        let s = s.clone();
                        std::thread::spawn(move || {
                            let p = std::env::temp_dir().join("sharecrab-test.png");
                            let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([79, 195, 247, 255]));
                            let msg = match img.save(&p).map_err(|e| e.to_string()).and_then(|_| crate::upload::send(&s, &p)) {
                                Ok(url) => Event::Status(format!("Test worked: {url}")),
                                Err(e) => Event::Failed(format!("Test failed: {e}")),
                            };
                            shared.send(msg);
                        });
                    }
                    Err(e) => self.upload_test = Some(e),
                }
            }
            if let Some(t) = &self.upload_test {
                ui.label(egui::RichText::new(t).color(pal.weak));
            }
        });
    }

    fn history_window(&mut self, ui: &mut egui::Ui, pal: Palette) {
        ui.horizontal(|ui| {
            self.search_box(ui, 320.0, pal);
            ui.label(egui::RichText::new(format!("{} items", self.items.len())).color(pal.weak));
        });
        ui.separator();
        let rows: Vec<Item> = self.found().into_iter().take(2000).map(|i| self.items[i].clone()).collect();
        let mut remove = None;
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("history").striped(true).num_columns(5).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.strong("When");
                ui.strong("Name");
                ui.strong("Kind");
                ui.strong("Size");
                ui.strong("Link");
                ui.end_row();
                for it in &rows {
                    ui.label(&it.time);
                    let r = ui
                        .scope(|ui| {
                            ui.set_max_width(230.0);
                            ui.add(egui::Label::new(it.file_name()).truncate().sense(Sense::click()))
                        })
                        .inner;
                    if r.double_clicked() {
                        tasks::open_path(Path::new(&it.path));
                    }
                    let mut res = None;
                    r.on_hover_text(&it.path).context_menu(|ui| res = self.item_menu(ui, it));
                    if res.is_some() {
                        remove = res;
                    }
                    ui.label(format!("{:?}", it.kind));
                    ui.label(human_size(it.bytes));
                    // Where the picture is kept: its online link, or its folder on this PC.
                    if !it.url.is_empty() {
                        crate::icons::hyperlink(ui, &format!("🌐 {}", short_link(&it.url)), &it.url).on_hover_text(&it.url);
                    } else if it.exists() {
                        // The last folders without the repeated "Screenshots", e.g.
                        // "Sharecrab › 2026-11" or "From ShareX › 2026-11".
                        let parts: Vec<String> = Path::new(&it.path)
                            .parent()
                            .map(|d| {
                                d.components()
                                    .rev()
                                    .map(|c| c.as_os_str().to_string_lossy().trim_end_matches('\\').to_string())
                                    .filter(|c| !c.eq_ignore_ascii_case("Screenshots"))
                                    .take(2)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let folder = if parts.is_empty() {
                            "folder".to_string()
                        } else {
                            parts.into_iter().rev().collect::<Vec<_>>().join(" › ")
                        };
                        let r = crate::icons::link(ui, &format!("📁 {folder}"))
                            .on_hover_text(format!("{}\nClick to show it in its folder", it.path));
                        if r.clicked() {
                            tasks::show_in_folder(Path::new(&it.path));
                        }
                    } else {
                        ui.label(egui::RichText::new("file moved or deleted").color(pal.weak));
                    }
                    ui.end_row();
                }
            });
        });
        if let Some((id, del)) = remove {
            self.remove_item(id, del);
        }
    }

    fn draw_toasts(&mut self, ctx: &egui::Context, pal: Palette) {
        self.toasts.retain(|t| t.at.elapsed() < Duration::from_secs(if t.error { 8 } else { 4 }));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
            .interactable(false)
            .show(ctx, |ui| {
                for t in &self.toasts {
                    Frame::new()
                        .fill(if t.error { Color32::from_rgb(0x6B, 0x1F, 0x1F) } else { pal.tile_hover })
                        .stroke(Stroke::new(1.0, pal.sep))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.label(egui::RichText::new(&t.text).color(if t.error { Color32::WHITE } else { pal.text }));
                        });
                    ui.add_space(6.0);
                }
            });
    }
}

// ------------------------------------------------------------- settings pages


fn task_settings(ui: &mut egui::Ui, s: &mut Settings, pal: Palette, part: usize) {
    // Capture: one card per setting, as the About page. Settings shows one part at a time.
    if part == 0 {
    settings_switch(ui, pal, "\u{E962}", "Show the mouse pointer", "In screenshots.", &mut s.show_cursor);
    settings_switch(
        ui,
        pal,
        "\u{E740}",
        "Never take me out of fullscreen games",
        "With a fullscreen game in front nothing pops up: captures take the whole game screen, recordings record it, read through the graphics driver (no black screenshots).",
        &mut s.never_leave_fullscreen,
    );
    about_card(ui, pal, "\u{E916}", "Delay before capture", "Time to get the screen ready after the hotkey.", |ui| {
        ui.add(egui::DragValue::new(&mut s.capture_delay_secs).range(0.0..=60.0).speed(0.1).suffix(" s"));
    });
    settings_switch(
        ui,
        pal,
        "\u{E73F}",
        "Capture windows see-through, with their shadow",
        "Active-window captures keep round corners see-through and the shadow around them (PNG). A plain backdrop shows behind the window a moment while it's taken.",
        &mut s.window_transparent,
    );
    let mut fixed = s.custom_region.is_some();
    let fixed_sub = match s.custom_region {
        Some([x, y, w, h]) => format!("Used by the fixed-region hotkeys: {w}×{h} at ({x}, {y})."),
        None => "Used by the fixed-region hotkeys; picked on screen the first time.".to_string(),
    };
    if settings_switch(ui, pal, "\u{E71E}", "Fixed region", &fixed_sub, &mut fixed) {
        s.custom_region = if fixed { Some(s.last_region.unwrap_or([0, 0, 800, 600])) } else { None };
    }
    if s.custom_region.is_some() {
        settings_card_below(ui, pal, "\u{E70F}", "Fixed region's place and size", "In screen pixels.", |ui| {
            ui.horizontal_wrapped(|ui| {
                let last = s.last_region;
                if let Some(r) = s.custom_region.as_mut() {
                    for (v, t) in r.iter_mut().zip(["x ", "y ", "width ", "height "]) {
                        ui.add(egui::DragValue::new(v).prefix(t).range(if t.starts_with('w') || t.starts_with('h') { 2..=20_000 } else { -20_000..=20_000 }));
                    }
                    if last.is_some() && ui.small_button("Use the last region").clicked() {
                        *r = last.unwrap_or(*r);
                    }
                }
            });
        });
    }
    about_card(ui, pal, "\u{E8FD}", "Scrolling capture", "Who scrolls the page; its bar can switch either way while it runs.", |ui| {
        ui.selectable_value(&mut s.scroll_yourself, true, "I scroll myself");
        ui.selectable_value(&mut s.scroll_yourself, false, "Sharecrab scrolls");
    });
    let auto_sub = format!("A capture every {} s{}.", s.auto_capture_secs, if s.auto_capture_last_region { " of the last region" } else { " of the whole screen" });
    about_card(ui, pal, "\u{E72C}", "Auto capture", &auto_sub, |ui| {
        ui.checkbox(&mut s.auto_capture_last_region, "last region");
        ui.add(egui::DragValue::new(&mut s.auto_capture_secs).range(1..=86_400).suffix(" s"));
    });
    }
    // After capture: one titled box per setting.
    if part == 1 {
        let pad_sub = format!("Space ({} px), round corners and a colour background around each capture, when Beautify is on in After capture tasks.", s.beautify_pad);
        settings_card_below(ui, pal, "\u{E790}", "Beautify", &pad_sub, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Space around");
                ui.add(egui::DragValue::new(&mut s.beautify_pad).range(0..=400).suffix(" px"));
                ui.label("Corners");
                ui.add(egui::DragValue::new(&mut s.beautify_radius).range(0.0..=200.0));
                ui.label("Colours");
                for c in &mut s.beautify_colours {
                    ui.color_edit_button_srgb(c);
                }
            });
        });
        let effects = crate::imgtools::Effect::ALL;
        let cur = effects[s.effect.min(effects.len() - 1)];
        about_card(ui, pal, "\u{E91B}", "Image effect", "Applied to each capture when Image effect is on in After capture tasks.", |ui| {
            egui::ComboBox::from_id_salt("capture-effect").selected_text(cur.label()).show_ui(ui, |ui| {
                for (i, e) in effects.iter().enumerate() {
                    ui.selectable_value(&mut s.effect, i, e.label());
                }
            });
        });
        if cur.has_strength() {
            about_card(ui, pal, "\u{E9D2}", "Effect strength", "How strong the image effect is.", |ui| {
                ui.add(egui::Slider::new(&mut s.effect_strength, -100.0..=100.0));
            });
        }
        settings_card_below(ui, pal, "\u{E768}", "Actions", "Other programs run on each capture; %input is the file. Tick one to use it.", |ui| {
            let mut remove = None;
            for (i, a) in s.actions.iter_mut().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut a.enabled, "");
                    ui.add(egui::TextEdit::singleline(&mut a.name).desired_width(90.0).hint_text("name"));
                    ui.add(egui::TextEdit::singleline(&mut a.program).desired_width(200.0).hint_text("program"));
                    if ui.small_button("Choose\u{2026}").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Programs", &["exe", "bat", "cmd"]).pick_file() {
                            a.program = f.display().to_string();
                        }
                    }
                    ui.add(egui::TextEdit::singleline(&mut a.args).desired_width(90.0).hint_text("\"%input\""));
                    ui.checkbox(&mut a.hidden, "hidden");
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.actions.remove(i);
            }
            if ui.button("Add an action").clicked() {
                s.actions.push(settings::ExternalAction { name: String::new(), program: String::new(), args: "\"%input\"".into(), enabled: true, hidden: false });
            }
        });
    }
    // Image: one card per setting.
    if part == 2 {
    about_card(ui, pal, "\u{E91B}", "Picture format", "PNG and WebP are lossless: every pixel exactly as on the screen.", |ui| {
        egui::ComboBox::from_id_salt("fmt").selected_text(s.image_format.label()).show_ui(ui, |ui| {
            for f in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
                ui.selectable_value(&mut s.image_format, f, f.label());
            }
        });
    });
    settings_switch(ui, pal, "\u{E74E}", "Make saved PNGs smaller in the background", "With oxipng, same pixels: about 19 % smaller here. Squeezed a few seconds later, checked pixel by pixel, then swapped in.", &mut s.shrink_png);
    settings_switch(ui, pal, "\u{E945}", "Save PNGs faster", "Same picture, files about 10 % bigger (13 ms instead of 70 ms for a 1440p screenshot).", &mut s.fast_png);
    settings_switch(ui, pal, "\u{E71E}", "Sharper pictures in the gallery", "Its small pictures kept as big as shown (up to 1920 pixels); the cache uses more disk space.", &mut s.sharp_gallery);
    about_card(ui, pal, "\u{E790}", "JPEG quality", "For JPEG pictures; higher keeps more detail.", |ui| {
        ui.add(egui::Slider::new(&mut s.jpeg_quality, 10..=100));
    });
    let jpeg_sub = format!("Off: every screenshot stays a lossless PNG. On: ones bigger than {} KB become a smaller JPEG (ShareX's default, for small uploads).", s.auto_jpeg_kb);
    about_card(ui, pal, "\u{E8B7}", "Big screenshots as JPEG", &jpeg_sub, |ui| {
        switch(ui, pal, &mut s.auto_jpeg);
        ui.add(egui::DragValue::new(&mut s.auto_jpeg_kb).range(64..=65536).suffix(" KB"));
    });
    if s.auto_jpeg {
        settings_switch(ui, pal, "\u{E9D2}", "Pick the JPEG quality that fits", "Tries 100 down to 70 to stay under the size.", &mut s.auto_jpeg_quality);
    }
    }
    // File names: one titled box per setting.
    if part == 3 {
        let info = crate::naming::NameInfo { process: "firefox".into(), title: "Example".into(), width: 1920, height: 1080 };
        let name_sub = format!("Now: {}.png", crate::naming::expand(&s.name_pattern, &info, 1));
        about_card(ui, pal, "\u{E8AC}", "File name", &name_sub, |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.name_pattern).desired_width(170.0));
        });
        let window_sub = format!("For active-window captures. Now: {}.png", crate::naming::expand(&s.name_pattern_window, &info, 1));
        about_card(ui, pal, "\u{E737}", "Window capture's file name", &window_sub, |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.name_pattern_window).desired_width(170.0));
        });
        settings_card_below(ui, pal, "\u{E946}", "Codes for names", "Put these in a name; they're filled in when the file is saved.", |ui| {
            for line in [
                "%ra{n}  random letters      %rn{n}  random digits",
                "%y %mo %d  date      %h %mi %s %ms  time      %unix  seconds since 1970",
                "%pn  program      %t  window title      %width %height  size",
            ] {
                ui.label(egui::RichText::new(line).small().color(pal.weak));
            }
        });
    }
    // AI analysis: one titled box per setting.
    if part == 4 {
        about_card(ui, pal, "\u{E909}", "Service address", "Any OpenAI-style service: OpenAI, OpenRouter, or one on this PC such as Ollama (http://localhost:11434/v1/chat/completions, no key), so nothing leaves the computer.", |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.ai_endpoint).desired_width(220.0));
        });
        about_card(ui, pal, "\u{E945}", "Model", "Which of the service's models answers.", |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.ai_model).desired_width(170.0));
        });
        about_card(ui, pal, "\u{E8BD}", "Question", "What the \"Analyse a part of the screen\" hotkey asks about that part.", |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.ai_prompt).desired_width(220.0));
        });
        about_card(ui, pal, "\u{E8D7}", "Key", "Kept in Windows' Credential Manager, never in a file.", |ui| {
            static KEY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            if crate::analyze::has_key() && ui.small_button("Forget").clicked() {
                let _ = crate::analyze::set_key("");
            }
            if let Ok(mut k) = KEY.lock() {
                if ui.small_button("Keep").clicked() {
                    let _ = crate::analyze::set_key(&k);
                    k.clear();
                }
                ui.add(egui::TextEdit::singleline(&mut *k).password(true).hint_text(if crate::analyze::has_key() { "kept (type to replace)" } else { "none" }).desired_width(150.0));
            }
        });
    }
    // Text reading: one titled box per setting.
    if part == 5 {
        about_card(ui, pal, "\u{E8D2}", "Language", "Like en, de, fr or ja; empty reads in Windows' own language.", |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.ocr_language).desired_width(80.0));
        });
        about_card(ui, pal, "\u{E71E}", "Enlarge first", "Small text is read better from a bigger picture.", |ui| {
            ui.add(egui::Slider::new(&mut s.ocr_scale, 1.0..=4.0).step_by(0.5).suffix("×"));
        });
        settings_switch(ui, pal, "\u{E8FD}", "Put all text on one line", "Lines joined with spaces.", &mut s.ocr_single_line);
        settings_switch(ui, pal, "\u{E8C8}", "Copy the text right away", "Straight to the clipboard when it's read.", &mut s.ocr_auto_copy);
    }
    let rec_preview = std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("recording");
    if rec_preview {
        s.webcam = true;
        s.record_desktop_audio = true;
    }
    // Screen recording: one titled box per setting, in groups.
    if part == 6 {
        about_card(ui, pal, "\u{E714}", "Recorder", "Built-in: Windows' own H.264 encoder (MP4 and GIF, no ffmpeg needed). ffmpeg: more video formats.", |ui| {
            ui.selectable_value(&mut s.recorder_native, false, "ffmpeg");
            ui.selectable_value(&mut s.recorder_native, true, "Built-in");
        });
        if s.recorder_native {
            let m = crate::capture::cursor_monitor();
            let q_sub = if s.auto_bitrate {
                format!("Fitted to the recording; this screen at {} frames: up to {} kbps. Uses the graphics card's encoder when there is one.", s.record_fps, settings::quality_bitrate_kbps(m.w, m.h, s.record_fps, s.video_quality))
            } else {
                "A fixed bitrate (the original's: 10000 kbps). Uses the graphics card's encoder when there is one.".to_string()
            };
            settings_card_below(ui, pal, "\u{E9D2}", "Quality", &q_sub, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut s.auto_bitrate, "Automatic").on_hover_text("1080p at 30 frames 10,000 kbps, 1440p at 30 15,500, 1440p at 60 31,000, 4K at 60 70,000. Still or simple pictures use much less.");
                    if s.auto_bitrate {
                        for (i, (name, _, _, measured)) in settings::VIDEO_QUALITY.iter().enumerate() {
                            ui.selectable_value(&mut s.video_quality, i as u8, *name).on_hover_text(format!("Measured: {measured}. Still or simple pictures use far less."));
                        }
                    } else {
                        ui.add(egui::DragValue::new(&mut s.native_bitrate_kbps).range(500..=100_000).speed(100).suffix(" kbps"));
                    }
                });
            });
        }
        let found = crate::record::find_ffmpeg(&s.ffmpeg_path);
        let ff_sub = match &found {
            Some(p) => format!("Using {}", p.display()),
            None if s.recorder_native => "Not found; not needed for the built-in recorder, only for other video formats.".to_string(),
            None => "Not found: install it (winget install ffmpeg) or choose ffmpeg.exe.".to_string(),
        };
        about_card(ui, pal, "\u{E8B7}", "ffmpeg", &ff_sub, |ui| {
            if ui.button("Browse…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("ffmpeg", &["exe"]).pick_file() {
                    s.ffmpeg_path = f.display().to_string();
                }
            }
            ui.add(egui::TextEdit::singleline(&mut s.ffmpeg_path).hint_text("found automatically").desired_width(150.0));
        });

        settings_heading(ui, "While recording");
        settings_switch(ui, pal, "\u{E962}", "Show the mouse pointer", "In recordings.", &mut s.record_cursor);
        settings_switch(ui, pal, "\u{E7B3}", "Highlight the mouse pointer", "A yellow ring around it, orange while a button is held, so clicks can be followed.", &mut s.record_highlight);
        settings_switch(ui, pal, "\u{E769}", "Recording bar", "A small bar with the time, pause and stop. Kept out of recordings and screenshots; not shown over fullscreen games.", &mut s.record_bar);
        about_card(ui, pal, "\u{E916}", "Start after", "A countdown before recording starts.", |ui| {
            ui.add(egui::DragValue::new(&mut s.record_delay_secs).range(0..=60).custom_formatter(|v, _| if v < 1.0 { "right away".into() } else { format!("{v:.0} s") }));
        });
        about_card(ui, pal, "\u{E71A}", "Stop by itself after", "Recordings end on their own after this long.", |ui| {
            ui.add(egui::DragValue::new(&mut s.record_length_secs).range(0..=86_400).custom_formatter(|v, _| if v < 1.0 { "never".into() } else { format!("{v:.0} s") }));
        });
        about_card(ui, pal, "\u{E706}", "HDR screens", "How an HDR screen's highlights become a normal video's colours.", |ui| {
            egui::ComboBox::from_id_salt("hdr").width(200.0).selected_text(s.hdr_mode.label()).show_ui(ui, |ui| {
                for m in crate::gpu::HdrMode::ALL {
                    ui.selectable_value(&mut s.hdr_mode, m, m.label());
                }
            });
        });
        settings_switch(ui, pal, "\u{E91B}", "Exact copy", "Also keep each recording as an animated .webp beside it, every pixel 0 of 255 off (no sound; not for fullscreen games).", &mut s.exact_copy);

        settings_heading(ui, "Webcam");
        settings_card_below(ui, pal, "\u{E714}", "Webcam in recordings", "In a corner of videos and GIFs.", |ui| {
            webcam_options(ui, s, pal);
        });

        settings_heading(ui, "Sound");
        settings_switch(ui, pal, "\u{E767}", "Record desktop sound", "What the computer plays.", &mut s.record_desktop_audio);
        if s.record_desktop_audio {
            about_card(ui, pal, "\u{E767}", "Desktop volume", "How loud the desktop sound is in the recording.", |ui| {
                ui.add(egui::Slider::new(&mut s.desktop_volume, 0..=400).logarithmic(true).suffix(" %"));
            });
        }
        settings_card_below(ui, pal, "\u{E720}", "Microphone", "Recorded beside the desktop sound, each its own track in the MP4.", |ui| {
            microphone_picker(ui, s, pal);
            if !s.record_mic.is_empty() {
                ui.add(egui::Slider::new(&mut s.mic_volume, 0..=400).logarithmic(true).suffix(" %").text("volume"));
            }
        });
        let mut wav = s.audio_wav_files;
        if settings_switch(ui, pal, "\u{E74E}", "Each sound as its own file too", "Saved as .wav beside the recording. GIFs have no sound.", &mut wav) && (s.record_desktop_audio || !s.record_mic.is_empty()) {
            s.audio_wav_files = wav;
        }

        settings_heading(ui, "Video (ffmpeg)");
        let codec_sub = if s.video_codec == "libvpx-vp9" {
            "Saved as .webm.".to_string()
        } else if !crate::record::codec_uses_crf(&s.video_codec) {
            "Graphics-card encoders need a matching card and driver.".to_string()
        } else {
            "Used when ffmpeg records.".to_string()
        };
        about_card(ui, pal, "\u{E714}", "Encoder", &codec_sub, |ui| {
            egui::ComboBox::from_id_salt("codec").width(200.0).selected_text(crate::record::codec_label(&s.video_codec)).show_ui(ui, |ui| {
                for (c, label) in crate::record::VIDEO_CODECS {
                    ui.selectable_value(&mut s.video_codec, c.to_string(), label);
                }
            });
        });
        about_card(ui, pal, "\u{E916}", "Frame rate", "Pictures a second.", |ui| {
            ui.add(egui::DragValue::new(&mut s.record_fps).range(1..=120).suffix(" fps"));
        });
        let crf_codec = crate::record::codec_uses_crf(&s.video_codec);
        if crf_codec {
            about_card(ui, pal, "\u{E9D2}", "Size control", "By quality (CRF) or by bitrate.", |ui| {
                ui.selectable_value(&mut s.record_use_bitrate, true, "Bitrate");
                ui.selectable_value(&mut s.record_use_bitrate, false, "Quality (CRF)");
            });
        }
        if crf_codec && !s.record_use_bitrate {
            about_card(ui, pal, "\u{E790}", "Quality", "Lower is better and bigger.", |ui| {
                ui.add(egui::Slider::new(&mut s.record_crf, 0..=51));
            });
        } else {
            about_card(ui, pal, "\u{E9D2}", "Bitrate", "How much data a second of video gets.", |ui| {
                ui.add(egui::DragValue::new(&mut s.record_bitrate_kbps).range(100..=100000).speed(50).suffix(" kbps"));
            });
        }
        if crf_codec {
            about_card(ui, pal, "\u{E945}", "Speed", "Faster saves time, slower makes smaller files.", |ui| {
                egui::ComboBox::from_id_salt("preset").selected_text(s.record_preset.clone()).show_ui(ui, |ui| {
                    for p in crate::record::presets() {
                        ui.selectable_value(&mut s.record_preset, p.to_string(), *p);
                    }
                });
            });
        }

        settings_heading(ui, "GIF");
        about_card(ui, pal, "\u{E916}", "Frame rate", "Pictures a second in GIFs.", |ui| {
            ui.add(egui::DragValue::new(&mut s.gif_fps).range(1..=60).suffix(" fps"));
        });
        about_card(ui, pal, "\u{E790}", "Colours from", "Where the GIF's 256 colours are picked from.", |ui| {
            egui::ComboBox::from_id_salt("gif-stats").selected_text(stats_label(&s.gif_stats_mode)).show_ui(ui, |ui| {
                for m in crate::record::GIF_STATS_MODES {
                    ui.selectable_value(&mut s.gif_stats_mode, m.to_string(), stats_label(m));
                }
            });
        });
        about_card(ui, pal, "\u{E71E}", "Dithering", "How colours between the 256 are mixed.", |ui| {
            egui::ComboBox::from_id_salt("gif-dither").selected_text(s.gif_dither.clone()).show_ui(ui, |ui| {
                for d in crate::record::GIF_DITHERS {
                    ui.selectable_value(&mut s.gif_dither, d.to_string(), d);
                }
            });
        });
        if s.gif_dither == "bayer" {
            about_card(ui, pal, "\u{E71E}", "Bayer scale", "The dithering pattern's size.", |ui| {
                ui.add(egui::Slider::new(&mut s.gif_bayer_scale, 0..=5));
            });
        }
        let reset = about_card(ui, pal, "\u{E72C}", "Reset recording options", "The encoder, frame rates, quality and GIF settings back to how they started.", |ui| ui.button("Reset").clicked());
        if reset {
            let d = Settings::default();
            s.video_codec = d.video_codec;
            s.record_fps = d.record_fps;
            s.record_crf = d.record_crf;
            s.record_preset = d.record_preset;
            s.record_use_bitrate = d.record_use_bitrate;
            s.record_bitrate_kbps = d.record_bitrate_kbps;
            s.gif_fps = d.gif_fps;
            s.gif_stats_mode = d.gif_stats_mode;
            s.gif_dither = d.gif_dither;
            s.gif_bayer_scale = d.gif_bayer_scale;
        }
    }
}

/// Sharecrab's questions all look alike: an icon, a title and a line or two, centred, over
/// centred buttons (the main one filled blue, on the right).
fn ask_head(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, text: &str) {
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(icon).family(egui::FontFamily::Name(ICONS.into())).size(30.0).color(pal.accent));
        ui.add_space(4.0);
        ui.label(egui::RichText::new(title).size(18.0).strong());
        ui.label(egui::RichText::new(text).color(pal.weak));
    });
}

/// A question's buttons, centred: (label, main). Returns the one clicked.
fn ask_buttons(ui: &mut egui::Ui, buttons: &[(&str, bool)]) -> Option<usize> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widths: Vec<f32> = buttons
        .iter()
        .map(|(l, main)| (ui.painter().layout_no_wrap(l.to_string(), font.clone(), Color32::WHITE).size().x + 40.0).max(if *main { 140.0 } else { 110.0 }))
        .collect();
    let gap = 10.0;
    let total = widths.iter().sum::<f32>() + gap * buttons.len().saturating_sub(1) as f32;
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        ui.spacing_mut().item_spacing.x = gap;
        for (k, ((label, main), w)) in buttons.iter().zip(&widths).enumerate() {
            let b = if *main {
                egui::Button::new(egui::RichText::new(*label).strong().color(Color32::WHITE)).fill(ui.visuals().selection.bg_fill)
            } else {
                egui::Button::new(*label)
            };
            if ui.add_sized([*w, 32.0], b).clicked() {
                picked = Some(k);
            }
        }
    });
    picked
}

/// A question in the middle of the app, the rest dimmed until it's answered. Returns what the
/// contents returned, and whether it was waved away (Esc, or a click beside it).
fn ask_modal<R>(ctx: &egui::Context, id: &str, pal: Palette, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool) {
    let frame = egui::Frame::NONE.fill(pal.panel).stroke(Stroke::new(1.0, pal.edge)).corner_radius(egui::CornerRadius::same(8)).inner_margin(Margin::same(18));
    let r = egui::Modal::new(egui::Id::unique(id)).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        add(ui)
    });
    let close = r.should_close();
    (r.inner, close)
}

/// The update window's inside: what's new, Later and Install now (or the download filling).
/// Returns (install now, later).
fn update_popup_body(ui: &mut egui::Ui, pal: Palette, version: &str, notes: &str, downloading: bool) -> (bool, bool) {
    let (mut go, mut later) = (false, false);
    ask_head(ui, pal, "\u{E896}", "Sharecrab has a new version", &format!("Version {version} is out; you have {}. Your settings and pictures are kept.", crate::updates::shown_version()));
    if !notes.trim().is_empty() {
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
            ui.label(egui::RichText::new(notes).small());
        });
    }
    ui.add_space(12.0);
    if downloading {
        // The download, filling from the left as on the About page.
        let f = crate::updates::progress().and_then(|(_, f)| f).unwrap_or(0.0);
        ui.add(egui::ProgressBar::new(f).fill(pal.accent.linear_multiply(0.6)).text(format!("Downloading\u{2026} {}%", (f * 100.0).round() as u32)));
        return (false, false);
    }
    match ask_buttons(ui, &[("Later", false), ("Install now", true)]) {
        Some(0) => later = true,
        Some(_) => go = true,
        None => {}
    }
    (go, later)
}

/// A heading over a group of boxes inside a part of Settings.
fn settings_heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(egui::RichText::new(title).size(16.0).strong());
    ui.add_space(4.0);
}

/// Cameras Windows knows, kept for this run (looked up when the webcam is switched on; no camera
/// is started for that).
static CAMS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

fn webcam_options(ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
    ui.checkbox(&mut s.webcam, "Show the webcam in recordings (video and GIF)");
    if !s.webcam {
        return;
    }
    let list = CAMS.lock().ok().and_then(|mut c| Some(c.get_or_insert_with(crate::webcam::cameras).clone())).unwrap_or_default();
    ui.indent("webcam", |ui| {
        egui::Grid::new("webcam-opts").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Camera");
            ui.horizontal(|ui| {
                let shown = if s.webcam_device.is_empty() { "First camera" } else { s.webcam_device.as_str() }.to_string();
                egui::ComboBox::from_id_salt("cam").width(150.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.webcam_device, String::new(), "First camera");
                    for c in &list {
                        ui.selectable_value(&mut s.webcam_device, c.clone(), c);
                    }
                });
                if ui.small_button("Look again").clicked() {
                    let found = crate::webcam::cameras();
                    if let Ok(mut c) = CAMS.lock() {
                        *c = Some(found);
                    }
                }
                if list.is_empty() {
                    ui.label(egui::RichText::new("no camera connected").small().color(pal.weak));
                }
            });
            ui.end_row();
            ui.label("Where");
            ui.horizontal_wrapped(|ui| {
                for c in crate::webcam::Corner::ALL {
                    ui.selectable_value(&mut s.webcam_corner, c, c.label());
                }
            });
            ui.end_row();
            ui.label("Shape");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.webcam_round, false, "Rectangle");
                ui.selectable_value(&mut s.webcam_round, true, "Circle");
                ui.checkbox(&mut s.webcam_mirror, "Mirrored");
            });
            ui.end_row();
            ui.label("Size");
            ui.add(egui::Slider::new(&mut s.webcam_width, 5..=100).suffix(" % of the width"));
            ui.end_row();
            ui.label("Distance to the edge");
            ui.add(egui::DragValue::new(&mut s.webcam_margin).range(0..=500).suffix(" px"));
            ui.end_row();
        });
    });
}

/// Microphones Windows knows, kept for this run (looked up when the picker is first opened).
static MICS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

fn microphone_picker(ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
    ui.horizontal(|ui| {
        ui.label("Microphone");
        let list = MICS.lock().ok().and_then(|m| m.clone());
        let shown = if s.record_mic.is_empty() { "None".to_string() } else { s.record_mic.clone() };
        let r = egui::ComboBox::from_id_salt("mic").width(260.0).selected_text(shown).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.record_mic, String::new(), "None");
            ui.selectable_value(&mut s.record_mic, settings::DEFAULT_MIC.to_string(), settings::DEFAULT_MIC);
            for m in list.iter().flatten() {
                ui.selectable_value(&mut s.record_mic, m.clone(), m);
            }
        });
        if list.is_none() || r.response.clicked() && list.is_none() {
            let found = crate::audio::microphones();
            if let Ok(mut m) = MICS.lock() {
                *m = Some(found);
            }
        }
        if ui.small_button("Look again").clicked() {
            let found = crate::audio::microphones();
            if let Ok(mut m) = MICS.lock() {
                *m = Some(found);
            }
        }
        if list.as_ref().is_some_and(|l| l.is_empty()) {
            ui.label(egui::RichText::new("none connected").color(pal.weak));
        }
    });
}
fn stats_label(m: &str) -> &'static str {
    match m {
        "diff" => "Changes between frames",
        "single" => "Each frame separately",
        _ => "The whole recording",
    }
}

const KEYS: &[u32] = &[
    0x2C, 0x13, 0x91, 0x2D, 0x24, 0x23, 0x21, 0x22, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A,
    0x7B, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A,
];

fn hotkey_settings(ui: &mut egui::Ui, s: &mut Settings, problems: &[String], pal: Palette) {
    if !problems.is_empty() {
        crate::icons::label(ui, &format!("⚠ Taken by another program: {}", problems.join(", ")), Some(Color32::from_rgb(0xE5, 0x73, 0x73)));
        ui.label(
            egui::RichText::new("Tip: Windows may use Print Screen for its own Snipping Tool (Settings › Accessibility › Keyboard).")
                .small()
                .color(pal.weak),
        );
        ui.add_space(4.0);
    }
    let mut remove = None;
    // Rows repeating an earlier row's keys: only the first one works.
    let repeats: Vec<Option<usize>> = s
        .hotkeys
        .iter()
        .enumerate()
        .map(|(i, hk)| (hk.key != 0).then(|| s.hotkeys[..i].iter().position(|o| o.key != 0 && o.combo() == hk.combo())).flatten())
        .collect();
    let first_labels: Vec<&'static str> = s.hotkeys.iter().map(|h| h.action.label()).collect();
    egui::Grid::new("hotkeys").num_columns(8).spacing([8.0, 6.0]).show(ui, |ui| {
        for (i, hk) in s.hotkeys.iter_mut().enumerate() {
            egui::ComboBox::from_id_salt(("act", i)).width(200.0).selected_text(hk.action.label()).show_ui(ui, |ui| {
                for a in Action::ALL {
                    ui.selectable_value(&mut hk.action, a, a.label());
                }
            });
            ui.checkbox(&mut hk.ctrl, "Ctrl");
            ui.checkbox(&mut hk.alt, "Alt");
            ui.checkbox(&mut hk.shift, "Shift");
            ui.checkbox(&mut hk.win, "Win");
            egui::ComboBox::from_id_salt(("key", i)).width(110.0).selected_text(settings::key_name(hk.key)).show_ui(ui, |ui| {
                ui.selectable_value(&mut hk.key, 0, "None");
                for k in KEYS {
                    ui.selectable_value(&mut hk.key, *k, settings::key_name(*k));
                }
            });
            if crate::icons::button(ui, "✖").on_hover_text("Remove").clicked() {
                remove = Some(i);
            }
            match repeats.get(i).copied().flatten() {
                Some(first) => {
                    crate::icons::label(ui, &format!("⚠ Same keys as \"{}\"", first_labels[first]), Some(Color32::from_rgb(0xE5, 0x73, 0x73)));
                }
                None => {
                    ui.label("");
                }
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        s.hotkeys.remove(i);
    }
    ui.horizontal(|ui| {
        if crate::icons::button(ui, "➕ Add").clicked() {
            // A new row starts without keys, so it never clashes with one that already works.
            s.hotkeys.push(Hotkey { action: Action::ActiveMonitor, ctrl: false, alt: false, shift: false, win: false, key: 0 });
        }
        if ui.button("Reset to defaults").clicked() {
            s.hotkeys = settings::default_hotkeys();
        }
    });
}

fn kv_list(ui: &mut egui::Ui, id: &str, list: &mut Vec<(String, String)>) {
    let mut remove = None;
    egui::Grid::new(id).num_columns(3).spacing([6.0, 4.0]).show(ui, |ui| {
        for (i, (k, v)) in list.iter_mut().enumerate() {
            ui.add(egui::TextEdit::singleline(k).hint_text("name").desired_width(150.0));
            ui.add(egui::TextEdit::singleline(v).hint_text("value").desired_width(240.0));
            if crate::icons::button(ui, "✖").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        list.remove(i);
    }
    if crate::icons::small_button(ui, "➕ Add").clicked() {
        list.push((String::new(), String::new()));
    }
}

fn uploader_settings(ui: &mut egui::Ui, s: &mut Settings, pal: Palette) {
    ui.label(
        egui::RichText::new("Send captures to your own server or any service that accepts a file upload (HTTP POST).")
            .color(pal.weak),
    );
    ui.checkbox(&mut s.upload_image, "Upload every capture after it's taken");
    egui::Grid::new("up").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("Name");
        ui.add(egui::TextEdit::singleline(&mut s.uploader.name).desired_width(300.0));
        ui.end_row();
        ui.label("Request URL");
        ui.add(egui::TextEdit::singleline(&mut s.uploader.request_url).hint_text("https://example.com/upload").desired_width(300.0));
        ui.end_row();
        ui.label("File form name");
        ui.add(egui::TextEdit::singleline(&mut s.uploader.file_form_name).desired_width(120.0));
        ui.end_row();
        ui.label("Link from answer");
        ui.add(egui::TextEdit::singleline(&mut s.uploader.url_template).desired_width(300.0));
        ui.end_row();
    });
    ui.label(
        egui::RichText::new("Use {response} for the whole answer, or {json:data.link} to read a field of a JSON answer.")
            .small()
            .color(pal.weak),
    );
    ui.collapsing("Headers", |ui| kv_list(ui, "headers", &mut s.uploader.headers));
    ui.collapsing("Extra form fields", |ui| kv_list(ui, "args", &mut s.uploader.arguments));
    s.uploader.enabled = !s.uploader.request_url.is_empty();
}

// ------------------------------------------------------------- small helpers

/// A menu row that opens a page; marked while that page is showing.
fn page_row(ui: &mut egui::Ui, pal: Palette, icon: &str, label: &str, current: bool) -> egui::Response {
    if current {
        let w = ui.available_width();
        let top = ui.cursor().min;
        let rect = Rect::from_min_size(top, egui::vec2(w, 30.0));
        ui.painter().rect_filled(rect, CornerRadius::same(4), pal.hover);
        ui.painter().rect_filled(
            Rect::from_min_size(Pos2::new(rect.left(), rect.top() + 7.0), egui::vec2(3.0, 16.0)),
            CornerRadius::same(2),
            pal.accent,
        );
    }
    row(ui, pal, icon, label.trim_end_matches("..."), false)
}

/// A card of the About page: an icon, a title with a line under it, and something on the right.
fn about_card<R>(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, sub: &str, right: impl FnOnce(&mut egui::Ui) -> R) -> R {
    about_card_filled(ui, pal, icon, title, sub, None, right)
}

/// A card whose background fills from the left up to `filled` (0..1), as a download goes.
fn about_card_filled<R>(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, sub: &str, filled: Option<f32>, right: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut out = None;
    let mut under = None;
    let card = egui::Frame::new()
        .fill(pal.tile)
        .stroke(Stroke::new(1.0, pal.sep))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            // A place under the text for the filling bar, drawn once the card's size is known.
            under = Some(ui.painter().add(egui::Shape::Noop));
            ui.set_width(ui.available_width());
            // The right side's width as last drawn, so the text gets all the rest.
            let width_id = ui.scope_id().with(("card-right", title));
            let right_w = ui.ctx().data(|d| d.get_temp::<f32>(width_id)).unwrap_or(120.0);
            let row = ui.horizontal(|ui| {
                // Room for the icon; it's drawn once the card's height is known, in its middle.
                ui.add_space(40.0);
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - right_w - 16.0).max(120.0));
                    ui.label(egui::RichText::new(title).size(14.5));
                    ui.add(egui::Label::new(egui::RichText::new(sub).small().color(pal.weak)).wrap());
                });
                let side = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    out = Some(right(ui));
                });
                let used = side.response.rect.width();
                if (used - right_w).abs() > 1.0 {
                    ui.ctx().data_mut(|d| d.insert_temp(width_id, used));
                    ui.ctx().request_repaint();
                }
            });
            let r = row.response.rect;
            crate::icons::draw(ui.painter(), egui::pos2(r.left() + 12.0, r.center().y), icon, FontId::new(CARD_ICON, egui::FontFamily::Name(ICONS.into())), pal.text);
        });
    if let (Some(f), Some(idx)) = (filled, under) {
        let r = card.response.rect.shrink(1.0);
        let bar = egui::Rect::from_min_max(r.min, egui::pos2(r.left() + r.width() * f.clamp(0.0, 1.0), r.bottom()));
        let round = CornerRadius { nw: 5, sw: 5, ne: if f >= 0.995 { 5 } else { 0 }, se: if f >= 0.995 { 5 } else { 0 } };
        ui.painter().set(idx, egui::Shape::rect_filled(bar, round, pal.accent.linear_multiply(0.22)));
    }
    ui.add_space(6.0);
    out.expect("the card's right side is drawn")
}

/// One setting as a card with an On/Off switch on the right. Returns whether it changed.
fn settings_switch(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, sub: &str, on: &mut bool) -> bool {
    about_card(ui, pal, icon, title, sub, |ui| switch(ui, pal, on).changed())
}

/// A card whose controls sit under its title (a row of buttons, a list of choices).
fn settings_card_below(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, sub: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(pal.tile)
        .stroke(Stroke::new(1.0, pal.sep))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = ui.horizontal(|ui| {
                ui.add_space(40.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(title).size(14.5));
                    ui.add(egui::Label::new(egui::RichText::new(sub).small().color(pal.weak)).wrap());
                });
            });
            let r = head.response.rect;
            crate::icons::draw(ui.painter(), egui::pos2(r.left() + 12.0, r.center().y), icon, FontId::new(CARD_ICON, egui::FontFamily::Name(ICONS.into())), pal.text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(40.0);
                ui.vertical(|ui| body(ui));
            });
        });
    ui.add_space(6.0);
}

/// A card that opens something when clicked (the arrow on the right says so).
fn about_link_card(ui: &mut egui::Ui, pal: Palette, icon: &str, title: &str, sub: &str) -> bool {
    let before = ui.cursor().min;
    about_card(ui, pal, icon, title, sub, |ui| {
        ui.label(egui::RichText::new("\u{E8A7}").family(egui::FontFamily::Name(ICONS.into())).size(14.0).color(pal.weak));
    });
    let rect = egui::Rect::from_min_max(before, egui::pos2(ui.max_rect().right(), ui.cursor().min.y - 6.0));
    let resp = ui.interact(rect, ui.scope_id().with(("about-link", title)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, pal.accent.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    }
    resp.clicked()
}

/// An On/Off switch, as Windows settings have.
fn switch(ui: &mut egui::Ui, pal: Palette, on: &mut bool) -> egui::Response {
    let size = egui::vec2(40.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let r = rect.height() / 2.0;
    let fill = if *on { pal.accent } else { Color32::TRANSPARENT };
    ui.painter().rect(rect, CornerRadius::same(r as u8), fill, Stroke::new(1.0, if *on { pal.accent } else { pal.weak }), egui::StrokeKind::Inside);
    let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), r * 0.6, if *on { pal.bg } else { pal.weak });
    ui.label(if *on { "On" } else { "Off" });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn row(ui: &mut egui::Ui, pal: Palette, icon: &str, label: &str, chevron: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(4), pal.hover);
    }
    crate::icons::line(
        painter,
        rect.left() + 18.0,
        rect.left() + 36.0,
        rect.center().y,
        (icon, FontId::new(16.0, egui::FontFamily::Name(ICONS.into())), pal.icon),
        (label, FontId::proportional(14.0), pal.text),
    );
    if chevron {
        let c = Pos2::new(rect.right() - 12.0, rect.center().y + crate::icons::cap_offset(painter, &FontId::proportional(14.0)));
        let st = Stroke::new(1.4, pal.weak);
        painter.line_segment([c + egui::vec2(-2.5, -4.5), c + egui::vec2(2.0, 0.0)], st);
        painter.line_segment([c + egui::vec2(2.0, 0.0), c + egui::vec2(-2.5, 4.5)], st);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn separator(ui: &mut egui::Ui, pal: Palette) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 11.0), Sense::hover());
    ui.painter().line_segment(
        [Pos2::new(rect.left() + 6.0, rect.center().y), Pos2::new(rect.right() - 8.0, rect.center().y)],
        Stroke::new(1.0, pal.sep),
    );
}

fn elide(text: &str, ui: &egui::Ui, font: &FontId, max: f32) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 4 {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "…";
        let w = ui.painter().layout_no_wrap(t.clone(), font.clone(), Color32::WHITE).size().x;
        if w <= max {
            return t;
        }
    }
    text.to_string()
}

/// Save a picture over a file, in that file's format. Returns the new size in bytes.
fn save_picture(img: &image::RgbaImage, path: &Path) -> Result<u64, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    let result = if ext == "jpg" || ext == "jpeg" {
        image::DynamicImage::ImageRgba8(img.clone()).to_rgb8().save(path)
    } else {
        img.save(path)
    };
    result.map_err(|e| e.to_string())?;
    Ok(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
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

#[allow(dead_code)]
fn _unused(_: Vec2) {}

/// "Bring over your ShareX setup?" with what was found and what to take.
struct ImportPrompt {
    found: crate::sharex_import::Found,
    choices: crate::sharex_import::Choices,
    running: bool,
    /// Asked by itself at start (offers "Don't ask again").
    automatic: bool,
}

/// A picture pinned on top of everything (ShareX "Pin to screen").
struct Pin {
    id: u64,
    img: Arc<image::RgbaImage>,
    tex: egui::TextureHandle,
    scale: f32,
    open: bool,
}

/// A QR code shown for a link or typed text.
struct QrView {
    text: String,
    shown_for: String,
    img: Option<image::RgbaImage>,
    tex: Option<egui::TextureHandle>,
    editable: bool,
}

impl QrView {
    fn new(text: String, editable: bool) -> QrView {
        QrView { text, shown_for: String::from("\u{0}"), img: None, tex: None, editable }
    }
}

/// The text read from a picture, shown for copying.
/// The after-capture window's capture.
struct AfterView {
    img: image::RgbaImage,
    pending: crate::editor::Pending,
    tex: Option<egui::TextureHandle>,
}

/// The after-upload window's file and link.
struct AfterUploadView {
    item: Item,
    url: String,
    tex: Option<egui::TextureHandle>,
}

/// The before-upload window's file.
struct BeforeView {
    item: Item,
    delete: bool,
    tex: Option<egui::TextureHandle>,
}

/// The clipboard upload's preview.
struct ClipView {
    content: tasks::ClipContent,
    tex: Option<egui::TextureHandle>,
}

/// Where uploads go now, in words.
fn self_dest(shared: &Arc<Shared>) -> String {
    let s = shared.settings();
    s.service.short().to_string()
}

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

/// Sharecrab's icon for its windows.
pub fn app_icon() -> egui::IconData {
    let size = 64;
    #[cfg(windows)]
    let rgba = crate::native::icon_rgba(size);
    #[cfg(not(windows))]
    let rgba = vec![0u8; (size * size * 4) as usize];
    egui::IconData { rgba, width: size, height: size }
}

/// A window of this program with exactly this title.
#[cfg(windows)]
fn own_window_by_title(title: &str) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid == std::process::id()).then_some(hwnd as isize)
    }
}

/// How pictures are drawn: smooth, with mipmaps so a picture shown smaller than it is stays
/// clear (no grain or shimmer) instead of skipping pixels.
pub const PICTURE_TEXTURE: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Linear,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

/// Bring one of this program's windows to the front (restored if minimised) and give it the focus.
#[cfg(windows)]
fn raise_window(hwnd: isize) {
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
const UPDATE_TITLE: &str = if cfg!(debug_assertions) { "SharecrabDev update" } else { "Sharecrab update" };

/// Whether a window of its own (a viewport) exists yet, and if not, have it made.
///
/// eframe makes a new window only while it handles the window system's events. While Sharecrab's
/// window sits hidden in the tray, eframe draws from elsewhere, where a new window can't be made,
/// and stops the program instead (this is what happened when an update was found at start-up).
/// So a window that doesn't exist yet is asked for "deferred" (eframe makes those right after the
/// frame, wherever it was drawn from), and drawn the usual way once eframe says it's there.
fn window_made(ctx: &egui::Context, id: egui::ViewportId, builder: egui::ViewportBuilder) -> bool {
    let exists = ctx.input(|i| i.raw.viewports.get(&id).is_some_and(|v| v.inner_rect.is_some()));
    if !exists {
        ctx.show_viewport_deferred(id, builder, |ui, _| ui.ctx().request_repaint_of(egui::ViewportId::ROOT));
        ctx.request_repaint();
    }
    exists
}

/// The size of the icons on cards: one of the sizes Windows' icon font is designed on (as Windows'
/// own settings cards use), so its lines fall on whole pixels.
const CARD_ICON: f32 = 20.0;

/// Windows' icon font is on this computer.
#[cfg(test)]
pub fn icon_font_present() -> bool {
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    dir.join("segmdl2.ttf").exists() || dir.join("SegoeIcons.ttf").exists()
}

/// What "Update silently in the background" does, said on its switch.
const UPDATE_ITSELF_TEXT: &str = "New versions install unseen while Sharecrab waits in the tray: no window, nothing on the screen, games included. Never during a recording or with a Sharecrab window open. It says so the next time you open it. Off: you choose Install now.";

impl App {
    /// This copy installs updates by itself ("Update silently in the background" on, the installed release).
    fn updates_itself(&self) -> bool {
        self.shot.is_none() && self.shared.settings().auto_install_update && crate::updates::can_self_update()
    }

    /// A downloaded update waiting, and Sharecrab updating by itself: installed now if nothing is
    /// going on that it would show on (its window in the tray, no recording, no editor, question or
    /// pinned picture open); otherwise looked at again in a minute.
    fn silent_update(&mut self, ctx: &egui::Context) {
        let Some(v) = self.update_ready.clone() else { return };
        // Started once: the setup is already replacing this copy.
        if self.update_started || !self.updates_itself() || self.update_downloading {
            return;
        }
        #[cfg(windows)]
        {
            let window_open = self.main_hwnd != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.main_hwnd as _) } != 0;
            let busy = window_open
                || self.hidden_frames.is_some()
                || self.recording
                || self.editor.is_some()
                || self.leaving.is_some()
                || self.after_view.is_some()
                || self.before_view.is_some()
                || !self.pins.is_empty();
            // (A game in front is fine: the install shows nothing and Sharecrab starts again hidden.)
            if busy {
                ctx.request_repaint_after(Duration::from_secs(60));
                return;
            }
            // Said the next time the window opens; then the setup replaces this copy and starts
            // the new one in the tray.
            let mut s = self.shared.settings();
            s.update_installed = Some(v.clone());
            s.save();
            if let Ok(mut g) = self.shared.settings.lock() {
                g.update_installed = Some(v.clone());
            }
            if crate::updates::apply_pending(true) {
                self.update_started = true;
                crate::applog::line(&format!("Updating by itself to {v}"));
                crate::native::ask_to_exit();
            } else {
                self.update_ready = None;
            }
        }
        #[cfg(not(windows))]
        let _ = (v, ctx);
    }

    /// Once the window is open after an update: "Sharecrab is updated", with an OK.
    fn installed_window(&mut self, ctx: &egui::Context, pal: Palette) {
        if self.installed_note.is_none() && self.shot.is_none() && self.hidden_frames.is_none() {
            #[cfg(windows)]
            let open = self.main_hwnd != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.main_hwnd as _) } != 0;
            #[cfg(not(windows))]
            let open = true;
            if open {
                let mut s = self.shared.settings();
                if let Some(v) = s.update_installed.take() {
                    s.save();
                    if let Ok(mut g) = self.shared.settings.lock() {
                        g.update_installed = None;
                    }
                    self.installed_note = Some(v);
                }
            }
        }
        let Some(v) = self.installed_note.clone() else { return };
        let text = format!("Sharecrab is updated to version {v}. Your settings and pictures are kept.");
        let (picked, away) = ask_modal(ctx, "update-installed", pal, 420.0, |ui| {
            ask_head(ui, pal, "\u{E930}", "Sharecrab is up to date", &text);
            ui.add_space(14.0);
            ask_buttons(ui, &[("See what's new", false), ("OK", true)])
        });
        if picked == Some(0) {
            let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
            tasks::open_url(&format!("{repo}/releases"));
        }
        if picked.is_some() || away {
            self.installed_note = None;
        }
    }
}
