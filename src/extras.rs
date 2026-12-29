//! Small helpers: capture sound, QR codes, link shortening, uploading text and folders, and the
//! microphone list for recordings.

use image::RgbaImage;
use std::path::{Path, PathBuf};

/// A short camera-shutter click made in code (no sound file shipped), played without waiting.
pub fn play_capture_sound() {
    static CLICK: std::sync::OnceLock<Vec<i16>> = std::sync::OnceLock::new();
    crate::os::pc::play(CLICK.get_or_init(shutter), RATE);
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

/// A QR code picture for some text (black on white, with a quiet border).
pub fn qr_image(text: impl AsRef<[u8]>, module_px: u32) -> Result<RgbaImage, String> {
    qrcode::QrCode::new(text).map(|code| drawn(&code, module_px)).map_err(|e| e.to_string())
}

fn drawn(code: &qrcode::QrCode, module_px: u32) -> RgbaImage {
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
    img
}

/// Every QR code found in a picture. Another program looks for them (`--read-qr`): a library can stop on a
/// picture that only looks like a code, and that doesn't stop Sharecrab.
pub fn qr_read(img: &RgbaImage) -> Vec<String> {
    crate::os::files::own_program().map(|exe| read_by(std::process::Command::new(exe).arg("--read-qr"), img)).unwrap_or_default()
}

/// A capture waits for it.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(10);

/// The picture goes in as its size and its grey values, the texts come out as one JSON line.
fn read_by(other: &mut std::process::Command, img: &RgbaImage) -> Vec<String> {
    use std::io::{BufRead, Write};
    use std::process::Stdio;
    // (Most codes are dark on light: what is clear is white.)
    let gray = if crate::pngfile::opaque(img) { greys(img) } else { greys(&crate::imgtools::flatten(img, image::Rgba([255; 4]))) };
    let Ok(mut other) = other.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return Vec::new() };
    let (to, from) = (other.stdin.take(), other.stdout.take());
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Some(mut to) = to {
            let _ = to.write_all(&[gray.width(), gray.height()].map(u32::to_le_bytes).concat()).and_then(|_| to.write_all(&gray));
        }
        let lines = from.into_iter().flat_map(|f| std::io::BufReader::new(f).lines().map_while(Result::ok));
        let _ = tell.send(lines.filter_map(|l| serde_json::from_str(&l).ok()).next().unwrap_or_default());
    });
    let found = told.recv_timeout(LONGEST).unwrap_or_default();
    let _ = other.kill();
    let _ = other.wait();
    found
}

/// The grey values of a picture, as the image library weighs the colours, made on all cores and without a copy of the picture.
fn greys(img: &RgbaImage) -> image::GrayImage {
    let mut gray = image::GrayImage::new(img.width(), img.height());
    let wide = img.width() as usize;
    crate::cores::rows(&mut gray, wide, |first, part| {
        for (to, p) in part.iter_mut().zip(img.as_raw()[first * wide * 4..].chunks_exact(4)) {
            *to = ((2126 * p[0] as u32 + 7152 * p[1] as u32 + 722 * p[2] as u32 + 5000) / 10000) as u8;
        }
    });
    gray
}

/// `--read-qr`: the other side of `read_by`.
pub fn serve_qr() {
    use std::io::Read;
    // (Nobody is told: the message could hold some of the picture's text.)
    std::panic::set_hook(Box::new(|_| ()));
    // (Also when Sharecrab ended meanwhile.)
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST);
        std::process::exit(1);
    });
    let (mut from, mut size, mut gray) = (std::io::stdin().lock(), [0u8; 8], Vec::new());
    if from.read_exact(&mut size).is_err() || from.read_to_end(&mut gray).is_err() {
        return;
    }
    let side = |i: usize| u32::from_le_bytes([size[i], size[i + 1], size[i + 2], size[i + 3]]);
    if let Some(gray) = image::GrayImage::from_raw(side(0), side(4), gray) {
        println!("{}", serde_json::json!(codes_in(gray)));
    }
}

/// A code's text and where it is: left, top, right and bottom of the points that its library gives.
type Found = (String, [f32; 4]);

