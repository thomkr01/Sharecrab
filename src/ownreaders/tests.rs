use super::*;
use std::path::PathBuf;

/// The colours of every test picture: above left and right, then below.
const PICTURE: [[u8; 4]; 4] = [[200, 60, 40, 255], [40, 160, 70, 255], [50, 80, 190, 255], [230, 220, 200, 255]];
const GREY: [[u8; 4]; 4] = [[100, 100, 100, 255], [90, 90, 90, 255], [107, 107, 107, 255], [217, 217, 217, 255]];

fn asset(name: &str) -> PathBuf {
    let kind = name.rsplit('.').next().unwrap();
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/test").join(kind).join(name)
}

/// A file of its own for each test, gone when dropped.
struct Made(PathBuf);

impl Made {
    fn new(name: &str, data: &[u8]) -> Made {
        let path = std::env::temp_dir().join(format!("sharecrab-own-{}-{name}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        Made(path)
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn shows(img: &RgbaImage, want: [[u8; 4]; 4], near: u8, what: &str) {
    let (w, h) = img.dimensions();
    for (at, want) in [(1, 1), (3, 1), (1, 3), (3, 3)].into_iter().zip(want) {
        let got = img.get_pixel(w * at.0 / 4, h * at.1 / 4).0;
        // (Where nothing shows, the colour is of no matter.)
        assert!((want[3] == 0 && got[3] == 0) || (0..4).all(|c| got[c].abs_diff(want[c]) <= near), "{what}: {got:?} at {at:?}, not {want:?}");
    }
}

#[test]
fn every_way_to_pack_a_picture_gives_the_same_one() {
    // Lossy and lossless, 8 to 16 bits, 4:2:0, its own turn, tiles, named colours, a profile, HDR and light values.
    for name in ["plain.avif", "named-p3.avif", "profile.avif", "pq.avif", "hlg.avif", "tiles.avif", "turned.avif", "plain.jxl", "lossy.jxl", "named-p3.jxl", "profile.jxl", "pq.jxl", "hlg.jxl", "light.jxl", "turned.jxl"] {
        let img = crate::imgtools::open(&asset(name)).unwrap();
        let size = if name == "tiles.avif" { (128, 128) } else { (96, 64) };
        assert_eq!(img.dimensions(), size, "{name}");
        shows(&img, PICTURE, 4, name);
    }
    for name in ["grey.avif", "grey.jxl"] {
        shows(&crate::imgtools::open(&asset(name)).unwrap(), GREY, 2, name);
    }
}

#[test]
fn what_is_see_through_stays_so() {
    let mut want = PICTURE;
    (want[1][3], want[3][3]) = (128, 0);
    for name in ["clear.avif", "clear.jxl"] {
        let img = crate::imgtools::open(&asset(name)).unwrap();
        shows(&img, want, 4, name);
        assert_eq!(crate::imgtools::written_as(&img), "png");
    }
}

#[test]
fn animations_keep_their_times() {
    let mut other = PICTURE;
    other.reverse();
    // Some programs write "forever" as the largest number with a sign, others as the largest there is.
    let mut endless = std::fs::read(asset("moving.avif")).unwrap();
    let ends: Vec<_> = (8..endless.len() - 8).filter(|at| endless[*at..at + 8] == [0xff; 8]).collect();
    assert!(!ends.is_empty(), "the test picture isn't endless");
    ends.iter().for_each(|at| endless[*at] = 0x7f);
    let endless = Made::new("endless.avif", &endless);
    // (The turned one says it plays four more times.)
    for path in [asset("moving.avif"), asset("moving.jxl"), asset("moving-turned.avif"), endless.0.clone()] {
        let (kind, name) = (kind(&path).unwrap(), path.display().to_string());
        let frames = kind.frames(&path, usize::MAX, LIMIT).unwrap();
        assert_eq!(frames[0].buffer().dimensions(), (96, 64), "{name}");
        let times: Vec<_> = frames.iter().map(|f| f.delay().numer_denom_ms()).map(|(n, d)| n / d).collect();
        assert_eq!(times, [200, 500], "{name}");
        shows(frames[0].buffer(), PICTURE, 4, &name);
        shows(frames[1].buffer(), other, 4, &name);
        assert_eq!(kind.frames(&path, 1, LIMIT).unwrap().len(), 1, "{name}");
    }
}

#[test]
fn an_animation_without_a_still_picture_keeps_its_light() {
    let mut alone = std::fs::read(asset("moving-pq.avif")).unwrap();
    // The box about the still picture, not the brand.
    let at = alone.windows(8).position(|b| b[..2] == [0, 0] && b[4..] == *b"meta").unwrap() + 4;
    alone[at..at + 4].copy_from_slice(b"free");
    for data in [std::fs::read(asset("moving-pq.avif")).unwrap(), alone] {
        let mut to = Frames { frames: Vec::new(), left: LIMIT, most: 9 };
        avif::read(data, &mut to).unwrap();
        assert_eq!(to.frames.len(), 2);
        shows(to.frames[0].buffer(), PICTURE, 4, "light");
    }
}

#[test]
fn a_grey_profile_counts_for_a_grey_picture() {
    let mut linear = ColorProfile::new_gray_with_gamma(1.0);
    linear.rendering_intent = moxcms::RenderingIntent::RelativeColorimetric;
    let img = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([[60, 60, 60, 255], [200, 200, 200, 128]][x as usize]));
    let got = colours::on_screen(img.into(), Some(&linear));
    assert!(got.get_pixel(0, 0)[0].abs_diff(133) <= 1 && got.get_pixel(1, 0)[2].abs_diff(229) <= 1 && got.get_pixel(1, 0)[3] == 128, "{got:?}");
    // One with colours is no grey one, whatever its profile says.
    let red = image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 60, 40, 255]));
    assert_eq!(colours::on_screen(red.clone().into(), Some(&linear)), red);
}

