//! A picture as a PNG or a JPEG.

use image::RgbaImage;
use std::io::Cursor;

/// Lossless either way. The Paeth filter measured as fast as it gets for the same size on a
/// 2560×1440 screenshot (69 ms against 101 ms for adaptive filtering, 0.3 % bigger); with fast it
/// squeezes less: 13 ms, about 10 % bigger files, the very same pixels.
pub fn png_bytes(img: &RgbaImage, fast: bool, buf: &mut Vec<u8>) -> Result<(), String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let level = if fast { CompressionType::Fast } else { CompressionType::Default };
    let enc = PngEncoder::new_with_quality(Cursor::new(buf), level, FilterType::Paeth);
    if img.pixels().all(|p| p[3] == 255) {
        // Screenshots are opaque: store RGB, a quarter less to compress.
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        enc.write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
    } else {
        // Pictures with see-through parts (from the editor) keep them.
        enc.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
    }
    .map_err(|e| e.to_string())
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
