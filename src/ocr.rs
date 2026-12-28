//! Reading text from a picture (OCR): with the text reader built into Windows 10/11, elsewhere with
//! the one that the search in pictures uses (textread.rs).
//! By default: the languages of the system, picture enlarged 2x first, multi-line text.

use image::RgbaImage;

/// Search and translate links offered with the text as the person chooses.
/// Adapted from ShareX (OCROptions.DefaultServiceLinks), changed for Rust.
pub const SERVICE_LINKS: [(&str, &str); 6] = [
    ("Google Translate", "https://translate.google.com/?sl=auto&tl=en&text={0}&op=translate"),
    ("Google Search", "https://www.google.com/search?q={0}"),
    ("Google Images", "https://www.google.com/search?q={0}&tbm=isch"),
    ("Bing", "https://www.bing.com/search?q={0}"),
    ("DuckDuckGo", "https://duckduckgo.com/?q={0}"),
    ("DeepL", "https://www.deepl.com/translator#auto/en/{0}"),
];

pub fn service_url(template: &str, text: &str) -> String {
    let mut enc = String::new();
    for b in text.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => enc.push(b as char),
            _ => enc += &format!("%{b:02X}"),
        }
    }
    template.replace("{0}", &enc)
}

/// A picture with a see-through ground as it is read: on white, or on black when its letters are light.
/// (What is stored under clear pixels is mostly black, as the letters are.)
pub(crate) fn grounded(img: &RgbaImage) -> std::borrow::Cow<'_, RgbaImage> {
    if crate::pngfile::opaque(img) {
        return std::borrow::Cow::Borrowed(img);
    }
    let (light, solid) = img.pixels().fold((0u64, 0u64), |(light, solid), p| {
        let of = u64::from(p[3]);
        (light + (2 * u64::from(p[0]) + 7 * u64::from(p[1]) + u64::from(p[2])) * of / 10, solid + of)
    });
    let back = if light > solid * 160 { 0 } else { 255 };
    std::borrow::Cow::Owned(crate::imgtools::flatten(img, image::Rgba([back, back, back, 255])))
}

/// Enlarge the picture before reading (small text reads much better), within the reader's size limit.
pub(crate) fn prepare(img: &RgbaImage, scale: f32, max_side: u32) -> RgbaImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let mut s = scale.clamp(1.0, 4.0);
    let longest = w.max(h) * s;
    if longest > max_side as f32 {
        s = (max_side as f32 / w.max(h)).max(0.1);
    }
    if (s - 1.0).abs() < 0.01 {
        return img.clone();
    }
    let nw = ((w * s).round() as u32).max(1);
    let nh = ((h * s).round() as u32).max(1);
    crate::shrink::resize(img, nw, nh, image::imageops::FilterType::CatmullRom)
}

/// How high a part can be. (Where the width sets the scale (`prepare`), a cut gains nothing before it's as high.)
#[cfg(any(windows, test))]
fn most_rows(width: u32, scale: f32, max_side: u32) -> u32 {
    ((max_side as f32 / scale.clamp(1.0, 4.0)) as u32).max(width)
}

/// The rows of a picture in parts of at most `most`, for a reader that takes no higher one. It's cut where a row has
/// one colour only, between two lines of text. Beside a scroll bar or a border it's the row with the fewest changes.
#[cfg(any(windows, test))]
fn parts(img: &RgbaImage, most: u32) -> Vec<std::ops::Range<u32>> {
    let row = img.width() as usize * 4;
    let changes = |y: &u32| img.as_raw()[*y as usize * row..][..row].as_chunks::<4>().0.windows(2).filter(|p| p[0] != p[1]).count();
    let (mut parts, mut from) = (Vec::new(), 0);
    while img.height() - from > most {
        let end = (from + most / 2..from + most).rev().min_by_key(changes).map_or(from + most, |y| y + 1);
        parts.push(from..end);
        from = end;
    }
    parts.push(from..img.height());
    parts
}

#[cfg(windows)]
pub fn read_text(img: &RgbaImage, language: &str, scale: f32, single_line: bool) -> Result<String, String> {
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Media::Ocr::OcrEngine;

    let err = |e: windows::core::Error| e.message().to_string();
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
    }
    let engine = {
        let lang = language.trim();
        let by_lang = if lang.is_empty() {
            None
        } else {
            Language::CreateLanguage(&HSTRING::from(lang))
                .ok()
                .filter(|l| OcrEngine::IsLanguageSupported(l).unwrap_or(false))
                .and_then(|l| OcrEngine::TryCreateFromLanguage(&l).ok())
        };
        match by_lang {
            Some(e) => e,
            None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
                "Windows has no text-reading language installed. Add one in Settings › Time & language › Language.".to_string()
            })?,
        }
    };
    let max_side = OcrEngine::MaxImageDimension().unwrap_or(10000);
    let img = grounded(img);
    // (A long one made small enough as a whole would have letters that nobody can read.)
    let mut read = Vec::new();
    for part in parts(&img, most_rows(img.width(), scale, max_side)) {
        if part.len() == img.height() as usize {
            read.extend(rows_of(&engine, prepare(&img, scale, max_side)).map_err(err)?);
        } else {
            let part = image::imageops::crop_imm(&*img, 0, part.start, img.width(), part.end - part.start).to_image();
            read.extend(rows_of(&engine, prepare(&part, scale, max_side)).map_err(err)?);
        }
    }
    Ok(joined(read.iter().map(String::as_str), single_line))
}

