//! iPhone photos (HEIC). Windows reads them, with two parts that come from the Microsoft Store and
//! that many PCs don't have.

use image::{DynamicImage, Rgba32FImage, RgbaImage};
use moxcms::ColorProfile;
use std::path::Path;
use windows::core::{Error, HSTRING};
use windows::Win32::Foundation::{GENERIC_READ, WINCODEC_ERR_COMPONENTNOTFOUND};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

const NO_FILE_PART: &str = "Windows can't read iPhone photos (HEIC) on this PC yet. Install the free \"HEIF Image Extension\" from the Microsoft Store, then open the photo again.";
const NO_PICTURE_PART: &str = "Windows can't read iPhone photos (HEIC) on this PC yet. Install \"HEVC Video Extensions\" from the Microsoft Store (about one dollar), then open the photo again.";

/// Whether this is what `read` said because a part of Windows is missing.
pub fn needs_a_part(said: &str) -> bool {
    [NO_FILE_PART, NO_PICTURE_PART].contains(&said)
}

/// Whether a file that starts like this is such a photo, whatever its name says.
pub fn is_photo(start: &[u8]) -> bool {
    let kinds = start.get(..8).filter(|s| s[4..] == *b"ftyp").map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize);
    // (The first is the main one. AVIF files can start with the same general kinds.)
    let mut kinds = kinds.and_then(|len| start.get(8..len.min(start.len()))).unwrap_or_default().chunks_exact(4);
    match kinds.next() {
        Some(b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx") => true,
        Some(b"mif1" | b"msf1") => !kinds.any(|k| k == b"avif" || k == b"avis"),
        _ => false,
    }
}

/// The main picture of a photo, upright, and the colours it's in when it says so. An HDR photo comes
/// as light values, where 1 is white. `most`: the bytes its pixels may take.
pub fn read(path: &Path, most: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let windows: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        if windows.CreateDecoder(&GUID_ContainerFormatHeif, std::ptr::null()).is_err_and(|e| e.code() == WINCODEC_ERR_COMPONENTNOTFOUND) {
            return Err(NO_FILE_PART.into());
        }
        let file = windows.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).map_err(said)?;
        // (The first one is the main picture. Windows has turned it already.)
        let picture = file.GetFrame(0).map_err(said)?;
        let (mut w, mut h) = (0, 0);
        picture.GetSize(&mut w, &mut h).map_err(said)?;
        let all = w as u64 * h as u64;
        if all == 0 || all > most / 4 {
            return Err("Image exceeds the decoded size limit".into());
        }
        // (Light values take four times the room. Above 33 megapixels an HDR photo is read as any other.)
        let light = picture.GetPixelFormat().is_ok_and(|f| f == GUID_WICPixelFormat64bppRGBAHalf) && all <= most / 16;
        let colours = colours(&windows, &picture);
        let pixels = windows.CreateFormatConverter().map_err(said)?;
        let kind = if light { GUID_WICPixelFormat128bppRGBAFloat } else { GUID_WICPixelFormat32bppRGBA };
        pixels.Initialize(&picture, &kind, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom).map_err(said)?;
        if light {
            let mut img = Rgba32FImage::new(w, h);
            let bytes = std::slice::from_raw_parts_mut(img.as_mut_ptr() as *mut u8, all as usize * 16);
            pixels.CopyPixels(std::ptr::null(), w * 16, bytes).map_err(said)?;
            return Ok((img.into(), None));
        }
        let mut img = RgbaImage::new(w, h);
        pixels.CopyPixels(std::ptr::null(), w * 4, &mut img).map_err(said)?;
        Ok((img.into(), colours))
    }
}

/// The profile in the photo. Without one Windows has made the colours the screen's (sRGB).
unsafe fn colours(windows: &IWICImagingFactory, picture: &IWICBitmapFrameDecode) -> Option<ColorProfile> {
    // (Asked without room for an answer, it says there are none.)
    let mut found = [windows.CreateColorContext().ok()];
    let mut n = 0;
    picture.GetColorContexts(&mut found, &mut n).ok()?;
    let found = found[0].take().filter(|c| n > 0 && c.GetType().is_ok_and(|t| t == WICColorContextProfile))?;
    let mut size = 0;
    let _ = found.GetProfileBytes(&mut [], &mut size);
    let mut bytes = vec![0; size as usize];
    found.GetProfileBytes(&mut bytes, &mut size).ok()?;
    ColorProfile::new_from_slice(&bytes).ok()
}

/// What an error of Windows means for the person.
fn said(e: Error) -> String {
    match e.code() {
        MF_E_TOPO_CODEC_NOT_FOUND => NO_PICTURE_PART.into(),
        _ if unsafe { reads_hevc() } == Some(false) => NO_PICTURE_PART.into(),
        // (Those of Windows' picture and video readers.)
        code if [0x8898, 0xC00D].contains(&(code.0 as u32 >> 16)) => format!("This photo is damaged ({code})"),
        _ => e.message(),
    }
}

