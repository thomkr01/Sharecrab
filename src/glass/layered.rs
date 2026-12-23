//! Layered glass: a wide blur gives the tone, and the details of a clearer picture lie on it, bright
//! ones on light glass and dark ones on dark glass. Its values are measured, so that they belong
//! together. (Where they come from: CREDITS.md.)

use super::looks::{Glass, Kind, LIMIT};
use super::Pane;

/// The marked places along the opacity. It can stand anywhere between them too.
pub const MARKS: [(u32, &str); 3] = [(0, "Clear"), (50, "Middle"), (100, "Tinted")];

/// As it was measured: one's own copy goes up and down from these numbers.
pub const GLASS: Glass = Glass { kind: Kind::Layered, blur: 58, opacity: 100, tint: None, strength: 0, bend: 34, rim: 50, corners: 16, even: 0, grain: 0, saturation: 50, edge: 21 };

/// The tones at one place along the opacity.
#[derive(Clone, Copy)]
struct Place {
    /// How wide the two blurs are (standard deviation, in pixels at 100 %).
    blurs: [f32; 2],
    saturation: f32,
    range: [f32; 4],
    detail: [f32; 4],
}

const DARK_CLEAR: Place = Place { blurs: [18.0, 0.3], saturation: 1.31, range: [0.125, 1.119, 0.35, 1.0], detail: [1.0, 0.336, -1.0, -0.4] };
/// Evenly along the opacity. (The curve of the dark range is that of a large pane.)
const DARK: [Place; 3] = [
    DARK_CLEAR,
    Place { detail: [0.514, 0.05, -1.0, -0.4], ..DARK_CLEAR },
    Place { saturation: 0.65, range: [0.125, 0.62, 0.35, 1.0], detail: [0.0, 0.0, -1.0, -0.19], ..DARK_CLEAR },
];
const LIGHT_MIDDLE: Place = Place { blurs: [14.0, 4.8], saturation: 0.96, range: [0.551, 0.946, 0.988, 1.0], detail: [0.435, 0.0, 1.0, -0.13] };
/// Only the middle was measured. The ends change from there as those of the dark glass do: all the
/// details, or none of them with half the range and half the colour.
const LIGHT: [Place; 3] = [
    Place { blurs: [14.0, 0.3], detail: [1.0, 0.336, 1.0, -0.13], ..LIGHT_MIDDLE },
    LIGHT_MIDDLE,
    Place { saturation: 0.48, range: [0.749, 0.946, 0.988, 1.0], detail: [0.0, 0.0, 1.0, -0.06], ..LIGHT_MIDDLE },
];

/// How bright the rim is. Light glass has none as measured: only from the upper half of the setting on.
const RIM: f32 = 0.25;
/// How far its light reaches into the pane.
const GLOW: f32 = 26.0;
/// The dark line outside: at the sides, at the lit faces, and the colour from beside the glass on the rim.
const DARK_LINE: [f32; 3] = [0.46, 0.0, 0.7];
const LIGHT_LINE: [f32; 3] = [0.14, 0.13, 0.22];
/// How wide it is.
const LINE: f32 = 0.5;
/// How square the corners are. They begin further out than round ones of the same size.
const SQUARE: f32 = 0.55;
const FURTHER: f32 = 1.21;
/// The light comes from above.
const ABOVE: f32 = 0.785;

fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
}

fn place(g: &Glass, dark: bool) -> Place {
    let all = if dark { DARK } else { LIGHT };
    let at = g.opacity.min(100) as f32 / 50.0;
    let i = (at as usize).min(1);
    let (a, b, t) = (all[i], all[i + 1], at - i as f32);
    let [saturation] = mix([a.saturation], [b.saturation], t);
    Place { blurs: mix(a.blurs, b.blurs, t), saturation, range: mix(a.range, b.range, t), detail: mix(a.detail, b.detail, t) }
}

/// How often each of the two blurs doubles.
pub fn blurs(g: &Glass, dark: bool, scale: f32) -> (f32, f32) {
    // (Five times: a deviation of 60 pixels.)
    let [wide, fine] = place(g, dark).blurs.map(|b| 5.0 + (b * scale / 60.0).log2());
    ((wide + (g.blur as f32 - GLASS.blur as f32) / 20.0).clamp(0.0, 5.0), fine.clamp(0.0, 5.0))
}

/// Its tones, on a flat pane.
pub fn pane(g: &Glass, dark: bool) -> Pane {
    let at = place(g, dark);
    let colour = g.saturation as f32 / GLASS.saturation as f32;
    let [with, against, way, change] = at.detail;
    Pane { brightness: 1.0, saturation: at.saturation * colour, range: at.range, detail: [with, against, way, change * colour], limit: if dark { LIMIT } else { 0.0 }, ..Default::default() }
}

/// The same pane with its edges.
pub fn bent(g: &Glass, dark: bool, scale: f32, flat: Pane) -> Pane {
    let [sides, faces, beside] = if dark { DARK_LINE } else { LIGHT_LINE };
    let rim = g.rim as f32 / GLASS.rim as f32;
    Pane {
        corners: g.corners as f32 * FURTHER * scale,
        edge: g.edge as f32 * scale,
        bend: g.bend as f32 * scale,
        rim: RIM * if dark { rim } else { (rim - 1.0).max(0.0) },
        glow: GLOW * scale,
        adds: 1.0,
        shadow: if dark { 0.30 } else { 0.14 },
        outline: [sides, faces, LINE * scale, beside],
        square: SQUARE,
        faces: 1.0,
        angle: ABOVE,
        ..flat
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glass::dress;
    use crate::icons::palette;

    fn at(opacity: u32, dark: bool) -> Pane {
        pane(&Glass { opacity, ..GLASS }, dark)
    }

    #[test]
    fn the_marks_have_their_own_values() {
        for (dark, all) in [(true, DARK), (false, LIGHT)] {
            for ((opacity, _), own) in MARKS.iter().zip(all) {
                let p = at(*opacity, dark);
                assert_eq!((p.range, p.detail, p.saturation), (own.range, own.detail, own.saturation));
            }
        }
        // The care for the text is the same all along: from none to some, it would go through black.
        assert!((0..=100).all(|o| at(o, true).limit == LIMIT));
    }

    #[test]
    fn without_colour_it_is_grey() {
        for (dark, opacity) in [(true, 0), (true, 100), (false, 0), (false, 100)] {
            let [r, g, b] = pane(&Glass { opacity, saturation: 0, ..GLASS }, dark).over([1.0, 1.0, 0.0]);
            assert!((r - g).abs() < 1e-4 && (g - b).abs() < 1e-4);
        }
    }

    #[test]
    fn it_goes_evenly_from_mark_to_mark() {
        for dark in [true, false] {
            let own = palette(dark, 0);
            let shown = |o: u32| dress(&Glass { opacity: o, ..GLASS }, &own, 214.0, 1.0).look.panes[1];
            for o in 0..100 {
                let (a, b) = (shown(o), shown(o + 1));
                for c in [[0.0; 3], [1.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.5; 3]] {
                    let (a, b) = (a.over(c), b.over(c));
                    assert!((0..3).all(|i| (a[i] - b[i]).abs() < 0.016), "{dark} {o} {c:?}: {a:?} {b:?}");
                }
            }
        }
    }
}
