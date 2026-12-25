//! Sharecrab's own controls, drawn with GPUI: icons beside text, buttons, switches, text boxes,
//! sliders, number boxes, dropdowns, menus, scroll areas and questions. GPUI brings none of these.

use crate::style::*;
use geo::*;
use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, quad, relative, size, AnyElement, App, BorderStyle, Bounds, BoxShadow, ClickEvent, ContentMask, Context, CursorStyle, Div, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FontWeight, GlobalElementId, HitboxBehavior, KeyDownEvent, LayoutId, LineCap, LineJoin, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    PathStyle, Pixels, Point, RenderImage, ScrollEvent, ScrollHandle, SharedString, Stateful, StrokeOptions, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// GPUI, for every process that shows its windows.
pub fn run(start: impl FnOnce(&mut App) + 'static) {
    gpui::Application::new_inaccessible(crate::sys::window::platform()).run(|cx| {
        // Text in shades of its own colour, without coloured edges.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        // The pointer stays in sight while typing.
        cx.set_cursor_hide_mode(gpui::CursorHideMode::Never);
        crate::sys::fonts::add(cx);
        crate::sys::window::start(cx);
        start(cx)
    });
}

pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Set<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

// ------------------------------------------------------------- colours, fonts, waking the window

/// The colour themes: the logo's drawing and, for each theme, its colours (assets/brand). A theme file
/// (docs/themes.md) has the form of one theme in app-themes.json.
pub struct Theme {
    pub id: String,
    pub name: String,
    /// Its colours in the light look and in the dark look.
    looks: [Palette; 2],
    /// The one look it has: true, dark. None: it has both.
    pub only: Option<bool>,
    /// The logo's colours: of each blade, its lit side and its shaded side. Of an own picture, from the icons.
    logo_colours: [Color32; 10],
    logo: Logo,
    /// Where the logo comes from, as a theme file says it.
    logo_from: LogoFrom,
}

enum Logo {
    Drawn(resvg::usvg::Tree),
    Picture(image::RgbaImage),
}

/// The logo of a theme (its id), or an own picture (a PNG in base64).
#[derive(Clone, PartialEq)]
pub enum LogoFrom {
    Theme(String),
    Picture(String),
}

/// The side of an own logo picture, in pixels.
const OWN_LOGO: u32 = 256;

/// The colours of one look in a theme file, and what each one colours (the five icon colours follow).
pub const LOOK_COLOURS: [(&str, &str); 14] = [
    ("bg", "Menu and title bar"),
    ("panel", "Window background"),
    ("tile", "Cards"),
    ("tile_hover", "Cards under the pointer"),
    ("hover", "Chosen menu item"),
    ("sep", "Lines"),
    ("edge", "Edges"),
    ("field", "Text boxes"),
    ("button", "Buttons"),
    ("button_hover", "Buttons under the pointer"),
    ("window", "Menus and dialogs"),
    ("text", "Text"),
    ("weak", "Small text"),
    ("accent", "Accent"),
];

/// The name of the logo's colour `n` (0 to 9) in a theme file.
pub fn logo_colour_name(n: usize) -> String {
    format!("blade-{}-{}", n / 2 + 1, if n % 2 == 0 { "lit" } else { "shade" })
}

impl Theme {
    /// A theme from its part of app-themes.json or from a theme file. `fixed`: its colours as they are (a
    /// custom theme); else small text, the accent and the icons are moved as far as it takes to be read.
    pub fn parse(t: &serde_json::Value, fixed: bool) -> Result<Theme, String> {
        let both = fixed.then(|| Theme::with_both_looks(t));
        let t = both.as_ref().unwrap_or(t);
        let hex = |v: &serde_json::Value, what: &str| -> Result<Color32, String> {
            let s = v.as_str().ok_or_else(|| format!("{what} is missing."))?;
            let digits = s.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
            let v = digits.and_then(|d| u32::from_str_radix(d, 16).ok()).ok_or_else(|| format!("{what} is \"{}\", not a colour such as #1a2b3c.", s.chars().take(20).collect::<String>()))?;
            Ok(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
        };
        // A name of at most 40 letters; "Custom" without one.
        let name: String = t["name"].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(40).collect();
        let name = if name.trim().is_empty() { "Custom" } else { name.trim() };
        let mut looks = [Palette::default(); 2];
        for (dark, palette) in [false, true].into_iter().zip(&mut looks) {
            let which = if dark { "dark" } else { "light" };
            let look = &t[which];
            let c = |name: &str| hex(&look[name], &format!("The {which} colour \"{name}\""));
            let icons: Vec<Color32> = (0..5).map(|n| hex(&look["icons"][n], &format!("The {which} icon colour {}", n + 1))).collect::<Result<_, _>>()?;
            *palette = Palette {
                dark,
                bg: c("bg")?,
                text: c("text")?,
                weak: c("weak")?,
                tile: c("tile")?,
                tile_hover: c("tile_hover")?,
                sep: c("sep")?,
                hover: c("hover")?,
                accent: c("accent")?,
                panel: c("panel")?,
                edge: c("edge")?,
                // The theme has five; three more between each two.
                icons: std::array::from_fn(|i| icons[i / 4].lerp_to_gamma(icons[(i / 4 + 1).min(4)], (i % 4) as f32 / 4.0)),
                field: c("field")?,
                button: c("button")?,
                button_hover: c("button_hover")?,
                window: c("window")?,
                select: c("accent")?,
                red: Color32::from_rgb(0xE5, 0x73, 0x73),
                green: Color32::from_rgb(0x66, 0xBB, 0x6A),
                solid: Color32::BLACK,
            }
            .readable(fixed);
        }
        let id = t["id"].as_str().unwrap_or(CUSTOM).to_string();
        // Sharecrab's themes give the logo's colours; a theme file names a theme's logo, or has a picture.
        let (logo_colours, logo_from, picture) = if !fixed {
            let mut c = [Color32::BLACK; 10];
            for (n, c) in c.iter_mut().enumerate() {
                let key = logo_colour_name(n);
                *c = hex(&t["colours"][&key], &format!("The logo colour \"{key}\""))?;
            }
            (c, LogoFrom::Theme(id.clone()), None)
        } else if let Some(data) = t["logo_picture"].as_str() {
            let png = (data.len() <= 400_000).then(|| from_base64(data)).flatten().ok_or("The logo picture isn't a picture in base64.")?;
            let reader = || image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png);
            // Its size first: a small file can hold a very large picture.
            if reader().into_dimensions().map_err(|_| "The logo picture isn't a PNG picture.")? != (OWN_LOGO, OWN_LOGO) {
                return Err(format!("The logo picture must be {OWN_LOGO} by {OWN_LOGO} pixels."));
            }
            let picture = reader().decode().map_err(|_| "The logo picture isn't a PNG picture.")?;
            // The turning logo takes the icon colours of the dark look.
            let icons = looks[1].icons;
            let c = std::array::from_fn(|n| if n % 2 == 0 { icons[n * 2] } else { icons[(n - 1) * 2].lerp_to_gamma(Color32::BLACK, 0.4) });
            (c, LogoFrom::Picture(data.to_string()), Some(picture.into_rgba8()))
        } else {
            let of = t["logo"].as_str().unwrap_or("peacock");
            let theme = themes().iter().find(|t| t.id == of).ok_or_else(|| format!("No theme has the logo \"{}\".", of.chars().take(20).collect::<String>()))?;
            (theme.logo_colours, LogoFrom::Theme(of.to_string()), None)
        };
        let logo = match picture {
            Some(p) => Logo::Picture(p),
            None => {
                let mut drawing = include_str!("../assets/brand/icon.svg").to_string();
                for (n, c) in logo_colours.iter().enumerate() {
                    drawing = drawing.replace(&format!("{{{{{}}}}}", logo_colour_name(n)), &crate::colorpick::hex(*c));
                }
                Logo::Drawn(resvg::usvg::Tree::from_str(&drawing, &Default::default()).map_err(|e| format!("The logo couldn't be drawn: {e}"))?)
            }
        };
        let only = t["only"].as_str().filter(|_| fixed).map(|l| l == "dark");
        Ok(Theme { id, name: name.to_string(), looks, only, logo_colours, logo, logo_from })
    }

    /// A theme file with both looks. The one it may not have is that of the theme with the nearest accent,
    /// and `only` says which one it had.
    pub fn with_both_looks(file: &serde_json::Value) -> serde_json::Value {
        let mut both = file.clone();
        for (has, other) in [("dark", "light"), ("light", "dark")] {
            if file[has].is_object() && file[other].is_null() {
                let accent = file[has]["accent"].as_str().and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok()).unwrap_or(0).to_be_bytes();
                let far = |t: &Theme| {
                    let c = t.looks[usize::from(has == "dark")].accent;
                    [c.r(), c.g(), c.b()].iter().zip(&accent[1..]).map(|(a, b)| u32::from(a.abs_diff(*b)).pow(2)).sum::<u32>()
                };
                if let Some(near) = themes().iter().min_by_key(|t| far(t)) {
                    both[other] = near.to_file("")[other].take();
                }
                both["only"] = has.into();
            }
        }
        both
    }

    /// The same as it is saved: without the look it doesn't use.
    pub fn as_saved(file: &serde_json::Value) -> serde_json::Value {
        let mut file = file.clone();
        if let Some(f) = file.as_object_mut() {
            match f.remove("only").as_ref().and_then(|o| o.as_str()) {
                Some("dark") => _ = f.remove("light"),
                Some("light") => _ = f.remove("dark"),
                _ => {}
            }
        }
        file
    }

    pub fn logo_from(&self) -> &LogoFrom {
        &self.logo_from
    }

    /// This theme as a theme file, with its colours as they are shown, under another name.
    pub fn to_file(&self, name: &str) -> serde_json::Value {
        let look = |p: &Palette| {
            let mut m: serde_json::Map<String, serde_json::Value> = LOOK_COLOURS.iter().map(|(key, _)| (key.to_string(), crate::colorpick::hex(p.colour(key)).into())).collect();
            m.insert("icons".into(), (0..5).map(|n| serde_json::Value::from(crate::colorpick::hex(p.icons[n * 4]))).collect());
            m
        };
        let mut file = serde_json::json!({ "name": name, "dark": look(&self.looks[1]), "light": look(&self.looks[0]) });
        match &self.logo_from {
            LogoFrom::Theme(id) => file["logo"] = id.as_str().into(),
            LogoFrom::Picture(data) => file["logo_picture"] = data.as_str().into(),
        }
        if let Some(dark) = self.only {
            file["only"] = if dark { "dark" } else { "light" }.into();
        }
        Theme::as_saved(&file)
    }

    /// Its logo, `size` pixels wide and high.
    fn logo_rgba(&self, size: u32) -> image::RgbaImage {
        match &self.logo {
            Logo::Drawn(logo) => {
                let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).expect("the logo's size");
                let k = size as f32 / logo.size().width();
                resvg::render(logo, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
                straight(pixmap)
            }
            Logo::Picture(p) => image::imageops::resize(p, size, size, image::imageops::FilterType::Lanczos3),
        }
    }

    /// Its logo as a picture to show, `side` wide and high in this window.
    pub fn logo_picture(&self, side: f32, window: &Window) -> Arc<RenderImage> {
        render_image(self.logo_rgba((side * window.scale_factor()).round().max(1.0) as u32))
    }

    /// Its colours in the dark or the light look, or in the only one it has, as they are shown.
    pub fn look(&self, dark: bool) -> Palette {
        self.shown(self.only.unwrap_or(dark))
    }

    fn shown(&self, dark: bool) -> Palette {
        let p = self.looks[usize::from(dark)];
        if COLOUR_BLIND_ON.load(std::sync::atomic::Ordering::Relaxed) == 1 { p.for_colour_blind() } else { p }
    }

    /// The lit sides of the logo's five blades.
    fn blades(&self) -> [Color32; 5] {
        std::array::from_fn(|i| self.logo_colours[i * 2])
    }
}

/// All themes, and which one is used until another is chosen.
fn themes_and_main() -> &'static (Vec<Theme>, usize) {
    static ALL: std::sync::OnceLock<(Vec<Theme>, usize)> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let file: serde_json::Value = serde_json::from_str(include_str!("../assets/brand/app-themes.json")).expect("app-themes.json");
        let themes: Vec<Theme> = file["themes"].as_array().expect("the themes in app-themes.json").iter().map(|t| Theme::parse(t, false).expect("a theme of app-themes.json")).collect();
        let main = themes.iter().position(|t| file["main"].as_str() == Some(t.id.as_str())).expect("the main theme");
        (themes, main)
    })
}

/// Each of Sharecrab's themes with its colour-blind blades (app-themes.json: colour_blind): the same hues,
/// with a clear step in lightness from each blade to the next, so they are told apart without red and green.
fn colour_blind_themes() -> &'static [Theme] {
    static ALL: std::sync::OnceLock<Vec<Theme>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let file: serde_json::Value = serde_json::from_str(include_str!("../assets/brand/app-themes.json")).expect("app-themes.json");
        let themes = file["themes"].as_array().expect("the themes in app-themes.json");
        themes
            .iter()
            .map(|t| {
                let mut t = t.clone();
                t["colours"] = t["colour_blind"].clone();
                // The icons go along the same blades, from the lightest; `readable` makes them clear on the look.
                let icons: Vec<serde_json::Value> = (1..=5).rev().map(|n| t["colours"][format!("blade-{n}-lit")].clone()).collect();
                t["dark"]["icons"] = icons.clone().into();
                t["light"]["icons"] = icons.into();
                Theme::parse(&t, false).expect("a colour-blind theme of app-themes.json")
            })
            .collect()
    })
}

/// The bit in a theme's number for its colour-blind colours. Custom themes have none.
const COLOUR_BLIND: usize = 1 << 30;

/// Sharecrab's own themes. A number past them is the custom theme.
pub fn themes() -> &'static [Theme] {
    &themes_and_main().0
}

/// The id of the custom theme, made of the colours one chose (settings: custom_theme).
pub const CUSTOM: &str = "custom";

/// The custom theme in use: its number, its file, and the theme. Its number changes only with the
/// logo, as the pictures made of the logo are kept by it.
static CUSTOM_THEME: std::sync::RwLock<Option<(usize, String, Arc<Theme>)>> = std::sync::RwLock::new(None);

/// What `f` makes of theme `n`: a theme of Sharecrab's, or the custom one.
pub fn with_theme<R>(n: usize, f: impl FnOnce(&Theme) -> R) -> R {
    if n & COLOUR_BLIND != 0 {
        return f(&colour_blind_themes()[n & !COLOUR_BLIND]);
    }
    if let Some(t) = themes().get(n) {
        return f(t);
    }
    let custom = CUSTOM_THEME.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, _, t)| t.clone());
    match custom {
        Some(t) => f(&t),
        None => f(&themes()[themes_and_main().1]),
    }
}

pub fn is_custom(n: usize) -> bool {
    n >= themes().len() && n & COLOUR_BLIND == 0
}

/// The theme in use in this process, for every thread. Until it's set: the saved one.
static THEME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

