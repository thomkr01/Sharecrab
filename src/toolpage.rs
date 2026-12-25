//! The Image and file tools page: pick a tool, pick files (from the gallery or the disk), run.
//! The work happens on a background thread; results are saved as new files beside the originals.
//! The page is made of the same cards as Settings.

use crate::colorpick::{from_hsva, to_hsva};
use crate::icons::{geo::*, *};
use crate::imgtools as it;
use crate::settings::Settings;
use crate::style::*;
use crate::thumbs::Thumbs;
use crate::ui::{action_row, ask, card_below, card_box, card_head, card_switch, file_line, human_size, preview, App, Picking};
use gpui::{canvas, div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App as Cx, Context, Div, ElementId, MouseButton, Window};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Resize,
    Thumbnail,
    Convert,
    Combine,
    Split,
    Watermark,
    Effects,
    Beautify,
    Compare,
    Icon,
    Metadata,
    Strip,
    Hash,
    FolderList,
    VideoTrim,
    VideoGif,
    VideoSheet,
    GifTrim,
    Clipboard,
    Window,
    Background,
    Network,
    Colour,
    Shorten,
    VideoConvert,
    Borderless,
}

/// The tools that work on this system.
fn here() -> impl ExactSizeIterator<Item = Tool> {
    Tool::ALL.into_iter().filter(|t| crate::sys::shows(t.label())).collect::<Vec<_>>().into_iter()
}

impl Tool {
    pub const ALL: [Tool; 26] = [
        Tool::Resize,
        Tool::Thumbnail,
        Tool::Convert,
        Tool::Combine,
        Tool::Split,
        Tool::Watermark,
        Tool::Effects,
        Tool::Beautify,
        Tool::Compare,
        Tool::Icon,
        Tool::Metadata,
        Tool::Strip,
        Tool::Hash,
        Tool::FolderList,
        Tool::VideoTrim,
        Tool::VideoGif,
        Tool::VideoSheet,
        Tool::GifTrim,
        Tool::Clipboard,
        Tool::Window,
        Tool::Background,
        Tool::Network,
        Tool::Colour,
        Tool::Shorten,
        Tool::VideoConvert,
        Tool::Borderless,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Resize => "Resize pictures",
            Tool::Thumbnail => "Make thumbnails",
            Tool::Convert => "Convert pictures",
            Tool::Combine => "Combine pictures",
            Tool::Split => "Split a picture",
            Tool::Watermark => "Add a watermark",
            Tool::Effects => "Picture effects",
            Tool::Beautify => "Beautify (background, corners, shadow)",
            Tool::Compare => "Compare two pictures",
            Tool::Icon => "Make an icon (.ico)",
            Tool::Metadata => "Show a file's details",
            Tool::Strip => "Remove personal details (metadata)",
            Tool::Hash => "Check a file's fingerprint (hash)",
            Tool::FolderList => "List a folder's contents",
            Tool::VideoTrim => "Trim a video (no quality lost)",
            Tool::VideoGif => "Make a GIF from a video",
            Tool::VideoSheet => "Pictures from across a video (sheet)",
            Tool::GifTrim => "Trim a GIF",
            Tool::Clipboard => "Clipboard viewer",
            Tool::Window => "Window inspector",
            Tool::Background => "Remove the background",
            Tool::Network => "Network monitor",
            Tool::Colour => "Colour picker",
            Tool::Shorten => "Shorten a link",
            Tool::VideoConvert => "Convert a video",
            Tool::Borderless => "Borderless windows",
        }
    }

    pub(crate) fn one_file(self) -> bool {
        matches!(self, Tool::Metadata | Tool::Hash | Tool::VideoTrim | Tool::VideoGif | Tool::VideoSheet | Tool::GifTrim | Tool::VideoConvert)
    }

    /// The endings of the files it takes; none: any file.
    pub(crate) fn takes(self) -> &'static [&'static str] {
        if self.video() {
            &crate::videothumb::EXTENSIONS
        } else if self == Tool::GifTrim {
            &["gif"]
        } else if self.one_file() {
            &[]
        } else if self == Tool::Strip {
            it::STRIPPED
        } else {
            it::PICTURES_AND_GIFS
        }
    }

    /// Whether it can work on this file (or folder).
    fn fits(self, file: &Path) -> bool {
        let takes = self.takes();
        file.is_dir() == (self == Tool::FolderList) && (self == Tool::FolderList || takes.is_empty() || file.extension().is_some_and(|e| takes.iter().any(|t| e.eq_ignore_ascii_case(t))))
    }

    /// What it works on, as in "Pick a video".
    pub(crate) fn takes_name(self) -> &'static str {
        if self.video() {
            "a video"
        } else if self == Tool::GifTrim {
            "a GIF"
        } else if self == Tool::FolderList {
            "a folder"
        } else if self.one_file() {
            "a file"
        } else {
            "pictures"
        }
    }

    fn icon(self) -> &'static str {
        if self.video() || self == Tool::GifTrim {
            "\u{E714}"
        } else if matches!(self, Tool::Metadata | Tool::Hash | Tool::FolderList) {
            "\u{E8A5}"
        } else if self.no_files() {
            "\u{E90F}"
        } else {
            "\u{EB9F}"
        }
    }

    /// One line on what it does.
    fn about(self) -> &'static str {
        match self {
            Tool::Resize => "Saves copies in another size.",
            Tool::Thumbnail => "Saves small copies of pictures.",
            Tool::Convert => "Saves copies as PNG, JPG, WebP, BMP or GIF.",
            Tool::Combine => "Joins pictures into one.",
            Tool::Split => "Cuts a picture into equal parts.",
            Tool::Watermark => "Writes your text on copies of pictures.",
            Tool::Effects => "Saves copies with an effect on them.",
            Tool::Beautify => "Puts a picture on a background with round corners and a shadow.",
            Tool::Compare => "Shows where two pictures differ. Choose two of the same size.",
            Tool::Icon => "Saves a picture as a Windows icon.",
            Tool::Metadata => "Shows what a file says about itself.",
            Tool::Strip => "Saves copies without the hidden details of a picture.",
            Tool::Hash => "Shows a file's fingerprint and checks it against one you have.",
            Tool::FolderList => "Writes out what a folder holds.",
            Tool::VideoTrim => "Keeps one part of a video, without making it again.",
            Tool::VideoGif => "Saves a part of a video as a GIF.",
            Tool::VideoSheet => "Puts pictures from across a video on one sheet.",
            Tool::GifTrim => "Keeps one part of a GIF.",
            Tool::Clipboard => "Shows what is on the clipboard.",
            Tool::Window => "Shows the facts of a window.",
            Tool::Background => "Cuts the subject out of a picture.",
            Tool::Network => "Watches how your network answers.",
            Tool::Colour => "Picks a colour and shows its values.",
            Tool::Shorten => "Makes a long link short.",
            Tool::VideoConvert if cfg!(not(windows)) => "Saves a copy as MP4, GIF, WebP, PNG, WebM or AV1.",
            Tool::VideoConvert => "Saves a copy as MP4, WMV, GIF, WebP, PNG, WebM or AV1.",
            Tool::Borderless => "Takes the title bar and edges off a window.",
        }
    }

    /// What the button that does it says.
    fn verb(self) -> &'static str {
        match self {
            Tool::Resize => "Resize",
            Tool::Thumbnail => "Make thumbnails",
            Tool::Convert | Tool::VideoConvert => "Convert",
            Tool::Combine => "Combine",
            Tool::Split => "Split",
            Tool::Watermark => "Add watermark",
            Tool::Effects => "Apply effect",
            Tool::Beautify => "Beautify",
            Tool::Compare => "Compare",
            Tool::Icon => "Make icon",
            Tool::Metadata => "Show details",
            Tool::Strip => "Remove details",
            Tool::Hash => "Check fingerprint",
            Tool::FolderList => "List contents",
            Tool::VideoTrim | Tool::GifTrim => "Trim",
            Tool::VideoGif => "Make GIF",
            Tool::VideoSheet => "Make sheet",
            Tool::Clipboard => "Show clipboard",
            Tool::Window => "Inspect",
            Tool::Background => "Remove background",
            Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless => "Run",
        }
    }

    /// Works without choosing files.
    fn no_files(self) -> bool {
        matches!(self, Tool::Clipboard | Tool::Window | Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless)
    }

    fn video(self) -> bool {
        matches!(self, Tool::VideoTrim | Tool::VideoGif | Tool::VideoSheet | Tool::VideoConvert)
    }
}

