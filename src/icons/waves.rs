//! The glowing waves of the README banner: on the setup card, and over the empty gallery.

use super::*;

/// The glowing wave of the README banner, `width` by `height`: its waves run to the right, and a light runs along it
/// from left to right. It fades in when it's first shown and, once `done`, fades out; then it's over
/// (the bool) and its picture is freed. With Windows animations off it stands still, without the light.
/// `began`: when it began, if it did elsewhere.
pub(super) fn wave(key: &'static str, width: f32, height: f32, done: bool, began: Option<Instant>, window: &mut Window, cx: &mut App) -> (Div, bool) {
    let state = window.use_keyed_state(key, cx, |_, _| (Instant::now(), None::<Instant>));
    let (began, ended) = state.update(cx, |(first, ended), _| {
        if done && ended.is_none() {
            *ended = Some(Instant::now());
        }
        (began.unwrap_or(*first).elapsed().as_secs_f32(), ended.map(|e| e.elapsed().as_secs_f32()))
    });
    let moving = crate::os::pc::moves();
    if !moving && done || ended.is_some_and(|e| e >= SPIN_FADE) {
        // Gone: its picture isn't drawn any more, and is let go.
        return (div().flex_none().w(px(width)).h(px(height)), true);
    }
    let (t, light, shown) = if moving { (began, Some(light_at(began)), spin_shown(began, ended)) } else { (0.0, None, 1.0) };
    if moving {
        window.request_animation_frame();
    }
    (wave_pose((key, 1usize), logo_colours(theme()), width, height, t, light, Glow::Card, window, cx).opacity(shown), false)
}

/// The five colours of a theme's logo, from the left end of the waves to the right.
pub fn logo_colours(theme: usize) -> [Color32; 5] {
    let mut colours = with_theme(theme, Theme::blades);
    colours.reverse();
    colours
}

/// The colours of the waves on a page: the theme's.
pub fn page_colours() -> [Color32; 5] {
    if is_custom(theme()) { own_colours(&pal()) } else { logo_colours(theme()) }
}

/// Those of a custom theme are its icons': its logo can be that of another theme.
fn own_colours(p: &Palette) -> [Color32; 5] {
    std::array::from_fn(|n| p.icons[n * 4])
}

/// The wave as it is at `t` seconds, with its light `light` (0 to 1) of its way along. It's drawn again only when
/// something about it changes.
#[allow(clippy::too_many_arguments)]
pub fn wave_pose(key: impl Into<gpui::ElementId>, colours: [Color32; 5], width: f32, height: f32, t: f32, light: Option<f32>, glow: Glow, window: &mut Window, cx: &mut App) -> Div {
    type Drawn = Option<(([Color32; 5], u32, u32, f32, Option<f32>), Arc<RenderImage>)>;
    let px_of = |v: f32| (v * window.scale_factor()).round().max(1.0) as u32;
    let made = (colours, px_of(width), px_of(height), t, light);
    let state = window.use_keyed_state(key, cx, |_, cx| {
        cx.on_release(|d: &mut Drawn, cx| {
            if let Some((_, old)) = d.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
        })
        .detach();
        Drawn::None
    });
    let (picture, old) = state.update(cx, |d, _| {
        let old = if d.as_ref().is_some_and(|d| d.0 == made) { None } else { d.replace((made, render_image(wave_rgba(made.0, made.1, made.2, t, light, glow)))) };
        (d.as_ref().map(|d| d.1.clone()), old)
    });
    if let Some((_, old)) = old {
        let _ = window.drop_image(old);
    }
    div().flex_none().w(px(width)).h(px(height)).children(picture.map(|p| gpui::img(p).size_full()))
}

/// How far along its way the light is on a wave that goes on and on.
pub fn light_at(t: f32) -> f32 {
    (t / 3.5).fract()
}

/// The waves, back to front: how high, how long, seconds to run one length, how far down, where it starts
/// (of a length), how strong, how wide its glow. docs/images/banner.svg is made from the same numbers.
const WAVES: [(f32, f32, f32, f32, f32, f32, f32); 3] = [(30.0, 1150.0, 9.5, -14.0, 0.6, 0.3, 0.4), (16.0, 560.0, 6.5, 16.0, 0.3, 0.5, 0.6), (26.0, 800.0, 4.0, 0.0, 0.0, 1.0, 1.0)];
/// A wave's glow, outside in: how strong, how wide (times the line).
const WAVE_GLOW: [(f32, f32); 5] = [(0.05, 11.5), (0.07, 8.0), (0.1, 5.0), (0.16, 2.75), (1.0, 1.0)];
/// The soft glow: how many lines, how strong the innermost, how much of them all shows, and how wide the
/// outermost is (times the line).
const SOFT_LINES: usize = 14;
const SOFT_STRENGTH: f32 = 0.18;
const SOFT_SHOWN: f32 = 0.55;
const SOFT_WIDE: f32 = 13.0;

