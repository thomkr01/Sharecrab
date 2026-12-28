//! A picture as a PNG or a JPEG.

use crate::cores;
use crate::pngfile::How;
use image::RgbaImage;

/// Lossless either way. With `fast` it squeezes less: about a third of the time for files that
/// are 10 to 60 % bigger, the very same pixels.
pub fn png_bytes(img: &RgbaImage, fast: bool, buf: &mut Vec<u8>) -> Result<(), String> {
    crate::pngfile::write(img, if fast { How::Quick } else { How::Small }, buf)
}

/// Every JPEG is made here, without see-through parts. Colour keeps its full resolution (4:4:4)
/// at each quality: with half of it, small coloured text smears.
pub fn jpeg_bytes(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    const LONGEST: u32 = crate::jpegfile::LONGEST;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err("the picture is empty".into());
    }
    if w.max(h) > LONGEST {
        return Err(format!("a JPEG holds at most {LONGEST}×{LONGEST} pixels, this picture has {w}×{h}"));
    }
    Ok(crate::jpegfile::write(cores::usable(cores::MOST), img, (w as u16, h as u16), quality))
}
