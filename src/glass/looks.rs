//! What a glass is like, and the colours of what lies on it.

use super::layered;
use super::{halved_once, Look, Pane};
use crate::icons::{contrast, geo::Color32, Palette};
use crate::settings::Settings;
use serde_json::{json, Value};

/// How the numbers of a glass are used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Dark glass dims all that is behind it.
    Plain,
    /// Dark glass dims little but what is too bright for text.
    Around,
    /// Two layers of blur and measured tones (layered.rs). The opacity goes along its marks.
    Layered,
    /// Only the tone, over a blur of the desktop (`Glass::drawn`).
    Tone,
}

impl Kind {
    /// As it stands in a glass file; what is not there or not known is plain.
    const IDS: [(Kind, &str); 3] = [(Kind::Plain, "plain"), (Kind::Around, "around"), (Kind::Layered, "layered")];
}

/// A glass, in numbers from 0 to 100 (the corners in pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub kind: Kind,
    pub blur: u32,
    pub opacity: u32,
    /// None: the theme's accent.
    pub tint: Option<Color32>,
    pub strength: u32,
    pub bend: u32,
    pub rim: u32,
    pub corners: u32,
    /// How far everything behind gets the same brightness, so that only its colours are left.
    pub even: u32,
    pub grain: u32,
    /// How strong the colours behind are (50: a bit stronger than they are).
    pub saturation: u32,
    /// How wide the bent edge is, in pixels.
    pub edge: u32,
}

const STANDARD: Glass = Glass { kind: Kind::Plain, blur: 60, opacity: 42, tint: None, strength: 0, bend: 80, rim: 50, corners: 16, even: 0, grain: 0, saturation: 50, edge: 26 };

/// What the layered glass is called in the app.
const LAYERED_NAME: &str = "Clear water";

/// The ready-made ones: id, name, and what they are like.
pub const READY: [(&str, &str, Glass); 7] = [
    ("standard", "Standard", STANDARD),
    ("clear", "Clear", Glass { blur: 28, opacity: 16, rim: 60, ..STANDARD }),
    ("tinted", "Tinted", Glass { opacity: 62, strength: 30, ..STANDARD }),
    ("frosted", "Frosted", Glass { blur: 95, opacity: 52, bend: 25, rim: 25, ..STANDARD }),
    ("acrylic", "Acrylic", Glass { blur: 80, opacity: 15, bend: 0, rim: 0, corners: 8, even: 90, grain: 20, ..STANDARD }),
    // The values of HyperGlass in RustyFiles, in the numbers of this glass (CREDITS.md).
    ("hyperglass", "HyperGlass style", Glass { kind: Kind::Around, blur: 49, opacity: 10, bend: 77, rim: 12, saturation: 75, edge: 44, ..STANDARD }),
    ("layered", LAYERED_NAME, layered::GLASS),
];

/// The id of a glass of one's own (settings: own_glass).
pub const OWN: &str = "own";

/// The largest corner radius.
pub const ROUNDEST: u32 = 30;
/// The widest bent edge.
pub const WIDEST: u32 = 60;

impl Glass {
    /// Whether what makes this glass special can be seen here.
    pub fn fits(&self) -> bool {
        !super::only_tone() || (self.kind == Kind::Plain && self.even == 0)
    }

    /// The glass as it is drawn here. The values stay as they are, for a system that draws them all.
    pub fn drawn(self) -> Glass {
        if super::only_tone() { self.tone() } else { self }
    }

    fn tone(self) -> Glass {
        Glass { kind: Kind::Tone, blur: STANDARD.blur, bend: 0, even: 0, grain: 0, ..self }
    }

    /// The glass in a file (docs/themes.md). What is missing or can't be read is as in Standard.
    pub fn of_file(file: &Value) -> Option<Glass> {
        let g = file.get("glass").filter(|g| g.is_object())?;
        let n = |key: &str, or: u32| g[key].as_f64().map_or(or, |v| v.round().clamp(0.0, 100.0) as u32);
        Some(Glass {
            kind: Kind::IDS.iter().find(|k| g["kind"] == k.1).map_or(Kind::Plain, |k| k.0),
            blur: n("blur", STANDARD.blur),
            opacity: n("opacity", STANDARD.opacity),
            tint: g["tint"].as_str().and_then(crate::colorpick::parse).map(|c| Color32::from_rgb(c.r(), c.g(), c.b())),
            strength: n("tint_strength", STANDARD.strength),
            bend: n("bend", STANDARD.bend),
            rim: n("rim", STANDARD.rim),
            corners: n("corners", STANDARD.corners).min(ROUNDEST),
            even: n("even", STANDARD.even),
            grain: n("grain", STANDARD.grain),
            saturation: n("saturation", STANDARD.saturation),
            edge: n("edge", STANDARD.edge).min(WIDEST),
        })
    }

    pub fn to_file(self, name: &str) -> Value {
        let mut f = json!({ "name": name, "glass": { "blur": self.blur, "opacity": self.opacity, "tint_strength": self.strength, "bend": self.bend, "rim": self.rim, "corners": self.corners, "even": self.even, "grain": self.grain, "saturation": self.saturation, "edge": self.edge } });
        if let Some((_, id)) = Kind::IDS[1..].iter().find(|k| k.0 == self.kind) {
            f["glass"]["kind"] = (*id).into();
        }
        if let Some(c) = self.tint {
            f["glass"]["tint"] = crate::colorpick::hex(c).into();
        }
        f
    }
}