#[derive(Default)]
struct Outcome {
    running: bool,
    /// How far a video is, and whether it's to stop.
    look: crate::movie::Look,
    files: Vec<PathBuf>,
    /// The size of each result's original, when each file gave one result.
    before: Vec<u64>,
    /// The size of each result.
    sizes: Vec<u64>,
    /// Just made: small pictures of a file that had the same name are let go.
    fresh: bool,
    text: String,
    error: Option<String>,
}

impl Outcome {
    /// A file that was made, and what's said about it.
    fn made(&mut self, made: Result<(PathBuf, String), String>) -> Result<(), String> {
        let (file, text) = made?;
        self.files.push(file);
        self.text = text;
        Ok(())
    }
}

pub struct ToolPage {
    pub tool: Tool,
    files: Vec<PathBuf>,
    /// The gallery in place of the page, to pick from.
    pub picking: Option<Picking>,
    /// Size and measures of the files shown, and the kind of file a part of a video is saved as, read once.
    known: std::collections::HashMap<PathBuf, (u64, Option<(u32, u32)>, &'static str)>,
    w: u32,
    h: u32,
    /// The width of thumbnails.
    small: u32,
    format: &'static str,
    vertical: bool,
    gap: u32,
    cols: u32,
    rows: u32,
    text: String,
    size: f32,
    opacity: f32,
    effect: it::Effect,
    strength: f32,
    pad: u32,
    radius: f32,
    colours: [[u8; 3]; 2],
    expected: String,
    /// Seconds: from, to (0 = the end); and frames a second for GIFs.
    from: f64,
    to: f64,
    fps: f64,
    /// Window inspector: the window in front a few seconds after Run (else every window).
    later: bool,
    /// Background remover: the model and the graphics card.
    model: (String, bool),
    /// Network monitor: the places, one per line, and the running monitor.
    hosts: String,
    net: crate::netmon::Monitor,
    /// Colour picker and link shortener.
    colour: Color32,
    link: String,
    /// Borderless windows: the windows (handle, title, program), when listed, and a problem.
    wins: Vec<(isize, String, String)>,
    wins_at: Option<std::time::Instant>,
    wins_note: Option<String>,
    /// Video converter: format and quality (indexes), width, sound, and ffmpeg when needed.
    vformat: usize,
    vquality: usize,
    vwidth: u32,
    sound: bool,
    ffmpeg: Option<PathBuf>,
    done: Arc<Mutex<Outcome>>,
}

impl Default for ToolPage {
    fn default() -> Self {
        ToolPage {
            tool: Tool::Resize,
            files: Vec::new(),
            picking: None,
            known: Default::default(),
            w: 1280,
            h: 0,
            small: SMALL_WIDTH,
            format: "png",
            vertical: true,
            gap: 0,
            cols: 2,
            rows: 2,
            text: "Sharecrab".into(),
            size: 28.0,
            opacity: 0.7,
            effect: it::Effect::Grey,
            strength: 30.0,
            pad: 60,
            radius: 14.0,
            colours: [[94, 60, 190], [40, 150, 210]],
            expected: String::new(),
            from: 0.0,
            to: 0.0,
            fps: 15.0,
            later: true,
            model: (String::new(), true),
            hosts: String::new(),
            net: Default::default(),
            colour: pal().accent,
            link: String::new(),
            wins: Vec::new(),
            wins_at: None,
            wins_note: None,
            vformat: crate::convert::Format::ALL.iter().position(|f| *f == crate::convert::Format::USUAL).unwrap_or(0),
            vquality: 2,
            vwidth: 0,
            sound: true,
            ffmpeg: None,
            done: Arc::default(),
        }
    }
}

impl ToolPage {
    /// The page: the chosen tool, its files, its choices, the button and the results.
    pub fn show(&mut self, s: &Settings, wake: &Wake, thumbs: &mut Thumbs, window: &mut Window, cx: &mut Context<App>) -> AnyElement {
        // The page itself is up: a picker left open for another tool is gone.
        self.picking = None;
        let mut page = col().w_full().child(self.tool_card(cx));
        let live = matches!(self.tool, Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless);
        if !live && !self.tool.no_files() {
            page = page.child(self.file_card(thumbs, window.scale_factor(), cx));
        }
        page = page.children(self.options(s, wake, cx));
        if let Some(live) = self.live(wake, cx) {
            page = page.child(card_box().child(live));
        }
        if matches!(self.tool, Tool::Network | Tool::Colour | Tool::Borderless) {
            return page.into_any_element();
        }
        let Ok(mut d) = self.done.lock() else { return page.into_any_element() };
        if std::mem::take(&mut d.fresh) {
            d.files.iter().for_each(|f| thumbs.forget(&f.to_string_lossy(), cx));
        }
        // (Shorten has its own button.)
        if self.tool != Tool::Shorten {
            let w = wake.clone();
            let go = act(cx, move |t| t.run(w.clone()));
            let ready = !d.running && (!self.files.is_empty() || self.tool.no_files());
            let button = btn(self.tool.verb()).id("run-tool").main().size(110.0, 32.0).enabled(ready).click(go);
            page = page.child(action_row(button, self.saves()));
        }
        if d.running {
            let head = |says: &str| card_head("\u{E895}", "Working\u{2026}", says);
            page = page.child(match d.look.says() {
                Some(says) => {
                    let look = d.look.clone();
                    card_box().child(row().gap(px(CARD_GAP)).child(head(&says)).child(btn("Cancel").id("stop-look").click(move |_, _| look.stop())))
                }
                None => card_box().child(head(self.tool.about())),
            });
        }
        if let Some(e) = &d.error {
            page = page.child(card_box().child(row().gap(px(CARD_GAP)).child(icon("\u{E783}", 20.0, pal().red)).child(text(e.clone()).text_color(pal().red))));
        }
        if !d.running && (!d.files.is_empty() || !d.text.is_empty()) {
            page = page.child(result_card(&d, thumbs, window.scale_factor()));
        }
        page.into_any_element()
    }

