//! Picture and file tools: resize, convert, combine, split, watermark, effects, beautify, compare,
//! icons, metadata, checksums and folder lists. Nothing here overwrites a file: results get a new
//! name next to the original.

use crate::colours::{from_light, on_screen, profile, LARGEST, LIMIT};
use crate::pngfile::opaque;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, Rgba, RgbaImage};
use std::path::{Path, PathBuf};

mod details;
mod ends;
mod moving;
mod soft;
pub use details::metadata;
#[cfg(test)]
use soft::in_strips_of;
use soft::{sharpened, softened};

/// The grey behind the last picture for `see_through`.
pub const GREY: u8 = 128;

/// A picture of something that was photographed over white, over black and over grey: the difference between the
/// first two gives how see-through each pixel is. What isn't about halfway over grey has moved, and is solid. It's cut
/// to what isn't fully see-through. None: all of it is.
pub fn see_through([white, black, grey]: &[RgbaImage; 3]) -> Option<RgbaImage> {
    let mut out = RgbaImage::new(white.width(), white.height());
    crate::cores::rows(&mut out, 4, |first, out| {
        let [white, black, grey] = [white, black, grey].map(|img| img.as_raw().get(first * 4..).unwrap_or_default().as_chunks::<4>().0);
        for (((o, w), b), last) in out.as_chunks_mut::<4>().0.iter_mut().zip(white).zip(black).zip(grey) {
            // (Not exactly: a screen can mix colours in its own way.)
            let moved = (0..3).any(|c| {
                let [w, b, last] = [w, b, last].map(|p| p[c] as i32);
                (last - b - (w - b) * GREY as i32 / 255).abs() > 2 + (w - b).abs() / 6
            });
            if moved {
                *o = [last[0], last[1], last[2], 255];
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
    });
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
    let mut p = crate::naming::named(dir, &stem, &format!(" ({what})"), ext);
    let mut n = 2;
    while p.exists() {
        p = crate::naming::named(dir, &stem, &format!(" ({what} {n})"), ext);
        n += 1;
    }
    p
}

/// Make a file beside `src`, named after it and `what`: `make` gets a place for it. It's beside `src`
/// only when it's whole, also when Sharecrab ends in the middle, and not when `look` is to stop.
pub fn make_beside<T>(src: &Path, what: &str, ext: &str, look: &crate::movie::Look, make: impl FnOnce(&Path) -> Result<T, String>) -> Result<(PathBuf, T), String> {
    let made = crate::os::files::working_folder().join(format!("{MADE}{:x}.{ext}", crate::naming::random_u64()));
    // (A file on another drive can't be renamed to it. It's copied under this name first.)
    let near = src.with_file_name(made.with_extension("tmp").file_name().unwrap_or_default());
    let place = |file: &Path| {
        let _only = crate::os::files::Placing::start(src);
        let to = beside(src, what, ext);
        crate::savefile::when_free(crate::savefile::LONG_WAIT, crate::os::files::used, || std::fs::rename(file, &to)).map(|()| to)
    };
    // (Said before the work, which can take an hour.)
    let folder = src.parent().unwrap_or(Path::new(""));
    if let Err(e) = std::fs::File::create_new(&near) {
        return Err(format!("Nothing can be saved in {}: {e}. Copy the file to another folder first.", folder.display()));
    }
    let _ = std::fs::remove_file(&near);
    // (What was left when Sharecrab ended in the middle, a day ago or more.)
    for f in std::fs::read_dir(near.parent().unwrap_or(folder)).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        // (Only our own: its name is all that tells, and the person's folder can have others' files.)
        let ours = name.strip_prefix(MADE).and_then(|n| n.strip_suffix(".tmp")).is_some_and(|n| u64::from_str_radix(n, 16).is_ok_and(|number| format!("{number:x}") == n));
        let old = || f.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 24 * 3600)));
        if ours && old() {
            let _ = std::fs::remove_file(f.path());
        }
    }
    look.saved(0, 1);
    let done = make(&made).and_then(|said| {
        look.goes_on()?;
        let to = place(&made).or_else(|_| copy(&made, &near, look).and_then(|()| place(&near))).map_err(|e| look.goes_on().err().unwrap_or(format!("Couldn't save it: {e}")))?;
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

/// A GIF, with a limit on what one picture of it may take. (The library has none of its own, and 43
/// bytes can ask for 17 GB.)
pub(crate) fn gif(path: &Path) -> Result<image::codecs::gif::GifDecoder<ends::Ends>, String> {
    let file = ends::Ends::open(path).map_err(|e| e.to_string())?;
    let mut decoder = image::codecs::gif::GifDecoder::new(file).map_err(|e| e.to_string())?;
    decoder.set_limits(image::Limits::default()).map_err(|e| e.to_string())?;
    Ok(decoder)
}

/// A picture file as it's meant to look: upright, in the colours its profile means, and with the
/// light values of HDR and EXR files brought to the screen's. The running Sharecrab lets another
/// program read it (`picturefiles::still`).
pub fn open(path: &Path) -> Result<RgbaImage, String> {
    crate::picturefiles::still(path)
}

/// A large picture is only read when there is room for it so many times.
const COPIES: u64 = 4;

/// Why a picture isn't read although nothing is wrong with it.
pub const TOO_LARGE: &str = "Image exceeds the decoded size limit";
pub const NO_MEMORY: &str = "Not enough memory for this picture";

/// `open`, in this program and for the kinds the picture library knows. `limit`: the most bytes it may have unpacked.
pub(crate) fn read(path: &Path, limit: u64) -> Result<RgbaImage, String> {
    let e = |e: image::ImageError| e.to_string();
    let mut reader = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let kind = reader.format();
    let light = matches!(kind, Some(image::ImageFormat::Hdr | image::ImageFormat::OpenExr));
    let mut most = image::Limits::default();
    most.max_alloc = Some(limit.max(LIMIT));
    reader.limits(most);
    let mut decoder = reader.into_decoder().map_err(e)?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    let bytes = decoder.total_bytes();
    if bytes > limit || bytes > LIMIT && pixels > LARGEST {
        return Err(TOO_LARGE.into());
    }
    // (A grey one takes four times as much later.)
    if bytes.max(pixels * 4) > LIMIT {
        // (Most readers find out by themselves, before they fill the memory, that a small file can't have so much in
        // it. These fill up what is missing. So many pixels are in one byte at most.)
        let packed = match kind {
            Some(image::ImageFormat::Bmp) => 256,
            Some(image::ImageFormat::Jpeg) => 512,
            Some(image::ImageFormat::Gif) => 4096,
            _ => u64::MAX,
        };
        if std::fs::metadata(path).map_err(|e| e.to_string())?.len() < pixels / packed {
            return Err(crate::picturefiles::DAMAGED.into());
        }
        // (For what is read, what comes of it, and its copies. The system can end a program that takes more.)
        if limit > LIMIT && crate::os::pc::free_memory() < pixels * 4 * COPIES {
            return Err(NO_MEMORY.into());
        }
    }
    let (upright, colours) = (decoder.orientation().map_err(e)?, profile(&mut decoder));
    let mut img = DynamicImage::from_decoder(decoder).map_err(e)?;
    img.apply_orientation(upright);
    Ok(if light { from_light(img) } else { on_screen(img, colours.as_ref()) })
}

/// Save as the file name's kind says: png, jpg, webp, bmp, gif or ico.
pub fn save(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    crate::savefile::write_whole(path, &file_of(img, &ext, jpeg_quality)?).map_err(|e| e.to_string())
}

/// What is in a file of this kind.
pub fn file_of(img: &RgbaImage, ext: &str, jpeg_quality: u8) -> Result<Vec<u8>, String> {
    let ext = ext.to_ascii_lowercase();
    // (A larger BMP could be written, but not opened again.)
    let (w, h) = img.dimensions();
    if matches!(ext.as_str(), "bmp" | "gif") && w.max(h) > 65_535 {
        return Err(format!("a {} holds at most 65535×65535 pixels, this picture has {w}×{h}", ext.to_uppercase()));
    }
    // (A GIF has no half see-through pixels, and its writer makes each one that is seen a little solid: a faint shadow
    // would be a black block.)
    let clear = (ext == "gif" && !opaque(img)).then(|| each_pixel(img, |[r, g, b, a]| if a < crate::gifrec::SEEN { [0; 4] } else { [r, g, b, 255] }));
    let img = clear.as_ref().unwrap_or(img);
    Ok(match ext.as_str() {
        "png" => {
            let mut b = Vec::new();
            crate::encode::png_bytes(img, false, &mut b)?;
            b
        }
        "jpg" | "jpeg" | "jfif" if opaque(img) => crate::encode::jpeg_bytes(img, jpeg_quality)?,
        "jpg" | "jpeg" | "jfif" => crate::encode::jpeg_bytes(&flatten(img, Rgba([255, 255, 255, 255])), jpeg_quality)?,
        "webp" => crate::webpfile::file(crate::cores::usable(crate::cores::MOST), img, 4, img.dimensions())?,
        "ico" => icon(img, &[16, 24, 32, 48, 64, 128, 256])?,
        "gif" if !opaque(img) => see_through_gif(img)?,
        _ => {
            let f = image::ImageFormat::from_extension(&ext).ok_or_else(|| format!("can't save .{ext} files"))?;
            let mut c = std::io::Cursor::new(Vec::new());
            img.write_to(&mut c, f).map_err(|e| e.to_string())?;
            c.into_inner()
        }
    })
}

/// A GIF of a picture whose pixels are solid or clear. (The library takes the colour that is nearest to "clear" for it. That
/// can be black, and then all that is black is clear.)
fn see_through_gif(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let (Ok(w), Ok(h)) = (u16::try_from(img.width()), u16::try_from(img.height())) else {
        return Err("it's too large for a GIF".into());
    };
    // (The clear ones get a colour that is there, so that none is made for them.)
    let any = img.pixels().find(|p| p[3] > 0).copied().unwrap_or(Rgba([0, 0, 0, 255])).0;
    let mut solid = each_pixel(img, |p| if p[3] > 0 { p } else { any });
    let mut frame = gif::Frame::from_rgba_speed(w, h, &mut solid, 1);
    let colours = frame.palette.get_or_insert_default();
    let places = frame.buffer.to_mut();
    let clear = if colours.len() < 3 * 256 {
        colours.extend([0; 3]);
        colours.len() / 3 - 1
    } else {
        // The rarest one makes room: its pixels get the nearest of the others.
        let mut used = [0u32; 256];
        img.pixels().zip(&*places).filter(|(p, _)| p[3] > 0).for_each(|(_, n)| used[*n as usize] += 1);
        let rare = (0..256).min_by_key(|n| used[*n]).unwrap_or(0);
        let of = |n: usize| [0, 1, 2].map(|c| i32::from(colours[n * 3 + c]));
        let far = |n: usize| of(n).into_iter().zip(of(rare)).map(|(a, b)| (a - b).pow(2)).sum::<i32>();
        let near = (0..256).filter(|n| *n != rare).min_by_key(|n| far(*n)).unwrap_or(0) as u8;
        places.iter_mut().filter(|n| **n == rare as u8).for_each(|n| *n = near);
        rare
    } as u8;
    places.iter_mut().zip(img.pixels()).filter(|(_, p)| p[3] == 0).for_each(|(n, _)| *n = clear);
    frame.transparent = Some(clear);
    let mut file = Vec::new();
    gif::Encoder::new(&mut file, w, h, &[]).and_then(|mut to| to.write_frame(&frame)).map_err(|e| e.to_string())?;
    Ok(file)
}

fn over(d: &mut Rgba<u8>, s: &Rgba<u8>) {
    // (What is seen of the pixel below counts, and not the colour that is stored for what isn't.)
    let (a, below) = (s[3] as u32 * 255, d[3] as u32 * (255 - s[3] as u32));
    if a + below > 0 {
        for k in 0..3 {
            d[k] = ((s[k] as u32 * a + d[k] as u32 * below) / (a + below)) as u8;
        }
        d[3] = ((a + below) / 255) as u8;
    }
}

pub fn flatten(img: &RgbaImage, back: Rgba<u8>) -> RgbaImage {
    let mut out = img.clone();
    crate::cores::rows(&mut out, 4, |_, some| {
        for p in some.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] < 255) {
            let mut on = back;
            over(&mut on, &Rgba(*p));
            *p = on.0;
        }
    });
    out
}