/// The glass that is chosen in the settings; Standard when it can't be read.
pub fn in_use(s: &Settings) -> Glass {
    if s.glass_kind == OWN {
        return serde_json::from_str(&s.own_glass).ok().and_then(|f| Glass::of_file(&f)).unwrap_or(STANDARD);
    }
    let g = READY.iter().find(|r| r.0 == s.glass_kind).map_or(STANDARD, |r| r.2);
    Glass { opacity: s.glass_solid.unwrap_or(g.opacity).min(100), ..g }
}

/// Whether the glass is dark: as Sharecrab is, or as it was chosen.
pub fn dark(s: &Settings) -> bool {
    match s.glass_tone.as_str() {
        "light" => false,
        "dark" => true,
        _ => s.dark_theme,
    }
}

/// How a glass is drawn with a theme, and the theme's colours as they are on it.
#[derive(Clone)]
pub struct Dress {
    pub look: Look,
    /// Its `panel` is the sheet with the page, and `edge` the line around that.
    pub palette: Palette,
    /// How round the sheet's corners are.
    pub round: f32,
    /// The open page's row, where all of the glass is Sharecrab's (`lens`).
    pub lens: Option<Pane>,
}

/// How strong a surface on the glass is. Between this and its own colour it goes with the opacity.
struct Lift {
    sheet: f32,
    edge: Color32,
    sep: Color32,
    hover: Color32,
    tile: Color32,
    tile_hover: Color32,
    field: Color32,
    button: Color32,
    button_hover: Color32,
}

const fn white(part: f32) -> Color32 {
    Color32::from_white_alpha((part * 255.0 + 0.5) as u8)
}

const fn black(part: f32) -> Color32 {
    Color32::from_black_alpha((part * 255.0 + 0.5) as u8)
}

/// The step in a theme from one surface to the next, as a thin layer of colour that makes the same step on
/// what it lies on: `part` of its strength. A colour that is far from the first is seen as itself.
fn step(from: Color32, to: Color32, part: f32) -> Color32 {
    let pairs = [(from.r(), to.r()), (from.g(), to.g()), (from.b(), to.b())].map(|(a, b)| (a as f32 / 255.0, b as f32 / 255.0));
    // (Next to white or black even a small step would need a strong layer.)
    let covers = pairs.iter().map(|(a, b)| if b > a { (b - a) / (1.0 - a).max(0.25) } else { (a - b) / a.max(0.25) }).fold(0.0, f32::max);
    let [r, g, b] = pairs.map(|(a, b)| if covers > 0.0 { ((a + (b - a) / covers) * 255.0).round() as u8 } else { 0 });
    let layer = Color32::from_rgba_unmultiplied(r, g, b, ((covers * part).min(0.8) * 255.0).round() as u8);
    layer.towards(to.gamma_multiply(0.75), ((apart(from, to) - 0.2) * 5.0).clamp(0.0, 1.0))
}

/// How far two colours are apart, 0 to 1.
fn apart(a: Color32, b: Color32) -> f32 {
    [a.r().abs_diff(b.r()), a.g().abs_diff(b.g()), a.b().abs_diff(b.b())].into_iter().max().unwrap_or(0) as f32 / 255.0
}

/// How much more colour there is in this than in the backgrounds and the text of Sharecrab's own themes,
/// which are nearly grey.
fn colourful(c: Color32) -> f32 {
    let c = [c.r(), c.g(), c.b()];
    ((c.iter().max().unwrap_or(&0) - c.iter().min().unwrap_or(&0)) as f32 / 255.0 - 0.1).max(0.0)
}

/// The weight of a row under the pointer in Sharecrab's own themes.
const fn hover_weight(dark: bool) -> Color32 {
    if dark { white(0.07) } else { black(0.045) }
}

impl Lift {
    /// The theme's own colours, quiet enough that the sheet stays one surface.
    fn on(p: &Palette) -> Lift {
        let over = |to: Color32, part: f32| step(p.panel, to, part);
        // (These lie on cards and dialogs too: as the page's colour they are still seen there.)
        let control = |c: Color32, part: f32| over(c, part).towards(c.gamma_multiply(0.75), (1.0 - apart(p.panel, c) * 20.0).max(0.0));
        if p.dark {
            // (Its dark edge would be lost on glass: only as far as it is another colour than the page.)
            let edge = white(0.09).towards(p.edge, apart(p.panel, p.edge));
            Lift {
                sheet: 0.45,
                edge,
                sep: over(p.sep, 1.1),
                hover: step(p.bg, p.hover, 0.82),
                tile: over(p.tile, 1.28),
                tile_hover: over(p.tile_hover, 0.88),
                field: control(p.field, 0.88),
                button: control(p.button, 0.63),
                button_hover: control(p.button_hover, 0.66),
            }
        } else {
            // (White on a white page would be no card and no button.)
            let own = |c: Color32, part: f32| c.gamma_multiply(part);
            Lift {
                sheet: 0.55,
                edge: over(p.edge, 0.6),
                sep: over(p.sep, 0.6),
                hover: step(p.bg, p.hover, 0.8),
                tile: own(p.tile, 0.50),
                tile_hover: own(p.tile_hover, 0.70),
                field: own(p.field, 0.60),
                button: own(p.button, 0.70),
                button_hover: own(p.button_hover, 0.85),
            }
        }
    }
}

