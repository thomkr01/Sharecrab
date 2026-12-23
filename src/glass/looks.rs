//! What a glass is like, and the colours of what lies on it.

use super::layered;
use super::{halved_once, Look, Pane};
use crate::icons::{contrast, geo::Color32, Palette};
use crate::settings::Settings;
use serde_json::{json, Value};

/// How the numbers of a glass are used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The menu is a bent pane on a flat page.
    Plain,
    /// The bend goes around the whole window, and dark glass dims little but what is too bright for text.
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
    ("hyperglass", "HyperGlass style", Glass { kind: Kind::Around, blur: 49, opacity: 10, bend: 77, rim: 12, corners: 8, saturation: 75, edge: 44, ..STANDARD }),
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
pub struct Dress {
    pub look: Look,
    pub palette: Palette,
}

/// How bright what is behind may be, at most, on dark glass; and where `LIMIT` cares for the text.
const DIM: f32 = 0.44;
const CLEARER_DIM: f32 = 0.8;
/// The most light behind the text of dark glass that is dimmed less than `DIM`.
pub const LIMIT: f32 = 0.139;
/// Space around the menu's pane, and how wide the pane is.
pub const MENU_GAP: f32 = 8.0;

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
        let wanted = base.lerp_to_gamma(g.tint.unwrap_or(p.accent), g.strength as f32 / 100.0 * 0.8);
        // As much of the tint as text allows.
        let tint = (0..=20).map(|i| wanted.lerp_to_gamma(base, i as f32 / 20.0)).find(|c| contrast(end, *c) >= 7.0).unwrap_or(base);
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
        let glass = Pane { tint: [tint.r(), tint.g(), tint.b()].map(|v| v as f32 / 255.0), grain: g.grain as f32 * 0.0007, edge: 1.0, ..own };
        // With its own brightness, nothing is darker than black or brighter than white.
        let behind = if g.even == 0 && matches!(g.kind, Kind::Plain | Kind::Tone) { &STRONGEST[..2] } else { &STRONGEST };
        let ends = |cover: f32| {
            let pane = Pane { cover, ..glass };
            let grain = pane.grain / 2.0;
            let shown = |more: f32| behind.iter().map(move |c| pane.over(*c).map(|v| ((v + more) * 255.0).round() as u8)).map(|c| Color32::from_rgb(c[0], c[1], c[2]));
            let bright = |c: &Color32| contrast(*c, Color32::BLACK);
            let by = |a: &Color32, b: &Color32| bright(a).total_cmp(&bright(b));
            let mut ends = [shown(-grain).min_by(by), shown(grain).max_by(by)].map(|c| c.unwrap_or(tint));
            // Between the strongest colours, some that are held back look a little brighter: at most as this grey.
            if pane.limit > 0.0 && behind.iter().any(|c| light_of(pane.over(*c)) > pane.limit * 0.99) {
                let grey = 1.055 * (pane.limit + 0.002).powf(1.0 / 2.4) - 0.055 + grain;
                ends[1] = Color32::from_gray((grey * 255.0).ceil() as u8);
            }
            ends
        };
        // Found by halving: this is asked for each frame.
        let (mut low, mut least) = (0, 100);
        while low < least {
            let mid = (low + least) / 2;
            if ends(mid as f32 / 100.0).iter().all(|e| contrast(end, *e) >= if p.dark { 4.75 } else { 5.5 }) {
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

/// `scale`: the window's, 1 at 100 %.
pub fn dress(g: &Glass, p: &Palette, menu_width: f32, scale: f32) -> Dress {
    let layered = g.kind == Kind::Layered;
    // Layered glass is never solid: only a tint of one's own covers what is behind.
    let share = if layered { g.strength as f32 / 200.0 } else { g.opacity as f32 / 100.0 };
    // The menu lets more through, and both are solid at 100 %.
    let deep = share.powf(2.4);
    let mut page = Ground::new(p, p.panel, 0.03, g, share);
    // (A tone lies on the whole window, so the menu's pane is the same.)
    let mut menu = if g.kind == Kind::Tone { Ground { ..page } } else { Ground::new(p, p.bg, 0.038, g, deep) };
    let bent = Pane {
        corners: g.corners as f32 * scale,
        edge: g.edge as f32 * scale,
        // Not up to the text, however wide the edge is.
        glow: g.edge.min(STANDARD.edge) as f32 * scale,
        bend: g.bend as f32 * scale,
        rim: g.rim as f32 / if p.dark { 50.0 } else { 42.0 },
        sharp: if g.even == 0 { 0.1 } else { 0.0 },
        shadow: if p.dark { 0.35 } else { 0.18 },
        ..menu.pane
    };
    let mut look = Look {
        blur: (g.blur as f32 / 20.0 + scale.log2()).clamp(0.0, 5.0),
        clearer: 0.0,
        panes: vec![page.pane, Pane { area: [MENU_GAP * scale, MENU_GAP * scale, menu_width * scale, -MENU_GAP * scale], ..if layered { layered::bent(g, p.dark, scale, menu.pane) } else { bent } }],
    };
    if layered {
        (look.blur, look.clearer) = layered::blurs(g, p.dark, scale);
    } else {
        look.clearer = halved_once(look.blur);
    }
    if g.kind == Kind::Around {
        // (The light of the rim stays on the outermost pixels: there is text on the page.)
        look.panes[0] = Pane { corners: bent.corners, edge: bent.edge, bend: bent.bend, rim: bent.rim, glow: 4.0 * scale, ..look.panes[0] };
    }

    // What the ends don't have: the pane's shadow on the page beside it, and the light inside its rim.
    if p.dark {
        menu.ends[1] = menu.ends[1].lerp_to_gamma(Color32::WHITE, look.panes[1].rim * 0.05);
    } else {
        page.ends[0] = page.ends[0].lerp_to_gamma(Color32::BLACK, look.panes[1].shadow * 0.25);
    }

    // Cards let some of the glass through.
    let card = 0.5 + 0.5 * deep;
    let mut on = *p;
    let (hover, more) = ((card - 0.1).max(0.0), (card + 0.12).min(1.0));
    let mut under = page.ends.to_vec();
    for e in page.ends {
        let tile = e.lerp_to_gamma(p.tile, card);
        under.extend([tile, e.lerp_to_gamma(p.tile_hover, more), e.lerp_to_gamma(p.field, more), e.lerp_to_gamma(p.button, more), tile.lerp_to_gamma(p.field, more), tile.lerp_to_gamma(p.button, more)]);
    }
    under.extend(page.ends.map(|e| e.lerp_to_gamma(p.hover, hover)));
    // Menus and dialogs stay solid.
    under.extend([p.window, p.field, p.button, p.tile, p.hover]);
    for (c, part) in [(&mut on.tile, card), (&mut on.tile_hover, more), (&mut on.hover, hover), (&mut on.field, more), (&mut on.button, more)] {
        *c = c.gamma_multiply(part);
    }
    // On the menu's pane lie only ordinary text and marks: its icons, arrows and the bar of the open
    // page. A mark can be told from what is under it at a contrast of 3.
    let menu: Vec<Color32> = menu.ends.iter().flat_map(|e| [*e, e.lerp_to_gamma(p.hover, hover)]).collect();
    // What can be read already keeps its colour.
    let over = |c: Color32, least: f32, under: &[Color32]| if under.iter().all(|u| contrast(c, *u) >= least) { c } else { p.clear_over(c, least + 0.05, under) };
    let clear = |c: Color32| over(over(c, 4.54, &under), 3.0, &menu);
    on.text = over(clear(p.text), 4.54, &menu);
    on.weak = clear(p.weak);
    on.accent = clear(p.accent);
    on.red = clear(p.red);
    on.green = clear(p.green);
    on.solid = clear(p.solid);
    on.icons = p.icons.map(clear);
    Dress { look, palette: on }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::{palette, themes};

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
            let pane = dress(&g.tone(), &palette(dark, 0), 214.0, 1.0).look.panes[0];
            let [r, g, b, covers] = pane.flat();
            for c in STRONGEST {
                let flat: [f32; 3] = std::array::from_fn(|i| c[i] * (1.0 - covers) + [r, g, b][i] * covers);
                assert!(flat.iter().zip(pane.over(c)).all(|(a, b)| (a - b).abs() < 0.002), "{dark} {c:?}");
            }
        }
    }

    /// The darkest and the brightest that a pane makes of all kinds of colours, with its grain.
    fn ends(pane: &Pane) -> [Color32; 2] {
        let steps = if pane.even > 0.0 || pane.limit != 0.0 { 5 } else { 2 };
        let at = |i: usize| i as f32 / (steps - 1) as f32;
        let all = |more: f32| (0..steps * steps * steps).map(move |i| colour(pane.over([at(i % steps), at(i / steps % steps), at(i / steps / steps)]).map(|v| v + more)));
        let by = |a: &Color32, b: &Color32| contrast(*a, Color32::BLACK).total_cmp(&contrast(*b, Color32::BLACK));
        [all(-pane.grain / 2.0).min_by(by).unwrap(), all(pane.grain / 2.0).max_by(by).unwrap()]
    }

    #[test]
    fn everything_can_be_read_on_every_glass() {
        let extreme = |opacity, tint| Glass { opacity, tint: Some(tint), strength: 100, ..STANDARD };
        let yellow = Color32::from_rgb(255, 240, 0);
        let navy = Color32::from_rgb(0, 0, 90);
        let glasses: Vec<Glass> = READY.iter().map(|r| r.2).chain(READY.iter().map(|r| r.2.tone())).chain([0, 20, 70, 100].into_iter().flat_map(|o| [extreme(o, yellow).tone(), extreme(o, navy).tone(), extreme(o, yellow), extreme(o, navy), Glass { opacity: o, ..STANDARD }, Glass { even: 60, ..extreme(o, yellow) }, Glass { even: 100, grain: 100, ..extreme(o, navy) }, Glass { opacity: o, ..READY[4].2 }, Glass { opacity: o, saturation: 100, edge: WIDEST, ..READY[5].2 }, Glass { opacity: o, ..READY[6].2 }, Glass { opacity: o, saturation: 100, grain: 100, strength: 50, tint: Some(yellow), ..READY[6].2 }])).collect();
        for (i, t) in themes().iter().enumerate() {
            for dark in [true, false] {
                let own = palette(dark, i);
                for g in &glasses {
                    let d = dress(g, &own, 214.0, 1.0);
                    let p = d.palette;
                    let ok = |what: &str, c: Color32, under: Color32, least: f32| {
                        let is = contrast(c, under);
                        assert!(is >= least, "{} {dark} {g:?}: {what} {is:.2}", t.name);
                    };
                    let over = |under: Color32, c: Color32| {
                        let [r, g, b, a] = c.to_srgba_unmultiplied();
                        under.lerp_to_gamma(Color32::from_rgb(r, g, b), a as f32 / 255.0)
                    };
                    for e in ends(&d.look.panes[0]) {
                        for under in [e, over(e, p.tile), over(e, p.tile_hover), over(e, p.hover), over(over(e, p.tile), p.field), over(over(e, p.tile), p.button), p.window] {
                            for (what, c) in [("text", p.text), ("small text", p.weak), ("accent", p.accent), ("red", p.red), ("green", p.green), ("icon", p.solid), ("first icon", p.icons[0]), ("last icon", p.icons[16])] {
                                ok(what, c, under, 4.5);
                            }
                        }
                    }
                    assert!(d.look.panes[1].glow <= 26.0);
                    for e in ends(&d.look.panes[1]) {
                        for under in [e, over(e, p.hover)] {
                            ok("menu text", p.text, under, 4.5);
                            ok("menu arrow", p.weak, under, 2.95);
                            p.icons.into_iter().chain([p.solid]).for_each(|c| ok("menu icon", c, under, 2.95));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn grain_does_not_make_it_solid() {
        for g in READY.map(|r| r.2) {
            let cover = |grain| dress(&Glass { grain, ..g }, &palette(true, 0), 214.0, 1.0).look.panes[0].cover;
            assert!((1..=100).all(|n| cover(n) - cover(n - 1) < 0.03), "{g:?}");
        }
    }

    #[test]
    fn the_opacity_goes_from_as_clear_as_can_be_read_to_solid() {
        for dark in [true, false] {
            let own = palette(dark, 0);
            let at = |opacity| dress(&Glass { opacity, ..STANDARD }, &own, 214.0, 1.0);
            let covers: Vec<[f32; 2]> = (0..=100).map(|o| at(o)).map(|d| [d.look.panes[0].cover, d.look.panes[1].cover]).collect();
            assert!(covers.windows(2).all(|c| c[0][0] < c[1][0] && c[0][1] <= c[1][1]) && covers[0][0] < 0.6);
            let solid = at(100);
            assert_eq!(covers[100], [1.0, 1.0]);
            assert_eq!(shown(&solid.look.panes[0]), [own.panel; 2]);
            assert_eq!(shown(&solid.look.panes[1]), [own.bg; 2]);
            assert!(solid.palette.tile == own.tile && solid.palette.text == own.text && solid.palette.weak == own.weak);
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
