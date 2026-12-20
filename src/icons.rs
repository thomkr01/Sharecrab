//! Sharecrab's own controls, drawn with GPUI: icons beside text, buttons, switches, text boxes,
//! sliders, number boxes, dropdowns, menus, scroll areas and questions. GPUI brings none of these.

use geo::*;
use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, quad, relative, size, AnyElement, App, BorderStyle, Bounds, BoxShadow, ClickEvent, ClipboardItem, ContentMask, Context, CursorStyle, Div, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FontWeight, GlobalElementId, HitboxBehavior, KeyDownEvent, LayoutId, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, Point, RenderImage, ScrollEvent, ScrollHandle, SharedString, Stateful, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// GPUI on Windows, for every process that shows its windows.
pub fn run(start: impl FnOnce(&mut App) + 'static) {
    let windows = gpui_platform_windows::WindowsPlatform::new(false).expect("the window system couldn't start");
    gpui::Application::new_inaccessible(Rc::new(windows)).run(|cx| {
        // Text in shades of its own colour, without coloured edges.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        // The pointer stays in sight while typing.
        cx.set_cursor_hide_mode(gpui::CursorHideMode::Never);
        start(cx)
    });
}

pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Set<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

// ------------------------------------------------------------- colours, fonts, waking the window

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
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
    /// Text boxes, buttons (and under the pointer), and menus and dialogs.
    pub field: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    pub window: Color32,
}

pub const DARK: Palette = Palette {
    dark: true,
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
    field: Color32::from_rgb(0x1A, 0x1A, 0x1A),
    button: Color32::from_rgb(0x3C, 0x3C, 0x3C),
    button_hover: Color32::from_rgb(0x48, 0x48, 0x48),
    window: Color32::from_rgb(0x2A, 0x2A, 0x2A),
};

pub const LIGHT: Palette = Palette {
    dark: false,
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
    field: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    button: Color32::from_rgb(0xE6, 0xE6, 0xE6),
    button_hover: Color32::from_rgb(0xDA, 0xDA, 0xDA),
    window: Color32::from_rgb(0xFF, 0xFF, 0xFF),
};

impl Palette {
    /// What's chosen: a selected button, selected text.
    pub fn select(&self) -> Color32 {
        self.accent.gamma_multiply(0.6)
    }
}

thread_local! {
    static PAL: Cell<Palette> = const { Cell::new(DARK) };
}

/// The colours in use (the theme).
pub fn pal() -> Palette {
    PAL.with(|p| p.get())
}

pub fn set_theme(dark: bool) {
    PAL.with(|p| p.set(if dark { DARK } else { LIGHT }));
}

/// The text sizes: ordinary, and the small lines under it.
pub const BODY: f32 = 14.0;
pub const SMALL: f32 = 12.5;
pub const RED: Color32 = Color32::from_rgb(0xE5, 0x73, 0x73);

fn font_there(file: &str) -> bool {
    std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into()).join("Fonts").join(file).exists()
}

/// Arial: plain and easy to read, small text included; Segoe UI when it's missing.
pub fn text_font() -> &'static str {
    static F: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    F.get_or_init(|| if font_there("arial.ttf") { "Arial" } else { "Segoe UI" })
}

/// Windows' own icons.
pub fn icon_font() -> &'static str {
    static F: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    F.get_or_init(|| if font_there("segmdl2.ttf") { "Segoe MDL2 Assets" } else { "Segoe Fluent Icons" })
}

/// Wakes the window from any thread: something is waiting for it.
#[derive(Clone, Default)]
pub struct Wake(Arc<Mutex<(bool, Option<std::task::Waker>)>>);

impl Wake {
    pub fn wake(&self) {
        let waker = {
            let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
            g.0 = true;
            g.1.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    /// Until someone calls `wake` (or at once, when someone has since the last time).
    pub async fn wait(&self) {
        std::future::poll_fn(|cx| {
            let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if std::mem::take(&mut g.0) {
                std::task::Poll::Ready(())
            } else {
                g.1 = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await
    }
}

// ------------------------------------------------------------- pictures

/// A picture ready to draw, with smaller copies: shown smaller than it is, the closest copy is
/// used, so it stays clear (no grain or shimmer) instead of skipping pixels.
#[derive(Clone)]
pub struct Pic {
    pub size: [u32; 2],
    levels: Vec<Arc<RenderImage>>,
}

/// GPUI keeps pictures as blue, green, red.
fn render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

impl Pic {
    pub fn new(img: &image::RgbaImage) -> Pic {
        let mut levels = vec![render_image(img.clone())];
        let mut last = None::<image::RgbaImage>;
        loop {
            let from = last.as_ref().unwrap_or(img);
            let (w, h) = from.dimensions();
            if w.max(h) <= 256 || w < 2 || h < 2 {
                break;
            }
            let half = image::imageops::resize(from, w / 2, h / 2, image::imageops::FilterType::Triangle);
            levels.push(render_image(half.clone()));
            last = Some(half);
        }
        Pic { size: [img.width(), img.height()], levels }
    }

    /// Without smaller copies: for one that changes often or is never shown smaller.
    pub fn exact(img: &image::RgbaImage) -> Pic {
        Pic { size: [img.width(), img.height()], levels: vec![render_image(img.clone())] }
    }

    /// The copy for this many screen pixels across: the smallest that isn't smaller.
    pub fn at(&self, wide: f32) -> Arc<RenderImage> {
        self.levels.iter().rev().find(|l| l.size(0).width.0 as f32 >= wide - 0.5).unwrap_or(&self.levels[0]).clone()
    }

    /// Take it off the graphics card (it isn't by itself). Once the windows are done with what
    /// they're doing, so every one of them lets go of it.
    pub fn free(&self, cx: &mut App) {
        let levels = self.levels.clone();
        cx.defer(move |cx| {
            for l in levels {
                cx.drop_image(l, None);
            }
        });
    }

    /// Shown in a box this big at most, never enlarged.
    pub fn fit(&self, w: f32, h: f32) -> Div {
        let [iw, ih] = self.size.map(|v| v as f32);
        let k = (w / iw).min(h / ih).min(1.0);
        self.sized(iw * k, ih * k)
    }

    pub fn sized(&self, w: f32, h: f32) -> Div {
        let pic = self.clone();
        div().flex_none().w(px(w)).h(px(h)).child(canvas(|_, _, _| {}, move |b, _, window, cx| Brush { window, cx }.pic(b.into(), &pic, 0.0)).size_full())
    }
}

// ------------------------------------------------------------- drawing

impl From<Pos2> for Point<Pixels> {
    fn from(p: Pos2) -> Self {
        point(px(p.x), px(p.y))
    }
}
impl From<Point<Pixels>> for Pos2 {
    fn from(p: Point<Pixels>) -> Self {
        pos2(p.x.into(), p.y.into())
    }
}
impl From<Rect> for Bounds<Pixels> {
    fn from(r: Rect) -> Self {
        Bounds { origin: r.min.into(), size: size(px(r.width()), px(r.height())) }
    }
}
impl From<Bounds<Pixels>> for Rect {
    fn from(b: Bounds<Pixels>) -> Self {
        Rect::from_min_size(b.origin.into(), vec2(b.size.width.into(), b.size.height.into()))
    }
}

/// Where text goes against its point.
#[derive(Clone, Copy, PartialEq)]
pub enum At {
    LeftTop,
    LeftMid,
    Mid,
    MidTop,
    RightMid,
}

/// Draws straight on the window (charts, the editor, the colour wheel), in window positions.
pub struct Brush<'a> {
    pub window: &'a mut Window,
    pub cx: &'a mut App,
}

impl Brush<'_> {
    pub fn fill(&mut self, r: Rect, round: f32, c: Color32) {
        self.rect(r, round, c, 0.0, Color32::TRANSPARENT);
    }

    /// A box and its edge (drawn inside it).
    pub fn rect(&mut self, r: Rect, round: f32, fill: Color32, w: f32, edge: Color32) {
        if r.is_positive() {
            self.window.paint_quad(quad(Bounds::from(r), px(round), fill, px(w), edge, BorderStyle::Solid));
        }
    }

    pub fn edge(&mut self, r: Rect, round: f32, w: f32, c: Color32) {
        self.rect(r, round, Color32::TRANSPARENT, w, c);
    }

    pub fn dot(&mut self, at: Pos2, r: f32, c: Color32) {
        self.fill(Rect::from_center_size(at, Vec2::splat(r * 2.0)), r, c);
    }

    /// A circle's line, its middle `r` from `at`.
    pub fn ring(&mut self, at: Pos2, r: f32, w: f32, c: Color32) {
        let o = r + w / 2.0;
        self.edge(Rect::from_center_size(at, Vec2::splat(o * 2.0)), o, w, c);
    }

    pub fn line(&mut self, a: Pos2, b: Pos2, w: f32, c: Color32) {
        // Straight ones as boxes: sharp on whole pixels.
        if a.x == b.x || a.y == b.y {
            let half = if a.x == b.x { vec2(w / 2.0, 0.0) } else { vec2(0.0, w / 2.0) };
            let r = Rect::from_two_pos(a, b);
            return self.fill(Rect::from_min_max(r.min - half, r.max + half), 0.0, c);
        }
        self.path(&[a, b], false, w, c);
    }

    pub fn path(&mut self, pts: &[Pos2], closed: bool, w: f32, c: Color32) {
        self.built(PathBuilder::stroke(px(w)), pts, closed, c);
    }

    pub fn dashed(&mut self, pts: &[Pos2], closed: bool, w: f32, dash: f32, gap: f32, c: Color32) {
        self.built(PathBuilder::stroke(px(w)).dash_array(&[px(dash), px(gap)]), pts, closed, c);
    }

    pub fn poly(&mut self, pts: &[Pos2], c: Color32) {
        if pts.len() > 2 {
            self.built(PathBuilder::fill(), pts, true, c);
        }
    }

    fn built(&mut self, mut b: PathBuilder, pts: &[Pos2], closed: bool, c: Color32) {
        if pts.len() < 2 || pts.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return;
        }
        b.move_to(pts[0].into());
        for p in &pts[1..] {
            b.line_to((*p).into());
        }
        if closed {
            b.close();
        }
        if let Ok(p) = b.build() {
            self.window.paint_path(p, c);
        }
    }

    fn shape(&mut self, s: &str, size: f32, c: Color32, family: &'static str, bold: bool) -> gpui::ShapedLine {
        let mut font = gpui::font(family);
        if bold {
            font.weight = FontWeight::BOLD;
        }
        let s: SharedString = s.replace('\n', " ").into();
        let run = TextRun { len: s.len(), font, color: c.into(), background_color: None, underline: None, strikethrough: None };
        self.window.text_system().shape_line(s, px(size), &[run], None)
    }

    pub fn measure(&mut self, s: &str, size: f32) -> Vec2 {
        vec2(self.shape(s, size, Color32::WHITE, text_font(), false).width.into(), size * 1.2)
    }

    pub fn text(&mut self, at: Pos2, how: At, s: &str, size: f32, c: Color32) -> Rect {
        self.text_as(at, how, s, size, c, false)
    }

    pub fn text_as(&mut self, at: Pos2, how: At, s: &str, size: f32, c: Color32, bold: bool) -> Rect {
        let line = self.shape(s, size, c, text_font(), bold);
        let d = vec2(line.width.into(), size * 1.2);
        let min = match how {
            At::LeftTop => at,
            At::LeftMid => at - vec2(0.0, d.y / 2.0),
            At::Mid => at - d / 2.0,
            At::MidTop => at - vec2(d.x / 2.0, 0.0),
            At::RightMid => at - vec2(d.x, d.y / 2.0),
        };
        let _ = line.paint(min.into(), px(d.y), TextAlign::Left, None, self.window, self.cx);
        Rect::from_min_size(min, d)
    }

    /// One of Windows' icons, centred. Each is designed on the same square, as wide and tall as
    /// the font size: that square's corner goes on a whole screen pixel, as in Windows itself.
    pub fn icon(&mut self, at: Pos2, icon: &str, size: f32, c: Color32) {
        let (g, own) = glyph(icon);
        let line = self.shape(&g, size, c, if own { icon_font() } else { text_font() }, false);
        let k = self.window.scale_factor();
        let w: f32 = if own { size } else { line.width.into() };
        let corner = at - vec2(w, size) / 2.0;
        let corner = pos2((corner.x * k).round() / k, (corner.y * k).round() / k);
        let _ = line.paint(corner.into(), px(size), TextAlign::Left, None, self.window, self.cx);
    }

    pub fn pic(&mut self, r: Rect, pic: &Pic, round: f32) {
        let img = pic.at(r.width() * self.window.scale_factor());
        let _ = self.window.paint_image(r.into(), r.into(), px(round).into(), img, 0, false);
    }

    /// Draw only inside `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Brush)) {
        let cx = &mut *self.cx;
        self.window.with_content_mask(Some(ContentMask { bounds: r.into() }), |window| f(&mut Brush { window, cx }));
    }
}

// ------------------------------------------------------------- icons and text

/// "🎥  Screen recording" → the icon and the text.
pub fn split(label: &str) -> (&str, &str) {
    match label.split_once(' ') {
        Some((i, t)) => (i, t.trim_start()),
        None => (label, ""),
    }
}

/// The picture in Windows' icon font for an icon or emoji, and whether it is one of that font's.
fn glyph(icon: &str) -> (SharedString, bool) {
    let c = icon.chars().next().unwrap_or(' ');
    if ('\u{E000}'..='\u{F8FF}').contains(&c) {
        return (icon.to_string().into(), true);
    }
    let own = match c {
        '🎥' => "\u{E714}",
        '📋' => "\u{E77F}",
        '🌐' => "\u{E774}",
        '📁' | '📂' => "\u{E8B7}",
        '🗔' => "\u{E737}",
        '⏱' => "\u{E916}",
        '✖' | '✕' => "\u{E711}",
        '➕' => "\u{E710}",
        '✔' | '✓' => "\u{E73E}",
        '⚠' => "\u{E7BA}",
        '⏹' => "\u{E71A}",
        '★' => "\u{E735}",
        '☆' => "\u{E734}",
        '🔍' | '🔎' => "\u{E721}",
        '🗑' => "\u{E74D}",
        '💾' => "\u{E74E}",
        '🔗' => "\u{E71B}",
        '✏' | '🖊' | '🖉' => "\u{E70F}",
        '🖼' => "\u{E8B9}",
        '📷' => "\u{E722}",
        '⬅' => "\u{E72B}",
        '↩' | '⮪' => "\u{E7A7}",
        '↪' | '⮫' => "\u{E7A6}",
        '▶' => "\u{E768}",
        '⏸' => "\u{E769}",
        '📌' => "\u{E718}",
        '⚙' => "\u{E713}",
        '🔄' | '⟳' => "\u{E72C}",
        '📤' => "\u{E898}",
        '⬇' | '📥' => "\u{E896}",
        '▾' => "\u{E70D}",
        _ => return (icon.to_string().into(), false),
    };
    (own.into(), true)
}

/// An icon on its square, for rows and buttons.
pub fn icon(i: &str, size: f32, c: Color32) -> Div {
    let (g, own) = glyph(i);
    let d = div().flex_none().h(px(size)).line_height(px(size)).text_size(px(size)).text_color(c).whitespace_nowrap();
    if own { d.w(px(size)).font_family(icon_font()) } else { d }.child(g)
}

/// The icon a label starts with, if it does.
fn lead(label: &str) -> (Option<String>, String) {
    let (i, t) = split(label);
    if glyph(i).1 { (Some(i.into()), t.into()) } else { (None, label.into()) }
}

pub fn text(s: impl Into<SharedString>) -> Div {
    div().min_w_0().child(s.into())
}
pub fn weak(s: impl Into<SharedString>) -> Div {
    text(s).text_color(pal().weak)
}
pub fn small(s: impl Into<SharedString>) -> Div {
    weak(s).text_size(px(SMALL))
}
pub fn strong(s: impl Into<SharedString>) -> Div {
    text(s).font_weight(FontWeight::BOLD)
}
/// Text with its icon in front: "⚠ Taken by another program".
pub fn label(s: &str, c: Color32) -> Div {
    let (i, t) = lead(s);
    row().gap(px(6.0)).text_color(c).children(i.map(|i| icon(&i, BODY, c))).child(text(t))
}
/// Side by side, on one middle line.
pub fn row() -> Div {
    div().flex().flex_row().items_center().gap(px(8.0))
}
/// The same, going on below when it's too wide.
pub fn wrap() -> Div {
    row().flex_wrap().gap_y(px(6.0))
}
/// Under each other.
pub fn col() -> Div {
    div().flex().flex_col().gap(px(6.0))
}
pub fn gap(h: f32) -> Div {
    div().flex_none().h(px(h))
}
pub fn rule() -> Div {
    div().flex_none().h(px(1.0)).w_full().bg(pal().sep)
}

struct Tip(SharedString);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        // Beside the pointer, not under it.
        div().pl(px(8.0)).pt(px(14.0)).child(
            div().max_w(px(380.0)).px(px(9.0)).py(px(6.0)).rounded(px(5.0)).bg(p.window).border_1().border_color(p.button_hover).font_family(text_font()).text_size(px(SMALL)).text_color(p.text).line_height(relative(1.3)).child(self.0.clone()),
        )
    }
}