/// Whether Sharecrab's themes show their colour-blind colours (settings: colour_blind); 2 until it's set.
static COLOUR_BLIND_ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

/// The theme as it is drawn: the chosen one, in its colour-blind colours when they are on.
pub fn theme() -> usize {
    use std::sync::atomic::Ordering::Relaxed;
    if THEME.load(Relaxed) == usize::MAX || COLOUR_BLIND_ON.load(Relaxed) == 2 {
        let saved = if cfg!(test) { Default::default() } else { crate::settings::Settings::load() };
        let _ = THEME.compare_exchange(usize::MAX, choose_theme(&saved.colour_theme, &saved.custom_theme), Relaxed, Relaxed);
        let _ = COLOUR_BLIND_ON.compare_exchange(2, u8::from(saved.colour_blind), Relaxed, Relaxed);
    }
    shown(THEME.load(Relaxed))
}

/// Theme `n` as it is drawn: in its colour-blind colours when they are on.
pub fn shown(n: usize) -> usize {
    if COLOUR_BLIND_ON.load(std::sync::atomic::Ordering::Relaxed) == 1 && n < themes().len() { n | COLOUR_BLIND } else { n }
}

/// The theme that is chosen, as the list of themes shows it.
pub fn chosen_theme() -> usize {
    theme() & !COLOUR_BLIND
}

pub fn set_colour_blind(on: bool) {
    COLOUR_BLIND_ON.store(u8::from(on), std::sync::atomic::Ordering::Relaxed);
}

/// The theme with this id; the main one when there is none.
pub fn find_theme(id: &str) -> usize {
    themes().iter().position(|t| t.id == id).unwrap_or(themes_and_main().1)
}

/// The number of the chosen theme: `custom` (a theme file) when the custom one is chosen and it can be read.
fn choose_theme(id: &str, custom: &str) -> usize {
    if id != CUSTOM {
        return find_theme(id);
    }
    let mut kept = CUSTOM_THEME.write().unwrap_or_else(|e| e.into_inner());
    if let Some((n, file, _)) = kept.as_ref() {
        if file == custom {
            return *n;
        }
    }
    let Ok(theme) = serde_json::from_str(custom).map_err(|e| e.to_string()).and_then(|v| Theme::parse(&v, true)) else {
        return find_theme("");
    };
    let n = match kept.as_ref() {
        Some((n, _, old)) if old.logo_from == theme.logo_from => *n,
        Some((n, _, _)) => n + 1,
        None => themes().len(),
    };
    *kept = Some((n, custom.to_string(), Arc::new(theme)));
    n
}

/// The colours of the small windows and frames over the screen, which are always dark.
pub fn screen_palette() -> Palette {
    with_theme(theme(), |t| t.shown(true))
}

pub fn screen_accent() -> Color32 {
    screen_palette().accent
}

/// The logo in a theme's colours, `size` pixels wide and high.
pub fn logo_rgba(theme: usize, size: u32) -> image::RgbaImage {
    with_theme(theme, |t| t.logo_rgba(size))
}

/// The colour of a dot on the tray icon.
pub type Dot = (u8, u8, u8);
/// Replay keeps what's on the screen.
pub const RED: Dot = (0xE5, 0x40, 0x40);
/// An update waits.
pub const AMBER: Dot = (0xFF, 0xA8, 0x00);

/// A dot in the lower right corner of an icon.
pub fn add_dot(px: &mut [u8], size: u32, colour: Dot) {
    let s = size as f32;
    let (cx, cy, r) = (s * 0.76, s * 0.76, s * 0.25);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = ((y * size + x) * 4) as usize;
            // A dark ring keeps the dot apart from the icon, then the dot itself.
            let ring = (r + 1.0 - d).clamp(0.0, 1.0);
            let dot = (r - 0.5 - d).clamp(0.0, 1.0);
            if ring > 0.0 {
                let (cr, cg, cb) = if dot > 0.0 { colour } else { (0x20, 0x20, 0x20) };
                let a = ring.max(dot);
                px[i] = cr;
                px[i + 1] = cg;
                px[i + 2] = cb;
                px[i + 3] = (px[i + 3] as f32).max(a * 255.0) as u8;
            }
        }
    }
}

/// An own logo from an SVG drawing or a picture file: square, `OWN_LOGO` wide, as a PNG in base64.
/// A drawing may not load other files.
pub fn own_logo(bytes: &[u8], drawing: bool) -> Result<String, String> {
    let side = OWN_LOGO;
    let mut square = image::RgbaImage::new(side, side);
    if drawing {
        // Packed drawings (SVGZ) could unpack to any size.
        if bytes.starts_with(&[0x1f, 0x8b]) {
            return Err("Packed drawings (SVGZ) can't be used. Save it as a plain SVG.".into());
        }
        let mut options = resvg::usvg::Options::default();
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        options.fontdb_mut().load_system_fonts();
        let tree = resvg::usvg::Tree::from_data(bytes, &options).map_err(|_| "It isn't an SVG drawing.".to_string())?;
        let (w, h) = (tree.size().width(), tree.size().height());
        let k = side as f32 / w.max(h);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(side, side).ok_or("The drawing couldn't be made.")?;
        let at = resvg::tiny_skia::Transform::from_row(k, 0.0, 0.0, k, (side as f32 - w * k) / 2.0, (side as f32 - h * k) / 2.0);
        resvg::render(&tree, at, &mut pixmap.as_mut());
        square = straight(pixmap);
    } else {
        let unknown = || "It isn't a PNG, JPEG, WebP or BMP picture.".to_string();
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|_| unknown())?;
        if !matches!(reader.format(), Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP | image::ImageFormat::Bmp)) {
            return Err(unknown());
        }
        // A small file can hold a very large picture.
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(8192), Some(8192), Some(300 * 1024 * 1024));
        reader.limits(limits);
        let picture = reader.decode().map_err(|_| "The picture can't be read, or it is larger than 8192 by 8192 pixels.".to_string())?.into_rgba8();
        let k = side as f32 / picture.width().max(picture.height()) as f32;
        let (w, h) = (((picture.width() as f32 * k).round() as u32).clamp(1, side), ((picture.height() as f32 * k).round() as u32).clamp(1, side));
        let small = image::imageops::resize(&picture, w, h, image::imageops::FilterType::Lanczos3);
        image::imageops::overlay(&mut square, &small, i64::from((side - w) / 2), i64::from((side - h) / 2));
    }
    if square.pixels().all(|p| p[3] == 0) {
        return Err("The picture is empty.".into());
    }
    let mut png = Vec::new();
    square.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(to_base64(&png))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn to_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { BASE64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes() {
        n = n << 6 | BASE64.iter().position(|b| *b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A drawn picture with its colours as they are, not multiplied by how solid they are.
pub fn straight(pixmap: resvg::tiny_skia::Pixmap) -> image::RgbaImage {
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut raw = pixmap.take();
    for pixel in raw.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(w, h, raw).expect("as many bytes as the picture has")
}

/// The logo in a window, `side` wide and high.
pub fn logo(theme: usize, side: f32, window: &Window) -> Div {
    thread_local!(static DRAWN: RefCell<std::collections::HashMap<(usize, u32), Arc<RenderImage>>> = RefCell::default());
    let pixels = (side * window.scale_factor()).round().max(1.0) as u32;
    let picture = DRAWN.with_borrow_mut(|d| {
        // Of the custom theme, only its colours of now.
        if is_custom(theme) {
            d.retain(|(t, _), _| !is_custom(*t) || *t == theme);
        }
        d.entry((theme, pixels)).or_insert_with(|| render_image(logo_rgba(theme, pixels))).clone()
    });
    div().flex_none().size(px(side)).child(gpui::img(picture).size_full())
}

pub use crate::style::{MENU_LINE, SPIN_FADE, TURN};

/// How much of the turning logo shows over the still one (0 to 1), from the seconds since the click
/// and since the turn ended. The turning logo's first and last frames are a shaded drawing of the logo,
/// not the flat logo, so the two fade into each other; the turn itself eases in and out.
pub fn spin_shown(since_click: f32, since_end: Option<f32>) -> f32 {
    let smooth = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    // Ended while it was still fading in: it fades out from where it was.
    let fade_in = smooth(since_click / SPIN_FADE);
    since_end.map_or(fade_in, |e| fade_in.min(1.0 - smooth(e / SPIN_FADE)))
}

/// Whether the system lets animations show, for a click that plays one.
pub fn animations_on() -> bool {
    crate::sys::pc::moves()
}

/// The loading animation with its own name (one per place in a window), and whether its turn is over.
/// Its frames are freed in the first frame it isn't shown.
pub fn loading_as(key: &'static str, side: f32, done: bool, window: &mut Window, cx: &mut App) -> (Div, bool) {
    loading_told(key, side, done, None, window, cx)
}

/// `turn` is told how far it is.
fn loading_told(key: &'static str, side: f32, done: bool, turn: Option<Rc<Cell<Turn>>>, window: &mut Window, cx: &mut App) -> (Div, bool) {
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|l: &mut Loading, cx| {
            if let Some(old) = l.picture.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
        })
        .detach();
        Loading::new(crate::sys::pc::moves())
    });
    let over = state.update(cx, |l, _| {
        l.tick(done);
        if let Some(turn) = turn {
            turn.set(Turn { at: l.at, then: l.last });
        }
        l.over()
    });
    if !over {
        window.request_animation_frame();
    }
    (state.update(cx, |l, _| l.show(l.at as usize % LOADING_FRAMES, side, side, window)), over)
}

/// How far one turn is (0 to 1) at `t` seconds after its start: it starts and ends slowly.
pub fn turn_at(t: f32) -> f32 {
    let x = (t / TURN).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The logo as the loading animation draws it, `turn` (0 to 1) of the way round: at 0 and at 1 it's the
/// same picture, so a turn starts and ends on the logo standing still. Its C is as big as the logo's in a
/// box `side` wide, and in the same place.
pub fn logo_pose(key: &'static str, side: f32, turn: f32, window: &mut Window, cx: &mut App) -> Div {
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|l: &mut Loading, cx| {
            if let Some(old) = l.picture.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
        })
        .detach();
        Loading::new(true)
    });
    state.update(cx, |l, _| l.show(pose_frame(turn), side, side / POSE_C, window))
}

/// How big the loading animation's frame is next to the logo: its C takes less of its frame than the
/// logo's C takes of the logo (measured by the test below).
const POSE_C: f32 = 0.9;

/// The animation's frame `turn` (0 to 1) of the way round; 1 is frame 0 again.
fn pose_frame(turn: f32) -> usize {
    (turn.clamp(0.0, 1.0) * LOADING_FRAMES as f32).round() as usize % LOADING_FRAMES
}

/// The glowing wave of the README banner, `width` by `height`: its waves run to the right, and a light runs along it
/// from left to right. It fades in when it's first shown and, once `done`, fades out; then it's over
/// (the bool) and its picture is freed. With Windows animations off it stands still, without the light.
pub fn wave(key: &'static str, width: f32, height: f32, done: bool, window: &mut Window, cx: &mut App) -> (Div, bool) {
    struct Wave {
        began: Instant,
        ended: Option<Instant>,
        picture: Option<Arc<RenderImage>>,
    }
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|w: &mut Wave, cx| {
            if let Some(old) = w.picture.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
        })
        .detach();
        Wave { began: Instant::now(), ended: None, picture: None }
    });
    let moving = crate::sys::pc::moves();
    let (w, h) = ((width * window.scale_factor()).round().max(1.0) as u32, (height * window.scale_factor()).round().max(1.0) as u32);
    let (picture, old, shown, over) = state.update(cx, |s, _| {
        if done && s.ended.is_none() {
            s.ended = Some(Instant::now());
        }
        let since_end = s.ended.map(|e| e.elapsed().as_secs_f32());
        let over = !moving && done || since_end.is_some_and(|e| e >= SPIN_FADE);
        if over {
            // Gone: nothing drawn, and its picture is let go.
            return (None, s.picture.take(), 0.0, true);
        }
        let (t, shown) = if moving { (s.began.elapsed().as_secs_f32(), spin_shown(s.began.elapsed().as_secs_f32(), since_end)) } else { (0.0, if done { 0.0 } else { 1.0 }) };
        let old = s.picture.replace(render_image(wave_rgba(theme(), w, h, t, moving)));
        (s.picture.clone(), old, shown, false)
    });
    if let Some(old) = old {
        let _ = window.drop_image(old);
    }
    if moving && !over {
        window.request_animation_frame();
    }
    (div().flex_none().w(px(width)).h(px(height)).opacity(shown).children(picture.map(|p| gpui::img(p).size_full())), over)
}

/// The waves, back to front: how high, how long, seconds to run one length, how far down, where it starts
/// (of a length), how strong, how wide its glow. docs/images/banner.svg is made from the same numbers.
const WAVES: [(f32, f32, f32, f32, f32, f32, f32); 3] = [(30.0, 1150.0, 9.5, -14.0, 0.6, 0.3, 0.4), (16.0, 560.0, 6.5, 16.0, 0.3, 0.5, 0.6), (26.0, 800.0, 4.0, 0.0, 0.0, 1.0, 1.0)];
/// A wave's glow, outside in: how strong, how wide (times the line).
const WAVE_GLOW: [(f32, f32); 5] = [(0.05, 11.5), (0.07, 8.0), (0.1, 5.0), (0.16, 2.75), (1.0, 1.0)];

/// The space between the stacked lines of the setup card: the title and its line, the last line and the buttons.
pub const TEXT_GAP: f32 = 2.0;
/// The text sizes of the setup card: its title, the line under it, and the lines of what was done.
pub const TITLE_SIZE: f32 = 17.0;
pub const LINE_SIZE: f32 = 13.0;
pub const NOTE_SIZE: f32 = 12.0;

/// The empty space a line of text has above and below its letters (the lines are 1.618 of the text size).
#[cfg(windows)]
fn text_lead(size: f32) -> f32 {
    size * (1.618 - 1.0) / 2.0
}

/// The space between the wordmark and the title under it, on a card of this height.
pub fn title_gap(height: f32) -> f32 {
    height * 0.05
}

/// The space the buttons get over the last line: the same as between the wordmark's letters and the title's
/// letters (the wordmark picture has room under its letters, the title some empty space above its own, the
/// last line some below its own).
#[cfg(windows)]
pub fn gap_above_buttons(width: f32, height: f32) -> f32 {
    wordmark_room(width) + title_gap(height) + text_lead(TITLE_SIZE) - text_lead(NOTE_SIZE)
}

/// The empty space the wordmark's picture has under its letters (the `room` of `wordmark_view`), in a card
/// `width` wide: the letters end this far above the picture's edge.
#[cfg(windows)]
pub fn wordmark_room(width: f32) -> f32 {
    // The picture is the letters' height plus the room above and below them.
    wordmark_height(width) * WORDMARK_ROOM / (1.0 + 2.0 * WORDMARK_ROOM)
}

