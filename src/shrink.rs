//! Pictures at another size.

use image::{imageops::FilterType, RgbaImage};
use std::ops::Range;

/// Makes pictures smaller for the screen. For the pictures of a video, one is kept: it's faster then.
#[derive(Default)]
pub struct Shrink {
    /// One for each core that helps.
    tools: crate::locks::Mutex<Vec<fast_image_resize::Resizer>>,
    /// Every pixel is known to be solid.
    solid: bool,
    /// No light edge comes beside a dark line.
    calm: bool,
}

impl Shrink {
    pub fn new(solid: bool) -> Self {
        Shrink { solid, ..Default::default() }
    }

    /// For the pictures of a GIF. (The light edges beside text are colours that a GIF has to keep too: it was up to a
    /// quarter larger with them, and no easier to read.)
    pub fn for_gif() -> Self {
        Shrink { solid: true, calm: true, ..Default::default() }
    }

    /// Four bytes for each pixel (the last is how solid it is).
    pub fn make(&mut self, px: &[u8], from: (u32, u32), to: (u32, u32)) -> Option<RgbaImage> {
        use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions};
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let mut out = RgbaImage::new(to.0, to.1);
        let clear = !self.solid && px.chunks_exact(4).any(|p| p[3] != 255);
        let filter = if self.calm { FilterType::Hamming } else { FilterType::CatmullRom };
        let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)).use_alpha(clear);
        let src = ImageRef::new(from.0, from.1, px, PixelType::U8x4).ok()?;
        let (high, made, tools) = (f64::from(from.1) / f64::from(to.1), AtomicBool::new(true), &self.tools);
        // (Each part looks at the rows beside its own as well, so that no edge is seen.
        // One that is see-through is copied whole for each part first: one core does that.)
        let cores = if clear { 1 } else { crate::cores::MOST };
        crate::cores::rows_on(cores, &mut out, to.0 as usize * 4, |first, part| {
            let rows = part.len() as u32 / 4 / to.0;
            let top = first as f64 * high;
            let how = how.crop(0., top, f64::from(from.0), (f64::from(rows) * high).min(f64::from(from.1) - top));
            let mut tool = tools.lock().unwrap().pop().unwrap_or_default();
            let done = Image::from_slice_u8(to.0, rows, part, PixelType::U8x4).is_ok_and(|mut dst| tool.resize(&src, &mut dst, &how).is_ok());
            made.fetch_and(done, Relaxed);
            tools.lock().unwrap().push(tool);
        });
        made.into_inner().then_some(out)
    }
}

/// The very picture that `image::imageops::resize` makes, in a part of its time and memory: the same sums in
/// the same order, but one finished row after the other, on all cores. Only at see-through pixels the colours are others:
/// what is stored under those isn't seen.
pub fn resize(img: &RgbaImage, w: u32, h: u32, how: FilterType) -> RgbaImage {
    resize_on(crate::cores::MOST, img, w, h, how)
}

/// The same on so many cores at most.
pub fn resize_on(cores: usize, img: &RgbaImage, w: u32, h: u32, how: FilterType) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let mut out = RgbaImage::new(w, h);
    if img.is_empty() || out.is_empty() {
        return out;
    }
    let (down, across) = (weights(img.height(), h, how), weights(img.width(), w, how));
    let (px, row) = (img.as_raw().as_slice(), img.width() as usize * 4);
    // The rows with something see-through in them.
    let clear: Vec<bool> = if crate::pngfile::opaque(img) { Vec::new() } else { px.chunks_exact(row).map(|r| r.as_chunks::<4>().0.iter().any(|p| p[3] != 255)).collect() };
    crate::cores::rows_on(cores, &mut out, w as usize * 4, |first, to| {
        made(px, row, &down[first..], &across, to);
        if clear.is_empty() {
            return;
        }
        for (to, down) in to.chunks_exact_mut(w as usize * 4).zip(&down[first..]) {
            if clear[down.0..][..down.1.len()].contains(&true) {
                keep_colours(px.as_chunks().0, img.width() as usize, std::slice::from_ref(down), &across, to);
            }
        }
    });
    out
}