    /// The tool in use, and the list to change it.
    fn tool_card(&self, cx: &Context<App>) -> Div {
        let which = dropdown(
            "which-tool",
            here().map(Tool::label),
            here().position(|t| t == self.tool),
            put(cx, |t, i: usize| {
                t.set_tool(here().nth(i).unwrap_or(t.tool));
            }),
        )
        .says("Change tool")
        .width(130.0);
        card_box().child(row().gap(px(CARD_GAP)).child(card_head(self.tool.icon(), self.tool.label(), self.tool.about())).child(which))
    }

    /// Another tool; what the last one made goes from the page, and the files that it can't work on.
    pub fn set_tool(&mut self, tool: Tool) {
        if self.tool == tool {
            return;
        }
        self.tool = tool;
        // (Those tools have none, and the files wait for the next one.)
        if !tool.no_files() {
            self.files.retain(|f| tool.fits(f));
            self.keep_one();
        }
        if let Ok(mut d) = self.done.lock() {
            if !d.running {
                *d = Outcome::default();
            }
        }
    }

    /// The chosen files, and the two ways to choose: from the gallery and from the disk.
    fn file_card(&mut self, thumbs: &mut Thumbs, scale: f32, cx: &mut Context<App>) -> Div {
        let tool = self.tool;
        let folder = tool == Tool::FolderList;
        let pick = (!folder).then(|| {
            btn("Pick from gallery").click(act(cx, ToolPage::pick))
        });
        let buttons = row().flex_none().children(pick).child(self.choose(cx));
        match self.files.len() {
            0 => {
                let title = if folder { "No folder chosen" } else if tool.one_file() { "No file chosen" } else { "No files chosen" };
                let sub = if folder { "Choose one, or drop it on the window." } else { "Or drop them on the window." };
                card_box().child(wrap().gap(px(CARD_GAP)).child(card_head(tool.icon(), title, sub).min_w(px(200.0))).child(buttons))
            }
            1 => {
                let file = self.files[0].clone();
                let facts = self.facts(&file, thumbs);
                let picture = preview(thumbs, &file, 132.0, 74.0, scale, tool.icon());
                let drop = btn("\u{2715}").id("drop-file").tip("Take it away").click(act(cx, |t| t.set_files(Vec::new())));
                card_box().child(file_line(picture, file_name(&file), facts, buttons.child(drop)))
            }
            n => {
                let mut card = card_box().child(row().gap(px(CARD_GAP)).child(card_head(tool.icon(), &format!("{n} files"), "In the order they're listed.")).child(buttons));
                for (i, file) in self.files.clone().into_iter().take(PICTURED).enumerate() {
                    let facts = self.facts(&file, thumbs);
                    let picture = preview(thumbs, &file, 56.0, 32.0, scale, tool.icon());
                    let name = div().flex_1().min_w_0().truncate().child(file_name(&file));
                    let drop = btn("\u{2715}").id(("drop-file", i)).small().tip("Take it away").click(act(cx, move |t| {
                        if i < t.files.len() {
                            t.files.remove(i);
                        }
                    }));
                    card = card.child(row().mt(px(SPACE_S)).gap(px(SPACE_XL)).child(picture).child(name).child(small(facts).flex_none()).child(drop));
                }
                card.children((n > PICTURED).then(|| small(format!("\u{2026} and {} more", n - PICTURED)).mt(px(CARD_ROUND))))
            }
        }
    }

    /// "1:24 · 1920 × 1080 · 38.2 MB", as far as known.
    fn facts(&mut self, file: &Path, thumbs: &Thumbs) -> String {
        if file.is_dir() {
            return file.display().to_string();
        }
        let (bytes, size, _) = *self.known.entry(file.to_path_buf()).or_insert_with(|| (std::fs::metadata(file).map(|m| m.len()).unwrap_or(0), it::size(file), crate::matroska::part_ext(file)));
        let video = thumbs.facts(&file.to_string_lossy());
        let size = video.map(|v| (v.width, v.height)).or(size);
        let parts = [video.filter(|v| v.seconds > 0.0).map(|v| v.length()), size.map(|(w, h)| format!("{w} \u{00D7} {h}")), Some(human_size(bytes))];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" \u{00B7} ")
    }

    /// What the button is about to save.
    fn saves(&self) -> Option<String> {
        let first = self.files.first()?;
        let (what, ext) = match self.tool {
            Tool::VideoConvert => ("converted", crate::convert::Format::ALL.get(self.vformat)?.ext()),
            Tool::VideoTrim => ("trimmed", self.known.get(first)?.2),
            Tool::VideoGif => ("GIF", "gif"),
            Tool::VideoSheet => ("sheet", "png"),
            Tool::GifTrim => ("trimmed", "gif"),
            Tool::Metadata | Tool::Hash | Tool::FolderList | Tool::Compare | Tool::Clipboard | Tool::Window => return None,
            _ => return Some("Saves new files beside the originals.".into()),
        };
        Some(format!("Saves \u{201C}{}\u{201D} beside the original.", file_name(&it::beside(first, what, ext))))
    }