/// What the README banner card shows (see `banner`).
pub struct Banner<'a> {
    /// Its own name in the window (its pictures and animations go by it).
    pub key: &'static str,
    pub width: f32,
    pub height: f32,
    pub corner: f32,
    /// Where the wordmark's top is; by default near the top with a title, else in the middle.
    pub mark_top: Option<f32>,
    /// What's going on, where the banner says what Sharecrab does; without it the wordmark stands in
    /// the middle.
    pub title: Option<&'a str>,
    pub line: Option<String>,
    /// How much of the title and line shows (0 to 1), for fading them in.
    pub text_shown: f32,
    /// 0 to 1: fills a thin bar along the bottom.
    pub progress: Option<f32>,
    /// The C turns; otherwise it stands still.
    pub busy: bool,
    /// How strong the waves are (0 to 1).
    pub waves: f32,
    /// The C ends its turn and the waves fade out.
    pub done: bool,
    /// Is told how far the C's turn is, at each picture.
    pub turn: Option<Rc<Cell<Turn>>>,
}

impl Default for Banner<'_> {
    fn default() -> Self {
        Banner { key: "banner", width: 520.0, height: 250.0, corner: 0.0, mark_top: None, title: None, line: None, text_shown: 1.0, progress: None, busy: true, done: false, waves: 1.0, turn: None }
    }
}

/// The README banner as a card: its background, the "sharecrab" wordmark with the turning logo as its
/// C, the waves at the bottom, and what's going on. It stays dark in a light theme too; its glows and
/// the C take the theme's colours.
pub fn banner(b: Banner, window: &mut Window, cx: &mut App) -> Div {
    struct Backdrop {
        made: (usize, u32, u32),
        pictures: Option<(Arc<RenderImage>, Arc<RenderImage>)>,
    }
    let Banner { key, width, height, corner, mark_top, title, line, text_shown, progress, busy, done, waves, turn } = b;
    let scale = window.scale_factor();
    let (w, h) = ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32);
    // The wordmark: 78% of the width, with room at both ends; measured from the banner's drawing, so
    // no letter is ever cut. Near the top with a title, else in the middle.
    let view = wordmark_view().0;
    let mark_w = width * MARK_WIDE;
    let mark_h = mark_w * view[3] / view[2];
    let mark_top = mark_top.unwrap_or(if title.is_some() { height * 0.11 } else { (height * 0.78 - mark_h) / 2.0 });
    let mark_px = ((mark_w * scale).round().max(1.0) as u32, (mark_h * scale).round().max(1.0) as u32);
    let theme = theme();
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|b: &mut Backdrop, cx| {
            if let Some((back, mark)) = b.pictures.take() {
                cx.defer(move |cx| {
                    cx.drop_image(back, None);
                    cx.drop_image(mark, None);
                });
            }
        })
        .detach();
        Backdrop { made: (usize::MAX, 0, 0), pictures: None }
    });
    let (pictures, old) = state.update(cx, |b, _| {
        let mut old = None;
        if b.made != (theme, w, h) || b.pictures.is_none() {
            b.made = (theme, w, h);
            let back = render_image(banner_back(theme, w, h));
            let mark = render_image(banner_mark(mark_px.0, mark_px.1, MARK_ON_DARK));
            old = b.pictures.replace((back, mark));
        }
        (b.pictures.clone(), old)
    });
    if let Some((back, mark)) = old {
        let _ = window.drop_image(back);
        let _ = window.drop_image(mark);
    }
    // The C of the wordmark, in its picture. Standing
    // still, it shows its first frame (a turn that's over at once): the same picture it turns from.
    let (c_centre, spin_half) = banner_c(width, mark_top);
    let spin_side = 2.0 * spin_half;
    let names: [&'static str; 3] = match key {
        "setup-banner" => ["setup-banner-c", "setup-banner-still", "setup-banner-wave"],
        _ => ["banner-c", "banner-still", "banner-wave"],
    };
    let (spin, _) = if busy { loading_told(names[0], spin_side, done, turn, window, cx) } else { loading_as(names[1], spin_side, true, window, cx) };
    let wave_h = height * 0.28;
    let (wave_div, _) = wave(names[2], width, wave_h, done, window, cx);
    let layer = || div().absolute();
    let (back, mark) = pictures.map_or((None, None), |(b, m)| (Some(b), Some(m)));
    div()
        .flex_none()
        .relative()
        .w(px(width))
        .h(px(height))
        .overflow_hidden()
        .rounded(px(corner))
        .children(back.map(|b| layer().top_0().left_0().size_full().child(gpui::img(b).size_full().rounded(px(corner)))))
        .child(layer().bottom_0().left_0().opacity(waves).child(wave_div))
        .children(mark.map(|m| layer().top(px(mark_top)).left(px((width - mark_w) / 2.0)).w(px(mark_w)).h(px(mark_h)).child(gpui::img(m).size_full())))
        .child(layer().left(px(c_centre.0 - spin_side / 2.0)).top(px(c_centre.1 - spin_side / 2.0)).child(spin))
        .children(progress.map(|f| {
            let bar = with_theme(theme, Theme::blades)[3];
            layer().bottom_0().left_0().h(px(3.0)).w(px(width * f.clamp(0.0, 1.0))).bg(gpui::rgb(u32::from_be_bytes([0, bar.r(), bar.g(), bar.b()])))
        }))
        .children(title.map(|title| {
            layer()
                .top(px(mark_top + mark_h + title_gap(height)))
                .left_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(TEXT_GAP))
                .opacity(text_shown)
                .font_family(crate::sys::fonts::banner_font())
                .child(div().text_size(px(TITLE_SIZE)).font_weight(FontWeight::SEMIBOLD).text_color(gpui::rgb(0xeef2f8)).child(title.to_string()))
                .children(line.map(|l| div().text_size(px(LINE_SIZE)).text_color(gpui::rgb(0xaebbd4)).child(l)))
        }))
}

/// The part of a banner's width that its wordmark takes.
const MARK_WIDE: f32 = 0.78;

/// The C that turns in the wordmark on a banner this wide, with the wordmark's top at `mark_top`: the middle
/// of the loading animation, and half its width.
pub fn banner_c(width: f32, mark_top: f32) -> ((f32, f32), f32) {
    let (view, c) = wordmark_view();
    let k = width * MARK_WIDE / view[2];
    (((width - width * MARK_WIDE) / 2.0 + k * (c[0] + c[2] / 2.0 - view[0]), mark_top + k * (c[1] + c[3] / 2.0 - view[1])), k * c[2].max(c[3]) / 2.0 / SPIN_C)
}

/// The banner's background, its glows in the theme's colours, filling `w` by `h` (cut, not squeezed).
pub fn banner_back(theme: usize, w: u32, h: u32) -> image::RgbaImage {
    let blades = with_theme(theme, Theme::blades);
    let hex = |c: Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 1600 520" preserveAspectRatio="xMidYMid slice"><defs>
<linearGradient id="back" x1="0" y1="0" x2="1600" y2="520" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#1b2433"/><stop offset="0.5" stop-color="#10161f"/><stop offset="1" stop-color="#0a0d14"/></linearGradient>
<radialGradient id="g1" cx="330" cy="120" r="560" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="{a}" stop-opacity="0.38"/><stop offset="1" stop-color="{a}" stop-opacity="0"/></radialGradient>
<radialGradient id="g2" cx="1260" cy="420" r="600" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="{b}" stop-opacity="0.36"/><stop offset="1" stop-color="{b}" stop-opacity="0"/></radialGradient>
</defs><rect x="-2000" y="-2000" width="5600" height="4520" fill="url(#back)"/><rect x="-2000" y="-2000" width="5600" height="4520" fill="url(#g1)"/><rect x="-2000" y="-2000" width="5600" height="4520" fill="url(#g2)"/></svg>"##,
        // As in the banner: the fourth blade's colour at the top left, the first one's at the bottom right.
        a = hex(blades[3]),
        b = hex(blades[0])
    );
    svg_rgba(&svg, w, h)
}

const BANNER: &str = include_str!("../docs/images/banner.svg");

/// How tall the banner's wordmark is in a card `width` wide.
#[cfg(windows)]
pub fn wordmark_height(width: f32) -> f32 {
    let view = wordmark_view().0;
    width * MARK_WIDE * view[3] / view[2]
}

/// The banner's wordmark parts with these fills (gradient names), as path elements.
fn banner_paths(fills: &[&str]) -> String {
    fills
        .iter()
        .filter_map(|f| {
            let start = format!(r#"<path fill="url(#{f})""#);
            let at = BANNER.find(&start)?;
            BANNER[at..].find("/>").map(|end| BANNER[at..at + end + 2].to_string())
        })
        .collect()
}

/// The room the wordmark's picture leaves around its letters, as a part of the letters' height.
const WORDMARK_ROOM: f32 = 0.06;

/// The wordmark in the banner's drawing (x, y, width, height): the box its letters are shown in, with a
/// little room, and where its C is. Measured once from docs/images/banner.svg.
fn wordmark_view() -> ([f32; 4], [f32; 4]) {
    static VIEW: std::sync::OnceLock<([f32; 4], [f32; 4])> = std::sync::OnceLock::new();
    *VIEW.get_or_init(|| {
        let bounds = |fills: &[&str]| {
            let paths = banner_paths(fills);
            let plain = fills.iter().fold(paths, |p, f| p.replace(&format!("url(#{f})"), "#ffffff"));
            let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="520"><g transform="matrix(0.85 0 0 0.85 212 22)">{plain}</g></svg>"##);
            resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).map_or([0.0, 0.0, 1600.0, 520.0], |t| {
                let r = t.root().abs_bounding_box();
                [r.x(), r.y(), r.width(), r.height()]
            })
        };
        let letters = bounds(&["peacock-wordmark-on-dark-linear-gradient-1"]);
        let c = bounds(&(2..=6).map(|i| ["peacock-wordmark-on-dark-linear-gradient-2", "peacock-wordmark-on-dark-linear-gradient-3", "peacock-wordmark-on-dark-linear-gradient-4", "peacock-wordmark-on-dark-linear-gradient-5", "peacock-wordmark-on-dark-linear-gradient-6"][i - 2]).collect::<Vec<_>>());
        let room = letters[3] * WORDMARK_ROOM;
        ([letters[0] - room, letters[1] - room, letters[2] + 2.0 * room, letters[3] + 2.0 * room], c)
    })
}

/// The letters' colours on the banner, which is always dark.
const MARK_ON_DARK: [Color32; 2] = [Color32::WHITE, Color32::from_rgb(0xae, 0xbb, 0xd4)];
/// The part of its frame that the turning logo's C takes.
const SPIN_C: f32 = 0.83;

/// The wordmark on a page, `width` wide, its letters in the theme's text colour. `c` draws its C, as a
/// `logo_pose` this wide and high.
pub fn wordmark(key: &'static str, width: f32, window: &mut Window, cx: &mut App, c: impl FnOnce(f32, &mut Window, &mut App) -> AnyElement) -> Div {
    type Letters = Option<((u32, u32, [Color32; 2]), Arc<RenderImage>)>;
    let (view, at) = wordmark_view();
    let k = width / view[2];
    let height = view[3] * k;
    let px_of = |v: f32| (v * window.scale_factor()).round().max(1.0) as u32;
    let p = pal();
    let made = (px_of(width), px_of(height), [p.text, p.weak]);
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|l: &mut Letters, cx| {
            if let Some((_, old)) = l.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
        })
        .detach();
        Letters::None
    });
    let (letters, old) = state.update(cx, |l, _| {
        let old = if l.as_ref().is_some_and(|l| l.0 == made) { None } else { l.replace((made, render_image(banner_mark(made.0, made.1, made.2)))) };
        (l.as_ref().map(|l| l.1.clone()), old)
    });
    if let Some((_, old)) = old {
        let _ = window.drop_image(old);
    }
    let side = at[2].max(at[3]) * k / SPIN_C * POSE_C;
    let (x, y) = ((at[0] + at[2] / 2.0 - view[0]) * k, (at[1] + at[3] / 2.0 - view[1]) * k);
    div()
        .flex_none()
        .relative()
        .w(px(width))
        .h(px(height))
        .children(letters.map(|l| gpui::img(l).size_full()))
        .child(div().absolute().left(px(x - side / 2.0)).top(px(y - side / 2.0)).child(c(side, window, cx)))
}

/// The letters of the banner's wordmark (its C is drawn apart), `w` by `h`, from one colour at the top
/// to another at the bottom.
fn banner_mark(w: u32, h: u32, colours: [Color32; 2]) -> image::RgbaImage {
    let [top, bottom] = colours.map(|c| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()));
    let letters = banner_paths(&["peacock-wordmark-on-dark-linear-gradient-1"]);
    let [vx, vy, vw, vh] = wordmark_view().0;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{vx} {vy} {vw} {vh}" preserveAspectRatio="none"><defs><linearGradient id="peacock-wordmark-on-dark-linear-gradient-1" x1="0" y1="80" x2="0" y2="290" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="{top}"/><stop offset="1" stop-color="{bottom}"/></linearGradient></defs><g transform="matrix(0.85 0 0 0.85 212 22)">{letters}</g></svg>"##
    );
    svg_rgba(&svg, w, h)
}

/// A drawing of ours, `w` by `h` (empty if it can't be read).
fn svg_rgba(svg: &str, w: u32, h: u32) -> image::RgbaImage {
    let Ok(tree) = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()) else { return image::RgbaImage::new(w, h) };
    let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(w, h) else { return image::RgbaImage::new(w, h) };
    let k = (w as f32 / tree.size().width()).min(h as f32 / tree.size().height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pixmap.as_mut());
    straight(pixmap)
}

