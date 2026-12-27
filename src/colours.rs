//! The colours of a picture as the screen shows them: from its profile, or from the light of an HDR picture.

use image::{DynamicImage, ImageDecoder, RgbaImage};
use moxcms::ColorProfile;

/// The most a decoded picture may take that Sharecrab reads by itself.
pub const LIMIT: u64 = 512 * 1024 * 1024;

/// Whether so many pixels may take so many bytes each while they are read. (How much room there is for the finished
/// picture doesn't count: a file looks the same wherever it is read.)
pub fn room_to_read(pixels: u64, bytes: u64) -> bool {
    pixels <= LIMIT / bytes
}

/// The most pixels of a picture that a person opens. The picture tools make none that has more.
pub const LARGEST: u64 = 400_000_000;

/// The colours a picture file says it has, when they aren't plainly the screen's.
pub fn profile(decoder: &mut impl ImageDecoder) -> Option<ColorProfile> {
    ColorProfile::new_from_slice(&decoder.icc_profile().ok()??).ok()
}

/// A picture as a person sees it: upright, in the screen's colours.
pub fn as_seen(mut decoder: impl ImageDecoder) -> image::ImageResult<RgbaImage> {
    let (upright, colours) = (decoder.orientation()?, profile(&mut decoder));
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(upright);
    Ok(on_screen(img, colours.as_ref()))
}

/// Makes the rows of a picture from those of another one that is as high, on all cores.
fn from_rows<A: Sync, B: Send>(from: &[A], to: &mut [B], row: (usize, usize), f: impl Fn(&[A], &mut [B]) + Sync) {
    crate::cores::rows(to, row.1, |first, to| f(&from[first * row.0..][..to.len() / row.1.max(1) * row.0], to));
}

/// Whether a picture has no colours. (Some readers give red, green and blue for a grey one too.)
fn is_grey(img: &DynamicImage) -> bool {
    match img {
        DynamicImage::ImageRgba8(img) => img.pixels().all(|p| p[0] == p[1] && p[1] == p[2]),
        DynamicImage::ImageRgba16(img) => img.pixels().all(|p| p[0] == p[1] && p[1] == p[2]),
        img => !img.color().has_color(),
    }
}

/// A picture's own colours as the screen's (sRGB).
pub fn on_screen(img: DynamicImage, colours: Option<&ColorProfile>) -> RgbaImage {
    use moxcms::{DataColorSpace, Layout};
    let Some(from) = colours else { return img.into_rgba8() };
    let (w, h) = (img.width(), img.height());
    let (to, how) = (ColorProfile::new_srgb(), Default::default());
    let (n, layout) = match from.color_space {
        DataColorSpace::Rgb => (4, Layout::Rgba),
        DataColorSpace::Gray if is_grey(&img) => (2, Layout::GrayAlpha),
        _ => return img.into_rgba8(),
    };
    let row = (w as usize * n, w as usize * 4);
    let mut out = RgbaImage::new(w, h);
    // More than 8 bits a colour: rounded only at the end.
    if img.color().bytes_per_pixel() / img.color().channel_count() > 1 {
        let Ok(t) = from.create_transform_16bit(layout, &to, Layout::Rgba, how) else { return img.into_rgba8() };
        let px = if n == 4 { img.into_rgba16().into_raw() } else { img.into_luma_alpha16().into_raw() };
        from_rows(&px, &mut out, row, |a, b| {
            let mut deep = vec![0u16; b.len()];
            let _ = t.transform(a, &mut deep);
            for (b, d) in b.iter_mut().zip(deep) {
                *b = ((d as u32 + 128) / 257) as u8;
            }
        });
    } else {
        let Ok(t) = from.create_transform_8bit(layout, &to, Layout::Rgba, how) else { return img.into_rgba8() };
        let px = if n == 4 { img.into_rgba8().into_raw() } else { img.into_luma_alpha8().into_raw() };
        from_rows(&px, &mut out, row, |a, b| {
            let _ = t.transform(a, b);
        });
    }
    out
}

/// Light values (1 is white) as the screen's colours. What's brighter keeps its detail.
pub fn from_light(img: DynamicImage) -> RgbaImage {
    let size = (img.width(), img.height());
    // (Without transparency it stays so: a large photo has no room for more.)
    match img {
        DynamicImage::ImageRgb32F(img) => from_light_values(img.as_raw(), 3, size, |p| [p[0], p[1], p[2], 1.0]),
        img => from_light_values(img.into_rgba32f().as_raw(), 4, size, |p| [p[0], p[1], p[2], p[3]]),
    }
}

/// The same for a picture of other numbers, `step` for each pixel: `light` makes them light values and how solid it is.
pub fn from_light_values<T: Sync>(from: &[T], step: usize, (w, h): (u32, u32), light: impl Fn(&[T]) -> [f32; 4] + Sync) -> RgbaImage {
    let brightest = |some: &[T]| some.chunks_exact(step).flat_map(|p| light(p).into_iter().take(3)).filter(|v| v.is_finite()).fold(1.0, f32::max);
    let part = (from.len() / step).div_ceil(crate::cores::usable(crate::cores::MOST)).max(1 << 16) * step;
    let parts: Vec<_> = from.chunks(part).collect();
    let peak = crate::cores::each(parts.len(), &parts, |some| brightest(some)).into_iter().fold(1.0, f32::max);
    let tone = crate::gpu::Tone::picture(peak);
    let mut out = RgbaImage::new(w, h);
    from_rows(from, &mut out, (w as usize * step, w as usize * 4), |a, b| {
        for (a, b) in a.chunks_exact(step).zip(b.chunks_exact_mut(4)) {
            let [r, g, b2, solid] = light(a);
            let [r, g, b2] = tone.apply([r, g, b2].map(|v| v.min(peak)));
            b.copy_from_slice(&[r, g, b2, solid].map(|v| (v * 255.0).round() as u8));
        }
    });
    out
}