/// The lines of text in a picture that is ready to be read.
#[cfg(windows)]
fn rows_of(engine: &windows::Media::Ocr::OcrEngine, big: RgbaImage) -> windows::core::Result<Vec<String>> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Storage::Streams::DataWriter;
    let (w, h) = (big.width() as i32, big.height() as i32);
    let mut bgra = big.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let buffer = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h)?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    // (Of a picture that isn't straight the places don't fit the text, so there no table is looked for.)
    let turned = result.TextAngle().and_then(|angle| angle.Value()).is_ok_and(|angle| angle.abs() >= 1.0);
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let (mut words, mut top, mut bottom) = (Vec::new(), f32::MAX, f32::MIN);
        if !turned {
            for word in line.Words()? {
                let place = word.BoundingRect()?;
                top = top.min(place.Y);
                bottom = bottom.max(place.Y + place.Height);
                words.push(crate::tables::Word { text: word.Text()?.to_string(), left: place.X, right: place.X + place.Width });
            }
        }
        lines.push(crate::tables::Line::from_ink(line.Text()?.to_string(), words, top, bottom));
    }
    Ok(crate::tables::rows(lines))
}

#[cfg(not(windows))]
pub fn read_text(img: &RgbaImage, _language: &str, scale: f32, single_line: bool) -> Result<String, String> {
    let text = crate::textread::once(img, scale)?;
    Ok(joined(text.lines(), single_line))
}

/// The lines as the person wants them. In a single line the cells of a table have a space between them too.
fn joined<'a>(lines: impl Iterator<Item = &'a str>, single_line: bool) -> String {
    if single_line {
        lines.flat_map(|line| line.split('\t')).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
    } else {
        lines.collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    /// Where the width sets the scale, a cut gains nothing before a part is as high as it is wide.
    #[test]
    fn a_very_large_picture_is_cut_only_when_it_helps() {
        assert_eq!((super::most_rows(500, 2.0, 10_000), super::most_rows(8_000, 2.0, 10_000)), (5_000, 8_000));
    }

    #[test]
    fn links_are_encoded() {
        assert_eq!(super::service_url("https://x/?q={0}", "a b&c"), "https://x/?q=a%20b%26c");
    }

    /// A single line has spaces in place of the tabs of a table.
    #[test]
    fn a_single_line_has_no_tabs() {
        let rows = ["Rope\t\t12", "\tNails\t388"];
        assert_eq!(super::joined(rows.into_iter(), false), "Rope\t\t12\n\tNails\t388");
        assert_eq!(super::joined(rows.into_iter(), true), "Rope 12 Nails 388");
    }

    /// Draw text with Windows' own fonts into a picture, then read it back.
    #[cfg(windows)]
    #[test]
    fn reads_drawn_text() {
        use windows_sys::Win32::Graphics::Gdi::*;
        let (w, h) = (520i32, 70i32);
        let img = unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(mem, dib as _);
            let white = GetStockObject(WHITE_BRUSH);
            FillRect(mem, &windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h }, white as _);
            let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
            let font = CreateFontW(-28, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, face.as_ptr());
            SelectObject(mem, font as _);
            SetBkMode(mem, TRANSPARENT as _);
            let text: Vec<u16> = "Hello from Sharecrab 2026".encode_utf16().collect();
            TextOutW(mem, 12, 16, text.as_ptr(), text.len() as i32);
            GdiFlush();
            let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            let mut rgba = vec![0u8; src.len()];
            for (d, s) in rgba.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
            SelectObject(mem, old);
            DeleteObject(dib as _);
            DeleteObject(font as _);
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            image::RgbaImage::from_raw(w as u32, h as u32, rgba).unwrap()
        };
        let text = super::read_text(&img, "en", 2.0, false).expect("Windows text reader");
        assert!(text.contains("Hello") && text.contains("Sharecrab"), "read: {text:?}");
    }

    #[test]
    fn enlarges_within_limit() {
        let img = image::RgbaImage::new(100, 50);
        let p = super::prepare(&img, 2.0, 10000);
        assert_eq!((p.width(), p.height()), (200, 100));
        let p = super::prepare(&image::RgbaImage::new(8000, 10), 2.0, 10000);
        assert!(p.width() <= 10000);
    }

    #[test]
    fn a_long_picture_is_cut_between_its_lines() {
        // Lines of 6 rows, with 4 rows between them.
        let img = image::RgbaImage::from_fn(9, 95, |x, y| image::Rgba([if y % 10 < 6 { (x * 9) as u8 } else { 200 }, 0, 0, 255]));
        assert_eq!(super::parts(&img, 38), [0..38, 38..70, 70..95]);
        assert_eq!(super::parts(&img, 95), [0..95]);
        // With a line at its side there is no such row.
        let beside = image::RgbaImage::from_fn(9, 95, |x, y| if x == 8 { image::Rgba([1, 2, 3, 255]) } else { *img.get_pixel(x, y) });
        assert_eq!(super::parts(&beside, 38), [0..38, 38..70, 70..95]);
        // Where all rows are alike it's cut all the same.
        let img = image::RgbaImage::from_fn(9, 95, |x, _| image::Rgba([x as u8, 0, 0, 255]));
        assert_eq!(super::parts(&img, 40), [0..40, 40..80, 80..95]);
    }

    /// Windows' reader takes no picture above a size: made smaller, the letters of a long one can't be read.
    #[cfg(windows)]
    #[test]
    fn a_long_picture_is_read_at_its_own_size() {
        let mut pm = tiny_skia::Pixmap::new(500, 24_000).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        for n in 0..24 {
            crate::letters::draw_text(&mut pm, crate::icons::geo::pos2(20.0, n as f32 * 1000.0 + 40.0), "Invoice from Sharecrab", crate::icons::geo::Color32::BLACK, 15.0, false);
        }
        let img = image::RgbaImage::from_raw(500, 24_000, pm.take()).unwrap();
        assert_eq!(super::read_text(&img, "en", 2.0, false).unwrap().matches("Sharecrab").count(), 24);
    }
}