/// The size that `resize` makes of this one. Width or height 0 = keep the shape.
pub fn new_size((iw, ih): (u32, u32), w: u32, h: u32) -> (u32, u32) {
    let (iw, ih) = (iw.max(1), ih.max(1));
    let other = |side: u32, of: u32, to: u32| (u64::from(side) * u64::from(to) / u64::from(of)).clamp(1, u32::MAX.into()) as u32;
    match (w, h) {
        (0, 0) => (iw, ih),
        (w, 0) => (w, other(ih, iw, w)),
        (0, h) => (other(iw, ih, h), h),
        x => x,
    }
}

pub fn resize(img: &RgbaImage, w: u32, h: u32) -> Option<RgbaImage> {
    let (w, h) = new_size(img.dimensions(), w, h);
    (u64::from(w) * u64::from(h) <= LARGEST).then(|| crate::shrink::resize(img, w, h, FilterType::Lanczos3))
}

/// How large pictures of these sizes are together, unless that is too large.
pub fn combined(sizes: impl Iterator<Item = (u32, u32)>, vertical: bool, gap: u32) -> Option<(u32, u32)> {
    let (mut along, mut across) = (0u64, 0u64);
    for (n, (w, h)) in sizes.enumerate() {
        let (long, wide) = if vertical { (h, w) } else { (w, h) };
        along += u64::from(long) + if n > 0 { u64::from(gap) } else { 0 };
        across = across.max(wide.into());
    }
    let (w, h) = if vertical { (across, along) } else { (along, across) };
    (w.saturating_mul(h) <= LARGEST).then_some(())?;
    Some((w.try_into().ok()?, h.try_into().ok()?))
}

