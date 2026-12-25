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
    crate::viewer::still(path)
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
pub(crate) fn photo(path: &Path) -> Result<RgbaImage, String> {
    let (img, colours) = crate::photos::read(path, LIMIT)?;
    Ok(if matches!(img, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)) { from_light(img) } else { on_screen(img, colours.as_ref()) })
}

/// `open`, in this program and for the kinds the picture library knows.
pub(crate) fn read(path: &Path) -> Result<RgbaImage, String> {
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