/// Two libraries, as each finds codes that the other misses, for dark codes on light and light ones on dark. They work
/// side by side. (One that breaks off found none.)
fn codes_in(dark: image::GrayImage) -> Vec<String> {
    let mut light = dark.clone();
    image::imageops::invert(&mut light);
    let ways: [fn(&image::GrayImage) -> Vec<Found>; 2] = [firm_codes, soft_codes];
    let found = std::thread::scope(|all| {
        let work = [&dark, &light].map(|gray| ways.map(|codes| all.spawn(move || codes(gray))));
        work.map(|two| two.map(|codes| codes.join().unwrap_or_default()))
    });
    let mut codes = Vec::new();
    for [mut firm, mut soft] in found {
        // (The middle of the same code.)
        let inside = |[l, t, r, b]: [f32; 4], [left, top, right, bottom]: [f32; 4]| (left..right).contains(&((l + r) / 2.)) && (top..bottom).contains(&((t + b) / 2.));
        soft.retain(|soft| !firm.iter().any(|firm| inside(soft.1, firm.1)));
        firm.append(&mut soft);
        codes.extend(firm.into_iter().map(|code| code.0));
    }
    codes
}

fn around(points: impl Iterator<Item = (f32, f32)>) -> [f32; 4] {
    points.fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[l, t, r, b], (x, y)| [l.min(x), t.min(y), r.max(x), b.max(y)])
}

/// Dark codes on light: also pale ones, and those seen from the side.
fn firm_codes(gray: &image::GrayImage) -> Vec<Found> {
    let mut finder = quircs::Quirc::default();
    let codes = finder.identify(gray.width() as usize, gray.height() as usize, gray).filter_map(Result::ok);
    // (Japanese letters can be in it as two bytes each. So are bytes of UTF-8 that look like some.)
    let text = |code: quircs::Data| match code.data_type {
        Some(quircs::DataType::Kanji) if std::str::from_utf8(&code.payload).is_err() => rxing::common::CharacterSet::Shift_JIS.decode(&code.payload).ok(),
        _ => Some(letters(code.payload)),
    };
    codes.filter_map(|code| Some((text(code.decode().ok()?)?, around(code.corners.iter().map(|p| (p.x as f32, p.y as f32)))))).collect()
}

/// The same, also soft ones, those with dots of uneven size, and many at once in different light.
fn soft_codes(gray: &image::GrayImage) -> Vec<Found> {
    let mut how = rxing::DecodeHints {
        TryHarder: Some(true),
        PossibleFormats: Some([rxing::BarcodeFormat::QR_CODE].into_iter().collect()),
        // (Each byte becomes one letter, and `letters` has the last word. Else it guesses, and takes "ÆØÅ" for Japanese.)
        CharacterSet: Some("iso-8859-1".into()),
        ..Default::default()
    };
    let codes = rxing::helpers::detect_multiple_in_luma_with_hints(gray.to_vec(), gray.width(), gray.height(), &mut how).unwrap_or_default();
    codes.iter().map(|code| (meant(code.getText()).unwrap_or(code.getText().into()), around(code.getPoints().iter().map(|p| (p.x, p.y))))).collect()
}

/// A code keeps two bytes that could be a Japanese letter as one, also when they are a part of others: back to bytes.
/// None: the code names its letters itself, or they are Japanese, and the text is right already.
fn meant(text: &str) -> Option<String> {
    let japanese = |c: char| rxing::common::CharacterSet::Shift_JIS.encode(c.encode_utf8(&mut [0; 4])).ok();
    let bytes: Option<Vec<_>> = text.chars().map(|c| u8::try_from(c).map(|b| vec![b]).ok().or_else(|| japanese(c))).collect();
    let bytes = bytes?.concat();
    if text.chars().all(|c| c <= '\u{FF}') { Some(letters(bytes)) } else { String::from_utf8(bytes).ok() }
}

/// Bytes that aren't UTF-8 are Latin-1, which codes had first and many programs still write.
fn letters(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect())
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
    let mut resp = crate::cloud::get(crate::cloud::agent(), &format!("https://is.gd/create.php?format=simple&url={enc}"), &[])
        .map_err(crate::cloud::why)?;
    let text = resp.body_mut().read_to_string().map_err(crate::cloud::why)?;
    let text = text.trim().to_string();
    if text.starts_with("http") {
        Ok(text)
    } else {
        Err(format!("the shortener said: {text}"))
    }
}