/// Fitted into this size, quickly.
pub fn thumbnail(img: RgbaImage, w: u32, h: u32) -> RgbaImage {
    let img = image::DynamicImage::from(img);
    let small = img.thumbnail(w, h).into_rgba8();
    match img.as_rgba8() {
        // (The library mixes in what is stored under see-through pixels.)
        Some(img) if !crate::pngfile::opaque(img) => resize(img, small.width(), small.height(), FilterType::Triangle),
        _ => small,
    }
}

/// As large as it can be with no side longer than `side`, in the same shape.
pub fn within(img: &RgbaImage, side: u32, how: FilterType) -> RgbaImage {
    within_on(crate::cores::MOST, img, side, how)
}

/// The same on so many cores at most.
pub fn within_on(cores: usize, img: &RgbaImage, side: u32, how: FilterType) -> RgbaImage {
    let (w, h) = (f64::from(img.width().max(1)), f64::from(img.height().max(1)));
    let k = (f64::from(side) / w).min(f64::from(side) / h);
    resize_on(cores, img, ((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1), how)
}

/// A part of a picture: from the left, from the top, how wide and how high.
pub fn cut(img: &RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) -> RgbaImage {
    let (x, y) = (x.min(img.width()), y.min(img.height()));
    let (w, h) = (w.min(img.width() - x), h.min(img.height() - y));
    let mut out = RgbaImage::new(w, h);
    let (row, all) = (w as usize * 4, img.width() as usize * 4);
    for (n, to) in out.chunks_exact_mut(row.max(1)).enumerate() {
        to.copy_from_slice(&img.as_raw()[(y as usize + n) * all + x as usize * 4..][..row]);
    }
    out
}

/// Puts such a part back.
pub fn put(img: &mut RgbaImage, part: &RgbaImage, (x, y): (u32, u32)) {
    debug_assert!(x + part.width() <= img.width() && y + part.height() <= img.height());
    let (row, all) = (part.width() as usize * 4, img.width() as usize * 4);
    let to: &mut [u8] = img;
    for (n, from) in part.chunks_exact(row.max(1)).enumerate() {
        to[(y as usize + n) * all + x as usize * 4..][..row].copy_from_slice(from);
    }
}

/// A part of the picture as it is `scale` times as large: from where to where in that one, across and down.
/// Enlarged, the pixels stay squares with sharp edges, and only one that is on an edge is mixed of both.
/// `px` has four bytes for each pixel, the last is how solid it is.
pub fn at_scale(px: &[u8], [wide, high]: [u32; 2], scale: f64, [across, down]: &[Range<u32>; 2]) -> RgbaImage {
    // For a pixel: the old one it begins on, and how much of it is on the next one.
    let place = |at: u32, side: u32| {
        let old = ((f64::from(at) / scale) as u32).min(side - 1);
        let over = f64::from(at + 1) - f64::from(old + 1) * scale;
        (old as usize, if over > 1e-3 && old + 1 < side { (over * 256.0).round() as u32 } else { 0 })
    };
    let mut out = RgbaImage::new(across.len() as u32, down.len() as u32);
    if px.is_empty() || out.is_empty() {
        return out;
    }
    let row = wide as usize;
    if scale < 1.0 {
        let part = |side: u32, part: &Range<u32>| weights_of(side, (1.0 / scale) as f32, part.clone(), FilterType::Triangle);
        let (down, across) = (part(high, down), part(wide, across));
        crate::cores::rows(&mut out, across.len() * 4, |first, to| {
            made(px, row * 4, &down[first..], &across, to);
            keep_colours(px.as_chunks().0, row, &down[first..], &across, to);
        });
        return out;
    }
    let mix = |a: [u8; 4], b: [u8; 4], share: u32| {
        if a[3] == 255 && b[3] == 255 {
            return std::array::from_fn(|i| ((u32::from(a[i]) * (256 - share) + u32::from(b[i]) * share + 128) >> 8) as u8);
        }
        // (A see-through pixel has no colour to give.)
        let (ka, kb) = ((256 - share) * u32::from(a[3]), share * u32::from(b[3]));
        let all = (ka + kb).max(1);
        let colour = |i: usize| ((u32::from(a[i]) * ka + u32::from(b[i]) * kb + all / 2) / all) as u8;
        [colour(0), colour(1), colour(2), ((ka + kb + 128) / 256) as u8]
    };
    let columns: Vec<_> = across.clone().map(|x| place(x, wide)).collect();
    let px = px.as_chunks::<4>().0;
    let line = |y: usize, to: &mut [[u8; 4]]| {
        let from = &px[y * row..][..row];
        for (to, &(x, share)) in to.iter_mut().zip(&columns) {
            *to = if share == 0 { from[x] } else { mix(from[x], from[x + 1], share) };
        }
    };
    let wide = columns.len();
    crate::cores::rows(&mut out, wide * 4, |first, part| {
        let part = part.as_chunks_mut::<4>().0;
        // The row before, when it's the same.
        let mut last = None;
        for n in 0..part.len() / wide {
            let (y, share) = place(down.start + (first + n) as u32, high);
            let (done, to) = part.split_at_mut(n * wide);
            let to = &mut to[..wide];
            if last == Some(y) && share == 0 {
                to.copy_from_slice(&done[(n - 1) * wide..]);
                continue;
            }
            line(y, to);
            last = Some(y).filter(|_| share == 0);
            if share > 0 {
                let mut next = vec![[0; 4]; wide];
                line(y + 1, &mut next);
                to.iter_mut().zip(next).for_each(|(a, b)| *a = mix(*a, b, share));
            }
        }
    });
    out
}

/// A see-through pixel has no colour to give: where some count, only the others make the colour.
fn keep_colours(px: &[[u8; 4]], row: usize, down: &[(usize, Vec<f32>)], across: &[(usize, Vec<f32>)], to: &mut [u8]) {
    // Filters that sharpen can make a solid pixel out of some that aren't.
    let sharpens = |of: &[(usize, Vec<f32>)]| of.iter().any(|(_, k)| k.iter().any(|k| *k < 0.0));
    let sharpens = sharpens(down) || sharpens(across);
    for (to, (top, rows)) in to.chunks_exact_mut(across.len() * 4).zip(down) {
        let clear: Vec<bool> = if sharpens { (0..row).map(|x| (0..rows.len()).any(|y| px[(top + y) * row + x][3] != 255)).collect() } else { Vec::new() };
        for (to, (left, columns)) in to.as_chunks_mut::<4>().0.iter_mut().zip(across) {
            if to[3] == 0 || to[3] == 255 && !(sharpens && clear[*left..][..columns.len()].contains(&true)) {
                continue;
            }
            let (mut sum, mut all) = ([0f32; 3], 0f32);
            for (y, down) in rows.iter().enumerate() {
                for (from, across) in px[(top + y) * row + left..].iter().zip(columns) {
                    let k = down * across * f32::from(from[3]);
                    all += k;
                    sum.iter_mut().zip(from).for_each(|(sum, v)| *sum += k * f32::from(*v));
                }
            }
            to.iter_mut().zip(sum).for_each(|(to, sum)| *to = (sum / all).round() as u8);
        }
    }
}

/// For each pixel of a side that gets `to` of them: the first of the old ones that count for it, and how much
/// each of them does.
fn weights(from: u32, to: u32, how: FilterType) -> Vec<(usize, Vec<f32>)> {
    weights_of(from, from as f32 / to as f32, 0..to, how)
}

/// The same for some of them, each `ratio` old ones wide.
fn weights_of(from: u32, ratio: f32, some: Range<u32>, how: FilterType) -> Vec<(usize, Vec<f32>)> {
    use std::f32::consts::PI;
    let sinc = |x: f32| if x == 0.0 { 1.0 } else { (x * PI).sin() / (x * PI) };
    let (reach, weight): (f32, &dyn Fn(f32) -> f32) = match how {
        FilterType::Nearest => (0.0, &|_| 1.0),
        FilterType::Triangle => (1.0, &|x| if x.abs() < 1.0 { 1.0 - x.abs() } else { 0.0 }),
        FilterType::CatmullRom => (2.0, &|x| {
            let a = x.abs();
            let k = if a < 1.0 {
                9.0 * a.powi(3) + -15.0 * a.powi(2) + 6.0
            } else if a < 2.0 {
                -3.0 * a.powi(3) + 15.0 * a.powi(2) + -24.0 * a + 12.0
            } else {
                0.0
            };
            k / 6.0
        }),
        FilterType::Gaussian => (3.0, &|x| ((2.0 * PI).sqrt() * 0.5).recip() * (-x.powi(2) / (2.0 * 0.5f32.powi(2))).exp()),
        FilterType::Lanczos3 => (3.0, &|x| if x.abs() < 3.0 { sinc(x) * sinc(x / 3.0) } else { 0.0 }),
    };
    let wide = ratio.max(1.0);
    let of_one = |n: u32| {
        let middle = (n as f32 + 0.5) * ratio;
        let first = ((middle - reach * wide).floor() as i64).clamp(0, from as i64 - 1);
        let end = ((middle + reach * wide).ceil() as i64).clamp(first + 1, from as i64);
        let mut each: Vec<f32> = (first..end).map(|i| weight((i as f32 - (middle - 0.5)) / wide)).collect();
        let sum = each.iter().fold(0.0, |a, b| a + b);
        each.iter_mut().for_each(|v| *v /= sum);
        (first as usize, each)
    };
    some.map(of_one).collect()
}

/// The rows that `down` is for.
fn made(px: &[u8], row: usize, down: &[(usize, Vec<f32>)], across: &[(usize, Vec<f32>)], to: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2.
        return unsafe { made_avx2(px, row, down, across, to) };
    }
    made_any(px, row, down, across, to)
}

