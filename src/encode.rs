//! A picture as a PNG or a JPEG.

use image::RgbaImage;

/// Lossless either way. With `fast` it squeezes less: about 70 % of the time for files that
/// are about 5 % bigger, the very same pixels.
pub fn png_bytes(img: &RgbaImage, fast: bool, buf: &mut Vec<u8>) -> Result<(), String> {
    crate::pngfile::write(img, if fast { 2 } else { 6 }, buf)
}

/// Every JPEG is made here, without see-through parts. Colour keeps its full resolution (4:4:4)
/// at each quality: with half of it, small coloured text smears.
pub fn jpeg_bytes(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = img.dimensions();
    let (Ok(w), Ok(h)) = (u16::try_from(w), u16::try_from(h)) else {
        return Err(format!("a JPEG holds at most 65535×65535 pixels, this picture has {w}×{h}"));
    };
    let mut buf = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(1, 100));
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    enc.encode(img.as_raw(), w, h, jpeg_encoder::ColorType::Rgba).map_err(|e| e.to_string())?;
    // The encoder can fit the tables itself, but then it writes each colour in a scan of its own,
    // which some readers get wrong, and holds the whole picture a second time.
    Ok(crate::jpegcodes::fit(&buf).unwrap_or(buf))
}