/// One picture of the wave, `t` seconds in (the banner's drawing: 1600 wide, the line between 340 and 500).
fn wave_rgba(theme: usize, w: u32, h: u32, t: f32, light: bool) -> image::RgbaImage {
    use resvg::tiny_skia::{Color, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform};
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    // Three waves that run to the right, each at its own speed, over a line that climbs from 460 to
    // 390: the main one in front, two fainter ones behind. Points every 100, joined smoothly (Catmull-Rom).
    let (sx, sy) = (w as f32 / 1600.0, h as f32 / 220.0);
    let at = |x: f32, y: f32| (x * sx, (y - 310.0) * sy);
    let path_of = |&(high, long, secs, shift, phase, _, _): &(f32, f32, f32, f32, f32, f32, f32)| {
        let wave_y = |x: f32| 460.0 - 70.0 * x / 1600.0 + shift + high * (std::f32::consts::TAU * (x / long - t / secs + phase)).sin();
        let knots: Vec<(f32, f32)> = (0..19).map(|i| -100.0 + 100.0 * i as f32).map(|x| (x, wave_y(x))).collect();
        let mut pb = PathBuilder::new();
        let (x, y) = at(knots[1].0, knots[1].1);
        pb.move_to(x, y);
        for i in 1..17 {
            let (b, c, n, nn) = (knots[i - 1], knots[i], knots[i + 1], knots[i + 2]);
            let one = at(c.0 + (n.0 - b.0) / 6.0, c.1 + (n.1 - b.1) / 6.0);
            let two = at(n.0 - (nn.0 - c.0) / 6.0, n.1 - (nn.1 - c.1) / 6.0);
            let to = at(n.0, n.1);
            pb.cubic_to(one.0, one.1, two.0, two.1, to.0, to.1);
        }
        pb.finish()
    };
    let Some(mut pixmap) = Pixmap::new(w, h) else { return image::RgbaImage::new(w, h) };
    let core = (h as f32 * 0.05).max(1.5);
    let blades = with_theme(theme, Theme::blades);
    let colour = |c: Color32, a: f32| Color::from_rgba8(c.r(), c.g(), c.b(), (a * 255.0).round() as u8);
    // From the last blade's colour on the left to the first one's on the right, as in the banner.
    let along = |a: f32| -> Vec<GradientStop> { blades.iter().rev().enumerate().map(|(i, c)| GradientStop::new(i as f32 / 4.0, colour(*c, a))).collect() };
    let stroke = |pixmap: &mut Pixmap, path: &resvg::tiny_skia::Path, stops: Vec<GradientStop>, from: f32, to: f32, width: f32| {
        let Some(shader) = LinearGradient::new(Point::from_xy(from, 0.0), Point::from_xy(to, 0.0), stops, SpreadMode::Pad, Transform::identity()) else { return };
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        let line = Stroke { width, line_cap: resvg::tiny_skia::LineCap::Round, ..Stroke::default() };
        pixmap.stroke_path(path, &paint, &line, Transform::identity(), None);
    };
    let mut front = None;
    for wave in &WAVES {
        let Some(path) = path_of(wave) else { continue };
        let (strength, glow) = (wave.5, wave.6);
        let glows: &[(f32, f32)] = if glow >= 1.0 { &WAVE_GLOW } else { &WAVE_GLOW[2..] };
        for &(a, k) in glows {
            let width = core * k * if k > 1.0 { glow } else if glow < 1.0 { 0.75 } else { 1.0 };
            stroke(&mut pixmap, &path, along((a * strength).min(1.0)), 0.0, w as f32, width);
        }
        front = Some(path);
    }
    let Some(path) = front else { return image::RgbaImage::new(w, h) };
    if light {
        let x = (-460.0 + 2100.0 * smooth((t / 3.5).fract())) * sx;
        let white = |a: f32| Color32::from_rgba_unmultiplied(255, 255, 255, (a * 255.0) as u8);
        for (a, k) in [(0.12, 7.5), (0.25, 3.5), (0.85, 1.0)] {
            let stops = [0.0, a, 0.0].iter().enumerate().map(|(i, v)| GradientStop::new(i as f32 / 2.0, colour(white(1.0), *v))).collect();
            stroke(&mut pixmap, &path, stops, x, x + 420.0 * sx, core * k);
        }
    }
    // The ends fade away, so the glow has no edge.
    let mut img = straight(pixmap);
    let fade = (w as f32 * 0.12).max(1.0);
    for (x, _, p) in img.enumerate_pixels_mut() {
        let edge = ((x as f32 + 0.5).min(w as f32 - x as f32 - 0.5) / fade).min(1.0);
        p[3] = (p[3] as f32 * smooth(edge)).round() as u8;
    }
    img
}

/// 180 pictures, 60 a second. They hold light, not colour, so one set does for all themes. Each has two
/// halves: the upper one says which blade (red), its shade (green) and shine (blue), the lower one how
/// solid it is (red) and the shadow under it (green).
static LOADING: &[u8] = include_bytes!("../assets/brand/loading.webp");
pub const LOADING_FRAMES: usize = 180;

/// How far the loading animation was (in its pictures), and when.
#[derive(Clone, Copy)]
#[cfg_attr(not(windows), allow(dead_code))] // (Only the setup asks.)
pub struct Turn {
    pub at: f32,
    pub then: Instant,
}

/// The loading animation's pictures as it shows them, for something else that draws it.
pub struct Turning(Loading);

impl Turning {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Turning {
        Turning(Loading::new(true))
    }

    /// Picture `n`, `pixels` wide, premultiplied.
    pub fn picture(&mut self, n: usize, pixels: u32) -> image::RgbaImage {
        let mut picture = shrink(self.0.paint(n, theme()), pixels);
        for p in picture.pixels_mut() {
            let solid = u32::from(p[3]);
            for v in &mut p.0[..3] {
                *v = ((u32::from(*v) * solid + 127) / 255) as u8;
            }
        }
        picture
    }
}

struct Loading {
    /// Where each frame's picture is in the file.
    frames: Vec<&'static [u8]>,
    /// From light to the colour on the screen; the strength of shade and shine.
    curve: Vec<f32>,
    shade: [f32; 256],
    shine: [f32; 256],
    /// From one blade's colour to the next, for this theme.
    ramp: Option<([Color32; 5], Box<[[f32; 3]; 256]>)>,
    moves: bool,
    /// The frame it's at, counted on over the turns, and where it stops.
    at: f32,
    goal: Option<f32>,
    speed: f32,
    last: Instant,
    /// The frame and theme in `picture`, and its width in screen pixels.
    shown: (usize, usize, u32),
    picture: Option<Arc<RenderImage>>,
}

impl Loading {
    fn new(moves: bool) -> Loading {
        // A WebP file is a row of parts: a name, a length, the bytes. A frame's own picture comes after 16 bytes.
        let (mut frames, mut rest) = (Vec::with_capacity(LOADING_FRAMES), &LOADING[12..]);
        while let Some((head, after)) = rest.split_at_checked(8) {
            let n = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            if &head[..4] == b"ANMF" {
                frames.extend(after.get(16..n));
            }
            rest = after.get(n + n % 2..).unwrap_or(&[]);
        }
        const GRADE: [f32; 14] = [0.004, 0.182, 0.28, 0.375, 0.471, 0.562, 0.643, 0.73, 0.812, 0.887, 0.952, 1.0, 1.0, 1.0];
        let curve = (0..=4096)
            .map(|i| {
                let v = i as f32 / 4096.0;
                let x = if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } * 13.0;
                let k = (x as usize).min(12);
                255.0 * (GRADE[k] + (GRADE[k + 1] - GRADE[k]) * (x - k as f32))
            })
            .collect();
        let squares = |most: f32| -> [f32; 256] { std::array::from_fn(|i| (i as f32 / 255.0).powi(2) * most / 2.5 * 4096.0) };
        Loading { frames, curve, shade: squares(1.75), shine: squares(0.3), ramp: None, moves, at: 0.0, goal: None, speed: 1.0, last: Instant::now(), shown: (0, 0, 0), picture: None }
    }

    fn over(&self) -> bool {
        !self.moves || self.goal.is_some_and(|g| self.at >= g)
    }

    fn tick(&mut self, done: bool) {
        let passed = std::mem::replace(&mut self.last, Instant::now()).elapsed().as_secs_f32().min(0.1);
        if !self.moves {
            return;
        }
        if done && self.goal.is_none() {
            // The turn ends in 0.8 seconds at most.
            let all = LOADING_FRAMES as f32;
            let left = if self.at == 0.0 { 0.0 } else { all - self.at % all };
            self.goal = Some(((self.at + left) / all).round() * all);
            self.speed = (left / 60.0 / 0.8).max(1.0);
        }
        self.at += passed * 60.0 * self.speed;
        match self.goal {
            Some(goal) => self.at = self.at.min(goal),
            None => self.at %= LOADING_FRAMES as f32,
        }
    }

    /// From one blade's colour to the next, in light.
    fn ramp(theme: usize) -> [[f32; 3]; 256] {
        let light = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let blades = with_theme(theme, Theme::blades).map(|c| [light(c.r()), light(c.g()), light(c.b())]);
        std::array::from_fn(|i| {
            let x = (i as f32 / 62.5).min(4.0);
            let k = (x as usize).min(3);
            std::array::from_fn(|c| blades[k][c] + (blades[k + 1][c] - blades[k][c]) * (x - k as f32))
        })
    }

    /// Frame `n`, `frame` wide, in the middle of a box `side` wide. The picture is made in the size it has on
    /// the screen: the graphics card skips pixels when it shrinks one, which makes the edges jagged.
    fn show(&mut self, n: usize, side: f32, frame: f32, window: &mut Window) -> Div {
        let scale = window.scale_factor();
        let pixels = (frame * scale).round().max(1.0) as u32;
        let shown = (n, theme(), pixels);
        if self.shown != shown || self.picture.is_none() {
            self.shown = shown;
            let new = render_image(shrink(self.paint(n, shown.1), pixels));
            if let Some(old) = self.picture.replace(new) {
                let _ = window.drop_image(old);
            }
        }
        let frame = pixels as f32 / scale;
        let edge = px((side - frame) / 2.0);
        div().flex_none().relative().size(px(side)).children(self.picture.clone().map(|p| div().absolute().left(edge).top(edge).size(px(frame)).child(gpui::img(p).size_full())))
    }

    /// Frame `n` in the colours of a theme.
    fn paint(&mut self, n: usize, theme: usize) -> image::RgbaImage {
        let blades = with_theme(theme, Theme::blades);
        if self.ramp.as_ref().is_none_or(|(b, _)| *b != blades) {
            self.ramp = Some((blades, Box::new(Self::ramp(theme))));
        }
        let (ramp, shade, shine) = (&self.ramp.as_ref().expect("made above").1, &self.shade, &self.shine);
        let part = self.frames[n % self.frames.len()];
        let mut file = Vec::with_capacity(part.len() + 12);
        file.extend_from_slice(b"RIFF");
        file.extend_from_slice(&(part.len() as u32 + 4).to_le_bytes());
        file.extend_from_slice(b"WEBP");
        file.extend_from_slice(part);
        let from = image::load_from_memory_with_format(&file, image::ImageFormat::WebP).expect("a frame of loading.webp").into_rgb8();
        let side = from.width();
        let (top, low) = from.as_raw().split_at(from.as_raw().len() / 2);
        let mut to = image::RgbaImage::new(side, side);
        for ((to, top), low) in to.pixels_mut().zip(top.chunks_exact(3)).zip(low.chunks_exact(3)) {
            let solid = low[0] as f32;
            let all = solid + low[1] as f32 * (1.0 - solid / 255.0);
            if all == 0.0 {
                continue;
            }
            let c = ramp[top[0] as usize].map(|v| self.curve[((v * shade[top[1] as usize] + shine[top[2] as usize]) as usize).min(4096)]);
            let grey = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let [r, g, b] = c.map(|v| ((grey + (v - grey) * 1.25) * solid / all).round() as u8);
            to.0 = [r, g, b, all.round() as u8];
        }
        to
    }
}

/// A square picture made `side` wide, if it's wider: each new pixel is the mean of all it covers, and a
/// clear pixel's colour doesn't count.
fn shrink(img: image::RgbaImage, side: u32) -> image::RgbaImage {
    let from = img.width();
    if side >= from {
        return img;
    }
    let step = from as f32 / side as f32;
    // The pixels under each new one, and how much of each is.
    let under: Vec<Vec<(u32, f32)>> = (0..side)
        .map(|i| {
            let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
            (a as u32..(b.ceil() as u32).min(from)).map(|p| (p, (b.min(p as f32 + 1.0) - a.max(p as f32)).max(0.0) / step)).collect()
        })
        .collect();
    image::RgbaImage::from_fn(side, side, |x, y| {
        let mut sum = [0.0f32; 4];
        for &(v, high) in &under[y as usize] {
            for &(u, wide) in &under[x as usize] {
                let [r, g, b, a] = img.get_pixel(u, v).0.map(f32::from);
                let part = a * high * wide;
                sum = [sum[0] + r * part, sum[1] + g * part, sum[2] + b * part, sum[3] + part];
            }
        }
        let [r, g, b, a] = sum;
        let c = |v: f32| (v / a.max(f32::MIN_POSITIVE)).round() as u8;
        image::Rgba([c(r), c(g), c(b), a.round() as u8])
    })
}

/// How far apart two colours are to the eye, 1 to 21 (WCAG); text needs 4.5.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    // (The glass asks this very often.)
    static LIGHT: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| std::array::from_fn(|v| if v <= 10 { v as f32 / 3294.6 } else { ((v as f32 / 255.0 + 0.055) / 1.055).powf(2.4) }));
    let all = &*LIGHT;
    let light = |c: Color32| {
        let f = |v: u8| all[v as usize];
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b()) + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[derive(Clone, Copy, PartialEq, Default)]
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
    /// The page beside the menu (a shade lighter than the menu).
    pub panel: Color32,
    /// The thin dark line between the menu and the page, and around the gallery tiles.
    pub edge: Color32,
    /// The icons of the menus, from the first to the last; `icon_at` goes along them.
    pub icons: [Color32; 17],
    /// The one colour of the icons with the gradient off: the accent, at a contrast of 5.5 or more.
    pub solid: Color32,
    /// What's chosen: a selected button, selected text.
    pub select: Color32,
    /// Text boxes, buttons (and under the pointer), and menus and dialogs.
    pub field: Color32,
    pub button: Color32,
    pub button_hover: Color32,
    pub window: Color32,
    /// Text that says something is wrong, or right.
    pub red: Color32,
    pub green: Color32,
}

/// The colours of a theme in the dark or the light look.
pub fn palette(dark: bool, theme: usize) -> Palette {
    with_theme(theme, |t| t.look(dark))
}

impl Palette {
    /// Small text, the accent colour and the icons moved as far as it takes to a contrast of 4.5 on
    /// everything they are shown on; `select` as much of the accent colour as ordinary text allows.
    /// `fixed`: only the colours the theme doesn't give (red, green and what's chosen).
    fn readable(mut self, fixed: bool) -> Palette {
        // The surfaces stay as they are: a copy of them to measure against.
        let on = self;
        let clear = |c: Color32| on.clear(c, 4.55);
        if !fixed {
            self.weak = clear(self.weak);
            self.accent = clear(self.accent);
            self.icons = self.icons.map(clear);
        }
        // With the gradient off, the icons take the accent, a step clearer than the rest so they are easy to see.
        self.solid = self.clear(self.accent, 5.5);
        self.red = clear(self.red);
        self.green = clear(self.green);
        self.select = (0..=24).rev().map(|i| self.bg.lerp_to_gamma(self.accent, i as f32 / 40.0)).find(|c| contrast(*c, self.text) >= 4.55).unwrap_or(self.bg);
        self
    }

    /// `c` moved toward white (dark look) or black as far as it takes to a contrast of `least` on
    /// everything text is shown on.
    fn clear(&self, c: Color32, least: f32) -> Color32 {
        self.clear_over(c, least, &self.under_text())
    }

    /// The same, on other surfaces.
    pub fn clear_over(&self, c: Color32, least: f32, under: &[Color32]) -> Color32 {
        let end = if self.dark { Color32::WHITE } else { Color32::BLACK };
        (0..=50).map(|i| c.lerp_to_gamma(end, i as f32 / 50.0)).find(|c| under.iter().all(|u| contrast(*c, *u) >= least)).unwrap_or(end)
    }

