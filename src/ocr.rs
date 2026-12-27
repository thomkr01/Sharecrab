//! Reading text from a picture (OCR): with the text reader built into Windows 10/11, elsewhere with
//! the one that the search in pictures uses (textread.rs).
//! By default: language "en", picture enlarged 2x first, multi-line text.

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

#[cfg(windows)]
pub fn read_text(img: &RgbaImage, language: &str, scale: f32, single_line: bool) -> Result<String, String> {
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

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
    let big = prepare(&grounded(img), scale, max_side);
    let (w, h) = (big.width() as i32, big.height() as i32);
    let mut bgra = big.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    let writer = DataWriter::new().map_err(err)?;
    writer.WriteBytes(&bgra).map_err(err)?;
    let buffer = writer.DetachBuffer().map_err(err)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w, h).map_err(err)?;
    let result = engine.RecognizeAsync(&bitmap).map_err(err)?.join().map_err(err)?;
    // (Of a picture that isn't straight the places don't fit the text, so there no table is looked for.)
    let turned = result.TextAngle().and_then(|angle| angle.Value()).is_ok_and(|angle| angle.abs() >= 1.0);
    let mut lines = Vec::new();
    for line in result.Lines().map_err(err)? {
        let (mut words, mut top, mut bottom) = (Vec::new(), f32::MAX, f32::MIN);
        if !turned {
            for word in line.Words().map_err(err)? {
                let place = word.BoundingRect().map_err(err)?;
                top = top.min(place.Y);
                bottom = bottom.max(place.Y + place.Height);
                words.push(crate::tables::Word { text: word.Text().map_err(err)?.to_string(), left: place.X, right: place.X + place.Width });
            }
        }
        lines.push(crate::tables::Line::from_ink(line.Text().map_err(err)?.to_string(), words, top, bottom));
    }
    Ok(joined(crate::tables::rows(lines).iter().map(String::as_str), single_line))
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
}
