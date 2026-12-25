//! Picture and file tools: resize, convert, combine, split, watermark, effects, beautify, compare,
//! icons, metadata, checksums and folder lists. Nothing here overwrites a file: results get a new
//! name next to the original.

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, Rgba, RgbaImage};
use moxcms::ColorProfile;
use std::path::{Path, PathBuf};

/// The grey behind the last picture for `see_through`.
pub const GREY: u8 = 128;

/// A picture of something that was photographed over white, over black and over grey: the difference between the
/// first two gives how see-through each pixel is. What isn't about halfway over grey has moved, and is solid. It's cut
/// to what isn't fully see-through. None: all of it is.
pub fn see_through([white, black, grey]: &[RgbaImage; 3]) -> Option<RgbaImage> {
    let mut out = RgbaImage::new(white.width(), white.height());
    for (((o, w), b), last) in out.pixels_mut().zip(white.pixels()).zip(black.pixels()).zip(grey.pixels()) {
        // (Not exactly: a screen can mix colours in its own way.)
        let moved = (0..3).any(|c| {
            let [w, b, last] = [w, b, last].map(|p| p[c] as i32);
            (last - b - (w - b) * GREY as i32 / 255).abs() > 2 + (w - b).abs() / 6
        });
        if moved {
            *o = Rgba([last[0], last[1], last[2], 255]);
            continue;
        }
        let diff = (0..3).map(|c| w[c] as i32 - b[c] as i32).max().unwrap_or(0).clamp(0, 255);
        let a = 255 - diff;
        if a == 0 {
            continue;
        }
        // Over black, a colour c with see-through a shows as c × a.
        for c in 0..3 {
            o[c] = ((b[c] as i32 * 255 + a / 2) / a).min(255) as u8;
        }
        o[3] = a as u8;
    }
    // Only as big as what's not fully see-through.
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in out.enumerate_pixels() {
        if p[3] > 2 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    (x0 <= x1).then(|| imageops::crop_imm(&out, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image())
}

/// Make the corners outside a rounded window see-through (Windows 11 draws windows with round
/// corners; the pixels there are whatever was behind the window). Edges are smoothed.
#[cfg(any(windows, test))]
pub fn round_corners(img: &mut image::RgbaImage, radius: f32) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let r = radius.max(0.0);
    let n = r.ceil() as i64;
    if n == 0 || w < 2 * n || h < 2 * n {
        return;
    }
    for cy in 0..n {
        for cx in 0..n {
            // Distance from the corner circle's centre, for the pixel's middle.
            let dx = r - (cx as f32 + 0.5);
            let dy = r - (cy as f32 + 0.5);
            let d = (dx * dx + dy * dy).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover >= 1.0 || dx < 0.0 || dy < 0.0 {
                continue;
            }
            for (x, y) in [(cx, cy), (w - 1 - cx, cy), (cx, h - 1 - cy), (w - 1 - cx, h - 1 - cy)] {
                let p = img.get_pixel_mut(x as u32, y as u32);
                p[3] = (p[3] as f32 * cover).round() as u8;
            }
        }
    }
}

/// `name (what).ext` beside `src`, numbered when it's taken.
pub fn beside(src: &Path, what: &str, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "picture".into());
    let dir = src.parent().unwrap_or(Path::new("."));
    let mut p = dir.join(format!("{stem} ({what}).{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({what} {n}).{ext}"));
        n += 1;
    }
    p
}

/// Make a file beside `src`, named after it and `what`: `make` gets a place for it. It's beside `src`
/// only when it's whole, also when Sharecrab ends in the middle, and not when `look` is to stop.
pub fn make_beside<T>(src: &Path, what: &str, ext: &str, look: &crate::movie::Look, make: impl FnOnce(&Path) -> Result<T, String>) -> Result<(PathBuf, T), String> {
    let made = crate::sys::files::working_folder().join(format!("{MADE}{:x}.{ext}", crate::naming::random_u64()));
    // (A file on another drive can't be renamed to it. It's copied under this name first.)
    let near = src.with_file_name(made.with_extension("tmp").file_name().unwrap_or_default());
    let place = |file: &Path| {
        let _only = crate::tasks::Placing::start(src);
        let to = beside(src, what, ext);
        std::fs::rename(file, &to).map(|()| to)
    };
    look.saved(0, 1);
    let done = make(&made).and_then(|said| {
        look.goes_on()?;
        let to = place(&made).or_else(|_| {
            // (Copies that were cut off, a day ago or more.)
            for f in near.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let old = f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 24 * 3600));
                if old && name.starts_with(MADE) && name.ends_with(".tmp") {
                    let _ = std::fs::remove_file(f.path());
                }
            }
            copy(&made, &near, look).and_then(|()| place(&near))
        }).map_err(|e| look.goes_on().err().unwrap_or(format!("Couldn't save it: {e}")))?;
        Ok((to, said))
    });
    for left in [made, near] {
        let _ = std::fs::remove_file(left);
    }
    done
}

/// (Several GB to another drive take minutes.)
fn copy(from: &Path, to: &Path, look: &crate::movie::Look) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let (mut from, mut to) = (std::fs::File::open(from)?, std::fs::File::create(to)?);
    let mut part = vec![0; 1 << 20];
    loop {
        look.goes_on().map_err(std::io::Error::other)?;
        match from.read(&mut part)? {
            0 => return Ok(()),
            n => to.write_all(&part[..n])?,
        }
    }
}

/// How the names of `make_beside`'s working files begin.
pub const MADE: &str = "sharecrab-made-";

/// The most a decoded picture may take.
pub(crate) const LIMIT: u64 = 512 * 1024 * 1024;

/// A GIF, with a limit on what one picture of it may take. (The library has none of its own, and 43
/// bytes can ask for 17 GB.)
pub(crate) fn gif(path: &Path) -> Result<image::codecs::gif::GifDecoder<std::io::BufReader<std::fs::File>>, String> {
    let file = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    let mut decoder = image::codecs::gif::GifDecoder::new(file).map_err(|e| e.to_string())?;
    decoder.set_limits(image::Limits::default()).map_err(|e| e.to_string())?;
    Ok(decoder)
}

/// A picture file as it's meant to look: upright, in the colours its profile means, and with the
/// light values of HDR and EXR files brought to the screen's. The running Sharecrab lets another
/// program read it (`viewer::still`).
pub fn open(path: &Path) -> Result<RgbaImage, String> {
    viewer::still(path)
}

/// The endings of the pictures that Sharecrab takes in, beside GIFs.
pub const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];
pub const PICTURES_AND_GIFS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "bmp", "gif",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];

/// Whether a file is an iPhone photo, whatever its name says.
pub(crate) fn is_photo(path: &Path) -> bool {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(64).read_to_end(&mut start)).is_ok() && crate::photos::is_photo(&start)
}

/// An iPhone photo as `open` gives it.
fn photo(path: &Path) -> Result<RgbaImage, String> {
    let (img, colours) = crate::photos::read(path, LIMIT)?;
    Ok(if matches!(img, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)) { from_light(img) } else { on_screen(img, colours.as_ref()) })
}

/// `open`, in this program and for the kinds the picture library knows.
fn read(path: &Path) -> Result<RgbaImage, String> {
    let e = |e: image::ImageError| e.to_string();
    let reader = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let light = matches!(reader.format(), Some(image::ImageFormat::Hdr | image::ImageFormat::OpenExr));
    let mut decoder = reader.into_decoder().map_err(e)?;
    if decoder.total_bytes() > LIMIT {
        return Err("Image exceeds the decoded size limit".into());
    }
    let (upright, colours) = (decoder.orientation().map_err(e)?, profile(&mut decoder));
    let mut img = DynamicImage::from_decoder(decoder).map_err(e)?;
    img.apply_orientation(upright);
    Ok(if light { from_light(img) } else { on_screen(img, colours.as_ref()) })
}

/// The colours a picture file says it has, when they aren't plainly the screen's.
pub(crate) fn profile(decoder: &mut impl ImageDecoder) -> Option<ColorProfile> {
    ColorProfile::new_from_slice(&decoder.icc_profile().ok()??).ok()
}

/// Work on a picture's rows on all cores.
fn in_bands<A: Sync, B: Send>(from: &[A], to: &mut [B], row: (usize, usize), f: impl Fn(&[A], &mut [B]) + Sync) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let rows = (from.len() / row.0.max(1)).div_ceil(cores).max(64);
    std::thread::scope(|s| {
        for (a, b) in from.chunks(rows * row.0.max(1)).zip(to.chunks_mut(rows * row.1.max(1))) {
            let f = &f;
            s.spawn(move || f(a, b));
        }
    });
}

/// A picture's own colours as the screen's (sRGB).
pub(crate) fn on_screen(img: DynamicImage, colours: Option<&ColorProfile>) -> RgbaImage {
    use moxcms::{DataColorSpace, Layout};
    let Some(from) = colours else { return img.into_rgba8() };
    let (w, h) = (img.width(), img.height());
    let (to, how) = (ColorProfile::new_srgb(), Default::default());
    let (n, layout) = match from.color_space {
        DataColorSpace::Rgb => (4, Layout::Rgba),
        DataColorSpace::Gray if !img.color().has_color() => (2, Layout::GrayAlpha),
        _ => return img.into_rgba8(),
    };
    let row = (w as usize * n, w as usize * 4);
    let mut out = RgbaImage::new(w, h);
    // More than 8 bits a colour: rounded only at the end.
    if img.color().bytes_per_pixel() / img.color().channel_count() > 1 {
        let Ok(t) = from.create_transform_16bit(layout, &to, Layout::Rgba, how) else { return img.into_rgba8() };
        let px = if n == 4 { img.into_rgba16().into_raw() } else { img.into_luma_alpha16().into_raw() };
        in_bands(&px, &mut out, row, |a, b| {
            let mut deep = vec![0u16; b.len()];
            let _ = t.transform(a, &mut deep);
            for (b, d) in b.iter_mut().zip(deep) {
                *b = ((d as u32 + 128) / 257) as u8;
            }
        });
    } else {
        let Ok(t) = from.create_transform_8bit(layout, &to, Layout::Rgba, how) else { return img.into_rgba8() };
        let px = if n == 4 { img.into_rgba8().into_raw() } else { img.into_luma_alpha8().into_raw() };
        in_bands(&px, &mut out, row, |a, b| {
            let _ = t.transform(a, b);
        });
    }
    out
}

/// Light values (1 is white) as the screen's colours. What's brighter keeps its detail.
fn from_light(img: DynamicImage) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    // (Without transparency it stays so: a large photo has no room for more.)
    let (light, step) = match img {
        DynamicImage::ImageRgb32F(img) => (img.into_raw(), 3),
        img => (img.into_rgba32f().into_raw(), 4),
    };
    let peak = light.chunks_exact(step).flat_map(|p| [p[0], p[1], p[2]]).filter(|v| v.is_finite()).fold(1.0, f32::max);
    let tone = crate::gpu::Tone::picture(peak);
    let mut out = RgbaImage::new(w, h);
    in_bands(&light, &mut out, (w as usize * step, w as usize * 4), |a, b| {
        for (a, b) in a.chunks_exact(step).zip(b.chunks_exact_mut(4)) {
            let [r, g, b2] = tone.apply([a[0], a[1], a[2]].map(|v| v.min(peak)));
            b.copy_from_slice(&[r, g, b2, a.get(3).map_or(1.0, |a| *a)].map(|v| (v * 255.0).round() as u8));
        }
    });
    out
}

/// Save as the file name's kind says: png, jpg, webp, bmp, gif or ico.
pub fn save(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let bytes = match ext.as_str() {
        "png" => {
            let mut b = Vec::new();
            crate::tasks::png_bytes(img, false, &mut b)?;
            b
        }
        "jpg" | "jpeg" | "jfif" => crate::tasks::jpeg_bytes(&flatten(img, Rgba([255, 255, 255, 255])), jpeg_quality)?,
        "ico" => icon(img, &[16, 24, 32, 48, 64, 128, 256])?,
        _ => {
            let f = image::ImageFormat::from_extension(&ext).ok_or_else(|| format!("can't save .{ext} files"))?;
            let mut c = std::io::Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(img.clone()).write_to(&mut c, f).map_err(|e| e.to_string())?;
            c.into_inner()
        }
    };
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

fn over(d: &mut Rgba<u8>, s: &Rgba<u8>) {
    let a = s[3] as u32;
    for k in 0..3 {
        d[k] = ((s[k] as u32 * a + d[k] as u32 * (255 - a)) / 255) as u8;
    }
    d[3] = (a + d[3] as u32 * (255 - a) / 255) as u8;
}

fn flatten(img: &RgbaImage, back: Rgba<u8>) -> RgbaImage {
    let mut b = RgbaImage::from_pixel(img.width(), img.height(), back);
    for (d, s) in b.pixels_mut().zip(img.pixels()) {
        over(d, s);
    }
    b
}

/// Width or height 0 = keep the shape.
pub fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let (w, h) = match (w, h) {
        (0, 0) => (iw, ih),
        (w, 0) => (w, (ih as u64 * w as u64 / iw as u64).max(1) as u32),
        (0, h) => ((iw as u64 * h as u64 / ih as u64).max(1) as u32, h),
        x => x,
    };
    imageops::resize(img, w.min(20_000), h.min(20_000), FilterType::Lanczos3)
}

/// Makes pictures smaller for the screen. For the pictures of a video, one is kept: it's faster then.
#[derive(Default)]
pub(crate) struct Shrink {
    tool: fast_image_resize::Resizer,
    /// Every pixel is known to be solid.
    pub solid: bool,
}

impl Shrink {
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

/// Pictures one after the other, with a gap.
pub fn combine(list: &[RgbaImage], vertical: bool, gap: u32) -> Option<RgbaImage> {
    let n = list.len() as u32;
    if n == 0 {
        return None;
    }
    let sum = |f: fn(&RgbaImage) -> u32| list.iter().map(f).sum::<u32>() + gap * (n - 1);
    let max = |f: fn(&RgbaImage) -> u32| list.iter().map(f).max().unwrap_or(1);
    let (w, h) = if vertical { (max(|i| i.width()), sum(|i| i.height())) } else { (sum(|i| i.width()), max(|i| i.height())) };
    if w as u64 * h as u64 > 400_000_000 {
        return None;
    }
    let mut out = RgbaImage::new(w, h);
    let mut at = 0i64;
    for i in list {
        imageops::overlay(&mut out, i, if vertical { 0 } else { at }, if vertical { at } else { 0 });
        at += (if vertical { i.height() } else { i.width() } + gap) as i64;
    }
    Some(out)
}

/// Equal parts, left to right and top to bottom; leftover pixels go to the last ones.
pub fn split(img: &RgbaImage, cols: u32, rows: u32) -> Vec<RgbaImage> {
    let (cols, rows) = (cols.clamp(1, img.width().max(1)), rows.clamp(1, img.height().max(1)));
    let mut out = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            let (x, y) = (img.width() * c / cols, img.height() * r / rows);
            let (x2, y2) = (img.width() * (c + 1) / cols, img.height() * (r + 1) / rows);
            out.push(imageops::crop_imm(img, x, y, x2 - x, y2 - y).to_image());
        }
    }
    out
}

/// Text in the bottom right corner.
pub fn watermark(img: &RgbaImage, text: &str, size: f32, opacity: f32) -> Option<RgbaImage> {
    let mut pm = tiny_skia::Pixmap::new(img.width(), img.height())?;
    let a = (opacity.clamp(0.0, 1.0) * 255.0) as u8;
    let margin = size * 0.6;
    // Measured by drawing: the text is centred on a point that keeps it inside the margin.
    let width = text.chars().count() as f32 * size * 0.55;
    let pos = crate::icons::geo::Pos2::new(img.width() as f32 - margin - width / 2.0, img.height() as f32 - margin - size / 2.0);
    let d = (size / 18.0).max(1.0);
    crate::editor::draw_text(&mut pm, crate::icons::geo::Pos2::new(pos.x + d, pos.y + d), text, crate::icons::geo::Color32::BLACK, size, true);
    crate::editor::draw_text(&mut pm, pos, text, crate::icons::geo::Color32::WHITE, size, true);
    let mut out = img.clone();
    for (d, s) in out.pixels_mut().zip(pm.data().chunks_exact(4)) {
        let cover = s[3] as u32 * a as u32 / 255;
        if cover > 0 {
            for k in 0..3 {
                // Premultiplied text colour.
                let c = s[k] as u32 * 255 / s[3].max(1) as u32;
                d[k] = ((c * cover + d[k] as u32 * (255 - cover)) / 255) as u8;
            }
            d[3] = d[3].max(cover as u8);
        }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    Grey,
    Sepia,
    Invert,
    Brightness,
    Contrast,
    Blur,
    Sharpen,
    FlipH,
    FlipV,
    Rotate,
}

impl Effect {
    pub const ALL: [Effect; 10] =
        [Effect::Grey, Effect::Sepia, Effect::Invert, Effect::Brightness, Effect::Contrast, Effect::Blur, Effect::Sharpen, Effect::FlipH, Effect::FlipV, Effect::Rotate];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Grey => "Black and white",
            Effect::Sepia => "Sepia",
            Effect::Invert => "Invert colours",
            Effect::Brightness => "Brightness",
            Effect::Contrast => "Contrast",
            Effect::Blur => "Blur",
            Effect::Sharpen => "Sharpen",
            Effect::FlipH => "Mirror left-right",
            Effect::FlipV => "Mirror up-down",
            Effect::Rotate => "Rotate a quarter turn",
        }
    }

    /// The effect has a strength (-100 to 100, or 0 to 100).
    pub fn has_strength(self) -> bool {
        matches!(self, Effect::Brightness | Effect::Contrast | Effect::Blur | Effect::Sharpen)
    }
}