/// Whether anything here can read what the pictures in a photo are packed with.
unsafe fn reads_hevc() -> Option<bool> {
    let from = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
    let (mut found, mut n) = (std::ptr::null_mut(), 0);
    MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_ALL, Some(&from), None, &mut found, &mut n).ok()?;
    if !found.is_null() {
        (0..n as usize).for_each(|i| drop(found.add(i).read()));
        CoTaskMemFree(Some(found as _));
    }
    Some(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WINCODEC_ERR_BADIMAGE;

    /// A drawn picture of four colours, kept as an iPhone keeps an upright photo: lying on its side,
    /// in Display P3, and with the turn written in two places.
    const TURNED: &[u8] = include_bytes!("../../../assets/test/turned-p3.heic");

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let to = std::env::temp_dir().join(format!("sharecrab-photo-{:x}-{name}", crate::naming::random_u64()));
        std::fs::write(&to, bytes).unwrap();
        to
    }

    #[test]
    fn photos_stand_upright_in_their_colours() {
        for name in ["a.heic", "a.jpg", "a.png"] {
            let photo = file(name, TURNED);
            let got = crate::imgtools::open(&photo);
            let _ = std::fs::remove_file(&photo);
            let got = match got {
                Err(e) if needs_a_part(&e) => return println!("not tested: {e}"),
                got => got.unwrap(),
            };
            assert_eq!(got.dimensions(), (96, 64));
            for (at, want) in [((24, 16), [217, 42, 52]), ((72, 16), [0, 183, 30]), ((24, 48), [60, 60, 208]), ((72, 48), [190, 117, 45])] {
                let p = got.get_pixel(at.0, at.1);
                assert!((0..3).all(|c| p[c].abs_diff(want[c]) <= 3) && p[3] == 255, "{name} {at:?}: {p:?} for {want:?}");
            }
        }
    }

    /// Made a JPEG, a photo stands upright and says nothing about where and with what it was taken.
    #[test]
    fn personal_details_are_removed() {
        let photo = file("place.heic", TURNED);
        let made = crate::imgtools::strip(&photo);
        let says = crate::imgtools::metadata(&photo);
        let _ = std::fs::remove_file(&photo);
        let made = match made {
            Err(why) if needs_a_part(&why) => return println!("not tested: the parts of Windows are missing"),
            made => made.unwrap(),
        };
        let clean = std::fs::read(&made).unwrap();
        let upright = crate::imgtools::open(&made).unwrap();
        let _ = std::fs::remove_file(&made);
        assert!(made.extension().unwrap() == "jpg" && !clean.windows(4).any(|w| w == b"Exif"));
        assert_eq!(upright.dimensions(), (96, 64));
        assert!(says.iter().any(|m| m.1 == "96 × 64"));
    }

    #[test]
    fn photos_are_known_by_their_start() {
        assert!(is_photo(TURNED) && is_photo(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"));
        assert!(!is_photo(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif") && !is_photo(b"\0\0\0\x18ftypisom\0\0\0\0isomavc1"));
        assert!(!is_photo(b"") && !is_photo(b"\0\0\0\x18ftyp") && !is_photo(b"\0\0\0\x02ftypheic"));
    }

    #[test]
    fn bad_photos_only_give_an_error() {
        let bad = file("cut.heic", &TURNED[..TURNED.len() * 2 / 3]);
        assert!(crate::imgtools::open(&bad).is_err());
        std::fs::write(&bad, TURNED).unwrap();
        assert!(read(&bad, 96 * 64 * 4 - 1).is_err(), "too large");
        // It says it's 2^31 by 2^31.
        let mut huge = TURNED.to_vec();
        let at = huge.windows(4).position(|b| b == b"ispe").unwrap() + 8;
        huge[at..at + 8].copy_from_slice(&[0x80, 0, 0, 0, 0x80, 0, 0, 0]);
        std::fs::write(&bad, huge).unwrap();
        assert!(crate::imgtools::open(&bad).is_err());
        std::fs::write(&bad, "").unwrap();
        assert!(crate::imgtools::open(&bad).is_err());
        let _ = std::fs::remove_file(&bad);
        assert!(crate::imgtools::open(&bad).is_err(), "gone");
    }

    #[test]
    fn a_missing_part_is_named() {
        let e = |code| said(Error::from_hresult(code));
        assert!(needs_a_part(&e(MF_E_TOPO_CODEC_NOT_FOUND)) && e(MF_E_TOPO_CODEC_NOT_FOUND).contains("HEVC Video Extensions"));
        if unsafe { reads_hevc() } == Some(true) {
            assert!(e(WINCODEC_ERR_BADIMAGE).contains("damaged"));
            assert!(!e(windows::Win32::Foundation::E_ACCESSDENIED).contains("damaged"));
        }
    }
}