    /// The button that asks for the files (or the folder) on the disk.
    fn choose(&self, cx: &Context<App>) -> Btn {
        let tool = self.tool;
        if tool == Tool::FolderList {
            return btn("Choose a folder…").click(App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, _| app.tool_page.set_files(vec![d]))));
        }
        btn("Choose files…").click(App::on(cx, move |_, _, cx| {
            let question = move || {
                let d = rfd::FileDialog::new();
                let takes = tool.takes();
                let kind = if tool.video() { "Videos" } else if tool == Tool::GifTrim { "GIFs" } else { "Pictures" };
                let d = if takes.is_empty() { d } else { d.add_filter(kind, &crate::sys::files::kinds(takes)) };
                if tool.one_file() { d.pick_file().map(|f| vec![f]) } else { d.pick_files() }
            };
            ask(cx, question, |app, f, _| app.tool_page.set_files(f));
        }))
    }

    /// What tools show that work here and now instead of with Run (the link shortener has both).
    fn live(&mut self, wake: &Wake, cx: &mut Context<App>) -> Option<Div> {
        let page = col().w_full().items_start();
        Some(match self.tool {
            Tool::Network => {
                if self.hosts.is_empty() {
                    let router = crate::ping::router().map(|r| format!("Your router = {r}\n")).unwrap_or_default();
                    self.hosts = format!("{router}Cloudflare = 1.1.1.1\nGoogle = 8.8.8.8");
                }
                let w = wake.clone();
                let button = if self.net.running() { btn("Stop").click(act(cx, |t| t.net.stop())) } else { btn("Start").click(act(cx, move |t| t.net.start(&t.hosts, w.clone()))) };
                let list = self.net.watches.lock().map(|w| w.clone()).unwrap_or_default();
                page.child(text("Places to watch, one per line (name = address):"))
                    .child(field("hosts", self.hosts.clone(), put(cx, |t, v| t.hosts = v)).rows(3, usize::MAX).width(380.0))
                    .child(button)
                    .children(list.into_iter().map(watched))
            }
            Tool::Colour => {
                let [r, g, b, _] = self.colour.to_srgba_unmultiplied();
                let [h, sat, v, _] = to_hsva(self.colour);
                let hex = format!("#{r:02X}{g:02X}{b:02X}");
                let ways = [hex.clone(), format!("rgb({r}, {g}, {b})"), format!("hsv({:.0}, {:.0}%, {:.0}%)", h * 360.0, sat * 100.0, v * 100.0)];
                let typed = put(cx, |t, hex: String| {
                    let hex = hex.trim().trim_start_matches('#');
                    if let Some(v) = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6) {
                        t.colour = Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                    }
                });
                let ways = ways.into_iter().enumerate().map(|(i, way)| row().child(mono().child(way.clone())).child(btn("Copy").id(("copy", i)).small().click(move |_, _| { crate::tasks::copy_text(&way); })));
                let pick = crate::sys::offers(crate::settings::Action::ColorPicker).then(|| btn("Pick a colour from the screen").click(|_, _| {
                    crate::native::run(crate::settings::Action::ColorPicker, true);
                }));
                let beside = col().items_start().children(ways).child(row().child(text("Type a colour")).child(field("hex", hex, typed).width(90.0))).children(pick);
                page.child(wrap().items_start().child(picker("colour", self.colour, put(cx, |t, c| t.colour = c))).child(beside))
            }
            Tool::Borderless => {
                // The list follows the windows that open and close.
                if self.wins_at.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0) {
                    self.wins = crate::native::other_windows();
                    self.wins_at = Some(std::time::Instant::now());
                    cx.spawn(async move |app, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(2100)).await;
                        let _ = app.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
                let rows: Vec<_> = self
                    .wins
                    .iter()
                    .enumerate()
                    .map(|(i, (hw, title, process))| {
                        let (hw, id) = (*hw, *hw as usize);
                        let shown: String = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "\u{2026}" } else { title.clone() };
                        let on = crate::native::is_borderless(hw);
                        let border = act(cx, move |t| {
                            if let Err(e) = crate::native::set_borderless(hw, !on) {
                                t.wins_note = Some(e);
                            }
                        });
                        let top = put(cx, move |t, top| {
                            if let Err(e) = crate::native::set_on_top(hw, top) {
                                t.wins_note = Some(e);
                            }
                        });
                        row()
                            .gap(px(SPACE_XL))
                            .px(px(SPACE_XS))
                            .py(px(3.0))
                            .bg(if i % 2 == 1 { pal().tile } else { Color32::TRANSPARENT })
                            .child(row().id(("window", id)).flex_1().min_w_0().child(div().min_w_0().truncate().child(shown)).children((!process.is_empty()).then(|| small(process.clone()).flex_none())).tip(title.clone()))
                            .child(row().flex_none().w(px(150.0)).child(btn(if on { "Put the border back" } else { "Make borderless" }).id(("border", id)).click(border)))
                            .children(crate::sys::offers(crate::settings::Action::TopMost).then(|| check(("top", id), crate::native::is_on_top(hw), "Keep on top", top)))
                    })
                    .collect();
                page.child(text("Borderless fills the window's monitor without its title bar and edges (good for games and videos in a window); Put the border back returns it exactly as it was."))
                    .child(scroll("borderless-list", div().flex().flex_col().children(rows)).most(420.0))
                    .children(self.wins_note.clone().map(|e| text(e).text_color(pal().red)))
                    .child(small("The hotkey \"Make the active window borderless\" does the same for the window in front."))
            }
            Tool::Shorten => {
                let w = wake.clone();
                let shorten = act(cx, move |t| {
                    let (link, done, wake) = (t.link.trim().to_string(), t.done.clone(), w.clone());
                    std::thread::spawn(move || {
                        let mut out = Outcome::default();
                        match crate::extras::shorten(&link) {
                            Ok(s) => {
                                let copied = crate::tasks::copy_text(&s);
                                out.text = if copied { format!("{s}\n(copied)") } else { s };
                            }
                            Err(e) => out.error = Some(e),
                        }
                        if let Ok(mut d) = done.lock() {
                            *d = out;
                        }
                        wake.wake();
                    });
                });
                let link = field("link", self.link.clone(), put(cx, |t, v| t.link = v)).hint("https://\u{2026}").width(380.0);
                page.child(wrap().child(link).child(btn("Shorten").enabled(self.link.trim().starts_with("http")).click(shorten)))
            }
            _ => return None,
        })
    }

    /// The tool's own choices, each group in a card.
    fn options(&mut self, s: &Settings, wake: &Wake, cx: &mut Context<App>) -> Vec<Div> {
        if self.tool == Tool::VideoConvert {
            return self.video_cards(s, wake, cx);
        }
        let (title, sub) = match self.tool {
            Tool::Background => ("Model", "The file that finds the subject."),
            Tool::Resize | Tool::Thumbnail => ("Size", "0 keeps the shape."),
            Tool::Convert => ("Format", "What the copies are saved as."),
            Tool::Combine => ("Layout", "How the pictures are joined."),
            Tool::Split | Tool::VideoSheet => ("Grid", "How many across and down."),
            Tool::Watermark => ("Text", "What to write, how large and how strong."),
            Tool::Effects => ("Effect", "What to do to the pictures."),
            Tool::Beautify => ("Look", "The room around the picture, its corners and the background colours."),
            Tool::Hash => ("Expected fingerprint", "Optional: paste one to check the file against it."),
            Tool::VideoTrim | Tool::GifTrim => ("Part to keep", "In seconds."),
            Tool::VideoGif => ("Part and size", "Width 0 keeps the size."),
            Tool::Window => ("What to look at", "One window, or all of them."),
            _ => return Vec::new(),
        };
        let icon = self.tool.icon();
        self.choices(s, cx).map(|body| card_below(icon, title, sub, body)).into_iter().collect()
    }

    /// The video converter's cards: format and quality, size and part, sound or pictures a second.
    fn video_cards(&mut self, s: &Settings, wake: &Wake, cx: &mut Context<App>) -> Vec<Div> {
        use crate::convert::{Format, QUALITY};
        let cx = &*cx;
        let f = Format::ALL[self.vformat];
        if f == Format::Av1 {
            // (Also when the graphics card makes it: it may refuse this video.)
            self.ffmpeg = crate::convert::find_ffmpeg(&s.ffmpeg_path);
        }
        let w = wake.clone();
        let note = (f.needs_ffmpeg(move || w.wake()) == Some(true)).then(|| match &self.ffmpeg {
            Some(p) => small(format!("Made with ffmpeg: {}", p.display())).text_color(pal().text),
            None => text("This graphics card can't make AV1, so it needs ffmpeg, and none was found (Settings \u{203A} Screen recording).").text_color(pal().red),
        });
        let which = dropdown("video-format", Format::ALL.iter().map(|f| f.label()), Some(self.vformat), put(cx, |t, i| t.vformat = i)).width(220.0);
        let quality = (!f.animation()).then(|| wrap().children(QUALITY.iter().enumerate().map(|(i, q)| btn(q.0).choice(self.vquality == i).click(act(cx, move |t| t.vquality = i)))));
        let sub = if f.animation() { "GIF, WebP and PNG are moving pictures, without sound." } else { "Higher quality makes a bigger file." };
        let under = col().children(quality).children(note);
        let format = card_box()
            .child(row().gap(px(CARD_GAP)).child(card_head("\u{E8B9}", "Format and quality", sub)).child(which))
            .child(div().mt(px(CARD_ROUND)).pl(px(CARD_INDENT)).child(under));
        let (from, to) = (self.from, self.to);
        let width = wrap().child(text("Width")).child(num("vwidth", self.vwidth as f64, 0.0..=8192.0, put(cx, |t, v: f64| t.vwidth = v as u32)).boxed());
        let size = card_below("\u{E740}", "Size and part", "Width 0 keeps the size. Times are in seconds.", span(width, from, to, cx));
        let last = if f.animation() {
            card_below("\u{E916}", "Pictures a second", "More makes it smoother and bigger.", wrap().child(num("fps", self.fps, 1.0..=60.0, put(cx, |t, v| t.fps = v)).tenths().boxed()))
        } else {
            card_switch("sound", "\u{E767}", "Sound", "Keep the video's sound.", self.sound, put(cx, |t, v| t.sound = v))
        };
        vec![format, size, last]
    }

    /// The controls of the other tools.
    fn choices(&mut self, s: &Settings, cx: &mut Context<App>) -> Option<Div> {
        let cx = &*cx;
        let line = wrap();
        let whole = |id: &'static str, v: u32, range: std::ops::RangeInclusive<f64>, at: fn(&mut ToolPage) -> &mut u32| num(id, v as f64, range, put(cx, move |t, v: f64| *at(t) = v as u32)).boxed();
        let (from, to) = (self.from, self.to);
        let rate = self.fps;
        let fps = |most: f64| num("fps", rate, 1.0..=most, put(cx, |t, v| t.fps = v)).tenths().boxed();
        Some(match self.tool {
            Tool::Background => {
                const GPU: &str = "Use the graphics card";
                self.model = (s.bg_model.trim().to_string(), s.bg_gpu);
                let choose = App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().add_filter("Model", &crate::sys::files::kinds(&["onnx"])).pick_file(), |app, f, cx| app.edit(cx, |s| s.bg_model = f.display().to_string())));
                let model = line
                    .child(text("Model"))
                    .child(field("model", s.bg_model.clone(), App::put(cx, |s, v| s.bg_model = v)).hint("an .onnx file").width(300.0))
                    .child(btn("Choose\u{2026}").click(choose))
                    .children(crate::sys::shows(GPU).then(|| check("gpu", s.bg_gpu, GPU, App::put(cx, |s, v| s.bg_gpu = v))));
                let model = {
                    let download = App::on(cx, |_, _, cx| {
                        crate::ui::in_background(cx, || Some(crate::bgremove::download_small()), |app, got, cx| match got {
                            Ok(p) => app.edit(cx, |s| s.bg_model = p.display().to_string()),
                            Err(e) => {
                                if let Ok(mut d) = app.tool_page.done.lock() {
                                    d.error = Some(format!("Couldn't download the model: {e}"));
                                }
                            }
                        })
                    });
                    let says = small("Like ShareX, it runs a model you choose. A small free one (U\u{00B2}-Netp, 4.6 MB):").text_color(pal().text);
                    col().child(model).child(wrap().child(says).child(btn("Download it").small().click(download)))
                };
                model
            }
            Tool::Resize | Tool::Thumbnail => line
                .child(text("Width"))
                .child(if self.tool == Tool::Thumbnail { whole("small-width", self.small, 0.0..=20_000.0, |t| &mut t.small) } else { whole("width", self.w, 0.0..=20_000.0, |t| &mut t.w) })
                .child(text("Height"))
                .child(whole("height", self.h, 0.0..=20_000.0, |t| &mut t.h)),
            Tool::Convert => line.children(["png", "jpg", "webp", "bmp", "gif"].map(|f| btn(f.to_uppercase()).choice(self.format == f).click(act(cx, move |t| t.format = f)))),
            Tool::Combine => line
                .child(btn("Below each other").choice(self.vertical).click(act(cx, |t| t.vertical = true)))
                .child(btn("Side by side").choice(!self.vertical).click(act(cx, |t| t.vertical = false)))
                .child(text("Gap"))
                .child(whole("gap", self.gap, 0.0..=500.0, |t| &mut t.gap)),
            Tool::Split | Tool::VideoSheet => {
                let most = if self.tool == Tool::Split { 50.0 } else { 10.0 };
                line.child(text("Columns")).child(whole("cols", self.cols, 1.0..=most, |t| &mut t.cols)).child(text("Rows")).child(whole("rows", self.rows, 1.0..=most, |t| &mut t.rows))
            }
            Tool::Watermark => line
                .child(text("Text"))
                .child(field("text", self.text.clone(), put(cx, |t, v| t.text = v)).width(280.0))
                .child(text("Size"))
                .child(num("size", self.size as f64, 8.0..=300.0, put(cx, |t, v| t.size = v as f32)).tenths().boxed())
                .child(num("opacity", self.opacity as f64, 0.1..=1.0, put(cx, |t, v| t.opacity = v as f32)).step(0.01).fmt(|v| format!("{v:.2}")).slider(100.0))
                .child(text("strength")),
            Tool::Effects => line
                .child(dropdown("which-effect", it::Effect::ALL.map(it::Effect::label), it::Effect::ALL.iter().position(|e| *e == self.effect), put(cx, |t, i: usize| t.effect = it::Effect::ALL[i])).width(180.0))
                .when(self.effect.has_strength(), |d| d.child(num("strength", self.strength as f64, -100.0..=100.0, put(cx, |t, v| t.strength = v as f32)).tenths().slider(100.0)).child(text("strength"))),
            Tool::Beautify => line
                .child(text("Space around"))
                .child(whole("pad", self.pad, 0.0..=400.0, |t| &mut t.pad))
                .child(text("Corners"))
                .child(num("radius", self.radius as f64, 0.0..=200.0, put(cx, |t, v| t.radius = v as f32)).tenths().boxed())
                .children(self.colours.iter().enumerate().map(|(i, [r, g, b])| {
                    let c = Color32::from_rgb(*r, *g, *b);
                    let set = put(cx, move |t, c: Color32| t.colours[i] = [c.r(), c.g(), c.b()]);
                    let face = div().w(px(40.0)).h(px(18.0)).rounded(px(3.0)).bg(c).border_1().border_color(pal().button).cursor_pointer();
                    popup(("colour", i), face, move |_, _| picker("pick", c, set).into_any_element())
                })),
            Tool::Hash => line.child(field("expected", self.expected.clone(), put(cx, |t, v| t.expected = v)).width(280.0)),
            Tool::VideoTrim | Tool::GifTrim => span(line, from, to, cx),
            Tool::VideoGif => span(line, from, to, cx).child(text("Frames a second")).child(fps(50.0)).child(text("Width (0 = as it is)")).child(whole("width", self.w, 0.0..=4000.0, |t| &mut t.w)),
            Tool::Window => line
                .child(btn("The window in front 3 seconds after Inspect").choice(self.later).click(act(cx, |t| t.later = true)))
                .child(btn("Every window on screen").choice(!self.later).click(act(cx, |t| t.later = false))),
            _ => return None,
        })
    }

    /// Files let go on the page. Returns what to say when the tool can't work on some: those are left out.
    #[must_use]
    pub fn add_files(&mut self, mut files: Vec<PathBuf>) -> Option<String> {
        let given = files.len();
        if !self.tool.no_files() {
            files.retain(|f| self.tool.fits(f));
        }
        let left_out = files.len() < given;
        if !files.is_empty() {
            if self.tool.one_file() {
                self.files.clear();
            }
            self.files.extend(files);
            self.picking = None;
            self.keep_one();
        }
        left_out.then(|| format!("This tool works on {}: what doesn't fit was left out.", self.tool.takes_name()))
    }

    /// The files to work on, in place of those chosen before.
    pub fn set_files(&mut self, files: Vec<PathBuf>) {
        self.files = files;
        self.picking = None;
        self.known.clear();
        self.keep_one();
    }

    /// A tool for one file takes the first of those given.
    fn keep_one(&mut self) {
        if self.tool.one_file() {
            self.files.truncate(1);
        }
    }

    /// The gallery comes up in place of the page.
    pub fn pick(&mut self) {
        self.picking = Some(Picking { tool: self.tool, filter: String::new(), chosen: Vec::new() });
    }

    pub fn run(&mut self, wake: Wake) {
        let done = self.done.clone();
        let look = crate::movie::Look::waking(wake.clone());
        if let Ok(mut d) = done.lock() {
            *d = Outcome { running: true, look: look.clone(), ..Default::default() };
        }
        let job = Job {
            tool: self.tool,
            files: self.files.clone(),
            w: if self.tool == Tool::Thumbnail { self.small } else { self.w },
            h: self.h,
            format: self.format,
            vertical: self.vertical,
            gap: self.gap,
            cols: self.cols,
            rows: self.rows,
            text: self.text.clone(),
            size: self.size,
            opacity: self.opacity,
            effect: self.effect,
            strength: self.strength,
            pad: self.pad,
            radius: self.radius,
            colours: self.colours,
            expected: self.expected.trim().to_ascii_lowercase(),
            from: self.from,
            to: self.to,
            fps: self.fps,
            later: self.later,
            model: self.model.clone(),
            vformat: self.vformat,
            vquality: self.vquality,
            vwidth: self.vwidth,
            sound: self.sound,
            ffmpeg: self.ffmpeg.clone(),
            look,
        };
        crate::tasks::spawn(move || {
            let mut out = Outcome::default();
            let sizes: Vec<u64> = job.files.iter().map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
            if let Err(e) = job.run(&mut out) {
                out.error = Some(e);
            }
            if out.files.len() == sizes.len() {
                out.before = sizes;
            }
            out.sizes = out.files.iter().map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
            out.fresh = true;
            if let Ok(mut d) = done.lock() {
                *d = out;
            }
            wake.wake();
        });
    }
}

