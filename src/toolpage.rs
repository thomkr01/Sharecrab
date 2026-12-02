//! The Image and file tools page: pick a tool, pick files, run. The work happens on a background
//! thread; results are saved as new files beside the originals.

use crate::imgtools as it;
use eframe::egui;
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
            Tool::VideoConvert => "Convert a video (MP4, WMV, GIF, WebP, PNG, WebM, AV1)",
            Tool::Borderless => "Borderless windows",
        }
    }

    fn one_file(self) -> bool {
        matches!(self, Tool::Metadata | Tool::Hash | Tool::VideoTrim | Tool::VideoGif | Tool::VideoSheet | Tool::GifTrim | Tool::VideoConvert)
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
    files: Vec<PathBuf>,
    text: String,
    error: Option<String>,
}

pub struct ToolPage {
    pub tool: Tool,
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
    colour: egui::Color32,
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
            w: 1280,
            h: 0,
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
            colour: egui::Color32::from_rgb(0x4F, 0xC3, 0xF7),
            link: String::new(),
            wins: Vec::new(),
            wins_at: None,
            wins_note: None,
            vformat: 0,
            vquality: 2,
            vwidth: 0,
            sound: true,
            ffmpeg: None,
            done: Arc::default(),
        }
    }
}

impl ToolPage {
    pub fn add_files(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        if self.tool.one_file() {
            self.files.clear();
        }
        self.files.extend(files);
    }