/// What a thing says while the pointer rests on it.
pub trait Tipped: StatefulInteractiveElement {
    fn tip(self, s: impl Into<SharedString>) -> Self {
        let s: SharedString = s.into();
        if s.is_empty() {
            return self;
        }
        self.tooltip(move |_, cx| cx.new(|_| Tip(s.clone())).into())
    }
}
impl<T: StatefulInteractiveElement> Tipped for T {}

pub fn link(id: impl Into<ElementId>, s: &str, act: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    reach(label(s, pal().accent).id(id).relative()).cursor_pointer().hover(|d| d.underline()).on_click(move |_, w, cx| act(w, cx))
}

pub fn hyperlink(s: &str, url: &str) -> Stateful<Div> {
    let u = url.to_string();
    link(SharedString::from(format!("link-{url}")), s, move |_, _| crate::tasks::open_url(&u))
}

// ------------------------------------------------------------- buttons, ticks, switches

#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    icon: Option<String>,
    label: SharedString,
    small: bool,
    strong: bool,
    fill: Option<Color32>,
    on: bool,
    off: bool,
    flat: bool,
    tip: SharedString,
    size: Option<(f32, f32)>,
    click: Option<Act>,
}

/// A button; a label like "➕ Add" gets its icon in front. Its id is its label unless given.
pub fn btn(s: impl Into<SharedString>) -> Btn {
    let s: SharedString = s.into();
    let (icon, label) = lead(&s);
    Btn { id: s.into(), icon, label: label.into(), small: false, strong: false, fill: None, on: false, off: false, flat: false, tip: "".into(), size: None, click: None }
}

impl Btn {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    /// The main button of a question: filled, bold.
    pub fn main(mut self) -> Self {
        self.strong = true;
        self.fill = Some(pal().select());
        self
    }
    pub fn fill(mut self, c: Color32) -> Self {
        self.fill = Some(c);
        self
    }
    /// One of several to choose from: marked when it's the chosen one, plain otherwise.
    pub fn choice(mut self, on: bool) -> Self {
        self.on = on;
        self.flat = true;
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.off = !on;
        self
    }
    pub fn tip(mut self, s: impl Into<SharedString>) -> Self {
        self.tip = s.into();
        self
    }
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.size = Some((w, h));
        self
    }
    pub fn click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Btn {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = pal();
        let back = if self.on { p.select() } else { self.fill.unwrap_or(if self.flat { Color32::TRANSPARENT } else { p.button }) };
        let over = if self.on || self.fill.is_some() { back.lerp_to_gamma(Color32::WHITE, 0.12) } else { p.button_hover };
        let c = if self.off { p.text.gamma_multiply(0.4) } else { p.text };
        let mut d = div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .px(px(if self.label.is_empty() { 7.0 } else { 10.0 }))
            .py(px(if self.small { 1.0 } else { 4.0 }))
            .min_h(px(if self.small { 20.0 } else { 26.0 }))
            .rounded(px(4.0))
            .bg(back)
            .text_color(c)
            .whitespace_nowrap()
            .children(self.icon.map(|i| icon(&i, BODY, c)));
        if !self.label.is_empty() {
            d = d.child(self.label);
        }
        if self.strong {
            d = d.font_weight(FontWeight::BOLD);
        }
        if let Some((w, h)) = self.size {
            d = d.min_w(px(w)).h(px(h));
        }
        if !self.off {
            d = d.cursor_pointer().hover(move |s| s.bg(over));
            if let Some(f) = self.click {
                d = reach(d.relative()).on_click(move |_, w, cx| f(w, cx));
            }
        }
        d.tip(self.tip)
    }
}

/// A box to tick, with its text.
pub fn check(id: impl Into<ElementId>, on: bool, s: impl Into<SharedString>, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let p = pal();
    let s: SharedString = s.into();
    let mut d = row().id(id).gap(px(6.0)).min_h(px(22.0)).flex_none().max_w_full().cursor_pointer().child(
        div().flex().flex_none().items_center().justify_center().size(px(16.0)).rounded(px(3.0)).border_1().border_color(if on { p.accent } else { p.weak }).bg(if on { p.accent } else { p.field }).children(on.then(|| icon("✔", 11.0, if p.dark { p.bg } else { Color32::WHITE }))),
    );
    if !s.is_empty() {
        d = d.child(text(s));
    }
    reach(d.relative()).on_click(move |_, w, cx| set(!on, w, cx))
}

/// An On/Off switch, as Windows settings have.
#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    set: Set<bool>,
}
pub fn switch(id: impl Into<ElementId>, on: bool, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> Switch {
    Switch { id: id.into(), on, set: Rc::new(set) }
}
impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let on = self.on;
        // The knob glides over when it's switched.
        let st = window.use_keyed_state(self.id.clone(), cx, |_, _| (on, None::<Instant>));
        let t = st.update(cx, |s, _| {
            if s.0 != on {
                *s = (on, Some(Instant::now()));
            }
            s.1.map(|at| (at.elapsed().as_secs_f32() / 0.1).min(1.0)).unwrap_or(1.0)
        });
        if t < 1.0 {
            window.request_animation_frame();
        }
        let x = if on { t } else { 1.0 - t };
        let set = self.set;
        reach(row().id(self.id).relative())
            .flex_none()
            .cursor_pointer()
            .child(if on { "On" } else { "Off" })
            .child(
                div().relative().w(px(40.0)).h(px(20.0)).rounded(px(10.0)).border_1().border_color(if on { p.accent } else { p.weak }).bg(if on { p.accent } else { Color32::TRANSPARENT }).child(
                    div().absolute().top(px(3.0)).left(px(3.0 + 20.0 * x)).size(px(12.0)).rounded(px(6.0)).bg(if on { p.bg } else { p.weak }),
                ),
            )
            .on_click(move |_, w, cx| set(!on, w, cx))
    }
}

// ------------------------------------------------------------- the keyboard

thread_local! {
    /// Tab or an arrow was the last thing used, not the mouse: what has the keyboard shows it.
    static KEYS: Cell<bool> = const { Cell::new(false) };
    /// What lies in front in each window (a question, an open menu): Tab stays inside the last.
    static FRONT: RefCell<Vec<(gpui::WindowId, FocusHandle, bool)>> = const { RefCell::new(Vec::new()) };
    /// The text box that's typed in.
    static TEXT: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
    /// What the keyboard just came to, until what scrolls around it has made it visible.
    static SHOW: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// A text box has the keyboard.
pub fn in_text(window: &Window) -> bool {
    TEXT.with(|t| t.borrow().as_ref().is_some_and(|h| h.is_focused(window)))
}

fn by_keys() -> bool {
    KEYS.with(|k| k.get())
}

/// Reached with Tab, pressed with Enter or Space. Give it an element that's `relative`.
pub fn reach(d: Stateful<Div>) -> Stateful<Div> {
    let at = Rc::new(Cell::new(Bounds::default()));
    let spot = at.clone();
    let d = d
        .tab_index(0)
        .child(canvas(move |b, _, _| spot.set(b), |_, _, _, _| {}).absolute().inset_0())
        // A click leaves the keyboard with the window.
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.blur(cx);
            w.prevent_default();
        })
        // Pressed when the key comes up: nothing else is to act on it going down.
        .on_key_down(|e, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.keystroke.modifiers.modified() && !in_text(w) {
                cx.stop_propagation();
            }
        })
        .on_key_up(move |_, _, _| SHOW.with(|s| s.set(s.get().or(Some(at.get())))));
    if by_keys() { d.focus(|s| s.border_1().border_color(pal().text)) } else { d }
}

/// Scrolled so that what the keyboard came to inside it is visible.
fn shows(d: Stateful<Div>, h: &ScrollHandle) -> Stateful<Div> {
    let h = h.clone();
    d.on_key_up(move |_, w, _| {
        let Some(b) = SHOW.with(|s| s.take()) else { return };
        let (room, off, near) = (h.bounds(), h.offset(), px(8.0));
        let up = (b.bottom() + near - room.bottom()).min(b.top() - near - room.top()).max(px(0.0));
        let down = (room.top() + near - b.top()).max(px(0.0));
        let to = point(off.x, (off.y - up + down).max(-h.max_offset().y).min(px(0.0)));
        if to != off {
            h.set_offset(to);
            w.refresh();
        }
    })
}

