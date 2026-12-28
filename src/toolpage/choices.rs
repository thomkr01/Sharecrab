//! What is chosen for the tools before they run, and the controls for it. Tools share a value where
//! they ask for the same thing, so it stays when another tool is taken.

use super::picker::picker;
use super::{ToolPage, App};
use crate::convert::Format;
use crate::faults::Code;
use crate::hardware::{Hardware, Here};
use crate::icons::{geo::*, *};
use crate::imgtools::Effect;
use crate::settings::Settings;
use crate::style::*;
use crate::ui::{ask, card_below, card_box, card_head, card_switch};
use gpui::{div, prelude::*, px, App as Cx, Context, Div, Window};
use std::ops::RangeInclusive;

/// How wide thumbnails are made at first.
pub(super) const SMALL_WIDTH: u32 = 256;

#[derive(Clone)]
pub(super) struct Choices {
    pub w: u32,
    pub h: u32,
    /// The width of thumbnails.
    pub small: u32,
    pub format: &'static str,
    pub vertical: bool,
    pub gap: u32,
    pub cols: u32,
    pub rows: u32,
    pub text: String,
    pub size: f32,
    pub opacity: f32,
    pub effect: Effect,
    pub strength: f32,
    pub pad: u32,
    pub radius: f32,
    pub colours: [[u8; 3]; 2],
    pub expected: String,
    /// Seconds: from, to (0 = the end); and frames a second for GIFs.
    pub from: f64,
    pub to: f64,
    pub fps: f64,
    /// Window inspector: the window in front a few seconds after Run (else every window).
    pub later: bool,
    /// Background remover: the model and the graphics card.
    pub model: (String, bool),
    /// Video converter: format and quality (indexes), width, sound, and where ffmpeg is, as chosen in Settings.
    pub vformat: usize,
    pub vquality: usize,
    pub vwidth: u32,
    pub sound: bool,
    pub ffmpeg: String,
    /// For GIFs, as chosen in Settings.
    pub plain_colours: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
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
            effect: Effect::Grey,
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
            vformat: Format::ALL.iter().position(|f| *f == Format::USUAL).unwrap_or(0),
            vquality: 2,
            vwidth: 0,
            sound: true,
            ffmpeg: String::new(),
            plain_colours: false,
        }
    }
}

impl Choices {
    pub fn video_format(&self) -> Format {
        Format::ALL[self.vformat]
    }
}

// ------------------------------------------------------------- what the controls share

/// What a button chooses, and a control that gives a value.
fn act(cx: &Context<App>, f: impl Fn(&mut Choices) + 'static) -> impl Fn(&mut Window, &mut Cx) + 'static {
    super::act(cx, move |t| f(&mut t.with))
}
fn put<T: 'static>(cx: &Context<App>, f: impl Fn(&mut Choices, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
    super::put(cx, move |t, v| f(&mut t.with, v))
}

/// A box for a whole number.
fn whole(id: &'static str, v: u32, range: RangeInclusive<f64>, cx: &Context<App>, at: fn(&mut Choices) -> &mut u32) -> NumBox {
    num(id, v as f64, range, put(cx, move |c, v: f64| *at(c) = v as u32)).boxed()
}

/// Pictures a second, `most` at most.
fn rate(c: &Choices, most: f64, cx: &Context<App>) -> NumBox {
    num("fps", c.fps.min(most), 1.0..=most, put(cx, |c, v| c.fps = v)).tenths().boxed()
}

/// "From [..] to [..]", added to a row.
fn span(d: Div, c: &Choices, cx: &Context<App>) -> Div {
    let seconds = |id: &'static str, v: f64, at: fn(&mut Choices) -> &mut f64| num(id, v, 0.0..=86_400.0, put(cx, move |c, v| *at(c) = v)).step(0.1).suffix(" s");
    let to = seconds("to", c.to, |c| &mut c.to).fmt(|v| if v <= 0.0 { "the end".into() } else { format!("{v:.1} s") });
    d.child(text("From")).child(seconds("from", c.from, |c| &mut c.from).boxed()).child(text("to")).child(to.boxed())
}

fn width_and_height(width: NumBox, c: &Choices, cx: &Context<App>) -> Div {
    wrap().child(text("Width")).child(width).child(text("Height")).child(whole("height", c.h, 0.0..=20_000.0, cx, |c| &mut c.h))
}

/// So many across and down, `most` of each at most. (Another tool can have left more.)
fn grid(c: &Choices, most: f64, cx: &Context<App>) -> Div {
    wrap().child(text("Columns")).child(whole("cols", c.cols.min(most as u32), 1.0..=most, cx, |c| &mut c.cols)).child(text("Rows")).child(whole("rows", c.rows.min(most as u32), 1.0..=most, cx, |c| &mut c.rows))
}

