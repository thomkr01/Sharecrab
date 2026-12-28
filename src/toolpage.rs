//! The Image and file tools page: pick a tool, pick files (from the gallery or the disk), run.
//! The work happens on a background thread; results are saved as new files beside the originals.
//! The page is made of the same cards as Settings.

mod choices;
mod here;
mod picker;
mod table;
mod work;

pub use work::FIRST_ONLY;

pub use table::Tool;

use crate::faults::{self, Code};
use crate::icons::*;
use crate::imgtools as it;
use crate::locks::Mutex;
use crate::settings::Settings;
use crate::style::*;
use crate::thumbs::Thumbs;
use crate::ui::{action_row, ask, card_below, card_box, card_head, file_line, human_size, in_background, preview, App, Picking};
use choices::Choices;
use gpui::{div, prelude::*, px, AnyElement, App as Cx, Context, Div, Window};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use table::{Cards, Does, Ending, Saves, Takes};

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

pub struct ToolPage {
    pub tool: Tool,
    files: Vec<PathBuf>,
    /// The gallery in place of the page, to pick from.
    pub picking: Option<Picking>,
    /// Size and measures of the files shown, and the kind of file a part of a video is saved as, read once.
    known: HashMap<PathBuf, Known>,
    /// What the file that is made will be called.
    named: HashMap<Name, String>,
    /// What was asked for of both. (A file itself has a `Name` without words.)
    asked: HashSet<Name>,
    with: Choices,
    /// The small model for backgrounds is being downloaded.
    downloading: bool,
    here: here::Kept,
    done: Arc<Mutex<Outcome>>,
}

impl Default for ToolPage {
    fn default() -> Self {
        ToolPage {
            tool: Tool::Resize,
            files: Vec::new(),
            picking: None,
            known: Default::default(),
            named: Default::default(),
            asked: Default::default(),
            with: Choices::default(),
            downloading: false,
            here: here::Kept::default(),
            done: Arc::default(),
        }
    }
}

/// What the page says of a file.
struct Known {
    bytes: u64,
    size: Option<(u32, u32)>,
    /// The ending of a part of it.
    part: &'static str,
}

impl Known {
    fn of(file: &Path) -> Known {
        Known { bytes: std::fs::metadata(file).map(|m| m.len()).unwrap_or(0), size: it::size(file), part: crate::vidtools::part_ext(file) }
    }
}

/// A file, what is made of it, and the ending of that.
type Name = (PathBuf, &'static str, &'static str);

impl ToolPage {
    /// The page: the chosen tool, its files, its choices, the button and the results.
    pub fn show(&mut self, s: &Settings, wake: &Wake, thumbs: &mut Thumbs, window: &mut Window, cx: &mut Context<App>) -> AnyElement {
        // The page itself is up: a picker left open for another tool is gone.
        self.picking = None;
        if self.done.lock().is_ok_and(|d| d.fresh) {
            self.look_again();
        }
        self.ask_drive(cx);
        let mut page = col().w_full().child(self.tool_card(cx));
        if !self.tool.no_files() {
            page = page.child(self.file_card(thumbs, window.scale_factor(), cx));
        }
        page = page.children(self.options(s, wake, cx));
        let verb = match self.tool.facts().does {
            Does::Run(verb, _) => Some(verb),
            Does::Answers(card) => {
                page = page.child(card_box().child(card(self, wake, cx)));
                None
            }
            Does::Here(card) => return page.child(card_box().child(card(self, wake, cx))).into_any_element(),
        };
        let Ok(mut d) = self.done.lock() else { return page.into_any_element() };
        if std::mem::take(&mut d.fresh) {
            d.files.iter().for_each(|f| thumbs.forget(&f.to_string_lossy(), cx));
        }
        if let Some(verb) = verb {
            let w = wake.clone();
            let go = act(cx, move |t| t.run(w.clone()));
            let ready = !d.running && (!self.files.is_empty() || self.tool.no_files());
            let button = btn(verb).id("run-tool").main().size(110.0, BUTTON_H).enabled(ready).click(go);
            page = page.child(action_row(button, self.saves()));
        }
        if d.running {
            let head = |says: &str| card_head("\u{E895}", "Working\u{2026}", says);
            page = page.child(match d.look.says() {
                Some(says) => {
                    let look = d.look.clone();
                    card_box().child(row().gap(px(CARD_GAP)).child(head(&says)).child(btn("Cancel").id("stop-look").click(move |_, _| look.stop())))
                }
                None => card_box().child(head(self.tool.facts().about)),
            });
        }
        if let Some(e) = &d.error {
            page = page.child(card_box().child(row().gap(px(CARD_GAP)).child(icon("\u{E783}", CARD_ICON, pal().red)).child(text(e.clone()).text_color(pal().red))));
        }
        if !d.running && (!d.files.is_empty() || !d.text.is_empty()) {
            page = page.child(result_card(&d, thumbs, window.scale_factor()));
        }
        page.into_any_element()
    }