/// A window starts to be drawn: nothing is in front yet.
pub fn begin_view(window: &Window) {
    let id = window.window_handle().window_id();
    FRONT.with(|f| f.borrow_mut().retain(|x| x.0 != id));
}

pub fn mouse_used() {
    KEYS.with(|k| k.set(false));
}

/// This is in front now. Opened with the keyboard, it has it.
fn in_front(id: String, menu: bool, window: &mut Window, cx: &mut App) -> FocusHandle {
    let fresh = Cell::new(false);
    let h = window.use_keyed_state(ElementId::Name(id.into()), cx, |_, cx| {
        fresh.set(true);
        cx.focus_handle()
    });
    let h = h.read(cx).clone();
    if fresh.get() && by_keys() {
        window.focus(&h, cx);
    }
    let w = window.window_handle().window_id();
    FRONT.with(|f| f.borrow_mut().push((w, h.clone(), menu)));
    h
}

/// Enter or Space while a control has the keyboard: it's that control's.
pub fn for_control(e: &KeyDownEvent, window: &Window, cx: &App) -> bool {
    by_keys()
        && matches!(e.keystroke.key.as_str(), "enter" | "space")
        && window.focused(cx).is_some_and(|h| FRONT.with(|f| f.borrow().iter().any(|x| x.1 != h && x.1.contains(&h, window))))
}

/// Tab and Shift+Tab go from one control to the next, arrows too in an open menu. True: it was one.
pub fn walk(e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    let k = &e.keystroke;
    let id = window.window_handle().window_id();
    let front = FRONT.with(|f| f.borrow().iter().rfind(|x| x.0 == id).map(|x| (x.1.clone(), x.2)));
    let back = match k.key.as_str() {
        "tab" if !k.modifiers.control && !k.modifiers.alt => k.modifiers.shift,
        "down" | "up" if front.as_ref().is_some_and(|f| f.1) && !k.modifiers.modified() => k.key == "up",
        _ => return false,
    };
    KEYS.with(|k| k.set(true));
    SHOW.with(|s| s.set(None));
    let was = window.focused(cx);
    let mut first = None;
    loop {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let Some(now) = window.focused(cx) else { break };
        if front.as_ref().is_none_or(|f| f.0 != now && f.0.contains(&now, window)) {
            break;
        }
        // Once round: there's nothing in front to come to.
        if first.as_ref() == Some(&now) {
            match &was {
                Some(h) => window.focus(h, cx),
                None => window.blur(cx),
            }
            break;
        }
        first.get_or_insert(now);
    }
    window.refresh();
    true
}

// ------------------------------------------------------------- an area that's drawn and dragged on

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press {
    Down,
    Drag,
    Up,
    /// The pointer moves over it with nothing pressed.
    Over,
}

/// The pointer on a drawn area.
#[derive(Clone, Copy)]
pub struct Touch {
    pub press: Press,
    pub at: Pos2,
    pub rect: Rect,
    pub button: MouseButton,
    pub clicks: usize,
    pub mods: Modifiers,
}

#[derive(Default)]
struct PadState {
    held: Cell<Option<MouseButton>>,
    over: Cell<bool>,
}

type Paint = Box<dyn FnOnce(&mut Brush, Rect, bool)>;

/// An area drawn by `paint` (told whether the pointer is on it) that reports presses and drags,
/// also while a drag is outside it. It fills its parent.
#[derive(IntoElement)]
pub struct Pad {
    id: ElementId,
    paint: Paint,
    touch: Rc<dyn Fn(Touch, &mut Window, &mut App)>,
    cursor: Option<CursorStyle>,
}
pub fn pad(id: impl Into<ElementId>, paint: impl FnOnce(&mut Brush, Rect, bool) + 'static, touch: impl Fn(Touch, &mut Window, &mut App) + 'static) -> Pad {
    Pad { id: id.into(), paint: Box::new(paint), touch: Rc::new(touch), cursor: None }
}
impl Pad {
    pub fn cursor(mut self, c: CursorStyle) -> Self {
        self.cursor = Some(c);
        self
    }
}
impl RenderOnce for Pad {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let st: Rc<PadState> = window.use_keyed_state(self.id, cx, |_, _| Rc::new(PadState::default())).read(cx).clone();
        let (paint, touch, cursor) = (self.paint, self.touch, self.cursor);
        canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |b, hit, window, cx| {
                let rect = Rect::from(b);
                if let Some(c) = cursor {
                    window.set_cursor_style(c, &hit);
                }
                let over = hit.is_hovered(window);
                st.over.set(over);
                paint(&mut Brush { window, cx }, rect, over || st.held.get().is_some());
                window.on_mouse_event({
                    let (st, touch, hit) = (st.clone(), touch.clone(), hit.clone());
                    move |e: &MouseDownEvent, phase, w, cx| {
                        if phase.bubble() && hit.is_hovered(w) && st.held.get().is_none() {
                            st.held.set(Some(e.button));
                            touch(Touch { press: Press::Down, at: e.position.into(), rect, button: e.button, clicks: e.click_count, mods: e.modifiers }, w, cx);
                            w.refresh();
                        }
                    }
                });
                window.on_mouse_event({
                    let (st, touch) = (st.clone(), touch.clone());
                    move |e: &MouseMoveEvent, phase, w, cx| {
                        if !phase.bubble() {
                            return;
                        }
                        let t = |press, button| Touch { press, at: e.position.into(), rect, button, clicks: 0, mods: e.modifiers };
                        match st.held.get() {
                            // Let go outside the window.
                            Some(b) if e.pressed_button.is_none() => {
                                st.held.set(None);
                                touch(t(Press::Up, b), w, cx);
                                w.refresh();
                            }
                            Some(b) => {
                                touch(t(Press::Drag, b), w, cx);
                                w.refresh();
                            }
                            None => {
                                let over = hit.is_hovered(w);
                                if over != st.over.replace(over) {
                                    w.refresh();
                                }
                                if over {
                                    touch(t(Press::Over, MouseButton::Left), w, cx);
                                }
                            }
                        }
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                    if phase.bubble() && st.held.get() == Some(e.button) {
                        st.held.set(None);
                        touch(Touch { press: Press::Up, at: e.position.into(), rect, button: e.button, clicks: e.click_count, mods: e.modifiers }, w, cx);
                        w.refresh();
                    }
                });
            },
        )
        .size_full()
    }
}

// ------------------------------------------------------------- sliders and number boxes

/// How a number is written and read: its range, steps, and text.
#[derive(Clone)]
pub struct Num {
    id: SharedString,
    v: f64,
    lo: f64,
    hi: f64,
    /// How much a pixel of dragging changes it.
    speed: f64,
    step: f64,
    log: bool,
    fmt: Rc<dyn Fn(f64) -> String>,
    set: Set<f64>,
    off: bool,
}

/// A number and its range; `.drag()` shows it as a box to drag or type in, `.slider(width)` as a
/// slider with the box beside it.
pub fn num(id: impl Into<SharedString>, v: f64, range: std::ops::RangeInclusive<f64>, set: impl Fn(f64, &mut Window, &mut App) + 'static) -> Num {
    Num { id: id.into(), v, lo: *range.start(), hi: *range.end(), speed: 1.0, step: 1.0, log: false, fmt: Rc::new(|v| format!("{v:.0}")), set: Rc::new(set), off: false }
}

impl Num {
    pub fn speed(mut self, s: f64) -> Self {
        self.speed = s;
        self
    }
    /// The smallest change (0.1: one decimal shown).
    pub fn step(mut self, s: f64) -> Self {
        self.step = s;
        self.speed = self.speed.min(s);
        if s < 1.0 {
            self.fmt = Rc::new(|v| format!("{v:.1}"));
        }
        self
    }
    /// Dragged in whole steps, but tenths can be typed (and show only when there are any).
    pub fn tenths(self) -> Self {
        self.step(0.1).speed(1.0).fmt(|v| format!("{}", (v * 10.0).round() / 10.0))
    }
    /// Small values get more of the slider.
    pub fn log(mut self) -> Self {
        self.log = true;
        self
    }
    pub fn suffix(self, s: &'static str) -> Self {
        let f = self.fmt.clone();
        self.fmt(move |v| f(v) + s)
    }
    pub fn fmt(mut self, f: impl Fn(f64) -> String + 'static) -> Self {
        self.fmt = Rc::new(f);
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.off = !on;
        self
    }
    fn tidy(&self, v: f64) -> f64 {
        ((v / self.step).round() * self.step).clamp(self.lo, self.hi)
    }
    /// Where a value is along the slider (0..1), and the value at such a place.
    fn share(&self, v: f64) -> f64 {
        if self.log { ((v - self.lo + 1.0).ln() / (self.hi - self.lo + 1.0).ln()).clamp(0.0, 1.0) } else { ((v - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0) }
    }
    fn at_share(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        self.tidy(if self.log { ((self.hi - self.lo + 1.0).ln() * t).exp() - 1.0 + self.lo } else { self.lo + (self.hi - self.lo) * t })
    }
    pub fn drag(self) -> DragNum {
        DragNum(self)
    }
    /// What has the keyboard for it: the arrows change it by this much.
    fn arrows(&self, id: &str, by: f64) -> Stateful<Div> {
        let n = self.clone();
        let d = div().id(SharedString::from(format!("{}-{id}", n.id))).relative().rounded(px(4.0));
        if n.off {
            return d;
        }
        reach(d).on_key_down(move |e, w, cx| {
            let by = match e.keystroke.key.as_str() {
                "right" | "up" => by,
                "left" | "down" => -by,
                _ => return,
            };
            if !e.keystroke.modifiers.modified() {
                (n.set)(n.tidy(n.v + by), w, cx);
                cx.stop_propagation();
            }
        })
    }
    /// Only the slider.
    pub fn bare(self, width: f32) -> Div {
        let n = self;
        let (id, t) = (n.id.clone(), n.share(n.v) as f32);
        let keys = n.arrows("slide-keys", n.step.max((n.hi - n.lo) / 100.0));
        div().flex_none().w(px(width)).h(px(20.0)).child(keys.size_full().child(
            pad(
                SharedString::from(format!("{id}-slide")),
                move |b, r, over| {
                    let p = pal();
                    let y = r.center().y;
                    let (l, rr) = (r.left() + 7.0, r.right() - 7.0);
                    let x = l + (rr - l) * t;
                    b.fill(Rect::from_min_max(pos2(l - 4.0, y - 2.5), pos2(rr + 4.0, y + 2.5)), 2.5, p.button);
                    b.fill(Rect::from_min_max(pos2(l - 4.0, y - 2.5), pos2(x, y + 2.5)), 2.5, p.select());
                    b.dot(pos2(x, y), if over { 7.0 } else { 6.0 }, if p.dark { Color32::from_gray(0xC8) } else { p.accent });
                },
                move |t, w, cx| {
                    if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left && !n.off {
                        let v = n.at_share(((t.at.x - t.rect.left() - 7.0) / (t.rect.width() - 14.0)) as f64);
                        (n.set)(v, w, cx);
                    }
                },
            )
            .cursor(CursorStyle::PointingHand),
        ))
    }
    pub fn slider(self, width: f32) -> Div {
        row().flex_none().child(self.clone().bare(width)).child(self.drag())
    }
}

#[derive(Default)]
struct NumState {
    typing: bool,
    /// Where the drag began, and whether it has moved.
    from: Option<(f32, f64, bool)>,
}

#[derive(IntoElement)]
pub struct DragNum(Num);
impl RenderOnce for DragNum {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let n = self.0;
        let p = pal();
        let st = window.use_keyed_state(ElementId::Name(format!("{}-num", n.id).into()), cx, |_, _| NumState::default());
        let shown = (n.fmt)(n.v);
        if st.read(cx).typing && !n.off {
            let st = st.clone();
            let plain = format!("{}", (n.v * 100.0).round() / 100.0);
            return field(format!("{}-type", n.id), plain.clone(), |_, _, _| {})
                .width(72.0)
                .start()
                .done(move |t, w, cx| {
                    st.update(cx, |s, cx| {
                        s.typing = false;
                        cx.notify();
                    });
                    if let Some(v) = read_number(&t).filter(|_| t != plain) {
                        (n.set)(n.tidy(v), w, cx);
                    }
                })
                .into_any_element();
        }
        let c = if n.off { p.text.gamma_multiply(0.4) } else { p.text };
        let id = SharedString::from(format!("{}-drag", n.id));
        let mut d = n.arrows("drag-keys", n.speed.max(n.step));
        if !n.off {
            let st = st.clone();
            d = d.on_click(move |e, _, cx| {
                if matches!(e, ClickEvent::Keyboard(_)) {
                    st.update(cx, |s, cx| {
                        s.typing = true;
                        cx.notify();
                    });
                }
            });
        }
        d.flex_none()
            .min_w(px(44.0))
            .h(px(24.0))
            .px(px(9.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(p.button)
            .text_color(c)
            .whitespace_nowrap()
            .child(SharedString::from(shown))
            .children((!n.off).then(|| {
                div().absolute().inset_0().child(
                    pad(
                        id,
                        |b, r, over| {
                            if over {
                                b.edge(r, 4.0, 1.0, pal().weak);
                            }
                        },
                        move |t, w, cx| {
                            if t.button != MouseButton::Left {
                                return;
                            }
                            match t.press {
                                Press::Down => st.update(cx, |s, _| s.from = Some((t.at.x, n.v, false))),
                                Press::Drag => {
                                    let Some((x, v, moved)) = st.read(cx).from else { return };
                                    let d = t.at.x - x;
                                    if moved || d.abs() > 3.0 {
                                        st.update(cx, |s, _| s.from = Some((x, v, true)));
                                        (n.set)(n.tidy(v + d as f64 * n.speed), w, cx);
                                    }
                                }
                                Press::Up => {
                                    let clicked = st.read(cx).from.is_some_and(|f| !f.2);
                                    st.update(cx, |s, cx| {
                                        s.from = None;
                                        s.typing = clicked;
                                        cx.notify();
                                    });
                                }
                                Press::Over => {}
                            }
                        },
                    )
                    .cursor(CursorStyle::ResizeLeftRight),
                )
            }))
            .into_any_element()
    }
}

/// The number at the start of what was typed ("12,5 s" → 12.5).
fn read_number(t: &str) -> Option<f64> {
    let t = t.trim().replace(',', ".");
    let end = t.char_indices().find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || (*i == 0 && (*c == '-' || *c == '+')))).map(|(i, _)| i).unwrap_or(t.len());
    t[..end].parse().ok()
}