// ------------------------------------------------------------- the controls of each tool (table.rs)

pub(super) fn size(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    width_and_height(whole("width", c.w, 0.0..=20_000.0, cx, |c| &mut c.w), c, cx)
}

pub(super) fn small_size(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    width_and_height(whole("small-width", c.small, 0.0..=20_000.0, cx, |c| &mut c.small), c, cx)
}

pub(super) fn format(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    wrap().children(["png", "jpg", "webp", "bmp", "gif"].map(|f| btn(f.to_uppercase()).choice(page.with.format == f).click(act(cx, move |c| c.format = f))))
}

pub(super) fn layout(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    wrap()
        .child(btn("Below each other").choice(c.vertical).click(act(cx, |c| c.vertical = true)))
        .child(btn("Side by side").choice(!c.vertical).click(act(cx, |c| c.vertical = false)))
        .child(text("Gap"))
        .child(whole("gap", c.gap, 0.0..=500.0, cx, |c| &mut c.gap))
}

pub(super) fn parts(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    grid(&page.with, 50.0, cx)
}

pub(super) fn sheet(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    grid(&page.with, 10.0, cx)
}

pub(super) fn watermark(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    wrap()
        .child(text("Text"))
        .child(field("text", c.text.clone(), put(cx, |c, v| c.text = v)).width(280.0))
        .child(text("Size"))
        .child(num("size", c.size as f64, 8.0..=300.0, put(cx, |c, v| c.size = v as f32)).tenths().boxed())
        .child(num("opacity", c.opacity as f64, 0.1..=1.0, put(cx, |c, v| c.opacity = v as f32)).step(0.01).fmt(|v| format!("{v:.2}")).slider(100.0))
        .child(text("strength"))
}

pub(super) fn effect(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    wrap()
        .child(dropdown("which-effect", Effect::ALL.map(Effect::label), Effect::ALL.iter().position(|e| *e == c.effect), put(cx, |c, i: usize| c.effect = Effect::ALL[i])).width(180.0))
        .when_some(c.effect.strengths(), |d, most| d.child(num("strength", f64::from(c.strength).max(*most.start()), most, put(cx, |c, v| c.strength = v as f32)).tenths().slider(100.0)).child(text("strength")))
}

pub(super) fn beautify(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let c = &page.with;
    wrap()
        .child(text("Space around"))
        .child(whole("pad", c.pad, 0.0..=400.0, cx, |c| &mut c.pad))
        .child(text("Corners"))
        .child(num("radius", c.radius as f64, 0.0..=200.0, put(cx, |c, v| c.radius = v as f32)).tenths().boxed())
        .children(c.colours.iter().enumerate().map(|(i, [r, g, b])| {
            let c = Color32::from_rgb(*r, *g, *b);
            let set = put(cx, move |to, c: Color32| to.colours[i] = [c.r(), c.g(), c.b()]);
            let face = div().w(px(40.0)).h(px(18.0)).rounded(px(ROUND_BAR)).bg(c).border_1().border_color(pal().button).cursor_pointer();
            popup(("colour", i), face, move |_, _| picker("pick", c, set).into_any_element())
        }))
}

pub(super) fn fingerprint(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    wrap().child(field("expected", page.with.expected.clone(), put(cx, |c, v| c.expected = v)).width(280.0))
}

pub(super) fn part(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    span(wrap(), &page.with, cx)
}

pub(super) fn gif(page: &mut ToolPage, s: &Settings, cx: &Context<App>) -> Div {
    page.with.plain_colours = s.plain_gifs();
    let c = &page.with;
    span(wrap(), c, cx).child(text("Frames a second")).child(rate(c, Format::Gif.most_rate(), cx)).child(text("Width (0 = as it is)")).child(whole("width", c.w, 0.0..=4000.0, cx, |c| &mut c.w))
}

pub(super) fn windows(page: &mut ToolPage, _: &Settings, cx: &Context<App>) -> Div {
    let later = page.with.later;
    wrap()
        .child(btn("The window in front 3 seconds after Inspect").choice(later).click(act(cx, |c| c.later = true)))
        .child(btn("Every window on screen").choice(!later).click(act(cx, |c| c.later = false)))
}

