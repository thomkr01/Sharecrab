//! A picture as a PNG or a JPEG.

use crate::cores;
use crate::pngfile::How;
use image::RgbaImage;

/// Fewer bytes of pixels than these aren't worth a strip of a JPEG.
const STRIP: usize = 256 << 10;

/// Lossless either way. With `fast` it squeezes less: about a third of the time for files that
/// are 10 to 60 % bigger, the very same pixels.
pub fn png_bytes(img: &RgbaImage, fast: bool, buf: &mut Vec<u8>) -> Result<(), String> {
    crate::pngfile::write(img, if fast { How::Quick } else { How::Small }, buf)
}

/// Every JPEG is made here, without see-through parts. Colour keeps its full resolution (4:4:4)
/// at each quality: with half of it, small coloured text smears.
pub fn jpeg_bytes(img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    jpeg_on(cores::usable(cores::MOST), img, quality)
}

/// The same on so many cores.
fn jpeg_on(cores: usize, img: &RgbaImage, quality: u8) -> Result<Vec<u8>, String> {
    let (w, h) = img.dimensions();
    let (Ok(w), Ok(h)) = (u16::try_from(w), u16::try_from(h)) else {
        return Err(format!("a JPEG holds at most 65535×65535 pixels, this picture has {w}×{h}"));
    };
    let part = |px: &[u8], rows: usize| {
        let mut buf = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut buf, quality.clamp(1, 100));
        enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
        enc.encode(px, w, rows as u16, jpeg_encoder::ColorType::Rgba).map_err(|e| e.to_string())?;
        Ok::<_, String>(buf)
    };
    // Strips of whole 8 rows are encoded side by side. Several for each core, because one with much in it takes longer.
    let row = w as usize * 4;
    let rows = if cores <= 1 { h as usize } else { (h as usize).div_ceil(cores * 3).max(STRIP.div_ceil(row.max(1))).next_multiple_of(8) };
    let strips: Vec<_> = img.chunks((rows * row).max(1)).collect();
    let strips = crate::cores::each(cores, &strips, |px| part(px, px.len() / row)).into_iter().collect::<Result<Vec<_>, _>>()?;
    // The encoder can fit the tables itself, but then it writes each colour in a scan of its own,
    // which some readers get wrong, and holds the whole picture a second time.
    crate::jpegcodes::fit(&strips).map_or_else(|| part(img, h as usize), Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The number of cores changes nothing in a JPEG, whatever height is left for the last strip.
    #[test]
    fn a_jpeg_is_the_same_from_any_number_of_cores() {
        let mut noise = 3u32;
        for (w, h) in [(1, 1), (640, 8), (640, 103), (640, 104), (701, 1003), (20_000, 41), (3, 40_001)] {
            let img = RgbaImage::from_fn(w, h, |x, y| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let some = noise.to_be_bytes();
                image::Rgba(if (x / 40 + y / 30) % 3 == 0 { [some[0], some[1], some[2], 255] } else { [(x / 3) as u8, (y / 2) as u8, 90, 255] })
            });
            for quality in [15, 90, 100] {
                let one = jpeg_on(1, &img, quality).unwrap();
                for cores in [2, 3, 8] {
                    assert!(jpeg_on(cores, &img, quality).unwrap() == one, "{w} x {h}, quality {quality}, {cores} cores");
                }
            }
        }
    }
}
