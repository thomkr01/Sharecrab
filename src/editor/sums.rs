//! One check sum for each thing that can be drawn, as it is saved. Whoever makes the drawing faster sees here if
//! one pixel became another. Was a new look the purpose? Then look at it, and take the new sums.

use super::paint::render;
use super::shapes::{Drawn, Kind, Shape, Style};
use super::tools::Tool;
use crate::icons::geo::*;
use image::{Rgba, RgbaImage};
use sha2::{Digest, Sha256};

const PLAIN: Style = Style { color: Color32::from_rgb(0xE5, 0x39, 0x35), width: 5.0, fill: false, size: 26.0, back: false };

/// The start of the check sum of each. (Windows has another font for the letters.)
const SUMS: &[(&str, &str)] = &[
    ("Rect", "f18d526e1e3278a2"),
    ("Rect, see-through", "1aee00f831dc73bb"),
    ("Rect, filled", "6bbfd62990e58600"),
    ("Rect, turned", "02d302a9e8a7415a"),
    ("Ellipse", "b3611752243c75b4"),
    ("Ellipse, see-through", "2510605fe34101d3"),
    ("Ellipse, filled", "e79e9a0a88b6c4ea"),
    ("Ellipse, turned", "2cd30c64460cf968"),
    ("Arrow", "5d33518a29a21ceb"),
    ("Arrow, see-through", "871256dfd5e8db2f"),
    ("Arrow, bent", "9f3d2371c92761ab"),
    ("Line", "f1b5876b9f2c605f"),
    ("Line, see-through", "dc90e354083ec141"),
    ("Line, bent", "fbe5d13a553af7a0"),
    ("Pen", "a2152d6e051c3c21"),
    ("Pen, see-through", "17addf761f81c7c6"),
    ("Highlight", "aca6bb7613cc032e"),
    ("Highlight, see-through", "c7f3bee8af05bccb"),
    ("Highlight, turned", "acbe264aa14c96aa"),
    ("Text", "80897db4b5e444f6"),
    ("Text, see-through", "d9b3b2583729173c"),
    ("Text, background", "5022eb18ac710e55"),
    ("Text, turned", "343b3a842aca1cc5"),
    ("Text, background, turned", "95f974bb8c151fc1"),
    ("Step", "a3ca070ba19b4980"),
    ("Step, see-through", "db00e7f5fc5aeaac"),
];

/// Colours that change from pixel to pixel, and a part that is see-through.
fn ground() -> RgbaImage {
    RgbaImage::from_fn(160, 120, |x, y| Rgba([(x * 3) as u8, (y * 5) as u8, (x ^ y) as u8, if x > 80 && y > 60 { 120 } else { 255 }]))
}

/// Everything a tool draws, in each look it can have.
fn all() -> Vec<(String, Shape)> {
    let (a, b) = (pos2(30.3, 28.6), pos2(121.7, 84.2));
    let mut all = Vec::new();
    for kind in Tool::ALL.into_iter().filter_map(Tool::draws) {
        let (name, kind) = match kind {
            Kind::Text(_) => ("Text".into(), Kind::Text("Ågj 7".into())),
            Kind::Step { .. } => ("Step".into(), Kind::Step { series: 0, n: 12 }),
            kind => (format!("{kind:?}"), kind),
        };
        let can = kind.can();
        let shape = |style| {
            let mut s = Shape::new(kind.clone(), a, b, style);
            if can.drawn == Drawn::Freely {
                s = Shape { place: super::Place::Way([(0.0, 0.0), (20.0, 31.0), (43.0, 9.0), (80.0, 40.0)].map(|(x, y)| a + vec2(x, y)).to_vec()), ..s };
            }
            s
        };
        let clear = Color32::from_rgba_unmultiplied(0x1E, 0x88, 0xE5, 130);
        all.push((name.clone(), shape(PLAIN)));
        all.push((format!("{name}, see-through"), shape(Style { color: clear, ..PLAIN })));
        if can.fill {
            all.push((format!("{name}, filled"), shape(Style { fill: true, ..PLAIN })));
        }
        if can.back {
            all.push((format!("{name}, background"), shape(Style { back: true, ..PLAIN })));
        }
        if can.bends {
            let mut bent = shape(PLAIN);
            bent.line_mut().into_iter().for_each(|points| points.insert(1, pos2(60.0, 90.0)));
            all.push((format!("{name}, bent"), bent));
        }
        if can.turns && can.drawn != Drawn::Along && can.drawn != Drawn::Freely {
            let turned = |back| {
                let mut s = shape(Style { back, ..PLAIN });
                s.rotate(pos2(80.0, 60.0), 0.5);
                s
            };
            all.push((format!("{name}, turned"), turned(false)));
            if can.back {
                all.push((format!("{name}, background, turned"), turned(true)));
            }
        }
    }
    all
}

#[test]
fn every_shape_is_drawn_as_before() {
    let ground = ground();
    let sum = |s: &Shape| Sha256::digest(render(ground.clone(), std::slice::from_ref(s)).as_raw()).iter().take(8).map(|b| format!("{b:02x}")).collect::<String>();
    let now: Vec<(String, String)> = all().into_iter().filter(|(_, s)| cfg!(not(windows)) || s.can().size.is_none()).map(|(name, s)| (name, sum(&s))).collect();
    let known = |name: &str| SUMS.iter().find(|k| k.0 == name).map(|k| k.1);
    let other: Vec<String> = now.iter().filter(|(name, sum)| known(name) != Some(sum)).map(|(name, sum)| format!("(\"{name}\", \"{sum}\"),")).collect();
    assert!(other.is_empty(), "drawn in another way than before:\n{}", other.join("\n"));
    let gone: Vec<_> = SUMS.iter().filter(|(name, _)| !all().iter().any(|(n, _)| n == name)).collect();
    assert!(gone.is_empty(), "nothing draws these any more: {gone:?}");
}