    /// Wrong and right in orange and blue, which are told apart without red and green (Okabe and Ito).
    fn for_colour_blind(mut self) -> Palette {
        self.red = self.clear(Color32::from_rgb(0xD5, 0x5E, 0x00), 4.55);
        self.green = self.clear(Color32::from_rgb(0x56, 0xB4, 0xE9), 4.55);
        self
    }

    /// What text and icons are shown on.
    fn under_text(&self) -> [Color32; 8] {
        [self.bg, self.tile, self.tile_hover, self.hover, self.panel, self.field, self.window, self.button]
    }

    /// The lowest contrast of a colour on what text is shown on.
    pub fn worst_contrast(&self, c: Color32) -> f32 {
        self.under_text().iter().map(|u| contrast(c, *u)).fold(f32::MAX, f32::min)
    }

    /// What is hard to read in these colours, with its contrast: none when all of it is 4.5 or more.
    #[cfg(test)]
    fn hard_to_read(&self) -> Vec<(&'static str, f32)> {
        let under = self.under_text();
        let worst = |cs: &[Color32]| cs.iter().flat_map(|c| under.iter().map(|u| contrast(*c, *u))).fold(f32::MAX, f32::min);
        [("text", worst(&[self.text])), ("small text", worst(&[self.weak])), ("accent", worst(&[self.accent])), ("icons", worst(&self.icons)), ("text on accent buttons", contrast(self.on_accent(), self.accent))]
            .into_iter()
            .filter(|(_, c)| *c < 4.5)
            .collect()
    }

    /// The colour of this name in a theme file.
    pub fn colour(&self, key: &str) -> Color32 {
        match key {
            "bg" => self.bg,
            "text" => self.text,
            "weak" => self.weak,
            "tile" => self.tile,
            "tile_hover" => self.tile_hover,
            "sep" => self.sep,
            "hover" => self.hover,
            "accent" => self.accent,
            "panel" => self.panel,
            "edge" => self.edge,
            "field" => self.field,
            "button" => self.button,
            "button_hover" => self.button_hover,
            _ => self.window,
        }
    }

    /// An icon's colour at a place in a list, 0 at its top to 1 at its end: along the logo.
    pub fn icon_at(&self, at: f32) -> Color32 {
        if !gradients() {
            return self.solid;
        }
        self.icons[(at.clamp(0.0, 1.0) * 16.0).round() as usize]
    }

    /// A mark on the accent colour.
    pub fn on_accent(&self) -> Color32 {
        if self.dark { self.bg } else { Color32::WHITE }
    }

}

/// The background of something under the pointer that has a colour of its own: further from its text.
pub fn lit(back: Color32, text: Color32) -> Color32 {
    back.lerp_to_gamma(if contrast(text, Color32::BLACK) > contrast(text, Color32::WHITE) { Color32::BLACK } else { Color32::WHITE }, 0.15)
}

thread_local! {
    static PAL: Cell<Palette> = Cell::new(palette(true, theme()));
}

/// The logo's five blades in the theme's colours, red, green and blue from 0 to 1: where the light falls on
/// each, and away from it.
pub fn blades() -> [([f32; 3], [f32; 3]); 5] {
    let part = |c: Color32| [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    with_theme(theme(), |t| std::array::from_fn(|i| (part(t.logo_colours[i * 2]), part(t.logo_colours[i * 2 + 1]))))
}

/// The colours in use.
pub fn pal() -> Palette {
    PAL.with(|p| p.get())
}

pub fn set_theme(dark: bool) {
    PAL.with(|p| p.set(palette(dark, theme())));
}

/// Other colours for the window that is being drawn. The element, its last child, sets those of all
/// windows again once the window is painted.
pub fn lend(p: Palette, dark: bool) -> Div {
    PAL.with(|old| old.set(p));
    div().absolute().size_0().child(gpui::canvas(|_, _, _| (), move |_, _, _, _| set_theme(dark)))
}

/// Another colour theme, from now on: its id, and the custom theme's file.
pub fn set_colours(id: &str, custom: &str) {
    THEME.store(choose_theme(id, custom), std::sync::atomic::Ordering::Relaxed);
}

static GRADIENTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the icons go along the logo's colours (settings: gradients) or have one solid colour.
pub fn gradients() -> bool {
    GRADIENTS.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_gradients(on: bool) {
    GRADIENTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The text sizes: ordinary, and the small lines under it.
pub const BODY: f32 = 14.0;
pub const SMALL: f32 = 12.5;

pub use crate::sys::fonts::{icon_font, mono_font, text_font};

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

/// The widest and highest picture that a graphics card draws. A larger one stays blank.
pub const MOST_DRAWN: u32 = 16384;

/// A picture ready to draw, with smaller copies: shown smaller than it is, the closest copy is
/// used, so it stays clear (no grain or shimmer) instead of skipping pixels.
#[derive(Clone)]
pub struct Pic {
    pub size: [u32; 2],
    levels: Vec<Arc<RenderImage>>,
}

/// Pictures for GPUI. Their pixels are blue, green, red already.
pub fn frames_to_show(frames: Vec<image::Frame>) -> Arc<RenderImage> {
    Arc::new(RenderImage::from_frames(frames.into_iter().filter_map(|f| {
        let (delay, pixels) = (f.delay().into(), f.into_buffer());
        let (w, h) = pixels.dimensions();
        gpui::ImageFrame::from_bgra(w, h, pixels.into_raw(), delay).ok()
    })))
}

/// GPUI keeps pictures as blue, green, red.
pub fn render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2);
    }
    frames_to_show(vec![image::Frame::new(img)])
}

impl Pic {
    pub fn new(img: &image::RgbaImage) -> Pic {
        let mut levels = Vec::new();
        let mut last = None::<image::RgbaImage>;
        loop {
            let from = last.as_ref().unwrap_or(img);
            let (w, h) = from.dimensions();
            if w.max(h) <= MOST_DRAWN {
                levels.push(render_image(from.clone()));
                if w.max(h) <= 256 || w < 2 || h < 2 {
                    break;
                }
            }
            last = Some(image::imageops::resize(from, (w / 2).max(1), (h / 2).max(1), image::imageops::FilterType::Triangle));
        }
        Pic { size: [img.width(), img.height()], levels }
    }

    /// Without smaller copies: for one that changes often or is never shown smaller.
    pub fn exact(img: &image::RgbaImage) -> Pic {
        Pic::shown(render_image(img.clone()))
    }

    /// One that is made for the graphics card already.
    pub fn shown(picture: Arc<RenderImage>) -> Pic {
        let size = picture.size(0);
        Pic { size: [size.width.0 as u32, size.height.0 as u32], levels: vec![picture] }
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

/// How many screen pixels there are for a picture, as its window was last laid out. The threads that
/// make pictures look at it too.
#[derive(Clone, Default)]
pub struct Room(Arc<std::sync::atomic::AtomicU64>);

impl Room {
    pub fn of(w: f32, h: f32) -> Room {
        let room = Room::default();
        room.set(w, h);
        room
    }

    pub fn get(&self) -> (u32, u32) {
        let v = self.0.load(std::sync::atomic::Ordering::Relaxed);
        ((v >> 32) as u32, v as u32)
    }

    /// Whether it's another size now.
    pub fn set(&self, w: f32, h: f32) -> bool {
        let v = (w.round().max(0.0) as u64) << 32 | h.round().max(0.0) as u64;
        self.0.swap(v, std::sync::atomic::Ordering::Relaxed) != v
    }

    /// Measures the element it's laid over; `changed` when that has another size.
    pub fn measure(&self, changed: impl FnOnce(&mut Window, &mut App) + 'static) -> Div {
        let room = self.clone();
        let look = move |b: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let k = window.scale_factor();
            if room.set(f32::from(b.size.width) * k, f32::from(b.size.height) * k) {
                window.defer(cx, changed);
            }
        };
        div().absolute().inset_0().child(canvas(look, |_, _, _, _| {}).size_full())
    }

    /// A picture's size here when it's too large for it.
    pub fn smaller(&self, (w, h): (u32, u32)) -> Option<(u32, u32)> {
        let (rw, rh) = self.get();
        if rw == 0 || rh == 0 || (w <= rw && h <= rh) {
            return None;
        }
        let k = (rw as f64 / w as f64).min(rh as f64 / h as f64);
        let side = |v: u32, most: u32| ((v as f64 * k).round() as u32).clamp(1, most);
        Some((side(w, rw), side(h, rh)))
    }
}

/// A picture (or animation) with a copy at exactly the size it's shown at, when that's smaller. The
/// graphics card looks at four pixels for each one it draws, so a picture made much smaller by it is rough.
#[derive(Clone)]
pub struct Fitted {
    pub full: Arc<RenderImage>,
    small: Option<Arc<RenderImage>>,
}

impl Fitted {
    pub fn new(full: Arc<RenderImage>, room: &Room) -> Fitted {
        Fitted::by(&mut Default::default(), full, room)
    }

    pub fn by(tool: &mut crate::imgtools::Shrink, full: Arc<RenderImage>, room: &Room) -> Fitted {
        let mut small = |n: usize| {
            let from = pixels_of(&full, n);
            let to = room.smaller(from)?;
            Some(image::Frame::from_parts(tool.make(full.as_bytes(n)?, from, to)?, 0, 0, image::Delay::from_saturating_duration(full.frame_duration(n))))
        };
        // (All its pictures or none.)
        let small: Option<Vec<_>> = (0..full.frame_count()).map(&mut small).collect();
        Fitted { small: small.filter(|s| !s.is_empty()).map(frames_to_show), full }
    }

    /// Without a copy.
    pub fn plain(full: Arc<RenderImage>) -> Fitted {
        Fitted { full, small: None }
    }

    pub fn size(&self) -> (u32, u32) {
        pixels_of(&self.full, 0)
    }

    pub fn drawn(&self) -> &Arc<RenderImage> {
        self.small.as_ref().unwrap_or(&self.full)
    }