#[test]
fn known_by_their_start_not_their_name() {
    let of = |name: &str| kind_of(&std::fs::read(asset(name)).unwrap());
    assert_eq!([of("plain.avif"), of("moving.avif"), of("plain.jxl"), of("turned.jxl")], [Some(Kind::Avif), Some(Kind::Avif), Some(Kind::Jxl), Some(Kind::Jxl)]);
    assert_eq!(kind_of(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"), Some(Kind::Photo));
    assert_eq!(kind_of(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"), Some(Kind::Avif));
    for other in [&b""[..], b"\xff", b"\xff\xd8\xff\xe0", b"\0\0\0\x18ftypisom\0\0\0\0isomavc1", b"\0\0\0\x02ftypavif", b"\x89PNG\r\n\x1a\n"] {
        assert_eq!(kind_of(other), None, "{other:?}");
    }
    let named_wrong = Made::new("really.png", &std::fs::read(asset("plain.jxl")).unwrap());
    shows(&crate::imgtools::open(&named_wrong.0).unwrap(), PICTURE, 4, "named wrong");
}

#[test]
fn light_above_white_keeps_its_order() {
    // Two and four times white, and white itself: none is lost at the top.
    let light = |curve| Colours::Light(curve, ColorProfile::new_srgb());
    let img = image::Rgba32FImage::from_fn(3, 1, |x, _| image::Rgba([[1.0, 1.0, 1.0, 1.0], [2.0, 2.0, 2.0, 1.0], [4.0, 4.0, 4.0, 0.5]][x as usize]));
    let got = light(Curve::Linear(1.0)).on_screen(img.into());
    let v = |x| got.get_pixel(x, 0).0;
    assert!(v(0)[0] < v(1)[0] && v(1)[0] < v(2)[0] && v(2)[3] == 128, "{got:?}");
    // The two curves meet white where the standards say.
    assert!((Curve::Pq.light(0.5807) - 1.0).abs() < 0.01);
    assert!((Curve::Hlg.shown([Curve::Hlg.light(0.75); 3])[0] - 1.0).abs() < 0.01);
    assert!(Curve::Hlg.table(255).iter().chain(&Curve::Pq.table(255)).all(|v| v.is_finite()));
}

#[test]
fn damaged_and_huge_ones_only_give_an_error() {
    for name in ["plain.avif", "clear.avif", "tiles.avif", "moving.avif", "moving-turned.avif", "plain.jxl", "lossy.jxl", "clear.jxl", "profile.jxl", "moving.jxl", "turned.jxl"] {
        let whole = std::fs::read(asset(name)).unwrap();
        let kind = kind(&asset(name)).unwrap();
        let read = |data: &[u8]| {
            let mut to = Frames { frames: Vec::new(), left: 1 << 22, most: 9 };
            match kind {
                Kind::Avif => avif::read(data.to_vec(), &mut to),
                _ => jxl::read(data, &mut to),
            }
        };
        assert!(read(&whole).is_ok(), "{name}");
        for end in 0..whole.len().min(400) {
            assert!(read(&whole[..end]).is_err() || end > whole.len() / 2, "{name} cut at {end}");
        }
        let step = (whole.len() / 200).max(1);
        for at in (0..whole.len()).step_by(step) {
            for change in [0x01, 0x80, 0xff] {
                let mut bad = whole.clone();
                bad[at] ^= change;
                let _ = read(&bad);
            }
        }
    }
    // One that says it's 2^31 by 2^31, and a JPEG XL of 2^30 by 2^30.
    let mut huge = std::fs::read(asset("plain.avif")).unwrap();
    let at = huge.windows(4).position(|b| b == b"ispe").unwrap() + 8;
    huge[at..at + 8].copy_from_slice(&[0x80, 0, 0, 0, 0x80, 0, 0, 0]);
    let huge = Made::new("huge.avif", &huge);
    assert!(crate::imgtools::open(&huge.0).is_err());
    let wide = Made::new("huge.jxl", b"\xff\x0a\xfe\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff");
    assert!(crate::imgtools::open(&wide.0).is_err());
    // Room for one of two pictures.
    let mut to = Frames { frames: Vec::new(), left: 96 * 64 * 4 * 2 - 1, most: 9 };
    assert!(jxl::read(&std::fs::read(asset("moving.jxl")).unwrap(), &mut to).unwrap_err().contains("512 MiB"));
}

#[test]
fn tools_save_them_as_a_kind_that_can_be_written() {
    for (name, ending) in [("turned.avif", "jpg"), ("turned.jxl", "jpg"), ("clear.avif", "png"), ("clear.jxl", "png")] {
        let copy = Made::new(name, &std::fs::read(asset(name)).unwrap());
        let made = crate::imgtools::strip(&copy.0).unwrap();
        let (kind, img) = (crate::plaintext::extension(&made), crate::imgtools::open(&made).unwrap());
        let _ = std::fs::remove_file(&made);
        assert_eq!((kind.as_str(), img.dimensions()), (ending, (96, 64)), "{name}");
        assert!(crate::imgtools::metadata(&copy.0).iter().any(|m| m.1 == "96 × 64"));
    }
}

#[test]
fn an_animation_keeps_its_movement_without_its_details() {
    let has = |d: &[u8], word: &[u8]| d.windows(word.len()).any(|w| w == word);
    // A JPEG XL with details in a box before the picture and in one behind it.
    let mut jxl = std::fs::read(asset("moving.jxl")).unwrap();
    if jxl.starts_with(b"\xff\x0a") {
        let part = |kind: &[u8; 4], d: &[u8]| [&(d.len() as u32 + 8).to_be_bytes()[..], kind, d].concat();
        jxl = [part(b"JXL ", b"\r\n\x87\n"), part(b"ftyp", b"jxl \0\0\0\0jxl "), part(b"Exif", b"\0\0\0\0PersonalCam"), part(b"jxlc", &jxl), part(b"xml ", b"PersonalName")].concat();
    }
    let jxl = Made::new("details.jxl", &jxl);
    let avif = Made::new("details.avif", &std::fs::read(asset("moving-details.avif")).unwrap());
    for from in [&jxl.0, &avif.0] {
        let made = Made(crate::imgtools::strip(from).unwrap());
        assert_eq!(made.0.extension(), from.extension());
        let (before, after) = (std::fs::read(from).unwrap(), std::fs::read(&made.0).unwrap());
        for word in [b"PersonalCam".as_slice(), b"PersonalName"] {
            assert!(has(&before, word) && !has(&after, word), "{from:?}");
        }
        let all = |p: &Path| -> Vec<_> { kind(p).unwrap().frames(p, usize::MAX, LIMIT).unwrap().into_iter().map(|f| (f.delay(), f.into_buffer())).collect() };
        assert!(all(from).len() > 1 && all(from) == all(&made.0), "{from:?}");
    }
    // So are the names in it, and when it was made.
    let made = Made(crate::imgtools::strip(&avif.0).unwrap());
    let d = std::fs::read(&made.0).unwrap();
    assert!(has(&std::fs::read(&avif.0).unwrap(), b"Color") && !has(&d, b"Color"));
    for (kind, len) in [(b"mvhd", 16), (b"tkhd", 16), (b"mdhd", 16)] {
        let at = d.windows(4).position(|w| w == kind).unwrap() + 8;
        assert!(d[at..at + len].iter().all(|b| *b == 0));
    }
    // What can't be told apart is not touched, and nothing is written.
    let mut odd = std::fs::read(&avif.0).unwrap();
    let at = odd.windows(8).position(|w| w == b"ExifExif").unwrap();
    odd[at..at + 4].copy_from_slice(b"what");
    let odd = Made::new("odd.avif", &odd);
    assert!(crate::imgtools::strip(&odd.0).unwrap_err().contains("nothing was changed"));
}

/// Little room for the result doesn't make a picture poorer: it is the same one, or none.
#[test]
fn little_room_does_not_change_a_picture() {
    let mut tried = 0;
    for folder in ["avif", "jxl"] {
        for file in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/test").join(folder)).unwrap() {
            let path = file.unwrap().path();
            let Some(kind) = kind(&path) else { continue };
            let read = |limit| kind.frames(&path, 1, limit).map(|f| f[0].buffer().clone());
            let Ok(whole) = read(LIMIT) else { continue };
            let (w, h) = whole.dimensions();
            assert!(read(w as u64 * h as u64 * 4).is_ok_and(|small| small == whole), "{}", path.display());
            tried += 1;
        }
    }
    assert!(tried > 5);
}