/// Pictures one after the other, with a gap.
pub fn combine(list: &[RgbaImage], vertical: bool, gap: u32) -> Option<RgbaImage> {
    if list.is_empty() {
        return None;
    }
    let (w, h) = combined(list.iter().map(|i| i.dimensions()), vertical, gap)?;
    let mut out = RgbaImage::new(w, h);
    let mut at = 0;
    for i in list {
        let (x, y) = if vertical { (0, at) } else { (at, 0) };
        crate::shrink::put(&mut out, i, (x, y));
        at += if vertical { i.height() } else { i.width() } + gap;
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
    // The text is centred on a point that keeps it inside the margin.
    let width = crate::letters::text_width(text, size);
    let pos = crate::icons::geo::Pos2::new(img.width() as f32 - margin - width / 2.0, img.height() as f32 - margin - size / 2.0);
    let d = (size / 18.0).max(1.0);
    crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(pos.x + d, pos.y + d), text, crate::icons::geo::Color32::BLACK, size, true);
    crate::letters::draw_text(&mut pm, pos, text, crate::icons::geo::Color32::WHITE, size, true);
    let mut out = img.clone();
    for (d, s) in out.pixels_mut().zip(pm.data().chunks_exact(4)) {
        let cover = s[3] as u32 * a as u32 / 255;
        if cover > 0 {
            // (The text's colour comes multiplied with how solid it is.)
            let c = |k: usize| (s[k] as u32 * 255 / s[3] as u32) as u8;
            over(d, &Rgba([c(0), c(1), c(2), cover as u8]));
        }
    }
    Some(out)
}

crate::every::every! {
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
}

impl Effect {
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

    /// How strong it can be. None: it has no strength.
    pub fn strengths(self) -> Option<std::ops::RangeInclusive<f64>> {
        match self {
            Effect::Brightness | Effect::Contrast => Some(-100.0..=100.0),
            Effect::Blur | Effect::Sharpen => Some(0.0..=100.0),
            _ => None,
        }
    }
}

pub fn effect(img: &RgbaImage, e: Effect, strength: f32) -> RgbaImage {
    let bright = |p: [u8; 4]| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
    match e {
        Effect::Grey => each_pixel(img, |p| {
            let y = bright(p).round() as u8;
            [y, y, y, p[3]]
        }),
        Effect::Sepia => each_pixel(img, |p| {
            let y = bright(p);
            [(y * 1.07).round() as u8, (y * 0.87).round() as u8, (y * 0.67).round() as u8, p[3]]
        }),
        Effect::Invert => each_pixel(img, |[r, g, b, a]| [255 - r, 255 - g, 255 - b, a]),
        Effect::Brightness => {
            let more = (strength * 1.5) as i32;
            let lit = |v: u8| (i32::from(v) + more).clamp(0, 255) as u8;
            each_pixel(img, |[r, g, b, a]| [lit(r), lit(g), lit(b), a])
        }
        Effect::Contrast => {
            // (Each value there is, once.)
            let table = RgbaImage::from_fn(64, 1, |x, _| Rgba(std::array::from_fn(|k| (x as usize * 4 + k) as u8)));
            let table = imageops::contrast(&table, strength);
            let toned = |v: u8| table.as_raw()[v as usize];
            each_pixel(img, |[r, g, b, a]| [toned(r), toned(g), toned(b), a])
        }
        Effect::Blur => {
            let soft = (strength / 8.0).max(0.1);
            // (It is the middle of up to `soft` + 3 rows on each side, three times.)
            softened(img, 3 * (soft.ceil() as u32 + 3), |strip| imageops::fast_blur(strip, soft))
        }
        Effect::Sharpen => sharpened(img, (strength / 30.0).max(0.3), 1),
        Effect::FlipH | Effect::FlipV => {
            let mut out = img.clone();
            if e == Effect::FlipH { imageops::flip_horizontal_in_place(&mut out) } else { imageops::flip_vertical_in_place(&mut out) }
            out
        }
        Effect::Rotate => turned(img, 1),
    }
}

/// The picture after so many quarter turns to the right.
pub fn turned(img: &RgbaImage, turns: u8) -> RgbaImage {
    let (w, h) = if turns % 2 == 0 { img.dimensions() } else { (img.height(), img.width()) };
    RgbaImage::from_raw(w, h, crate::gpu::turned_from(img, img.width() as usize, turns)).unwrap_or_default()
}

/// A new picture, with each pixel made from the one in the same place.
fn each_pixel(img: &RgbaImage, made: impl Fn([u8; 4]) -> [u8; 4] + Sync) -> RgbaImage {
    let mut out = RgbaImage::new(img.width(), img.height());
    crate::cores::rows(&mut out, 4, |first, to| {
        let from = &img.as_raw()[first * 4..][..to.len()];
        to.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0).for_each(|(to, p)| *to = made(*p));
    });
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
    crate::cores::rows(&mut out, img.width() as usize * 4, |_, part| {
        for p in part.chunks_exact_mut(4) {
            let mut c = [curve[p[0] as usize] + warm, curve[p[1] as usize], curve[p[2] as usize] - warm];
            let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            for v in &mut c {
                *v = (y + (*v - y) * sat).clamp(0.0, 1.0);
            }
            for i in 0..3 {
                p[i] = (c[i] * 255.0).round() as u8;
            }
        }
    });
    if a.sharpness > 0.5 {
        out = sharpened(&out, 1.0, (40.0 - a.sharpness * 0.38).max(1.0) as i32);
    }
    out
}