/// How the wave's glow is drawn: as on the setup card, or without steps in it, for a larger one.
#[derive(Clone, Copy, PartialEq)]
pub enum Glow {
    Card,
    Soft,
}

/// The soft glow is drawn this much smaller, and then as large as the rest.
const SOFT: u32 = 8;

/// One picture of the wave, `t` seconds in, its light this far along (the banner's drawing: 1600 wide, the line between 340 and 500).
pub fn wave_rgba(colours: [Color32; 5], w: u32, h: u32, t: f32, light: Option<f32>, glow: Glow) -> image::RgbaImage {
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
    let colour = |c: Color32, a: f32| Color::from_rgba8(c.r(), c.g(), c.b(), (a * 255.0).round() as u8);
    // From the last blade's colour on the left to the first one's on the right, as in the banner.
    let along = |a: f32| -> Vec<GradientStop> { colours.iter().enumerate().map(|(i, c)| GradientStop::new(i as f32 / 4.0, colour(*c, a))).collect() };
    let stroke = |pixmap: &mut Pixmap, scale: f32, path: &resvg::tiny_skia::Path, stops: Vec<GradientStop>, from: f32, to: f32, width: f32| {
        let Some(shader) = LinearGradient::new(Point::from_xy(from, 0.0), Point::from_xy(to, 0.0), stops, SpreadMode::Pad, Transform::identity()) else { return };
        let paint = Paint { shader, anti_alias: true, ..Paint::default() };
        let line = Stroke { width, line_cap: resvg::tiny_skia::LineCap::Round, ..Stroke::default() };
        pixmap.stroke_path(path, &paint, &line, Transform::from_scale(scale, scale), None);
    };
    // The light on the front wave: from where to where, and its colours this strong.
    let shine = light.map(|along| (-460.0 + 2100.0 * smooth(along)) * sx).map(|x| (x, x + 420.0 * sx));
    let shining = |a: f32| [0.0, a, 0.0].iter().enumerate().map(|(i, a)| GradientStop::new(i as f32 / 2.0, colour(Color32::WHITE, *a))).collect::<Vec<_>>();
    let mut under = None;
    if glow == Glow::Soft {
        let Some(mut small) = Pixmap::new(w.div_ceil(SOFT) + 1, h.div_ceil(SOFT) + 1) else { return image::RgbaImage::new(w, h) };
        // Each line a little narrower than the one under it: together they fall off evenly.
        for i in 1..=SOFT_LINES {
            let (strong, wide) = (SOFT_STRENGTH * (i as f32 / SOFT_LINES as f32).powi(2), core * SOFT_WIDE * (1.0 - (i - 1) as f32 / SOFT_LINES as f32));
            for wave in &WAVES {
                let Some(path) = path_of(wave) else { continue };
                stroke(&mut small, 1.0 / SOFT as f32, &path, along(strong * wave.5), 0.0, w as f32, wide * wave.6);
                if let Some((from, to)) = shine.filter(|_| wave.5 >= 1.0) {
                    stroke(&mut small, 1.0 / SOFT as f32, &path, shining(strong), from, to, wide);
                }
            }
        }
        under = Some(small);
    }
    let mut front = None;
    for wave in &WAVES {
        let Some(path) = path_of(wave) else { continue };
        let (strength, wide) = (wave.5, wave.6);
        let glows: &[(f32, f32)] = if glow == Glow::Soft { &WAVE_GLOW[4..] } else if wide >= 1.0 { &WAVE_GLOW } else { &WAVE_GLOW[2..] };
        for &(a, k) in glows {
            let width = core * k * if k > 1.0 { wide } else if wide < 1.0 { 0.75 } else { 1.0 };
            stroke(&mut pixmap, 1.0, &path, along((a * strength).min(1.0)), 0.0, w as f32, width);
        }
        front = Some(path);
    }
    let Some(path) = front else { return image::RgbaImage::new(w, h) };
    if let Some((from, to)) = shine {
        let lines: &[(f32, f32)] = &[(0.12, 7.5), (0.25, 3.5), (0.85, 1.0)];
        for &(a, k) in if glow == Glow::Soft { &lines[2..] } else { lines } {
            stroke(&mut pixmap, 1.0, &path, shining(a), from, to, core * k);
        }
    }
    if let Some(under) = under {
        return over_glow(&pixmap, &under);
    }
    // The ends fade away, so the glow has no edge.
    let mut img = straight(pixmap);
    for (x, _, p) in img.enumerate_pixels_mut() {
        p[3] = (p[3] as f32 * wave_end(x, w)).round() as u8;
    }
    img
}