    /// The tool in use, and the list to change it.
    fn tool_card(&self, cx: &Context<App>) -> Div {
        // The tools that work on this system.
        let tools: Vec<Tool> = Tool::ALL.iter().copied().filter(|t| crate::sys::shows(t.label())).collect();
        let labels: Vec<_> = tools.iter().map(|t| t.label()).collect();
        let at = tools.iter().position(|t| *t == self.tool);
        let which = dropdown("which-tool", labels, at, put(cx, move |t, i: usize| t.set_tool(tools[i])))
        .says("Change tool")
        .width(130.0);
        card_box().child(row().gap(px(CARD_GAP)).child(card_head(self.tool.icon(), self.tool.label(), self.tool.facts().about)).child(which))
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
        let folder = tool.facts().takes == Takes::Folder;
        let pick = (!folder).then(|| {
            btn("Pick from gallery").click(act(cx, ToolPage::pick))
        });
        let buttons = row().flex_none().children(pick).child(self.choose(cx));
        match self.files.len() {
            0 => {
                let title = if folder { "No folder chosen" } else if tool.one_file() { "No file chosen" } else { "No files chosen" };
                let sub = if folder { "Choose one, or drop it on the window." } else if tool.one_file() { "Or drop it on the window." } else { "Or drop them on the window." };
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

    /// What the page says of the files and of the name, beside the window: their drive can be slow or away.
    pub fn ask_drive(&mut self, cx: &mut Context<App>) {
        // (The files stay for the next tool.)
        if self.tool.no_files() {
            return;
        }
        if self.tool.facts().takes != Takes::Folder {
            let new: Vec<PathBuf> = self.files.iter().take(PICTURED).filter(|f| self.asked.insert((f.to_path_buf(), "", ""))).cloned().collect();
            if !new.is_empty() {
                let look = move || Some(new.into_iter().map(|f| { let known = Known::of(&f); (f, known) }).collect::<Vec<_>>());
                in_background(cx, look, |app, known, _| app.tool_page.known.extend(known));
            }
        }
        if let Some(name) = self.one_name().filter(|n| self.asked.insert(n.clone())) {
            let look = move || Some((file_name(&it::beside(&name.0, name.1, name.2)), name));
            in_background(cx, look, |app, (named, name), _| _ = app.tool_page.named.insert(name, named));
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn asks(&self) -> bool {
        !self.asked.is_empty()
    }

    /// "1:24 · 1920 × 1080 · 38.2 MB", as far as known.
    fn facts(&self, file: &Path, thumbs: &Thumbs) -> String {
        if self.tool.facts().takes == Takes::Folder {
            return file.display().to_string();
        }
        let known = self.known.get(file);
        let video = thumbs.facts(&file.to_string_lossy());
        let size = video.map(|v| (v.width, v.height)).or(known.and_then(|k| k.size));
        let parts = [video.filter(|v| v.seconds > 0.0).map(|v| v.length()), size.map(|(w, h)| format!("{w} \u{00D7} {h}")), known.map(|k| human_size(k.bytes))];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" \u{00B7} ")
    }

    /// The one file that the tool makes, as far as known.
    fn one_name(&self) -> Option<Name> {
        let first = self.files.first()?;
        let Saves::One(what, ending) = self.tool.facts().saves else { return None };
        let ext = match ending {
            Ending::Always(ext) => ext,
            Ending::Part => self.known.get(first)?.part,
            Ending::Chosen(ext) => ext(&self.with),
        };
        Some((first.clone(), what, ext))
    }

    /// What the button is about to save.
    fn saves(&self) -> Option<String> {
        if let (Saves::Files, Some(_)) = (self.tool.facts().saves, self.files.first()) {
            return Some("Saves new files beside the originals.".into());
        }
        Some(format!("Saves \u{201C}{}\u{201D} beside the original.", self.named.get(&self.one_name()?)?))
    }

    /// The button that asks for the files (or the folder) on the disk.
    fn choose(&self, cx: &Context<App>) -> Btn {
        let tool = self.tool;
        if tool.facts().takes == Takes::Folder {
            return btn("Choose a folder…").click(App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, _| app.tool_page.set_files(vec![d]))));
        }
        btn(if self.tool.one_file() { "Choose file…" } else { "Choose files…" }).click(App::on(cx, move |_, _, cx| {
            let question = move || {
                let d = rfd::FileDialog::new();
                let kind = match tool.facts().takes {
                    Takes::Pictures(_) => Some("Pictures"),
                    Takes::Video => Some("Videos"),
                    Takes::Gif => Some("GIFs"),
                    Takes::File | Takes::Folder | Takes::Nothing => None,
                };
                let d = if let Some(kind) = kind { d.add_filter(kind, &crate::sys::files::kinds(tool.takes())) } else { d };
                if tool.one_file() { d.pick_file().map(|f| vec![f]) } else { d.pick_files() }
            };
            ask(cx, question, |app, f, _| app.tool_page.set_files(f));
        }))
    }

    /// The tool's own choices, each group in a card.
    fn options(&mut self, s: &Settings, wake: &Wake, cx: &Context<App>) -> Vec<Div> {
        match self.tool.facts().choices {
            Cards::None => Vec::new(),
            Cards::One(title, sub, controls) => vec![card_below(self.tool.icon(), title, sub, controls(self, s, cx))],
            Cards::Several(cards) => cards(self, s, wake, cx),
        }
    }

    /// Files can have changed since they were shown. (What is known stays on the page until it's looked up.)
    pub fn look_again(&mut self) {
        self.asked.clear();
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
        self.look_again();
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
        self.picking = Some(Picking { tool: self.tool, filter: String::new(), chosen: Vec::new(), shown: None });
    }

    /// Whether a tool works now, also one that isn't shown.
    fn works(&self) -> bool {
        self.done.lock().is_ok_and(|d| d.running)
    }

    /// Work begins, unless other work still runs. However it ends, the page is free again.
    fn busy(&self, wake: &Wake) -> Option<Free> {
        let mut d = self.done.lock().ok().filter(|d| !d.running)?;
        *d = Outcome { running: true, look: crate::movie::Look::waking(wake.clone()), ..Default::default() };
        Some(Free(self.done.clone(), wake.clone()))
    }

    pub fn run(&mut self, wake: Wake) {
        let Some(done) = self.busy(&wake) else { return };
        let look = done.0.lock().map(|d| d.look.clone()).unwrap_or_default();
        // (Files that wait for the next tool are nothing to this one.)
        let files = if self.tool.no_files() { Vec::new() } else { self.files.clone() };
        let job = work::Job { tool: self.tool, files, with: self.with.clone(), look };
        crate::working::spawn_as(Code::Tool, move || {
            let mut out = Outcome::default();
            let sizes: Vec<u64> = job.files.iter().map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
            if let Err(e) = job.run(&mut out) {
                // (The page says a plain reason itself.)
                if !job.look.stopped() && faults::plain(&e).is_none() {
                    faults::report(Code::Tool, &e);
                }
                out.error = Some(e);
            // (One for each file, and none is missing.)
            } else if out.files.len() == sizes.len() {
                out.before = sizes;
            }
            out.sizes = out.files.iter().map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0)).collect();
            out.fresh = true;
            done.with(out);
        });
    }
}