pub fn effect(img: &RgbaImage, e: Effect, strength: f32) -> RgbaImage {
    let mut out = img.clone();
    match e {
        Effect::Grey | Effect::Sepia => {
            for p in out.pixels_mut() {
                let y = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
                let c = if e == Effect::Grey { [y, y, y] } else { [y * 1.07, y * 0.87, y * 0.67] };
                for k in 0..3 {
                    p[k] = c[k].clamp(0.0, 255.0) as u8;
                }
            }
        }
        Effect::Invert => {
            for p in out.pixels_mut() {
                for k in 0..3 {
                    p[k] = 255 - p[k];
                }
            }
        }
        Effect::Brightness => out = imageops::brighten(&out, (strength * 1.5) as i32),
        Effect::Contrast => out = imageops::contrast(&out, strength),
        Effect::Blur => out = imageops::fast_blur(&out, (strength.abs() / 8.0).max(0.1)),
        Effect::Sharpen => out = imageops::unsharpen(&out, (strength.abs() / 30.0).max(0.3), 1),
        Effect::FlipH => imageops::flip_horizontal_in_place(&mut out),
        Effect::FlipV => imageops::flip_vertical_in_place(&mut out),
        Effect::Rotate => out = imageops::rotate90(&out),
    }
    out
}

/// The photo editor's adjustments, each -100..100 (0 = unchanged); sharpness 0..100.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Adjust {
    pub light: f32,
    pub contrast: f32,
    pub colour: f32,
    pub warmth: f32,
    pub sharpness: f32,
}

impl Adjust {
    pub fn is_none(&self) -> bool {
        *self == Adjust::default()
    }
}

/// Apply adjustments. Light bends the middle tones and keeps pure black and white; contrast turns
/// around the middle; colour scales how far each pixel is from its own grey.
pub fn adjust(img: &RgbaImage, a: &Adjust) -> RgbaImage {
    let gamma = 2f32.powf(-a.light / 100.0);
    let k = 1.0 + a.contrast / 100.0;
    let sat = 1.0 + a.colour / 100.0;
    let warm = a.warmth / 400.0;
    // One table per channel for light and contrast (the same for all pixels).
    let curve: Vec<f32> = (0..256)
        .map(|v| {
            let x = (v as f32 / 255.0).powf(gamma);
            ((x - 0.5) * k + 0.5).clamp(0.0, 1.0)
        })
        .collect();
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let mut c = [curve[p[0] as usize] + warm, curve[p[1] as usize], curve[p[2] as usize] - warm];
        let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        for v in &mut c {
            *v = (y + (*v - y) * sat).clamp(0.0, 1.0);
        }
        for i in 0..3 {
            p[i] = (c[i] * 255.0).round() as u8;
        }
    }
    if a.sharpness > 0.5 {
        out = imageops::unsharpen(&out, 1.0, (40.0 - a.sharpness * 0.38).max(1.0) as i32);
    }
    out
}

/// A coloured gradient around the picture, rounded corners and a soft shadow.
pub fn beautify(img: &RgbaImage, pad: u32, radius: f32, a: [u8; 3], b: [u8; 3]) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    let (ow, oh) = (w + pad * 2, h + pad * 2);
    let mut out = RgbaImage::from_fn(ow, oh, |x, y| {
        let t = (x as f32 / ow as f32 + y as f32 / oh as f32) / 2.0;
        let m = |k: usize| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t) as u8;
        Rgba([m(0), m(1), m(2), 255])
    });
    // How far a point is outside the rounded picture (negative inside).
    let r = radius.min(w.min(h) as f32 / 2.0).max(0.0);
    let dist = |x: f32, y: f32| {
        let qx = (x - w as f32 / 2.0).abs() - (w as f32 / 2.0 - r);
        let qy = (y - h as f32 / 2.0).abs() - (h as f32 / 2.0 - r);
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
    };
    let soft = (pad as f32 * 0.6).max(1.0);
    for y in 0..oh {
        for x in 0..ow {
            let (px, py) = (x as f32 - pad as f32 + 0.5, y as f32 - pad as f32 + 0.5);
            let d = out.get_pixel_mut(x, y);
            let s = 1.0 - (dist(px, py - soft * 0.2) / soft).clamp(0.0, 1.0);
            let dark = s * s * 0.45;
            for k in 0..3 {
                d[k] = (d[k] as f32 * (1.0 - dark)) as u8;
            }
            let cover = (0.5 - dist(px, py)).clamp(0.0, 1.0);
            if cover > 0.0 && x >= pad && y >= pad && x < pad + w && y < pad + h {
                let mut p = *img.get_pixel(x - pad, y - pad);
                p[3] = (p[3] as f32 * cover) as u8;
                over(d, &p);
            }
        }
    }
    out
}

/// A Windows icon holding these sizes (each stored as PNG).
pub fn icon(img: &RgbaImage, sizes: &[u32]) -> Result<Vec<u8>, String> {
    let mut pics = Vec::new();
    for s in sizes {
        // Fit inside a transparent square.
        let k = (*s as f32 / img.width() as f32).min(*s as f32 / img.height() as f32);
        let small = imageops::resize(img, ((img.width() as f32 * k) as u32).max(1), ((img.height() as f32 * k) as u32).max(1), FilterType::Lanczos3);
        let mut sq = RgbaImage::new(*s, *s);
        imageops::overlay(&mut sq, &small, ((s - small.width()) / 2) as i64, ((s - small.height()) / 2) as i64);
        let mut b = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(sq).write_to(&mut b, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        pics.push((*s, b.into_inner()));
    }
    let mut out = vec![0, 0, 1, 0];
    out.extend_from_slice(&(pics.len() as u16).to_le_bytes());
    let mut at = 6 + 16 * pics.len() as u32;
    for (s, b) in &pics {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        at += b.len() as u32;
    }
    for (_, b) in pics {
        out.extend_from_slice(&b);
    }
    Ok(out)
}

/// How two pictures differ: share of identical pixels, and a picture of the differences.
pub fn compare(a: &RgbaImage, b: &RgbaImage) -> Result<(f64, RgbaImage), String> {
    if a.dimensions() != b.dimensions() {
        return Err(format!("the pictures have different sizes ({}×{} and {}×{})", a.width(), a.height(), b.width(), b.height()));
    }
    let same = a.pixels().zip(b.pixels()).filter(|(x, y)| x == y).count();
    Ok((same as f64 / (a.width() as f64 * a.height() as f64), crate::testimage::difference_picture(a, b)))
}

/// The endings of the pictures `strip` takes.
pub const STRIPPED: &[&str] = &[
    "png", "jpg", "jpeg", "webp",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];

/// Camera data that only says which way up a picture is, when the file says so.
fn only_turn(path: &Path) -> Option<[u8; 26]> {
    let mut decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = decoder.orientation().ok()?.to_exif();
    let mut data = *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
    data[19] = turn;
    (turn != 1).then_some(data)
}

/// The picture again without anything but its pixels and which way up it is (no camera data, places,
/// comments). An iPhone photo becomes a JPEG.
pub fn strip(path: &Path) -> Result<PathBuf, String> {
    if is_photo(path) {
        let out = beside(path, "no metadata", "jpg");
        save(&open(path)?, &out, 100)?;
        return Ok(out);
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let turn = only_turn(path);
    // (What it is, not what its name says.)
    let (clean, ext) = match image::guess_format(&data) {
        Ok(image::ImageFormat::Jpeg) => (strip_jpeg(&data, turn), "jpg"),
        Ok(image::ImageFormat::Png) => (strip_png(&data, turn), "png"),
        Ok(image::ImageFormat::WebP) => (strip_webp(&data, turn), "webp"),
        _ => return Err(format!("only {} files", STRIPPED.join(", "))),
    };
    let out = beside(path, "no metadata", ext);
    std::fs::write(&out, clean.ok_or("the picture is damaged")?).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Only what makes the picture is kept, copied as it is. What comes after its end goes too: phones
/// put a short video or more pictures there, with a place of their own.
fn strip_jpeg(d: &[u8], mut turn: Option<[u8; 26]>) -> Option<Vec<u8>> {
    if !d.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        // (Any number of these may stand before a marker.)
        if m == 0xFF {
            i += 1;
            continue;
        }
        let end = i + 2 + u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let body = d.get(i + 4..end)?;
        // JFIF (APP0), the colour profile (APP2) and Adobe's colour marker (APP14) change how the
        // picture looks. The other APPs and comments go.
        let keep = match m {
            0xE0 => body.starts_with(b"JFIF\0"),
            0xE2 => body.starts_with(b"ICC_PROFILE\0"),
            0xEE => true,
            0xE1..=0xEF | 0xFE => false,
            _ => true,
        };
        if keep {
            // (JFIF comes first.)
            if let Some(t) = turn.take_if(|_| m != 0xE0) {
                out.extend_from_slice(&[0xFF, 0xE1, 0, 2 + 6 + 26]);
                out.extend_from_slice(b"Exif\0\0");
                out.extend_from_slice(&t);
            }
            out.extend_from_slice(&d[i..end]);
        }
        i = end;
        if m == 0xDA {
            // The picture's data goes on until a marker other than those that are part of it.
            let next = d[i..].windows(2).position(|w| w[0] == 0xFF && !matches!(w[1], 0 | 0xD0..=0xD7 | 0xFF));
            let Some(next) = next.map(|n| i + n) else {
                // (The file was cut off.)
                out.extend_from_slice(&d[i..]);
                return Some(out);
            };
            out.extend_from_slice(&d[i..next]);
            i = next;
            if d[i + 1] == 0xD9 {
                out.extend_from_slice(&[0xFF, 0xD9]);
                return Some(out);
            }
        }
    }
    None
}

/// Only the parts that make the picture are kept.
fn strip_png(d: &[u8], mut turn: Option<[u8; 26]>) -> Option<Vec<u8>> {
    if !d.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut out = d[..8].to_vec();
    let mut i = 8;
    while i + 12 <= d.len() {
        let len = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        let end = i.checked_add(12)?.checked_add(len)?;
        if end > d.len() {
            return None;
        }
        const KEPT: [&[u8; 4]; 18] = [
            b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"mDCV", b"cLLI", b"sBIT", b"bKGD", b"pHYs", b"acTL", b"fcTL", b"fdAT",
        ];
        if KEPT.iter().any(|k| d[i + 4..i + 8] == **k) {
            out.extend_from_slice(&d[i..end]);
        }
        // (Right after the first one, the header.)
        if let Some(t) = turn.take() {
            let named = [&b"eXIf"[..], &t].concat();
            out.extend_from_slice(&26u32.to_be_bytes());
            out.extend_from_slice(&named);
            out.extend_from_slice(&(!crc32(!0, &named)).to_be_bytes());
        }
        if &d[i + 4..i + 8] == b"IEND" {
            return Some(out);
        }
        i = end;
    }
    None
}

/// Only the parts that make the picture are kept.
fn strip_webp(d: &[u8], turn: Option<[u8; 26]>) -> Option<Vec<u8>> {
    if d.get(..4) != Some(b"RIFF") || d.get(8..12) != Some(b"WEBP") {
        return None;
    }
    const CAMERA: u8 = 0x08;
    const XMP: u8 = 0x04;
    let mut out = d[..12].to_vec();
    let mut i = 12;
    while i + 8 <= d.len() {
        let len = u32::from_le_bytes(d[i + 4..i + 8].try_into().ok()?) as usize;
        let end = (i + 8).checked_add(len)?;
        let part = d.get(i..end)?;
        if [b"VP8X", b"VP8 ", b"VP8L", b"ALPH", b"ANIM", b"ANMF", b"ICCP"].iter().any(|k| part[..4] == **k) {
            let at = out.len();
            out.extend_from_slice(part);
            out.resize(out.len() + len % 2, 0);
            if &part[..4] == b"VP8X" && len > 0 {
                out[at + 8] = out[at + 8] & !(CAMERA | XMP) | if turn.is_some() { CAMERA } else { 0 };
            }
        }
        i = end + len % 2;
    }
    if let Some(t) = turn {
        out.extend_from_slice(b"EXIF\x1a\0\0\0");
        out.extend_from_slice(&t);
    }
    let size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}

/// A picture's size the way it's shown, without unpacking it. (Not an iPhone photo's.)
pub fn size(path: &Path) -> Option<(u32, u32)> {
    use image::metadata::Orientation::{Rotate270, Rotate270FlipH, Rotate90, Rotate90FlipH};
    let mut decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    let on_its_side = matches!(decoder.orientation(), Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH));
    Some(if on_its_side { (h, w) } else { (w, h) })
}

/// What a file says about itself: size, dates, picture size, PNG texts, camera data.
pub fn metadata(path: &Path) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Ok(m) = std::fs::metadata(path) {
        v.push(("Size".into(), format!("{} bytes", m.len())));
        if let Ok(t) = m.modified() {
            v.push(("Changed".into(), crate::history::local_time_text(t)));
        }
    }
    let size = if is_photo(path) { open(path).ok().map(|p| p.dimensions()) } else { size(path) };
    if let Some((w, h)) = size {
        v.push(("Picture".into(), format!("{w} × {h}")));
    }
    // (Any file can be asked about, also a video of many GB: what is said in a picture stands early in it.)
    let mut data = Vec::new();
    if std::fs::File::open(path).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 256 << 20), &mut data)).is_err() {
        return v;
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut i = 8;
        while i + 12 <= data.len() {
            let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
            let Some(body) = data.get(i + 8..(i + 8).saturating_add(len)) else { break };
            if &data[i + 4..i + 8] == b"tEXt" {
                let s: String = body.iter().map(|b| if *b == 0 { '=' } else { *b as char }).take(400).collect();
                let (k, t) = s.split_once('=').unwrap_or(("Text", &s));
                v.push((k.to_string(), t.to_string()));
            }
            i += 12 + len;
        }
    }
    // (Some programs write it with small faults. What can be read is shown.)
    let read = exif::Reader::new().continue_on_error(true).read_from_container(&mut std::io::Cursor::new(&data));
    if let Ok(x) = read.or_else(|e| e.distill_partial_result(|_| {})) {
        for f in x.fields().take(80) {
            v.push((f.tag.to_string(), f.display_value().with_unit(&x).to_string().chars().take(200).collect()));
        }
    }
    v
}

/// CRC-32 so far (it starts with all ones, and is turned over at the end).
fn crc32(so_far: u32, data: &[u8]) -> u32 {
    data.iter().fold(so_far, |crc, b| (0..8).fold(crc ^ *b as u32, |crc, _| if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 }))
}

/// SHA-256, SHA-1, MD5 and CRC-32 of a file, read in pieces.
pub fn hashes(path: &Path) -> Result<Vec<(&'static str, String)>, String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let (mut s256, mut s1, mut m5) = (sha2::Sha256::new(), sha1::Sha1::new(), md5::Md5::new());
    let mut crc = 0xFFFF_FFFFu32;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        s256.update(&buf[..n]);
        s1.update(&buf[..n]);
        m5.update(&buf[..n]);
        crc = crc32(crc, &buf[..n]);
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    Ok(vec![("SHA-256", hex(&s256.finalize())), ("SHA-1", hex(&s1.finalize())), ("MD5", hex(&m5.finalize())), ("CRC-32", format!("{:08x}", crc ^ 0xFFFF_FFFF))])
}