/// "From [..] to [..]", added to a row.
fn span(d: Div, from: f64, to: f64, cx: &Context<App>) -> Div {
    let seconds = |id: &'static str, v: f64, at: fn(&mut ToolPage) -> &mut f64| num(id, v, 0.0..=86_400.0, put(cx, move |t, v| *at(t) = v)).step(0.1).suffix(" s");
    let to = seconds("to", to, |t| &mut t.to).fmt(|v| if v <= 0.0 { "the end".into() } else { format!("{v:.1} s") });
    d.child(text("From")).child(seconds("from", from, |t| &mut t.from).boxed()).child(text("to")).child(to.boxed())
}

/// What a button does to the tool page, and a control that gives a value.
fn act(cx: &Context<App>, f: impl Fn(&mut ToolPage) + 'static) -> impl Fn(&mut Window, &mut Cx) + 'static {
    App::on(cx, move |app, _, _| f(&mut app.tool_page))
}
fn put<T: 'static>(cx: &Context<App>, f: impl Fn(&mut ToolPage, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
    App::with(cx, move |app, v, _, _| f(&mut app.tool_page, v))
}

/// How wide thumbnails are made at first.
const SMALL_WIDTH: u32 = 256;

/// So many files are shown with their small pictures.
const PICTURED: usize = 8;

