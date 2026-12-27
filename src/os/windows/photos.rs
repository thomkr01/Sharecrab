//! iPhone photos (HEIC) as Windows reads them, with two parts that come from the Microsoft Store and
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

/// What a photo's place in the gallery says then.
pub const MISSING: &str = "Needs a part of Windows";

/// Whether this is what `read` said because a part of Windows is missing.
pub fn needs_a_part(said: &str) -> bool {
    [NO_FILE_PART, NO_PICTURE_PART].contains(&said)
}

/// The most pixels that are read as light values, 512 MB of them. (Whatever `most` is: a photo looks the same wherever
/// it is read.)
const LIGHT: u64 = (512 << 20) / 16;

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
        let light = picture.GetPixelFormat().is_ok_and(|f| f == GUID_WICPixelFormat64bppRGBAHalf) && all <= LIGHT;
        let colours = colours(&windows, &picture);
        let pixels = windows.CreateFormatConverter().map_err(said)?;
        let kind = if light { GUID_WICPixelFormat128bppRGBAFloat } else { GUID_WICPixelFormat32bppRGBA };
        pixels.Initialize(&picture, &kind, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom).map_err(said)?;
        if light {
            let mut img = Rgba32FImage::new(w, h);
            let bytes = std::slice::from_raw_parts_mut(img.as_mut_ptr() as *mut u8, all as usize * 16);
            pixels.CopyPixels(std::ptr::null(), w * 16, bytes).map_err(said)?;
            // (1 is 80 nits for Windows. White is 203 in an HDR photo.)
            for p in img.pixels_mut() {
                (0..3).for_each(|c| p[c] *= 80. / 203.);
            }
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