/// Ends a tool's work on the page, also when that broke off.
struct Free(Arc<Mutex<Outcome>>, Wake);

impl Free {
    fn with(self, out: Outcome) {
        if let Ok(mut d) = self.0.lock() {
            *d = out;
        }
    }
}

impl std::ops::Drop for Free {
    fn drop(&mut self) {
        if let Ok(mut d) = self.0.lock() {
            d.running = false;
        }
        self.1.wake();
    }
}

/// What a button does to the tool page, and a control that gives a value.
fn act(cx: &Context<App>, f: impl Fn(&mut ToolPage) + 'static) -> impl Fn(&mut Window, &mut Cx) + 'static {
    App::on(cx, move |app, _, _| f(&mut app.tool_page))
}
fn put<T: 'static>(cx: &Context<App>, f: impl Fn(&mut ToolPage, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
    App::with(cx, move |app, v, _, _| f(&mut app.tool_page, v))
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn a_fingerprint_matches_as_it_is_published() {
        let file = std::env::temp_dir().join(format!("sharecrab-print-{}", crate::naming::random_u64()));
        std::fs::write(&file, "abc").unwrap();
        let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let right = |expected: String| {
            let mut out = Outcome::default();
            let with = Choices { expected, ..Default::default() };
            work::hash(&work::Job { tool: Tool::Hash, files: vec![file.clone()], with, look: Default::default() }, &mut out).unwrap();
            out.error.is_none()
        };
        assert!(right(sum.to_uppercase()) && right(format!("sha256:{sum}")) && right(format!("{sum}  abc.txt")));
        assert!(right(concat!("SHA512 (abc.txt) = ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a", "2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f").into()));
        assert!(!right("0".repeat(64)) && !right("0".repeat(128)));
        std::fs::remove_file(&file).unwrap();
    }

    /// Only one works at a time: a second one would take the first one's progress and its Cancel button.
    #[test]
    fn one_after_the_other() {
        let (t, w) = (ToolPage::default(), Wake::default());
        let first = t.busy(&w).unwrap();
        assert!(t.works() && t.busy(&w).is_none());
        first.with(Outcome { text: "made".into(), ..Default::default() });
        assert!(!t.works() && t.done.lock().unwrap().text == "made");
        // One that broke off frees the page too.
        drop(t.busy(&w).unwrap());
        assert!(!t.works());
    }

    #[test]
    fn a_small_picture_keeps_its_shape() {
        let dir = std::env::temp_dir().join(format!("sharecrab-small-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("wide.png");
        RgbaImage::new(4000, 500).save(&file).unwrap();
        for ((small, h), is) in [((0, 200), (1600, 200)), ((400, 0), (400, 50)), ((0, 0), (256, 32)), ((400, 400), (400, 50))] {
            let mut out = Outcome::default();
            work::Job { tool: Tool::Thumbnail, files: vec![file.clone()], with: Choices { small, h, ..Default::default() }, look: Default::default() }.run(&mut out).unwrap();
            assert_eq!(image::image_dimensions(&out.files[0]).unwrap(), is, "{small} {h}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Files are worked on side by side, but the new ones come in the order of the chosen ones, each with a name of
    /// its own, and files that can't be read are told while all the others are saved.
    #[test]
    fn many_files_keep_their_order() {
        let dir = std::env::temp_dir().join(format!("sharecrab-many-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = Vec::new();
        for n in 0..12u32 {
            // (Two have the same name with another ending, and the first ones take longest.)
            files.push(dir.join(format!("{}.{}", n / 2, if n % 2 == 0 { "png" } else { "bmp" })));
            RgbaImage::from_pixel(20 + (12 - n) * 40, 30 + n, image::Rgba([n as u8 * 9, 0, 0, 255])).save(&files[n as usize]).unwrap();
        }
        let run = |tool, files: &[PathBuf]| {
            let mut out = Outcome::default();
            let with = Choices { format: "jpg", cols: 2, rows: 1, ..Default::default() };
            let end = work::Job { tool, files: files.to_vec(), with, look: Default::default() }.run(&mut out);
            (end, out.files)
        };
        let (end, made) = run(Tool::Convert, &files);
        assert_eq!((end, made.len()), (Ok(()), 12));
        for (n, made) in made.iter().enumerate() {
            let what = if n % 2 == 0 { "converted" } else { "converted 2" };
            assert_eq!(made.file_name().unwrap().to_string_lossy(), format!("{} ({what}).jpg", n / 2));
            assert_eq!(image::image_dimensions(made).unwrap().1, 30 + n as u32);
        }
        let (_, parts) = run(Tool::Split, &files[..3]);
        let names: Vec<_> = parts.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["0 (part 1).png", "0 (part 2).png", "0 (part 1).bmp", "0 (part 2).bmp", "1 (part 1).png", "1 (part 2).png"]);
        std::fs::write(&files[5], "no picture").unwrap();
        std::fs::write(&files[6], "no picture").unwrap();
        // (Details are taken out of PNGs, and not of BMPs.)
        let png: Vec<_> = files.iter().step_by(2).cloned().collect();
        for (tool, files, all) in [(Tool::Resize, &files[..6], 5), (Tool::Split, &files[..6], 10), (Tool::Strip, &png, 5)] {
            let (end, made) = run(tool, files);
            let broken = if tool == Tool::Strip { &png[3] } else { &files[5] };
            assert!(end.unwrap_err().starts_with(&broken.display().to_string()), "{tool:?}");
            assert_eq!(made.len(), all, "{tool:?}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 12 + 12 + 6 + 5 + 10 + 5);
        files.iter().take(8).for_each(|f| std::fs::write(f, "no picture").unwrap());
        let (end, made) = run(Tool::Convert, &files);
        assert_eq!((end.unwrap_err().lines().count(), made.len()), (6, 4));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run works on its own thread and leaves the new picture beside the original.
    #[test]
    fn runs_on_the_chosen_files() {
        let dir = std::env::temp_dir().join(format!("sharecrab-tools-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("a.png");
        RgbaImage::from_pixel(40, 20, image::Rgba([200, 10, 10, 255])).save(&from).unwrap();
        let mut t = ToolPage { with: Choices { w: 20, ..Default::default() }, ..Default::default() };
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

    #[test]
    fn a_moving_picture_is_said_to_become_a_still_one() {
        let still = std::env::temp_dir().join(format!("sharecrab-moves-{:x}.gif", crate::naming::random_u64()));
        let moving = still.with_extension("two.gif");
        for (file, pictures) in [(&still, 1), (&moving, 2)] {
            let mut made = image::codecs::gif::GifEncoder::new(std::fs::File::create(file).unwrap());
            made.encode_frames((0..pictures).map(|n| image::Frame::new(RgbaImage::from_pixel(40, 20, image::Rgba([n * 200, 10, 10, 255]))))).unwrap();
        }
        let says = |file: &PathBuf| {
            let mut out = Outcome::default();
            let with = Choices { w: 20, ..Default::default() };
            work::Job { tool: Tool::Resize, files: vec![file.clone()], with, look: Default::default() }.run(&mut out).unwrap();
            out.files.iter().chain([file]).for_each(|f| std::fs::remove_file(f).unwrap());
            out.text
        };
        assert_eq!(says(&still), "");
        assert!(says(&moving).contains("first picture"));
        // Also when a later file can't be read.
        let broken = still.with_extension("three.gif");
        std::fs::write(&broken, "none").unwrap();
        let mut made = image::codecs::gif::GifEncoder::new(std::fs::File::create(&moving).unwrap());
        made.encode_frames((0..2).map(|n| image::Frame::new(RgbaImage::from_pixel(40, 20, image::Rgba([n * 200, 10, 10, 255]))))).unwrap();
        drop(made);
        let (mut out, with) = (Outcome::default(), Choices { w: 20, ..Default::default() });
        work::Job { tool: Tool::Resize, files: vec![moving.clone(), broken.clone()], with, look: Default::default() }.run(&mut out).unwrap_err();
        out.files.iter().chain([&moving, &broken]).for_each(|f| std::fs::remove_file(f).unwrap());
        assert!(out.text.contains("first picture"));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_saved_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("sharecrab-shut-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<_> = (0..3).map(|n| dir.join(format!("{n}.png"))).collect();
        files.iter().for_each(|f| RgbaImage::new(4, 4).save(f).unwrap());
        let may = |mode| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        may(0o555);
        let shut = std::fs::write(dir.join("x"), "").is_err();
        let end = work::Job { tool: Tool::Resize, files, with: Choices::default(), look: Default::default() }.run(&mut Outcome::default());
        may(0o755);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!shut || end.is_err_and(|e| e.contains("1.png")));
    }
}
