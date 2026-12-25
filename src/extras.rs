//! Small helpers: capture sound, QR codes, link shortening, uploading text and folders, and the
//! microphone list for recordings.

use image::RgbaImage;
use std::path::{Path, PathBuf};

/// A short camera-shutter click made in code (no sound file shipped), played without waiting.
pub fn play_capture_sound() {
    static CLICK: std::sync::OnceLock<Vec<i16>> = std::sync::OnceLock::new();
    crate::sys::pc::play(CLICK.get_or_init(shutter), RATE);
}

const RATE: u32 = 44_100;

fn shutter() -> Vec<i16> {
    let n = (RATE as f32 * 0.12) as usize;
    let mut seed = 0x1234_5678u32;
    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let noise = (seed as f32 / u32::MAX as f32) * 2.0 - 1.0;
        // Two clicks: the shutter opening and closing.
        let env = (-t * 90.0).exp() + 0.7 * if t > 0.05 { (-(t - 0.05) * 110.0).exp() } else { 0.0 };
        let tone = (t * 2.0 * std::f32::consts::PI * 1800.0).sin() * 0.3;
        samples.push(((noise * 0.7 + tone) * env * 0.5 * i16::MAX as f32) as i16);
    }
    samples
}

/// One channel of sound as a .wav file.
#[cfg(any(windows, test))]
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// A QR code picture for some text (black on white, with a quiet border).
pub fn qr_image(text: &str, module_px: u32) -> Result<RgbaImage, String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
    let width = code.width() as u32;
    let colors = code.to_colors();
    let quiet = 4u32;
    let side = (width + quiet * 2) * module_px;
    let mut img = RgbaImage::from_pixel(side, side, image::Rgba([255, 255, 255, 255]));
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (mx, my) = (i as u32 % width, i as u32 / width);
            for y in 0..module_px {
                for x in 0..module_px {
                    img.put_pixel((mx + quiet) * module_px + x, (my + quiet) * module_px + y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
    }
    Ok(img)
}

/// Every QR code found in a picture.
pub fn qr_read(img: &RgbaImage) -> Vec<String> {
    let gray = image::DynamicImage::ImageRgba8(img.clone()).to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|g| g.decode().ok().map(|(_, text)| text))
        .collect()
}

/// Shorten a link with is.gd (no account needed).
pub fn shorten(url: &str) -> Result<String, String> {
    let enc: String = url
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let mut resp = crate::cloud::agent().get(&format!("https://is.gd/create.php?format=simple&url={enc}"))
        .header("User-Agent", "Sharecrab")
        .call()
        .map_err(|e| e.to_string())?;
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let text = text.trim().to_string();
    if text.starts_with("http") {
        Ok(text)
    } else {
        Err(format!("the shortener said: {text}"))
    }
}

fn temp_dir() -> PathBuf {
    let d = crate::sys::files::working_folder().join("Sharecrab");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Text to upload, as a .txt file.
pub fn text_file(text: &str) -> Result<PathBuf, String> {
    let p = temp_dir().join(format!("text_{}.txt", crate::naming::expand("%ra{10}", &Default::default(), 0)));
    std::fs::write(&p, text).map_err(|e| e.to_string())?;
    Ok(p)
}

/// The source of a folder's package in the history.
pub const PACKED: &str = "Folder upload";

/// A folder to upload, packed as one .zip.
pub fn zip_folder(dir: &Path) -> Result<PathBuf, String> {
    use std::io::Write;
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
    // (Another folder with this name can be on its way.)
    let (out, file) = loop {
        let out = crate::tasks::free_path(&temp_dir(), &crate::naming::sanitize(&name), "zip");
        match std::fs::File::create_new(&out) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            made => break (out, made.map_err(|e| e.to_string())?),
        }
    };
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    fn walk(base: &Path, d: &Path, zip: &mut zip::ZipWriter<std::fs::File>, opts: zip::write::SimpleFileOptions, count: &mut usize) -> Result<(), String> {
        for e in std::fs::read_dir(d).map_err(|e| e.to_string())?.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                walk(base, &p, zip, opts, count)?;
            } else if p.is_file() {
                zip.start_file(rel, opts).map_err(|e| e.to_string())?;
                let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
                zip.write_all(&bytes).map_err(|e| e.to_string())?;
                *count += 1;
            }
        }
        Ok(())
    }
    let mut count = 0;
    let packed = walk(dir, dir, &mut zip, opts, &mut count).and_then(|()| zip.finish().map_err(|e| e.to_string()));
    let packed = packed.and_then(|_| if count == 0 { Err("the folder is empty".to_string()) } else { Ok(()) });
    if let Err(e) = packed {
        // (It's in no list, so nothing would clear it.)
        let _ = std::fs::remove_file(&out);
        return Err(e);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn qr_round_trip() {
        let img = super::qr_image("https://example.com/a?b=c", 6).unwrap();
        assert_eq!(super::qr_read(&img), vec!["https://example.com/a?b=c".to_string()]);
    }

    #[test]
    fn folders_with_the_same_name_have_their_own_packages() {
        let all = std::env::temp_dir().join(format!("sharecrab-same-{}", crate::naming::random_u64()));
        let name = format!("photos-{}", crate::naming::random_u64());
        let packed = ["a", "b"].map(|of| {
            let dir = all.join(of).join(&name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(of), of).unwrap();
            super::zip_folder(&dir).unwrap()
        });
        for (zip, of) in packed.iter().zip(["a", "b"]) {
            let mut zip = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
            assert!(zip.len() == 1 && zip.by_name(of).is_ok());
        }
        packed.iter().for_each(|p| std::fs::remove_file(p).unwrap());
        std::fs::remove_dir_all(&all).unwrap();
    }

    /// Nobody would know of the package of a folder that couldn't be packed.
    #[test]
    fn an_empty_folder_leaves_no_package() {
        let name = format!("sharecrab-empty-{}", crate::naming::random_u64());
        let dir = std::env::temp_dir().join(&name);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::zip_folder(&dir).is_err());
        assert!(!super::temp_dir().join(format!("{name}.zip")).exists());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn sound_is_a_wav() {
        let w = super::wav(&super::shutter(), super::RATE);
        assert_eq!(&w[..4], b"RIFF");
        assert!(w.len() > 5000);
    }
}
