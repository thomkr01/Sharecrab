//! The colour picker: a rainbow circle that opens a panel with a colour wheel, brightness and
//! opacity, a box that reads every common way of writing a colour (hex, rgb, hsl, hsv, names),
//! and the recent and favourite colours.

use crate::style::*;
use crate::icons::{geo::*, *};
use gpui::{div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App, Bounds, ElementId, Entity, MouseButton, SharedString, Window};
use std::rc::Rc;

/// Most recent colours kept, and most favourites.
pub const MAX_RECENT: usize = 12;
pub const MAX_FAVORITES: usize = 24;

/// Previews (pictures of the app) show the panel open.
pub static PREVIEW_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How wide the wheel and the bars are.
const WIDE: f32 = 236.0;

/// The colours the panel offers again.
#[derive(Clone, Default)]
pub struct Kept {
    pub recent: Vec<Color32>,
    pub favorites: Vec<Color32>,
}

/// The panel's state while it's open.
#[derive(Default)]
struct PickState {
    hsva: [f32; 4],
    text: String,
    text_bad: bool,
    /// The colour when the panel opened (a changed one goes to the recent colours on closing).
    start: Option<Color32>,
    /// The colour last shown, to notice a change made elsewhere.
    last: Option<Color32>,
    /// For a colour that is never see-through.
    solid: bool,
}

impl PickState {
    /// Shown with this colour: just opened, or changed elsewhere, it starts from it.
    fn show(&mut self, c: Color32) {
        self.start.get_or_insert(c);
        if self.last != Some(c) {
            self.take(c);
            self.text = hex(c);
            self.text_bad = false;
        }
    }

    fn take(&mut self, c: Color32) {
        self.hsva = to_hsva(c);
        self.last = Some(c);
    }

    /// Typed in the box: the colour, when it can be read.
    fn typed(&mut self, t: String) -> Option<Color32> {
        // (On the way to #112233 stands #1122, which is see-through.)
        let c = parse(&t).map(|c| if self.solid { Color32::from_rgb(c.r(), c.g(), c.b()) } else { c });
        self.text_bad = c.is_none() && !t.trim().is_empty();
        self.text = t;
        if let Some(c) = c {
            self.take(c);
        }
        c
    }

    /// Changed on the wheel or a bar; the text follows.
    fn turned(&mut self, mut hsva: [f32; 4]) -> Color32 {
        if self.solid {
            hsva[3] = 1.0;
        }
        let c = from_hsva(hsva);
        self.hsva = hsva;
        self.last = Some(c);
        self.text = hex(c);
        self.text_bad = false;
        c
    }

    /// Closed: a new colour goes to the front of the recent ones. True when it did.
    fn close(&mut self, c: Color32, recent: &mut Vec<Color32>) -> bool {
        self.last = None;
        let new = self.start.take().is_some_and(|s| s != c);
        if new {
            remember(recent, c);
        }
        new
    }
}