// ------------------------------------------------------------- text boxes

/// A text, what's marked in it, its font, size and colour, and the room across.
type Laid = (String, Option<Range<usize>>, gpui::Font, Pixels, gpui::Hsla, Option<Pixels>);

struct FieldState {
    focus: FocusHandle,
    text: String,
    /// The text last given from outside, to notice a change made there.
    given: String,
    sel: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    scroll: Point<Pixels>,
    /// Each line's first byte and its laid-out text.
    lines: Vec<(usize, Rc<WrappedLine>)>,
    /// What those lines were laid out from.
    laid: Option<Laid>,
    bounds: Bounds<Pixels>,
    line_h: Pixels,
    selecting: bool,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    multi: bool,
    password: bool,
    fixed: bool,
    change: Option<Set<String>>,
    done: Option<Set<String>>,
    /// Show the caret's place when drawn next.
    follow: bool,
    _blur: gpui::Subscription,
}

/// A text box.
#[derive(IntoElement)]
pub struct Field {
    id: SharedString,
    value: String,
    hint: SharedString,
    width: Option<f32>,
    rows: Option<(usize, usize)>,
    password: bool,
    fixed: bool,
    start: bool,
    focus: Option<FocusHandle>,
    color: Option<Color32>,
    left: f32,
    size: f32,
    bare: bool,
    tip: SharedString,
    change: Set<String>,
    done: Option<Set<String>>,
}

pub fn field(id: impl Into<SharedString>, value: impl Into<String>, change: impl Fn(String, &mut Window, &mut App) + 'static) -> Field {
    Field { id: id.into(), value: value.into(), hint: "".into(), width: None, rows: None, password: false, fixed: false, start: false, focus: None, color: None, left: 6.0, size: BODY, bare: false, tip: "".into(), change: Rc::new(change), done: None }
}

impl Field {
    pub fn hint(mut self, s: &str) -> Self {
        self.hint = s.replace('\n', " ").into();
        self
    }
    /// How wide (as wide as there's room for without it).
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    /// Several lines: this many at least, and at most before it scrolls.
    pub fn rows(mut self, least: usize, most: usize) -> Self {
        self.rows = Some((least, most));
        self
    }
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }
    /// Only to read, select and copy from.
    pub fn fixed(mut self) -> Self {
        self.fixed = true;
        self
    }
    /// Ready to type in from the start, all of it selected.
    pub fn start(mut self) -> Self {
        self.start = true;
        self
    }
    /// Its focus is the caller's, who can give it the keys.
    pub fn focus(mut self, f: &FocusHandle) -> Self {
        self.focus = Some(f.clone());
        self
    }
    pub fn color(mut self, c: Color32) -> Self {
        self.color = Some(c);
        self
    }
    /// Room at the left (for an icon drawn there).
    pub fn left(mut self, v: f32) -> Self {
        self.left = v;
        self
    }
    pub fn font_size(mut self, v: f32) -> Self {
        self.size = v;
        self
    }
    /// No box around it (text typed straight on a picture).
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
    pub fn tip(mut self, s: impl Into<SharedString>) -> Self {
        self.tip = s.into();
        self
    }
    /// Told the text on Enter (one line) and when it's left.
    pub fn done(mut self, f: impl Fn(String, &mut Window, &mut App) + 'static) -> Self {
        self.done = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let (value, start) = (self.value, self.start);
        let fresh = Cell::new(false);
        let st = window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |window, cx: &mut Context<FieldState>| {
            fresh.set(true);
            let focus = self.focus.unwrap_or_else(|| cx.focus_handle()).tab_stop(true);
            let _blur = cx.on_blur(&focus, window, |s: &mut FieldState, window, cx| {
                s.marked = None;
                s.selecting = false;
                s.finish(window, cx);
                cx.notify();
            });
            FieldState {
                focus,
                text: value.clone(),
                given: value.clone(),
                sel: if start { 0..value.len() } else { value.len()..value.len() },
                reversed: false,
                marked: None,
                scroll: Point::default(),
                lines: Vec::new(),
                laid: None,
                bounds: Bounds::default(),
                line_h: px(18.0),
                selecting: false,
                undo: Vec::new(),
                redo: Vec::new(),
                multi: false,
                password: false,
                fixed: self.fixed,
                change: None,
                done: None,
                follow: start,
                _blur,
            }
        });
        st.update(cx, |s, _| {
            if s.given != value {
                if s.text != value {
                    s.text = value.clone();
                    let end = s.text.len();
                    s.sel = end..end;
                    s.reversed = false;
                    s.marked = None;
                    s.undo.clear();
                    s.redo.clear();
                }
                s.given = value;
            }
            s.multi = self.rows.is_some();
            s.password = self.password;
            s.change = Some(self.change.clone());
            s.done = self.done.clone();
        });
        let focus = st.read(cx).focus.clone();
        if fresh.get() && start {
            window.focus(&focus, cx);
        }
        let focused = focus.is_focused(window);
        let key = {
            let st = st.clone();
            move |e: &KeyDownEvent, w: &mut Window, cx: &mut App| {
                if st.update(cx, |s, cx| s.key(e, w, cx)) {
                    cx.stop_propagation();
                }
            }
        };
        let down = {
            let st = st.clone();
            move |e: &MouseDownEvent, w: &mut Window, cx: &mut App| {
                st.update(cx, |s, cx| {
                    w.focus(&s.focus, cx);
                    let i = s.index_at(e.position);
                    match e.click_count {
                        0 | 1 => {
                            s.selecting = true;
                            s.go(i, e.modifiers.shift, cx);
                        }
                        2 => {
                            let (a, b) = (word_start(&s.text, i), word_end(&s.text, i));
                            s.go(a, false, cx);
                            s.go(b, true, cx);
                        }
                        _ => {
                            s.go(0, false, cx);
                            s.go(s.text.len(), true, cx);
                        }
                    }
                });
                w.prevent_default();
            }
        };
        let wheel = {
            let st = st.clone();
            let multi = self.rows.is_some();
            move |e: &ScrollEvent, _: &mut Window, cx: &mut App| {
                if multi && st.update(cx, |s, cx| s.wheel(e.delta.pixel_delta(s.line_h).y, cx)) {
                    cx.stop_propagation();
                }
            }
        };
        let mut d = div().id(SharedString::from(format!("{}-box", self.id))).flex().items_center().min_w_0().cursor(CursorStyle::IBeam).text_size(px(self.size)).line_height(px((self.size * 1.3).round()));
        d = match self.width {
            Some(w) => d.w(px(w)).max_w_full().flex_none(),
            None => d.w_full(),
        };
        if !self.bare {
            d = d.pl(px(self.left)).pr(px(6.0)).py(px(4.0)).rounded(px(4.0)).border_1().border_color(if focused { p.accent } else { p.button }).bg(p.field);
        }
        if let Some(c) = self.color {
            d = d.text_color(c);
        }
        if focused {
            TEXT.with(|t| *t.borrow_mut() = Some(focus.clone()));
            // A press anywhere else leaves it.
            let focus = focus.clone();
            d = d.on_mouse_down_out(move |_, w, cx| {
                if focus.is_focused(w) {
                    w.blur(cx);
                }
            });
        }
        let seen = st.clone();
        d.track_focus(&focus)
            .on_key_down(key)
            .on_key_up(move |e, _, cx| {
                if e.keystroke.key == "tab" {
                    SHOW.with(|s| s.set(Some(seen.read(cx).bounds)));
                }
            })
            .on_mouse_down(MouseButton::Left, down)
            .on_scroll(wheel)
            .child(FieldText { st, hint: self.hint, rows: self.rows })
            .tip(self.tip)
    }
}

fn word_start(t: &str, i: usize) -> usize {
    let mut at = i;
    let mut seen = false;
    for (k, c) in t[..i].char_indices().rev() {
        let w = c.is_alphanumeric() || c == '_';
        if seen && !w {
            break;
        }
        seen |= w;
        at = k;
    }
    at
}

fn word_end(t: &str, i: usize) -> usize {
    let mut seen = false;
    for (k, c) in t[i..].char_indices() {
        let w = c.is_alphanumeric() || c == '_';
        if seen && !w {
            return i + k;
        }
        seen |= w;
    }
    t.len()
}

impl FieldState {
    fn caret(&self) -> usize {
        if self.reversed { self.sel.start } else { self.sel.end }
    }

    fn go(&mut self, to: usize, select: bool, cx: &mut Context<Self>) {
        let to = to.min(self.text.len());
        let anchor = match (select, self.reversed) {
            (false, _) => to,
            (true, true) => self.sel.end,
            (true, false) => self.sel.start,
        };
        self.sel = anchor.min(to)..anchor.max(to);
        self.reversed = to < anchor;
        self.follow = true;
        cx.notify();
    }

    fn before(&self, i: usize) -> usize {
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(&self.text[..i], true).next_back().map(|(k, _)| k).unwrap_or(0)
    }

    fn after(&self, i: usize) -> usize {
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(&self.text[i..], true).nth(1).map(|(k, _)| i + k).unwrap_or(self.text.len())
    }