const MONO: f32 = 13.0;
/// Letters of one width.
fn mono() -> Div {
    div().font_family(crate::icons::mono_font()).text_size(px(MONO))
}

fn file_name(f: &Path) -> String {
    f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string())
}

/// What a run made: a line for each file, what it says, and what to do with it.
fn result_card(d: &Outcome, thumbs: &mut Thumbs, scale: f32) -> Div {
    let mut card = card_box();
    let one_line = d.text.trim_end().lines().count() <= 1;
    let copy = (!d.text.is_empty()).then(|| {
        let t = d.text.clone();
        btn(if d.files.is_empty() { "Copy text" } else { "Copy details" }).id("copy-result").click(move |_, _| {
            crate::tasks::copy_text(&t);
        })
    });
    // With one result its details are copied from the same row as it's opened.
    let mut copy = copy;
    for (i, f) in d.files.iter().enumerate() {
        let (a, b) = (f.clone(), f.clone());
        let size = d.sizes.get(i).map(|s| human_size(*s)).unwrap_or_default();
        let size = d.before.get(i).map_or(size.clone(), |was| format!("{} \u{2192} {size}", human_size(*was)));
        // (A picture for each of hundreds would be read again and again: they don't all fit.)
        let picture = if i < PICTURED { preview(thumbs, f, 96.0, 54.0, scale, "\u{E8A5}") } else { div() };
        let buttons = row()
            .flex_none()
            .child(btn("Open").id(("open", i)).click(move |_, _| crate::tasks::open_path(&a)))
            .child(btn("Show in folder").id(("folder", i)).click(move |_, _| crate::tasks::show_in_folder(&b)))
            .children(if d.files.len() == 1 { copy.take() } else { None });
        card = card.child(file_line(picture, file_name(f), size, buttons).when(i > 0, |d| d.mt(px(CARD_ROUND))));
    }
    if !d.text.is_empty() {
        let says = if one_line {
            small(d.text.trim_end().to_string()).text_color(pal().text).into_any_element()
        } else {
            mono().w_full().child(field("tool-text", d.text.clone(), |_, _, _| {}).rows(1, usize::MAX).font_size(MONO).bare().fixed()).into_any_element()
        };
        card = card.child(div().w_full().when(!d.files.is_empty(), |d| d.mt(px(CARD_ROUND))).child(says));
    }
    card.children(copy.map(|c| row().mt(px(CARD_ROUND)).child(c)))
}

/// One place of the network monitor: how it answers, and the last two minutes.
fn watched(w: crate::netmon::Watch) -> Div {
    let (avg, lost) = w.summary();
    let now = match w.last() {
        Some(Some(ms)) => format!("{ms:.0} ms"),
        Some(None) => "no answer".into(),
        None => "\u{2026}".into(),
    };
    let says = format!("{}  ({})   now {now} \u{00B7} average {} \u{00B7} lost {:.0} %", w.name, w.host, avg.map(|a| format!("{a:.0} ms")).unwrap_or("\u{2014}".into()), lost * 100.0);
    let chart = canvas(
        |_, _, _| {},
        move |r, _, window, cx| {
            let (mut b, r) = (Brush { window, cx }, Rect::from(r));
            b.fill(r, ROUND_SMALL, pal().field);
            // A bar a second, red where nothing came back.
            let shown = &w.answers[w.answers.len().saturating_sub(120)..];
            let top = shown.iter().flatten().fold(20.0f32, |a, b| a.max(*b)) * 1.1;
            let bw = r.width() / 120.0;
            for (i, a) in shown.iter().enumerate() {
                let x = r.left() + i as f32 * bw;
                let (hgt, c) = match a {
                    Some(ms) => (r.height() * (ms / top).clamp(0.04, 1.0), pal().accent),
                    None => (r.height(), Color32::from_rgb(0xE5, 0x40, 0x40)),
                };
                b.fill(Rect::from_min_max(pos2(x, r.bottom() - hgt), pos2(x + bw - 1.0, r.bottom())), 0.0, c);
            }
        },
    );
    col().w_full().mt(px(SPACE_S)).child(strong(says)).child(chart.w_full().max_w(px(600.0)).h(px(46.0)))
}