/// A folder's contents as an indented text list with sizes.
pub fn folder_list(dir: &Path) -> String {
    fn walk(d: &Path, depth: usize, out: &mut String, n: &mut usize) -> u64 {
        let mut total = 0;
        let Ok(rd) = std::fs::read_dir(d) else { return 0 };
        let mut list: Vec<_> = rd.flatten().collect();
        list.sort_by_key(|e| e.file_name());
        for e in list {
            *n += 1;
            if *n > 100_000 || depth > 60 {
                return total;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let pad = "  ".repeat(depth);
            // Links aren't followed.
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    let mut inner = String::new();
                    let size = walk(&e.path(), depth + 1, &mut inner, n);
                    out.push_str(&format!("{pad}{name}\\  ({size} bytes)\n{inner}"));
                    total += size;
                }
                Ok(t) if t.is_file() => {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push_str(&format!("{pad}{name}  ({size} bytes)\n"));
                    total += size;
                }
                _ => {}
            }
        }
        total
    }
    let mut out = String::new();
    let mut n = 0;
    let total = walk(dir, 1, &mut out, &mut n);
    format!("{}  ({total} bytes, {n} item{})\n{out}", dir.display(), crate::ui::s_of(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjustments() {
        let img = RgbaImage::from_fn(16, 1, |x, _| Rgba([(x * 17) as u8, 128, (255 - x * 17) as u8, 255]));
        assert_eq!(adjust(&img, &Adjust::default()).as_raw(), img.as_raw(), "nothing set: the same picture");
        let lighter = adjust(&img, &Adjust { light: 50.0, ..Default::default() });
        assert!(lighter.get_pixel(5, 0)[1] > 128 && lighter.get_pixel(0, 0)[0] == 0, "middle lighter, black stays black");
        let grey = adjust(&img, &Adjust { colour: -100.0, ..Default::default() });
        assert!(grey.pixels().all(|p| p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1));
        let warm = adjust(&img, &Adjust { warmth: 100.0, ..Default::default() });
        assert!(warm.get_pixel(8, 0)[0] > img.get_pixel(8, 0)[0] && warm.get_pixel(8, 0)[2] < img.get_pixel(8, 0)[2]);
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

    fn pic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, (x ^ y) as u8, 255]))
    }

    #[test]
    fn sizes_parts_and_joins() {
        let a = pic(100, 40);
        assert_eq!(resize(&a, 50, 0).dimensions(), (50, 20));
        assert_eq!(resize(&a, 0, 80).dimensions(), (200, 80));
        let parts = split(&a, 3, 2);
        assert_eq!(parts.len(), 6);
        assert_eq!(parts.iter().take(3).map(|p| p.width()).sum::<u32>(), 100);
        // Split sideways and joined again is the same picture.
        assert_eq!(combine(&split(&a, 4, 1), false, 0).unwrap(), a);
        assert_eq!(combine(&split(&a, 1, 4), true, 0).unwrap(), a);
        assert_eq!(combine(&[a.clone(), a.clone()], true, 10).unwrap().dimensions(), (100, 90));
        assert!(combine(&[], true, 0).is_none());
    }

    #[test]
    fn effects_and_looks() {
        let a = pic(64, 48);
        assert_eq!(effect(&effect(&a, Effect::Invert, 0.0), Effect::Invert, 0.0), a);
        assert_eq!(effect(&effect(&a, Effect::FlipH, 0.0), Effect::FlipH, 0.0), a);
        assert_eq!(effect(&a, Effect::Rotate, 0.0).dimensions(), (48, 64));
        let g = effect(&a, Effect::Grey, 0.0);
        assert!(g.pixels().all(|p| p[0] == p[1] && p[1] == p[2]));
        for e in Effect::ALL {
            let _ = effect(&a, e, 40.0);
        }
        let b = beautify(&a, 20, 8.0, [80, 40, 200], [20, 160, 220]);
        assert_eq!(b.dimensions(), (104, 88));
        assert_eq!(b.get_pixel(52, 44), a.get_pixel(32, 24));
        let w = watermark(&pic(300, 100), "Sharecrab", 24.0, 0.8).unwrap();
        assert!(compare(&w, &pic(300, 100)).unwrap().0 < 1.0);
        assert_eq!(compare(&a, &a).unwrap().0, 1.0);
        assert!(compare(&a, &pic(3, 3)).is_err());
    }

    #[test]
    fn icons_hashes_and_metadata() {
        let ico = icon(&pic(300, 200), &[16, 256]).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        let at = u32::from_le_bytes(ico[18..22].try_into().unwrap()) as usize;
        assert_eq!(image::load_from_memory(&ico[at..]).unwrap().width(), 16);
        let dir = std::env::temp_dir().join(format!("sharecrab-tools-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        let t = dir.join("inner").join("a.txt");
        std::fs::write(&t, b"123456789").unwrap();
        let h = hashes(&t).unwrap();
        assert_eq!(h[0].1, "15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225");
        assert_eq!(h[1].1, "f7c3bc1d808e04732adf679965ccc34ca7ae3441");
        assert_eq!(h[2].1, "25f9e794323b453885f5181f1b624d0b");
        assert_eq!(h[3].1, "cbf43926");
        assert!(folder_list(&dir).contains("a.txt  (9 bytes)"));
        // A JPEG with a comment loses it and keeps every pixel.
        let j = dir.join("p.jpg");
        save(&pic(40, 30), &j, 90).unwrap();
        let mut d = std::fs::read(&j).unwrap();
        d.splice(2..2, [0xFF, 0xFE, 0, 8, b's', b'e', b'c', b'r', b'e', b't']);
        std::fs::write(&j, &d).unwrap();
        let clean = strip(&j).unwrap();
        let c = std::fs::read(&clean).unwrap();
        assert!(!c.windows(6).any(|w| w == b"secret"));
        assert_eq!(image::open(&clean).unwrap().to_rgba8(), image::open(&j).unwrap().to_rgba8());
        // A photo that lies on its side in the file still stands upright, but says nothing else.
        const SIDE: &[u8] = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0a place";
        for ext in ["png", "webp"] {
            use image::ImageEncoder;
            let file = dir.join(format!("side.{ext}"));
            let out = std::fs::File::create(&file).unwrap();
            let px = pic(40, 30);
            let kind = image::ExtendedColorType::Rgba8;
            if ext == "png" {
                let mut e = image::codecs::png::PngEncoder::new(out);
                e.set_exif_metadata(SIDE.to_vec()).unwrap();
                e.write_image(&px, 40, 30, kind).unwrap();
            } else {
                let mut e = image::codecs::webp::WebPEncoder::new_lossless(out);
                e.set_exif_metadata(SIDE.to_vec()).unwrap();
                e.write_image(&px, 40, 30, kind).unwrap();
            }
            let upright = open(&file).unwrap();
            assert_eq!((upright.dimensions(), size(&file)), ((30, 40), Some((30, 40))), "{ext}");
            let to = strip(&file).unwrap();
            assert!(!std::fs::read(&to).unwrap().windows(7).any(|w| w == b"a place"), "{ext}");
            assert_eq!(open(&to).unwrap(), upright, "{ext}");
        }
        let side = dir.join("side.jpg");
        let mut d = std::fs::read(&clean).unwrap();
        let app1 = [&[0xFF, 0xE1, 0, 41][..], b"Exif\0\0", b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0", b"a place"].concat();
        d.splice(2..2, app1[..].iter().copied());
        // (A phone's list of more pictures, and one of them after the end.)
        d.splice(2..2, *b"\xFF\xE2\0\x0DMPF\0a place");
        d.extend_from_slice(b"a place");
        std::fs::write(&side, &d).unwrap();
        let upright = open(&side).unwrap();
        assert_eq!((upright.dimensions(), size(&side)), ((30, 40), Some((30, 40))));
        let to = strip(&side).unwrap();
        assert!(!std::fs::read(&to).unwrap().windows(7).any(|w| w == b"a place"));
        assert_eq!(open(&to).unwrap(), upright);
        // Nothing is overwritten: the next result gets a number.
        assert_ne!(strip(&j).unwrap(), clean);
        for ext in ["png", "webp", "bmp", "ico", "gif"] {
            let p = dir.join(format!("x.{ext}"));
            match save(&pic(40, 30), &p, 90) {
                Ok(()) => assert!(p.metadata().unwrap().len() > 50),
                Err(e) => panic!("{ext}: {e}"),
            }
        }
        // A JPEG shows white where the picture is see-through, whichever ending it has.
        for ext in ["jpg", "jfif"] {
            let p = dir.join(format!("x.{ext}"));
            save(&RgbaImage::new(16, 16), &p, 90).unwrap();
            let least = *image::open(&p).unwrap().to_rgb8().iter().min().unwrap();
            assert_eq!(least, 255, "{ext}");
        }
        assert!(metadata(&dir.join("x.png")).iter().any(|m| m.1 == "40 × 30"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod colour_tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder};
    use moxcms::ColorProfile;

    fn near(got: &RgbaImage, want: [u8; 3], what: &str) {
        let p = got.get_pixel(1, 1);
        assert!((0..3).all(|c| p[c].abs_diff(want[c]) <= 1) && p[3] == 255, "{what}: {p:?} for {want:?}");
    }

    /// Photos are shown in the colours their profile means, in every kind of file that can hold one;
    /// pictures without one stay exactly as they are.
    #[test]
    fn colour_profiles_are_used() {
        let dir = std::env::temp_dir().join(format!("sharecrab-icc-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        let (w, h) = (64, 48);
        let rgb = [200u8, 80, 60].repeat((w * h) as usize);
        let deep: Vec<u8> = [200u16, 80, 60].map(|v| v * 257).iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>().repeat((w * h) as usize);
        let write = |name: &str, icc: Option<&Vec<u8>>, px: &[u8], kind| {
            let file = dir.join(name);
            let out = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
            macro_rules! with {
                ($e:expr) => {{
                    let mut e = $e;
                    if let Some(icc) = icc {
                        e.set_icc_profile(icc.clone()).unwrap();
                    }
                    e.write_image(px, w, h, kind).unwrap();
                }};
            }
            match name.rsplit('.').next().unwrap() {
                "png" => with!(image::codecs::png::PngEncoder::new(out)),
                "webp" => with!(image::codecs::webp::WebPEncoder::new_lossless(out)),
                _ => with!(image::codecs::jpeg::JpegEncoder::new_with_quality(out, 100)),
            }
            open(&file).unwrap()
        };
        for name in ["a.png", "a.webp", "a.jpg"] {
            near(&write(name, Some(&p3), &rgb, ExtendedColorType::Rgb8), [216, 69, 50], name);
            // Without its personal details it still has them.
            let clean = strip(&dir.join(name)).unwrap();
            assert!(std::fs::read(&clean).unwrap().windows(4).any(|w| w == b"ICC_" || w == b"ICCP" || w == b"iCCP"), "{name}");
            near(&open(&clean).unwrap(), [216, 69, 50], name);
            near(&write(name, None, &rgb, ExtendedColorType::Rgb8), [200, 80, 60], name);
            near(&write(name, Some(&vec![7; 300]), &rgb, ExtendedColorType::Rgb8), [200, 80, 60], "a broken profile");
        }
        near(&write("deep.png", Some(&p3), &deep, ExtendedColorType::Rgb16), [216, 69, 50], "16 bits");
        // A PNG can also tell its colours without a profile.
        let mut png = std::fs::read(dir.join("a.png")).unwrap();
        let told: Vec<u8> = [&b"gAMA\0\0\xB1\x8F"[..], b"cHRM\0\0\x7A\x26\0\0\x80\x84\0\0\xFA\0\0\0\x80\xE8\0\0\x75\x30\0\0\xEA\x60\0\0\x3A\x98\0\0\x17\x70", b"sRGB\0", b"cICP\x0C\x0D\0\x01"]
            .iter()
            .flat_map(|c| [&(c.len() as u32 - 4).to_be_bytes()[..], c, &(!crc32(!0, c)).to_be_bytes()].concat())
            .collect();
        png.splice(33..33, told.iter().copied());
        std::fs::write(dir.join("told.png"), &png).unwrap();
        assert_eq!(std::fs::read(strip(&dir.join("told.png")).unwrap()).unwrap(), png);
        // Grey ones have profiles too: linear light, here.
        let grey = ColorProfile::new_gray_with_gamma(1.0).encode().unwrap();
        near(&write("grey.png", Some(&grey), &vec![46; (w * h) as usize], ExtendedColorType::L8), [118; 3], "grey");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HDR and EXR files hold light: middle grey looks middle grey, and what's brighter than white
    /// still differs.
    #[test]
    fn light_values_are_shown_right() {
        let dir = std::env::temp_dir().join(format!("sharecrab-light-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        for bright in [1.0f32, 8.0] {
            let light = [0.18, 0.5, 1.0, bright];
            let img = image::Rgb32FImage::from_fn(8, 8, |x, _| image::Rgb([light[x as usize / 2]; 3]));
            for name in ["a.hdr", "a.exr"] {
                let file = dir.join(name);
                image::DynamicImage::from(img.clone()).save(&file).unwrap();
                let got = open(&file).unwrap();
                let v = [0, 2, 4, 6].map(|x| got.get_pixel(x, 0)[1]);
                println!("{name} up to {bright}: {v:?}");
                assert!(v[0].abs_diff(118) <= 1 && v[1].abs_diff(188) <= 1, "{name}: {v:?}");
                assert!(v[3] == 255 && if bright > 1.0 { (235..250).contains(&v[2]) } else { v[2] == 255 }, "{name}: {v:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod corner_tests {
    /// A solid pixel, a shadow and nothing, each over white and over black.
    #[test]
    fn what_differs_over_white_and_black_is_see_through() {
        let row = |px: [[u8; 3]; 3]| image::RgbaImage::from_fn(3, 1, |x, _| image::Rgba([px[x as usize][0], px[x as usize][1], px[x as usize][2], 255]));
        let white = row([[10, 200, 30], [155, 155, 155], [255; 3]]);
        let black = row([[10, 200, 30], [0; 3], [0; 3]]);
        let grey = row([[10, 200, 30], [78, 78, 78], [128; 3]]);
        let out = super::see_through(&[white, black, grey]).unwrap();
        assert_eq!(out.dimensions(), (2, 1), "cut to what's there");
        assert_eq!((out.get_pixel(0, 0).0, out.get_pixel(1, 0).0), ([10, 200, 30, 255], [0, 0, 0, 100]));
        assert!(super::see_through(&[row([[255; 3]; 3]), row([[0; 3]; 3]), row([[128; 3]; 3])]).is_none());
        // What moved between the pictures is no hole: it's as it was last.
        let moved = [[[240; 3]; 3], [[240; 3], [20; 3], [20; 3]], [[240; 3], [20; 3], [240; 3]]].map(row);
        let out = super::see_through(&moved).unwrap();
        assert_eq!([0, 1, 2].map(|x| out.get_pixel(x, 0).0), [[240, 240, 240, 255], [20, 20, 20, 255], [240, 240, 240, 255]]);
    }

    /// Round window corners: the very corner is see-through, the middle and edges' centres aren't.
    #[test]
    fn round_corners_clear_only_the_corners() {
        let mut img = image::RgbaImage::from_pixel(100, 60, image::Rgba([10, 20, 30, 255]));
        super::round_corners(&mut img, 8.0);
        for (x, y) in [(0, 0), (99, 0), (0, 59), (99, 59)] {
            assert_eq!(img.get_pixel(x, y)[3], 0, "corner {x},{y}");
        }
        for (x, y) in [(50, 30), (50, 0), (0, 30), (8, 8), (91, 51)] {
            assert_eq!(img.get_pixel(x, y)[3], 255, "inside {x},{y}");
        }
        // The colours stay; only how see-through they are changes.
        assert_eq!(&img.get_pixel(0, 0).0[..3], &[10, 20, 30]);
    }
}

pub(crate) mod viewer {
    //! The viewer: a window of the running Sharecrab for a picture opened there, else a program of its
    //! own. That one never starts a second tray host, runs setup, or changes startup or hotkey preferences.
    use crate::icons::{close_popup, geo::Color32, icon, lit, menu_open, mouse_used, pal, text_font, Fitted, Room, Tipped, BODY};
    use gpui::{
        div, img, prelude::*, px, rgb, size, App, Context, ObjectFit, RenderImage,
        StyledImage, Window, WindowBounds, WindowOptions,
    };
    use super::{on_screen, profile, LIMIT};
    use crate::convert::Format;
    use image::{AnimationDecoder, Frame, ImageDecoder};
    use moxcms::ColorProfile;

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{
        io::BufReader,
        path::{Path, PathBuf},
        sync::Arc,
    };

    /// The files it opens.
    pub const IMAGES: &[&str] = &[
        "png", "apng", "jpg", "jpeg", "jfif", "bmp", "gif", "webp", "tif", "tiff", "ico", "tga", "ppm",
        "pgm", "pbm", "pam", "pnm", "qoi", "hdr", "exr", "dds", "ff", "svg",
        #[cfg(any(windows, feature = "heic"))] "heic",
        #[cfg(any(windows, feature = "heic"))] "heif",
    ];
    pub const VIDEOS: &[&str] = &["mp4", "m4v", "mov", "mkv", "3gp", "webm", "wmv", "avi", "mpg", "mpeg", "m2ts"];

    static PREFERRED: AtomicBool = AtomicBool::new(false);
    /// The running Sharecrab, when this is it.
    static HERE: std::sync::OnceLock<Arc<crate::tasks::Shared>> = std::sync::OnceLock::new();

    pub fn set_preferred(on: bool) {
        PREFERRED.store(on, Ordering::Relaxed);
    }

    /// From now on pictures open in this program: a new one takes far longer to start.
    pub fn open_here(shared: Arc<crate::tasks::Shared>) {
        let _ = HERE.set(shared);
    }

    /// In a program of its own, in the place of the viewer window `instead` when there is one.
    /// `instead`: the window it takes the place of, and that one's place from before it filled the screen.
    /// Then whether it fills the screen.
    fn launch(path: &Path, instead: Option<(isize, Place, bool)>) -> std::io::Result<crate::tasks::Started> {
        let instead = instead.map(|(w, p, full)| [w.to_string(), p.map(|n| n.to_string()).join(","), if full { FULL.into() } else { String::new() }]);
        crate::sys::files::own_program()
            .and_then(|exe| crate::tasks::Started::new(std::process::Command::new(exe).arg("--view").arg(path).args(instead.into_iter().flatten())))
    }

    fn is_video(path: &Path) -> bool {
        VIDEOS.contains(&extension(path).as_str())
    }

    /// Videos and GIFs play in a program of their own: a damaged one can't stop the hotkeys or a recording.
    fn plays(path: &Path) -> bool {
        is_video(path) || is_gif(path)
    }

    pub fn known(path: &Path) -> bool {
        let ext = extension(path);
        IMAGES.iter().chain(VIDEOS).any(|e| ext == *e)
    }

    pub fn supported_file(path: &Path) -> bool {
        known(path) && path.is_file()
    }

    /// A Sharecrab that was started with these arguments is a viewer (see `main`).
    pub fn is_viewer(args: &[std::ffi::OsString]) -> bool {
        args.first().is_some_and(|a| a == "--view" || args.len() == 1 && known(Path::new(a)))
    }

    /// The pictures and videos in this file's folder, in the order the file manager sorts names. The file
    /// itself has its place among them also when it's gone.
    fn folder_files(path: &Path) -> Vec<PathBuf> {
        let Some(entries) = path.parent().and_then(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
        let mut files: Vec<_> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_dir())).map(|e| e.path()).filter(|p| known(p)).collect();
        if !files.iter().any(|p| p.file_name() == path.file_name()) {
            files.push(path.to_path_buf());
        }
        files.sort_by_cached_key(|p| crate::sys::files::by_name(p));
        files
    }

    /// The next (or previous) file in the folder; after the last comes the first.
    fn neighbour(path: &Path, forward: bool) -> Option<PathBuf> {
        let files = folder_files(path);
        let at = files.iter().position(|p| p.file_name() == path.file_name())?;
        let to = if forward { at + 1 } else { at + files.len() - 1 } % files.len();
        (to != at).then(|| files[to].clone())
    }

    /// Open a picture of any kind the viewer knows in the running Sharecrab's editor, or start it.
    fn edit(path: &Path) {
        if let Some(app) = HERE.get() {
            app.send(crate::tasks::Event::EditFile(path.to_path_buf()));
        } else if let Ok(exe) = crate::sys::files::program_now() {
            let _ = crate::tasks::Started::new(std::process::Command::new(exe).arg("--edit").arg(path));
        }
    }

    /// Into the Recycle Bin. Where there is none (a USB stick, a network folder), Windows asks
    /// before it deletes for good; it also says what went wrong. True: the file is gone.
    pub fn recycle(path: &Path, owner: isize) -> bool {
        // Its text goes from the search before, and once more after: Windows may ask something, and
        // meanwhile others may read and keep text.
        crate::squeeze::forget(path);
        let index = crate::textindex::Index::new();
        index.change(&[path], || ());
        // A thread of its own: Windows may ask something there.
        let gone = std::thread::scope(|s| s.spawn(|| crate::sys::files::recycle(path, owner)).join().unwrap_or(false));
        index.change(&[path], || ());
        gone
    }

    pub fn open_preferred(path: &Path) -> bool {
        if !PREFERRED.load(Ordering::Relaxed) || !supported_file(path) {
            return false;
        }
        match HERE.get() {
            Some(app) if !plays(path) => {
                app.send(crate::tasks::Event::View(path.to_path_buf()));
                true
            }
            _ => launch(path, None).is_ok(),
        }
    }

    fn frames(input: image::Frames<'_>, colours: Option<ColorProfile>, most: usize) -> Result<Vec<Frame>, String> {
        let mut result = Vec::new();
        let mut left = LIMIT;
        for frame in input.take(most) {
            let frame = frame.map_err(|e| e.to_string())?;
            left = left
                .checked_sub(frame.buffer().as_raw().len() as u64)
                .ok_or("Animation exceeds the 512 MiB decoded frame limit")?;
            let (delay, left, top) = (frame.delay(), frame.left(), frame.top());
            result.push(Frame::from_parts(on_screen(frame.into_buffer().into(), colours.as_ref()), left, top, delay));
        }
        if result.is_empty() {
            return Err("Empty animation".into());
        }
        Ok(result)
    }

    /// A picture file's frames, `most` at most.
    fn decode(path: &Path, most: usize) -> Result<Vec<Frame>, String> {
        let file = || {
            std::fs::File::open(path)
                .map(BufReader::new)
                .map_err(|e| e.to_string())
        };
        if super::is_photo(path) {
            return Ok(vec![Frame::new(super::photo(path)?)]);
        }
        match extension(path).as_str() {
            "svg" => {
                let mut options = resvg::usvg::Options::default();
                // SVG files opened from Explorer must not read linked local files.
                options.image_href_resolver.resolve_string = Box::new(|_, _| None);
                options.fontdb_mut().load_system_fonts();
                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                let tree = resvg::usvg::Tree::from_data(&bytes, &options).map_err(|e| e.to_string())?;
                let size = tree.size().to_int_size();
                let (w, h) = (size.width(), size.height());
                if u64::from(w) * u64::from(h) > LIMIT / 4 {
                    return Err("SVG is too large".into());
                }
                let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or("Invalid SVG dimensions")?;
                resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
                return Ok(vec![Frame::new(crate::icons::straight(pixmap))]);
            }
            "webp" => {
                let mut d = image::codecs::webp::WebPDecoder::new(file()?).map_err(|e| e.to_string())?;
                if d.has_animation() {
                    let colours = profile(&mut d);
                    return frames(d.into_frames(), colours, most);
                }
            }
            "png" | "apng" => {
                let mut d = image::codecs::png::PngDecoder::new(file()?).map_err(|e| e.to_string())?;
                if d.is_apng().unwrap_or(false) {
                    let colours = profile(&mut d);
                    return frames(d.apng().map_err(|e| e.to_string())?.into_frames(), colours, most);
                }
            }
            _ => {}
        }
        Ok(vec![Frame::new(super::read(path)?)])
    }

    fn extension(path: &Path) -> String {
        path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase()
    }

    /// A picture file as one picture (an animation's first frame).
    pub fn still(path: &Path) -> Result<image::RgbaImage, String> {
        let mut frames = if HERE.get().is_some() { decoded_by_other(path, true)? } else { decode(path, 1)? };
        Ok(frames.swap_remove(0).into_buffer())
    }

    /// As the window draws them: blue, green, red, and no larger than the graphics card can.
    fn frames_to_draw(path: &Path) -> Result<Vec<Frame>, String> {
        const MOST: u32 = crate::icons::MOST_DRAWN;
        let mut data = decode(path, usize::MAX)?;
        for frame in &mut data {
            let (w, h) = frame.buffer().dimensions();
            if w.max(h) > MOST {
                let to = |side: u32| (side as u64 * MOST as u64 / w.max(h) as u64).max(1) as u32;
                let small = image::imageops::resize(frame.buffer(), to(w), to(h), image::imageops::FilterType::Triangle);
                *frame = Frame::from_parts(small, 0, 0, frame.delay());
            }
            for p in frame.buffer_mut().pixels_mut() {
                p.0.swap(0, 2);
            }
        }
        Ok(data)
    }

    /// In the running Sharecrab (`here`) another program reads the file: a damaged or huge one
    /// that stops it doesn't stop the hotkeys or a recording.
    fn picture(path: &Path, here: bool) -> Result<Arc<RenderImage>, String> {
        let data = if here { decoded_by_other(path, false)? } else { frames_to_draw(path)? };
        Ok(crate::icons::frames_to_show(data))
    }

    /// `--decode`: the picture goes to the program that asked. For each frame six numbers (width,
    /// height, place, how long it shows as a fraction), then its pixels. No width: what went wrong.
    /// `still`: only the first frame, not turned into what the window draws.
    pub fn decode_for_other(path: &Path, still: bool) -> std::io::Result<()> {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let mut head = |n: [u32; 6], data: &[u8]| {
            out.write_all(&n.map(u32::to_le_bytes).concat())?;
            // (In parts: the standard output looks through each for its last line.)
            data.chunks(1 << 20).try_for_each(|d| out.write_all(d))?;
            out.flush()
        };
        match if still { decode(path, 1) } else { frames_to_draw(path) } {
            Ok(frames) => frames.iter().try_for_each(|f| {
                let (n, d) = f.delay().numer_denom_ms();
                head([f.buffer().width(), f.buffer().height(), f.left(), f.top(), n, d], f.buffer())
            }),
            Err(e) => head([0, e.len() as u32, 0, 0, 0, 0], e.as_bytes()),
        }
    }

    fn decoded_by_other(path: &Path, still: bool) -> Result<Vec<Frame>, String> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        const DAMAGED: &str = "This picture is damaged or too large";
        let exe = crate::sys::files::own_program().map_err(|e| e.to_string())?;
        let mut other = Command::new(exe).arg("--decode").arg(path).args(still.then_some("--still")).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        let mut from = other.stdout.take().ok_or("No output")?;
        let mut read = || -> Result<Vec<Frame>, String> {
            let (mut frames, mut left) = (Vec::new(), LIMIT * 4);
            let mut head = [0u8; 24];
            while from.read_exact(&mut head).is_ok() {
                let n = |i: usize| u32::from_le_bytes([head[i * 4], head[i * 4 + 1], head[i * 4 + 2], head[i * 4 + 3]]);
                let size = if n(0) == 0 { n(1) as u64 } else { n(0) as u64 * n(1) as u64 * 4 };
                left = left.checked_sub(size).ok_or(DAMAGED)?;
                let mut data = Vec::new();
                data.try_reserve_exact(size as usize).map_err(|_| "Not enough memory for this picture")?;
                (&mut from).take(size).read_to_end(&mut data).map_err(|e| e.to_string())?;
                if n(0) == 0 {
                    return Err(String::from_utf8_lossy(&data).into_owned());
                }
                let pixels = image::RgbaImage::from_raw(n(0), n(1), data).ok_or(DAMAGED)?;
                frames.push(Frame::from_parts(pixels, n(2), n(3), image::Delay::from_numer_denom_ms(n(4), n(5).max(1))));
            }
            Ok(frames)
        };
        let frames = read();
        drop(from);
        let ended = other.wait().is_ok_and(|s| s.success());
        frames.and_then(|f| if ended && !f.is_empty() { Ok(f) } else { Err(DAMAGED.into()) })
    }

    const BAR: f32 = 60.;
    use crate::playback::{Audio, Output, View};
    use crate::sys::card::{is_gone, Card};
    #[cfg(windows)]
    use crate::sys::card::Surface;
    use crate::sys::viewplace::{place_now, say_it_closes, take_place};
    use crate::frames::{Follower, STAYS};
    use crate::speaker::Speaker;
    use crate::cutlist::Levels;
    use crate::timeline::{self, Scrub, SIDE, SMALL_TEXT};
    use crate::videoedit::{VideoEdit, SHORTEST, SMALL};
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
    use std::time::Instant;

    /// `Output` with its pictures ready to be drawn.
    enum Part {
        Picture(Shown),
        Sound(Audio),
        SilentTrack,
        Progress,
    }

    /// A picture of a video.
    enum Shown {
        /// With its size in the file: it can have been made smaller for the window.
        Memory(Fitted, (u32, u32)),
        /// It never leaves the graphics card, which also makes it the right size.
        #[cfg(windows)]
        Card(Arc<Surface>),
    }

    impl Shown {
        /// Its size in the file.
        fn size(&self) -> (u32, u32) {
            match self {
                Shown::Memory(_, whole) => *whole,
                #[cfg(windows)]
                Shown::Card(p) => crate::sys::card::size(p),
            }
        }

        /// What has to be taken off the graphics card afterwards.
        fn uploaded(&self) -> Option<Arc<RenderImage>> {
            match self {
                Shown::Memory(p, _) => Some(p.drawn().clone()),
                #[cfg(windows)]
                Shown::Card(_) => None,
            }
        }

        /// It was made for a smaller window than there is now.
        fn too_small(&self, room: &Room) -> bool {
            match self {
                Shown::Memory(p, whole) => p.size().0 < room.smaller(*whole).unwrap_or(*whole).0,
                #[cfg(windows)]
                Shown::Card(_) => false,
            }
        }
    }

    /// The graphics card that draws the window: the pictures of large video stay on it.
    fn card(window: &Window) -> Option<Card> {
        crate::sys::card::of(window)
    }

    type Message = Result<(f64, Part), String>;

    /// What the decoder makes, ready to be drawn. On a thread of its own, so the next picture is decoded
    /// meanwhile.
    fn prepare(made: Receiver<Result<(f64, Output), String>>, ready: SyncSender<Message>, solid: bool, room: &Room, slow: &AtomicBool) {
        let mut tool = crate::imgtools::Shrink { solid, ..Default::default() };
        loop {
            let Ok(next) = made.recv() else { return };
            let message = match next {
                Err(e) => Err(e),
                Ok((pts, output)) => {
                    let part = match output {
                        Output::Picture { width, height, bgra, whole } => {
                            let Some(pixels) = image::RgbaImage::from_raw(width, height, bgra) else { continue };
                            let full = crate::icons::frames_to_show(vec![Frame::new(pixels)]);
                            Part::Picture(Shown::Memory(if slow.load(Relaxed) { Fitted::plain(full) } else { Fitted::by(&mut tool, full, room) }, whole))
                        }
                        #[cfg(windows)]
                        Output::Card(p) => Part::Picture(Shown::Card(p)),
                        Output::Sound(a) => Part::Sound(a),
                        Output::SilentTrack => Part::SilentTrack,
                        Output::Progress => Part::Progress,
                    };
                    Ok((pts, part))
                }
            };
            if ready.send(message).is_err() {
                return;
            }
        }
    }

    // A screen recording can represent gigabytes of uncompressed GIF frames.
    // Only keep the current frame and a short queue, even for looping files.
    fn stream_gif(path: &Path, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let mut pts = 0.;
        let mut loops = 0u32;
        loop {
            let decoder = super::gif(path)?;
            if decoder.total_bytes() > LIMIT / 8 {
                return Err("GIF frame exceeds memory budget".into());
            }
            let repeat = decoder.loop_count();
            let mut count = 0;
            for frame in decoder.into_frames() {
                let frame = frame.map_err(|e| e.to_string())?;
                let (num, den) = frame.delay().numer_denom_ms();
                let mut pixels = frame.into_buffer();
                let (width, height) = pixels.dimensions();
                for p in pixels.pixels_mut() {
                    p.0.swap(0, 2);
                }
                if !emit(
                    pts,
                    Output::Picture {
                        width,
                        height,
                        bgra: pixels.into_raw(),
                        whole: (width, height),
                    },
                ) {
                    return Ok(());
                }
                pts += (num as f64 / den as f64 / 1000.).max(0.01);
                count += 1;
            }
            if count == 0 {
                return Err("Empty GIF".into());
            }
            loops += 1;
            if count == 1 || matches!(repeat,image::metadata::LoopCount::Finite(n) if loops >= n.get())
            {
                return Ok(());
            }
        }
    }

    fn is_gif(path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
    }

    /// The last time of a video that still has a picture, a little before its end.
    fn last_time(length: f64) -> f64 {
        (length - 0.05).max(0.)
    }

    /// So many seconds before its time, sound goes to the speaker.
    const EARLY: f64 = 0.12;
    /// Beside the time of a video whose sound can't be heard.
    const NO_SOUND: &str = "No audio output";

    struct Video {
        path: PathBuf,
        rx: Receiver<Message>,
        pending: Option<(f64, Part)>,
        frame: Option<Shown>,
        /// The time of that picture.
        at: f64,
        view: View,
        /// The window was hidden, and nothing is decoded until it's back.
        resting: bool,
        /// The window's size when a larger picture was asked for: once is enough, it can fail.
        tried: (u32, u32),
        /// It fell behind: its pictures are drawn as they are from now on, which is less work.
        slow: Arc<AtomicBool>,
        /// So many pictures in a row were shown too late.
        late: u32,
        /// When it was last looked at, and whether that had taken long.
        looked: (Instant, bool),
        speaker: Option<Speaker>,
        /// Rate and channels of its sound, once known.
        sound: Option<(u32, u16)>,
        /// How long the video is, once that's been looked up.
        length: Arc<std::sync::OnceLock<f64>>,
        /// Where its first thing is, known before that comes.
        begins: Arc<std::sync::OnceLock<f64>>,
        started: Option<Instant>,
        offset: f64,
        paused: bool,
        /// Paused after a jump: its first picture is still to come.
        waiting: bool,
        /// Its decoder is gone: playing on opens another.
        closed: bool,
        /// Just opened: none of its sound has been played.
        opens: bool,
        muted: bool,
        ended: bool,
        /// How many pictures were shown since it was opened here.
        pictures: usize,
        status: String,
        /// Reads the pictures while the time line is dragged.
        follow: Option<Follower>,
    }

    impl Video {
        fn open(path: PathBuf, offset: f64, room: &Room, slow: Arc<AtomicBool>, card: Option<Card>) -> Self {
            Self::open_at(path, offset, room, slow, card, None)
        }

        fn open_at(path: PathBuf, offset: f64, room: &Room, slow: Arc<AtomicBool>, card: Option<Card>, levels: Option<Levels>) -> Self {
            // Backpressure caps the number of full-size decoded frames. Replacing
            // the receiver on seek/close also cancels its decoder.
            let (tx, made) = sync_channel(1);
            let gif = is_gif(&path);
            let mut view = View::new(card.filter(|_| !gif), room.clone());
            view.levels = levels;
            // (Pictures on the graphics card are there at once, and take its memory.)
            let (ready, rx) = sync_channel(if view.card.is_some() { 3 } else { 5 });
            let (solid, place, keeps) = (!gif, room.clone(), slow.clone());
            std::thread::spawn(move || prepare(made, ready, solid, &place, &keeps));
            let source = path.clone();
            let wanted = view.clone();
            let begins = Arc::new(std::sync::OnceLock::new());
            let found = begins.clone();
            std::thread::spawn(move || {
                if let Some(at) = crate::matroska::begins(&source) {
                    let _ = found.set(at);
                }
                let emit = |pts, data| tx.send(Ok((pts, data))).is_ok();
                let result = if gif {
                    stream_gif(&source, emit)
                } else {
                    crate::playback::play_for(&wanted, &source, offset, emit)
                };
                if let Err(e) = result {
                    let _ = tx.send(Err(e));
                }
            });
            Self {
                path,
                rx,
                pending: None,
                frame: None,
                at: offset,
                view,
                resting: false,
                tried: (0, 0),
                slow,
                late: 0,
                looked: (Instant::now(), false),
                speaker: None,
                sound: None,
                length: Arc::default(),
                begins,
                started: None,
                offset,
                paused: false,
                waiting: false,
                closed: false,
                opens: true,
                follow: None,
                muted: false,
                ended: false,
                pictures: 0,
                status: "Loading…".into(),
            }
        }
        fn time(&self) -> f64 {
            self.offset + self.started.map_or(0., |at| at.elapsed().as_secs_f64())
        }
        /// Go to `time` and play from there, or show only its picture. What's shown stays until then.
        fn seek(&mut self, time: f64, play: bool) {
            let mut next = Self::open_at(self.path.clone(), time, &self.view.room, self.slow.clone(), self.view.card.clone(), self.view.levels.clone());
            next.frame = self.frame.take();
            next.muted = self.muted;
            (next.speaker, next.sound, next.opens) = (self.speaker.take(), self.sound, self.opens);
            if let Some(speaker) = &next.speaker {
                speaker.empty();
            }
            next.length = self.length.clone();
            (next.paused, next.waiting) = (!play, !play);
            *self = next;
        }
        /// Its time line is pressed at `to`: it stands still while that's held.
        fn hold(&mut self, to: f64) -> Scrub {
            // (Like the 10 s buttons, it plays on after the end.)
            let play = self.ended || !self.paused;
            if !self.ended && !self.paused {
                self.play_pause();
            }
            Scrub::new(to, play)
        }
        /// The held time line moves. A decoder that stays open shows where it goes; a GIF jumps.
        fn drag(&mut self) {
            if self.follow.is_none() && !is_gif(&self.path) {
                self.follow = Some(Follower::start(self.path.clone(), &self.view.room));
                // (The player's own picture of an earlier place mustn't come after these, and letting
                // go opens it anew.)
                self.waiting = false;
                self.close();
            }
        }
        /// Show where the held time line is.
        fn follow(&mut self, scrub: &mut Scrub, window: &mut Window) {
            let gone = self.follow.as_ref().map(Follower::gone);
            match (&self.follow, gone) {
                (Some(follow), Some(false)) => {
                    if let Some(to) = scrub.next(false) {
                        follow.want(to);
                    }
                    let made = follow.newest();
                    if follow.waits() {
                        window.request_animation_frame();
                    }
                    if follow.gone() {
                        scrub.again();
                        window.request_animation_frame();
                    }
                    if let Some(made) = made {
                        self.still(made, window);
                    }
                }
                _ => {
                    if let Some(to) = scrub.next(self.waiting) {
                        self.seek(to, false);
                        window.request_animation_frame();
                    }
                }
            }
        }
        /// A picture read while the time line is held.
        fn still(&mut self, made: crate::frames::Picture, window: &mut Window) {
            let Some(pixels) = image::RgbaImage::from_raw(made.width, made.height, made.bgra) else { return };
            let full = crate::icons::frames_to_show(vec![Frame::new(pixels)]);
            self.picture(Shown::Memory(Fitted::plain(full), made.whole), made.time, window);
            self.status.clear();
        }
        /// The time line is let go.
        fn release(&mut self, scrub: Scrub) {
            // (After a drag the player still stands where it was.)
            let jump = if self.follow.take().is_some() { Some((scrub.at(), scrub.plays())) } else { scrub.let_go() };
            if let Some((to, play)) = jump {
                self.seek(to, play);
            }
        }
        /// Make the picture shown anew, and go on as it was. A video that ended stays at its end.
        fn again(&mut self) {
            let playing = !self.paused && !self.ended;
            let end = self.length.get().map_or(f64::MAX, |&l| last_time(l));
            let at = if playing || self.waiting { self.time().min(end) } else { self.at };
            let (paused, ended, status) = (self.paused, self.ended, std::mem::take(&mut self.status));
            self.seek(at, playing);
            if ended {
                (self.paused, self.ended, self.status) = (paused, true, status);
            }
        }
        /// Windows' decoder plays it on the graphics card, and holds a lot of memory.
        fn large(&self) -> bool {
            !is_gif(&self.path) && self.frame.as_ref().is_some_and(|f| f.size().0 * f.size().1 > crate::playback::LARGE)
        }
        /// The picture that stays was made for a smaller window.
        fn wants_larger(&self) -> bool {
            self.tried != self.view.room.get() && self.frame.as_ref().is_some_and(|f| f.too_small(&self.view.room))
        }
        /// Its window is hidden: nothing here keeps the graphics card in use any more.
        fn rest(&mut self) {
            self.close();
            (self.view.card, self.resting) = (None, true);
        }
        /// Let go of the decoder: a large video's takes hundreds of megabytes. What's shown stays.
        fn close(&mut self) {
            (self.rx, self.pending, self.closed) = (sync_channel(0).1, None, true);
            if let Some(speaker) = &self.speaker {
                speaker.empty();
                self.keep_awake();
            }
        }
        /// Have the sound device ready for this sound. False: it isn't yet.
        fn wake(&mut self, audio: &crate::playback::Audio) -> bool {
            self.sound = Some((audio.rate, audio.channels));
            self.muted || self.speaker.get_or_insert_with(Speaker::new).wake(audio.rate, audio.channels)
        }
        /// It stands still, but somebody is here: the sound is ready when they press Play.
        fn keep_awake(&self) {
            if let (true, false, Some(speaker), Some((rate, channels))) = (self.paused || self.ended, self.muted, &self.speaker, self.sound) {
                speaker.wake(rate, channels);
            }
        }
        /// One of the player's buttons.
        fn control(&mut self, action: &str) {
            match action {
                "Play / pause" => self.play_pause(),
                "Mute" => self.mute(),
                "-10 s" => self.skip(-10.),
                "+10 s" => self.skip(10.),
                _ => {}
            }
        }
        /// After the end it starts over.
        fn play_pause(&mut self) {
            if self.ended {
                return self.seek(0., true);
            }
            if self.paused && self.closed {
                return self.seek(self.time(), true);
            }
            self.paused = !self.paused;
            // After a jump the clock starts with the first picture.
            let waited = std::mem::take(&mut self.waiting);
            if self.paused {
                self.offset = self.time();
                self.started = None;
                // Paused before the first picture from here came: it's still shown.
                self.waiting = self.pictures == 0;
            } else {
                // Its pictures are as small as the window from here on.
                self.tried = (0, 0);
                if self.pictures > 0 && !waited {
                    self.started = Some(Instant::now());
                }
            }
            if let Some(speaker) = &self.speaker {
                speaker.pause(self.paused);
            }
        }
        fn mute(&mut self) {
            self.muted = !self.muted;
            if let (true, Some(speaker)) = (self.muted, &self.speaker) {
                speaker.empty();
            }
        }
        /// Jump `by` seconds. A paused video stays paused; after the end it plays again.
        fn skip(&mut self, by: f64) {
            let end = self.length.get().map_or(f64::MAX, |&l| last_time(l));
            self.seek((self.time() + by).min(end).max(0.), !self.paused || self.ended);
        }
        fn picture(&mut self, frame: Shown, at: f64, window: &mut Window) {
            self.pictures += 1;
            self.at = at;
            if let Some(old) = self.frame.replace(frame).and_then(|f| f.uploaded()) {
                let _ = window.drop_image(old);
            }
        }
        /// A picture is shown, so many seconds late.
        fn keep_pace(&mut self, behind: f64) {
            self.late = if behind > 0.1 { self.late + 1 } else { 0 };
            if self.late == 10 && !self.slow.swap(true, Relaxed) {
                // (Its sound came as late: the clock goes back to both.)
                self.offset -= behind;
            }
        }
        /// Nothing is looked at while the window is minimized or held up: the clock stood still then.
        /// Not when it's always so slow.
        fn looks(&mut self) {
            let gap = self.started.map_or(0., |s| self.looked.0.max(s).elapsed().as_secs_f64());
            let long = gap > 0.1;
            if long && !self.looked.1 {
                self.offset -= gap;
            }
            self.looked = (Instant::now(), long);
        }
        /// While a picture is waited for, sound for `at` came: a picture that is shown before it would have come first.
        /// So a video that begins with sound keeps that for Play.
        fn has_no_picture_at(&self, at: f64) -> bool {
            !self.ended && at > self.time() + EARLY
        }
        /// A piece of a longer video can keep its times, and then nothing comes for an hour: the clock goes
        /// to its beginning. (Not every reader gives the file's own times.)
        fn skip_to_beginning(&mut self, pts: f64) {
            if let Some(&begins) = self.begins.get().filter(|b| self.time() < **b - EARLY && pts >= **b - EARLY) {
                (self.offset, self.started) = (begins, self.started.map(|_| Instant::now()));
            }
        }
        fn tick(&mut self, window: &mut Window) {
            if let Some(card) = &self.view.card {
                let now = crate::sys::card::current(window);
                if now.is_none() || is_gone(card) && now.as_ref() == Some(card) {
                    // The window gets another one soon.
                    window.request_animation_frame();
                    return;
                }
                self.resting = now.as_ref() != Some(card);
            }
            if std::mem::take(&mut self.resting) {
                self.looks();
                self.view.card = card(window);
                self.again();
            }
            if !self.waiting && (self.paused || self.ended) {
                if !self.wants_larger() {
                    return;
                }
                self.again();
                self.tried = self.view.room.get();
            }
            self.looks();
            self.view.is_at(self.time());
            window.request_animation_frame();
            for _ in 0..128 {
                let (pts, output) = match self.pending.take() {
                    Some(v) => v,
                    None => match self.rx.try_recv() {
                        Ok(Ok(v)) => v,
                        Err(TryRecvError::Empty) => return,
                        end => {
                            if let (Ok(Err(e)), Some(card)) = (&end, &self.view.card) {
                                if is_gone(card) {
                                    return;
                                }
                                // The way over the graphics card failed on the way: it goes on without.
                                if self.pictures > 0 {
                                    crate::applog::line(&format!("Video not kept on the graphics card any more: {e}"));
                                    self.view.card = None;
                                    self.again();
                                    return;
                                }
                            }
                            self.offset = self.time();
                            self.started = None;
                            self.ended = true;
                            self.waiting = false;
                            self.status = if let Ok(Err(e)) = end {
                                e
                            } else {
                                "Finished".into()
                            };
                            return;
                        }
                    },
                };
                if matches!(output, Part::Progress) {
                    if !self.ended {
                        self.status = format!("Seeking… {:.1}s", pts);
                    }
                    continue;
                }
                if matches!(output, Part::SilentTrack) {
                    self.status = "Unsupported audio".into();
                    continue;
                }
                if self.waiting {
                    if let Part::Picture(frame) = output {
                        self.picture(frame, pts, window);
                        self.waiting = false;
                        if self.ended {
                            self.view.rest();
                            self.close();
                        } else {
                            self.status.clear();
                        }
                        return;
                    }
                    if let Part::Sound(audio) = &output {
                        self.wake(audio);
                        if self.has_no_picture_at(pts) {
                            self.pending = Some((pts, output));
                            self.waiting = false;
                            self.status.clear();
                            return;
                        }
                    }
                    continue;
                }
                // A video that is just opened starts with its sound.
                if let (true, Part::Sound(audio)) = (self.opens, &output) {
                    self.opens = !self.wake(audio);
                    if self.opens {
                        // (Its first picture can be there already.)
                        (self.offset, self.started) = (self.time(), None);
                        self.pending = Some((pts, output));
                        return;
                    }
                }
                self.started.get_or_insert_with(Instant::now);
                // (A video can also seek while it plays, see `Reader::outgrown`.)
                if self.status == "Loading…" || self.status.starts_with("Seeking") {
                    self.status.clear();
                }
                let early = if matches!(output, Part::Sound(_)) {
                    EARLY
                } else {
                    0.
                };
                self.skip_to_beginning(pts);
                if pts > self.time() + early {
                    self.pending = Some((pts, output));
                    return;
                }
                match output {
                    Part::Picture(frame) => {
                        self.keep_pace(self.time() - pts);
                        self.picture(frame, pts, window);
                    }
                    Part::Sound(audio) if !self.muted => {
                        let (now, off) = (Instant::now(), pts - self.time());
                        let far = std::time::Duration::from_secs_f64(off.abs());
                        let at = if off < 0. { now.checked_sub(far).unwrap_or(now) } else { now + far };
                        // (The speaker tries again by itself.)
                        let heard = self.speaker.get_or_insert_with(Speaker::new).write(audio, at);
                        if !heard {
                            self.status = NO_SOUND.into();
                        } else if self.status == NO_SOUND {
                            self.status.clear();
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    enum Media {
        Video(Video),
        Picture(Fitted),
        Note(String),
    }

    const WHITE: Color32 = Color32::from_rgb(0xf1, 0xf5, 0xfa);

    /// A button at the bottom: an icon, a word, or both.
    struct Tool {
        action: &'static str,
        icon: &'static str,
        word: &'static str,
        tip: &'static str,
        main: bool,
        off: bool,
    }

    /// The editor's save button, which opens the list of file types.
    const SAVE_AS: &str = "Save as\u{2026}";

    /// The save button with its list: the kinds this PC can make, the last one marked.
    fn save_as(button: impl IntoElement, last: Format, cx: &Context<Viewer>) -> impl IntoElement {
        let formats: Vec<Format> = Format::EDITED.into_iter().filter(|f| f.possible(|| {})).collect();
        let (labels, notes): (Vec<_>, Vec<_>) = formats.iter().map(|f| (f.label(), f.note())).unzip();
        let at = formats.iter().position(|f| *f == last);
        let view = cx.weak_entity();
        crate::icons::dropdown("save-as", labels, at, move |i, window, cx| {
            let format = formats[i];
            let _ = view.update(cx, |view, cx| view.save_edit(format, window, cx));
        })
        .notes(notes)
        .face(button)
    }

    impl Tool {
        fn new(action: &'static str, icon: &'static str, tip: &'static str) -> Self {
            Self { action, icon, word: "", tip, main: false, off: false }
        }
        fn word(self, word: &'static str) -> Self {
            Self { word, ..self }
        }
        /// It can't be used now.
        fn off(self, off: bool) -> Self {
            Self { off, ..self }
        }
        /// The round one that stands out.
        fn main(self) -> Self {
            Self { main: true, ..self }
        }
    }

    pub const SIZE: (f32, f32) = (960., 640.);
    pub const LEAST: (f32, f32) = (600., 390.);
    /// The window whose place another program's takes fills the screen.
    pub const FULL: &str = "full";

    pub const TITLE_END: &str = " — Sharecrab Viewer";

    pub fn title(path: &Path) -> String {
        format!("{}{TITLE_END}", path.file_name().unwrap_or_default().to_string_lossy())
    }

    pub struct Viewer {
        path: PathBuf,
        /// In the running Sharecrab, not in a program of its own.
        here: bool,
        /// A program was started that takes this window's place.
        leaving: bool,
        /// Where the window was before it filled the screen.
        place: Place,
        /// A video is being edited.
        edit: Option<VideoEdit>,
        /// The player's time line is held.
        scrub: Option<Scrub>,
        /// It was asked to close with an edit that isn't saved: that's a question, or it's being saved.
        closes: bool,
        /// Esc or Cancel was pressed on an edit that isn't saved: the same question is asked, and the
        /// window stays.
        quits: bool,
        media: Media,
        /// Lets go of the decoder when the video has stood still for a while.
        rests: Option<gpui::Task<()>>,
        /// A picture is being read. One at a time: stepping fast doesn't pile up work.
        loading: bool,
        /// "Delete this file?" is being asked.
        asking: bool,
        /// The last click was on the picture itself.
        clicked: bool,
        /// Pictures no longer shown, to be taken off the graphics card.
        retired: Vec<Arc<RenderImage>>,
        /// For the picture, on the screen.
        room: Room,
        /// What's shown is being made for another room.
        fitting: bool,
        focus: gpui::FocusHandle,
        /// What the editor saved in last.
        format: Format,
    }

    impl Viewer {
        pub fn new(path: PathBuf, here: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let this = cx.weak_entity();
            crate::sys::window::on_closing(window, cx, move |window, cx| this.update(cx, |view, cx| view.closing(window, cx)).unwrap_or(true));
            // (Until the window is laid out.)
            let (all, k) = (window.viewport_size(), window.scale_factor());
            let room = Room::of(f32::from(all.width) * k, (f32::from(all.height) - BAR) * k);
            let mut viewer = Self { path, here, leaving: false, place: Place::default(), edit: None, scrub: None, closes: false, quits: false, rests: None, media: Media::Note(String::new()), loading: false, asking: false, clicked: false, retired: Vec::new(), room, fitting: false, focus, format: Format::USUAL };
            viewer.load(window, cx);
            viewer
        }

        fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            let path = self.path.clone();
            self.end_edit();
            self.scrub = None;
            window.set_window_title(&title(&path));
            // It takes this window's place, and closes it once it's there.
            if self.here && path.is_file() && plays(&path) {
                let full = window.is_fullscreen();
                let place = if full { self.place } else { place_now(window) };
                if let Ok(mut other) = launch(&path, Some((crate::ui::hwnd_of(window), place, full))) {
                    self.leaving = true;
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                        // Still here: it didn't come, and mustn't any more.
                        let _ = this.update(cx, |view, cx| {
                            let _ = other.kill();
                            view.leaving = false;
                            view.show(Media::Note("Couldn't open the file".into()));
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    self.show(Media::Note("Couldn't open the file".into()));
                    cx.notify();
                }
                return;
            }
            let media = if !path.is_file() {
                Media::Note("This file was moved or deleted".into())
            } else if plays(&path) {
                let video = Video::open(path.clone(), 0., &self.room, Arc::default(), card(window));
                if !is_gif(&path) {
                    let length = video.length.clone();
                    std::thread::spawn(move || crate::vidtools::length(&path).map(|t| length.set(t)));
                }
                Media::Video(video)
            } else {
                if !self.loading {
                    self.loading = true;
                    let job = cx.background_spawn({
                        let (path, here, room) = (path.clone(), self.here, self.room.clone());
                        async move { picture(&path, here).map(|p| Fitted::new(p, &room)) }
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let loaded = job.await;
                        let _ = this.update_in(cx, |view, window, cx| {
                            view.loading = false;
                            if view.path == path {
                                view.show(loaded.map(Media::Picture).unwrap_or_else(Media::Note));
                                cx.notify();
                            } else if !plays(&view.path) {
                                // Another picture was chosen meanwhile.
                                view.load(window, cx);
                            }
                        });
                    })
                    .detach();
                }
                // What was shown stays until the next picture is there; a video stops.
                match &self.media {
                    Media::Video(_) => Media::Note(String::new()),
                    _ => return,
                }
            };
            self.show(media);
            cx.notify();
        }

        fn show(&mut self, media: Media) {
            match std::mem::replace(&mut self.media, media) {
                Media::Picture(old) => self.retired.push(old.drawn().clone()),
                Media::Video(old) => self.retired.extend(old.frame.and_then(|f| f.uploaded())),
                Media::Note(_) => {}
            }
        }

        /// The still picture or animation that's shown. A video that plays has its next one soon.
        fn shown(&mut self) -> Option<&mut Fitted> {
            match &mut self.media {
                Media::Picture(p) => Some(p),
                Media::Video(v) if v.paused || v.ended => match &mut v.frame {
                    Some(Shown::Memory(p, _)) => Some(p),
                    _ => None,
                },
                _ => None,
            }
        }

        /// Make what's shown again when the window has another size. Until then the old one is stretched.
        fn refit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            let room = self.room.clone();
            if self.fitting {
                return;
            }
            let Some(full) = self.shown().filter(|p| !p.fits(&room)).map(|p| p.full.clone()) else { return };
            self.fitting = true;
            let job = cx.background_spawn(async move { Fitted::new(full, &room) });
            cx.spawn_in(window, async move |this, cx| {
                let made = job.await;
                let _ = this.update(cx, |view, cx| {
                    view.fitting = false;
                    let old = view.shown().filter(|p| Arc::ptr_eq(&p.full, &made.full)).map(|p| std::mem::replace(p, made));
                    view.retired.extend(old.map(|o| o.drawn().clone()));
                    cx.notify();
                });
            })
            .detach();
        }

        fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
            if self.leaving {
                return;
            }
            if let Some(path) = neighbour(&self.path, forward) {
                self.path = path;
                self.load(window, cx);
            }
        }

        /// The shown picture at its full size, from its file.
        fn copy(&self, window: &mut Window, cx: &mut Context<Self>) {
            let path = self.path.clone();
            let job = cx.background_spawn(async move { still(&path).and_then(|p| crate::tasks::copy_image(&p)) });
            cx.spawn_in(window, async move |_, cx| {
                let title = job.await.map_or_else(|e| format!("Couldn't copy: {e}"), |()| "Copied to clipboard".into());
                let _ = cx.update(|window, _| window.set_window_title(&title));
            })
            .detach();
        }

        fn answer(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
            self.asking = false;
            window.focus(&self.focus, cx);
            cx.notify();
            if !delete {
                return;
            }
            let (path, owner) = (self.path.clone(), crate::ui::hwnd_of(window));
            let job = cx.background_spawn({
                let path = path.clone();
                async move { recycle(&path, owner) }
            });
            cx.spawn_in(window, async move |this, cx| {
                let gone = job.await;
                let _ = this.update_in(cx, |view, window, cx| {
                    if gone && view.path == path {
                        view.path = neighbour(&path, true).unwrap_or(path);
                        view.load(window, cx);
                    }
                });
            })
            .detach();
        }

        /// The window's close button, or another program closes it. Whether it really goes.
        fn closing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
            let Some(edit) = self.edit.as_ref().filter(|_| self.at_stake().is_some()) else { return true };
            // One that's being saved is finished without its window, which comes back when that fails.
            if edit.saving {
                if let Media::Video(video) = &mut self.media {
                    video.rest();
                }
                self.set_closes(true, window);
                crate::sys::window::hide(crate::ui::hwnd_of(window));
                return false;
            }
            self.set_closes(true, window);
            crate::ui::raise_window(crate::ui::hwnd_of(window));
            cx.notify();
            false
        }

        fn set_closes(&mut self, on: bool, window: &Window) {
            self.closes = on;
            say_it_closes(crate::ui::hwnd_of(window), on);
        }

        /// The question about an edit that isn't saved: 0 stays, 1 closes without it, 2 saves it first.
        fn answer_close(&mut self, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
            window.focus(&self.focus, cx);
            match choice {
                0 => {
                    self.quits = false;
                    self.set_closes(false, window);
                }
                1 if self.closes => window.remove_window(),
                1 => self.drop_edit(),
                _ => {
                    self.quits = false;
                    self.save_edit(Format::USUAL, window, cx);
                }
            }
            cx.notify();
        }

        /// The type the list marks and Enter takes.
        fn format(&self) -> Format {
            if self.format.possible(|| {}) { self.format } else { Format::USUAL }
        }

        fn start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.format = Format::named(&crate::settings::Settings::kept_editor_format());
            let path = self.path.clone();
            let job = cx.background_spawn({
                let path = path.clone();
                async move {
                    crate::rec_native::mf::facts(&path).filter(|f| f.0 > SHORTEST)
                }
            });
            cx.spawn_in(window, async move |this, cx| {
                let facts = job.await;
                let _ = this.update_in(cx, |view, window, cx| {
                    // (The button can be pressed twice: an open edit isn't replaced.)
                    if view.path != path || view.edit.is_some() {
                        return;
                    }
                    let Media::Video(video) = &mut view.media else { return };
                    match facts {
                        Some((length, sounds, step)) => {
                            let at = if video.ended { 0. } else { video.time().min(last_time(length)) };
                            let size = video.frame.as_ref().map_or((16, 9), Shown::size);
                            let mut edit = VideoEdit::new(path.clone(), length, sounds, size.0 as f32 / size.1.max(1) as f32, step);
                            edit.head = at;
                            // (Only taken now that they have an editor to go into.)
                            if let Some(kept) = crate::keptedits::take(&crate::settings::data_dir(), &path) {
                                edit.go_on(kept);
                            }
                            video.view.levels = Some(edit.levels.clone());
                            video.seek(at, false);
                            (view.edit, view.scrub) = (Some(edit), None);
                        }
                        None => window.set_window_title("This video can't be edited"),
                    }
                    cx.notify();
                });
            })
            .detach();
        }

        /// Leave the editor, if it's open.
        fn end_edit(&mut self) {
            self.quits = false;
            if let Some(mut edit) = self.edit.take() {
                self.retired.extend(edit.close());
            }
        }

        /// Play from the playhead, over what's cut away, to the end of what's kept; or pause.
        fn edit_play(&mut self) {
            let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
            if !video.paused && !video.ended {
                return video.play_pause();
            }
            let (at, length) = edit.times();
            let from = edit.list.goes_on(edit.head).filter(|_| at < length - 0.05).or_else(|| edit.list.kept().first().map(|p| p.from));
            if let Some(from) = from {
                edit.head = from;
                video.seek(from, true);
            }
        }

        /// Keeps the playhead and the picture together, and playing on what's kept.
        fn edit_tick(&mut self, window: &mut Window) {
            let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
            if edit.saving {
                window.request_animation_frame();
            }
            if !video.waiting {
                if let Some(t) = edit.want.take() {
                    video.seek(t.min(last_time(video.length.get().copied().unwrap_or(f64::MAX))).max(0.), false);
                    window.request_animation_frame();
                }
            }
            if video.paused || video.ended || self.scrub.is_some() {
                // (A video that ran out stands at the end of what's kept.)
                return;
            }
            let t = video.time();
            if edit.list.stops(t).is_some() {
                edit.follow(t);
            } else if let Some(next) = edit.list.goes_on(t) {
                edit.head = next;
                video.seek(next, true);
            } else {
                video.play_pause();
                edit.head = edit.list.kept().last().map_or(0., |p| (p.to - edit.step).max(p.from));
            }
        }

        /// A video that stands still lets go of its decoder: playing on opens one there. It stays only as
        /// long as somebody is likely to jump about. (A small video's takes little, and it can have to read the
        /// file from its start to play on.)
        fn video_rests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            if let Media::Video(video) = &self.media {
                video.keep_awake();
            }
            let still = |view: &Self| matches!(&view.media, Media::Video(v) if (view.edit.is_some() || v.large()) && view.scrub.is_none() && (v.paused || v.ended) && !v.waiting && !v.closed);
            if !still(self) {
                self.rests = None;
            } else if self.rests.is_none() {
                self.rests = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(STAYS).await;
                    let _ = this.update(cx, |view, _| {
                        if let (true, Media::Video(video)) = (still(view), &mut view.media) {
                            video.view.rest();
                            video.close();
                        }
                    });
                }));
            }
        }

        /// One picture back or forward; with `pictures` larger, more of them.
        fn edit_step(&mut self, pictures: f64) {
            let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
            if edit.saving {
                return;
            }
            if !video.paused && !video.ended {
                video.play_pause();
            }
            // (Made when the jump before has arrived, so a held key doesn't keep starting over.)
            edit.want = Some(edit.step_by(pictures));
        }

        fn save_edit(&mut self, format: Format, window: &mut Window, cx: &mut Context<Self>) {
            let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
            if edit.saving {
                return;
            }
            // Marked in the list the next time.
            self.format = format;
            crate::settings::Settings::keep_editor_format(&format!("{format:?}"));
            if !video.paused && !video.ended {
                video.play_pause();
            }
            let units = |t: f64| (t * 1e7) as i64;
            let how = crate::rec_native::mf::Edit {
                crop: edit.list.crop(),
                parts: edit.list.kept().iter().map(|p| (units(p.from), units(p.to), p.silent)).collect(),
                volumes: edit.list.rows().iter().map(|r| r.heard()).collect(),
                look: Default::default(),
            };
            edit.saving = true;
            edit.look = how.look.clone();
            edit.look.saved(0, 1);
            edit.note.clear();
            let from = self.path.clone();
            let sound = !video.muted;
            // (Closed meanwhile: it's still finished.)
            let work = crate::tasks::Work::start();
            let job = cx.background_spawn(async move {
                let _work = work;
                let done = crate::vidtools::export(&from, format, sound, &how);
                if done.is_ok() {
                    crate::keptedits::take(&crate::settings::data_dir(), &from);
                }
                done
            });
            cx.spawn_in(window, async move |this, cx| {
                let done = job.await;
                let _ = this.update_in(cx, |view, window, cx| {
                    match done {
                        Ok(_) if view.closes => window.remove_window(),
                        // The new file is shown.
                        Ok(to) => {
                            view.path = to;
                            view.load(window, cx);
                        }
                        Err(e) => {
                            if view.closes {
                                view.set_closes(false, window);
                                crate::ui::raise_window(crate::ui::hwnd_of(window));
                            }
                            if let Some(edit) = &mut view.edit {
                                edit.saving = false;
                                edit.note = if view.path.is_file() { e } else { "This file was moved or deleted. Open it again from Sharecrab.".into() };
                            }
                        }
                    }
                    // (A minimised window isn't drawn.)
                    view.hold_sign_out(window);
                    cx.notify();
                });
            })
            .detach();
        }

        /// The player's time line is pressed, dragged or let go, at `to` seconds of `length`.
        fn scrubbed(&mut self, press: crate::icons::Press, to: f64, length: f64) {
            use crate::icons::Press;
            let Media::Video(video) = &mut self.media else { return };
            // Not past the end: there is no picture there.
            let to = to.min(last_time(length));
            match press {
                Press::Down => self.scrub = Some(video.hold(to)),
                Press::Drag => {
                    if let Some(scrub) = &mut self.scrub {
                        if to != scrub.at() {
                            video.drag();
                        }
                        scrub.move_to(to);
                    }
                }
                Press::Up => {
                    if let Some(mut scrub) = self.scrub.take() {
                        scrub.move_to(to);
                        video.release(scrub);
                    }
                }
                Press::Over => {}
            }
        }

        /// The pointer on the editor's time line.
        fn edit_touch(&mut self, t: crate::icons::Touch, cx: &mut Context<Self>) {
            let Some(edit) = &mut self.edit else { return };
            if t.press == crate::icons::Press::Over {
                return;
            }
            let moved = edit.touch(t);
            if let Some((press, to)) = moved {
                let length = match &self.media {
                    Media::Video(video) => video.length.get().copied(),
                    _ => None,
                };
                self.scrubbed(press, to, length.unwrap_or(f64::MAX));
            }
            cx.notify();
        }

        /// The crop on the picture, which is `width` by `height` and as big as fits.
        fn crop_box(&self, edit: &VideoEdit, width: f32, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
            use crate::icons::{geo::*, pad, Press, Touch};
            let crop = edit.list.crop();
            let place = move |r: Rect| {
                let k = (r.width() / width).min(r.height() / height);
                Rect::from_center_size(r.center(), vec2(width * k, height * k))
            };
            let view = cx.weak_entity();
            div().absolute().inset_0().occlude().child(
                pad(
                    "crop",
                    move |b, r, _| {
                        let Some([x0, y0, x1, y1]) = crop else { return };
                        let p = place(r);
                        let at = |x: f32, y: f32| pos2(p.left() + x * p.width(), p.top() + y * p.height());
                        let kept = Rect::from_min_max(at(x0, y0), at(x1, y1));
                        let dim = Color32::from_black_alpha(150);
                        b.fill(Rect::from_min_max(p.min, pos2(p.right(), kept.top())), 0., dim);
                        b.fill(Rect::from_min_max(pos2(p.left(), kept.bottom()), p.max), 0., dim);
                        b.fill(Rect::from_min_max(pos2(p.left(), kept.top()), kept.left_bottom()), 0., dim);
                        b.fill(Rect::from_min_max(kept.right_top(), pos2(p.right(), kept.bottom())), 0., dim);
                        b.edge(kept, 0., 2., Color32::from_rgb(0xff, 0xd2, 0x4d));
                    },
                    move |t: Touch, _, cx| {
                        let _ = view.update(cx, |view, cx| {
                            let Some(edit) = view.edit.as_mut().filter(|e| !e.saving) else { return };
                            let p = place(t.rect);
                            let (x, y) = (((t.at.x - p.left()) / p.width()).clamp(0., 1.), ((t.at.y - p.top()) / p.height()).clamp(0., 1.));
                            match t.press {
                                Press::Down => {
                                    edit.anchor = (x, y);
                                    edit.list.hold();
                                }
                                Press::Drag => {
                                    let (ax, ay) = edit.anchor;
                                    let new = [ax.min(x), ay.min(y), ax.max(x), ay.max(y)];
                                    // A click, or a slip of the hand, marks nothing.
                                    if (new[2] - new[0]) * width >= SMALL as f32 && (new[3] - new[1]) * height >= SMALL as f32 {
                                        edit.set_crop(Some(new));
                                        cx.notify();
                                    }
                                }
                                Press::Up => edit.list.let_go(),
                                Press::Over => {}
                            }
                        });
                    },
                )
                .cursor(gpui::CursorStyle::Crosshair),
            )
        }

        /// The buttons while a video is edited.
        fn edit_action(&mut self, action: &str) {
            let (Some(edit), Media::Video(video)) = (&mut self.edit, &mut self.media) else { return };
            if edit.saving {
                if action == "Cancel" {
                    edit.look.stop();
                }
                return;
            }
            match action {
                "Play / pause" => self.edit_play(),
                "Mute" => video.mute(),
                "Split" => edit.split(),
                "Delete" => {
                    let gone = edit.selected.is_some_and(|s| s.1.is_none());
                    if edit.delete() && gone {
                        // (The playhead goes to what took the piece's place.)
                        if let Some(next) = edit.list.goes_on(edit.head) {
                            edit.head = next;
                        } else {
                            edit.head = edit.step_by(0.);
                        }
                        edit.want = Some(edit.head);
                    }
                }
                "Undo" => edit.undo(false),
                "Redo" => edit.undo(true),
                "Crop" => edit.cropping = true,
                "Whole picture" => {
                    edit.cropping = false;
                    edit.set_crop(None);
                }
                // (The button itself: its list does the rest.)
                SAVE_AS => {}
                // Cancel (also by Esc) asks first when there's something to lose.
                _ if edit.list.changed() => self.quits = true,
                _ => self.drop_edit(),
            }
        }

        /// A button was pressed.
        fn press(&mut self, action: &'static str, window: &mut Window, cx: &mut Context<Self>) {
            if self.leaving {
                return;
            }
            match action {
                _ if self.edit.is_some() => self.edit_action(action),
                "Edit video" => self.start_edit(window, cx),
                "Edit photo" => edit(&self.path),
                "Full screen" => self.full_screen(window),
                "Open file location" => crate::tasks::show_in_folder(&self.path),
                _ => {
                    if let Media::Video(video) = &mut self.media {
                        video.control(action);
                    }
                }
            }
            cx.notify();
        }

        /// Fill the screen, or go back to the place before.
        fn full_screen(&mut self, window: &mut Window) {
            if self.leaving {
                return;
            }
            if !window.is_fullscreen() {
                self.place = place_now(window);
            }
            window.toggle_fullscreen();
        }

        /// The question about an edit that isn't saved is up: the window or the editor is to go.
        fn asks_to_close(&self) -> bool {
            (self.closes || self.quits) && self.edit.as_ref().is_some_and(|e| !e.saving)
        }

        /// Why the window can't just go, for Windows to show when it signs out or shuts down.
        fn at_stake(&self) -> Option<&'static str> {
            let edit = self.edit.as_ref().filter(|_| !self.leaving)?;
            if edit.saving {
                return Some("Your edited video is being saved.");
            }
            edit.list.changed().then_some("Your edited video isn't saved yet.")
        }

        /// Windows waits for what is at stake. One that's being saved needs no answer.
        fn hold_sign_out(&self, window: &Window) {
            crate::sys::window::hold_sign_out(crate::ui::hwnd_of(window), self.at_stake(), !self.edit.as_ref().is_some_and(|e| e.saving));
        }

        /// Windows signs out: a video that's being saved is finished, and an edit that isn't is kept.
        fn cut_off(&mut self, _: &mut Context<Self>) -> std::future::Ready<()> {
            // (Its saving has ended when no work is left.)
            if let Some(edit) = self.edit.as_ref().filter(|e| e.list.changed() && (!e.saving || crate::tasks::working())) {
                crate::keptedits::keep(&crate::settings::data_dir(), &self.path, edit.list.state());
            }
            crate::tasks::finish_work();
            std::future::ready(())
        }

        /// Leave the editor without saving: the video plays as it is in the file.
        fn drop_edit(&mut self) {
            if let Media::Video(video) = &mut self.media {
                video.view.levels = None;
                video.again();
            }
            self.end_edit();
        }

        fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
            // The file chosen isn't the one that's still shown.
            if self.leaving {
                return;
            }
            let k = &e.keystroke;
            let plain = !e.is_held && !k.modifiers.modified();
            if self.asking {
                match k.key.as_str() {
                    "enter" if plain => self.answer(true, window, cx),
                    "escape" if plain => self.answer(false, window, cx),
                    _ => {}
                }
                return;
            }
            if self.asks_to_close() {
                match k.key.as_str() {
                    "enter" if plain => self.answer_close(2, window, cx),
                    "s" if k.modifiers.control && !e.is_held => self.answer_close(2, window, cx),
                    "d" if plain => self.answer_close(1, window, cx),
                    "escape" if plain => self.answer_close(0, window, cx),
                    _ => {}
                }
                return;
            }
            if self.edit.is_some() {
                match k.key.as_str() {
                    // The list of file types is open: Escape shuts it, Enter takes the marked one.
                    "escape" if plain && menu_open(window) && close_popup(cx) => {}
                    "enter" if plain && menu_open(window) && close_popup(cx) => self.save_edit(self.format(), window, cx),
                    "escape" if plain && window.is_fullscreen() => self.full_screen(window),
                    "escape" if plain => self.edit_action("Cancel"),
                    "f11" | "f" if plain => self.full_screen(window),
                    "space" if plain => self.edit_action("Play / pause"),
                    "s" if plain => self.edit_action("Split"),
                    "delete" | "backspace" if plain => self.edit_action("Delete"),
                    "z" if k.modifiers.control && !k.modifiers.shift => self.edit_action("Undo"),
                    "y" | "z" if k.modifiers.control => self.edit_action("Redo"),
                    "left" if !k.modifiers.control => self.edit_step(if k.modifiers.shift { -10. } else { -1. }),
                    "right" if !k.modifiers.control => self.edit_step(if k.modifiers.shift { 10. } else { 1. }),
                    _ => {}
                }
                cx.notify();
                return;
            }
            match k.key.as_str() {
                "left" => self.step(false, window, cx),
                "right" => self.step(true, window, cx),
                "escape" if window.is_fullscreen() => self.full_screen(window),
                "f11" | "f" if plain => self.full_screen(window),
                // While the next picture is read, another one is still shown: neither key then.
                "delete" if plain && !self.loading && self.path.is_file() => {
                    self.asking = true;
                    cx.notify();
                }
                "c" if k.modifiers.control && !e.is_held && !self.loading && !is_video(&self.path) && !matches!(self.media, Media::Note(_)) => self.copy(window, cx),
                // While the time line is held: how the video goes on when it's let go.
                "space" if plain && self.scrub.is_some() => self.scrub.iter_mut().for_each(Scrub::pause_or_play),
                key => {
                    if let Media::Video(video) = &mut self.media {
                        if key == "space" && plain {
                            video.play_pause();
                            cx.notify();
                        }
                    }
                }
            }
        }
    }

    impl Render for Viewer {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // A click on a list's button leaves no one with the keyboard: the viewer takes it back.
            if window.focused(cx).is_none() {
                window.focus(&self.focus, cx);
            }
            crate::icons::begin_view(window);
            self.hold_sign_out(window);
            for old in self.retired.drain(..) {
                let _ = window.drop_image(old);
            }
            self.edit_tick(window);
            self.video_rests(window, cx);
            if let (Some(scrub), Media::Video(video)) = (&mut self.scrub, &mut self.media) {
                video.follow(scrub, window);
            }
            self.refit(window, cx);
            let view = cx.weak_entity();
            let measure = self.room.measure(move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
            let mut stage = div()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, e: &gpui::MouseDownEvent, window, _| {
                    // Both clicks on the picture: the first one may have been on the play button.
                    if e.click_count == 1 {
                        view.clicked = true;
                    } else if std::mem::take(&mut view.clicked) {
                        view.full_screen(window);
                    }
                }))
                .min_w_0()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .relative()
                .overflow_hidden()
                .child(measure);
            let editing = self.edit.is_some();
            // At the bottom: what it says and the buttons on the left, in the middle and on the right.
            let mut says = String::new();
            let (mut left, mut middle, mut right) = (Vec::new(), Vec::new(), Vec::new());
            // Where the time line is held, and the player's time line: its length once known, and how far it is.
            let held = self.scrub.as_ref().map(Scrub::at);
            let mut played = None;
            match &mut self.media {
                Media::Video(video) => {
                    video.tick(window);
                    if let Some(frame) = &video.frame {
                        stage = stage.child(match frame {
                            Shown::Memory(p, _) => img(p.drawn().clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                            #[cfg(windows)]
                            Shown::Card(p) => crate::sys::card::drawn(p.clone()),
                        });
                    } else {
                        stage = stage.child(div().p_6().child(video.status.clone()));
                    }
                    let gif = is_gif(&video.path);
                    let still = video.paused || video.ended;
                    let play = Tool::new("Play / pause", if still { "\u{E768}" } else { "\u{E769}" }, "Play or pause (Space)").main();
                    let sound = Tool::new("Mute", if video.muted { "\u{E74F}" } else { "\u{E767}" }, "Sound on or off");
                    if let Some(edit) = &self.edit {
                        left.extend([play, sound]);
                        let (at, length) = edit.times();
                        says = format!("{} / {}", timeline::clock(at), timeline::clock(length));
                        middle.push(Tool::new("Split", "\u{E8C6}", "Cut at the playhead (S)").word("Split"));
                        middle.push(Tool::new("Delete", "\u{E74D}", "Delete what is selected (Delete)").word("Delete").off(!edit.can_delete()));
                        middle.push(Tool::new("Undo", "\u{E7A7}", "Undo (Ctrl+Z)").off(!edit.list.can_undo()));
                        middle.push(Tool::new("Redo", "\u{E7A6}", "Redo (Ctrl+Y)").off(!edit.list.can_redo()));
                        middle.push(if edit.cropping { Tool::new("Whole picture", "\u{E7A8}", "").word("Whole picture") } else { Tool::new("Crop", "\u{E7A8}", "").word("Crop") });
                        right.push(Tool::new(SAVE_AS, "", "").word(SAVE_AS).main());
                        right.push(Tool::new("Cancel", "", "").word("Cancel"));
                    } else if gif {
                        // A GIF of one picture has nothing to play.
                        if !video.ended || video.pictures > 1 {
                            middle.push(play);
                        }
                    } else {
                        let whole = |t: f64| crate::videothumb::clock(t as u64);
                        let length = video.length.get().copied();
                        let now = held.unwrap_or_else(|| match length {
                            Some(length) if video.ended => length,
                            _ => video.time().min(length.unwrap_or(f64::MAX)),
                        });
                        says = match length {
                            Some(length) => format!("{} / {}", whole(now), whole(length)),
                            None => whole(now),
                        };
                        played = Some((length, now));
                        middle.push(Tool::new("-10 s", "", "Back 10 seconds").word("\u{2212}10 s"));
                        middle.push(play);
                        middle.push(Tool::new("+10 s", "", "Forward 10 seconds").word("+10 s"));
                        right.push(sound);
                        right.push(Tool::new("Edit video", "\u{E70F}", "").word("Edit video"));
                    }
                    if video.frame.is_some() && held.is_none() && !matches!(video.status.as_str(), "" | "Finished" | "Loading…") {
                        says = format!("{says}  {}", video.status);
                    }
                    // Stopped: a large play button in the middle. (While editing it would be in the way.)
                    if video.frame.is_some() && !editing && held.is_none() && (video.paused || video.ended && !gif) {
                        let big = div()
                            .id("play-here")
                            .occlude()
                            .size(px(112.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(pal().field.gamma_multiply(0.78))
                            .border_2()
                            .border_color(rgb(0xf1f5fa))
                            .hover(|s| s.bg(pal().button_hover))
                            // The triangle looks centred a little to the right.
                            .child(icon("\u{E768}", 48., WHITE).ml(px(6.)))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.clicked = false;
                                view.press("Play / pause", window, cx);
                            }));
                        stage = stage.child(div().absolute().inset_0().flex().items_center().justify_center().child(big));
                    }
                }
                Media::Picture(image) => {
                    // (An id of its own: an animation's place in its frames is kept under it.)
                    let photo = img(image.drawn().clone()).id(("photo", Arc::as_ptr(&image.full) as usize));
                    stage = stage.child(photo.size_full().object_fit(ObjectFit::Contain));
                    if image.full.frame_count() == 1 {
                        right.push(Tool::new("Edit photo", "\u{E70F}", "").word("Edit photo"));
                    }
                }
                // (Narrow enough for the arrows at the sides.)
                Media::Note(text) => stage = stage.child(div().p_6().max_w(px(480.)).text_center().child(text.clone())),
            }
            if !editing {
                right.push(Tool::new("Full screen", if window.is_fullscreen() { "\u{E73F}" } else { "\u{E740}" }, "Full screen (F11)"));
                right.push(Tool::new("Open file location", "\u{E8B7}", "Open file location"));
            }
            let video = match &self.media {
                Media::Video(video) => Some((video.time(), video.frame.as_ref().map(Shown::size))),
                _ => None,
            };
            let view = cx.weak_entity();
            let line = played.map(|(length, now)| {
                timeline::line(length, now, held.is_some(), move |press, to, cx| {
                    let _ = view.update(cx, |viewer, cx| {
                        viewer.scrubbed(press, to, length.unwrap_or(0.));
                        cx.notify();
                    });
                })
                .into_any_element()
            });
            let mut crop = None;
            if let (Some(edit), Some((_, size))) = (&self.edit, video) {
                crop = size.filter(|_| edit.cropping).map(|s| self.crop_box(edit, s.0 as f32, s.1 as f32, cx).into_any_element());
            }
            // The editor's time line, under its buttons, with what it says below.
            let mut below = None;
            if let Some(edit) = &mut self.edit {
                let width = f32::from(window.viewport_size().width);
                let touched = cx.weak_entity();
                let timeline = edit.element(width, &mut self.retired, window, move |t, _, cx| {
                    let _ = touched.update(cx, |viewer, cx| viewer.edit_touch(t, cx));
                });
                let says = edit.look.says().filter(|_| edit.saving).unwrap_or_else(|| edit.status());
                let timeline = div().flex_none().w_full().child(timeline).on_scroll(cx.listener(|view, e: &gpui::ScrollEvent, _, cx| {
                    let by = e.delta.pixel_delta(px(20.));
                    let lines = if f32::from(by.y) != 0. { f32::from(by.y) } else { f32::from(by.x) } / 20.;
                    if let Some(edit) = &mut view.edit {
                        edit.wheel(e.position.x.into(), lines, e.modifiers.control);
                        cx.notify();
                    }
                }));
                let status = div().flex().flex_none().justify_between().gap_4().px(px(SIDE)).py_1().text_size(px(SMALL_TEXT)).text_color(pal().weak)
                    .child(div().min_w_0().truncate().child(says))
                    .child(div().flex_none().child("Ctrl + wheel: zoom    Wheel: scroll"));
                below = Some(div().flex().flex_col().flex_none().bg(pal().bg).child(timeline).child(status));
            }
            let saving = self.edit.as_ref().is_some_and(|e| e.saving);
            let last = self.format();
            let group = |tools: Vec<Tool>| {
                div().flex().flex_none().items_center().gap_1().children(tools.into_iter().map(|tool| {
                    let action = tool.action;
                    let (back, over, ink) = if tool.main { (gpui::Hsla::from(pal().accent), lit(pal().accent, pal().on_accent()), pal().on_accent()) } else { (gpui::Hsla::from(gpui::rgba(0)), pal().button_hover, WHITE) };
                    let ink = if tool.off { pal().weak } else { ink };
                    let button = div()
                        .id(action)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .h(px(40.))
                        .min_w(px(40.))
                        .when(!tool.word.is_empty(), |d| d.px_3())
                        .map(|d| if tool.main { d.rounded_full() } else { d.rounded_md() })
                        .whitespace_nowrap()
                        .bg(back)
                        .text_color(ink)
                        .when(!tool.off, |d| d.cursor_pointer().hover(move |s| s.bg(over)))
                        .when(!tool.icon.is_empty(), |d| d.child(icon(tool.icon, 16., ink)))
                        .when(!tool.word.is_empty(), |d| d.child(tool.word))
                        .when(action == SAVE_AS, |d| d.child(icon("\u{E70D}", 10., ink)))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if !tool.off {
                                view.press(action, window, cx)
                            }
                        }))
                        .tip(tool.tip);
                    // (No list while a file is being saved.)
                    if action == SAVE_AS && !saving { save_as(button, last, cx).into_any_element() } else { button.into_any_element() }
                }))
            };
            // The sides are equally wide, so the middle stays in the middle.
            let bar = div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_2()
                .min_h(px(BAR))
                .px_3()
                .py_1()
                .bg(pal().bg)
                .child(div().flex().flex_1().items_center().child(group(left)).child(div().min_w_0().truncate().text_color(pal().weak).child(says)))
                .child(group(middle))
                .child(div().flex().flex_1().justify_end().child(group(right)));
            let arrow = |id: &'static str, sign: &'static str, forward: bool| {
                div()
                    .id(id)
                    .occlude()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .my_auto()
                    .h(px(72.))
                    .w(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .rounded_md()
                    .text_2xl()
                    .bg(pal().panel.gamma_multiply(0.69))
                    .hover(|s| s.bg(pal().button_hover))
                    .child(sign)
                    .on_click(cx.listener(move |view, _, window, cx| view.step(forward, window, cx)))
            };
            let question = (self.asking || self.asks_to_close()).then(|| {
                use crate::icons::{ask_buttons, ask_delete, ask_head, col, over};
                let name = self.path.file_name().unwrap_or_default().to_string_lossy();
                let view = cx.weak_entity();
                let asks = if self.asking {
                    ask_delete(format!("{name} goes to {}.", crate::sys::words::BIN), "Delete", move |yes, window, cx| {
                        let _ = view.update(cx, |view, cx| view.answer(yes, window, cx));
                    })
                } else {
                    let stay = cx.listener(|view, _: &(), window, cx| view.answer_close(0, window, cx));
                    let buttons = ask_buttons(&[("Cancel", false), ("Don't save", false), (crate::movie::by_kind("Save as MP4", "Save as WebM"), true)], move |k, window, cx| {
                        let _ = view.update(cx, |view, cx| view.answer_close(k, window, cx));
                    });
                    let head = ask_head("\u{E74E}", "Save your changes?", format!("{name} has changes that aren't saved yet."));
                    over("leave-edit", 440.0, move |window, cx| stay(&(), window, cx), col().child(head).child(buttons))
                };
                div().absolute().inset_0().text_color(pal().text).child(asks)
            });
            let page = div()
                .relative()
                .size_full()
                .track_focus(&self.focus)
                .capture_any_mouse_down(|_, _, _| mouse_used())
                .on_key_down(cx.listener(Self::key))
                .flex()
                .flex_col()
                .bg(pal().field)
                .font_family(text_font())
                .text_size(px(BODY))
                .text_color(rgb(0xf1f5fa))
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(stage)
                        .when(!editing, |d| {
                            d.child(arrow("previous", "‹", false).left(px(12.))).child(arrow("next", "›", true).right(px(12.)))
                        })
                        .children(crop),
                )
                .children(line)
                .child(bar)
                .children(below)
                .children(question);
            let name = self.path.file_name().unwrap_or_default().to_string_lossy();
            crate::sys::window::framed(&name, crate::ui::titlebar::Bar::Other, page, window)
        }
    }

    /// Left, top, right, bottom of a window.
    pub type Place = [i32; 4];

    /// Where a window that fills `screen` goes back to: its place from `before`, or if that was
    /// on another screen, just as big in the middle of this one.
    #[cfg(any(windows, test))]
    pub fn back_from_full(screen: Place, before: Place) -> Place {
        let [l, t, r, b] = before;
        let [sl, st, sr, sb] = screen;
        if r <= l || b <= t {
            return screen;
        }
        let (x, y) = (l + (r - l) / 2, t + (b - t) / 2);
        if (sl..sr).contains(&x) && (st..sb).contains(&y) {
            return before;
        }
        let (w, h) = ((r - l).min(sr - sl), (b - t).min(sb - st));
        let (l, t) = (sl + (sr - sl - w) / 2, st + (sb - st - h) / 2);
        [l, t, l + w, t + h]
    }

    /// The viewer as a program of its own, in the place of the viewer window `instead` if given.
    pub fn run(path: PathBuf, instead: Option<isize>, before: &str, full: bool) {
        let mut before = before.split(',').map(|n| n.parse().unwrap_or(0));
        let before: Place = std::array::from_fn(|_| before.next().unwrap_or(0));
        let path = std::path::absolute(&path).unwrap_or(path);
        crate::icons::run(move |cx: &mut App| {
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    crate::tasks::finish_work();
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(crate::sys::window::middle(size(px(SIZE.0), px(SIZE.1)), cx))),
                show: false,
                focus: false,
                window_min_size: Some(size(px(LEAST.0), px(LEAST.1))),
                ..Default::default()
            };
            let made = cx.open_window(crate::sys::window::for_desktop(options), move |window, cx| {
                crate::ui::style_title_bar(crate::ui::hwnd_of(window), pal().dark);
                cx.new(|cx| {
                    cx.on_app_quit(Viewer::cut_off).detach();
                    Viewer::new(path, false, window, cx)
                })
            });
            cx.spawn(async move |cx| {
                let made = made.await;
                let Ok(made) = made else { return cx.update(|cx| cx.quit()) };
                match (instead, made.update(cx, |_, window, _| crate::ui::hwnd_of(window))) {
                    (Some(old), Ok(new)) => {
                        if take_place(new, old, before, full) {
                            let _ = made.update(cx, |_, window, _| window.toggle_fullscreen());
                        }
                    }
                    (None, Ok(new)) => crate::ui::show_sized(new, SIZE),
                    _ => {}
                }
            })
            .detach();
        });
    }

    /// A window that filled a screen goes back on that screen, wherever the screen is.
    #[test]
    fn goes_back_on_its_own_screen() {
        let (first, right, left) = ([0, 0, 2560, 1600], [2560, 0, 4480, 1080], [-1920, -200, 0, 880]);
        assert_eq!(back_from_full(first, [300, 200, 1500, 1100]), [300, 200, 1500, 1100]);
        assert_eq!(back_from_full(right, [2700, 100, 3900, 1000]), [2700, 100, 3900, 1000]);
        assert_eq!(back_from_full(left, [-1800, -100, -600, 800]), [-1800, -100, -600, 800]);
        // Moved to another screen since: in the middle there, no larger than it.
        assert_eq!(back_from_full(right, [300, 200, 1500, 1100]), [2920, 90, 4120, 990]);
        assert_eq!(back_from_full(left, [2700, 0, 5000, 1500]), left);
        // Not known.
        assert_eq!(back_from_full(right, [0; 4]), right);
    }

    /// A held time line stops the video, and letting go leaves it playing or paused as it was.
    #[test]
    fn a_held_video_goes_on_as_before() {
        for (paused, ended) in [(false, false), (true, false), (false, true)] {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            (v.paused, v.ended, v.pictures, v.started) = (paused, ended, 1, (!paused && !ended).then(Instant::now));
            let scrub = v.hold(2.);
            assert!(ended || v.paused);
            v.release(scrub);
            assert_eq!((v.offset, v.paused, v.ended), (2., paused, false));
        }
    }

    /// A piece of a longer video that keeps its times starts at once. Nothing is skipped where a reader begins such a
    /// piece at 0, nor before a picture that comes late in the middle.
    #[test]
    fn a_late_beginning_is_not_waited_for() {
        let mut v = Video::open("none.gif".into(), 0., &Room::default(), Arc::default(), None);
        v.started = Some(Instant::now());
        v.skip_to_beginning(3600.);
        assert!(v.time() < 1.);
        v.begins.set(3600.).unwrap();
        v.skip_to_beginning(0.5);
        assert!(v.time() < 1.);
        v.skip_to_beginning(3600.);
        assert!((3600. ..3601.).contains(&v.time()));
        v.skip_to_beginning(3610.);
        assert!(v.time() < 3601.);
    }

    /// Paused before a first picture that comes late, a video keeps the sound that is heard before it.
    #[test]
    fn a_pause_before_a_late_picture_keeps_the_sound() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        (v.opens, v.started) = (false, Some(Instant::now()));
        v.play_pause();
        assert!(v.waiting && v.paused);
        // (Sound of the same moment can come before its picture.)
        assert_eq!([5., 5.1, 5.3].map(|at| v.has_no_picture_at(at)), [false, false, true]);
        v.ended = true;
        assert!(!v.has_no_picture_at(5.3));
    }

    /// Paused and left alone, a video lets go of its decoder: it still shows its place, and plays on from it.
    #[test]
    fn a_rested_video_plays_on() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        (v.paused, v.pictures) = (true, 1);
        v.close();
        assert_eq!((v.time(), v.paused, v.closed), (5., true, true));
        v.play_pause();
        assert_eq!((v.time(), v.paused, v.closed), (5., false, false));
    }

    /// Video pictures get a copy of the size shown, until ten in a row are late; then none of that
    /// video does, and its clock goes back to what is shown.
    #[test]
    fn a_late_video_gets_no_copies() {
        let room = Room::of(20.0, 20.0);
        let mut v = Video::open("none.gif".into(), 5., &room, Arc::default(), None);
        let copies = |v: &Video| {
            let (tx, made) = sync_channel(3);
            (0..3).for_each(|n| tx.send(Ok((n as f64, Output::Picture { width: 40, height: 20, bgra: vec![255; 3200], whole: (40, 20) }))).unwrap());
            drop(tx);
            let (ready, rx) = sync_channel(3);
            prepare(made, ready, true, &room, &v.slow);
            rx.iter().filter(|m| matches!(m, Ok((_, Part::Picture(Shown::Memory(p, _)))) if p.fits(&room))).count()
        };
        (0..9).for_each(|_| v.keep_pace(0.3));
        v.keep_pace(0.);
        (0..9).for_each(|_| v.keep_pace(0.3));
        assert_eq!((copies(&v), v.offset), (3, 5.));
        v.keep_pace(0.3);
        assert_eq!((copies(&v), v.offset), (0, 4.7));
        (0..20).for_each(|_| v.keep_pace(0.3));
        v.keep_pace(0.);
        v.seek(1., true);
        assert_eq!((copies(&v), v.offset, v.late), (0, 1., 0));
    }

    /// Its picture is made anew, such as with another graphics card: everything else stays as it was.
    #[test]
    fn a_video_keeps_its_place() {
        let ago = |s: f64| Instant::now() - std::time::Duration::from_secs_f64(s);
        let new = || {
            let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
            v.length.set(9.).unwrap();
            v.at = 6.;
            v
        };
        // It plays: on from now, but not past the end.
        for (since, at) in [(2., 7.), (8., 8.95)] {
            let mut v = new();
            v.started = Some(ago(since));
            v.again();
            assert!((v.offset - at).abs() < 0.05 && !v.paused && !v.ended && !v.waiting);
        }
        // Paused: the picture that is shown.
        let mut v = new();
        v.paused = true;
        v.again();
        assert_eq!((v.offset, v.paused, v.waiting), (6., true, true));
        // The window is hidden before that picture came.
        v.rest();
        v.again();
        assert_eq!((v.offset, v.paused, v.waiting), (6., true, true));
        // At its end: that's where it stays, and Play starts over.
        let mut v = new();
        (v.ended, v.status) = (true, "Finished".into());
        v.again();
        assert_eq!((v.offset, v.paused, v.ended, v.waiting, v.status.as_str()), (6., false, true, true, "Finished"));
        v.control("Play / pause");
        assert_eq!((v.offset, v.paused, v.ended, v.waiting), (0., false, false, false));
    }

    /// A larger window gets a larger picture, but it's asked for only once: the file can be gone.
    #[test]
    fn a_larger_picture_is_asked_for_once() {
        let room = Room::of(100., 100.);
        let mut v = Video::open("none.gif".into(), 0., &room, Arc::default(), None);
        let small = crate::icons::frames_to_show(vec![image::Frame::new(image::RgbaImage::new(100, 50))]);
        v.frame = Some(Shown::Memory(Fitted::plain(small), (400, 200)));
        assert!(!v.wants_larger());
        room.set(200., 200.);
        assert!(v.wants_larger());
        v.tried = room.get();
        assert!(!v.wants_larger());
        room.set(300., 300.);
        assert!(v.wants_larger());
        // Played for a while in a small window, it's asked for again.
        v.tried = room.get();
        (v.paused, v.pictures) = (true, 1);
        v.control("Play / pause");
        v.control("Play / pause");
        assert!(v.paused && v.wants_larger());
    }

    /// Nothing of a video keeps the graphics card in use after its window was hidden.
    #[cfg(windows)]
    #[test]
    fn a_hidden_video_lets_go_of_the_graphics_card() {
        use windows::core::Interface;
        let _s = crate::rec_native::mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-rest-{}.mp4", crate::naming::random_u64()));
        crate::rec_native::encode_still(&image::RgbaImage::from_pixel(1920, 1080, image::Rgba([30, 200, 20, 255])), &file, 3.0, 30, 4000).unwrap();
        let card = crate::rec_native::mf::shared_device().unwrap();
        let users = || unsafe {
            let raw = card.as_raw();
            (card.vtable().base__.AddRef)(raw);
            (card.vtable().base__.Release)(raw)
        };
        let alone = users();
        let mut v = Video::open(file.clone(), 0., &Room::default(), Arc::default(), Some(card.clone()));
        let first = v.rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap();
        assert!(matches!(first.1, Part::Picture(Shown::Card(_))) && users() > alone);
        drop(first);
        v.rest();
        let since = Instant::now();
        while users() > alone && since.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(&file);
        assert_eq!(users(), alone);
    }

    /// While its window is minimized, a video's clock stands still.
    #[test]
    fn a_video_waits_while_nobody_looks() {
        let mut v = Video::open("none.gif".into(), 5., &Room::default(), Arc::default(), None);
        let ago = |s: f64| Instant::now() - std::time::Duration::from_secs_f64(s);
        (v.started, v.looked) = (Some(ago(9.)), (ago(8.), false));
        v.looks();
        assert!((v.time() - 6.).abs() < 0.05);
        // Looked at rarely all the time: it goes on.
        v.looked = (ago(0.3), true);
        v.looks();
        assert!((v.time() - 6.).abs() < 0.05);
        // Not looked at while it was paused.
        (v.started, v.looked, v.offset) = (Some(Instant::now()), (ago(30.), false), 5.);
        v.looks();
        assert!((v.time() - 5.).abs() < 0.05);
    }

    /// The folder's pictures and videos come one after the other as Windows sorts them, round and
    /// round; other files are passed over.
    #[test]
    fn steps_through_the_folder() {
        let dir = std::env::temp_dir().join(format!("sharecrab-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["shot 10.png", "shot 2.JPG", "clip.mp4", "notes.txt"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let step = |from: &str, forward| neighbour(&dir.join(from), forward).map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(step("clip.mp4", true).as_deref(), Some("shot 2.JPG"));
        assert_eq!(step("shot 2.JPG", true).as_deref(), Some("shot 10.png"));
        assert_eq!(step("shot 10.png", true).as_deref(), Some("clip.mp4"));
        assert_eq!(step("clip.mp4", false).as_deref(), Some("shot 10.png"));
        assert_eq!(step("gone.png", true).as_deref(), Some("shot 2.JPG"), "deleted while it was shown");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