    /// Put `new` where `range` is, and say so.
    fn put(&mut self, range: Range<usize>, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        let new: String = if self.multi { new.replace("\r\n", "\n").replace('\r', "\n") } else { new.replace("\r\n", " ").replace(['\r', '\n'], " ") };
        // A word typed on is one step to undo; anything else is its own.
        let typed = new.chars().count() == 1 && new != " " && new != "\n";
        let goes_on = typed && range.is_empty() && self.redo.is_empty() && self.undo.last().is_some_and(|(t, _)| t.len() < self.text.len()) && self.text[..range.start].chars().next_back().is_some_and(|c| !c.is_whitespace());
        if !goes_on {
            self.undo.push((self.text.clone(), self.caret()));
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.text.replace_range(range.clone(), &new);
        let end = range.start + new.len();
        self.sel = end..end;
        self.reversed = false;
        self.said(window, cx);
    }

    fn said(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow = true;
        cx.notify();
        if let Some(f) = self.change.clone() {
            let t = self.text.clone();
            window.defer(cx, move |w, cx| f(t, w, cx));
        }
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.done.take() {
            let t = self.text.clone();
            window.defer(cx, move |w, cx| f(t, w, cx));
        }
    }

    fn step_back(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let now = (self.text.clone(), self.caret());
        let got = if forward { self.redo.pop() } else { self.undo.pop() };
        let Some((t, c)) = got else { return };
        if forward { self.undo.push(now) } else { self.redo.push(now) }
        self.text = t;
        self.marked = None;
        let c = c.min(self.text.len());
        self.sel = c..c;
        self.reversed = false;
        self.said(window, cx);
    }

    /// A key pressed in the box. True: it was for the box.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        let m = k.modifiers;
        // Ctrl+Alt is AltGr: it types characters.
        let ctrl = m.control && !m.alt;
        let caret = self.caret();
        if self.fixed && !matches!(k.key.as_str(), "left" | "right" | "up" | "down" | "home" | "end" | "tab" | "escape") && !(ctrl && matches!(k.key.as_str(), "a" | "c")) {
            return false;
        }
        match k.key.as_str() {
            "left" if !m.alt => {
                let to = if ctrl { word_start(&self.text, caret) } else if !m.shift && !self.sel.is_empty() { self.sel.start } else { self.before(caret) };
                self.go(to, m.shift, cx)
            }
            "right" if !m.alt => {
                let to = if ctrl { word_end(&self.text, caret) } else if !m.shift && !self.sel.is_empty() { self.sel.end } else { self.after(caret) };
                self.go(to, m.shift, cx)
            }
            "up" | "down" if self.multi => {
                let at = self.place(caret);
                let y = if k.key == "up" { at.y - self.line_h * 0.5 } else { at.y + self.line_h * 1.5 };
                let to = if y < px(0.0) { 0 } else { self.index_in(point(at.x, y)) };
                self.go(to, m.shift, cx)
            }
            "home" | "end" => {
                let to = match (k.key == "home", self.multi && !ctrl) {
                    (true, false) => 0,
                    (false, false) => self.text.len(),
                    (true, true) => self.text[..caret].rfind('\n').map(|i| i + 1).unwrap_or(0),
                    (false, true) => self.text[caret..].find('\n').map(|i| caret + i).unwrap_or(self.text.len()),
                };
                self.go(to, m.shift, cx)
            }
            "backspace" | "delete" => {
                if self.sel.is_empty() {
                    let to = match (k.key == "backspace", ctrl) {
                        (true, true) => word_start(&self.text, caret),
                        (true, false) => self.before(caret),
                        (false, true) => word_end(&self.text, caret),
                        (false, false) => self.after(caret),
                    };
                    self.sel = caret.min(to)..caret.max(to);
                }
                if !self.sel.is_empty() {
                    self.put(self.sel.clone(), "", window, cx);
                }
            }
            "enter" if self.multi => self.put(self.sel.clone(), "\n", window, cx),
            // Leaving it says it's done.
            "enter" | "escape" => window.blur(cx),
            "a" if ctrl => {
                self.sel = 0..self.text.len();
                self.reversed = false;
                cx.notify();
            }
            "c" | "x" if ctrl => {
                if !self.sel.is_empty() && !self.password {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.sel.clone()].to_string()));
                    if k.key == "x" {
                        self.put(self.sel.clone(), "", window, cx);
                    }
                }
            }
            "v" if ctrl => {
                if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    self.put(self.sel.clone(), &t, window, cx);
                }
            }
            "z" if ctrl => self.step_back(m.shift, window, cx),
            "y" if ctrl => self.step_back(true, window, cx),
            _ => return false,
        }
        true
    }

    /// What's drawn for the text: a password as dots.
    fn drawn(&self) -> String {
        if self.password { "•".repeat(self.text.chars().count()) } else { self.text.clone() }
    }
    /// A place in the text as one in what's drawn, and the other way.
    fn drawn_index(&self, i: usize) -> usize {
        if self.password { self.text[..i].chars().count() * '•'.len_utf8() } else { i }
    }
    fn text_index(&self, i: usize) -> usize {
        if self.password { self.text.char_indices().nth(i / '•'.len_utf8()).map(|(k, _)| k).unwrap_or(self.text.len()) } else { i.min(self.text.len()) }
    }

    /// Where a place in the text is drawn, from the text's own corner.
    fn place(&self, i: usize) -> Point<Pixels> {
        let i = self.drawn_index(i);
        let mut y = px(0.0);
        for (k, (from, l)) in self.lines.iter().enumerate() {
            if i <= from + l.len() || k + 1 == self.lines.len() {
                let p = l.position_for_index(i.saturating_sub(*from).min(l.len()), self.line_h).unwrap_or_default();
                return point(p.x, p.y + y);
            }
            y += l.size(self.line_h).height;
        }
        Point::default()
    }

    fn index_in(&self, p: Point<Pixels>) -> usize {
        let mut y = px(0.0);
        for (from, l) in &self.lines {
            let h = l.size(self.line_h).height;
            if p.y < y + h {
                let at = point(p.x.max(px(0.0)), (p.y - y).max(px(0.0)));
                let i = l.closest_index_for_position(at, self.line_h).unwrap_or_else(|e| e);
                return self.text_index(from + i);
            }
            y += h;
        }
        self.text.len()
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        let mut q = p - self.bounds.origin + self.scroll;
        if !self.multi {
            q.y = px(1.0);
        }
        self.index_in(q)
    }

    fn height(&self) -> Pixels {
        self.lines.iter().map(|(_, l)| l.size(self.line_h).height).fold(px(0.0), |a, b| a + b)
    }

    fn wheel(&mut self, dy: Pixels, cx: &mut Context<Self>) -> bool {
        let most = (self.height() - self.bounds.size.height).max(px(0.0));
        let y = (self.scroll.y - dy).clamp(px(0.0), most);
        let moved = y != self.scroll.y;
        self.scroll.y = y;
        if moved {
            cx.notify();
        }
        moved
    }

    /// Windows counts text in UTF-16.
    fn byte_at(&self, utf16: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= utf16 {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }
    fn utf16_at(&self, byte: usize) -> usize {
        self.text[..byte].encode_utf16().count()
    }
    fn bytes(&self, r: Range<usize>) -> Range<usize> {
        self.byte_at(r.start)..self.byte_at(r.end)
    }
}

impl EntityInputHandler for FieldState {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.bytes(r);
        actual.replace(self.utf16_at(r.start)..self.utf16_at(r.end));
        Some(self.text[r].to_string())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16_at(self.sel.start)..self.utf16_at(self.sel.end), reversed: self.reversed })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.utf16_at(r.start)..self.utf16_at(r.end))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, window: &mut Window, cx: &mut Context<Self>) {
        let marked = self.marked.take();
        let r = r.map(|r| self.bytes(r)).or(marked).unwrap_or(self.sel.clone());
        self.put(r, new, window, cx);
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, sel: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let marked = self.marked.take();
        let r = r.map(|r| self.bytes(r)).or(marked).unwrap_or(self.sel.clone());
        let from = r.start;
        self.put(r, new, window, cx);
        self.marked = (!new.is_empty()).then(|| from..from + new.len());
        if let Some(s) = sel {
            let base = self.utf16_at(from);
            self.sel = self.bytes(base + s.start..base + s.end);
        }
    }
    fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let p = self.place(self.byte_at(r.start)) - self.scroll;
        Some(Bounds::new(b.origin + p, size(px(1.0), self.line_h)))
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16_at(self.index_at(p)))
    }
}

/// The text inside a box.
struct FieldText {
    st: Entity<FieldState>,
    hint: SharedString,
    rows: Option<(usize, usize)>,
}

fn lay_out(t: &str, marked: Option<Range<usize>>, wide: Option<Pixels>, window: &mut Window) -> Vec<(usize, Rc<WrappedLine>)> {
    let style = window.text_style();
    let run = |len, under: bool| TextRun {
        len,
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: under.then(|| UnderlineStyle { color: Some(style.color), thickness: px(1.0), wavy: false }),
        strikethrough: None,
    };
    let runs: Vec<TextRun> = match marked.filter(|m| m.end <= t.len()) {
        Some(m) => vec![run(m.start, false), run(m.len(), true), run(t.len() - m.end, false)],
        None => vec![run(t.len(), false)],
    };
    let size = style.font_size.to_pixels(window.rem_size());
    let lines = window.text_system().shape_text(t.to_string().into(), size, &runs, wide, None).unwrap_or_default();
    let mut from = 0;
    lines
        .into_iter()
        .map(|l| {
            let at = from;
            from += l.len() + 1;
            (at, Rc::new(l))
        })
        .collect()
}

impl gpui::Element for FieldText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(usize, Rc<WrappedLine>)>;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let lh = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.min_size.width = px(0.0).into();
        let Some((least, most)) = self.rows else {
            style.size.height = lh.into();
            return (window.request_layout(style, [], cx), ());
        };
        // Measured later, when the text's own style is no longer set: lay it out with this one.
        let t = self.st.read(cx).text.clone();
        let look = window.text_style();
        let st = self.st.clone();
        let id = window.request_measured_layout(style, move |known, avail, window, cx| {
            let wide = known.width.or(match avail.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let run = TextRun { len: t.len(), font: look.font(), color: look.color, background_color: None, underline: None, strikethrough: None };
            let fs = look.font_size.to_pixels(window.rem_size());
            let s = st.read(cx);
            let h = if s.laid.as_ref().is_some_and(|l| l.0 == t && l.2 == run.font && l.3 == fs && l.5 == wide) {
                s.lines.iter().map(|(_, l)| l.size(lh).height).fold(px(0.0), |a, b| a + b)
            } else {
                let lines = window.text_system().shape_text(t.clone().into(), fs, &[run], wide, None).unwrap_or_default();
                lines.iter().map(|l| l.size(lh).height).fold(px(0.0), |a, b| a + b)
            };
            size(wide.unwrap_or(px(100.0)), h.max(lh * least as f32).min(lh * most as f32))
        });
        (id, ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        let lh = window.line_height();
        let wide = self.rows.map(|_| b.size.width);
        let (t, marked) = {
            let s = self.st.read(cx);
            (s.drawn(), s.marked.clone())
        };
        let look = window.text_style();
        let laid = (t, marked, look.font(), look.font_size.to_pixels(window.rem_size()), look.color, wide);
        let lines = (self.st.read(cx).laid.as_ref() != Some(&laid)).then(|| lay_out(&laid.0, laid.1.clone(), wide, window));
        self.st.update(cx, |s, _| {
            if let Some(lines) = lines {
                (s.lines, s.laid) = (lines, Some(laid));
            }
            s.bounds = b;
            s.line_h = lh;
            let text_w = s.lines.iter().map(|(_, l)| l.width()).fold(px(0.0), |a, b| a.max(b));
            if std::mem::take(&mut s.follow) {
                let c = s.place(s.caret());
                if s.multi {
                    s.scroll.y = s.scroll.y.min(c.y).max(c.y + lh - b.size.height);
                } else {
                    s.scroll.x = s.scroll.x.min(c.x).max(c.x + px(2.0) - b.size.width);
                }
            }
            let (most_x, most_y) = ((text_w + px(2.0) - b.size.width).max(px(0.0)), (s.height() - b.size.height).max(px(0.0)));
            s.scroll = if s.multi { point(px(0.0), s.scroll.y.clamp(px(0.0), most_y)) } else { point(s.scroll.x.clamp(px(0.0), most_x), px(0.0)) };
            s.lines.clone()
        })
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, b: Bounds<Pixels>, _: &mut (), lines: &mut Self::PrepaintState, window: &mut Window, cx: &mut App) {
        let p = pal();
        let (focus, fixed) = (self.st.read(cx).focus.clone(), self.st.read(cx).fixed);
        if !fixed {
            window.handle_input(&focus, ElementInputHandler::new(b, self.st.clone()), cx);
        }
        let focused = focus.is_focused(window) && window.is_window_active();
        let lh = window.line_height();
        let (o, sel, empty, from, to, caret) = {
            let s = self.st.read(cx);
            (b.origin - s.scroll, s.sel.clone(), s.text.is_empty(), s.place(s.sel.start), s.place(s.sel.end), s.place(s.caret()))
        };
        let wider = Bounds::new(b.origin - point(px(1.0), px(0.0)), size(b.size.width + px(3.0), b.size.height));
        window.with_content_mask(Some(ContentMask { bounds: wider }), |window| {
            if !sel.is_empty() {
                let mut y = from.y;
                while y <= to.y {
                    let l = if y == from.y { from.x } else { px(0.0) };
                    let r = if y == to.y { to.x } else { b.size.width };
                    window.paint_quad(gpui::fill(Bounds::new(o + point(l, y), size((r - l).max(px(2.0)), lh)), p.accent.gamma_multiply(0.4)));
                    y += lh;
                }
            }
            if empty && !self.hint.is_empty() {
                let look = window.text_style();
                let run = TextRun { len: self.hint.len(), font: look.font(), color: p.weak.gamma_multiply(0.75).into(), background_color: None, underline: None, strikethrough: None };
                let fs = look.font_size.to_pixels(window.rem_size());
                let _ = window.text_system().shape_line(self.hint.clone(), fs, &[run], None).paint(b.origin, lh, TextAlign::Left, None, window, cx);
            }
            let mut y = px(0.0);
            for (_, l) in lines.iter() {
                let (top, tall) = (o.y + y, l.size(lh).height);
                if top + tall >= b.top() && top <= b.bottom() {
                    let _ = l.paint(point(o.x, top), lh, TextAlign::Left, None, window, cx);
                }
                y += tall;
            }
            if focused && !fixed {
                window.paint_quad(gpui::fill(Bounds::new(o + caret, size(px(1.5), lh)), p.text));
            }
        });
        // Dragging selects, also outside the box.
        let st = self.st.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.bubble() && st.read(cx).selecting {
                st.update(cx, |s, cx| {
                    if e.pressed_button == Some(MouseButton::Left) {
                        let i = s.index_at(e.position);
                        s.go(i, true, cx);
                    } else {
                        s.selecting = false;
                    }
                });
            }
        });
        let st = self.st.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() && st.read(cx).selecting {
                st.update(cx, |s, _| s.selecting = false);
            }
        });
    }
}