/// A colour to choose: its red, green and blue, a square of its shades, and the hues.
#[derive(IntoElement)]
struct Picker {
    id: ElementId,
    color: Color32,
    set: Set<Color32>,
}
fn picker(id: impl Into<ElementId>, color: Color32, set: impl Fn(Color32, &mut Window, &mut Cx) + 'static) -> Picker {
    Picker { id: id.into(), color, set: std::rc::Rc::new(set) }
}
impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        const WIDE: f32 = 100.0;
        const TALL: f32 = 18.0;
        let (color, set) = (self.color, self.set);
        // Kept, as black and grey have no hue of their own.
        let kept = window.use_keyed_state(self.id, cx, |_, _| to_hsva(color));
        if from_hsva(*kept.read(cx)) != color {
            kept.update(cx, |k, _| *k = to_hsva(color));
        }
        let [h, s, v, _] = *kept.read(cx);
        let pure = from_hsva([h, 1.0, 1.0, 1.0]);
        let part = |id: &'static str, name: &'static str, v: u8, with: fn(Color32, u8) -> Color32| {
            let set = set.clone();
            num(id, v as f64, 0.0..=255.0, move |v, w, cx| set(with(color, v as u8), w, cx)).fmt(move |v| format!("{name} {v:.0}")).boxed()
        };
        let numbers = row()
            .child(btn("📋").tip("Click to copy color values").click(move |_, _| { crate::tasks::copy_text(&format!("{}, {}, {}", color.r(), color.g(), color.b())); }))
            .child(part("red", "R", color.r(), |c, v| Color32::from_rgb(v, c.g(), c.b())))
            .child(part("green", "G", color.g(), |c, v| Color32::from_rgb(c.r(), v, c.b())))
            .child(part("blue", "B", color.b(), |c, v| Color32::from_rgb(c.r(), c.g(), v)));
        // A press on an area: where it is (0..1 each way) changes the colour.
        let pressed = |with: fn([f32; 4], f32, f32) -> [f32; 4]| {
            let (kept, set) = (kept.clone(), set.clone());
            move |t: Touch, w: &mut Window, cx: &mut Cx| {
                if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left {
                    let (x, y) = ((t.at.x - t.rect.left()) / t.rect.width(), (t.at.y - t.rect.top()) / t.rect.height());
                    let k = with(*kept.read(cx), x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
                    kept.update(cx, |s, _| *s = k);
                    set(from_hsva(k), w, cx);
                }
            }
        };
        let shades = pad(
            "shades",
            move |b, r, _| {
                blend(b, r, 90.0, Color32::WHITE, pure);
                blend(b, r, 180.0, Color32::from_black_alpha(0), Color32::BLACK);
                let at = pos2(r.left() + s * r.width(), r.bottom() - v * r.height());
                b.dot(at, WIDE / 12.0, color);
                b.ring(at, WIDE / 12.0, 1.0, against(color));
            },
            pressed(|k, x, y| [k[0], x, 1.0 - y, 1.0]),
        );
        let hues = pad(
            "hues",
            move |b, r, _| {
                let hue = |i: f32| from_hsva([i / 6.0, 1.0, 1.0, 1.0]);
                let w = r.width() / 6.0;
                for i in 0..6 {
                    let i = i as f32;
                    blend(b, Rect::from_min_size(pos2(r.left() + i * w, r.top()), vec2(w, r.height())), 90.0, hue(i), hue(i + 1.0));
                }
                let (x, k) = (r.left() + h * r.width(), r.height() / 4.0);
                let mark = [pos2(x, r.center().y), pos2(x + k, r.bottom()), pos2(x - k, r.bottom())];
                b.poly(&mark, pure);
                b.path(&mark, true, 1.0, against(pure));
            },
            pressed(|k, x, _| [x, k[1], k[2], 1.0]),
        );
        col()
            .items_start()
            .child(numbers)
            .child(div().id("chosen").w(px(WIDE)).h(px(TALL)).rounded(px(2.0)).bg(color).tip("Selected color"))
            .child(div().size(px(WIDE)).child(shades))
            .child(div().id("hue").w(px(WIDE)).h(px(TALL)).child(hues).tip("Hue"))
    }
}

/// One colour going over into another (90: to the right, 180: down).
fn blend(b: &mut Brush, r: Rect, angle: f32, from: Color32, to: Color32) {
    b.window.paint_quad(gpui::fill(r, linear_gradient(angle, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))));
}

/// Black or white, whichever shows on this colour.
fn against(c: Color32) -> Color32 {
    if 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32 > 186.0 { Color32::BLACK } else { Color32::WHITE }
}

struct Job {
    tool: Tool,
    files: Vec<PathBuf>,
    w: u32,
    h: u32,
    format: &'static str,
    vertical: bool,
    gap: u32,
    cols: u32,
    rows: u32,
    text: String,
    size: f32,
    opacity: f32,
    effect: it::Effect,
    strength: f32,
    pad: u32,
    radius: f32,
    colours: [[u8; 3]; 2],
    expected: String,
    from: f64,
    to: f64,
    fps: f64,
    later: bool,
    model: (String, bool),
    vformat: usize,
    vquality: usize,
    vwidth: u32,
    sound: bool,
    ffmpeg: Option<PathBuf>,
    look: crate::movie::Look,
}

