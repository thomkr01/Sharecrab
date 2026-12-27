//! Blurring and sharpening a picture on all cores, also one that is see-through in places.

use crate::pngfile::opaque;
use image::{imageops, RgbaImage};

/// `imageops::unsharpen` on all cores, and each pixel stays as solid as it was.
pub(super) fn sharpened(img: &RgbaImage, soft: f32, from: i32) -> RgbaImage {
    // (Rows further away than this don't count for each other.)
    let around = (soft * 4.0).ceil() as u32 + 4;
    if opaque(img) {
        return in_strips(img, around, |strip| imageops::unsharpen(strip, soft, from));
    }
    let mut out = softened(img, around, |strip| imageops::blur(strip, soft));
    crate::cores::rows(&mut out, 4, |first, to| {
        for (to, was) in to.as_chunks_mut::<4>().0.iter_mut().zip(img.as_raw()[first * 4..].as_chunks::<4>().0) {
            for c in 0..3 {
                let more = i32::from(was[c]) - i32::from(to[c]);
                to[c] = if more.abs() > from { (i32::from(was[c]) + more).clamp(0, 255) as u8 } else { was[c] };
            }
            to[3] = was[3];
        }
    });
    out
}

/// `in_strips` with a `make` that mixes pixels. One that is see-through counts for less: what is stored under a clear one,
/// as a background that was removed, isn't seen.
pub(super) fn softened(img: &RgbaImage, around: u32, make: impl Fn(&RgbaImage) -> RgbaImage + Sync) -> RgbaImage {
    if opaque(img) {
        return in_strips(img, around, make);
    }
    let mut counted = img.clone();
    crate::icons::premultiply(&mut counted);
    let mut out = in_strips(&counted, around, make);
    out.pixels_mut().filter(|p| !matches!(p[3], 0 | 255)).for_each(|p| (0..3).for_each(|c| p[c] = ((u32::from(p[c]) * 255 + u32::from(p[3]) / 2) / u32::from(p[3])).min(255) as u8));
    out
}

/// Makes a picture in strips on all cores, each with so many rows around it as count for its own.
pub(super) fn in_strips(img: &RgbaImage, around: u32, make: impl Fn(&RgbaImage) -> RgbaImage + Sync) -> RgbaImage {
    // A core makes no more at once than a picture in 4K has: `make` can take ten times the memory of its strip.
    in_strips_of(1 << 23, img, around, make)
}

/// The same with about so many pixels in a strip at most.
pub(super) fn in_strips_of(pixels: u32, img: &RgbaImage, around: u32, make: impl Fn(&RgbaImage) -> RgbaImage + Sync) -> RgbaImage {
    let (w, h) = img.dimensions();
    let row = w as usize * 4;
    // (A strip that is mostly the rows around it isn't worth a core.)
    let cores = (h / (2 * around)).clamp(1, crate::cores::MOST as u32) as usize;
    let most = (pixels / w.max(1)).max(4 * around);
    if h <= most && crate::cores::usable(cores) == 1 {
        return make(img);
    }
    let mut out = RgbaImage::new(w, h);
    crate::cores::rows_on(cores, &mut out, row, |first, to| {
        for (n, to) in to.chunks_mut(most as usize * row).enumerate() {
            let first = first as u32 + n as u32 * most;
            let (top, end) = (first.saturating_sub(around), (first + (to.len() / row) as u32 + around).min(h));
            let done = if end - top == h { make(img) } else { make(&crate::shrink::cut(img, (0, top, w, end - top))) };
            to.copy_from_slice(&done.as_raw()[(first - top) as usize * row..][..to.len()]);
        }
    });
    out
}