// ------------------------------------------------------------- menus and dropdowns

#[derive(Default)]
struct PopState {
    open: Option<Point<Pixels>>,
    /// Closed by the press that's still down (it doesn't open it again).
    closed: Option<Instant>,
    /// What had the keyboard when it was opened: it gets it back.
    back: Option<FocusHandle>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

thread_local! {
    /// The menu that's open, in any window.
    static OPEN: RefCell<Option<gpui::WeakEntity<PopState>>> = const { RefCell::new(None) };
    /// Where its submenu is: outside the menu itself, but a press there isn't beside the menu.
    static SUB: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// Close the open menu. True when there was one.
pub fn close_popup(cx: &mut App) -> bool {
    SUB.with(|s| s.set(None));
    let open = OPEN.with(|o| o.borrow_mut().take()).and_then(|w| w.upgrade());
    open.is_some_and(|e| {
        e.update(cx, |s, cx| {
            cx.notify();
            s.open.take().is_some()
        })
    })
}

fn open_popup(st: &Entity<PopState>, at: Point<Pixels>, cx: &mut App) {
    close_popup(cx);
    st.update(cx, |s, cx| {
        s.open = Some(at);
        cx.notify();
    });
    OPEN.with(|o| *o.borrow_mut() = Some(st.downgrade()));
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Under,
    Beside,
    /// A right-click, at the pointer.
    Pointer,
}

type Inside = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

/// Something that opens a panel when clicked (or right-clicked). One is open at a time.
#[derive(IntoElement)]
pub struct Popup {
    id: ElementId,
    trigger: AnyElement,
    inside: Inside,
    place: Place,
    width: Option<f32>,
    full: bool,
    open: bool,
    closed: Option<Act>,
}

pub fn popup(id: impl Into<ElementId>, trigger: impl IntoElement, inside: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static) -> Popup {
    Popup { id: id.into(), trigger: trigger.into_any_element(), inside: Box::new(inside), place: Place::Under, width: None, full: false, open: false, closed: None }
}

impl Popup {
    /// To the right of it, as the main menu's submenus.
    pub fn beside(mut self) -> Self {
        self.place = Place::Beside;
        self
    }
    /// On a right-click, at the pointer.
    pub fn right_click(mut self) -> Self {
        self.place = Place::Pointer;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    /// The trigger takes all the width there is.
    pub fn full(mut self) -> Self {
        self.full = true;
        self
    }
    /// Kept open (pictures of the app).
    pub fn open(mut self, on: bool) -> Self {
        self.open = on;
        self
    }
    /// Told when it closes.
    pub fn closed(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.closed = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Popup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let st = window.use_keyed_state(self.id.clone(), cx, |_, _| PopState::default());
        let (was, bounds) = {
            let s = st.read(cx);
            (s.open, s.bounds.clone())
        };
        let place = self.place;
        let spot = move |b: Bounds<Pixels>| match place {
            Place::Beside => b.top_right() + point(px(2.0), px(0.0)),
            _ => b.bottom_left() + point(px(0.0), px(2.0)),
        };
        let at = was.or_else(|| self.open.then(|| spot(bounds.get())));
        // Closed since it was drawn last: say so once.
        if let Some(f) = self.closed {
            let seen = window.use_keyed_state(ElementId::Name(format!("{:?}-seen", self.id).into()), cx, |_, _| false);
            let before = *seen.read(cx);
            if before != at.is_some() {
                seen.update(cx, |s, _| *s = at.is_some());
                if before {
                    window.defer(cx, move |w, cx| f(w, cx));
                }
            }
        }
        let front = format!("{:?}-front", self.id);
        let mut d = div().id(self.id).relative().child(self.trigger).child(
            canvas(
                {
                    let bounds = bounds.clone();
                    move |b, _, _| bounds.set(b)
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        d = if self.full { d.w_full() } else { d.flex_none() };
        if place == Place::Pointer {
            let st = st.clone();
            d = d.on_mouse_down(MouseButton::Right, move |e, _, cx| {
                open_popup(&st, e.position, cx);
                cx.stop_propagation();
            });
        } else {
            let st = st.clone();
            let bounds = bounds.clone();
            d = reach(d).on_click(move |_: &ClickEvent, w, cx| {
                let just = st.read(cx).closed.is_some_and(|c| c.elapsed() < Duration::from_millis(400));
                let back = w.focused(cx).filter(|_| by_keys());
                st.update(cx, |s, _| (s.closed, s.back) = (None, back));
                if !just {
                    open_popup(&st, spot(bounds.get()), cx);
                }
            });
        }
        if at.is_none() {
            if let Some(h) = st.update(cx, |s, _| s.back.take()).filter(|_| by_keys()) {
                window.focus(&h, cx);
            }
        }
        if let Some(at) = at {
            let front = in_front(front, true, window, cx);
            let inside = (self.inside)(window, cx);
            let least = if place == Place::Under { bounds.get().size.width } else { px(0.0) };
            let tall = window.viewport_size().height - px(24.0);
            let keep = self.open;
            let mut panel = div()
                .id("panel")
                .track_focus(&front)
                // (Nothing around a menu scrolls to it.)
                .on_key_up(|_, _, _| SHOW.with(|s| s.set(None)))
                .occlude()
                .min_w(least)
                .max_h(tall)
                .p(px(6.0))
                .rounded(px(6.0))
                .bg(p.window)
                .border_1()
                .border_color(p.button_hover)
                .shadow(vec![BoxShadow { color: Color32::from_black_alpha(90).into(), offset: point(px(0.0), px(4.0)), blur_radius: px(14.0), spread_radius: px(0.0), inset: false }])
                .text_color(p.text)
                .cursor(CursorStyle::Arrow)
                .child(inside)
                // A press inside isn't one on what's behind it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(move |e, _, cx| {
                    if !keep && !SUB.with(|s| s.get()).is_some_and(|b| b.contains(&e.position)) {
                        close_popup(cx);
                        st.update(cx, |s, _| s.closed = Some(Instant::now()));
                    }
                });
            if let Some(w) = self.width {
                panel = panel.w(px(w));
            }
            d = d.child(deferred(anchored().position(at).snap_to_window_with_margin(px(8.0)).child(panel)).with_priority(2));
        }
        d
    }
}

/// A line of a menu.
pub enum Mi {
    Item { label: String, on: Option<bool>, off: bool, keep: bool, tip: SharedString, act: Act },
    Sub { label: String, items: Vec<Mi> },
    Head(String),
    Any(AnyElement),
    Line,
}

pub fn mi(label: impl Into<String>, act: impl Fn(&mut Window, &mut App) + 'static) -> Mi {
    Mi::Item { label: label.into(), on: None, off: false, keep: false, tip: "".into(), act: Rc::new(act) }
}
/// A line that's ticked or not; the menu stays open.
pub fn tick(label: impl Into<String>, on: bool, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> Mi {
    Mi::Item { label: label.into(), on: Some(on), off: false, keep: true, tip: "".into(), act: Rc::new(move |w, cx| set(!on, w, cx)) }
}
/// A line that opens more lines beside it.
pub fn sub(label: impl Into<String>, items: Vec<Mi>) -> Mi {
    Mi::Sub { label: label.into(), items }
}
impl Mi {
    pub fn enabled(mut self, ok: bool) -> Mi {
        if let Mi::Item { off, .. } = &mut self {
            *off = !ok;
        }
        self
    }
    /// Marked as the chosen one, or not.
    pub fn chosen(mut self, v: bool) -> Mi {
        if let Mi::Item { on, .. } = &mut self {
            *on = Some(v);
        }
        self
    }
    pub fn hint(mut self, s: impl Into<SharedString>) -> Mi {
        if let Mi::Item { tip, .. } = &mut self {
            *tip = s.into();
        }
        self
    }
}

#[derive(IntoElement)]
pub struct Menu(pub Vec<Mi>);

impl RenderOnce for Menu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let sub = window.use_keyed_state("submenu", cx, |_, _| None::<usize>);
        let shown = *sub.read(cx);
        let icons = self.0.iter().any(|m| matches!(m, Mi::Item { label, .. } | Mi::Sub { label, .. } if lead(label).0.is_some()));
        let ticks = self.0.iter().any(|m| matches!(m, Mi::Item { on: Some(_), .. }));
        let has_sub = self.0.iter().any(|m| matches!(m, Mi::Sub { .. }));
        // Submenus on the side with more room.
        let left = window.mouse_position().x > window.viewport_size().width * 0.6;
        let mut c = div().id("menu").flex().flex_col().min_w(px(150.0));
        if !has_sub {
            let h = window.use_keyed_state("menu-kept", cx, |_, _| ScrollHandle::new()).read(cx).clone();
            c = shows(c, &h).max_h(window.viewport_size().height - px(40.0)).overflow_y_scroll().track_scroll(&h);
        }
        let line = |k: usize, label: &str, on: Option<bool>, off: bool, more: bool| {
            let (i, t) = lead(label);
            let col = if off { p.text.gamma_multiply(0.4) } else { p.text };
            let mut r = row().id(k).relative().flex_none().h(px(26.0)).px(px(8.0)).rounded(px(4.0)).text_color(col).whitespace_nowrap();
            if ticks {
                r = r.child(div().flex_none().w(px(14.0)).children((on == Some(true)).then(|| icon("✔", 12.0, p.accent))));
            }
            if icons {
                r = r.child(div().flex_none().w(px(18.0)).children(i.map(|i| icon(&i, 15.0, if off { col } else { p.icon }))));
            }
            r = r.child(div().flex_1().child(SharedString::from(t)));
            if more {
                r = r.child(icon("\u{E76C}", 10.0, p.weak));
            }
            if !off {
                r = reach(r).cursor_pointer().hover(move |s| s.bg(p.button));
            }
            r
        };
        for (k, m) in self.0.into_iter().enumerate() {
            c = match m {
                Mi::Line => c.child(div().flex_none().h(px(1.0)).my(px(4.0)).bg(p.button_hover)),
                Mi::Head(s) => c.child(small(s).flex_none().whitespace_nowrap().px(px(8.0)).py(px(3.0))),
                Mi::Any(e) => c.child(div().id(k).flex_none().px(px(8.0)).py(px(3.0)).child(e)),
                Mi::Item { label, on, off, keep, tip, act } => {
                    let mut r = line(k, &label, on, off, false);
                    if !off {
                        r = r.on_click(move |_, w, cx| {
                            if !keep {
                                close_popup(cx);
                            }
                            act(w, cx);
                        });
                    }
                    if has_sub {
                        let sub = sub.clone();
                        r = r.on_hover(move |h, _, cx| {
                            if *h {
                                SUB.with(|s| s.set(None));
                                sub.update(cx, |s, cx| {
                                    *s = None;
                                    cx.notify();
                                })
                            }
                        });
                    }
                    c.child(r.tip(tip))
                }
                Mi::Sub { label, items } => {
                    let mut r = line(k, &label, None, false, true).relative();
                    let show = {
                        let sub = sub.clone();
                        move |cx: &mut App| {
                            sub.update(cx, |s, cx| {
                                *s = Some(k);
                                cx.notify();
                            })
                        }
                    };
                    let show2 = show.clone();
                    r = r.on_hover(move |h, _, cx| if *h { show(cx) }).on_click(move |_, _, cx| show2(cx));
                    if shown == Some(k) {
                        let panel = div()
                            .occlude()
                            .p(px(6.0))
                            .rounded(px(6.0))
                            .bg(p.window)
                            .border_1()
                            .border_color(p.button_hover)
                            .text_color(p.text)
                            .child(Menu(items))
                            .child(canvas(|b, _, _| SUB.with(|s| s.set(Some(b))), |_, _, _, _| {}).absolute().inset_0());
                        r = r.bg(p.button).child({
                            // Moved up when it would go below the window.
                            let spot = div().absolute().top(px(-7.0));
                            let panel = anchored().snap_to_window_with_margin(px(8.0)).child(panel);
                            if left { spot.left_0().child(panel.anchor(gpui::Anchor::TopRight)) } else { spot.left(relative(1.0)).child(panel) }
                        });
                    }
                    c.child(r)
                }
            };
        }
        c
    }
}

/// A button that opens a menu.
pub fn menu_button(id: impl Into<ElementId>, label: &str, items: impl FnOnce() -> Vec<Mi> + 'static) -> Popup {
    popup(id, btn(label.to_string()), move |_, _| Menu(items()).into_any_element())
}

/// Choose one of a list.
#[derive(IntoElement)]
pub struct Drop {
    id: SharedString,
    shown: SharedString,
    items: Vec<SharedString>,
    at: Option<usize>,
    width: f32,
    set: Set<usize>,
}
pub fn dropdown(id: impl Into<SharedString>, items: impl IntoIterator<Item = impl Into<SharedString>>, at: Option<usize>, set: impl Fn(usize, &mut Window, &mut App) + 'static) -> Drop {
    let items: Vec<SharedString> = items.into_iter().map(|i| i.into()).collect();
    let shown = at.and_then(|i| items.get(i)).cloned().unwrap_or_default();
    Drop { id: id.into(), shown, items, at, width: 130.0, set: Rc::new(set) }
}
impl Drop {
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    /// What the box says (the chosen one unless given).
    pub fn says(mut self, s: impl Into<SharedString>) -> Self {
        self.shown = s.into();
        self
    }
}
impl RenderOnce for Drop {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = pal();
        let face = row()
            .id("face")
            .min_w(px(self.width))
            .max_w(px(self.width.max(320.0)))
            .h(px(26.0))
            .px(px(9.0))
            .rounded(px(4.0))
            .bg(p.button)
            .hover(move |s| s.bg(p.button_hover))
            .cursor_pointer()
            .child(div().flex_1().min_w_0().max_w(px(self.width.max(320.0) - 36.0)).truncate().child(self.shown))
            .child(icon("\u{E70D}", 10.0, p.weak));
        let (items, at, set) = (self.items, self.at, self.set);
        popup(self.id, face, move |window, cx| {
            let tall = (window.viewport_size().height - px(40.0)).min(px(420.0));
            let h = window.use_keyed_state("dropdown-scroll", cx, |_, _| {
                let h = ScrollHandle::new();
                if let Some(i) = at {
                    h.scroll_to_item(i);
                }
                h
            });
            let h = h.read(cx).clone();
            shows(div().id("list"), &h)
                .flex()
                .flex_col()
                .max_h(tall)
                .overflow_y_scroll()
                .track_scroll(&h)
                .children(items.into_iter().enumerate().map(|(i, s)| {
                    let set = set.clone();
                    let d = reach(div().id(i).relative()).flex_none().px(px(8.0)).py(px(3.0)).rounded(px(4.0)).whitespace_nowrap().cursor_pointer().child(s);
                    let d = if at == Some(i) { d.bg(p.select()) } else { d.hover(move |s| s.bg(p.button)) };
                    d.on_click(move |_, w, cx| {
                        close_popup(cx);
                        set(i, w, cx);
                    })
                }))
                .into_any_element()
        })
    }
}

// ------------------------------------------------------------- scrolling

/// Something longer than its place, with a bar at its side. It fills its parent unless it's
/// given a greatest height.
#[derive(IntoElement)]
pub struct Scroll {
    id: SharedString,
    child: AnyElement,
    most: Option<f32>,
    handle: Option<ScrollHandle>,
}
pub fn scroll(id: impl Into<SharedString>, child: impl IntoElement) -> Scroll {
    Scroll { id: id.into(), child: child.into_any_element(), most: None, handle: None }
}
impl Scroll {
    pub fn most(mut self, h: f32) -> Self {
        self.most = Some(h);
        self
    }
    /// Its place kept by the caller.
    pub fn handle(mut self, h: &ScrollHandle) -> Self {
        self.handle = Some(h.clone());
        self
    }
}

/// The bar's handle: where it starts and how long it is, on a track this long.
fn thumb(track: f32, page: f32, most: f32, at: f32) -> Option<(f32, f32)> {
    if most < 1.0 || track < 1.0 {
        return None;
    }
    let len = (track * page / (page + most)).max(28.0).min(track);
    Some(((track - len) * (at / most).clamp(0.0, 1.0), len))
}

/// The bar for something that scrolls with `h`, on its right edge (the parent is `relative`).
#[derive(IntoElement)]
pub struct Bar {
    id: SharedString,
    h: ScrollHandle,
    sideways: bool,
}
pub fn scrollbar(id: impl Into<SharedString>, h: &ScrollHandle) -> Bar {
    Bar { id: id.into(), h: h.clone(), sideways: false }
}
impl Bar {
    /// On its bottom edge, for what goes sideways.
    pub fn sideways(mut self) -> Bar {
        self.sideways = true;
        self
    }
}
impl RenderOnce for Bar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Where the handle was taken, while it's dragged.
        let grab = window.use_keyed_state(ElementId::Name(format!("{}-grab", self.id).into()), cx, |_, _| Rc::new(Cell::new(0.0f32))).read(cx).clone();
        let side = self.sideways;
        let parts = move |h: &ScrollHandle, r: Rect| {
            let (b, m, o) = (h.bounds().size, h.max_offset(), h.offset());
            let (track, page, most, at) = if side { (r.width(), b.width, m.x, o.x) } else { (r.height(), b.height, m.y, o.y) };
            thumb(track, page.into(), most.into(), (-at).into()).map(|(y, l)| (y, l, f32::from(most)))
        };
        let (a, h) = (self.h.clone(), self.h);
        let place = div().absolute().bottom_0().right_0();
        let place = if side { place.left_0().h(px(10.0)) } else { place.top_0().w(px(10.0)) };
        // What's under it isn't pressed with it.
        let place = if side && a.max_offset().x > px(0.0) { place.occlude() } else { place };
        place.child(pad(
            self.id,
            move |b, r, over| {
                if let Some((y, l, _)) = parts(&a, r) {
                    let (w, c) = if over { (8.0, pal().weak) } else { (5.0, pal().weak.gamma_multiply(0.45)) };
                    let (at, size) = if side { (pos2(r.left() + y, r.bottom() - w - 1.0), vec2(l, w)) } else { (pos2(r.right() - w - 1.0, r.top() + y), vec2(w, l)) };
                    b.fill(Rect::from_min_size(at, size), w / 2.0, c);
                }
            },
            move |t, _, _| {
                let Some((y, l, most)) = parts(&h, t.rect) else { return };
                let (p, track) = if side { (t.at.x - t.rect.left(), t.rect.width()) } else { (t.at.y - t.rect.top(), t.rect.height()) };
                match t.press {
                    // Beside the handle: it comes to the pointer.
                    Press::Down => grab.set(if p >= y && p <= y + l { p - y } else { l / 2.0 }),
                    Press::Drag => {}
                    Press::Up | Press::Over => return,
                }
                let to = px(-((p - grab.get()) / (track - l).max(1.0)).clamp(0.0, 1.0) * most);
                h.set_offset(if side { point(to, h.offset().y) } else { point(h.offset().x, to) });
            },
        ))
    }
}