/// How bright what is behind may be, at most, on dark glass; and where `LIMIT` cares for the text.
const DIM: f32 = 0.44;
const CLEARER_DIM: f32 = 0.8;
/// The most light behind the text of dark glass that is dimmed less than `DIM`.
pub const LIMIT: f32 = 0.139;
/// The least contrast of text. A little over the usual 4.5: the colours are rounded.
const READ: f32 = 4.54;
/// The corners of a window, as the desktop cuts them.
const WINDOW_ROUND: f32 = 8.0;
/// How far the light of the rim reaches into the window: only to its outermost pixels, for the text on it.
const WINDOW_GLOW: f32 = 4.0;
/// The most of a row that the bent edge of its lens takes, so that its text stays straight.
const LENS_EDGE: f32 = 12.0;
/// How much of a lens's shadow reaches the top of the text in the row below it.
const SHADOW_AT_TEXT: f32 = 0.55;

/// One surface of the glass: how it is drawn, and the darkest and the brightest it can get.
struct Ground {
    pane: Pane,
    ends: [Color32; 2],
}

/// The strongest colours there are, black and white first.
const STRONGEST: [[f32; 3]; 8] = [[0.0; 3], [1.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 0.0, 1.0]];

/// How much light a colour gives, as the glass counts it for its limit.
fn light_of(c: [f32; 3]) -> f32 {
    0.2126 * c[0] * c[0] + 0.7152 * c[1] * c[1] + 0.0722 * c[2] * c[2]
}

impl Ground {
    /// `colour`: how strong the colours behind get for each step of the glass's saturation.
    /// `share`: from as much as shows through while text can still be read (0) to solid (1).
    fn new(p: &Palette, base: Color32, colour: f32, g: &Glass, share: f32) -> Ground {
        let end = if p.dark { Color32::WHITE } else { Color32::BLACK };
        // A row under the pointer still has to be readable.
        let lifted = hover_weight(p.dark);
        let wanted = base.lerp_to_gamma(g.tint.unwrap_or(p.accent), g.strength as f32 / 100.0 * 0.8);
        // As much of the tint as text allows, and of a theme's own colour: solid glass is that colour.
        let least = if p.dark { Color32::BLACK } else { Color32::WHITE };
        let less = |from: Color32, to: Color32| (0..=100).map(move |i| from.lerp_to_gamma(to, i as f32 / 100.0));
        let clear = |c: &Color32| contrast(end, *c) >= 7.0;
        let itself = less(wanted, base).find(clear).unwrap_or(base);
        let tint = less(itself, least).find(clear).unwrap_or(least).lerp_to_gamma(itself, ((share - 0.9) * 10.0).max(0.0));
        // Text of a strong colour keeps some of it too: the glass is less clear for that.
        let ink = less(end.lerp_to_gamma(p.text, (colourful(p.text) * 2.0).min(1.0)), end).find(|c| contrast(*c, tint) >= 7.0).unwrap_or(end);
        let dimmer = |limit: f32| ((limit + 0.05) * contrast(ink, least) / contrast(end, least) - 0.05).max(0.0);
        let own = match g.kind {
            Kind::Layered => layered::pane(g, p.dark),
            Kind::Tone => Pane { brightness: if p.dark { DIM } else { 1.0 }, saturation: 1.0, ..Default::default() },
            kind => Pane {
                brightness: if !p.dark { 1.0 } else if kind == Kind::Around { CLEARER_DIM } else { DIM },
                saturation: colour * g.saturation as f32,
                even: g.even as f32 / 100.0,
                limit: if p.dark && kind == Kind::Around { LIMIT } else { 0.0 },
                ..Default::default()
            },
        };
        let grain = g.grain as f32 * 0.0007;
        // (Grain makes some spots brighter: the limit leaves room for it.)
        let glass = Pane { tint: [tint.r(), tint.g(), tint.b()].map(|v| v as f32 / 255.0), grain, limit: if own.limit > 0.0 { dimmer(own.limit) * (1.0 - 2.7 * grain) } else { 0.0 }, edge: 1.0, ..own };
        let ends = |cover: f32| ends_of(&Pane { cover, ..glass });
        // (Held back light already leaves that room.)
        let ink = if glass.limit > 0.0 { end } else { ink };
        // Found by halving: this is asked for each frame.
        let (mut low, mut least) = (0, 100);
        while low < least {
            let mid = (low + least) / 2;
            if ends(mid as f32 / 100.0).iter().all(|e| contrast(end, *e) >= if p.dark { 4.75 } else { 5.5 } && contrast(ink, lifted.on(*e)) >= READ) {
                least = mid;
            } else {
                low = mid + 1;
            }
        }
        let least = least as f32 / 100.0;
        let cover = least + (1.0 - least) * share;
        Ground { pane: Pane { cover, ..glass }, ends: ends(cover) }
    }
}

/// The strongest colours that a pane can get, with its grain.
fn strongest(pane: &Pane) -> Vec<Color32> {
    // (Where light is held back, a colour can have as much as is let through.)
    let held = |c: [f32; 3]| c.map(|v| v * (pane.limit / light_of(c)).sqrt().min(1.0));
    let more = STRONGEST[2..].iter().filter(|_| pane.limit > 0.0).map(|c| held(*c));
    STRONGEST.iter().map(|c| pane.over(*c)).chain(more).flat_map(|c| [solid(c, -pane.grain / 2.0), solid(c, pane.grain / 2.0)]).collect()
}