pub(super) fn model(page: &mut ToolPage, s: &Settings, cx: &Context<App>) -> Div {
    const GPU: &str = crate::sys::Depends::BackgroundOnCard.name();
    page.with.model = (s.bg_model.trim().to_string(), s.bg_gpu);
    let choose = App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().add_filter("Model", &crate::sys::files::kinds(&["onnx"])).pick_file(), |app, f, cx| app.edit(cx, |s| s.bg_model = f.display().to_string())));
    let model = wrap()
        .child(text("Model"))
        .child(field("model", s.bg_model.clone(), App::put(cx, |s, v| s.bg_model = v)).hint("an .onnx file").width(300.0))
        .child(btn("Choose\u{2026}").click(choose))
        .children(crate::sys::shows(GPU).then(|| check("gpu", s.bg_gpu, GPU, App::put(cx, |s, v| s.bg_gpu = v))));
    let downloading = page.downloading;
    let now = s.bg_model.clone();
    let download = App::on(cx, move |app, _, cx| {
        app.tool_page.downloading = true;
        let before = now.clone();
        crate::ui::in_background_as(cx, Code::Background, crate::bgremove::download_small, move |app, got, cx| {
            app.tool_page.downloading = false;
            match got {
                // (One that was chosen meanwhile stays.)
                Some(Ok(p)) => app.edit(cx, |s| if s.bg_model == before { s.bg_model = p.display().to_string() }),
                Some(Err(e)) => app.toast(format!("Couldn't download the model: {e}"), true),
                None => {}
            }
        })
    });
    let download = btn(if downloading { "Downloading\u{2026}" } else { "Download it" }).small().enabled(!downloading).click(download);
    let says = small("Like ShareX, it runs a model you choose. A small free one (U\u{00B2}-Netp, 4.6 MB):").text_color(pal().text);
    let here = Here { card: crate::bgremove::card(), ..Default::default() };
    let instead = crate::sys::shows(GPU).then(|| Hardware::CardForBackgrounds.note(&s.wants(), &here)).flatten();
    col().child(model).children(instead.map(|says| small(says).text_color(pal().text))).child(wrap().child(says).child(download))
}

/// The video converter's cards: format and quality, size and part, sound or pictures a second.
pub(super) fn video(page: &mut ToolPage, s: &Settings, wake: &Wake, cx: &Context<App>) -> Vec<Div> {
    use crate::convert::QUALITY;
    let c = &mut page.with;
    c.plain_colours = s.plain_gifs();
    c.ffmpeg.clone_from(&s.ffmpeg_path);
    let f = c.video_format();
    let mut ffmpeg = None;
    if f == Format::Av1 {
        // (Also when the graphics card makes it: it may refuse this video.)
        let w = wake.clone();
        ffmpeg = crate::convert::found_ffmpeg(&s.ffmpeg_path, move || w.wake());
    }
    let w = wake.clone();
    let note = ffmpeg.filter(|_| f.needs_ffmpeg(move || w.wake()) == Some(true)).map(|found| match found {
        Some(p) => small(format!("Made with ffmpeg: {}", p.display())).text_color(pal().text),
        None => text("This graphics card can't make AV1, so it needs ffmpeg, and none was found (Settings \u{203A} Screen recording).").text_color(pal().red),
    });
    let which = dropdown("video-format", Format::ALL.iter().map(|f| f.label()), Some(c.vformat), put(cx, |c, i| c.vformat = i)).width(220.0);
    let quality = (!f.animation()).then(|| wrap().children(QUALITY.iter().enumerate().map(|(i, q)| btn(q.0).choice(c.vquality == i).click(act(cx, move |c| c.vquality = i)))));
    let sub = if f.animation() { "GIF, WebP and PNG are moving pictures, without sound." } else { "Higher quality makes a bigger file." };
    let under = col().children(quality).children(note);
    let format = card_box()
        .child(row().gap(px(CARD_GAP)).child(card_head("\u{E8B9}", "Format and quality", sub)).child(which))
        .child(div().mt(px(CARD_ROUND)).pl(px(CARD_INDENT)).child(under));
    let width = wrap().child(text("Width")).child(whole("vwidth", c.vwidth, 0.0..=8192.0, cx, |c| &mut c.vwidth));
    let size = card_below("\u{E740}", "Size and part", "Width 0 keeps the size. Times are in seconds.", span(width, c, cx));
    let last = if f.animation() {
        card_below("\u{E916}", "Pictures a second", "More makes it smoother and bigger.", wrap().child(rate(c, f.most_rate(), cx)))
    } else {
        card_switch("sound", "\u{E767}", "Sound", "Keep the video's sound.", c.sound, put(cx, |c, v| c.sound = v))
    };
    vec![format, size, last]
}