fn temp_dir() -> PathBuf {
    let d = crate::os::files::working_folder().join("Sharecrab");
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

/// Whether this link in `base` leads to a folder that it lies in itself: its files would be packed again and again,
/// and with `/` those of the whole computer.
fn leads_back(base: &Path, link: &Path) -> std::io::Result<bool> {
    // (Windows can't say it of a folder on some drives that are made in memory. A circle goes through its link twice.)
    let real = |p: &Path| p.canonicalize().or_else(|_| std::fs::read_link(p).map(|to| p.parent().unwrap_or(p).join(to))).or_else(|_| std::path::absolute(p));
    let to = real(link)?;
    Ok(link.ancestors().skip(1).take_while(|above| above.starts_with(base)).any(|above| real(above).is_ok_and(|above| above.starts_with(&to))))
}

/// The files in a folder and in those below it, with their names in the package. Each is looked for only when it is
/// asked for: one that is gone by then is left out. One that can't be looked at is an error: the package would seem whole.
fn files_of(base: &Path) -> impl Iterator<Item = Result<(PathBuf, Vec<u8>), String>> + '_ {
    let mut below = Vec::new();
    let mut next = Some(base.to_path_buf());
    // (Gone, and not with the whole drive; or a link that leads to itself.)
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound && base.is_dir() || e.raw_os_error() == Some(if cfg!(windows) { 1921 } else { 40 });
    let why = |p: &Path, e: std::io::Error| Some(Err(format!("{}: {e}", p.display())));
    std::iter::from_fn(move || loop {
        if let Some(folder) = next.take() {
            match std::fs::read_dir(&folder) {
                Ok(list) => below.push((folder, list)),
                Err(e) if folder != base && (gone(&e) || crate::os::files::closed_link(&folder)) => {}
                Err(e) => return why(&folder, e),
            }
        }
        let (folder, list) = below.last_mut()?;
        let e = match list.next() {
            Some(Ok(e)) => e,
            Some(Err(e)) => return why(folder, e),
            None => {
                below.pop();
                continue;
            }
        };
        let p = e.path();
        let is = match std::fs::metadata(&p) {
            Ok(is) => is,
            Err(e) if gone(&e) => continue,
            Err(e) => return why(&p, e),
        };
        if is.is_dir() {
            match e.file_type().is_ok_and(|t| t.is_symlink()).then(|| leads_back(base, &p)) {
                Some(Ok(true)) => {}
                Some(Err(_)) if crate::os::files::closed_link(&p) => {}
                Some(Err(e)) => return Some(Err(format!("Where {} leads to isn't known: {e}", p.display()))),
                _ => next = Some(p),
            }
        } else if is.is_file() {
            // (On Linux a name can have a backslash in it, and be no text at all.)
            let name = p.strip_prefix(base).unwrap_or(&p).iter().map(|part| part.as_encoded_bytes()).collect::<Vec<_>>().join(&b'/');
            return Some(Ok((p, name)));
        }
    })
}

/// Packs one file. It is read piece by piece: a recording can be larger than the memory.
fn pack<W: std::io::Write + std::io::Seek>(zip: &mut zip::ZipWriter<W>, (file, name): &(PathBuf, Vec<u8>)) -> Result<(), String> {
    use std::io::Read;
    let from = std::fs::File::open(file).map_err(|e| e.to_string())?;
    // (One that grows meanwhile is packed as long as it was. From 4 GB on, it needs more room for its size, and
    // what can't be made smaller gets a little larger.)
    let long = from.metadata().map_err(|e| e.to_string())?.len();
    let how = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(long > 3 << 30);
    zip.start_file_with_options(how.name(name)).map_err(|e| e.to_string())?;
    std::io::copy(&mut std::io::BufReader::with_capacity(1 << 20, from.take(long)), zip).map(drop).map_err(|e| e.to_string())
}