impl RenderOnce for Scroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kept = window.use_keyed_state(ElementId::Name(format!("{}-kept", self.id).into()), cx, |_, _| ScrollHandle::new()).read(cx).clone();
        let h = self.handle.unwrap_or(kept);
        let mut inner = shows(div().id(self.id.clone()), &h).min_h_0().w_full().pr(px(12.0)).overflow_y_scroll().track_scroll(&h).child(self.child);
        let mut d = div().relative().flex().flex_col().min_h_0().w_full();
        d = match self.most {
            Some(m) => d.max_h(px(m)),
            None => {
                inner = inner.flex_1();
                d.flex_1().h_full()
            }
        };
        d.child(inner).child(scrollbar(format!("{}-bar", self.id), &h))
    }
}

// ------------------------------------------------------------- questions and boxes over the page

/// A box in the middle, the rest dimmed until it's answered. A press beside it is `away`.
pub fn over(id: &'static str, width: f32, away: impl Fn(&mut Window, &mut App) + 'static, inside: impl IntoElement) -> Over {
    Over { id, width, away: Rc::new(away), inside: inside.into_any_element() }
}
#[derive(IntoElement)]
pub struct Over {
    id: &'static str,
    width: f32,
    away: Act,
    inside: AnyElement,
}
impl RenderOnce for Over {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let (away, front) = (self.away, in_front(format!("{}-front", self.id), false, window, cx));
        let h = window.use_keyed_state(ElementId::Name(format!("{}-kept", self.id).into()), cx, |_, _| ScrollHandle::new()).read(cx).clone();
        div()
            .id(self.id)
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(Color32::from_black_alpha(110))
            .on_mouse_down(MouseButton::Left, move |_, w, cx| away(w, cx))
            .child(
                shows(div().id("box"), &h)
                    .track_scroll(&h)
                    .track_focus(&front)
                    .w(px(self.width + 36.0))
                    .max_w(relative(0.96))
                    .max_h(relative(0.96))
                    .p(px(18.0))
                    .rounded(px(8.0))
                    .bg(p.window)
                    .border_1()
                    .border_color(p.button_hover)
                    .overflow_y_scroll()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, w, _| w.prevent_default())
                    .child(self.inside),
            )
    }
}

/// The same with a title and a cross, the only way to close it: a press beside it does nothing.
pub fn dialog(id: &'static str, title: impl Into<SharedString>, width: f32, close: impl Fn(&mut Window, &mut App) + 'static, inside: impl IntoElement) -> Over {
    over(
        id,
        width,
        |_, _| {},
        col()
            .gap(px(8.0))
            .child(row().justify_between().child(strong(title).text_size(px(16.0))).child(btn("✖").id("close").small().choice(false).click(close)))
            .child(inside),
    )
}

/// Sharecrab's questions all look alike: an icon, a title and a line or two, centred, over
/// centred buttons (the main one filled blue, on the right).
pub fn ask_head(i: &str, title: impl Into<SharedString>, body: impl Into<SharedString>) -> Div {
    col().items_center().child(icon(i, 30.0, pal().accent)).child(strong(title).text_size(px(18.0)).mt(px(4.0))).child(weak(body).text_center().max_w_full())
}