/// The same code, built for processors that do eight numbers at a time.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn made_avx2(px: &[u8], row: usize, down: &[(usize, Vec<f32>)], across: &[(usize, Vec<f32>)], to: &mut [u8]) {
    made_any(px, row, down, across, to)
}

#[inline(always)]
fn made_any(px: &[u8], row: usize, down: &[(usize, Vec<f32>)], across: &[(usize, Vec<f32>)], to: &mut [u8]) {
    let mut line = vec![0f32; row];
    for (to, (top, each)) in to.chunks_exact_mut(across.len() * 4).zip(down) {
        line.fill(0.0);
        for (from, k) in px[top * row..].chunks_exact(row).zip(each) {
            for (sum, v) in line.iter_mut().zip(from) {
                *sum += *v as f32 * k;
            }
        }
        for (to, (left, each)) in to.chunks_exact_mut(4).zip(across) {
            let mut sum = [0f32; 4];
            for (p, k) in line[left * 4..].chunks_exact(4).zip(each) {
                for c in 0..4 {
                    sum[c] += p[c] * k;
                }
            }
            for c in 0..4 {
                to[c] = sum[c].clamp(0.0, 255.0).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn at_scale(img: &RgbaImage, scale: f64, part: &[Range<u32>; 2]) -> RgbaImage {
        super::at_scale(img, [img.width(), img.height()], scale, part)
    }

    /// The parts that several cores make have no edges between them. (Their sums can be rounded otherwise, by one.)
    #[test]
    fn many_cores_make_the_same_picture() {
        use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
        let mut n = 7u32;
        let img = RgbaImage::from_fn(1290, 1077, |_, _| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgba([(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, 255])
        });
        let mut tool = Shrink::new(true);
        for to in [(1289, 1076), (900, 751), (646, 539), (431, 360), (1290, 700), (3, 2)] {
            let mut whole = RgbaImage::new(to.0, to.1);
            let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)).use_alpha(false);
            let from = ImageRef::new(1290, 1077, &img, PixelType::U8x4).unwrap();
            Resizer::new().resize(&from, &mut Image::from_slice_u8(to.0, to.1, &mut whole, PixelType::U8x4).unwrap(), &how).unwrap();
            let made = tool.make(&img, (1290, 1077), to).unwrap();
            assert!(made.iter().zip(whole.iter()).all(|(a, b)| a.abs_diff(*b) <= 1), "{to:?}");
        }
    }

    /// Every pixel of the large picture has the colours of what it lies on, by how much it lies on each.
    #[test]
    fn enlarged_keeps_the_pixels_sharp() {
        let img = RgbaImage::from_fn(23, 17, |x, y| Rgba([(x * 11) as u8, (y * 13) as u8, ((x * y) % 256) as u8, 255]));
        for scale in [1.0, 1.25, 2.0, 2.44140625, 7.0, 16.0] {
            let size = [23.0, 17.0].map(|v: f64| (v * scale).ceil() as u32);
            let all = at_scale(&img, scale, &[0..size[0], 0..size[1]]);
            assert_eq!(all.dimensions(), (size[0], size[1]));
            // How much of a pixel lies on an old one, across or down.
            let on = |at: u32, old: u32| ((f64::from(at) + 1.0).min(f64::from(old + 1) * scale) - f64::from(at).max(f64::from(old) * scale)).max(0.0);
            for (x, y, p) in all.enumerate_pixels() {
                if f64::from(x + 1) > 23.0 * scale || f64::from(y + 1) > 17.0 * scale {
                    continue;
                }
                let (left, top) = ((f64::from(x) / scale) as u32, (f64::from(y) / scale) as u32);
                for c in 0..3 {
                    let mut right = 0.0;
                    for old in [(left, top), (left + 1, top), (left, top + 1), (left + 1, top + 1)] {
                        if old.0 < 23 && old.1 < 17 {
                            right += on(x, old.0) * on(y, old.1) * f64::from(img[old][c]);
                        }
                    }
                    assert!((f64::from(p[c]) - right).abs() < 2.0, "{scale}: {x}, {y}");
                }
            }
            let part = [size[0] / 3..size[0] - 1, size[1] / 4..size[1]];
            let cut = cut(&all, (part[0].start, part[1].start, part[0].len() as u32, part[1].len() as u32));
            assert!(at_scale(&img, scale, &part) == cut, "a part is as in the whole");
        }
        assert!(at_scale(&img, 1.0, &[0..23, 0..17]) == img);
        // Smaller, each old pixel counts as much as the others: no thin line goes.
        for scale in [0.512, 0.64, 0.9] {
            let lines = RgbaImage::from_fn(4, 400, |_, y| if y % 20 == 7 { Rgba([255; 4]) } else { Rgba([0, 0, 0, 255]) });
            let small = at_scale(&lines, scale, &[0..2, 0..(400.0 * scale) as u32]);
            for line in 0..19 {
                let middle = ((f64::from(line * 20 + 7) + 0.5) * scale) as u32;
                let sum: f64 = (middle.saturating_sub(3)..middle + 4).map(|y| f64::from(small[(0, y.min(small.height() - 1))][0])).sum();
                assert!((sum / 255.0 / scale - 1.0).abs() < 0.35, "{scale}, {line}: {sum}");
            }
        }
        // Beside a see-through pixel a colour stays what it is.
        let edge = RgbaImage::from_fn(2, 1, |x, _| if x == 0 { Rgba([200, 100, 50, 255]) } else { Rgba([0, 0, 0, 0]) });
        assert_eq!(at_scale(&edge, 1.5, &[0..3, 0..1])[(1, 0)], Rgba([200, 100, 50, 128]));
        let shape = RgbaImage::from_fn(60, 60, |x, y| if x + y < 60 { Rgba([200, 100, 50, 255]) } else { Rgba([0, 0, 0, 0]) });
        let small = at_scale(&shape, 0.6, &[0..36, 0..36]);
        assert!(small.pixels().any(|p| !matches!(p[3], 0 | 255)));
        assert!(small.pixels().all(|p| p[3] == 0 || (0..3).all(|c| p[c].abs_diff([200, 100, 50][c]) <= 1)));
    }

    #[test]
    fn cuts_and_puts_back() {
        let img = RgbaImage::from_fn(50, 40, |x, y| Rgba([x as u8, y as u8, 7, 255]));
        let part = cut(&img, (13, 9, 20, 11));
        assert!(part == image::imageops::crop_imm(&img, 13, 9, 20, 11).to_image());
        assert_eq!((cut(&img, (45, 38, 20, 20)).dimensions(), cut(&img, (60, 0, 5, 5)).dimensions()), ((5, 2), (0, 5)));
        let (mut ours, mut right) = (img.clone(), img);
        put(&mut ours, &part, (30, 29));
        image::imageops::replace(&mut right, &part, 30, 29);
        assert!(ours == right);
    }

    /// Byte for byte what the library makes: smaller, larger, odd sizes, see-through and one pixel wide.
    #[test]
    fn resizes_as_the_library_does() {
        let mut seed = 7u32;
        let mut any = |w: u32, h: u32| {
            RgbaImage::from_fn(w, h, |x, y| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (seed >> 24) as u8;
                if (x / 9 + y / 7) % 2 == 0 { Rgba([n, n / 2, 255 - n, n | 1]) } else { Rgba([(x * 5) as u8, (y * 3) as u8, 250, 255]) }
            })
        };
        let kinds = [FilterType::Nearest, FilterType::Triangle, FilterType::CatmullRom, FilterType::Gaussian, FilterType::Lanczos3];
        for (from, to) in [((321, 203), (160, 101)), ((321, 203), (322, 204)), ((90, 61), (411, 777)), ((640, 480), (33, 700)), ((1, 50), (7, 9)), ((50, 1), (1, 1)), ((64, 64), (64, 64))] {
            let img = any(from.0, from.1);
            for how in kinds {
                let right = image::imageops::resize(&img, to.0, to.1, how);
                let ours = resize(&img, to.0, to.1, how);
                assert!(ours == resize_on(1, &img, to.0, to.1, how) && ours.pixels().zip(right.pixels()).all(|(a, b)| a[3] == b[3]), "{from:?} to {to:?}, {how:?}");
                let mut solid = img.clone();
                solid.pixels_mut().for_each(|p| p[3] = 255);
                assert!(resize(&solid, to.0, to.1, how) == image::imageops::resize(&solid, to.0, to.1, how), "{from:?} to {to:?}, {how:?}");
            }
        }
        // (How solid they are is the same with see-through pixels.)
        let mut any = |w: u32, h: u32| {
            let mut img = any(w, h);
            img.pixels_mut().for_each(|p| p[3] = 255);
            img
        };
        for (w, h, side) in [(1000, 401, 333), (17, 900, 256), (3, 2000, 100), (40, 30, 200)] {
            let img = any(w, h);
            let right = image::DynamicImage::from(img.clone()).resize(side, side, FilterType::Lanczos3).into_rgba8();
            assert!(within(&img, side, FilterType::Lanczos3) == right, "{w} x {h} within {side}");
        }
        assert_eq!(resize(&any(5, 5), 0, 3, FilterType::Triangle).dimensions(), (0, 3));
    }

    /// Thin lines keep an even brightness when a picture is made smaller, and see-through pixels
    /// don't colour what's beside them.
    #[test]
    fn shrinks_evenly() {
        let lines = RgbaImage::from_fn(1000, 400, |x, _| if x % 4 == 0 { Rgba([255; 4]) } else { Rgba([0, 0, 0, 255]) });
        let mut tool = Shrink::default();
        let small = tool.make(&lines, (1000, 400), (230, 92)).unwrap();
        assert_eq!(small.dimensions(), (230, 92));
        assert!(small.enumerate_pixels().filter(|(x, _, _)| (4..226).contains(x)).all(|(_, _, p)| p[0].abs_diff(64) < 40 && p[3] == 255));
        let half = RgbaImage::from_fn(400, 100, |x, _| if x < 200 { Rgba([200, 10, 10, 255]) } else { Rgba([0, 255, 0, 0]) });
        assert!(tool.make(&half, (400, 100), (99, 25)).unwrap().pixels().filter(|p| p[3] > 8).all(|p| p[1] < 20 && p[0] > 180));
        assert!(tool.make(&half, (400, 100), (0, 0)).is_none_or(|p| p.is_empty()));
    }
}