    pub fn show(&mut self, ui: &mut egui::Ui, s: &mut crate::settings::Settings) {
        let before = self.tool;
        egui::ComboBox::from_id_salt("which-tool").width(320.0).height(400.0).selected_text(self.tool.label()).show_ui(ui, |ui| {
            for t in Tool::ALL {
                ui.selectable_value(&mut self.tool, t, t.label());
            }
        });
        if self.tool != before {
            if let Ok(mut d) = self.done.lock() {
                if !d.running {
                    *d = Outcome::default();
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if matches!(self.tool, Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless) {
            } else if self.tool.no_files() {
                ui.label("Nothing to choose: press Run.");
            } else if self.tool == Tool::FolderList {
                if ui.button("Choose a folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.files = vec![d];
                    }
                }
            } else if ui.button("Choose files…").clicked() {
                let d = rfd::FileDialog::new();
                let d = if self.tool.video() {
                    d.add_filter("Videos", &["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm"])
                } else if self.tool == Tool::GifTrim {
                    d.add_filter("GIFs", &["gif"])
                } else if self.tool.one_file() {
                    d
                } else {
                    d.add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
                };
                if let Some(f) = d.pick_files() {
                    self.files = f;
                    if self.tool.one_file() {
                        self.files.truncate(1);
                    }
                }
            }
            if !self.tool.no_files() {
                ui.label("or drop them on the window");
            }
        });
        for f in self.files.iter().take(8) {
            ui.small(f.display().to_string());
        }
        if self.files.len() > 8 {
            ui.small(format!("… and {} more", self.files.len() - 8));
        }
        ui.add_space(6.0);
        self.options(ui, s);
        ui.add_space(6.0);
        if self.live(ui) {
            return;
        }
        let running = self.done.lock().map(|d| d.running).unwrap_or(false);
        if ui.add_enabled(!running && (!self.files.is_empty() || self.tool.no_files()), egui::Button::new("Run")).clicked() {
            self.run(ui.ctx().clone());
        }
        let Ok(d) = self.done.lock() else { return };
        if d.running {
            ui.label("Working…");
        }
        if let Some(e) = &d.error {
            ui.colored_label(egui::Color32::from_rgb(0xE5, 0x73, 0x73), e);
        }
        for f in &d.files {
            ui.horizontal(|ui| {
                ui.label(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                if ui.small_button("Open").clicked() {
                    crate::tasks::open_path(f);
                }
                if ui.small_button("Show in folder").clicked() {
                    crate::tasks::show_in_folder(f);
                }
            });
        }
        if !d.text.is_empty() {
            if ui.button("Copy").clicked() {
                crate::tasks::copy_text(&d.text);
            }
            egui::ScrollArea::vertical().id_salt("tool-text").show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&d.text).monospace()).selectable(true));
            });
        }
    }

    /// Tools that work here and now instead of with Run: true when it was one.
    fn live(&mut self, ui: &mut egui::Ui) -> bool {
        match self.tool {
            Tool::Network => {
                if self.hosts.is_empty() {
                    #[cfg(windows)]
                    let router = crate::netmon::router().map(|r| format!("Your router = {r}\n")).unwrap_or_default();
                    #[cfg(not(windows))]
                    let router = String::new();
                    self.hosts = format!("{router}Cloudflare = 1.1.1.1\nGoogle = 8.8.8.8");
                }
                ui.label("Places to watch, one per line (name = address):");
                ui.add(egui::TextEdit::multiline(&mut self.hosts).desired_rows(3).desired_width(380.0));
                if self.net.running() {
                    if ui.button("Stop").clicked() {
                        self.net.stop();
                    }
                } else if ui.button("Start").clicked() {
                    let ctx = ui.ctx().clone();
                    self.net.start(&self.hosts, ctx);
                }
                let list = self.net.watches.lock().map(|w| w.clone()).unwrap_or_default();
                for w in list {
                    let (avg, lost) = w.summary();
                    let now = match w.last() {
                        Some(Some(ms)) => format!("{ms:.0} ms"),
                        Some(None) => "no answer".into(),
                        None => "\u{2026}".into(),
                    };
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(format!("{}  ({})   now {now} \u{00B7} average {} \u{00B7} lost {:.0} %", w.name, w.host, avg.map(|a| format!("{a:.0} ms")).unwrap_or("\u{2014}".into()), lost * 100.0)).strong());
                    // The last two minutes: a bar a second, red where nothing came back.
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(600.0), 46.0), egui::Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 4.0, ui.visuals().extreme_bg_color);
                    let shown: Vec<Option<f32>> = w.answers.iter().rev().take(120).rev().copied().collect();
                    let top = shown.iter().flatten().fold(20.0f32, |a, b| a.max(*b)) * 1.1;
                    let bw = r.width() / 120.0;
                    for (i, a) in shown.iter().enumerate() {
                        let x = r.left() + i as f32 * bw;
                        let (hgt, c) = match a {
                            Some(ms) => (r.height() * (ms / top).clamp(0.04, 1.0), egui::Color32::from_rgb(0x4F, 0xC3, 0xF7)),
                            None => (r.height(), egui::Color32::from_rgb(0xE5, 0x40, 0x40)),
                        };
                        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x, r.bottom() - hgt), egui::pos2(x + bw - 1.0, r.bottom())), 0.0, c);
                    }
                }
                true
            }
            Tool::Colour => {
                ui.horizontal(|ui| {
                    egui::color_picker::color_picker_color32(ui, &mut self.colour, egui::color_picker::Alpha::Opaque);
                    ui.vertical(|ui| {
                        let [r, g, b, _] = self.colour.to_array();
                        let (h, sat, v) = {
                            let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
                            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
                            let d = mx - mn;
                            let h = if d == 0.0 { 0.0 } else if mx == r { 60.0 * ((g - b) / d).rem_euclid(6.0) } else if mx == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
                            (h, if mx == 0.0 { 0.0 } else { d / mx }, mx)
                        };
                        for text in [format!("#{r:02X}{g:02X}{b:02X}"), format!("rgb({r}, {g}, {b})"), format!("hsv({h:.0}, {:.0}%, {:.0}%)", sat * 100.0, v * 100.0)] {
                            ui.horizontal(|ui| {
                                ui.monospace(&text);
                                if ui.small_button("Copy").clicked() {
                                    crate::tasks::copy_text(&text);
                                }
                            });
                        }
                        let mut hex = format!("#{r:02X}{g:02X}{b:02X}");
                        ui.horizontal(|ui| {
                            ui.label("Type a colour");
                            if ui.add(egui::TextEdit::singleline(&mut hex).desired_width(90.0)).changed() {
                                if let Ok(v) = u32::from_str_radix(hex.trim().trim_start_matches('#'), 16) {
                                    if hex.trim().trim_start_matches('#').len() == 6 {
                                        self.colour = egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
                                    }
                                }
                            }
                        });
                        if ui.button("Pick a colour from the screen").clicked() {
                            #[cfg(windows)]
                            crate::native::run(crate::settings::Action::ColorPicker, true);
                        }
                    });
                });
                true
            }
            Tool::Borderless => {
                #[cfg(windows)]
                {
                    // The list follows the windows that open and close.
                    if self.wins_at.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0) {
                        self.wins = crate::capture::window_list().into_iter().map(|(h, t)| (h, t, crate::capture::window_info(h as _).process)).collect();
                        self.wins_at = Some(std::time::Instant::now());
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
                    }
                    ui.label("Borderless fills the window's monitor without its title bar and edges (good for games and videos in a window); Put the border back returns it exactly as it was.");
                    ui.add_space(4.0);
                    let mut err = None;
                    egui::ScrollArea::vertical().id_salt("borderless-list").max_height(420.0).show(ui, |ui| {
                        egui::Grid::new("borderless").num_columns(3).striped(true).spacing([12.0, 6.0]).show(ui, |ui| {
                            for (hw, title, process) in &self.wins {
                                let shown: String = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "\u{2026}" } else { title.clone() };
                                ui.horizontal(|ui| {
                                    ui.label(shown).on_hover_text(title.as_str());
                                    if !process.is_empty() {
                                        ui.label(egui::RichText::new(process.as_str()).small().weak());
                                    }
                                });
                                let on = crate::native::is_borderless(*hw);
                                if ui.button(if on { "Put the border back" } else { "Make borderless" }).clicked() {
                                    if let Err(e) = crate::native::set_borderless(*hw, !on) {
                                        err = Some(e);
                                    }
                                }
                                let mut top = crate::native::is_on_top(*hw);
                                if ui.checkbox(&mut top, "Keep on top").changed() {
                                    if let Err(e) = crate::native::set_on_top(*hw, top) {
                                        err = Some(e);
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    });
                    if let Some(e) = err {
                        self.wins_note = Some(e);
                    }
                    if let Some(e) = &self.wins_note {
                        ui.colored_label(egui::Color32::from_rgb(0xE5, 0x73, 0x73), e);
                    }
                    ui.label(egui::RichText::new("The hotkey \"Make the active window borderless\" does the same for the window in front.").small().weak());
                }
                true
            }
            Tool::Shorten => {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.link).hint_text("https://\u{2026}").desired_width(380.0));
                    let ok = self.link.trim().starts_with("http");
                    if ui.add_enabled(ok, egui::Button::new("Shorten")).clicked() {
                        let (link, done, ctx) = (self.link.trim().to_string(), self.done.clone(), ui.ctx().clone());
                        std::thread::spawn(move || {
                            let mut out = Outcome::default();
                            match crate::extras::shorten(&link) {
                                Ok(s) => {
                                    crate::tasks::copy_text(&s);
                                    out.text = format!("{s}\n(copied)");
                                }
                                Err(e) => out.error = Some(e),
                            }
                            if let Ok(mut d) = done.lock() {
                                *d = out;
                            }
                            ctx.request_repaint();
                        });
                    }
                });
                false
            }
            _ => false,
        }
    }

    fn options(&mut self, ui: &mut egui::Ui, s: &mut crate::settings::Settings) {
        if self.tool == Tool::Background {
            ui.horizontal(|ui| {
                ui.label("Model");
                ui.add(egui::TextEdit::singleline(&mut s.bg_model).hint_text("an .onnx file").desired_width(300.0));
                if ui.button("Choose\u{2026}").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Model", &["onnx"]).pick_file() {
                        s.bg_model = f.display().to_string();
                    }
                }
                ui.checkbox(&mut s.bg_gpu, "Use the graphics card");
            });
            #[cfg(windows)]
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Like ShareX, it runs a model you choose. A small free one (U\u{00B2}-Netp, 4.6 MB):").small());
                if ui.small_button("Download it").clicked() {
                    match crate::bgremove::download_small() {
                        Ok(p) => s.bg_model = p.display().to_string(),
                        Err(e) => {
                            if let Ok(mut d) = self.done.lock() {
                                d.error = Some(format!("Couldn't download the model: {e}"));
                            }
                        }
                    }
                }
            });
            self.model = (s.bg_model.trim().to_string(), s.bg_gpu);
            return;
        }
        ui.horizontal_wrapped(|ui| match self.tool {
            Tool::Resize | Tool::Thumbnail => {
                ui.label("Width");
                ui.add(egui::DragValue::new(&mut self.w).range(0..=20_000));
                ui.label("Height");
                ui.add(egui::DragValue::new(&mut self.h).range(0..=20_000));
                ui.small("0 keeps the shape");
            }
            Tool::Convert => {
                for f in ["png", "jpg", "webp", "bmp", "gif"] {
                    ui.selectable_value(&mut self.format, f, f.to_uppercase());
                }
            }
            Tool::Combine => {
                ui.selectable_value(&mut self.vertical, true, "Below each other");
                ui.selectable_value(&mut self.vertical, false, "Side by side");
                ui.label("Gap");
                ui.add(egui::DragValue::new(&mut self.gap).range(0..=500));
            }
            Tool::Split => {
                ui.label("Columns");
                ui.add(egui::DragValue::new(&mut self.cols).range(1..=50));
                ui.label("Rows");
                ui.add(egui::DragValue::new(&mut self.rows).range(1..=50));
            }
            Tool::Watermark => {
                ui.label("Text");
                ui.text_edit_singleline(&mut self.text);
                ui.label("Size");
                ui.add(egui::DragValue::new(&mut self.size).range(8.0..=300.0));
                ui.add(egui::Slider::new(&mut self.opacity, 0.1..=1.0).text("strength"));
            }
            Tool::Effects => {
                egui::ComboBox::from_id_salt("which-effect").width(180.0).selected_text(self.effect.label()).show_ui(ui, |ui| {
                    for e in it::Effect::ALL {
                        ui.selectable_value(&mut self.effect, e, e.label());
                    }
                });
                if self.effect.has_strength() {
                    ui.add(egui::Slider::new(&mut self.strength, -100.0..=100.0).text("strength"));
                }
            }
            Tool::Beautify => {
                ui.label("Space around");
                ui.add(egui::DragValue::new(&mut self.pad).range(0..=400));
                ui.label("Corners");
                ui.add(egui::DragValue::new(&mut self.radius).range(0.0..=200.0));
                for c in &mut self.colours {
                    ui.color_edit_button_srgb(c);
                }
            }
            Tool::Compare => {
                ui.label("Choose exactly two pictures of the same size.");
            }
            Tool::Hash => {
                ui.label("Expected (optional)");
                ui.text_edit_singleline(&mut self.expected);
            }
            Tool::VideoTrim | Tool::GifTrim | Tool::VideoGif => {
                ui.label("From");
                ui.add(egui::DragValue::new(&mut self.from).range(0.0..=86_400.0).speed(0.1).suffix(" s"));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut self.to).range(0.0..=86_400.0).speed(0.1).custom_formatter(|v, _| if v <= 0.0 { "the end".into() } else { format!("{v:.1} s") }));
                if self.tool == Tool::VideoGif {
                    ui.label("Frames a second");
                    ui.add(egui::DragValue::new(&mut self.fps).range(1.0..=50.0));
                    ui.label("Width (0 = as it is)");
                    ui.add(egui::DragValue::new(&mut self.w).range(0..=4000));
                }
            }
            Tool::VideoSheet => {
                ui.label("Columns");
                ui.add(egui::DragValue::new(&mut self.cols).range(1..=10));
                ui.label("Rows");
                ui.add(egui::DragValue::new(&mut self.rows).range(1..=10));
            }
            #[cfg(windows)]
            Tool::VideoConvert => {
                use crate::convert::{Format, QUALITY};
                egui::ComboBox::from_id_salt("video-format").width(300.0).selected_text(Format::ALL[self.vformat].label()).show_ui(ui, |ui| {
                    for (i, f) in Format::ALL.iter().enumerate() {
                        ui.selectable_value(&mut self.vformat, i, f.label());
                    }
                });
                let f = Format::ALL[self.vformat];
                ui.label("Quality");
                for (i, q) in QUALITY.iter().enumerate() {
                    if !f.animation() {
                        ui.selectable_value(&mut self.vquality, i, q.0);
                    }
                }
                ui.end_row();
                ui.label("Width (0 = as it is)");
                ui.add(egui::DragValue::new(&mut self.vwidth).range(0..=8192));
                ui.label("From");
                ui.add(egui::DragValue::new(&mut self.from).range(0.0..=86_400.0).speed(0.1).suffix(" s"));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut self.to).range(0.0..=86_400.0).speed(0.1).custom_formatter(|v, _| if v <= 0.0 { "the end".into() } else { format!("{v:.1} s") }));
                if f.animation() {
                    ui.label("Pictures a second");
                    ui.add(egui::DragValue::new(&mut self.fps).range(1.0..=60.0));
                } else {
                    ui.checkbox(&mut self.sound, "Sound");
                }
                if f.needs_ffmpeg() {
                    self.ffmpeg = crate::record::find_ffmpeg(&s.ffmpeg_path);
                    match &self.ffmpeg {
                        Some(p) => ui.label(egui::RichText::new(format!("Made with ffmpeg: {}", p.display())).small()),
                        None => ui.colored_label(egui::Color32::from_rgb(0xE5, 0x73, 0x73), "Needs ffmpeg, and none was found (Settings \u{203A} Recording). MP4, WMV, GIF, WebP and PNG need nothing."),
                    };
                }
            }
            Tool::Window => {
                ui.selectable_value(&mut self.later, true, "The window in front 3 seconds after Run");
                ui.selectable_value(&mut self.later, false, "Every window on screen");
            }
            _ => {}
        });
    }

    fn run(&mut self, ctx: egui::Context) {
        let done = self.done.clone();
        if let Ok(mut d) = done.lock() {
            *d = Outcome { running: true, ..Default::default() };
        }
        let job = Job {
            tool: self.tool,
            files: self.files.clone(),
            w: self.w,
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
        };
        std::thread::spawn(move || {
            let mut out = Outcome::default();
            if let Err(e) = job.run(&mut out) {
                out.error = Some(e);
            }
            if let Ok(mut d) = done.lock() {
                *d = out;
            }
            ctx.request_repaint();
        });
    }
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
}