/// Several files are packed at the same time, each as a package of its own that goes into the large one as it is.
/// `made`: the package, which can lie in the folder itself.
fn zip_into(dir: &Path, made: &Path, file: std::fs::File) -> Result<(), String> {
    use zip::{ZipArchive, ZipWriter};
    /// A larger one waits for its turn and goes straight into the package: none of them is in memory whole.
    const SMALL: u64 = 16 << 20;
    let (mut zip, mut empty) = (ZipWriter::new(file), true);
    // (By its name, which no other file has: the way to it can be another.)
    let files = files_of(dir).filter(|one| !one.as_ref().is_ok_and(|(file, _)| file.file_name() == made.file_name()));
    crate::cores::in_order(crate::cores::usable(4), files, |one| {
        let one = one?;
        if std::fs::metadata(&one.0).is_ok_and(|m| m.len() > SMALL) {
            return Ok((one, None));
        }
        let mut alone = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        pack(&mut alone, &one).map_err(|e| format!("{}: {e}", one.0.display()))?;
        alone.finish_into_readable().map(|packed| (one, Some(packed))).map_err(|e| e.to_string())
    }, |made: Result<(_, Option<ZipArchive<_>>), String>| {
        let made = made?;
        empty = false;
        match made {
            (_, Some(mut packed)) => zip.raw_copy_file(packed.by_index_raw(0).map_err(|e| e.to_string())?).map_err(|e| e.to_string()),
            (one, None) => pack(&mut zip, &one).map_err(|e| format!("{}: {e}", one.0.display())),
        }
    })?;
    if empty {
        return Err("the folder is empty".into());
    }
    zip.finish().map(drop).map_err(|e| e.to_string())
}

/// A folder to upload, packed as one .zip.
pub fn zip_folder(dir: &Path) -> Result<PathBuf, String> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
    // (Under a name that is cleared away when the program ends in the middle.)
    let made = crate::savefile::half_name(&temp_dir().join("folder"));
    let packed = std::fs::File::create_new(&made).map_err(|e| e.to_string()).and_then(|file| zip_into(dir, &made, file)).and_then(|()| loop {
        // (Another folder with this name can be on its way.)
        let out = crate::naming::free_path(&temp_dir(), &crate::naming::sanitize(&name), "zip");
        match std::fs::File::create_new(&out).map(drop) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => break Err(e.to_string()),
            Ok(()) => break crate::savefile::put_kept(&made, &out).inspect_err(|_| _ = std::fs::remove_file(&out)).map(|()| out).map_err(|e| e.to_string()),
        }
    });
    // (It's in no list, so nothing would clear it.)
    packed.inspect_err(|_| _ = std::fs::remove_file(&made))
}

#[cfg(test)]
mod tests {
    /// Not a test: the other program of the ones below.
    #[test]
    fn the_other_program() {
        if std::env::var_os("SHARECRAB_TEST_QR").is_some() {
            println!();
            super::serve_qr();
        }
    }

    fn read(img: &image::RgbaImage) -> Vec<String> {
        let mut other = std::process::Command::new(std::env::current_exe().unwrap());
        super::read_by(crate::convert::hidden(&mut other).args(["--exact", "extras::tests::the_other_program", "--nocapture"]).env("SHARECRAB_TEST_QR", "1"), img)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn names_in_an_old_encoding_stay_apart() {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("sharecrab-old-names-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [&b"\xdf\xed.txt"[..], b"\xc0\xef.txt"] {
            std::fs::write(dir.join(std::ffi::OsStr::from_bytes(name)), "x").unwrap();
        }
        let made = super::zip_folder(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_file(made.unwrap()).unwrap();
    }

    /// What can't be read is said: the package would look whole. A broken link holds nothing.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_entered_is_said() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("sharecrab-locked-{:x}", crate::naming::random_u64()));
        let locked = dir.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("b"), "b").unwrap();
        symlink(dir.join("nowhere"), dir.join("broken")).unwrap();
        symlink(dir.join("round"), dir.join("round")).unwrap();
        let may = |mode| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(super::files_of(&dir).map(Result::unwrap).map(|(_, name)| name).eq([b"locked/b"]));
        may(0o444);
        // (The system's own user may enter it all the same.)
        let kept_out = std::fs::metadata(locked.join("b")).is_err();
        let said = super::files_of(&dir).any(|one| one.is_err());
        may(0o755);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(said || !kept_out);
    }

