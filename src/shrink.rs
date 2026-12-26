//! Pictures at another size.

use image::{imageops::FilterType, RgbaImage};

/// Makes pictures smaller for the screen. For the pictures of a video, one is kept: it's faster then.
#[derive(Default)]
pub struct Shrink {
    tool: fast_image_resize::Resizer,
    /// Every pixel is known to be solid.
    solid: bool,
}

impl Shrink {
    pub fn new(solid: bool) -> Self {
        Shrink { solid, ..Default::default() }
    }

    /// Four bytes for each pixel (the last is how solid it is).
    pub fn make(&mut self, px: &[u8], from: (u32, u32), to: (u32, u32)) -> Option<RgbaImage> {
        use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions};
        let mut out = RgbaImage::new(to.0, to.1);
        let clear = !self.solid && px.chunks_exact(4).any(|p| p[3] != 255);
        let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)).use_alpha(clear);
        let src = ImageRef::new(from.0, from.1, px, PixelType::U8x4).ok()?;
        let mut dst = Image::from_slice_u8(to.0, to.1, &mut out, PixelType::U8x4).ok()?;
        self.tool.resize(&src, &mut dst, &how).ok()?;
        drop(dst);
        Some(out)
    }
}

/// The very picture that `image::imageops::resize` makes, in a part of its time and memory: the same sums in
/// the same order, but one finished row after the other, on all cores.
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
    crate::cores::rows_on(cores, &mut out, w as usize * 4, |first, to| made(px, row, &down[first..], &across, to));
    out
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

/// For each pixel of a side that gets `to` of them: the first of the old ones that count for it, and how much
/// each of them does.
fn weights(from: u32, to: u32, how: FilterType) -> Vec<(usize, Vec<f32>)> {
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
    let ratio = from as f32 / to as f32;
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
    (0..to).map(of_one).collect()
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
                assert!(resize(&img, to.0, to.1, how) == right && resize_on(1, &img, to.0, to.1, how) == right, "{from:?} to {to:?}, {how:?}");
            }
        }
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