fn solid(c: [f32; 3], more: f32) -> Color32 {
    let [r, g, b] = c.map(|v| ((v + more) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The darkest and the brightest that a pane can get, with its grain.
fn ends_of(pane: &Pane) -> [Color32; 2] {
    // With its own brightness, nothing is darker than black or brighter than white.
    let behind = if pane.even == 0.0 && pane.limit == 0.0 && pane.range[3] == 0.0 { &STRONGEST[..2] } else { &STRONGEST };
    let grain = pane.grain / 2.0;
    let shown = |more: f32| behind.iter().map(move |c| solid(pane.over(*c), more));
    let bright = |c: &Color32| contrast(*c, Color32::BLACK);
    let by = |a: &Color32, b: &Color32| bright(a).total_cmp(&bright(b));
    let mut ends = [shown(-grain).min_by(by), shown(grain).max_by(by)].map(|c| c.unwrap_or(solid(pane.tint, 0.0)));
    // Between the strongest colours, some that are held back look a little brighter: at most as this grey.
    if pane.limit > 0.0 && behind.iter().any(|c| light_of(pane.over(*c)) > pane.limit * 0.99) {
        let grey = 1.055 * (pane.limit + 0.002).powf(1.0 / 2.4) - 0.055 + grain;
        ends[1] = Color32::from_gray((grey * 255.0).ceil() as u8);
    }
    // So do some that get an even brightness.
    if pane.even > 0.0 {
        ends = [ends[0].lerp_to_gamma(Color32::BLACK, 0.015), ends[1].lerp_to_gamma(Color32::WHITE, 0.015)];
    }
    ends
}

/// The lens under the open page's row: the window's glass, lighter and with a hint of the theme's accent and
/// of its chosen row, and an edge that is as much smaller as the row is. `None`: only a tone is drawn here.
fn lens(g: &Glass, p: &Palette, scale: f32, glass: &Pane, bent: Pane) -> Option<Pane> {
    if g.kind == Kind::Tone {
        return None;
    }
    let chosen = [p.hover.r(), p.hover.g(), p.hover.b()].map(|v| v as f32);
    let brightest = chosen.into_iter().fold(1.0, f32::max);
    let [red, green, blue] = chosen.map(|v| (v / brightest * 255.0) as u8);
    let chosen = Color32::WHITE.lerp_to_gamma(Color32::from_rgb(red, green, blue), (brightest / 32.0).min(1.0));
    // The stronger the chosen row's own colour is, the more of it and the less of the accent.
    let own = (colourful(p.hover) * 3.0).min(1.0);
    let light = Color32::WHITE.lerp_to_gamma(chosen, 0.5 + 0.4 * own).lerp_to_gamma(p.accent, if p.dark { 0.35 } else { 0.18 } * (1.0 - own));
    let light = [light.r(), light.g(), light.b()].map(|v| v as f32 / 255.0);
    let lighter = |part: f32| {
        let through = (1.0 - glass.cover) * (1.0 - part);
        // The brightness of the tint counts where it covers and where it makes all even.
        let (counted, counts) = ((1.0 - (1.0 - glass.cover) * (1.0 - glass.even)) * (1.0 - part), 1.0 - through * (1.0 - glass.even));
        Pane { tint: std::array::from_fn(|i| if counts > 0.0 { (glass.tint[i] * counted + light[i] * part) / counts } else { glass.tint[i] }), cover: 1.0 - through, ..bent }
    };
    let end = if p.dark { Color32::WHITE } else { Color32::BLACK };
    // As much of it as text allows.
    let most = if p.dark { 0.10 + 0.25 * own } else { 0.50 };
    let part = (0..10).map(|i| most * (1.0 - i as f32 / 10.0)).find(|part| ends_of(&lighter(*part)).iter().all(|e| contrast(end, *e) >= READ)).unwrap_or(0.0);
    Some(Pane {
        corners: g.corners as f32 * 0.56 * scale,
        edge: (g.edge as f32 * 0.38).min(LENS_EDGE) * scale,
        bend: (g.bend as f32 * 0.26).min(LENS_EDGE) * scale,
        glow: 6.0 * scale,
        rim: bent.rim.max(0.12),
        shadow: if p.dark { 0.25 } else { 0.10 },
        ..lighter(part)
    })
}

/// `dressed`, kept for the glasses and themes that are shown now: the window asks at each frame.
pub fn dress(g: &Glass, p: &Palette, scale: f32) -> Dress {
    type Kept = Vec<((Glass, Palette, f32), Dress)>;
    thread_local!(static KEPT: std::cell::RefCell<Kept> = const { std::cell::RefCell::new(Vec::new()) });
    let asked = (*g, *p, scale);
    KEPT.with_borrow_mut(|kept| {
        if let Some((_, dress)) = kept.iter().find(|(of, _)| *of == asked) {
            return dress.clone();
        }
        // (The window's, and a small picture of each glass in Settings.)
        if kept.len() > 60 {
            kept.remove(0);
        }
        kept.push((asked, dressed(g, p, scale)));
        kept[kept.len() - 1].1.clone()
    })
}

/// The window is one sheet of glass, bent at its own edge. The menu lies on it as it is, and the page on
/// a quiet sheet with light cards. `scale`: the window's, 1 at 100 %.
fn dressed(g: &Glass, p: &Palette, scale: f32) -> Dress {
    // Light text needs dark glass, whichever look the theme calls it.
    let own_dark = p.dark;
    let p = &Palette { dark: contrast(p.text, Color32::BLACK) > contrast(p.window, Color32::BLACK), ..*p };
    let layered = g.kind == Kind::Layered;
    // Layered glass is never solid: only a tint of one's own covers what is behind.
    let share = if layered { g.strength as f32 / 200.0 } else { g.opacity as f32 / 100.0 };
    // The sheet covers some of it too, and all is solid at 100 %.
    let deep = share.powf(2.4);
    // A strongly coloured menu keeps some of its colour.
    let Ground { pane, ends } = Ground::new(p, p.bg, 0.038, g, 1.0 - (1.0 - deep) * (1.0 - (colourful(p.bg) * 1.8).min(0.6)));
    let bent = if layered {
        layered::bent(g, p.dark, scale, pane)
    } else {
        Pane { edge: g.edge as f32 * scale, bend: g.bend as f32 * scale, rim: g.rim as f32 / if p.dark { 50.0 } else { 42.0 }, sharp: if g.even == 0 { 0.1 } else { 0.0 }, ..pane }
    };
    let lens = lens(g, p, scale, &pane, bent);
    let blur = (g.blur as f32 / 20.0 + scale.log2()).clamp(0.0, 5.0);
    let (blur, clearer) = if layered { layered::blurs(g, p.dark, scale) } else { (blur, halved_once(blur)) };
    let look = Look { blur, clearer, panes: vec![Pane { corners: WINDOW_ROUND * scale, glow: WINDOW_GLOW * scale, ..bent }] };

    let lift = Lift::on(p);
    let mut on = Palette { dark: own_dark, ..*p };
    on.panel = p.panel.gamma_multiply(lift.sheet + (1.0 - lift.sheet) * deep);
    for (c, light) in [
        (&mut on.edge, lift.edge),
        (&mut on.sep, lift.sep),
        (&mut on.hover, lift.hover),
        (&mut on.tile, lift.tile),
        (&mut on.tile_hover, lift.tile_hover),
        (&mut on.field, lift.field),
        (&mut on.button, lift.button),
        (&mut on.button_hover, lift.button_hover),
    ] {
        *c = light.towards(*c, deep);
    }
    let end = if p.dark { Color32::WHITE } else { Color32::BLACK };
    // Under a colour, glass of the same colour can get brighter than its brightest end does. (What lies
    // between the strongest colours can be a little stronger still.)
    let mut ends = ends.to_vec();
    ends.extend(strongest(&pane).iter().map(|c| c.lerp_to_gamma(end, 0.02)));
    // Of a strong colour only as much as text allows on all that it can lie on.
    let fit = |c: Color32, on: &[Color32]| {
        let on: Vec<Color32> = on.iter().copied().filter(|u| contrast(end, *u) >= READ).collect();
        (0..20).map(|i| c.gamma_multiply(1.0 - i as f32 / 20.0)).find(|c| on.iter().all(|u| contrast(end, c.on(*u)) >= READ)).unwrap_or(Color32::TRANSPARENT)
    };
    // The row below a lens lies in its shadow, on the glass and in the list of Settings.
    let shade = lens.map_or(0.0, |l| l.shadow * SHADOW_AT_TEXT);
    let shaded: Vec<Color32> = ends.iter().map(|e| e.lerp_to_gamma(Color32::BLACK, shade)).collect();
    let open = lens.iter().flat_map(ends_of).collect();
    on.panel = fit(on.panel, &[ends.clone(), shaded.clone(), open].concat());
    let laid = |on: Color32, under: &[Color32]| -> Vec<Color32> { under.iter().map(|e| on.on(*e)).collect() };
    let sheets = laid(on.panel, &ends);
    // (A tile can lie on a card, which is a tile too.)
    on.tile = fit(on.tile, &sheets);
    on.tile = fit(on.tile, &laid(on.tile, &sheets));
    let tiles = laid(on.tile, &sheets);
    let inner = laid(on.tile, &tiles);
    let mut beds = [sheets, tiles, inner].concat();
    beds.push(p.window);
    for c in [&mut on.tile_hover, &mut on.field, &mut on.button, &mut on.button_hover] {
        *c = fit(*c, &beds);
    }
    on.hover = fit(on.hover, &[beds.clone(), ends.clone(), shaded.clone(), laid(on.panel, &shaded)].concat());
    // Menus and dialogs stay solid. (Their rows are the page's too.)
    let mut under = beds.clone();
    under.extend([on.tile_hover, on.hover, on.field, on.button].iter().flat_map(|c| laid(*c, &beds)));
    // Beside the sheet lie only ordinary text and marks: the menu's icons and arrows, and the bar of the
    // open page. A mark can be told from what is under it at a contrast of 3. (A button
    // under the pointer has only ordinary text too.)
    let pressed = laid(on.button_hover, &beds);
    let mut bare: Vec<Color32> = ends.iter().flat_map(|e| [*e, on.hover.on(*e)]).collect();
    bare.extend(shaded.into_iter().flat_map(|e| [e, on.panel.on(e)]).flat_map(|e| [e, on.hover.on(e)]));
    // The lens lies under the sheet in the list of Settings.
    bare.extend(lens.iter().flat_map(ends_of).flat_map(|e| [e, on.panel.on(e)]));
    // What can be read already keeps its colour.
    let over = |c: Color32, least: f32, under: &[Color32]| if under.iter().all(|u| contrast(c, *u) >= least) { c } else { p.clear_over(c, least + 0.05, under) };
    let clear = |c: Color32| over(over(c, READ, &under), 3.0, &bare);
    let plain: Vec<Color32> = bare.iter().copied().chain(pressed).collect();
    on.text = over(clear(p.text), READ, &plain);
    on.weak = clear(p.weak);
    on.accent = clear(p.accent);
    on.red = clear(p.red);
    on.green = clear(p.green);
    on.solid = clear(p.solid);
    on.icons = p.icons.map(clear);
    Dress { look, palette: on, round: g.corners as f32 / 2.0, lens }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::{palette, themes, Theme};

    fn colour(c: [f32; 3]) -> Color32 {
        let c = c.map(|v| (v * 255.0).round() as u8);
        Color32::from_rgb(c[0], c[1], c[2])
    }

    /// What a pane makes of something black and something white behind it.
    fn shown(pane: &Pane) -> [Color32; 2] {
        [0.0, 1.0].map(|v| colour(pane.over([v; 3])))
    }

    #[test]
    fn a_tone_can_be_one_colour() {
        for (dark, g) in [(true, STANDARD), (false, STANDARD), (true, READY[2].2), (false, Glass { opacity: 0, ..STANDARD })] {
            let pane = dress(&g.tone(), &palette(dark, 0), 1.0).look.panes[0];
            let [r, g, b, covers] = pane.flat();
            for c in STRONGEST {
                let flat: [f32; 3] = std::array::from_fn(|i| c[i] * (1.0 - covers) + [r, g, b][i] * covers);
                assert!(flat.iter().zip(pane.over(c)).all(|(a, b)| (a - b).abs() < 0.002), "{dark} {c:?}");
            }
        }
    }

    /// What a pane makes of all kinds of colours, with its grain.
    fn all(pane: &Pane) -> Vec<Color32> {
        let steps = if pane.even > 0.0 || pane.limit != 0.0 { 5 } else { 2 };
        let at = |i: usize| i as f32 / (steps - 1) as f32;
        (0..steps * steps * steps).map(|i| pane.over([at(i % steps), at(i / steps % steps), at(i / steps / steps)])).flat_map(|c| [-0.5, 0.5].map(|g| colour(c.map(|v| v + pane.grain * g)))).collect()
    }

    /// The darkest and the brightest of these.
    fn ends(pane: &Pane) -> [Color32; 2] {
        let by = |a: &Color32, b: &Color32| contrast(*a, Color32::BLACK).total_cmp(&contrast(*b, Color32::BLACK));
        [all(pane).into_iter().min_by(by).unwrap(), all(pane).into_iter().max_by(by).unwrap()]
    }

    #[test]
    fn everything_can_be_read_on_every_glass() {
        let extreme = |opacity, tint| Glass { opacity, tint: Some(tint), strength: 100, ..STANDARD };
        let yellow = Color32::from_rgb(255, 240, 0);
        let navy = Color32::from_rgb(0, 0, 90);
        let mut glasses: Vec<Glass> = READY.iter().map(|r| r.2).chain(READY.iter().map(|r| r.2.tone())).chain([0, 20, 70, 100].into_iter().flat_map(|o| [extreme(o, yellow).tone(), extreme(o, navy).tone()])).collect();
        // The ends and the middle of all that can be set.
        for (kind, _) in Kind::IDS {
            for i in 0..3 * 3 * 3 * 2 * 2 {
                let [opacity, even, tint, saturation, grain] = [i % 3, i / 3 % 3, i / 9 % 3, i / 27 % 2 * 2, i / 54 * 2].map(|v| v * 50);
                let (tint, strength) = [(None, 0), (Some(yellow), 100), (Some(navy), 60)][tint as usize / 50];
                glasses.push(Glass { kind, opacity, even, tint, strength, saturation, grain, ..STANDARD });
            }
        }
        for (i, t) in themes().iter().enumerate() {
            for dark in [true, false] {
                glasses.iter().for_each(|g| can_be_read(&t.name, &palette(dark, i), g));
            }
        }
    }

    /// Everything that can lie on this glass, with a theme whose own dialogs can be read.
    fn can_be_read(name: &str, own: &Palette, g: &Glass) {
        let (d, dark) = (dress(g, own, 1.0), own.dark);
        let p = d.palette;
        let ok = |what: &str, c: Color32, under: Color32, least: f32| {
            let is = contrast(c, under);
            assert!(is >= least, "{name} {dark} {g:?}: {what} {is:.2}");
        };
        let laid = |c: Color32, on: &[Color32]| -> Vec<Color32> { on.iter().map(|u| c.on(*u)).collect() };
        // With text of one kind, the darkest and the brightest of all that can lie under it count.
        let bright = |c: Color32| 0.2126 * light(c.r()) + 0.7152 * light(c.g()) + 0.0722 * light(c.b());
        let worst = |of: &[Color32]| [of.iter().min_by(|a, b| bright(**a).total_cmp(&bright(**b))), of.iter().max_by(|a, b| bright(**a).total_cmp(&bright(**b)))].map(|c| *c.unwrap());
        let glass = all(&d.look.panes[0]);
        let sheet = laid(p.panel, &glass);
        let tile = laid(p.tile, &sheet);
        for on in [laid(p.tile, &tile), sheet, tile, vec![p.window]] {
            for under in [p.tile_hover, p.hover, p.field, p.button].map(|c| laid(c, &on)).iter().chain([&on]).flat_map(|u| worst(u)) {
                for (what, c) in [("text", p.text), ("small text", p.weak), ("accent", p.accent), ("red", p.red), ("green", p.green), ("icon", p.solid), ("first icon", p.icons[0]), ("last icon", p.icons[16])] {
                    ok(what, c, under, 4.5);
                }
            }
            worst(&laid(p.button_hover, &on)).into_iter().for_each(|under| ok("text of a button", p.text, under, 4.5));
        }
        let shade = d.lens.map_or(0.0, |l| l.shadow * SHADOW_AT_TEXT);
        let below: Vec<Color32> = glass.iter().map(|e| e.lerp_to_gamma(Color32::BLACK, shade)).collect();
        let lens: Vec<Color32> = d.lens.iter().flat_map(all).collect();
        for on in [glass, below].iter().flat_map(|b| [b.clone(), laid(p.panel, b)]).flat_map(|b| [laid(p.hover, &b), b]).chain([laid(p.panel, &lens), lens]).filter(|b| !b.is_empty()) {
            for under in worst(&on) {
                ok("menu text", p.text, under, 4.5);
                ok("menu arrow", p.weak, under, 2.95);
                p.icons.into_iter().chain([p.solid]).for_each(|c| ok("menu icon", c, under, 2.95));
            }
        }
    }

    /// How much light a part of a colour gives.
    fn light(v: u8) -> f32 {
        static ALL: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| std::array::from_fn(|v| (contrast(Color32::from_gray(v as u8), Color32::BLACK) - 1.0) * 0.05));
        ALL[v as usize]
    }

    /// Where a theme's colour is seen on the glass.
    fn place(key: &str, d: &Dress) -> Vec<Color32> {
        let (p, ends) = (&d.palette, ends(&d.look.panes[0]));
        let sheet = ends.map(|e| p.panel.on(e));
        match key {
            "bg" => ends.to_vec(),
            "panel" => sheet.to_vec(),
            "hover" => ends.map(|e| p.hover.on(e)).into_iter().chain(d.lens.iter().flat_map(super::ends_of)).collect(),
            "text" | "weak" | "accent" | "window" => vec![p.colour(key)],
            _ => sheet.map(|s| p.colour(key).on(s)).to_vec(),
        }
    }

    #[test]
    fn every_colour_of_a_theme_shows_on_every_glass() {
        let own = Glass { opacity: 55, tint: Some(Color32::from_rgb(120, 60, 255)), strength: 50, ..STANDARD };
        let layered = Glass { kind: Kind::Layered, ..own };
        let glasses: Vec<Glass> = READY.iter().map(|r| r.2).chain(READY.iter().map(|r| r.2.tone())).chain([own, layered]).collect();
        for theme in [0, crate::icons::find_theme("peacock"), crate::icons::find_theme("silver")] {
            let file = themes()[theme].to_file("Strong");
            for (dark, look) in [(true, "dark"), (false, "light")] {
                // Two strong colours that this look's text can be read on, or that can be read on it.
                let strong = |key: &str| match (dark, ["text", "weak", "accent"].contains(&key)) {
                    (true, false) | (false, true) => ["#8a0014", "#00308a"],
                    (true, true) | (false, false) => ["#ffb0a0", "#90e0ff"],
                };
                let with = |change: &dyn Fn(&mut serde_json::Value)| {
                    let mut f = file.clone();
                    change(&mut f[look]);
                    Theme::parse(&f, true).unwrap().look(dark)
                };
                // All of them at once can be read too.
                let all = with(&|l| crate::icons::LOOK_COLOURS.iter().enumerate().for_each(|(n, (key, _))| l[key] = strong(key)[n % 2].into()));
                for g in &glasses {
                    can_be_read("all", &all, g);
                    for (key, _) in crate::icons::LOOK_COLOURS {
                        let [a, b] = strong(key).map(|c| {
                            let own = with(&|l| l[key] = c.into());
                            can_be_read(key, &own, g);
                            place(key, &dress(g, &own, 1.0))
                        });
                        let most = a.iter().zip(&b).map(|(a, b)| apart(*a, *b)).fold(0.0, f32::max);
                        assert!(most >= 0.04, "{theme} {dark} {key} {most:.3} {g:?}");
                    }
                    for n in 0..5 {
                        let [a, b] = strong("text").map(|c| dress(g, &with(&|l| l["icons"][n] = c.into()), 1.0).palette.icons[n * 4]);
                        assert!(apart(a, b) >= 0.04, "{theme} {dark} icon {n} {g:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn unusual_themes_can_be_read_too() {
        let classic = || themes()[crate::icons::find_theme("classic")].to_file("Unusual");
        let dark = |changes: &[(&str, &str)]| {
            let mut f = classic();
            changes.iter().for_each(|(key, c)| f["dark"][*key] = (*c).into());
            Theme::parse(&f, true).unwrap().look(true)
        };
        let mut turned = classic();
        (turned["dark"], turned["light"]) = (turned["light"].take(), turned["dark"].take());
        let turned = Theme::parse(&turned, true).unwrap();
        let light_cards = dark(&[("tile", "#484848"), ("weak", "#e0e0e0"), ("accent", "#e0e0ff")]);
        let all = [light_cards, dark(&[("panel", "#3a1020")]), dark(&[("tile", "#234234")]), dark(&[("hover", "#000000")]), turned.look(true), turned.look(false)];
        for (n, own) in all.iter().enumerate() {
            READY.iter().flat_map(|r| [r.2, r.2.tone(), Glass { opacity: 100, ..r.2 }]).for_each(|g| can_be_read(&n.to_string(), own, &g));
        }
        // A button of the page's colour is still seen in a dialog.
        let own = dark(&[("button", "#272727"), ("panel", "#272727"), ("window", "#101010")]);
        assert!(READY.iter().all(|r| apart(dress(&r.2, &own, 1.0).palette.button.on(own.window), own.window) > 0.04));
    }

    #[test]
    fn a_small_change_of_a_colour_is_a_small_change_of_the_glass() {
        for (dark, look) in [(true, "dark"), (false, "light")] {
            let file = themes()[crate::icons::find_theme("peacock")].to_file("Slider");
            for (key, _) in crate::icons::LOOK_COLOURS {
                for r in READY {
                    let mut last: Option<Pane> = None;
                    for v in 0..=255 {
                        let mut f = file.clone();
                        let base = f[look][key].as_str().unwrap().to_string();
                        f[look][key] = format!("#{v:02x}{}", &base[3..]).into();
                        let pane = dressed(&r.2, &Theme::parse(&f, true).unwrap().look(dark), 1.0).look.panes[0];
                        if let Some(last) = last.replace(pane) {
                            assert!((pane.cover - last.cover).abs() < 0.08, "{} {look} {key} {v}: {} {}", r.0, last.cover, pane.cover);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn grain_does_not_make_it_solid() {
        for g in READY.map(|r| r.2) {
            let cover = |grain| dress(&Glass { grain, ..g }, &palette(true, 0), 1.0).look.panes[0].cover;
            assert!((1..=100).all(|n| cover(n) - cover(n - 1) < 0.03), "{g:?}");
        }
    }

    #[test]
    fn the_opacity_goes_from_as_clear_as_can_be_read_to_solid() {
        for dark in [true, false] {
            let own = palette(dark, 0);
            let at = |opacity| dress(&Glass { opacity, ..STANDARD }, &own, 1.0);
            let covers: Vec<[f32; 2]> = (0..=100).map(|o| at(o)).map(|d| [d.look.panes[0].cover, d.palette.panel.a() as f32 / 255.0]).collect();
            assert!(covers.windows(2).all(|c| c[0][0] <= c[1][0] && c[0][1] <= c[1][1]) && covers[0][0] < 0.6 && covers[0][1] < 0.6);
            let solid = at(100);
            assert_eq!(covers[100], [1.0, 1.0]);
            assert_eq!(shown(&solid.look.panes[0]), [own.bg; 2]);
            let p = solid.palette;
            assert!([(p.panel, own.panel), (p.tile, own.tile), (p.field, own.field), (p.button, own.button), (p.hover, own.hover), (p.edge, own.edge), (p.text, own.text), (p.weak, own.weak)].iter().all(|(is, was)| is == was));
        }
    }

    #[test]
    fn glass_files() {
        let g = Glass { blur: 5, tint: Some(Color32::from_rgb(1, 2, 3)), corners: 30, ..STANDARD };
        for g in [g].into_iter().chain(READY.map(|r| r.2)) {
            assert_eq!(Glass::of_file(&g.to_file("x")), Some(g));
        }
        assert_eq!(Glass::of_file(&json!({ "name": "a theme" })), None);
        // What is missing, wrong or too much.
        assert_eq!(Glass::of_file(&json!({ "glass": {} })), Some(STANDARD));
        let odd = Glass::of_file(&json!({ "glass": { "blur": -7, "opacity": 1e9, "bend": "much", "corners": 99, "tint": "nothing", "kind": "odd" } })).unwrap();
        assert_eq!(odd, Glass { blur: 0, opacity: 100, corners: ROUNDEST, ..STANDARD });
        // The example in the guide.
        let example = include_str!("../../docs/themes.md").split("```json").nth(2).and_then(|s| s.split("```").next()).unwrap();
        let example = Glass::of_file(&serde_json::from_str(example).unwrap()).unwrap();
        assert_eq!(example, Glass { tint: Some(Color32::from_rgb(0x1a, 0x2b, 0x3c)), strength: 20, ..STANDARD });
        // The settings: a ready-made one, as solid as it was made or as chosen; Standard for what can't be read.
        let mut s = Settings { glass_kind: "clear".into(), ..Default::default() };
        assert_eq!(in_use(&s), READY[1].2);
        s.glass_solid = Some(70);
        assert_eq!(in_use(&s), Glass { opacity: 70, ..READY[1].2 });
        s.glass_kind = OWN.into();
        assert_eq!(in_use(&s), STANDARD);
        s.own_glass = g.to_file("x").to_string();
        assert_eq!(in_use(&s), g);
        assert!(!s.glass && dark(&s) == s.dark_theme);
        s.glass_tone = "light".into();
        assert!(!dark(&s));
    }
}