/// A coloured gradient around the picture, rounded corners and a soft shadow.
pub fn beautify(img: &RgbaImage, pad: u32, radius: f32, a: [u8; 3], b: [u8; 3]) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    let (ow, oh) = (w + pad * 2, h + pad * 2);
    // How far a point is outside the rounded picture (negative inside).
    let r = radius.min(w.min(h) as f32 / 2.0).max(0.0);
    let dist = |x: f32, y: f32| {
        let qx = (x - w as f32 / 2.0).abs() - (w as f32 / 2.0 - r);
        let qy = (y - h as f32 / 2.0).abs() - (h as f32 / 2.0 - r);
        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
    };
    let soft = (pad as f32 * 0.6).max(1.0);
    let edge = r.ceil() as u32 + 1;
    let inside = |v: u32, size: u32| v >= pad + edge && v + edge < pad + size;
    let pixel = |x: u32, y: u32| {
        let there = (x >= pad && y >= pad && x < pad + w && y < pad + h).then(|| *img.get_pixel(x - pad, y - pad));
        // (Most of it: nothing behind it shows.)
        if let Some(p) = there.filter(|p| p[3] == 255 && inside(x, w) && inside(y, h)) {
            return p;
        }
        let t = (x as f32 / ow as f32 + y as f32 / oh as f32) / 2.0;
        let (px, py) = (x as f32 - pad as f32 + 0.5, y as f32 - pad as f32 + 0.5);
        let s = 1.0 - (dist(px, py - soft * 0.2) / soft).clamp(0.0, 1.0);
        let dark = s * s * 0.45;
        let m = |k: usize| {
            let plain = (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t) as u8;
            (plain as f32 * (1.0 - dark)) as u8
        };
        let mut d = Rgba([m(0), m(1), m(2), 255]);
        let cover = (0.5 - dist(px, py)).clamp(0.0, 1.0);
        if let Some(mut p) = there.filter(|_| cover > 0.0) {
            p[3] = (p[3] as f32 * cover) as u8;
            over(&mut d, &p);
        }
        d
    };
    let mut out = RgbaImage::new(ow, oh);
    let row = ow as usize * 4;
    crate::cores::rows(&mut out, row, |first, part| {
        for (y, line) in part.chunks_exact_mut(row).enumerate() {
            for (x, p) in line.chunks_exact_mut(4).enumerate() {
                p.copy_from_slice(&pixel(x as u32, (first + y) as u32).0);
            }
        }
    });
    out
}

/// A Windows icon holding these sizes (each stored as PNG).
pub fn icon(img: &RgbaImage, sizes: &[u32]) -> Result<Vec<u8>, String> {
    // (Each size takes a look at the whole picture.)
    let pics = crate::cores::each(crate::cores::usable(4), sizes, |s| {
        // Fit inside a transparent square.
        let small = crate::shrink::within(img, *s, FilterType::Lanczos3);
        let mut sq = RgbaImage::new(*s, *s);
        crate::shrink::put(&mut sq, &small, ((s - small.width()) / 2, (s - small.height()) / 2));
        let mut b = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(sq).write_to(&mut b, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok((*s, b.into_inner()))
    });
    let pics = pics.into_iter().collect::<Result<Vec<_>, String>>()?;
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

/// Where the differences are: black where exact, brighter where further off (×8).
pub fn difference_picture(original: &RgbaImage, got: &RgbaImage) -> RgbaImage {
    let mut out = original.clone();
    let row = original.width() as usize * 4;
    crate::cores::rows(&mut out, row, |first, rows| {
        for (y, line) in rows.chunks_exact_mut(row).enumerate() {
            let other = &got.as_raw()[(first + y) * got.width() as usize * 4..][..row];
            for (a, b) in line.as_chunks_mut::<4>().0.iter_mut().zip(other.as_chunks::<4>().0) {
                let d = |k: usize| (a[k].abs_diff(b[k]) as u32 * 8).min(255) as u8;
                // (How solid it is counts for all three.)
                *a = [d(0).max(d(3)), d(1).max(d(3)), d(2).max(d(3)), 255];
            }
        }
    });
    out
}

/// How two pictures differ: share of identical pixels, and a picture of the differences.
pub fn compare(a: &RgbaImage, b: &RgbaImage) -> Result<(f64, RgbaImage), String> {
    if a.dimensions() != b.dimensions() {
        return Err(format!("the pictures have different sizes ({}×{} and {}×{})", a.width(), a.height(), b.width(), b.height()));
    }
    let same = a.as_raw().as_chunks::<4>().0.iter().zip(b.as_raw().as_chunks::<4>().0).filter(|(x, y)| x == y).count();
    Ok((same as f64 / (a.width() as f64 * a.height() as f64), difference_picture(a, b)))
}

/// The endings of the pictures `strip` takes.
pub const STRIPPED: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "avif", "jxl",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];

/// The kind that a picture is saved as when its own can't be written, for iPhone photos, AVIF and JPEG XL: JPEG,
/// because as PNG a photo is many times larger. One that is see-through somewhere stays so, as PNG.
pub fn written_as(img: &RgbaImage) -> &'static str {
    if opaque(img) { "jpg" } else { "png" }
}

/// Camera data that only says which way up a picture is, when the file says so.
fn only_turn(path: &Path) -> Option<[u8; 26]> {
    let mut decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = decoder.orientation().ok()?.to_exif();
    let mut data = *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0";
    data[19] = turn;
    (turn != 1).then_some(data)
}

const NOT_SAFE: &str = "the details of this animation can't be taken out safely, so nothing was changed";

