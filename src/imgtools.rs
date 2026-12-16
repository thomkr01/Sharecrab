//! Picture and file tools: resize, convert, combine, split, watermark, effects, beautify, compare,
//! icons, metadata, checksums and folder lists. Nothing here overwrites a file: results get a new
//! name next to the original.

use image::imageops::{self, FilterType};
use image::{DynamicImage, Rgba, RgbaImage};
use std::path::{Path, PathBuf};

/// `name (what).ext` beside `src`, numbered when it's taken.
/// Make the corners outside a rounded window see-through (Windows 11 draws windows with round
/// corners; the pixels there are whatever was behind the window). Edges are smoothed.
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

/// Save as the file name's kind says: png, jpg, webp, bmp, gif or ico.
pub fn save(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let bytes = match ext.as_str() {
        "png" => {
            let mut b = Vec::new();
            crate::tasks::png_bytes(img, false, &mut b)?;
            b
        }
        "jpg" | "jpeg" => {
            let mut b = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, jpeg_quality.clamp(1, 100))
                .encode_image(&flatten(img, Rgba([255, 255, 255, 255])))
                .map_err(|e| e.to_string())?;
            b
        }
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

fn flatten(img: &RgbaImage, back: Rgba<u8>) -> image::RgbImage {
    let mut b = RgbaImage::from_pixel(img.width(), img.height(), back);
    for (d, s) in b.pixels_mut().zip(img.pixels()) {
        over(d, s);
    }
    DynamicImage::ImageRgba8(b).to_rgb8()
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

/// The picture again without anything but its pixels (no camera data, places, comments).
pub fn strip(path: &Path) -> Result<PathBuf, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let out = beside(path, "no metadata", &ext);
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let clean = match ext.as_str() {
        "jpg" | "jpeg" => strip_jpeg(&data).ok_or("not a JPEG file")?,
        "png" => strip_png(&data).ok_or("not a PNG file")?,
        _ => return Err("only PNG and JPEG files".into()),
    };
    std::fs::write(&out, clean).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Segments that only describe the picture are left out; the picture data is copied as it is.
fn strip_jpeg(d: &[u8]) -> Option<Vec<u8>> {
    if !d.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let end = i + 2 + len;
        if end > d.len() {
            return None;
        }
        // APP1 and APP3-13, APP15 and comments go. JFIF (APP0), the colour profile (APP2) and
        // Adobe's colour marker (APP14) change how the picture looks, so they stay.
        let drop = m == 0xFE || m == 0xE1 || (0xE3..=0xED).contains(&m) || m == 0xEF;
        if !drop {
            out.extend_from_slice(&d[i..end]);
        }
        i = end;
        if m == 0xDA {
            out.extend_from_slice(&d[i..]);
            return Some(out);
        }
    }
    None
}

fn strip_png(d: &[u8]) -> Option<Vec<u8>> {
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
        if !matches!(&d[i + 4..i + 8], b"tEXt" | b"zTXt" | b"iTXt" | b"eXIf" | b"tIME") {
            out.extend_from_slice(&d[i..end]);
        }
        if &d[i + 4..i + 8] == b"IEND" {
            return Some(out);
        }
        i = end;
    }
    None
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
    if let Ok((w, h)) = image::image_dimensions(path) {
        v.push(("Picture".into(), format!("{w} × {h}")));
    }
    let Ok(data) = std::fs::read(path) else { return v };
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
    if let Ok(x) = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(&data)) {
        for f in x.fields().take(80) {
            v.push((f.tag.to_string(), f.display_value().with_unit(&x).to_string().chars().take(200).collect()));
        }
    }
    v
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
        for b in &buf[..n] {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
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
    format!("{}  ({total} bytes, {n} items)\n{out}", dir.display())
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
        // Nothing is overwritten: the next result gets a number.
        assert_ne!(strip(&j).unwrap(), clean);
        for ext in ["png", "webp", "bmp", "ico", "gif"] {
            let p = dir.join(format!("x.{ext}"));
            match save(&pic(40, 30), &p, 90) {
                Ok(()) => assert!(p.metadata().unwrap().len() > 50),
                Err(e) => panic!("{ext}: {e}"),
            }
        }
        assert!(metadata(&dir.join("x.png")).iter().any(|m| m.1 == "40 × 30"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod corner_tests {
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

#[cfg(windows)]
pub(crate) mod viewer {
    //! The viewer has its own event loop. Opening a file never starts a second tray
    //! host, runs setup, or changes startup or hotkey preferences.
    use crate::associations::{IMAGES, VIDEOS};
    use gpui::{
        div, img, prelude::*, px, rgb, size, App, Application, Bounds, Context, ObjectFit, RenderImage,
        StyledImage, Window, WindowBounds, WindowOptions,
    };
    use image::{AnimationDecoder, Frame, ImageDecoder};

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{
        io::BufReader,
        path::{Path, PathBuf},
        sync::Arc,
    };
    static PREFERRED: AtomicBool = AtomicBool::new(false);

    pub fn set_preferred(on: bool) {
        PREFERRED.store(on, Ordering::Relaxed);
    }

    fn launch(path: &Path) -> bool {
        std::env::current_exe()
            .and_then(|exe| {
                std::process::Command::new(exe)
                    .arg("--view")
                    .arg(path)
                    .spawn()
            })
            .is_ok()
    }

    pub fn supported_file(path: &Path) -> bool {
        path.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                IMAGES
                    .iter()
                    .chain(VIDEOS)
                    .any(|e| ext.eq_ignore_ascii_case(e))
            })
            && path.is_file()
    }

    pub fn open_preferred(path: &Path) -> bool {
        PREFERRED.load(Ordering::Relaxed) && supported_file(path) && launch(path)
    }

    pub fn pick() {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Pictures", IMAGES)
            .add_filter("Videos", VIDEOS)
            .add_filter("All files", &["*"])
            .pick_file()
        {
            launch(&path);
        }
    }

    const LIMIT: u64 = 512 * 1024 * 1024;

    fn frames(input: image::Frames<'_>) -> Result<Vec<Frame>, String> {
        let mut result = Vec::new();
        let mut left = LIMIT;
        for frame in input {
            let frame = frame.map_err(|e| e.to_string())?;
            left = left
                .checked_sub(frame.buffer().as_raw().len() as u64)
                .ok_or("Animation exceeds the 512 MiB decoded frame limit")?;
            result.push(frame);
        }
        if result.is_empty() {
            return Err("Empty animation".into());
        }
        Ok(result)
    }

    fn decode(path: &Path, ext: &str) -> Result<Vec<Frame>, String> {
        let file = || {
            std::fs::File::open(path)
                .map(BufReader::new)
                .map_err(|e| e.to_string())
        };
        match ext {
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
                let mut raw = pixmap.take();
                for pixel in raw.chunks_exact_mut(4) {
                    let alpha = u16::from(pixel[3]);
                    if alpha != 0 {
                        for channel in &mut pixel[..3] {
                            *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                        }
                    }
                }
                return Ok(vec![Frame::new(
                    image::RgbaImage::from_raw(w, h, raw).ok_or("Invalid SVG")?,
                )]);
            }
            "webp" => {
                let d = image::codecs::webp::WebPDecoder::new(file()?).map_err(|e| e.to_string())?;
                if d.has_animation() {
                    return frames(d.into_frames());
                }
            }
            "png" | "apng" => {
                let d = image::codecs::png::PngDecoder::new(file()?).map_err(|e| e.to_string())?;
                if d.is_apng().unwrap_or(false) {
                    return frames(d.apng().map_err(|e| e.to_string())?.into_frames());
                }
            }
            _ => {}
        }
        let mut decoder = image::ImageReader::open(path)
            .map_err(|e| e.to_string())?
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .into_decoder()
            .map_err(|e| e.to_string())?;
        let orientation = decoder.orientation().map_err(|e| e.to_string())?;
        if decoder.total_bytes() > LIMIT {
            return Err("Image exceeds the decoded size limit".into());
        }
        let mut picture = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
        picture.apply_orientation(orientation);
        Ok(vec![Frame::new(picture.into_rgba8())])
    }

    fn picture(path: &Path, ext: &str) -> Result<Arc<RenderImage>, String> {
        let mut data = decode(path, ext)?;
        for frame in &mut data {
            for p in frame.buffer_mut().pixels_mut() {
                p.0.swap(0, 2);
            }
        }
        Ok(Arc::new(RenderImage::new(data)))
    }

    const BAR: f32 = 60.;
    use crate::playback::Output;
    use crate::speaker::Speaker;
    use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
    use std::time::Instant;

    type Message = Result<(f64, Output), String>;

    // A screen recording can represent gigabytes of uncompressed GIF frames.
    // Only keep the current frame and a short queue, even for looping files.
    fn stream_gif(path: &Path, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let mut pts = 0.;
        let mut loops = 0u32;
        loop {
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let decoder =
                image::codecs::gif::GifDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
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

    struct Video {
        path: PathBuf,
        rx: Receiver<Message>,
        pending: Option<(f64, Output)>,
        frame: Option<Arc<RenderImage>>,
        speaker: Option<Speaker>,
        started: Option<Instant>,
        offset: f64,
        paused: bool,
        muted: bool,
        ended: bool,
        status: String,
    }

    impl Video {
        fn open(path: PathBuf, offset: f64) -> Self {
            // Backpressure caps the number of full-size decoded frames. Replacing
            // the receiver on seek/close also cancels its decoder.
            let (tx, rx) = sync_channel(5);
            let source = path.clone();
            std::thread::spawn(move || {
                let emit = |pts, data| tx.send(Ok((pts, data))).is_ok();
                let result = if is_gif(&source) {
                    stream_gif(&source, emit)
                } else {
                    crate::playback::play(&source, offset, emit)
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
                speaker: None,
                started: None,
                offset,
                paused: false,
                muted: false,
                ended: false,
                status: "Loading…".into(),
            }
        }
        fn time(&self) -> f64 {
            self.offset + self.started.map_or(0., |at| at.elapsed().as_secs_f64())
        }
        fn control(&mut self, action: &str, window: &mut Window) {
            match action {
                "Play / pause" if !self.ended => {
                    self.paused = !self.paused;
                    if self.paused {
                        self.offset = self.time();
                        self.started = None;
                    } else if self.frame.is_some() {
                        self.started = Some(Instant::now());
                    }
                    if let Some(speaker) = &self.speaker {
                        speaker.pause(self.paused);
                    }
                }
                "Mute" => {
                    self.muted = !self.muted;
                    if self.muted {
                        self.speaker = None;
                    }
                }
                _ => {
                    let time = match action {
                        "-10s" => (self.time() - 10.).max(0.),
                        "+10s" => self.time() + 10.,
                        _ => 0.,
                    };
                    if let Some(frame) = self.frame.take() {
                        let _ = window.drop_image(frame);
                    }
                    let mut next = Self::open(self.path.clone(), time);
                    next.muted = self.muted;
                    *self = next;
                }
            }
        }
        fn tick(&mut self, window: &mut Window) {
            if self.paused || self.ended {
                return;
            }
            window.request_animation_frame();
            for _ in 0..128 {
                let (pts, output) = match self.pending.take() {
                    Some(v) => v,
                    None => match self.rx.try_recv() {
                        Ok(Ok(v)) => v,
                        Err(TryRecvError::Empty) => return,
                        end => {
                            self.offset = self.time();
                            self.started = None;
                            self.ended = true;
                            self.status = if let Ok(Err(e)) = end {
                                e
                            } else {
                                "Finished".into()
                            };
                            return;
                        }
                    },
                };
                if matches!(output, Output::Progress) {
                    self.status = format!("Seeking… {:.1}s", pts);
                    continue;
                }
                if matches!(output, Output::SilentTrack) {
                    self.status = "Unsupported audio".into();
                    continue;
                }
                if self.started.is_none() {
                    self.started = Some(Instant::now());
                    if self.status == "Loading…" || self.status.starts_with("Seeking") {
                        self.status.clear();
                    }
                }
                let early = if matches!(output, Output::Sound(_)) {
                    0.12
                } else {
                    0.
                };
                if pts > self.time() + early {
                    self.pending = Some((pts, output));
                    return;
                }
                match output {
                    Output::Picture {
                        width,
                        height,
                        bgra,
                    } => {
                        if let Some(pixels) = image::RgbaImage::from_raw(width, height, bgra) {
                            let frame = Arc::new(RenderImage::new(vec![Frame::new(pixels)]));
                            if let Some(old) = self.frame.replace(frame) {
                                let _ = window.drop_image(old);
                            }
                        }
                    }
                    Output::Sound(audio) if !self.muted => {
                        if self.speaker.is_none() {
                            self.speaker = Speaker::new(&audio);
                        }
                        if let Some(speaker) = &mut self.speaker {
                            speaker.write(audio);
                        } else {
                            self.status = "No audio output".into();
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(crate) mod adjust {
        use super::*;
        use crate::photo_edit::{Recipe, Turn};
        use image::RgbaImage;

        pub(super) struct Photo {
            original: Arc<RenderImage>,
            pub image: Arc<RenderImage>,
            retired: Option<Arc<RenderImage>>,
            source: PathBuf,
            pub editing: bool,
            pub busy: bool,
            status: String,
            history: Vec<Recipe>,
            pos: usize,
        }

        #[derive(Clone, Copy)]
        enum Edit {
            Level(usize, f32),
            Transform(Turn),
            Reset,
            Undo,
            Redo,
            Save,
        }

        fn rgba(frame: &RenderImage) -> RgbaImage {
            let size = frame.size(0);
            let mut data = frame.as_bytes(0).unwrap().to_vec();
            for p in data.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, data).unwrap()
        }

        fn save_copy(source: &Path, frame: &RenderImage) -> Result<PathBuf, String> {
            use std::io::{BufWriter, Write};
            let path = crate::imgtools::beside(source, "edited", "png");
            let file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
            let mut out = BufWriter::new(file);
            let result = rgba(frame)
                .write_to(&mut out, image::ImageFormat::Png)
                .map_err(|e| e.to_string())
                .and_then(|_| out.flush().map_err(|e| e.to_string()));
            drop(out);
            if let Err(e) = result {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            Ok(path)
        }

        impl Photo {
            pub fn new(image: Arc<RenderImage>, source: PathBuf) -> Self {
                Self {
                    original: image.clone(),
                    image,
                    source,
                    retired: None,
                    editing: false,
                    busy: false,
                    status: String::new(),
                    history: vec![Recipe::default()],
                    pos: 0,
                }
            }
            pub fn release_old(&mut self, w: &mut Window) {
                if let Some(old) = self.retired.take() {
                    let _ = w.drop_image(old);
                }
            }
            fn edit(&mut self, action: Edit, cx: &mut Context<Viewer>) {
                if self.busy {
                    return;
                }
                let mut next = self.history[self.pos];
                let old = self.pos;
                match action {
                    Edit::Undo if self.pos > 0 => self.pos -= 1,
                    Edit::Redo if self.pos + 1 < self.history.len() => self.pos += 1,
                    Edit::Undo | Edit::Redo => return,
                    Edit::Reset => next = Recipe::default(),
                    Edit::Transform(t) => next.turn(t),
                    Edit::Level(i, step) => {
                        let a = &mut next.levels;
                        let v = &mut [
                            &mut a.light,
                            &mut a.contrast,
                            &mut a.colour,
                            &mut a.warmth,
                            &mut a.sharpness,
                        ][i];
                        **v = (**v + step).clamp(if i == 4 { 0. } else { -100. }, 100.);
                    }
                    Edit::Save => {
                        self.busy = true;
                        self.status = "Saving…".into();
                        let path = self.source.clone();
                        let frame = self.image.clone();
                        let job = cx.background_spawn(async move { save_copy(&path, &frame) });
                        cx.spawn(async move |this, cx| {
                            let result = job.await;
                            let _ = this.update(cx, |view, cx| {
                                if let Media::Picture(photo) = &mut view.media {
                                    photo.busy = false;
                                    photo.status = match result {
                                        Ok(p) => format!("Saved {}", p.display()),
                                        Err(e) => format!("Could not save. {e}"),
                                    };
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                        return;
                    }
                }
                if self.pos == old {
                    if next == self.history[old] {
                        return;
                    }
                    self.history.truncate(old + 1);
                    self.history.push(next);
                    self.pos += 1;
                }
                let recipe = self.history[self.pos];
                let original = self.original.clone();
                self.busy = true;
                self.status = "Updating…".into();
                let job = cx.background_spawn(async move {
                    if recipe == Recipe::default() {
                        return original;
                    }
                    let mut pixels = recipe.apply(rgba(&original));
                    for p in pixels.pixels_mut() {
                        p.0.swap(0, 2);
                    }
                    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
                });
                cx.spawn(async move |this, cx| {
                    let updated = job.await;
                    let _ = this.update(cx, |view, cx| {
                        if let Media::Picture(photo) = &mut view.media {
                            photo.retired = Some(std::mem::replace(&mut photo.image, updated));
                            photo.status.clear();
                            photo.busy = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }

            pub fn panel(&self, cx: &Context<Viewer>) -> impl IntoElement + use<> {
                let button = |id: usize, name: &'static str, op: Edit, enabled: bool| {
                    let active = enabled && !self.busy;
                    div()
                        .id(("adjust", id))
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(rgb(if id == 20 { 0x11658b } else { 0x293b51 }))
                        .child(name)
                        .when(!active, |d| d.opacity(0.45))
                        .when(active, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(rgb(0x365579)))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if let Media::Picture(p) = &mut v.media {
                                        p.edit(op, cx)
                                    }
                                }))
                        })
                };
                let row = || div().flex().items_center().gap_2();
                let mut panel = div()
                    .id("photo-adjust")
                    .w(px(274.))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
                    .bg(rgb(0x142032))
                    .p_4()
                    .text_sm()
                    .child(div().text_lg().mb_3().child("Adjust picture"))
                    .child(
                        row()
                            .mb_2()
                            .child(button(10, "Turn left", Edit::Transform(Turn::Left), true))
                            .child(button(11, "Turn right", Edit::Transform(Turn::Right), true)),
                    )
                    .child(
                        row()
                            .mb_4()
                            .child(button(12, "Mirror", Edit::Transform(Turn::Mirror), true))
                            .child(button(
                                13,
                                "Flip vertical",
                                Edit::Transform(Turn::Flip),
                                true,
                            )),
                    );
                let a = self.history[self.pos].levels;
                for (i, (label, value)) in [
                    ("Light", a.light),
                    ("Contrast", a.contrast),
                    ("Colour", a.colour),
                    ("Warmth", a.warmth),
                    ("Sharpness", a.sharpness),
                ]
                .into_iter()
                .enumerate()
                {
                    panel = panel.child(
                        row()
                            .mb_2()
                            .child(div().flex_1().child(label))
                            .child(button(
                                i * 2,
                                "−",
                                Edit::Level(i, -10.),
                                value > if i == 4 { 0. } else { -100. },
                            ))
                            .child(div().w(px(38.)).text_center().child(format!("{value:.0}")))
                            .child(button(i * 2 + 1, "+", Edit::Level(i, 10.), value < 100.)),
                    );
                }
                panel
                    .child(
                        row()
                            .mt_4()
                            .child(button(14, "Undo", Edit::Undo, self.pos > 0))
                            .child(button(
                                15,
                                "Redo",
                                Edit::Redo,
                                self.pos + 1 < self.history.len(),
                            ))
                            .child(button(
                                16,
                                "Reset",
                                Edit::Reset,
                                self.history[self.pos] != Recipe::default(),
                            )),
                    )
                    .child(
                        div()
                            .mt_4()
                            .child(button(20, "Save PNG copy", Edit::Save, true)),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_color(rgb(0xb2c7dc))
                            .child(if self.status.is_empty() {
                                "Saved beside the original. Closing the window discards unsaved edits."
                                    .into()
                            } else {
                                self.status.clone()
                            }),
                    )
            }
        }
    }

    enum Media {
        Video(Video),
        Picture(adjust::Photo),
        Error(String),
    }
    struct Viewer {
        media: Media,
        fit: bool,
    }
    impl Render for Viewer {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let mut panel = None;
            let mut stage = div()
                .min_w_0()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden();
            let actions: &[&'static str] = match &mut self.media {
                Media::Video(video) => {
                    video.tick(window);
                    if let Some(frame) = &video.frame {
                        stage = stage.child(
                            img(frame.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        );
                    } else {
                        stage = stage.child(div().p_6().child(video.status.clone()));
                    }
                    let seconds = video.time() as u64;
                    let state = if video.paused {
                        "Paused"
                    } else if video.muted {
                        "Muted"
                    } else {
                        &video.status
                    };
                    window.set_window_title(&format!(
                        "{}  {:02}:{:02}  {}",
                        video.path.file_name().unwrap_or_default().to_string_lossy(),
                        seconds / 60,
                        seconds % 60,
                        state
                    ));
                    if is_gif(&video.path) {
                        &["Play / pause"]
                    } else {
                        &["-10s", "Play / pause", "+10s", "Mute"]
                    }
                }
                Media::Picture(state) => {
                    state.release_old(window);
                    if state.editing {
                        panel = Some(state.panel(cx));
                    }
                    let image = &state.image;
                    let photo = img(image.clone()).id("photo");
                    stage = if self.fit {
                        stage.child(photo.size_full().object_fit(ObjectFit::Contain))
                    } else {
                        let size = image.size(0);
                        let scale = window.scale_factor();
                        let actual = photo
                            .w(px(size.width.0 as f32 / scale))
                            .h(px(size.height.0 as f32 / scale))
                            .flex_none();
                        stage.child(div().id("pan").size_full().overflow_scroll().child(actual))
                    };
                    if image.frame_count() != 1 {
                        &["Fit", "Actual size"]
                    } else if state.editing {
                        &["Fit", "Actual size", "Done"]
                    } else {
                        &["Fit", "Actual size", "Edit"]
                    }
                }
                Media::Error(reason) => {
                    stage = stage.child(div().p_6().child(reason.clone()));
                    &[]
                }
            };
            let mut bar = div()
                .h(px(BAR))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(rgb(0x192433));
            for &action in actions.iter().chain(["Full screen", "Open…"].iter()) {
                bar = bar.child(
                    div()
                        .id(action)
                        .cursor_pointer()
                        .rounded_md()
                        .px_3()
                        .py_2()
                        .bg(rgb(0x293b51))
                        .hover(|s| s.bg(rgb(0x365579)))
                        .child(action)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            match action {
                                "Full screen" => window.toggle_fullscreen(),
                                "Open…" => pick(),
                                "Edit" | "Done" => {
                                    if let Media::Picture(p) = &mut view.media {
                                        p.editing = !p.editing;
                                    }
                                }
                                "Fit" => view.fit = true,
                                "Actual size" => view.fit = false,
                                _ => {
                                    if let Media::Video(video) = &mut view.media {
                                        video.control(action, window);
                                    }
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(0x0c1119))
                .text_color(rgb(0xf1f5fa))
                .child(div().flex().flex_1().min_h_0().child(stage).children(panel))
                .child(bar)
        }
    }

    pub fn run(path: PathBuf) {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let video = VIDEOS.contains(&ext.as_str()) || is_gif(&path);
        let photo = if !video && path.is_file() {
            Some(picture(&path, &ext))
        } else {
            None
        };
        Application::new().run(move |cx: &mut App| {
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(600.), px(390.))),
                ..Default::default()
            };
            if cx
                .open_window(options, move |window, cx| {
                    window.set_window_title(&format!(
                        "{} — Sharecrab Viewer",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    let media = match photo {
                        Some(result) => result
                            .map(|frame| Media::Picture(adjust::Photo::new(frame, path.clone())))
                            .unwrap_or_else(Media::Error),
                        None if path.is_file() => Media::Video(Video::open(path, 0.)),
                        None => Media::Error("File not found".into()),
                    };
                    let viewer = cx.new(|_| Viewer { media, fit: true });
                    let weak = viewer.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        weak.upgrade()
                            .is_none_or(|v| !matches!(&v.read(cx).media, Media::Picture(p) if p.busy))
                    });
                    viewer
                })
                .is_err()
            {
                cx.quit();
            }
            cx.activate(true);
        });
    }
}