fn open(p: &Path) -> Result<RgbaImage, String> {
    it::open(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The file's own kind where it can be written. iPhone photos become JPEG: as PNG they'd be many
/// times larger. Everything else becomes PNG.
fn same_kind(p: &Path) -> String {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ["png", "jpg", "jpeg", "webp", "bmp"].contains(&e.as_str()) {
        e
    } else if ["heic", "heif"].contains(&e.as_str()) {
        "jpg".into()
    } else {
        "png".into()
    }
}

impl Job {
    /// Run one picture through `f` for every file, saved beside it as `what`.
    fn each(&self, out: &mut Outcome, what: &str, ext: Option<&str>, f: impl Fn(&RgbaImage) -> Option<RgbaImage>) -> Result<(), String> {
        for p in &self.files {
            let img = f(&open(p)?).ok_or("that didn't work for this picture")?;
            let to = it::beside(p, what, &ext.map(|e| e.to_string()).unwrap_or_else(|| same_kind(p)));
            it::save(&img, &to, 100)?;
            out.files.push(to);
        }
        Ok(())
    }

    fn run(&self, out: &mut Outcome) -> Result<(), String> {
        match self.tool {
            Tool::Clipboard => {
                let (text, img) = crate::inspect::clipboard();
                out.text = text;
                if let Some(i) = img {
                    let to = std::env::temp_dir().join(format!("clipboard {}.png", crate::naming::random_u64() % 100_000));
                    it::save(&i, &to, 100)?;
                    out.files.push(to);
                }
                return Ok(());
            }
            Tool::Window => {
                out.text = if self.later {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    crate::inspect::front()
                } else {
                    crate::inspect::windows()
                };
                return Ok(());
            }
            _ => {}
        }
        let first = self.files.first().ok_or("no file chosen")?;
        match self.tool {
            Tool::VideoTrim => {
                out.made(it::make_beside(first, "trimmed", crate::matroska::part_ext(first), &Default::default(), |to| crate::vidtools::trim(first, to, self.from, self.to)))
            }
            Tool::VideoGif => {
                let secs = if self.to > self.from { self.to - self.from } else { 0.0 };
                out.made(it::make_beside(first, "GIF", "gif", &self.look, |to| crate::vidtools::to_gif(first, to, self.from, secs, self.fps, self.w, &crate::rec_native::mf::Edit { look: self.look.clone(), ..Default::default() })))
            }
            Tool::VideoSheet => {
                let to = it::beside(first, "sheet", "png");
                out.text = crate::vidtools::sheet(first, &to, self.cols, self.rows)?;
                out.files.push(to);
                Ok(())
            }
            Tool::GifTrim => {
                out.made(it::make_beside(first, "trimmed", "gif", &Default::default(), |to| crate::vidtools::gif_trim(first, to, self.from, self.to)))
            }
            Tool::Background => {
                if self.model.0.is_empty() {
                    return Err("choose a model first (or download the small one)".into());
                }
                for p in &self.files {
                    let img = crate::bgremove::remove(&open(p)?, std::path::Path::new(&self.model.0), self.model.1)?;
                    let to = it::beside(p, "no background", "png");
                    it::save(&img, &to, 100)?;
                    out.files.push(to);
                }
                Ok(())
            }
            Tool::VideoConvert => {
                let f = crate::convert::Format::ALL[self.vformat.min(crate::convert::Format::ALL.len() - 1)];
                let o = crate::convert::Options { format: f, quality: self.vquality, width: self.vwidth, start: self.from, end: self.to, fps: self.fps, sound: self.sound, ffmpeg: self.ffmpeg.clone() };
                out.made(it::make_beside(first, "converted", f.ext(), &self.look, |to| crate::convert::convert(first, to, &o, &self.look)))
            }
            Tool::Clipboard | Tool::Window | Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless => Ok(()),
            Tool::Resize => self.each(out, "resized", None, |i| Some(it::resize(i, self.w, self.h))),
            Tool::Thumbnail => self.each(out, "thumbnail", None, |i| {
                let (w, h) = (if self.w == 0 { SMALL_WIDTH } else { self.w }, if self.h == 0 { self.w.max(SMALL_WIDTH) } else { self.h });
                Some(image::DynamicImage::ImageRgba8(i.clone()).thumbnail(w.min(i.width()), h.min(i.height())).to_rgba8())
            }),
            Tool::Convert => self.each(out, "converted", Some(self.format), |i| Some(i.clone())),
            Tool::Watermark => self.each(out, "watermark", None, |i| it::watermark(i, &self.text, self.size, self.opacity)),
            Tool::Effects => self.each(out, "effect", None, |i| Some(it::effect(i, self.effect, self.strength))),
            Tool::Beautify => self.each(out, "beautified", None, |i| Some(it::beautify(i, self.pad, self.radius, self.colours[0], self.colours[1]))),
            Tool::Icon => self.each(out, "icon", Some("ico"), |i| Some(i.clone())),
            Tool::Combine => {
                let list = self.files.iter().map(|p| open(p)).collect::<Result<Vec<_>, _>>()?;
                let img = it::combine(&list, self.vertical, self.gap).ok_or("the result would be too big")?;
                let to = it::beside(first, "combined", "png");
                it::save(&img, &to, 100)?;
                out.files.push(to);
                Ok(())
            }
            Tool::Split => {
                for p in &self.files {
                    for (n, part) in it::split(&open(p)?, self.cols, self.rows).iter().enumerate() {
                        let to = it::beside(p, &format!("part {}", n + 1), &same_kind(p));
                        it::save(part, &to, 100)?;
                        out.files.push(to);
                    }
                }
                Ok(())
            }
            Tool::Compare => {
                let [a, b] = &self.files[..] else { return Err("choose exactly two pictures".into()) };
                let (same, diff) = it::compare(&open(a)?, &open(b)?)?;
                out.text = format!("{:.3} % of the pixels are identical", same * 100.0);
                if same < 1.0 {
                    let to = it::beside(a, "differences", "png");
                    it::save(&diff, &to, 100)?;
                    out.files.push(to);
                }
                Ok(())
            }
            Tool::Strip => {
                for p in &self.files {
                    out.files.push(it::strip(p)?);
                }
                Ok(())
            }
            Tool::Metadata => {
                out.text = it::metadata(first).iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                Ok(())
            }
            Tool::Hash => {
                let h = it::hashes(first)?;
                out.text = h.iter().map(|(k, v)| format!("{k:8} {v}\n")).collect();
                if !self.expected.is_empty() {
                    match h.iter().find(|x| x.1 == self.expected) {
                        Some((k, _)) => out.text.push_str(&format!("\nMatches ({k}).")),
                        None => out.error = Some("It doesn't match the expected fingerprint.".into()),
                    }
                }
                Ok(())
            }
            Tool::FolderList => {
                out.text = it::folder_list(first);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run works on its own thread and leaves the new picture beside the original.
    #[test]
    fn runs_on_the_chosen_files() {
        let dir = std::env::temp_dir().join(format!("sharecrab-tools-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("a.png");
        RgbaImage::from_pixel(40, 20, image::Rgba([200, 10, 10, 255])).save(&from).unwrap();
        let mut t = ToolPage { w: 20, ..Default::default() };
        assert_eq!(t.add_files(vec![from.clone()]), None);
        t.run(Wake::default());
        let started = std::time::Instant::now();
        while t.done.lock().unwrap().running {
            assert!(started.elapsed().as_secs() < 20, "never done");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let d = t.done.lock().unwrap();
        assert_eq!(d.error, None);
        assert_eq!(image::image_dimensions(&d.files[0]).unwrap(), (20, 10));
        assert!(from.exists());
        // Another tool lets go of what it can't work on.
        let (video, folder) = (dir.join("v.MP4"), dir.clone());
        drop(d);
        let mut fit = |tool, files: &[&PathBuf]| {
            t.set_tool(Tool::Colour);
            t.set_files(files.iter().map(|f| f.to_path_buf()).collect());
            t.set_tool(tool);
            t.files.clone()
        };
        assert!(fit(Tool::VideoGif, &[&from]).is_empty() && fit(Tool::GifTrim, &[&from]).is_empty());
        assert_eq!(fit(Tool::VideoSheet, &[&from, &video, &video]), [video.clone()]);
        assert_eq!(fit(Tool::Convert, &[&from, &video, &folder]), [from.clone()]);
        assert_eq!(fit(Tool::FolderList, &[&from, &folder]), [folder.clone()]);
        assert_eq!(fit(Tool::Hash, &[&folder, &video]), [video.clone()]);
        assert_eq!(fit(Tool::Clipboard, &[&from]), [from.clone()]);
        // A tool for one file keeps only the last one given.
        t.tool = Tool::Hash;
        assert_eq!(t.add_files(vec![dir.join("b.png")]), None);
        assert_eq!(t.files, [dir.join("b.png")]);
        // What is dropped on the page has to fit too, and what was chosen stays.
        assert!(t.add_files(vec![folder.clone()]).is_some_and(|says| says.contains("a file")));
        assert_eq!(t.files, [dir.join("b.png")]);
        t.tool = Tool::VideoSheet;
        t.set_files(Vec::new());
        assert!(t.add_files(vec![from.clone(), video.clone()]).is_some_and(|says| says.contains("a video")));
        assert_eq!(t.files, [video.clone()]);
        t.tool = Tool::Clipboard;
        assert_eq!(t.add_files(vec![from.clone()]), None);
        assert_eq!(t.files, [video, from.clone()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