/// The picture again without anything but its pixels and which way up it is (no camera data, places,
/// comments). Kinds that Sharecrab only reads become another one (`written_as`), but an animation stays what it is.
pub fn strip(path: &Path) -> Result<PathBuf, String> {
    use crate::ownreaders::Kind;
    if let Some(kind) = crate::ownreaders::kind(path) {
        if kind.moves(path)? {
            let data = std::fs::read(path).map_err(|e| e.to_string())?;
            let (clean, ext) = if kind == Kind::Jxl { (moving::jxl(&data), "jxl") } else { (moving::avif(data), "avif") };
            let clean = clean.ok_or(NOT_SAFE)?;
            let starts = |file: &Path| kind.frames(file, 2, LIMIT).map(|all| all.into_iter().map(|f| f.into_buffer()).collect::<Vec<_>>());
            let before = starts(path)?;
            let out = beside(path, "no metadata", ext);
            crate::savefile::write_whole(&out, &clean).map_err(|e| e.to_string())?;
            if starts(&out).ok() != Some(before) {
                _ = std::fs::remove_file(&out);
                return Err(NOT_SAFE.into());
            }
            return Ok(out);
        }
        let img = open(path)?;
        let out = beside(path, "no metadata", written_as(&img));
        save(&img, &out, 100)?;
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
    crate::savefile::write_whole(&out, &clean.ok_or("the picture is damaged")?).map_err(|e| e.to_string())?;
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
            out.extend_from_slice(&(crc32(&named)).to_be_bytes());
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

/// A picture's size the way it's shown, without unpacking it. (Not of the kinds in ownreaders.rs.)
pub fn size(path: &Path) -> Option<(u32, u32)> {
    use image::metadata::Orientation::{Rotate270, Rotate270FlipH, Rotate90, Rotate90FlipH};
    let mut decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    let on_its_side = matches!(decoder.orientation(), Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH));
    Some(if on_its_side { (h, w) } else { (w, h) })
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

/// SHA-256, SHA-1, MD5 and CRC-32 of a file, and SHA-512 if it's asked for, as that is the slowest one. The file is
/// read in pieces, and each piece goes to all of them at the same time.
pub fn hashes(path: &Path, with_512: bool) -> Result<Vec<(&'static str, String)>, String> {
    use sha2::Digest;
    use std::io::Read;
    use crate::locks::Mutex;
    const PIECE: usize = 4 << 20;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut s512 = sha2::Sha512::new();
    let (mut s256, mut s1, mut m5, mut crc) = (sha2::Sha256::new(), sha1::Sha1::new(), md5::Md5::new(), flate2::Crc::new());
    // (The slowest ones first.)
    let mut all: Vec<Mutex<Box<dyn FnMut(&[u8]) + Send + '_>>> =
        vec![Mutex::new(Box::new(|p| m5.update(p))), Mutex::new(Box::new(|p| s1.update(p))), Mutex::new(Box::new(|p| s256.update(p))), Mutex::new(Box::new(|p| crc.update(p)))];
    if with_512 {
        all.insert(0, Mutex::new(Box::new(|p| s512.update(p))));
    }
    let mut piece = Vec::new();
    loop {
        piece.clear();
        (&mut f).take(PIECE as u64).read_to_end(&mut piece).map_err(|e| e.to_string())?;
        if piece.is_empty() {
            break;
        }
        // (A small one isn't worth the threads.)
        let at_once = if piece.len() < PIECE / 32 { 1 } else { crate::cores::usable(all.len()) };
        crate::cores::each(at_once, &all, |sum| (sum.lock().unwrap())(&piece));
    }
    drop(all);
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let mut sums = vec![("SHA-256", hex(&s256.finalize())), ("SHA-1", hex(&s1.finalize())), ("MD5", hex(&m5.finalize())), ("CRC-32", format!("{:08x}", crc.sum()))];
    if with_512 {
        sums.push(("SHA-512", hex(&s512.finalize())));
    }
    Ok(sums)
}

/// A folder's contents as an indented text list with sizes.
pub fn folder_list(dir: &Path) -> String {
    first_of_folder(dir, 100_000)
}

/// The same with no more than so many of them.
fn first_of_folder(dir: &Path, most: usize) -> String {
    /// `n`: how many so far. Gives the size, and whether all of the folder is in the list.
    fn walk(d: &Path, depth: usize, out: &mut String, n: &mut usize, most: usize) -> (u64, bool) {
        let (mut total, mut whole) = (0, true);
        let Ok(rd) = std::fs::read_dir(d) else {
            out.push_str(&format!("{}(can't be opened)\n", "  ".repeat(depth)));
            return (0, false);
        };
        let mut list = Vec::new();
        rd.for_each(|e| e.map_or_else(|_| whole = false, |e| list.push(e)));
        list.sort_by_key(|e| e.file_name());
        for e in list {
            if *n >= most || depth > 60 {
                return (total, false);
            }
            *n += 1;
            let name = e.file_name().to_string_lossy().into_owned();
            let pad = "  ".repeat(depth);
            // Links aren't followed.
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    let mut inner = String::new();
                    let (size, all) = walk(&e.path(), depth + 1, &mut inner, n, most);
                    let size_too = if all { "" } else { "more than " };
                    whole &= all;
                    out.push_str(&format!("{pad}{name}\\  ({size_too}{size} bytes)\n{inner}"));
                    total += size;
                }
                Ok(t) if t.is_file() => {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push_str(&format!("{pad}{name}  ({size} bytes)\n"));
                    total += size;
                }
                Ok(_) => out.push_str(&format!("{pad}{name}  (link)\n")),
                Err(_) => {
                    out.push_str(&format!("{pad}{name}  (can't be opened)\n"));
                    whole = false;
                }
            }
        }
        (total, whole)
    }
    let mut out = String::new();
    let mut n = 0;
    let (total, whole) = walk(dir, 1, &mut out, &mut n, most);
    if !whole {
        return format!("{}  (not all of it could be listed: {n} item{} shown, with more than {total} bytes)\n{out}", dir.display(), if n == 1 { " is" } else { "s are" });
    }
    format!("{}  ({total} bytes, {n} item{})\n{out}", dir.display(), crate::plaintext::s_of(n))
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

    /// What a conversion that was cut off left beside the video goes at a later one, but nothing that one makes now or that another program made.
    #[test]
    fn old_halves_go_at_the_next_one() {
        let dir = std::env::temp_dir().join(format!("sharecrab-halves-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: String| dir.join(name);
        let (old, new) = (file(format!("{MADE}1f.tmp")), file(format!("{MADE}2.tmp")));
        let others = [file("notes.tmp".into()), file(format!("{MADE}notes.tmp")), file(format!("{MADE}.tmp"))];
        let days = std::time::Duration::from_secs(2 * 24 * 3600);
        for f in others.iter().chain([&old]) {
            std::fs::File::create(f).unwrap().set_modified(std::time::SystemTime::now() - days).unwrap();
        }
        std::fs::write(&new, b"half").unwrap();
        make_beside(&dir.join("clip.mov"), "converted", "mp4", &Default::default(), |to| std::fs::write(to, b"whole").map_err(|e| e.to_string())).unwrap();
        assert_eq!((old.exists(), new.exists()), (false, true));
        assert!(others.iter().all(|f| f.exists()), "another program's file is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_icon_fills_its_square() {
        let ico = icon(&RgbaImage::from_pixel(97, 97, Rgba([9, 9, 9, 255])), &[16]).unwrap();
        assert!(image::load_from_memory(&ico).unwrap().into_rgba8().pixels().all(|p| p[3] == 255));
    }

    #[test]
    fn each_kind_of_text_in_a_png_is_shown() {
        let packed = |text: &str| {
            let mut to = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
            std::io::Write::write_all(&mut to, text.as_bytes()).unwrap();
            to.finish().unwrap()
        };
        let text = |kind: &[u8], head: &[u8], text: &[u8]| super::details::png_text(kind, &[head, text].concat()).unwrap();
        let is = |name: &str, text: &str| (name.to_string(), text.to_string());
        assert_eq!(text(b"tEXt", b"Title\0", b"Boat"), is("Title", "Boat"));
        assert_eq!(text(b"zTXt", b"Comment\0\0", &packed("Long")), is("Comment", "Long"));
        assert_eq!(text(b"iTXt", b"Author\0\0\0no\0Forfatter\0", "Bjørn".as_bytes()), is("Author", "Bjørn"));
        assert_eq!(text(b"iTXt", b"Author\0\x01\0\0\0", &packed("Kari")), is("Author", "Kari"));
        assert_eq!(text(b"zTXt", b"Big\0\0", &packed(&"x".repeat(1 << 20))).1.chars().count(), 8001);
        // The author stands behind a long start, also in the other kinds.
        let long = "x".repeat(700) + "Kari";
        assert!(text(b"tEXt", b"XML\0", long.as_bytes()).1.ends_with("Kari"));
        let jpeg = [&b"\xff\xd8\xff\xe0\0\x04ab\xff\xfe\0\x06Boat\xff\xe1\0\x20<x:xmpmeta>"[..], b"Kari</x:xmpmeta>\xff\xda\0\x02"].concat();
        assert_eq!(super::details::other_texts(&jpeg), [is("XMP", "<x:xmpmeta>Kari</x:xmpmeta>"), is("Comment", "Boat")]);
        assert_eq!(super::details::other_texts(b"\xff\xd8\xff\xff\xfe\0\x06Boat\xff\xda\0\x02"), [is("Comment", "Boat")]);
        assert_eq!(super::details::other_texts(b"<rdf:RDF>Kari</rdf:RDF>"), [is("XMP", "<rdf:RDF>Kari</rdf:RDF>")]);
        // A GIF of one picture with a colour table (which holds the mark of a comment), and a comment in two parts.
        let gif = b"GIF89a\x01\0\x01\0\x80\0\0\x21\xfe\x01\x02\x03\x04\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x21\xfe\x02Ka\x02ri\0\x3b";
        assert_eq!(super::details::other_texts(gif), [is("Comment", "Kari")]);
        assert!((0..gif.len()).all(|n| super::details::other_texts(&gif[..n]).len() <= 1));
        assert!(super::details::png_text(b"iTXt", b"Author\0").is_none() && super::details::png_text(b"IDAT", b"a\0b").is_none());
    }

    /// In parts on all cores it's the very picture that the library makes at once.
    #[test]
    fn sharpens_as_the_library_does() {
        let img = RgbaImage::from_fn(700, 611, |x, y| Rgba([(x * x / 7 + y * 31) as u8, (x * 13 ^ y * 29) as u8, (y * y) as u8, 255]));
        let sharp = Adjust { sharpness: 80.0, ..Default::default() };
        assert!(adjust(&img, &sharp) == imageops::unsharpen(&img, 1.0, 9));
    }

    #[test]
    fn a_grey_picture_stays_as_it_is() {
        let greys = RgbaImage::from_fn(256, 1, |x, _| Rgba([x as u8, x as u8, x as u8, 255]));
        assert!(effect(&greys, Effect::Grey, 0.0) == greys);
        // A strength of another effect that this one can't have is none.
        let edge = RgbaImage::from_fn(64, 64, |x, _| Rgba(if x < 32 { [0, 0, 0, 255] } else { [255; 4] }));
        for soft in [Effect::Blur, Effect::Sharpen] {
            assert!(effect(&edge, soft, -100.0) == effect(&edge, soft, 0.0));
        }
    }

    /// What isn't seen gives no colour to what is.
    #[test]
    fn a_clear_pixel_gives_no_colour() {
        let img = RgbaImage::from_fn(64, 64, |x, y| if (16..48).contains(&x) && (16..48).contains(&y) { Rgba([230, 230, 230, 255]) } else { Rgba([0; 4]) });
        for (n, made) in [resize(&img, 40, 40).unwrap(), resize(&img, 100, 0).unwrap(), effect(&img, Effect::Blur, 30.0), effect(&img, Effect::Sharpen, 50.0), crate::shrink::thumbnail(img.clone(), 20, 20)].into_iter().enumerate() {
            // (Of one that is nearly clear, only few steps of its colour are kept while it's mixed.)
            let wrong = made.pixels().find(|p| p[3] > 32 && p[0].abs_diff(230) > 12);
            assert!(wrong.is_none(), "{n}: {wrong:?}");
        }
    }

    /// Only what is clear in the picture is clear in its GIF, also when the nearest colour is black.
    #[test]
    fn black_stays_solid_in_a_gif() {
        let mut noise = 3u32;
        let mut img = RgbaImage::from_fn(320, 200, |x, y| {
            if x < 310 {
                return Rgba([0, 0, 0, 255]);
            }
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Rgba([x as u8, y as u8, (noise >> 24) as u8, 255])
        });
        img.put_pixel(0, 0, Rgba([0; 4]));
        let few = RgbaImage::from_fn(9, 9, |x, y| if x == y { Rgba([0; 4]) } else { Rgba([0, 0, x as u8, 255]) });
        for (img, clear) in [(img, 1), (few, 9), (RgbaImage::new(3, 2), 6)] {
            let back = image::load_from_memory(&file_of(&img, "gif", 100).unwrap()).unwrap().into_rgba8();
            assert!(back.pixels().filter(|p| p[3] == 0).count() == clear && back.pixels().zip(img.pixels()).all(|(a, b)| a[3] == b[3]));
        }
    }

    /// A long picture keeps its shape.
    #[test]
    fn a_long_picture_is_not_squashed() {
        assert_eq!(new_size((1920, 40_000), 1280, 0), (1280, 26_666));
        assert_eq!(new_size((1200, 30_000), 0, 0), (1200, 30_000));
        assert!(resize(&pic(1, 60_000), 20_000, 0).is_none());
    }

    /// Wide letters are inside the picture as well.
    #[test]
    fn a_watermark_is_whole() {
        let img = pic(600, 100);
        for text in ["MMMMMMMMMMMMMMMM", "WWW.EXAMPLE.COM"] {
            let marked = watermark(&img, text, 30.0, 1.0).unwrap();
            assert!((0..100).all(|y| marked.get_pixel(599, y) == img.get_pixel(599, y)), "{text}");
        }
    }

    /// The size of a result is known before its pictures are read.
    #[test]
    fn what_is_too_large_together_is_known_from_the_sizes() {
        let sizes = [(10, 20), (30, 5)];
        assert_eq!(combined(sizes.into_iter(), false, 3), Some((43, 20)));
        assert_eq!(combined(sizes.into_iter(), true, 3), Some((30, 28)));
        assert_eq!(combined([(20_000, 10_000); 2].into_iter(), true, 0), Some((20_000, 20_000)));
        assert_eq!(combined([(20_000, 10_000); 2].into_iter(), true, 1), None);
        assert_eq!(combined([(u32::MAX, 1); 3].into_iter(), false, 9), None);
    }

    /// A GIF has no half see-through pixels: a faint shadow goes, and doesn't become a black block.
    #[test]
    fn a_faint_shadow_is_not_solid_in_a_gif() {
        let img = RgbaImage::from_fn(64, 1, |x, _| if x < 32 { Rgba([200, 90, 10, 255]) } else { Rgba([0, 0, 0, 64 - x as u8]) });
        let back = image::load_from_memory(&file_of(&img, "gif", 100).unwrap()).unwrap().into_rgba8();
        assert!(back.pixels().take(32).all(|p| p[3] == 255) && back.pixels().skip(32).all(|p| p[3] == 0));
    }

    /// What is stored under a see-through pixel isn't seen in what is drawn over it.
    #[test]
    fn a_text_over_nothing_keeps_its_colour() {
        let of = |under: u8| {
            let mut d = Rgba([under, under, under, 0]);
            over(&mut d, &Rgba([255, 255, 255, 100]));
            d
        };
        assert_eq!((of(0), of(255)), (Rgba([255, 255, 255, 100]), Rgba([255, 255, 255, 100])));
        let mut solid = Rgba([10, 20, 30, 255]);
        over(&mut solid, &Rgba([250, 250, 250, 51]));
        assert_eq!(solid, Rgba([58, 66, 74, 255]));
    }

    /// A list that leaves things out says so.
    #[test]
    fn a_long_list_of_a_folder_says_that_it_is_not_whole() {
        let dir = std::env::temp_dir().join(format!("sharecrab-listed-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("b")).unwrap();
        ["a", "b/1", "b/2", "c"].iter().for_each(|f| std::fs::write(dir.join(f), "four").unwrap());
        let (whole, some) = (first_of_folder(&dir, 5), first_of_folder(&dir, 3));
        // A folder that lies too deep is left out, and nothing else.
        std::fs::create_dir_all((0..70).fold(dir.join("b"), |d, _| d.join("d"))).unwrap();
        let deep = first_of_folder(&dir, 500);
        assert!(deep.contains("with more than 16 bytes") && deep.contains("  c") && deep.contains("(more than 8 bytes)"), "{deep}");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(whole.contains("(16 bytes, 5 items)") && whole.contains("(8 bytes)"), "{whole}");
        // Links are named, and so is what can't be opened.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(dir.join("shut")).unwrap();
            std::os::unix::fs::symlink("/", dir.join("a link")).unwrap();
            assert!(folder_list(&dir).contains("a link  (link)"));
            std::fs::set_permissions(dir.join("shut"), std::fs::Permissions::from_mode(0)).unwrap();
            let kept_out = std::fs::read_dir(dir.join("shut")).is_err();
            let list = folder_list(&dir);
            assert!(!kept_out || list.contains("not all of it") && list.contains("(can't be opened)"), "{list}");
            std::fs::set_permissions(dir.join("shut"), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(some.contains("3 items are shown, with more than 8 bytes") && some.contains("(more than 4 bytes)") && !some.contains("  c"), "{some}");
    }

    /// All effects are the very pictures that the library makes at once, whatever the size and the strength.
    #[test]
    fn effects_are_as_the_library_makes_them() {
        for (w, h) in [(1, 1), (3, 2), (1, 400), (5000, 3), (9000, 70), (700, 611)] {
            let img = RgbaImage::from_fn(w, h, |x, y| Rgba([(x * x / 7 + y * 31) as u8, (x * 13 ^ y * 29) as u8, (y * y) as u8, (x * y / 50) as u8]));
            let toned = |parts: [f32; 3]| {
                let mut out = img.clone();
                for p in out.pixels_mut() {
                    let y = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
                    (0..3).for_each(|k| p[k] = (y * parts[k]).round().clamp(0.0, 255.0) as u8);
                }
                out
            };
            let mut inverted = img.clone();
            imageops::invert(&mut inverted);
            let right = [toned([1.0; 3]), toned([1.07, 0.87, 0.67]), inverted, imageops::flip_horizontal(&img), imageops::flip_vertical(&img), imageops::rotate90(&img)];
            for (e, right) in [Effect::Grey, Effect::Sepia, Effect::Invert, Effect::FlipH, Effect::FlipV, Effect::Rotate].into_iter().zip(right) {
                assert!(effect(&img, e, 50.0) == right, "{}, {w} x {h}", e.label());
            }
            for s in [-100.0, -33.0, 0.0, 1.0, 20.0, 40.0, 63.0, 100.0f32] {
                let what = format!("{w} x {h}, {s}");
                assert!(effect(&img, Effect::Brightness, s) == imageops::brighten(&img, (s * 1.5) as i32), "brightness, {what}");
                // (The library changes how solid a pixel is as well.)
                let solid_as_before = |mut made: RgbaImage| {
                    made.pixels_mut().zip(img.pixels()).for_each(|(to, from)| to[3] = from[3]);
                    made
                };
                assert!(effect(&img, Effect::Contrast, s) == solid_as_before(imageops::contrast(&img, s)), "contrast, {what}");
                let mut solid = img.clone();
                solid.pixels_mut().for_each(|p| p[3] = 255);
                assert!(effect(&solid, Effect::Blur, s) == imageops::fast_blur(&solid, (s.max(0.0) / 8.0).max(0.1)), "blur, {what}");
                assert!(effect(&solid, Effect::Sharpen, s) == imageops::unsharpen(&solid, (s.max(0.0) / 30.0).max(0.3), 1), "sharpen, {what}");
                assert!(effect(&img, Effect::Sharpen, s).pixels().zip(img.pixels()).all(|(a, b)| a[3] == b[3]), "sharpen, {what}");
            }
        }
    }

    /// What is saved with the longest side of its kind opens again, and one pixel more is refused.
    #[test]
    fn the_longest_picture_opens_again() {
        let dir = std::env::temp_dir().join(format!("sharecrab-longest-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        for (ext, longest) in [("webp", 16_383), ("jpg", 65_500), ("gif", 65_535), ("bmp", 65_535), ("png", 1_000_000)] {
            let file = dir.join(format!("a.{ext}"));
            for (w, h) in [(longest, 1), (1, longest)] {
                save(&pic(w, h), &file, 90).unwrap();
                assert_eq!(open(&file).unwrap().dimensions(), (w, h), "{ext}");
            }
            for (w, h) in [(longest + 1, 1), (1, longest + 1)] {
                let said = file_of(&pic(w, h), ext, 90).map(|_| ());
                assert!(if ext == "png" { said.is_ok() } else { said.is_err_and(|why| why.contains(&longest.to_string())) }, "{ext}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A very large picture is made in many strips, and no row shows where one ends.
    #[test]
    fn many_strips_are_one_picture() {
        let img = RgbaImage::from_fn(90, 1000, |x, y| Rgba([(x * x / 7 + y * 31) as u8, (x * 13 ^ y * 29) as u8, (y * y) as u8, (x * y / 50) as u8]));
        for pixels in [1, 90 * 77, 90 * 500] {
            assert!(in_strips_of(pixels, &img, 15, |strip| imageops::fast_blur(strip, 2.0)) == imageops::fast_blur(&img, 2.0), "{pixels}");
            assert!(in_strips_of(pixels, &img, 12, |strip| imageops::unsharpen(strip, 2.0, 1)) == imageops::unsharpen(&img, 2.0, 1), "{pixels}");
        }
    }

    /// What a person opens can be larger than what is read without them, and a small file doesn't get the memory
    /// that it asks for.
    #[test]
    fn how_large_a_picture_can_be() {
        let dir = std::env::temp_dir().join(format!("sharecrab-large-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let little = pic(64, 64);
        // Each says that it is this large, and has 64 × 64 pixels in it.
        let says = |ext: &str, side: u32| {
            let mut bytes = if ext == "grey" { Vec::new() } else { file_of(&little, ext, 90).unwrap() };
            if ext == "grey" {
                image::codecs::jpeg::JpegEncoder::new(&mut bytes).encode(&[9; 64 * 64], 64, 64, image::ExtendedColorType::L8).unwrap();
            }
            let short = side as u16;
            match ext {
                "png" => {
                    bytes[16..24].copy_from_slice(&[side.to_be_bytes(), side.to_be_bytes()].concat());
                    let mut head = Vec::new();
                    crate::pngfile::chunk(&mut head, b"IHDR", &[&bytes[16..29]]);
                    bytes[8..33].copy_from_slice(&head);
                }
                "bmp" => bytes[18..26].copy_from_slice(&[side.to_le_bytes(), side.to_le_bytes()].concat()),
                "gif" => bytes[6..10].copy_from_slice(&[short.to_le_bytes(), short.to_le_bytes()].concat()),
                _ => {
                    let at = bytes.windows(2).position(|b| b == [0xFF, 0xC0]).unwrap() + 5;
                    bytes[at..at + 4].copy_from_slice(&[short.to_be_bytes(), short.to_be_bytes()].concat());
                }
            }
            let file = dir.join(format!("{side}.{ext}"));
            std::fs::write(&file, bytes).unwrap();
            file
        };
        let said = |what: Result<RgbaImage, String>| what.err().unwrap();
        for ext in ["png", "bmp", "gif", "jpg", "grey"] {
            let file = says(ext, 20_000);
            let why = said(open(&file));
            assert!(if ext == "png" { why.contains("enough data") } else { why == crate::picturefiles::DAMAGED }, "{ext}: {why}");
            let alone = said(crate::picturefiles::small(&file, 300).map(|i| i.0));
            assert_eq!(alone, if ext == "grey" { crate::picturefiles::DAMAGED } else { TOO_LARGE }, "{ext}");
            assert!(ext == "grey" || said(open(&says(ext, 20_001))) == TOO_LARGE, "{ext}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn pic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, (x ^ y) as u8, 255]))
    }

    #[test]
    fn sizes_parts_and_joins() {
        let a = pic(100, 40);
        assert_eq!(resize(&a, 50, 0).unwrap().dimensions(), (50, 20));
        assert_eq!(resize(&a, 0, 80).unwrap().dimensions(), (200, 80));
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
        let h = hashes(&t, false).unwrap();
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
            .flat_map(|c| [&(c.len() as u32 - 4).to_be_bytes()[..], c, &crc32(c).to_be_bytes()].concat())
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

    /// The pieces of a file go to each sum in their order, whatever its length.
    #[test]
    fn hashes_of_large_files() {
        use sha2::Digest;
        let file = std::env::temp_dir().join(format!("sharecrab-hashes-{}", crate::naming::random_u64()));
        for long in [0usize, 1, 131_071, 131_073, 4 << 20, (4 << 20) + 5, 9_000_001] {
            let data: Vec<u8> = (0..long).map(|i| (i * 2_654_435_761 >> 13) as u8).collect();
            std::fs::write(&file, &data).unwrap();
            let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
            let right = [hex(&sha2::Sha256::digest(&data)), hex(&sha1::Sha1::digest(&data)), hex(&md5::Md5::digest(&data)), format!("{:08x}", crc32(&data)), hex(&sha2::Sha512::digest(&data))];
            assert_eq!(hashes(&file, true).unwrap().into_iter().map(|h| h.1).collect::<Vec<_>>(), right, "{long} bytes");
        }
        std::fs::write(&file, "123456789").unwrap();
        assert_eq!(hashes(&file, false).unwrap()[3].1, "cbf43926");
        let _ = std::fs::remove_file(&file);
    }

    /// What is done on several cores gives the pixels of one after the other, also where a core has only a few.
    #[test]
    fn large_and_tiny_pictures_get_the_same_pixels() {
        let mut noise = 5u32;
        for (w, h) in [(1, 1), (3, 2), (501, 1), (1, 501), (701, 503)] {
            let mut any = |solid: bool| RgbaImage::from_fn(w, h, |x, y| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut p = noise.to_be_bytes();
                if solid || (x / 5 + y / 3) % 3 == 0 { p[3] = 255 } else if (x + y) % 7 == 0 { p[3] = 0 }
                Rgba(p)
            });
            let (img, solid, third) = (any(false), any(true), any(true));
            let back = Rgba([250, 100, 3, 255]);
            let right = RgbaImage::from_fn(w, h, |x, y| { let mut on = back; over(&mut on, img.get_pixel(x, y)); on });
            assert!(flatten(&img, back) == right, "{w} x {h}");
            let right = RgbaImage::from_fn(w, h, |x, y| {
                let (a, b) = (img.get_pixel(x, y), solid.get_pixel(x, y));
                let d = |k: usize| ((a[k] as i32 - b[k] as i32).unsigned_abs() * 8).min(255) as u8;
                Rgba([d(0).max(d(3)), d(1).max(d(3)), d(2).max(d(3)), 255])
            });
            // (Over white, black and grey, as something of this colour and see-through is photographed.)
            let over_it = |back: u8| RgbaImage::from_fn(w, h, |x, y| { let mut on = Rgba([back, back, back, 255]); over(&mut on, img.get_pixel(x, y)); on });
            let shots = [over_it(255), over_it(0), over_it(GREY)];
            let seen = |x: u32, y: u32| see_through(&shots.each_ref().map(|shot| imageops::crop_imm(shot, x, y, 1, 1).to_image())).map_or([0; 4], |one| one[(0, 0)].0);
            let all = RgbaImage::from_fn(w, h, |x, y| Rgba(seen(x, y)));
            let cut = see_through(&shots).unwrap();
            let left = all.enumerate_pixels().filter(|p| p.2[3] > 2).map(|p| p.0).min().unwrap();
            let top = all.enumerate_pixels().filter(|p| p.2[3] > 2).map(|p| p.1).min().unwrap();
            assert!(cut.enumerate_pixels().all(|(x, y, p)| *p == all[(x + left, y + top)] || p[3] <= 2), "{w} x {h}");
            let equal = img.pixels().zip(solid.pixels()).filter(|(a, b)| a == b).count();
            assert_eq!(compare(&img, &solid).unwrap(), (equal as f64 / (w * h) as f64, right));
            let list = [solid.clone(), img.clone(), third.clone()];
            for vertical in [false, true] {
                let (step_x, step_y) = if vertical { (0, h + 2) } else { (w + 2, 0) };
                let mut right = RgbaImage::new(if vertical { w } else { 3 * w + 4 }, if vertical { 3 * h + 4 } else { h });
                (0i64..).zip(&list).for_each(|(n, i)| imageops::replace(&mut right, i, n * step_x as i64, n * step_y as i64));
                assert!(combine(&list, vertical, 2).unwrap() == right, "{w} x {h}");
            }
        }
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