    /// A picture that looks a little like a QR code stops the library, but not Sharecrab.
    #[test]
    fn a_picture_like_a_code_stops_nothing() {
        const PNG: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 99, 0, 0, 0, 99, 8, 0, 0, 0, 0, 170, 80, 225, 73, 0, 0, 0, 145, 73, 68, 65, 84, 120, 218, 237, 216, 225, 10, 128, 32, 12, 70, 209, 239, 253, 95, 218, 2, 137, 162, 32, 182, 92, 186, 242, 238, 255, 60, 194, 208, 57, 85, 222, 15, 97, 96, 96, 96, 68, 27, 90, 195, 191, 9, 105, 82, 163, 96, 96, 96, 140, 55, 84, 195, 101, 232, 144, 116, 218, 235, 175, 141, 214, 122, 248, 12, 201, 98, 40, 159, 113, 13, 139, 113, 159, 213, 221, 224, 237, 131, 129, 129, 129, 129, 129, 209, 207, 176, 116, 114, 12, 12, 12, 12, 140, 207, 25, 10, 106, 48, 195, 13, 219, 204, 217, 218, 107, 49, 60, 70, 193, 72, 97, 212, 106, 99, 140, 52, 182, 117, 247, 155, 42, 254, 12, 62, 251, 79, 156, 214, 240, 127, 89, 78, 106, 48, 59, 99, 96, 96, 36, 54, 22, 242, 14, 92, 158, 137, 1, 116, 66, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];
        assert!(read(&image::load_from_memory(PNG).unwrap().to_rgba8()).is_empty());
    }

    #[test]
    fn greys_are_those_of_the_library() {
        for (w, h) in [(0, 0), (1, 1), (333, 217), (1200, 700)] {
            let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 7) as u8, (y * 5) as u8, (x * y) as u8, (x + y) as u8]));
            let (ours, theirs) = (super::greys(&img), image::DynamicImage::ImageRgba8(img).to_luma8());
            // (It reckons with fractions: a value in the middle can go the other way.)
            assert!(ours.dimensions() == (w, h) && ours.iter().zip(theirs.iter()).all(|(a, b)| a.abs_diff(*b) <= 1), "{w}×{h}");
        }
    }

    #[test]
    fn qr_round_trip() {
        let img = super::qr_image("https://example.com/a?b=c", 6).unwrap();
        assert_eq!(read(&img), vec!["https://example.com/a?b=c".to_string()]);
    }

    #[test]
    fn a_code_with_older_letters_is_read() {
        let img = super::qr_image(b"M\xfcller, Oslo \xc5s", 6).unwrap();
        assert_eq!(read(&img), vec!["Müller, Oslo Ås".to_string()]);
    }

    /// A picture of `text` as a code with dots of 6 pixels, changed by `how`.
    fn changed(text: &[u8], how: impl Fn(image::RgbaImage) -> image::RgbaImage) -> Vec<String> {
        read(&how(super::qr_image(text, 6).unwrap()))
    }

    /// As many programs show them on a dark page.
    fn light_on_dark(mut img: image::RgbaImage) -> image::RgbaImage {
        image::imageops::invert(&mut img);
        img
    }

    #[test]
    fn codes_that_are_hard_to_see_are_read() {
        use image::imageops::{blur, resize, FilterType};
        const TEXT: &str = "https://example.com/a?b=c";
        let scaled = |img: image::RgbaImage| resize(&img, img.width() * 10 / 23, img.height() * 10 / 23, FilterType::Triangle);
        let pale = |mut img: image::RgbaImage| {
            img.pixels_mut().for_each(|p| *p = if p[0] > 128 { image::Rgba([190, 190, 190, 255]) } else { image::Rgba([120, 120, 120, 255]) });
            img
        };
        let ways: [(&str, &dyn Fn(image::RgbaImage) -> image::RgbaImage); 5] =
            [("light on dark", &light_on_dark), ("dots of 2.6 pixels", &scaled), ("both", &|img| light_on_dark(scaled(img))), ("soft", &|img| blur(&img, 2.4)), ("pale", &pale)];
        for (name, how) in ways {
            assert_eq!(changed(TEXT.as_bytes(), how), [TEXT], "{name}");
        }
    }

    /// Both libraries give the letters that were meant.
    #[test]
    fn letters_are_the_same_from_both() {
        // Norwegian in UTF-8 and in Latin-1, and what looks like Japanese in Latin-1.
        for text in ["Blåbærsyltetøy, Ærlig talt: ÆØÅ æøå", "ÆØÅ"] {
            for bytes in [text.as_bytes().to_vec(), text.chars().map(|c| c as u8).collect()] {
                let gray = super::greys(&super::qr_image(&bytes, 6).unwrap());
                assert_eq!([super::firm_codes(&gray), super::soft_codes(&gray)].map(|codes| codes[0].0.clone()), [text, text]);
            }
        }
        assert_eq!(changed("日本語のテキスト".as_bytes(), |img| img), ["日本語のテキスト"]);
        // As Japanese programs write it: two bytes for a letter, in a mode of its own.
        let mut bits = qrcode::bits::Bits::new(qrcode::Version::Normal(3));
        bits.push_kanji_data(b"\x93\xfa\x96{\x8c\xea").unwrap();
        bits.push_terminator(qrcode::EcLevel::M).unwrap();
        let code = qrcode::QrCode::with_bits(bits, qrcode::EcLevel::M).unwrap();
        let gray = super::greys(&super::drawn(&code, 6));
        assert_eq!([super::firm_codes(&gray), super::soft_codes(&gray)].map(|codes| codes[0].0.clone()), ["日本語"; 2]);
    }

    #[test]
    fn dark_and_light_codes_beside_each_other_are_read() {
        let one = super::qr_image("one", 6).unwrap();
        let mut both = image::RgbaImage::new(one.width() * 2, one.height());
        image::imageops::replace(&mut both, &one, 0, 0);
        image::imageops::replace(&mut both, &light_on_dark(super::qr_image("two", 6).unwrap()), one.width().into(), 0);
        assert_eq!(read(&both), ["one", "two"]);
    }

    /// One library takes one brightness for the whole picture.
    #[test]
    fn codes_in_different_light_are_read() {
        let texts = ["one", "two", "three", "four"];
        let codes = texts.map(|text| super::qr_image(text, 6).unwrap());
        let side = codes[0].width() + 10;
        let mut all = image::RgbaImage::new(side * 4, side);
        for (n, (code, paper)) in codes.iter().zip([255, 150, 90, 200]).enumerate() {
            let left = n as u32 * side;
            for (x, y, p) in all.enumerate_pixels_mut().filter(|(x, _, _)| (left..left + side).contains(x)) {
                let dark = code.get_pixel_checked(x - left, y).is_some_and(|p| p[0] < 128);
                *p = if dark { image::Rgba([15, 15, 15, 255]) } else { image::Rgba([paper, paper, paper, 255]) };
            }
        }
        let mut found = read(&all);
        found.sort();
        assert_eq!(found, ["four", "one", "three", "two"]);
    }

    #[test]
    fn a_code_on_nothing_is_read() {
        let mut img = super::qr_image("https://example.com/a?b=c", 6).unwrap();
        img.pixels_mut().filter(|p| p[0] > 128).for_each(|p| *p = image::Rgba([0; 4]));
        assert_eq!(read(&img), vec!["https://example.com/a?b=c".to_string()]);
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

    /// The package of files that were packed side by side is the one from packing them one after another.
    #[test]
    fn a_package_is_the_same_as_from_one_core() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("sharecrab-packed-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("in it").join("deeper")).unwrap();
        let mut noise = 1u32;
        for n in 0..30usize {
            let name = [format!("{n}.txt"), format!("in it/ä {n}.bin"), format!("in it/deeper/{n}")][n % 3].clone();
            // (One is over the size that waits for its turn, one is empty.)
            let long = match n { 7 => 17 << 20, 8 => 0, _ => n * n * 700 };
            let data: Vec<u8> = (0..long).map(|i| { noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); if i % 300 < 200 { b'a' } else { (noise >> 24) as u8 } }).collect();
            std::fs::write(dir.join(name), data).unwrap();
        }
        let made = super::zip_folder(&dir).unwrap();
        let got = std::fs::read(&made).unwrap();
        std::fs::remove_file(&made).unwrap();
        let all: Vec<_> = super::files_of(&dir).collect::<Result<_, _>>().unwrap();
        assert_eq!(all.len(), 30);
        let mut right = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (file, name) in &all {
            super::pack(&mut right, &(file.clone(), name.clone())).unwrap();
        }
        let right = right.finish().unwrap().into_inner();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&got)).unwrap();
        for (file, name) in &all {
            let name = std::str::from_utf8(name).unwrap();
            let mut data = Vec::new();
            zip.by_name(name).unwrap().read_to_end(&mut data).unwrap();
            assert!(data == std::fs::read(file).unwrap(), "{name}");
        }
        assert!(got == right, "{} and {} bytes", got.len(), right.len());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The working folder can be in the folder that is packed.
    #[test]
    fn a_package_does_not_pack_itself() {
        let dir = std::env::temp_dir().join(format!("sharecrab-itself-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("below")).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        let made = crate::savefile::half_name(&dir.join("below/folder"));
        super::zip_into(&dir, &made, std::fs::File::create_new(&made).unwrap()).unwrap();
        let zip = zip::ZipArchive::new(std::fs::File::open(&made).unwrap()).unwrap();
        assert_eq!(zip.file_names().map(Result::unwrap).collect::<Vec<_>>(), ["a"]);
        std::fs::remove_dir_all(&dir).unwrap();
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
        let w = crate::os::wav(&super::shutter(), super::RATE);
        assert_eq!(&w[..4], b"RIFF");
        assert!(w.len() > 5000);
    }

    /// A link that leads back is left out, and one to another folder is packed.
    #[cfg(unix)]
    #[test]
    fn a_link_does_not_pack_its_own_folder_again() {
        use std::os::unix::fs::symlink;
        let all = std::env::temp_dir().join(format!("sharecrab-linked-{}", crate::naming::random_u64()));
        let dir = all.join("packed");
        for (file, to) in [("packed/one/a", "packed/one/up"), ("packed/two/b", "packed/two/loop"), ("elsewhere/c", "packed/there")] {
            std::fs::create_dir_all(all.join(file).parent().unwrap()).unwrap();
            std::fs::write(all.join(file), file).unwrap();
            let leads = match to { "packed/one/up" => "/".into(), "packed/two/loop" => all.join("packed/two"), _ => all.join("elsewhere") };
            symlink(leads, all.join(to)).unwrap();
        }
        // (Two that lead to each other.)
        symlink(all.join("packed/two"), dir.join("one/across")).unwrap();
        symlink(all.join("packed/one"), dir.join("two/across")).unwrap();
        let mut names: Vec<_> = super::files_of(&dir).take(100).map(|f| f.unwrap().1).collect();
        names.sort();
        assert_eq!(names, ["one/a", "one/across/b", "there/c", "two/across/a", "two/b"].map(|n| n.as_bytes()));
        std::fs::remove_dir_all(&all).unwrap();
    }

    #[test]
    #[ignore = "it packs 4 GB"]
    fn a_file_over_4_gb_is_packed() {
        let dir = std::env::temp_dir().join(format!("sharecrab-huge-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::File::create(dir.join("a.bin")).unwrap().set_len((4 << 30) + 1).unwrap();
        let made = super::zip_folder(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let made = made.unwrap();
        let long = zip::ZipArchive::new(std::fs::File::open(&made).unwrap()).unwrap().by_index_raw(0).unwrap().size();
        std::fs::remove_file(&made).unwrap();
        assert_eq!(long, (4 << 30) + 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_backslash_is_a_part_of_the_name() {
        let dir = std::env::temp_dir().join(format!("sharecrab-backslash-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        std::fs::write(dir.join(r"in/a\x2db"), "x").unwrap();
        let names: Vec<_> = super::files_of(&dir).map(|f| f.unwrap().1).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, [br"in/a\x2db"]);
    }
}