    /// Whether it was made for the room there is now.
    pub fn fits(&self, room: &Room) -> bool {
        self.small.as_ref().map(|s| pixels_of(s, 0)) == room.smaller(self.size())
    }
}

fn pixels_of(img: &RenderImage, frame: usize) -> (u32, u32) {
    let s = img.size(frame);
    (s.width.0 as u32, s.height.0 as u32)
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

    /// A line with round ends and corners.
    pub fn round_path(&mut self, pts: &[Pos2], closed: bool, w: f32, c: Color32) {
        let round = StrokeOptions { line_width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        self.built(PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(round)), pts, closed, c);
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
    if i == FREEHAND {
        return freehand(size, c);
    }
    let (g, own) = glyph(i);
    let d = div().flex_none().h(px(size)).line_height(px(size)).text_size(px(size)).text_color(c).whitespace_nowrap();
    if own { d.w(px(size)).font_family(icon_font()) } else { d }.child(g)
}

/// An icon in another colour while the pointer is on its group. (Text gets its colour when it's laid out,
/// before it's known where the pointer is. So there are two, and one is painted.)
pub fn icon_over(group: &'static str, i: &str, size: f32, c: Color32, over: Color32) -> Div {
    let there = icon(i, size, c).group_hover(group, |s| s.invisible());
    div().relative().flex_none().child(there).child(icon(i, size, over).absolute().inset_0().invisible().group_hover(group, |s| s.visible()))
}

/// An icon that's drawn here: a curve as drawn by hand. (The icon font has no such sign.)
pub const FREEHAND: &str = "\u{F8F0}";

fn freehand(size: f32, c: Color32) -> Div {
    let line = canvas(|_, _, _| {}, move |b, _, window, _| {
        let at = |x: f32, y: f32| point(b.origin.x + b.size.width * x, b.origin.y + b.size.height * y);
        // As thin as the signs of the Line and Arrow tools.
        let mut path = PathBuilder::stroke(px(size / 11.0));
        path.move_to(at(0.06, 0.72));
        path.cubic_bezier_to(at(0.50, 0.50), at(0.24, 0.02), at(0.40, 0.12));
        path.cubic_bezier_to(at(0.94, 0.28), at(0.60, 0.88), at(0.76, 0.98));
        if let Ok(path) = path.build() {
            window.paint_path(path, c);
        }
    });
    div().flex_none().size(px(size)).child(line.size_full())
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
            div().max_w(px(380.0)).px(px(9.0)).py(px(6.0)).rounded(px(ROUND_TIP)).bg(p.window).border_1().border_color(p.button_hover).font_family(text_font()).text_size(px(SMALL)).text_color(p.text).line_height(relative(1.3)).child(self.0.clone()),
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

// ------------------------------------------------------------- release notes

/// A piece of a line of notes, and how it looks.
#[derive(Debug, PartialEq)]
struct Bit {
    at: Range<usize>,
    bold: bool,
    code: bool,
    url: Option<String>,
}

/// A line without its marks (**bold**, `code`, [link](address), a bare address), and what they said.
fn inline(mut s: &str, bold: bool, url: Option<&str>, all: &mut String, bits: &mut Vec<Bit>) {
    let put = |s: &str, code: bool, url: Option<&str>, all: &mut String, bits: &mut Vec<Bit>| {
        let from = all.len();
        all.push_str(s);
        if !s.is_empty() && (bold || code || url.is_some()) {
            bits.push(Bit { at: from..all.len(), bold, code, url: url.map(Into::into) });
        }
    };
    while let Some((i, mark)) = ["**", "`", "[", "https://", "http://"].into_iter().filter_map(|m| Some((s.find(m)?, m))).min() {
        put(&s[..i], false, url, all, bits);
        let rest = &s[i + mark.len()..];
        let after = match mark {
            "**" => rest.split_once("**").filter(|(t, _)| !t.is_empty()).map(|(t, after)| {
                inline(t, true, url, all, bits);
                after
            }),
            "`" => rest.split_once('`').filter(|(t, _)| !t.is_empty()).map(|(t, after)| {
                put(t, true, url, all, bits);
                after
            }),
            "[" => rest.split_once("](").filter(|(t, _)| !t.is_empty() && !t.contains(['[', ']'])).and_then(|(t, u)| {
                let (u, after) = u.split_once(')').filter(|(u, _)| u.starts_with("http"))?;
                inline(t, bold, Some(u), all, bits);
                Some(after)
            }),
            _ if url.is_some() => None,
            _ => {
                let end = rest.find(|c: char| c.is_whitespace() || "<>\"`*".contains(c)).unwrap_or(rest.len());
                let end = rest[..end].trim_end_matches(['.', ',', ';', ':', ')']).len();
                let (u, after) = s[i..].split_at(mark.len() + end);
                (end > 0).then(|| {
                    put(u, false, Some(u), all, bits);
                    after
                })
            }
        };
        s = after.unwrap_or_else(|| {
            // Nothing closes it: it stands for itself.
            put(mark, false, url, all, bits);
            rest
        });
    }
    put(s, false, url, all, bits);
}

/// Release notes, written in Markdown, as Sharecrab shows text: headings, lists, bold, code and links.
pub fn notes(md: &str) -> Div {
    let p = pal();
    let line = |k: usize, s: &str| {
        let (mut all, mut bits) = (String::new(), Vec::new());
        inline(s, false, None, &mut all, &mut bits);
        let looks: Vec<_> = bits
            .iter()
            .map(|b| {
                let look = gpui::HighlightStyle {
                    color: b.url.is_some().then(|| p.accent.into()),
                    font_weight: b.bold.then_some(FontWeight::BOLD),
                    background_color: b.code.then(|| p.button.into()),
                    ..Default::default()
                };
                (b.at.clone(), look)
            })
            .collect();
        let links: (Vec<_>, Vec<_>) = bits.into_iter().filter_map(|b| Some((b.at, b.url?))).unzip();
        let shown = gpui::StyledText::new(all).with_highlights(looks);
        div().min_w_0().child(gpui::InteractiveText::new(("note", k), shown).on_click(links.0, move |i, _, _| crate::tasks::open_url(&links.1[i])))
    };
    let shown = |k: usize, l: &str| {
        let s = l.trim();
        let deep = l.len() - l.trim_start().len();
        let title = s.trim_start_matches('#');
        if title.len() < s.len() && title.starts_with(' ') {
            return line(k, title.trim()).font_weight(FontWeight::BOLD).text_size(px(if s.starts_with("###") { BODY } else { 16.0 })).when(k > 0, |d| d.mt(px(8.0)));
        }
        if s.len() > 2 && s.chars().all(|c| c == '-') {
            return rule();
        }
        let item = ["- ", "* ", "+ "].iter().find_map(|m| s.strip_prefix(m)).map(|t| ("\u{2022}", t));
        let item = item.or_else(|| s.split_once(". ").filter(|(n, _)| n.len() < 4 && n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty()).map(|(n, t)| (&s[..n.len() + 1], t)));
        match item {
            Some((dot, t)) => div().flex().items_start().gap(px(7.0)).pl(px(4.0 + 6.0 * deep.min(8) as f32)).child(weak(dot.to_string()).flex_none()).child(line(k, t.trim()).flex_1()),
            None => line(k, s),
        }
    };
    // The lines between two ``` are code, shown as they are.
    let mut code = false;
    let mut all = div().flex().flex_col().gap(px(5.0));
    for (k, l) in md.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        if l.trim().starts_with("```") {
            code = !code;
        } else {
            all = all.child(if code { div().px(px(6.0)).bg(p.button).child(l.to_string()) } else { shown(k, l) });
        }
    }
    all
}

// ------------------------------------------------------------- buttons, ticks, switches

#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    icon: Option<String>,
    label: SharedString,
    small: bool,
    strong: bool,
    on: bool,
    off: bool,
    flat: bool,
    tip: SharedString,
    size: Option<(f32, f32)>,
    sign: Option<AnyElement>,
    click: Option<Act>,
}

/// A button; a label like "➕ Add" gets its icon in front. Its id is its label unless given.
pub fn btn(s: impl Into<SharedString>) -> Btn {
    let s: SharedString = s.into();
    let (icon, label) = lead(&s);
    Btn { id: s.into(), icon, label: label.into(), small: false, strong: false, on: false, off: false, flat: false, tip: "".into(), size: None, sign: None, click: None }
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
    /// The size of a button that answers or does the work: the main one is wider. Call it after `main`.
    pub fn large(self) -> Self {
        let w = if self.strong { 140.0 } else { 110.0 };
        self.size(w, 32.0)
    }
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.size = Some((w, h));
        self
    }
    /// Only this sign, drawn here, and nothing written. All of these buttons have one size. Call it after `enabled`.
    pub fn sign(mut self, draw: impl Fn(&mut Brush, Rect, Color32) + 'static) -> Self {
        let c = if self.off { pal().text.gamma_multiply(0.4) } else { pal().text };
        let sign = canvas(|_, _, _| {}, move |b, _, window, cx| draw(&mut Brush { window, cx }, b.into(), c));
        self.sign = Some(sign.flex_none().size(px(BODY)).into_any_element());
        (self.icon, self.label) = (None, "".into());
        self.size(crate::style::SIGN_BUTTON.0, crate::style::SIGN_BUTTON.1)
    }
    pub fn click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Btn {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = pal();
        let (back, c) = match (self.on, self.strong) {
            (true, _) => (p.select, p.text),
            (_, true) => (p.accent, p.on_accent()),
            _ => (if self.flat { Color32::TRANSPARENT } else { p.button }, p.text),
        };
        let over = if self.on || self.strong { lit(back, c) } else { p.button_hover };
        let (back, c) = if self.off { (if self.strong { p.button } else { back }, p.text.gamma_multiply(0.4)) } else { (back, c) };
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
            .rounded(px(ROUND_SMALL))
            .bg(back)
            .text_color(c)
            .whitespace_nowrap()
            .children(self.icon.map(|i| icon(&i, BODY, c)))
            .children(self.sign);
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
    let mut d = row().id(id).gap(px(6.0)).min_h(px(ROW_H)).flex_none().max_w_full().cursor_pointer().child(
        div().flex().flex_none().items_center().justify_center().size(px(16.0)).rounded(px(ROUND_BAR)).border_1().border_color(if on { p.accent } else { p.weak }).bg(if on { p.accent } else { p.field }).children(on.then(|| icon("✔", 11.0, p.on_accent()))),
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
/// The height of a switch's track and the width of its knob. Both are round at their ends.
const SWITCH_H: f32 = 20.0;
const SWITCH_KNOB: f32 = 12.0;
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
            s.1.map(|at| (at.elapsed().as_secs_f32() / SWITCH_GLIDE).min(1.0)).unwrap_or(1.0)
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
                div().relative().w(px(40.0)).h(px(SWITCH_H)).rounded(px(SWITCH_H / 2.0)).border_1().border_color(if on { p.accent } else { p.weak }).bg(if on { p.accent } else { Color32::TRANSPARENT }).child(
                    div().absolute().top(px(3.0)).left(px(3.0 + 20.0 * x)).size(px(SWITCH_KNOB)).rounded(px(SWITCH_KNOB / 2.0)).bg(if on { p.bg } else { p.weak }),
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
    static FRONT: RefCell<Vec<Front>> = const { RefCell::new(Vec::new()) };
    /// The text box that's typed in.
    static TEXT: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
    /// What the keyboard just came to, until what scrolls around it has made it visible.
    static SHOW: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

struct Front {
    window: gpui::WindowId,
    focus: FocusHandle,
    menu: bool,
    /// What the cross of a box does.
    close: Option<Act>,
    /// A text was typed in it, and is still there.
    typed: bool,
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
    FRONT.with(|f| f.borrow_mut().retain(|x| x.window != id));
}

pub fn mouse_used() {
    KEYS.with(|k| k.set(false));
}

/// This is in front now. Opened with the keyboard, it has it.
fn in_front(id: String, menu: bool, close: Option<Act>, window: &mut Window, cx: &mut App) -> FocusHandle {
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
    FRONT.with(|f| f.borrow_mut().push(Front { window: w, focus: h.clone(), menu, close, typed: false }));
    h
}

/// The cross of the box that lies in front in this window, unless a text typed in it would be lost.
fn cross(window: &Window) -> Option<Act> {
    let id = window.window_handle().window_id();
    FRONT.with(|f| f.borrow().iter().rfind(|x| x.window == id).filter(|x| !x.typed).and_then(|x| x.close.clone()))
}

/// Esc does what the cross of the box in front does (`dialog`). True: there is one.
pub fn close_box(window: &mut Window, cx: &mut App) -> bool {
    let cross = cross(window);
    // (Once the app is done with the key.)
    cross.map(|close| window.defer(cx, move |w, cx| close(w, cx))).is_some()
}

/// Enter or Space while a control has the keyboard: it's that control's.
pub fn for_control(e: &KeyDownEvent, window: &Window, cx: &App) -> bool {
    by_keys()
        && matches!(e.keystroke.key.as_str(), "enter" | "space")
        && window.focused(cx).is_some_and(|h| FRONT.with(|f| f.borrow().iter().any(|x| x.focus != h && x.focus.contains(&h, window))))
}

/// An open menu lies in front in this window. (`close_popup` shuts the one menu of any window.)
pub fn menu_open(window: &Window) -> bool {
    let id = window.window_handle().window_id();
    FRONT.with(|f| f.borrow().iter().any(|x| x.window == id && x.menu))
}

/// Tab and Shift+Tab go from one control to the next, arrows too in an open menu. True: it was one.
pub fn walk(e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
    let k = &e.keystroke;
    let id = window.window_handle().window_id();
    let front = FRONT.with(|f| f.borrow().iter().rfind(|x| x.window == id).map(|x| (x.focus.clone(), x.menu)));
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
    nudge: f64,
    step: f64,
    log: bool,
    fmt: Rc<dyn Fn(f64) -> String>,
    set: Set<f64>,
    off: bool,
    /// Values that are marked on the slider.
    marks: Rc<[f64]>,
}

/// A number and its range; `.boxed()` shows it as a box to type in, `.slider(width)` as a
/// slider with the box beside it.
pub fn num(id: impl Into<SharedString>, v: f64, range: std::ops::RangeInclusive<f64>, set: impl Fn(f64, &mut Window, &mut App) + 'static) -> Num {
    Num { id: id.into(), v, lo: *range.start(), hi: *range.end(), nudge: 1.0, step: 1.0, log: false, fmt: Rc::new(|v| format!("{v:.0}")), set: Rc::new(set), off: false, marks: Rc::new([]) }
}

impl Num {
    /// How much an arrow key changes it (never less than a step).
    pub fn nudge(mut self, s: f64) -> Self {
        self.nudge = s;
        self
    }
    /// The smallest change (0.1: one decimal shown).
    pub fn step(mut self, s: f64) -> Self {
        self.step = s;
        self.nudge = self.nudge.min(s);
        if s < 1.0 {
            self.fmt = Rc::new(|v| format!("{v:.1}"));
        }
        self
    }
    /// The arrows go in whole steps, but tenths can be typed (and show only when there are any).
    pub fn tenths(self) -> Self {
        self.step(0.1).nudge(1.0).fmt(|v| format!("{}", (v * 10.0).round() / 10.0))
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
    /// Values that are marked on the slider; it goes anywhere between them too.
    pub fn marks(mut self, at: impl IntoIterator<Item = f64>) -> Self {
        self.marks = at.into_iter().collect();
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
    pub fn boxed(self) -> NumBox {
        NumBox(self)
    }
    /// What has the keyboard for it: the arrows change it by this much.
    fn arrows(&self, id: &str, by: f64) -> Stateful<Div> {
        let n = self.clone();
        let d = div().id(SharedString::from(format!("{}-{id}", n.id))).relative().rounded(px(ROUND_SMALL));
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
        let marks: Vec<f32> = n.marks.iter().map(|m| n.share(*m) as f32).collect();
        let keys = n.arrows("slide-keys", n.step.max((n.hi - n.lo) / 100.0));
        div().flex_none().w(px(width)).h(px(20.0)).child(keys.size_full().child(
            pad(
                SharedString::from(format!("{id}-slide")),
                move |b, r, over| {
                    let p = pal();
                    // Half the thickness of the track and of a mark: both are round at their ends.
                    const TRACK_HALF: f32 = 2.5;
                    const MARK_HALF: f32 = 1.0;
                    let y = r.center().y;
                    let (l, rr) = (r.left() + 7.0, r.right() - 7.0);
                    let x = l + (rr - l) * t;
                    b.fill(Rect::from_min_max(pos2(l - 4.0, y - TRACK_HALF), pos2(rr + 4.0, y + TRACK_HALF)), TRACK_HALF, p.button);
                    b.fill(Rect::from_min_max(pos2(l - 4.0, y - TRACK_HALF), pos2(x, y + TRACK_HALF)), TRACK_HALF, p.select);
                    for m in &marks {
                        let at = l + (rr - l) * m;
                        b.fill(Rect::from_min_max(pos2(at - MARK_HALF, y - 6.0), pos2(at + MARK_HALF, y + 6.0)), MARK_HALF, p.weak);
                    }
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
        row().flex_none().child(self.clone().bare(width)).child(self.boxed())
    }
}

#[derive(Default)]
struct NumState {
    typing: bool,
}

#[derive(IntoElement)]
pub struct NumBox(Num);
impl RenderOnce for NumBox {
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
        let mut d = n.arrows("keys", n.nudge.max(n.step));
        if !n.off {
            let open = move |cx: &mut App| {
                st.update(cx, |s, cx| {
                    s.typing = true;
                    cx.notify();
                });
            };
            let press = open.clone();
            // On the press, not the release: leaving another open box can move this one in between.
            d = d.cursor(CursorStyle::IBeam).on_mouse_down(MouseButton::Left, move |_, _, cx| press(cx)).on_click(move |e, _, cx| {
                if matches!(e, ClickEvent::Keyboard(_)) {
                    open(cx);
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
            .rounded(px(ROUND_SMALL))
            .border_1()
            .border_color(p.button)
            .bg(p.field)
            .text_color(c)
            .whitespace_nowrap()
            .child(SharedString::from(shown))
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
    sides: (f32, f32),
    size: f32,
    bare: bool,
    tip: SharedString,
    change: Set<String>,
    done: Option<Set<String>>,
}

pub fn field(id: impl Into<SharedString>, value: impl Into<String>, change: impl Fn(String, &mut Window, &mut App) + 'static) -> Field {
    Field { id: id.into(), value: value.into(), hint: "".into(), width: None, rows: None, password: false, fixed: false, start: false, focus: None, color: None, sides: (6.0, 6.0), size: BODY, bare: false, tip: "".into(), change: Rc::new(change), done: None }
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

/// The search box: the magnifier's size, the cross's, and the space on both sides of each.
const SEARCH_ICON: f32 = 16.0;
const SEARCH_CROSS: f32 = 11.0;
const SEARCH_GAP: f32 = 8.0;

/// A text box to search with: a magnifier in it at the left, and at the right a cross that empties it.
pub fn search_field(id: &'static str, value: &str, hint: &str, width: Option<f32>, change: impl Fn(String, &mut Window, &mut App) + 'static) -> Div {
    let p = pal();
    let change: Set<String> = Rc::new(change);
    let empty = change.clone();
    let mut box_ = field(id, value, move |t, w, cx| change(t, w, cx)).hint(hint);
    box_.width = width;
    box_.sides = (SEARCH_ICON + 2.0 * SEARCH_GAP, SEARCH_CROSS + 2.0 * SEARCH_GAP);
    let at = || div().absolute().top_0().bottom_0().flex().items_center();
    let cross = div()
        .id(SharedString::from(format!("{id}-empty")))
        .p(px(3.0))
        .rounded(px(ROUND_SMALL))
        .cursor_pointer()
        .hover(move |d| d.bg(p.button_hover))
        .tip("Clear")
        .child(icon("\u{E711}", SEARCH_CROSS, p.weak))
        .on_click(move |_, w, cx| empty(String::new(), w, cx));
    div()
        .relative()
        .map(|d| if width.is_some() { d.flex_none() } else { d.w_full() })
        .child(box_)
        .child(at().left(px(SEARCH_GAP)).child(icon("\u{E721}", SEARCH_ICON, p.text)))
        .children((!value.is_empty()).then(|| at().right(px(SEARCH_GAP - 3.0)).child(cross)))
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
            if !s.undo.is_empty() && !s.text.is_empty() {
                let id = window.window_handle().window_id();
                FRONT.with(|f| f.borrow_mut().iter_mut().rfind(|x| x.window == id).into_iter().for_each(|x| x.typed = true));
            }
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
            d = d.pl(px(self.sides.0)).pr(px(self.sides.1)).py(px(4.0)).rounded(px(ROUND_SMALL)).border_1().border_color(if focused { p.accent } else { p.button }).bg(p.field);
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

/// Selected text to the clipboard. False: it isn't there, so it must not be cut.
pub fn copy_words(text: &str, cx: &mut App) -> bool {
    crate::tasks::copy_text(text) || crate::sys::clipboard::text_of_window(text, cx)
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
            "enter" => window.blur(cx),
            // (In a box that it closes too, once is enough.)
            "escape" => {
                window.blur(cx);
                return cross(window).is_none();
            }
            "a" if ctrl => {
                self.sel = 0..self.text.len();
                self.reversed = false;
                cx.notify();
            }
            "c" | "x" if ctrl => {
                if !self.sel.is_empty() && !self.password {
                    let copied = copy_words(&self.text[self.sel.clone()], cx);
                    if copied && k.key == "x" {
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
                let run = TextRun { len: self.hint.len(), font: look.font(), color: p.weak.into(), background_color: None, underline: None, strikethrough: None };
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
    high: Option<f32>,
    width: Option<f32>,
    full: bool,
    open: bool,
    closed: Option<Act>,
}

pub fn popup(id: impl Into<ElementId>, trigger: impl IntoElement, inside: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static) -> Popup {
    Popup { id: id.into(), trigger: trigger.into_any_element(), inside: Box::new(inside), place: Place::Under, high: None, width: None, full: false, open: false, closed: None }
}

impl Popup {
    /// About this high: it opens above its trigger when only there is room for that.
    pub fn high(mut self, h: f32) -> Self {
        self.high = Some(h);
        self
    }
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
        let above = {
            let (b, high) = (bounds.get(), self.high.map_or(px(0.0), px));
            let below = window.viewport_size().height - b.bottom() - px(10.0);
            place == Place::Under && high > below && b.top() > below
        };
        let spot = move |b: Bounds<Pixels>| match place {
            Place::Beside => b.top_right() + point(px(2.0), px(0.0)),
            _ if above => b.origin - point(px(0.0), px(2.0)),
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
            let front = in_front(front, true, None, window, cx);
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
                .rounded(px(ROUND))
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
            let corner = if above { gpui::Anchor::BottomLeft } else { gpui::Anchor::TopLeft };
            d = d.child(deferred(anchored().position(at).anchor(corner).snap_to_window_with_margin(px(8.0)).child(panel)).with_priority(2));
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
    /// Left out.
    Nothing,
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
            c = shows(c, &h).max_h((window.viewport_size().height - px(40.0)).max(px(4.0 * MENU_LINE))).overflow_y_scroll().track_scroll(&h);
        }
        let last = (self.0.len().max(2) - 1) as f32;
        let line = |k: usize, label: &str, on: Option<bool>, off: bool, more: bool| {
            let (i, t) = lead(label);
            let col = if off { p.text.gamma_multiply(0.4) } else { p.text };
            let mut r = row().id(k).relative().flex_none().h(px(MENU_LINE)).px(px(8.0)).rounded(px(ROUND_SMALL)).text_color(col).whitespace_nowrap();
            if ticks {
                r = r.child(div().flex_none().w(px(14.0)).children((on == Some(true)).then(|| icon("✔", 12.0, p.accent))));
            }
            if icons {
                r = r.child(div().flex_none().w(px(18.0)).children(i.map(|i| icon(&i, 15.0, if off { col } else { p.icon_at(k as f32 / last) }))));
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
                Mi::Nothing => c,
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
                            .rounded(px(ROUND))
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
    /// A second line under each item, in the same order; none when empty.
    notes: Vec<SharedString>,
    at: Option<usize>,
    width: f32,
    set: Set<usize>,
    /// What opens it, in place of the box.
    face: Option<AnyElement>,
}
pub fn dropdown(id: impl Into<SharedString>, items: impl IntoIterator<Item = impl Into<SharedString>>, at: Option<usize>, set: impl Fn(usize, &mut Window, &mut App) + 'static) -> Drop {
    let items: Vec<SharedString> = items.into_iter().map(|i| i.into()).collect();
    let shown = at.and_then(|i| items.get(i)).cloned().unwrap_or_default();
    Drop { id: id.into(), shown, items, notes: Vec::new(), at, width: 130.0, set: Rc::new(set), face: None }
}
impl Drop {
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    /// A second line under each choice.
    pub fn notes(mut self, notes: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.notes = notes.into_iter().map(|n| n.into()).collect();
        self
    }
    /// A button of the caller's opens the list.
    pub fn face(mut self, face: impl IntoElement) -> Self {
        self.face = Some(face.into_any_element());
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
            .rounded(px(ROUND_SMALL))
            .bg(p.button)
            .hover(move |s| s.bg(p.button_hover))
            .cursor_pointer()
            .child(div().flex_1().min_w_0().max_w(px(self.width.max(320.0) - 36.0)).truncate().child(self.shown))
            .child(icon("\u{E70D}", 10.0, p.weak));
        let (items, notes, at, set) = (self.items, self.notes, self.at, self.set);
        // How high the list will be: without room for it below, it opens upwards.
        let high = (items.len() as f32 * 26.0 + notes.len() as f32 * 16.0 + 14.0).min(420.0);
        let face = self.face.unwrap_or_else(|| face.into_any_element());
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
                    let note = notes.get(i).map(|n| div().text_size(px(SMALL)).line_height(px(16.0)).text_color(if at == Some(i) { p.text } else { p.weak }).child(n.clone()));
                    let d = reach(div().id(i).relative()).flex_none().px(px(8.0)).py(px(3.0)).rounded(px(ROUND_SMALL)).whitespace_nowrap().cursor_pointer().child(s).children(note);
                    let d = if at == Some(i) { d.bg(p.select) } else { d.hover(move |s| s.bg(p.button)) };
                    d.on_click(move |_, w, cx| {
                        close_popup(cx);
                        set(i, w, cx);
                    })
                }))
                .into_any_element()
        })
        .high(high)
    }
}

// ------------------------------------------------------------- scrolling

/// The room that a list keeps for its scroll bar.
pub const SCROLL_BAR_ROOM: f32 = 12.0;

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
        let mut inner = shows(div().id(self.id.clone()), &h).min_h_0().w_full().pr(px(SCROLL_BAR_ROOM)).overflow_y_scroll().track_scroll(&h).child(self.child);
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
    Over { id, width, away: Rc::new(away), close: None, inside: inside.into_any_element() }
}
#[derive(IntoElement)]
pub struct Over {
    id: &'static str,
    width: f32,
    away: Act,
    close: Option<Act>,
    inside: AnyElement,
}
impl RenderOnce for Over {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let (away, front) = (self.away, in_front(format!("{}-front", self.id), false, self.close, window, cx));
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
                    .rounded(px(ROUND_LARGE))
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

/// The same with a title and a cross, which Esc presses too (`close_box`): a press beside it does nothing.
pub fn dialog(id: &'static str, title: impl Into<SharedString>, width: f32, close: impl Fn(&mut Window, &mut App) + 'static, inside: impl IntoElement) -> Over {
    let close: Act = Rc::new(close);
    let cross = close.clone();
    let mut box_ = over(
        id,
        width,
        |_, _| {},
        col()
            .gap(px(8.0))
            .child(row().justify_between().child(strong(title).text_size(px(16.0))).child(btn("✖").id("close").small().choice(false).click(move |w, cx| cross(w, cx))))
            .child(inside),
    );
    box_.close = Some(close);
    box_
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
        // (By its place: the words can change while the keyboard is on it.)
        let b = btn(*s).id(("ask", k)).click(move |w, cx| on(k, w, cx));
        if *main { b.main().large() } else { b.large() }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Shown smaller, a picture is made at just that size; one that fits is shown as it is.
    #[test]
    fn pictures_fit_their_room() {
        let full = || frames_to_show(vec![image::Frame::new(image::RgbaImage::new(1920, 1080)); 2]);
        let small = Fitted::new(full(), &Room::of(960.0, 700.0));
        assert_eq!((pixels_of(small.drawn(), 1), small.drawn().frame_count(), small.size()), ((960, 540), 2, (1920, 1080)));
        assert!(small.fits(&Room::of(960.0, 540.0)) && !small.fits(&Room::of(959.0, 700.0)) && !small.fits(&Room::of(2000.0, 1100.0)));
        for room in [Room::of(1920.0, 1080.0), Room::of(3000.0, 3000.0), Room::default()] {
            let same = Fitted::new(full(), &room);
            assert!(Arc::ptr_eq(same.drawn(), &same.full) && same.fits(&room));
        }
        assert_eq!(Room::of(50.0, 50.0).smaller((9000, 3)), Some((50, 1)));
    }

    /// Every theme can be read in both looks: text, small text, links, icons, buttons, what's chosen.
    #[test]
    fn every_theme_can_be_read() {
        assert_eq!(themes().len(), 21);
        assert_eq!(themes()[find_theme("")].id, "peacock");
        assert_eq!(find_theme("no such theme"), find_theme("peacock"));
        for (i, t) in themes().iter().enumerate() {
            for dark in [true, false] {
                let p = palette(dark, i);
                let ok = |what: &str, over: Color32, under: Color32| {
                    let c = contrast(over, under);
                    assert!(c >= 4.5, "{} {} {what}: {c:.2}", t.name, if dark { "dark" } else { "light" });
                };
                for under in [p.bg, p.tile, p.tile_hover, p.hover, p.panel, p.field, p.window, p.button] {
                    ok("text", p.text, under);
                    ok("small text", p.weak, under);
                    ok("accent", p.accent, under);
                    ok("red", p.red, under);
                    ok("green", p.green, under);
                    p.icons.into_iter().for_each(|c| ok("icon", c, under));
                    // With the gradient off: the one solid colour.
                    ok("solid icon", p.solid, under);
                }
                for (text, under) in [(p.text, p.button), (p.text, p.button_hover), (p.text, p.select), (p.text, lit(p.select, p.text)), (p.on_accent(), p.accent), (p.on_accent(), lit(p.accent, p.on_accent()))] {
                    ok("button", text, under);
                }
            }
            // The logo is drawn, round and clear in its corners.
            let logo = logo_rgba(i, 64);
            assert!(logo.get_pixel(0, 0)[3] == 0 && logo.get_pixel(8, 36)[3] == 255, "{}", t.name);
        }
    }

    /// The colour-blind colours of every theme: readable as the others, and each blade a clear step from the
    /// next one also as people without red (protanopia) or green (deuteranopia) see it.
    #[test]
    fn colour_blind_themes_are_told_apart() {
        // From sRGB to OKLab lightness and colour, after the colour sight of Machado and others (2009).
        let seen = |c: Color32, m: [[f32; 3]; 3]| {
            let lin = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let rgb = [lin(c.r()), lin(c.g()), lin(c.b())];
            let [r, g, b] = m.map(|row| (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0));
            let l = (0.41222147 * r + 0.53633254 * g + 0.05144599 * b).cbrt();
            let m = (0.21190350 * r + 0.68069955 * g + 0.10739696 * b).cbrt();
            let s = (0.08830246 * r + 0.28171884 * g + 0.62997870 * b).cbrt();
            [0.21045426 * l + 0.79361778 * m - 0.00407205 * s, 1.97799850 * l - 2.42859221 * m + 0.45059371 * s, 0.02590404 * l + 0.78277177 * m - 0.80867577 * s]
        };
        let sights = [
            ("normal", [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
            ("deuteranopia", [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]]),
            ("protanopia", [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]]),
        ];
        assert_eq!(colour_blind_themes().len(), themes().len());
        for (i, t) in colour_blind_themes().iter().enumerate() {
            let n = i | COLOUR_BLIND;
            assert!(!is_custom(n) && palette(true, n).hard_to_read().is_empty() && palette(false, n).hard_to_read().is_empty(), "{}", t.name);
            // Wrong and right in orange and blue, readable in every look.
            for p in [palette(true, n), palette(false, n), palette(true, i), palette(false, i)].map(Palette::for_colour_blind) {
                assert!(p.worst_contrast(p.red) >= 4.5 && p.worst_contrast(p.green) >= 4.5, "{}", t.name);
            }
            for (name, m) in sights {
                let lab = t.blades().map(|c| seen(c, m));
                let step = lab.windows(2).map(|w| (0..3).map(|k| (w[0][k] - w[1][k]).powi(2)).sum::<f32>().sqrt()).fold(f32::MAX, f32::min);
                assert!(step >= 0.07, "{} {name}: {step:.3}", t.name);
            }
        }
    }

    /// A theme file: made from a theme with its colours as shown, read back the same, and refused with a
    /// reason when a colour is missing or wrong. The custom theme's number changes only with its logo.
    #[test]
    fn theme_files() {
        let file = themes()[3].to_file("Mine");
        let back = Theme::parse(&file, true).unwrap();
        // The same, but for the icon colours between the five.
        let same = |a: [Palette; 2], b: [Palette; 2]| a.iter().zip(&b).all(|(a, b)| Palette { icons: b.icons, solid: b.solid, ..*a } == *b && a.icons.iter().step_by(4).eq(b.icons.iter().step_by(4)) && a.solid == b.solid);
        assert_eq!((back.name.as_str(), back.id.as_str()), ("Mine", super::CUSTOM));
        assert!(same(back.looks, themes()[3].looks) && back.logo_colours == themes()[3].logo_colours);
        assert!(back.looks[1].hard_to_read().is_empty() && back.looks[0].hard_to_read().is_empty());
        let mut bad = file.clone();
        bad["dark"]["text"] = "#12345".into();
        assert!(Theme::parse(&bad, true).err().unwrap().contains("dark colour \"text\""));
        assert_eq!(file["logo"], themes()[3].id.as_str());
        let mut bad = file.clone();
        bad["logo"] = "nothing".into();
        assert!(Theme::parse(&bad, true).err().unwrap().contains("No theme has the logo"));
        let mut long = file.clone();
        long["name"] = "\u{7}x".repeat(60).into();
        assert_eq!(Theme::parse(&long, true).unwrap().name, "x".repeat(40));
        // Its own colours stay as they are, even when hard to read.
        let mut grey = file.clone();
        grey["dark"]["weak"] = "#444444".into();
        let grey_theme = Theme::parse(&grey, true).unwrap();
        assert_eq!(grey_theme.looks[1].weak, Color32::from_rgb(0x44, 0x44, 0x44));
        assert_eq!(grey_theme.looks[1].hard_to_read()[0].0, "small text");
        let n = super::choose_theme(super::CUSTOM, &file.to_string());
        assert!(is_custom(n) && same([palette(false, n), palette(true, n)], themes()[3].looks));
        assert_eq!(super::choose_theme(super::CUSTOM, &grey.to_string()), n);
        let mut other = file.clone();
        other["logo"] = "gold".into();
        assert_eq!(super::choose_theme(super::CUSTOM, &other.to_string()), n + 1);
        // An own logo: a picture or a drawing made square; a drawing loads no other file.
        let mut wide = image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 30, 30, 255]));
        wide.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut mine = file.clone();
        mine.as_object_mut().unwrap().remove("logo");
        mine["logo_picture"] = super::own_logo(&png, false).unwrap().into();
        let own = Theme::parse(&mine, true).unwrap();
        assert!(matches!(own.logo_from(), LogoFrom::Picture(_)) && Theme::parse(&own.to_file("x"), true).is_ok());
        let n = super::choose_theme(super::CUSTOM, &mine.to_string());
        let small = logo_rgba(n, 32);
        assert!(small.get_pixel(16, 16)[0] > 150 && small.get_pixel(16, 2)[3] == 0);
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10"><image xlink:href="C:/Windows/Web/Wallpaper/Windows/img0.jpg" width="10" height="10"/></svg>"#;
        assert_eq!(super::own_logo(drawing, true).err().unwrap(), "The picture is empty.");
        let drawing = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5" fill="teal"/></svg>"#;
        assert!(super::own_logo(drawing, true).is_ok() && super::own_logo(b"not a drawing", true).is_err());
        // A small file that says it holds a very large picture, and a packed drawing, are refused.
        let huge = |w: u32, h: u32| {
            let chunk = |kind: &[u8], data: &[u8]| {
                let mut c = (data.len() as u32).to_be_bytes().to_vec();
                c.extend_from_slice(kind);
                c.extend_from_slice(data);
                let crc = crc32(&c[4..]);
                c.extend_from_slice(&crc.to_be_bytes());
                c
            };
            let mut head = w.to_be_bytes().to_vec();
            head.extend_from_slice(&h.to_be_bytes());
            head.extend_from_slice(&[1, 0, 0, 0, 0]);
            [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &head), chunk(b"IEND", &[])].concat()
        };
        assert!(super::own_logo(&huge(30_000, 30_000), false).err().unwrap().contains("8192"));
        assert!(super::own_logo(&[0x1f, 0x8b, 8, 0], true).err().unwrap().contains("SVGZ"));
        mine["logo_picture"] = super::to_base64(&huge(30_000, 30_000)).into();
        assert!(Theme::parse(&mine, true).is_err());
        mine["logo_picture"] = "@@@".into();
        assert!(Theme::parse(&mine, true).err().unwrap().contains("base64"));
        assert_eq!(super::from_base64(&super::to_base64(b"Sharecrab!")).unwrap(), b"Sharecrab!");
        assert_eq!(super::choose_theme(super::CUSTOM, "not a theme"), find_theme(""));
        // With one look: used for both, saved without the other, and that one is there when it's wanted.
        let mut one = file.clone();
        one.as_object_mut().unwrap().remove("dark");
        let light = Theme::parse(&one, true).unwrap();
        assert!(light.only == Some(false) && light.look(true) == light.look(false) && !light.look(true).dark);
        assert_eq!((light.to_file("Mine"), Theme::as_saved(&Theme::with_both_looks(&one))), (one.clone(), one.clone()));
        assert_eq!(Theme::with_both_looks(&one)["dark"], file["dark"], "of the theme with that accent");
        assert!(light.shown(true).dark, "the small windows over the screen stay dark");
        one["light"]["bg"] = "red".into();
        assert!(Theme::parse(&one, true).err().unwrap().contains("light colour \"bg\""));
        assert!(Theme::parse(&serde_json::json!({ "name": "x" }), true).is_err());
        // The example in the theme guide can be opened and read.
        let guide = include_str!("../docs/themes.md");
        let example = guide.split("```json").nth(1).and_then(|s| s.split("```").next()).unwrap();
        let example = Theme::parse(&serde_json::from_str(example).unwrap(), true).unwrap();
        assert!(example.name == "My theme" && example.looks.iter().all(|p| p.hard_to_read().is_empty()));
    }

    fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
    }

    /// The turning logo: every frame is there, starts and ends as the logo, and stops in time once done.
    #[test]
    fn loading_turns_and_stops() {
        let mut l = super::Loading::new(true);
        let mut at_once = super::Loading::new(true);
        at_once.tick(true);
        assert!(at_once.over() && at_once.at == 0.0);
        assert_eq!(l.frames.len(), super::LOADING_FRAMES);
        let began = std::time::Instant::now();
        for n in 0..l.frames.len() {
            let p = l.paint(n, 0);
            let (w, h) = p.dimensions();
            assert!(w == h && p.get_pixel(0, 0)[3] == 0 && p.pixels().filter(|p| p[3] > 200).count() > (w * h / 8) as usize, "{n}");
        }
        println!("a frame takes {:.2} ms", began.elapsed().as_secs_f64() * 1000.0 / 180.0);
        if let Ok(dir) = std::env::var("SHARECRAB_SHOT_DIR") {
            for (n, theme) in [(0, 11), (40, 11), (90, 2), (130, 16)] {
                l.paint(n, theme).save(format!("{dir}/loading-{n}.png")).unwrap();
            }
        }
        let wait = |l: &mut super::Loading, s: f32, done: bool| {
            for _ in 0..(s * 100.0) as u32 {
                l.last -= std::time::Duration::from_millis(10);
                l.tick(done);
            }
        };
        wait(&mut l, 4.0, false);
        assert!(!l.over() && (50.0..75.0).contains(&l.at), "{}", l.at);
        wait(&mut l, 0.4, true);
        assert!(!l.over());
        wait(&mut l, 0.45, true);
        assert!(l.over() && l.at as usize % super::LOADING_FRAMES == 0, "{}", l.at);
        let mut still = super::Loading::new(false);
        wait(&mut still, 1.0, false);
        assert!(still.over() && still.at == 0.0);
    }

    /// The turning logo in the sizes it's shown in: its edge is soft on every frame, and as much is
    /// covered as in the large picture.
    #[test]
    fn turning_logo_has_a_smooth_edge() {
        let mut l = super::Loading::new(true);
        for side in [38u32, 57, 71, 86, 114] {
            for n in [0usize, 20, 45, 77, 90, 133] {
                let big = l.paint(n, 0);
                let small = super::shrink(big.clone(), side);
                assert_eq!(small.dimensions(), (side, side));
                let solid = |p: &image::RgbaImage| p.pixels().map(|p| p[3] as f64 / 255.0).sum::<f64>() / f64::from(p.width() * p.height());
                assert!((solid(&big) - solid(&small)).abs() < 0.002, "{side} {n}");
                // Along a round edge, a pixel in every two or so is partly covered.
                let soft = small.pixels().filter(|p| (90..230).contains(&p[3])).count();
                assert!(soft as f32 > side as f32 * 0.9, "{side} {n}: {soft}");
            }
        }
        // The colour of a clear pixel stays out.
        let two = image::RgbaImage::from_fn(2, 2, |x, _| if x == 0 { image::Rgba([200, 100, 50, 255]) } else { image::Rgba([0, 0, 0, 0]) });
        assert_eq!(super::shrink(two, 1).get_pixel(0, 0).0, [200, 100, 50, 128]);
    }

    /// The About click: it starts and ends on the still logo, with no jump at any step.
    /// The About logo's turn starts and ends on the very picture that stands still, at the logo's size,
    /// and no step on the way is a jump.
    #[test]
    fn about_turn_starts_and_ends_still() {
        assert_eq!(super::pose_frame(super::turn_at(0.0)), 0);
        assert_eq!(super::pose_frame(super::turn_at(super::TURN)), 0);
        assert_eq!(super::pose_frame(super::turn_at(super::TURN + 5.0)), 0);
        // At 60 frames a second it moves at most 2 animation frames at once, and slowly at both ends.
        let steps: Vec<f32> = (0..=(super::TURN * 60.0) as u32).map(|i| super::turn_at(i as f32 / 60.0) * super::LOADING_FRAMES as f32).collect();
        assert!(steps.windows(2).all(|w| w[1] - w[0] < 2.0 && w[1] >= w[0]));
        assert!(steps[1] - steps[0] < 0.1 && steps[steps.len() - 1] - steps[steps.len() - 2] < 0.1);
        // The C is as big as the still logo's C, and in the same place.
        for side in [60u32, 240] {
        let frame = (side as f32 / super::POSE_C).round() as u32;
        let mut l = super::Loading::new(true);
        let big = image::imageops::resize(&l.paint(0, 0), frame, frame, image::imageops::FilterType::Triangle);
        let off = (frame - side) / 2;
        let pose = image::imageops::crop_imm(&big, off, off, side, side).to_image();
        let still = super::logo_rgba(0, side);
        let bounds = |p: &image::RgbaImage| {
            let on: Vec<(u32, u32)> = p.enumerate_pixels().filter(|(_, _, c)| c[3] > 128).map(|(x, y, _)| (x, y)).collect();
            let xs = on.iter().map(|o| o.0);
            let ys = on.iter().map(|o| o.1);
            [xs.clone().min().unwrap(), ys.clone().min().unwrap(), xs.max().unwrap(), ys.max().unwrap()]
        };
        let (a, b) = (bounds(&pose), bounds(&still));
        assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= side / 60), "turning {a:?}, still {b:?} at {side}");
        }
    }

    #[test]
    fn wave_moves_round() {
        let (w, h) = (600, 60);
        let still = super::wave_rgba(0, w, h, 0.0, false);
        assert!((0..h).all(|y| still.get_pixel(0, y)[3] == 0 && still.get_pixel(w - 1, y)[3] == 0));
        assert!(still.pixels().filter(|p| p[3] > 200).count() > w as usize);
        // It moves, a little from one frame to the next; the light is out of sight at the start.
        let apart = |a: &image::RgbaImage, b: &image::RgbaImage| a.pixels().zip(b.pixels()).map(|(x, y)| (0..4).map(|c| x[c].abs_diff(y[c]) as f64).sum::<f64>()).sum::<f64>() / (w * h) as f64;
        let (next, later) = (super::wave_rgba(0, w, h, 1.0 / 60.0, false), super::wave_rgba(0, w, h, 1.0, false));
        assert!(apart(&still, &next) > 0.0 && apart(&still, &next) * 10.0 < apart(&still, &later));
        assert_eq!(super::wave_rgba(0, w, h, 0.0, true), still);
        assert_ne!(super::wave_rgba(0, w, h, 2.5, true), super::wave_rgba(0, w, h, 2.5, false));
    }

    /// The updater's banner: the letters are found in docs/images/banner.svg, the whole word lies inside
    /// its picture with room around it (the S was cut), and the background fills.
    #[test]
    fn banner_parts_draw() {
        let (view, c) = super::wordmark_view();
        let (w, h) = (600u32, (600.0 * view[3] / view[2]).round() as u32);
        let mark = super::banner_mark(w, h, super::MARK_ON_DARK);
        assert!(mark.pixels().filter(|p| p[3] > 200).count() > (w * h / 8) as usize);
        let empty = |x: u32| (0..h).all(|y| mark.get_pixel(x, y)[3] == 0);
        assert!((0..4).all(empty) && (w - 4..w).all(empty), "a letter touches an end");
        assert!((0..w).all(|x| mark.get_pixel(x, 0)[3] == 0 && mark.get_pixel(x, h - 1)[3] == 0), "a letter touches the top or bottom");
        // The C is drawn apart: its middle in the wordmark is empty.
        let (cx, cy) = (((c[0] + c[2] / 2.0 - view[0]) / view[2] * w as f32) as u32, ((c[1] + c[3] / 2.0 - view[1]) / view[3] * h as f32) as u32);
        assert!(c[2] > 50.0 && c[3] > 50.0);
        assert_eq!(mark.get_pixel(cx, cy)[3], 0);
        let back = super::banner_back(0, 300, 150);
        assert!(back.pixels().all(|p| p[3] == 255));
    }

    /// Release notes: the marks go, what they said stays, and a mark that nothing closes is kept.
    #[test]
    fn notes_lose_their_marks() {
        let read = |s: &str| {
            let (mut all, mut bits) = (String::new(), Vec::new());
            super::inline(s, false, None, &mut all, &mut bits);
            let said = bits.iter().map(|b| format!("{}{}{}{}", &all[b.at.clone()], if b.bold { " bold" } else { "" }, if b.code { " code" } else { "" }, b.url.as_ref().map(|u| format!(" {u}")).unwrap_or_default())).collect::<Vec<_>>();
            (all, said)
        };
        let is = |s: &str, all: &str, said: &[&str]| assert_eq!(read(s), (all.to_string(), said.iter().map(|s| s.to_string()).collect()), "{s}");
        is("Select **Edit video** now.", "Select Edit video now.", &["Edit video bold"]);
        is("v1 ([0491bc6](https://a.b/c))", "v1 (0491bc6)", &["0491bc6 https://a.b/c"]);
        is("**See [it](https://a.b)**", "See it", &["See  bold", "it bold https://a.b"]);
        is("All: https://a.b/v1...v2.", "All: https://a.b/v1...v2.", &["https://a.b/v1...v2 https://a.b/v1...v2"]);
        is("Run `a **b**`", "Run a **b**", &["a **b** code"]);
        is("[https://a.b](https://a.b)", "https://a.b", &["https:// https://a.b", "a.b https://a.b"]);
        for s in ["2 ** 3", "a ` b", "[x] done", "[x](C:\\y)", "https:// is safe", "**", "", "\u{e6}\u{1F980}**"] {
            is(s, s, &[]);
        }
    }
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
        /// Part of the way to another colour, both see-through or not: what lies under them goes the same way.
        pub fn towards(self, o: Color32, t: f32) -> Color32 {
            let (here, there) = (self.a() as f32 * (1.0 - t), o.a() as f32 * t);
            let all = here + there;
            let [r, g, b, _] = self.lerp_to_gamma(o, if all > 0.0 { there / all } else { t }).0;
            Color32([r, g, b, all.round() as u8])
        }
        /// What is seen where this lies on a solid colour.
        pub fn on(self, under: Color32) -> Color32 {
            let [r, g, b, a] = self.0;
            under.lerp_to_gamma(Color32::from_rgb(r, g, b), a as f32 / 255.0)
        }
    }
    impl From<Color32> for gpui::Hsla {
        fn from(c: Color32) -> gpui::Hsla {
            gpui::rgba(u32::from_be_bytes(c.0)).into()
        }
    }
    impl From<Color32> for gpui::Background {
        fn from(c: Color32) -> gpui::Background {
            gpui::Hsla::from(c).into()
        }
    }
    impl From<Color32> for gpui::Fill {
        fn from(c: Color32) -> gpui::Fill {
            gpui::Hsla::from(c).into()
        }
    }
}