type Keep = Rc<dyn Fn(Vec<Color32>, Vec<Color32>, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct Picker {
    id: SharedString,
    color: Color32,
    kept: Kept,
    set: Set<Color32>,
    keep: Keep,
    /// The colour itself to click, not the rainbow circle. It's for solid colours.
    swatch: bool,
}

/// The rainbow circle and its panel. `set` gets each new colour, `keep` the recent and favourite
/// colours when they change.
pub fn button(id: impl Into<SharedString>, color: Color32, kept: Kept, set: impl Fn(Color32, &mut Window, &mut App) + 'static, keep: impl Fn(Vec<Color32>, Vec<Color32>, &mut Window, &mut App) + 'static) -> impl IntoElement {
    Picker { id: id.into(), color, kept, set: Rc::new(set), keep: Rc::new(keep), swatch: false }
}

/// The same panel for a solid colour, opened by clicking a square of it.
pub fn swatch(id: impl Into<SharedString>, color: Color32, kept: Kept, set: impl Fn(Color32, &mut Window, &mut App) + 'static, keep: impl Fn(Vec<Color32>, Vec<Color32>, &mut Window, &mut App) + 'static) -> impl IntoElement {
    Picker { id: id.into(), color, kept, set: Rc::new(set), keep: Rc::new(keep), swatch: true }
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let st = window.use_keyed_state(ElementId::Name(format!("{}-pick", self.id).into()), cx, |_, _| PickState { solid: self.swatch, ..Default::default() });
        // What it says would cover the open panel.
        let open = st.read(cx).start.is_some();
        let says = match self.swatch {
            _ if open => "",
            true => "Change this colour",
            false => "More colours: a colour wheel, opacity, hex, RGB or HSL, and your recent and favourite colours",
        };
        let p = pal();
        let circle = if self.swatch {
            let edge = if contrast(self.color, p.tile.on(p.window)) < 1.3 { p.weak } else { p.sep };
            div().id("circle").size(px(30.0)).rounded(px(ROUND_SWATCH)).border_1().border_color(edge).bg(self.color).cursor_pointer().hover(move |d| d.border_color(p.text)).tip(says)
        } else {
            div().id("circle").size(px(22.0)).tip(says).child(pad(
            SharedString::from(format!("{}-circle", self.id)),
            |b, r, over| {
                // A small colour wheel: every hue around, white in the middle.
                let rad = r.width() / 2.0 - 1.0;
                paint_wheel(b, r.center(), rad, 1.0);
                if over {
                    b.ring(r.center(), rad + 0.5, 1.0, Color32::WHITE);
                }
            },
            |_, _, _| {},
        ))
        };
        let closed = {
            let (st, color, kept, keep) = (st.clone(), self.color, self.kept.clone(), self.keep.clone());
            move |w: &mut Window, cx: &mut App| {
                let mut recent = kept.recent.clone();
                if st.update(cx, |s, _| s.close(color, &mut recent)) {
                    keep(recent, kept.favorites.clone(), w, cx);
                }
            }
        };
        popup(self.id.clone(), circle, move |_, cx| {
            st.update(cx, |s, _| s.show(self.color));
            panel(self, st, cx)
        })
        .width(270.0)
        .open(PREVIEW_OPEN.load(std::sync::atomic::Ordering::Relaxed))
        .closed(closed)
    }
}

/// Put a colour first among the recent ones.
pub fn remember(recent: &mut Vec<Color32>, c: Color32) {
    recent.retain(|&r| r != c);
    recent.insert(0, c);
    recent.truncate(MAX_RECENT);
}

/// A grey checkerboard (what shows through a see-through colour).
fn checker(b: &mut Brush, rect: Rect, cell: f32) {
    let (cols, rows) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for y in 0..rows {
        for x in 0..cols {
            let r = Rect::from_min_size(rect.min + vec2(x as f32 * cell, y as f32 * cell), Vec2::splat(cell)).intersect(rect);
            b.fill(r, 0.0, Color32::from_gray(if (x + y) % 2 == 0 { 200 } else { 140 }));
        }
    }
}