/// How much of the wave shows at `x` of its `w`: its ends fade away.
fn wave_end(x: u32, w: u32) -> f32 {
    let edge = ((x as f32 + 0.5).min(w as f32 - x as f32 - 0.5) / (w as f32 * 0.12).max(1.0)).min(1.0);
    edge * edge * (3.0 - 2.0 * edge)
}

/// The wave's lines over its soft glow, which is `SOFT` times smaller, with the ends faded away.
fn over_glow(lines: &resvg::tiny_skia::Pixmap, glow: &resvg::tiny_skia::Pixmap) -> image::RgbaImage {
    let (w, h, wide) = (lines.width(), lines.height(), glow.width() as usize * 4);
    // Where a place in the picture is in the glow: between which two of its points, and how far.
    let between = |v: u32| {
        let at = ((v as f32 + 0.5) / SOFT as f32 - 0.5).max(0.0);
        (at as usize, at.fract())
    };
    let across: Vec<(usize, f32, f32)> = (0..w).map(|x| (between(x).0 * 4, between(x).1, wave_end(x, w))).collect();
    let mut img = image::RgbaImage::new(w, h);
    let row = w as usize * 4;
    crate::cores::rows(&mut img, row, |first, part| {
        let mut soft = vec![0.0f32; wide];
        for (n, out) in part.chunks_exact_mut(row).enumerate() {
            let y = first + n;
            let (up, down) = between(y as u32);
            let (a, b) = (&glow.data()[up * wide..][..wide], &glow.data()[((up + 1) * wide).min(glow.data().len() - wide)..][..wide]);
            for ((s, a), b) in soft.iter_mut().zip(a).zip(b) {
                // (Drawn strong and shown faint: faint colours on their own would be rounded to steps.)
                *s = (f32::from(*a) + (f32::from(*b) - f32::from(*a)) * down) * SOFT_SHOWN;
            }
            for ((to, line), &(left, right, shown)) in out.chunks_exact_mut(4).zip(lines.data()[y * row..][..row].chunks_exact(4)).zip(&across) {
                let (one, two) = (&soft[left..left + 4], &soft[(left + 4).min(wide - 4)..][..4]);
                let clear = 1.0 - f32::from(line[3]) / 255.0;
                let mix = |c: usize| f32::from(line[c]) + (one[c] + (two[c] - one[c]) * right) * clear;
                let solid = mix(3);
                if solid > 0.0 {
                    let k = 255.0 / solid;
                    to.copy_from_slice(&[(mix(0) * k + 0.5) as u8, (mix(1) * k + 0.5) as u8, (mix(2) * k + 0.5) as u8, (solid * shown + 0.5) as u8]);
                }
            }
        }
    });
    img
}

#[test]
fn wave_moves_round() {
    let (w, h) = (600, 60);
    let still = wave_rgba(logo_colours(0), w, h, 0.0, None, Glow::Card);
    assert!((0..h).all(|y| still.get_pixel(0, y)[3] == 0 && still.get_pixel(w - 1, y)[3] == 0));
    assert!(still.pixels().filter(|p| p[3] > 200).count() > w as usize);
    // It moves, a little from one frame to the next; the light is out of sight at the start.
    let apart = |a: &image::RgbaImage, b: &image::RgbaImage| a.pixels().zip(b.pixels()).map(|(x, y)| (0..4).map(|c| x[c].abs_diff(y[c]) as f64).sum::<f64>()).sum::<f64>() / (w * h) as f64;
    let (next, later) = (wave_rgba(logo_colours(0), w, h, 1.0 / 60.0, None, Glow::Card), wave_rgba(logo_colours(0), w, h, 1.0, None, Glow::Card));
    assert!(apart(&still, &next) > 0.0 && apart(&still, &next) * 10.0 < apart(&still, &later));
    assert_eq!(wave_rgba(logo_colours(0), w, h, 0.0, Some(0.0), Glow::Card), still);
    assert_ne!(wave_rgba(logo_colours(0), w, h, 2.5, Some(light_at(2.5)), Glow::Card), wave_rgba(logo_colours(0), w, h, 2.5, None, Glow::Card));
}

#[test]
fn a_custom_theme_has_waves_of_its_own() {
    let mut file = with_theme(find_theme("peacock"), |t| t.to_file("Mine"));
    let red = ["#FF2010", "#FF4020", "#FF6030", "#FF8040", "#FFA050"];
    file["dark"]["icons"] = red[..].into();
    let theme = Theme::parse(&file, true).unwrap();
    assert_eq!(own_colours(&theme.look(true)).map(crate::geo::hex), red, "not those of the logo, which is still Peacock's");
}