fn open(p: &Path) -> Result<RgbaImage, String> {
    image::open(p).map(|i| i.to_rgba8()).map_err(|e| format!("{}: {e}", p.display()))
}

/// The file's own kind where it can be written, else PNG.
fn same_kind(p: &Path) -> String {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ["png", "jpg", "jpeg", "webp", "bmp"].contains(&e.as_str()) {
        e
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
            #[cfg(windows)]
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
            #[cfg(windows)]
            Tool::Window => {
                out.text = if self.later {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    crate::inspect::window(crate::inspect::front())
                } else {
                    crate::inspect::windows()
                };
                return Ok(());
            }
            _ => {}
        }
        let first = self.files.first().ok_or("no file chosen")?;
        match self.tool {
            #[cfg(windows)]
            Tool::VideoTrim => {
                let to = it::beside(first, "trimmed", "mp4");
                out.text = crate::vidtools::trim(first, &to, self.from, self.to)?;
                out.files.push(to);
                Ok(())
            }
            #[cfg(windows)]
            Tool::VideoGif => {
                let to = it::beside(first, "GIF", "gif");
                let secs = if self.to > self.from { self.to - self.from } else { 0.0 };
                out.text = crate::vidtools::to_gif(first, &to, self.from, secs, self.fps, self.w)?;
                out.files.push(to);
                Ok(())
            }
            #[cfg(windows)]
            Tool::VideoSheet => {
                let to = it::beside(first, "sheet", "png");
                out.text = crate::vidtools::sheet(first, &to, self.cols, self.rows)?;
                out.files.push(to);
                Ok(())
            }
            Tool::GifTrim => {
                let to = it::beside(first, "trimmed", "gif");
                out.text = crate::vidtools::gif_trim(first, &to, self.from, self.to)?;
                out.files.push(to);
                Ok(())
            }
            #[cfg(not(windows))]
            Tool::VideoTrim | Tool::VideoGif | Tool::VideoSheet => Err("Windows only".into()),
            #[cfg(windows)]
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
            #[cfg(windows)]
            Tool::VideoConvert => {
                let f = crate::convert::Format::ALL[self.vformat.min(crate::convert::Format::ALL.len() - 1)];
                let to = it::beside(first, "converted", f.ext());
                let o = crate::convert::Options { format: f, quality: self.vquality, width: self.vwidth, start: self.from, end: self.to, fps: self.fps, sound: self.sound, ffmpeg: self.ffmpeg.clone() };
                out.text = crate::convert::convert(first, &to, &o)?;
                out.files.push(to);
                Ok(())
            }
            #[cfg(not(windows))]
            Tool::VideoConvert => Err("Windows only".into()),
            Tool::Clipboard | Tool::Window | Tool::Network | Tool::Colour | Tool::Shorten | Tool::Borderless => Ok(()),
            #[cfg(not(windows))]
            Tool::Background => Err("Windows only".into()),
            Tool::Resize => self.each(out, "resized", None, |i| Some(it::resize(i, self.w, self.h))),
            Tool::Thumbnail => self.each(out, "thumbnail", None, |i| {
                let (w, h) = (if self.w == 0 { 256 } else { self.w }, if self.h == 0 { self.w.max(256) } else { self.h });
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