fn panel(p: Picker, st: Entity<PickState>, cx: &App) -> AnyElement {
    let Picker { id, color, kept, set, keep, .. } = p;
    let (hsva, shown, bad, start) = {
        let s = st.read(cx);
        (s.hsva, s.text.clone(), s.text_bad, s.start.unwrap_or(color))
    };
    let [h, s, v, a] = hsva;
    let name = |part: &str| SharedString::from(format!("{id}-{part}"));

    // The colour as it was and as it is now, the text box and the favourite star.
    let typed = {
        let (st, set) = (st.clone(), set.clone());
        move |t: String, w: &mut Window, cx: &mut App| {
            let c = st.update(cx, |s, cx| {
                cx.notify();
                s.typed(t)
            });
            if let Some(c) = c {
                set(c, w, cx);
            }
        }
    };
    let mut text_box = field(name("text"), shown, typed)
        .width(150.0)
        .hint("#FF8800, rgb(255 136 0), hsl(32 100% 50%), orange")
        .tip("Type a colour: hex (#F80, #FF8800, #FF880080), rgb(255, 136, 0), rgba(…, 0.5), hsl(32, 100%, 50%), hsv(32, 100%, 100%), a name, or three numbers");
    if bad {
        text_box = text_box.color(pal().red);
    }
    let fav = kept.favorites.contains(&color);
    let star = {
        let (kept, keep) = (kept.clone(), keep.clone());
        btn(if fav { "★" } else { "☆" }).id("star").tip(if fav { "Remove from favourites" } else { "Add to favourites" }).click(move |w, cx| {
            let mut favorites = kept.favorites.clone();
            if fav {
                favorites.retain(|c| *c != color);
            } else {
                favorites.push(color);
                if favorites.len() > MAX_FAVORITES {
                    favorites.remove(0);
                }
            }
            keep(kept.recent.clone(), favorites, w, cx);
        })
    };
    let both = gpui::canvas(
        |_, _, _| {},
        move |r, _, window, cx| {
            let (r, mut b) = (Rect::from(r), Brush { window, cx });
            checker(&mut b, r, 6.0);
            let half = vec2(r.width() / 2.0, r.height());
            b.fill(Rect::from_min_size(r.min, half), 0.0, start);
            b.fill(Rect::from_min_size(r.min + vec2(half.x, 0.0), half), 0.0, color);
        },
    )
    .size_full();
    let top = row().child(div().flex_none().w(px(44.0)).h(px(26.0)).child(both)).child(text_box).child(star);

    // Something pressed or dragged on the wheel or a bar gives a new colour.
    let turn = |f: fn([f32; 4], &Touch) -> [f32; 4]| {
        let (st, set) = (st.clone(), set.clone());
        move |t: Touch, w: &mut Window, cx: &mut App| {
            if matches!(t.press, Press::Down | Press::Drag) && t.button == MouseButton::Left {
                let c = st.update(cx, |s, cx| {
                    cx.notify();
                    s.turned(f(s.hsva, &t))
                });
                set(c, w, cx);
            }
        }
    };
    // The wheel: hue around, strength out from the middle.
    let rad = WIDE / 2.0 - 4.0;
    let wheel = div().flex_none().size(px(WIDE)).child(pad(
        name("wheel"),
        move |b, r, _| {
            paint_wheel(b, r.center(), rad, v);
            let ang = h * std::f32::consts::TAU;
            let mark = r.center() + vec2(ang.cos(), -ang.sin()) * s * rad;
            b.ring(mark, 6.0, 2.0, Color32::WHITE);
            b.ring(mark, 7.5, 1.0, Color32::BLACK);
        },
        turn(|[_, _, v, a], t| {
            let q = t.at - t.rect.center();
            let hue = (-q.y).atan2(q.x).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            // Picking a colour on the wheel while black: show it.
            [hue, (q.length() / (WIDE / 2.0 - 4.0)).clamp(0.0, 1.0), if v < 0.05 { 1.0 } else { v }, a]
        }),
    ));
    // Brightness and opacity.
    let bar = |label: &'static str, value: f32, see_through: bool, from: Color32, to: Color32, f: fn([f32; 4], &Touch) -> [f32; 4]| {
        let paint = move |b: &mut Brush, r: Rect, _| {
            if see_through {
                checker(b, r, 8.0);
            }
            b.window.paint_quad(gpui::fill(Bounds::from(r), linear_gradient(90.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))));
            b.edge(r.expand(1.0), ROUND_BAR, 1.0, Color32::from_gray(90));
            b.edge(Rect::from_center_size(pos2(r.left() + value * r.width(), r.center().y), vec2(8.0, 22.0)), ROUND_BAR, 2.0, Color32::WHITE);
        };
        col().gap(px(4.0)).child(small(label)).child(div().flex_none().w(px(WIDE)).h(px(16.0)).child(pad(name(label), paint, turn(f))))
    };

    // The colour written every way, to copy.
    let [r8, g8, b8, a8] = color.to_srgba_unmultiplied();
    let (hh, ss, ll) = rgb_to_hsl(r8 as f32 / 255.0, g8 as f32 / 255.0, b8 as f32 / 255.0);
    let written = format!("{}   rgb({r8}, {g8}, {b8})\nhsl({:.0}, {:.0}%, {:.0}%)   opacity {:.0}%", hex(color), hh * 360.0, ss * 100.0, ll * 100.0, a8 as f32 / 2.55);

    // Recent and favourite colours.
    let pick = {
        let (st, set) = (st.clone(), set.clone());
        Rc::new(move |c: Color32, w: &mut Window, cx: &mut App| {
            st.update(cx, |s, _| s.last = None);
            set(c, w, cx);
        })
    };
    let swatch = |part: &str, i: usize, c: Color32, away: Act| {
        let pick = pick.clone();
        let on = c == color;
        div().id(name(&format!("{part}-{i}"))).flex_none().size(px(18.0)).child(pad(
            name(&format!("{part}-{i}-pad")),
            move |b, r, over| {
                if c.a() < 255 {
                    checker(b, r.shrink(1.0), 4.0);
                }
                b.fill(r.shrink(1.0), ROUND_BAR, c);
                let edge = if on { pal().select } else if over { Color32::WHITE } else { Color32::from_gray(70) };
                b.edge(r, ROUND_SMALL, if on { 2.0 } else { 1.0 }, edge);
            },
            move |t, w, cx| {
                if t.press == Press::Up && t.rect.contains(t.at) {
                    match t.button {
                        MouseButton::Left => pick(c, w, cx),
                        MouseButton::Right => away(w, cx),
                        _ => {}
                    }
                }
            },
        ))
    };
    let recent = (!kept.recent.is_empty()).then(|| {
        let all = kept.recent.iter().enumerate().map(|(i, &c)| swatch("recent", i, c, Rc::new(|_, _| {})));
        col().gap(px(4.0)).child(small("Recent")).child(wrap().children(all))
    });
    let all = kept.favorites.iter().enumerate().map(|(i, &c)| {
        let (kept, keep) = (kept.clone(), keep.clone());
        let away: Act = Rc::new(move |w, cx| {
            let mut favorites = kept.favorites.clone();
            favorites.remove(i);
            keep(kept.recent.clone(), favorites, w, cx);
        });
        swatch("favourite", i, c, away).tip("Right-click to remove")
    });
    let favorites = wrap().children(all).children(kept.favorites.is_empty().then(|| small("☆ adds the colour in use")));
    col()
        .child(top)
        .child(wheel)
        .child(bar("Brightness", v, false, from_hsva([h, s, 0.0, 1.0]), from_hsva([h, s, 1.0, 1.0]), |[h, s, _, a], t| [h, s, share(t), a]))
        .child(bar("Opacity", a, true, from_hsva([h, s, v, 0.0]), from_hsva([h, s, v, 1.0]), |[h, s, v, _], t| [h, s, v, share(t)]))
        .child(field(name("written"), written, |_, _, _| {}).fixed().bare().rows(1, 3).font_size(SMALL).color(pal().weak))
        .children(recent)
        .child(col().gap(px(4.0)).child(small("Favourites")).child(favorites))
        .into_any_element()
}