/// A question's buttons, centred: (label, main).
pub fn ask_buttons(buttons: &[(&'static str, bool)], on: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
    let on = Rc::new(on);
    row().justify_center().gap(px(10.0)).mt(px(12.0)).children(buttons.iter().enumerate().map(|(k, (s, main))| {
        let on = on.clone();
        let b = btn(*s).size(if *main { 140.0 } else { 110.0 }, 32.0).click(move |w, cx| on(k, w, cx));
        if *main { b.main() } else { b }
    }))
}

/// Asked before something is deleted: what happens to it, and the button that does it. A press beside
/// it is a no.
pub fn ask_delete(what: impl Into<SharedString>, yes: &'static str, answer: impl Fn(bool, &mut Window, &mut App) + 'static) -> Over {
    let answer = Rc::new(answer);
    let no = answer.clone();
    let body = col()
        .child(ask_head("\u{E74D}", "Are you sure?", what))
        .child(ask_buttons(&[("Cancel", false), (yes, true)], move |k, w, cx| answer(k == 1, w, cx)));
    over("delete-file", 400.0, move |w, cx| no(false, w, cx), body)
}

/// A bar that fills from the left (0..1), with its text.
pub fn progress(f: f32, s: impl Into<SharedString>) -> Div {
    let p = pal();
    div()
        .relative()
        .w_full()
        .h(px(22.0))
        .rounded(px(4.0))
        .bg(p.field)
        .overflow_hidden()
        .child(div().absolute().top_0().left_0().bottom_0().w(relative(f.clamp(0.0, 1.0))).bg(p.select()))
        .child(div().absolute().inset_0().flex().items_center().px(px(8.0)).child(s.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_come_apart() {
        assert_eq!(split("🎥  Screen recording"), ("🎥", "Screen recording"));
        assert_eq!(split("✖"), ("✖", ""));
        assert_eq!(lead("➕ Add"), (Some("➕".into()), "Add".into()));
        assert_eq!(lead("Reset to defaults"), (None, "Reset to defaults".into()));
    }

    #[test]
    fn typed_numbers_are_read() {
        assert_eq!(read_number("12,5 s"), Some(12.5));
        assert_eq!(read_number(" -3 px"), Some(-3.0));
        assert_eq!(read_number("never"), None);
    }

    #[test]
    fn words_are_found() {
        let t = "one, two_three  four";
        assert_eq!(word_start(t, 14), 5);
        assert_eq!(word_start(t, 5), 0);
        assert_eq!(word_end(t, 0), 3);
        assert_eq!(word_end(t, 3), 14);
        assert_eq!(word_end(t, 14), t.len());
    }

    /// Every place on a slider gives a value that sits there again.
    #[test]
    fn sliders_go_there_and_back() {
        for log in [false, true] {
            let mut n = num("n", 0.0, 0.0..=400.0, |_, _, _| {});
            n.log = log;
            for v in [0.0, 1.0, 37.0, 100.0, 400.0] {
                assert_eq!(n.at_share(n.share(v)), v, "log {log}");
            }
        }
    }

    #[test]
    fn scrollbars_reach_both_ends() {
        assert_eq!(thumb(100.0, 100.0, 0.0, 0.0), None);
        assert_eq!(thumb(100.0, 50.0, 50.0, 0.0), Some((0.0, 50.0)));
        assert_eq!(thumb(100.0, 50.0, 50.0, 50.0), Some((50.0, 50.0)));
        assert_eq!(thumb(100.0, 10.0, 9990.0, 9990.0), Some((72.0, 28.0)), "never too small to take");
    }

    #[test]
    fn waking_is_not_lost() {
        use std::future::Future;
        let w = Wake::default();
        w.wake();
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::pin::pin!(w.wait()).poll(&mut cx).is_ready());
        let mut f = std::pin::pin!(w.wait());
        assert!(f.as_mut().poll(&mut cx).is_pending());
        w.wake();
        assert!(f.as_mut().poll(&mut cx).is_ready());
    }
}

/// Points, boxes and colours, as Sharecrab's drawing uses them.
pub mod geo {
    use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Vec2 {
        pub x: f32,
        pub y: f32,
    }
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Pos2 {
        pub x: f32,
        pub y: f32,
    }
    pub const fn vec2(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }
    pub const fn pos2(x: f32, y: f32) -> Pos2 {
        Pos2 { x, y }
    }
    impl Vec2 {
        pub const ZERO: Vec2 = vec2(0.0, 0.0);
        pub const fn new(x: f32, y: f32) -> Vec2 {
            vec2(x, y)
        }
        pub const fn splat(v: f32) -> Vec2 {
            vec2(v, v)
        }
        /// The direction at this angle (radians), one long.
        pub fn angled(a: f32) -> Vec2 {
            vec2(a.cos(), a.sin())
        }
        pub fn angle(self) -> f32 {
            self.y.atan2(self.x)
        }
        pub fn length(self) -> f32 {
            self.x.hypot(self.y)
        }
        pub fn length_sq(self) -> f32 {
            self.x * self.x + self.y * self.y
        }
        pub fn normalized(self) -> Vec2 {
            let l = self.length();
            if l > 0.0 { self / l } else { self }
        }
        pub fn dot(self, o: Vec2) -> f32 {
            self.x * o.x + self.y * o.y
        }
        pub fn rot90(self) -> Vec2 {
            vec2(self.y, -self.x)
        }
        pub fn abs(self) -> Vec2 {
            vec2(self.x.abs(), self.y.abs())
        }
        pub fn min_elem(self) -> f32 {
            self.x.min(self.y)
        }
        pub fn max_elem(self) -> f32 {
            self.x.max(self.y)
        }
        pub fn to_pos2(self) -> Pos2 {
            pos2(self.x, self.y)
        }
    }
    impl Pos2 {
        pub const ZERO: Pos2 = pos2(0.0, 0.0);
        pub const fn new(x: f32, y: f32) -> Pos2 {
            pos2(x, y)
        }
        pub fn to_vec2(self) -> Vec2 {
            vec2(self.x, self.y)
        }
        pub fn distance(self, o: Pos2) -> f32 {
            (self - o).length()
        }
        pub fn distance_sq(self, o: Pos2) -> f32 {
            (self - o).length_sq()
        }
        pub fn min(self, o: Pos2) -> Pos2 {
            pos2(self.x.min(o.x), self.y.min(o.y))
        }
        pub fn max(self, o: Pos2) -> Pos2 {
            pos2(self.x.max(o.x), self.y.max(o.y))
        }
        pub fn round(self) -> Pos2 {
            pos2(self.x.round(), self.y.round())
        }
        pub fn lerp(self, o: Pos2, t: f32) -> Pos2 {
            self + (o - self) * t
        }
    }
    impl Add<Vec2> for Pos2 {
        type Output = Pos2;
        fn add(self, r: Vec2) -> Pos2 {
            pos2(self.x + r.x, self.y + r.y)
        }
    }
    impl Sub<Vec2> for Pos2 {
        type Output = Pos2;
        fn sub(self, r: Vec2) -> Pos2 {
            pos2(self.x - r.x, self.y - r.y)
        }
    }
    impl Sub for Pos2 {
        type Output = Vec2;
        fn sub(self, r: Pos2) -> Vec2 {
            vec2(self.x - r.x, self.y - r.y)
        }
    }
    impl Add for Vec2 {
        type Output = Vec2;
        fn add(self, r: Vec2) -> Vec2 {
            vec2(self.x + r.x, self.y + r.y)
        }
    }
    impl Sub for Vec2 {
        type Output = Vec2;
        fn sub(self, r: Vec2) -> Vec2 {
            vec2(self.x - r.x, self.y - r.y)
        }
    }
    impl Neg for Vec2 {
        type Output = Vec2;
        fn neg(self) -> Vec2 {
            vec2(-self.x, -self.y)
        }
    }
    impl Mul<f32> for Vec2 {
        type Output = Vec2;
        fn mul(self, k: f32) -> Vec2 {
            vec2(self.x * k, self.y * k)
        }
    }
    impl Mul<Vec2> for f32 {
        type Output = Vec2;
        fn mul(self, v: Vec2) -> Vec2 {
            v * self
        }
    }
    impl Div<f32> for Vec2 {
        type Output = Vec2;
        fn div(self, k: f32) -> Vec2 {
            vec2(self.x / k, self.y / k)
        }
    }
    impl AddAssign<Vec2> for Pos2 {
        fn add_assign(&mut self, r: Vec2) {
            *self = *self + r;
        }
    }
    impl SubAssign<Vec2> for Pos2 {
        fn sub_assign(&mut self, r: Vec2) {
            *self = *self - r;
        }
    }
    impl AddAssign for Vec2 {
        fn add_assign(&mut self, r: Vec2) {
            *self = *self + r;
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Rect {
        pub min: Pos2,
        pub max: Pos2,
    }
    impl Rect {
        /// Holds nothing; grows to whatever is added.
        pub const NOTHING: Rect = Rect { min: pos2(f32::INFINITY, f32::INFINITY), max: pos2(f32::NEG_INFINITY, f32::NEG_INFINITY) };
        pub const fn from_min_max(min: Pos2, max: Pos2) -> Rect {
            Rect { min, max }
        }
        pub fn from_min_size(min: Pos2, size: Vec2) -> Rect {
            Rect { min, max: min + size }
        }
        pub fn from_center_size(c: Pos2, size: Vec2) -> Rect {
            Rect::from_min_size(c - size / 2.0, size)
        }
        pub fn from_two_pos(a: Pos2, b: Pos2) -> Rect {
            Rect { min: a.min(b), max: a.max(b) }
        }
        pub fn from_points(all: &[Pos2]) -> Rect {
            all.iter().fold(Rect::NOTHING, |r, p| Rect { min: r.min.min(*p), max: r.max.max(*p) })
        }
        pub fn width(&self) -> f32 {
            self.max.x - self.min.x
        }
        pub fn height(&self) -> f32 {
            self.max.y - self.min.y
        }
        pub fn size(&self) -> Vec2 {
            self.max - self.min
        }
        pub fn center(&self) -> Pos2 {
            self.min.lerp(self.max, 0.5)
        }
        pub fn left(&self) -> f32 {
            self.min.x
        }
        pub fn right(&self) -> f32 {
            self.max.x
        }
        pub fn top(&self) -> f32 {
            self.min.y
        }
        pub fn bottom(&self) -> f32 {
            self.max.y
        }
        pub fn left_top(&self) -> Pos2 {
            self.min
        }
        pub fn right_top(&self) -> Pos2 {
            pos2(self.max.x, self.min.y)
        }
        pub fn left_bottom(&self) -> Pos2 {
            pos2(self.min.x, self.max.y)
        }
        pub fn right_bottom(&self) -> Pos2 {
            self.max
        }
        pub fn contains(&self, p: Pos2) -> bool {
            p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
        }
        pub fn intersects(&self, o: Rect) -> bool {
            self.min.x <= o.max.x && o.min.x <= self.max.x && self.min.y <= o.max.y && o.min.y <= self.max.y
        }
        pub fn intersect(&self, o: Rect) -> Rect {
            Rect { min: self.min.max(o.min), max: self.max.min(o.max) }
        }
        pub fn union(&self, o: Rect) -> Rect {
            Rect { min: self.min.min(o.min), max: self.max.max(o.max) }
        }
        pub fn expand(&self, by: f32) -> Rect {
            Rect { min: self.min - Vec2::splat(by), max: self.max + Vec2::splat(by) }
        }
        pub fn shrink(&self, by: f32) -> Rect {
            self.expand(-by)
        }
        pub fn translate(&self, d: Vec2) -> Rect {
            Rect { min: self.min + d, max: self.max + d }
        }
        pub fn contains_rect(&self, o: Rect) -> bool {
            self.contains(o.min) && self.contains(o.max)
        }
        pub fn is_finite(&self) -> bool {
            [self.min.x, self.min.y, self.max.x, self.max.y].iter().all(|v| v.is_finite())
        }
        pub fn is_positive(&self) -> bool {
            self.width() > 0.0 && self.height() > 0.0
        }
    }

    /// Red, green, blue and how solid it is (not multiplied into the others).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Color32([u8; 4]);
    impl Color32 {
        pub const TRANSPARENT: Color32 = Color32([0, 0, 0, 0]);
        pub const BLACK: Color32 = Color32::from_rgb(0, 0, 0);
        pub const WHITE: Color32 = Color32::from_rgb(255, 255, 255);
        pub const LIGHT_BLUE: Color32 = Color32::from_rgb(0xAD, 0xD8, 0xE6);
        pub const fn from_rgb(r: u8, g: u8, b: u8) -> Color32 {
            Color32([r, g, b, 255])
        }
        pub const fn from_rgba_unmultiplied(r: u8, g: u8, b: u8, a: u8) -> Color32 {
            Color32([r, g, b, a])
        }
        pub const fn from_gray(v: u8) -> Color32 {
            Color32::from_rgb(v, v, v)
        }
        pub const fn from_black_alpha(a: u8) -> Color32 {
            Color32([0, 0, 0, a])
        }
        pub const fn from_white_alpha(a: u8) -> Color32 {
            Color32([255, 255, 255, a])
        }
        pub const fn r(&self) -> u8 {
            self.0[0]
        }
        pub const fn g(&self) -> u8 {
            self.0[1]
        }
        pub const fn b(&self) -> u8 {
            self.0[2]
        }
        pub const fn a(&self) -> u8 {
            self.0[3]
        }
        pub const fn to_srgba_unmultiplied(&self) -> [u8; 4] {
            self.0
        }
        /// As much see-through as `k` says (1 leaves it alone).
        pub fn gamma_multiply(self, k: f32) -> Color32 {
            let [r, g, b, a] = self.0;
            Color32([r, g, b, (a as f32 * k).round().clamp(0.0, 255.0) as u8])
        }
        pub fn lerp_to_gamma(&self, o: Color32, t: f32) -> Color32 {
            Color32(std::array::from_fn(|i| (self.0[i] as f32 + (o.0[i] as f32 - self.0[i] as f32) * t).round() as u8))
        }
    }
    #[cfg(windows)]
    impl From<Color32> for gpui::Hsla {
        fn from(c: Color32) -> gpui::Hsla {
            gpui::rgba(u32::from_be_bytes(c.0)).into()
        }
    }
    #[cfg(windows)]
    impl From<Color32> for gpui::Background {
        fn from(c: Color32) -> gpui::Background {
            gpui::Hsla::from(c).into()
        }
    }
    #[cfg(windows)]
    impl From<Color32> for gpui::Fill {
        fn from(c: Color32) -> gpui::Fill {
            gpui::Hsla::from(c).into()
        }
    }
}