/// How far along a bar the pointer is (0..1).
fn share(t: &Touch) -> f32 {
    ((t.at.x - t.rect.left()) / t.rect.width()).clamp(0.0, 1.0)
}

/// Every hue around, its strength growing outwards from white, at this brightness.
fn paint_wheel(b: &mut Brush, c: Pos2, rad: f32, v: f32) {
    thread_local! {
        /// The wheel at full brightness, for each size it's been shown at.
        static WHEELS: std::cell::RefCell<Vec<Pic>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let side = (rad * 2.0 * b.window.scale_factor()).round().max(1.0) as u32;
    let pic = WHEELS.with_borrow_mut(|all| {
        if let Some(p) = all.iter().find(|p| p.size[0] == side) {
            return p.clone();
        }
        let r = side as f32 / 2.0;
        let img = image::RgbaImage::from_fn(side, side, |x, y| {
            let q = vec2(x as f32 + 0.5 - r, y as f32 + 0.5 - r);
            let hue = (-q.y).atan2(q.x).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
            image::Rgba(from_hsva([hue, (q.length() / r).min(1.0), 1.0, (r - q.length()).clamp(0.0, 1.0)]).to_srgba_unmultiplied())
        });
        all.push(Pic::exact(&img));
        all[all.len() - 1].clone()
    });
    b.pic(Rect::from_center_size(c, Vec2::splat(rad * 2.0)), &pic, 0.0);
    // Darker: black over it.
    b.dot(c, rad, Color32::from_black_alpha(((1.0 - v) * 255.0).round() as u8));
    b.ring(c, rad, 1.0, Color32::from_gray(80));
}

// ------------------------------------------------------------ colour arithmetic and reading

/// Hue, saturation, value and alpha (all 0..1) of a colour.
pub fn to_hsva(c: Color32) -> [f32; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let (h, s, v) = rgb_to_hsv(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    [h, s, v, a as f32 / 255.0]
}

pub fn from_hsva([h, s, v, a]: [f32; 4]) -> Color32 {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a))
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = hue(r, g, b, max, d);
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d <= 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (hue(r, g, b, max, d), s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    // Through HSV: the same colour, written the other way.
    let v = l + s * l.min(1.0 - l);
    let sv = if v > 0.0 { 2.0 * (1.0 - l / v) } else { 0.0 };
    hsv_to_rgb(h, sv, v)
}

/// "#RRGGBB", or "#RRGGBBAA" when it's see-through.
pub fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

const NAMES: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
    ("red", [255, 0, 0]),
    ("green", [0, 128, 0]),
    ("lime", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("orange", [255, 165, 0]),
    ("purple", [128, 0, 128]),
    ("violet", [238, 130, 238]),
    ("pink", [255, 192, 203]),
    ("magenta", [255, 0, 255]),
    ("fuchsia", [255, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("aqua", [0, 255, 255]),
    ("teal", [0, 128, 128]),
    ("navy", [0, 0, 128]),
    ("maroon", [128, 0, 0]),
    ("olive", [128, 128, 0]),
    ("brown", [165, 42, 42]),
    ("gold", [255, 215, 0]),
    ("silver", [192, 192, 192]),
    ("gray", [128, 128, 128]),
    ("grey", [128, 128, 128]),
    ("indigo", [75, 0, 130]),
    ("coral", [255, 127, 80]),
    ("salmon", [250, 128, 114]),
    ("turquoise", [64, 224, 208]),
    ("beige", [245, 245, 220]),
    ("crimson", [220, 20, 60]),
];

/// Read a colour written any common way: #RGB, #RGBA, #RRGGBB, #RRGGBBAA (with or without #, or
/// 0x), rgb()/rgba(), hsl()/hsla(), hsv()/hsb(), a colour name, "transparent", or three or four
/// numbers (0-255, or percentages; opacity 0-1, a percentage or 0-255).
pub fn parse(text: &str) -> Option<Color32> {
    let s = text.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s == "transparent" {
        return Some(Color32::TRANSPARENT);
    }
    if let Some((_, [r, g, b])) = NAMES.iter().find(|(n, _)| *n == s) {
        return Some(Color32::from_rgb(*r, *g, *b));
    }
    let hexpart = s.strip_prefix('#').or_else(|| s.strip_prefix("0x")).unwrap_or(&s);
    if matches!(hexpart.len(), 3 | 4 | 6 | 8) && hexpart.chars().all(|c| c.is_ascii_hexdigit()) && (s.starts_with('#') || s.starts_with("0x") || hexpart.chars().any(|c| c.is_ascii_alphabetic()) || hexpart.len() >= 6) {
        let digits: Vec<u8> = hexpart.chars().map(|c| c.to_digit(16).unwrap_or(0) as u8).collect();
        let v: Vec<u8> = if digits.len() <= 4 { digits.iter().map(|d| d * 17).collect() } else { digits.chunks(2).map(|p| p[0] * 16 + p[1]).collect() };
        return Some(Color32::from_rgba_unmultiplied(v[0], v[1], v[2], v.get(3).copied().unwrap_or(255)));
    }
    let (name, inner) = match s.find('(') {
        Some(i) if s.ends_with(')') => (s[..i].trim(), &s[i + 1..s.len() - 1]),
        Some(_) => return None,
        None => ("", s.as_str()),
    };
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c == ';' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    // A number, and whether it was a percentage.
    let num = |p: &str| -> Option<(f32, bool)> {
        match p.strip_suffix('%') {
            Some(x) => Some((x.parse().ok()?, true)),
            None => Some((p.trim_end_matches("deg").trim_end_matches('°').parse().ok()?, false)),
        }
    };
    let alpha = |p: Option<&str>| -> Option<f32> {
        match p {
            None => Some(1.0),
            Some(p) => {
                let (v, pct) = num(p)?;
                Some(if pct { v / 100.0 } else if v > 1.0 { v / 255.0 } else { v }.clamp(0.0, 1.0))
            }
        }
    };
    // A share (0..1): a percentage, a fraction, or 0..100.
    let share = |p: &str| -> Option<f32> {
        let (v, pct) = num(p)?;
        Some(if pct || v > 1.0 { v / 100.0 } else { v }.clamp(0.0, 1.0))
    };
    let a = alpha(parts.get(3).copied())?;
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    match name {
        "" | "rgb" | "rgba" => {
            let ch = |p: &str| -> Option<u8> {
                let (v, pct) = num(p)?;
                Some((if pct { v * 2.55 } else { v }).round().clamp(0.0, 255.0) as u8)
            };
            Some(Color32::from_rgba_unmultiplied(ch(parts[0])?, ch(parts[1])?, ch(parts[2])?, q(a)))
        }
        "hsl" | "hsla" => {
            let (r, g, b) = hsl_to_rgb(num(parts[0])?.0 / 360.0, share(parts[1])?, share(parts[2])?);
            Some(Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a)))
        }
        "hsv" | "hsva" | "hsb" | "hsba" => {
            let (r, g, b) = hsv_to_rgb(num(parts[0])?.0 / 360.0, share(parts[1])?, share(parts[2])?);
            Some(Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(c: Color32) -> [u8; 4] {
        c.to_srgba_unmultiplied()
    }

    /// Equal within one step (see-through colours are kept premultiplied, which rounds).
    fn near(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= 1)
    }

    #[test]
    fn reads_every_way_of_writing_a_colour() {
        let orange = [255, 136, 0, 255];
        for t in ["#FF8800", "#f80", "ff8800", "0xFF8800", "rgb(255, 136, 0)", "rgb(255 136 0)", "255, 136, 0", "255 136 0", "rgb(100%, 53.33%, 0%)", "hsl(32, 100%, 50%)", "hsv(32 100% 100%)", "hsb(32, 1, 1)"] {
            let c = parse(t).unwrap_or_else(|| panic!("{t} not read"));
            let got = rgba(c);
            assert!(got.iter().zip(orange).all(|(a, b)| (*a as i32 - b as i32).abs() <= 1), "{t}: {got:?}");
        }
        assert!(near(rgba(parse("#FF880080").unwrap()), [255, 136, 0, 128]));
        assert!(near(rgba(parse("#f808").unwrap()), [255, 136, 0, 136]));
        assert_eq!(rgba(parse("rgba(255, 136, 0, 0.5)").unwrap())[3], 128);
        assert_eq!(rgba(parse("rgb(255 136 0 / 50%)").unwrap())[3], 128);
        assert!(near(rgba(parse("hsla(0, 100%, 50%, 0.25)").unwrap()), [255, 0, 0, 64]));
        assert_eq!(rgba(parse("Navy").unwrap()), [0, 0, 128, 255]);
        assert_eq!(rgba(parse("transparent").unwrap())[3], 0);
        for bad in ["", "#12", "rgb(1,2)", "nonsense", "hsl(1,2,3,4,5)", "#GGGGGG"] {
            assert!(parse(bad).is_none(), "{bad} read");
        }
    }

    #[test]
    fn colours_go_round_unchanged() {
        for c in [Color32::from_rgb(229, 57, 53), Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255), Color32::from_rgba_unmultiplied(30, 136, 229, 100)] {
            assert!(near(rgba(from_hsva(to_hsva(c))), rgba(c)));
            assert!(near(parse(&hex(c)).map(rgba).unwrap(), rgba(c)));
        }
        let mut recent = vec![];
        for i in 0..20u8 {
            remember(&mut recent, Color32::from_rgb(i, 0, 0));
        }
        remember(&mut recent, Color32::from_rgb(5, 0, 0));
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], Color32::from_rgb(5, 0, 0));
        assert_eq!(recent.iter().filter(|c| **c == Color32::from_rgb(5, 0, 0)).count(), 1);
    }

    /// What the rainbow circle's panel does: it opens with the colour in use, follows what's typed,
    /// turned or chosen, and a new colour goes to the recent ones when it closes.
    #[test]
    fn rainbow_circle_opens_the_panel() {
        let (red, orange) = (Color32::from_rgb(229, 57, 53), Color32::from_rgb(255, 136, 0));
        let mut st = PickState::default();
        let mut recent = vec![];
        st.show(red);
        assert_eq!((st.text.as_str(), st.start), ("#E53935", Some(red)));
        assert!(!st.close(red, &mut recent) && recent.is_empty(), "nothing changed");
        st.show(red);
        assert_eq!(st.typed("rgb(255 136 0)".into()), Some(orange));
        st.show(orange);
        assert_eq!(st.text, "rgb(255 136 0)", "what's typed stays as typed");
        assert!(st.typed("rgb(255".into()).is_none() && st.text_bad);
        // Black keeps its hue on the wheel.
        let [h, s, _, a] = st.hsva;
        let black = st.turned([h, s, 0.0, a]);
        st.show(black);
        assert_eq!((st.text.as_str(), st.hsva[0]), ("#000000", h));
        assert!(st.close(black, &mut recent));
        assert_eq!(recent, [black]);
        // Opened again, it starts from the colour then in use.
        st.show(orange);
        assert_eq!((st.text.as_str(), st.start), ("#FF8800", Some(orange)));
    }

    /// A theme's colour is never see-through: what's typed sign by sign isn't written over on the way.
    #[test]
    fn a_solid_colour_is_typed_in_peace() {
        let mut st = PickState { solid: true, ..Default::default() };
        let mut kept = Color32::from_rgb(229, 57, 53);
        st.show(kept);
        for text in ["#112233", "#ff0000", "#11223380", "rgba(255, 136, 0, 0.5)"] {
            for n in 1..=text.len() {
                if let Some(c) = st.typed(text[..n].into()) {
                    // (As the page keeps it.)
                    kept = Color32::from_rgb(c.r(), c.g(), c.b());
                }
                st.show(kept);
                assert_eq!(st.text, text[..n]);
            }
        }
        assert_eq!(kept, Color32::from_rgb(255, 136, 0));
        let [h, s, v, _] = st.hsva;
        assert_eq!(st.turned([h, s, v, 0.5]).a(), 255);
    }
}
