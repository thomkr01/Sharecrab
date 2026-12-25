//! Pictures made smaller for the screen.

use image::RgbaImage;

/// Makes pictures smaller for the screen. For the pictures of a video, one is kept: it's faster then.
#[derive(Default)]
pub struct Shrink {
    tool: fast_image_resize::Resizer,
    /// Every pixel is known to be solid.
    solid: bool,
}

impl Shrink {
    pub fn new(solid: bool) -> Self {
        Shrink { solid, ..Default::default() }
    }

    /// Four bytes for each pixel (the last is how solid it is).
    pub fn make(&mut self, px: &[u8], from: (u32, u32), to: (u32, u32)) -> Option<RgbaImage> {
        use fast_image_resize::{images::{Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions};
        let mut out = RgbaImage::new(to.0, to.1);
        let clear = !self.solid && px.chunks_exact(4).any(|p| p[3] != 255);
        let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom)).use_alpha(clear);
        let src = ImageRef::new(from.0, from.1, px, PixelType::U8x4).ok()?;
        let mut dst = Image::from_slice_u8(to.0, to.1, &mut out, PixelType::U8x4).ok()?;
        self.tool.resize(&src, &mut dst, &how).ok()?;
        drop(dst);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Thin lines keep an even brightness when a picture is made smaller, and see-through pixels
    /// don't colour what's beside them.
    #[test]
    fn shrinks_evenly() {
        let lines = RgbaImage::from_fn(1000, 400, |x, _| if x % 4 == 0 { Rgba([255; 4]) } else { Rgba([0, 0, 0, 255]) });
        let mut tool = Shrink::default();
        let small = tool.make(&lines, (1000, 400), (230, 92)).unwrap();
        assert_eq!(small.dimensions(), (230, 92));
        assert!(small.enumerate_pixels().filter(|(x, _, _)| (4..226).contains(x)).all(|(_, _, p)| p[0].abs_diff(64) < 40 && p[3] == 255));
        let half = RgbaImage::from_fn(400, 100, |x, _| if x < 200 { Rgba([200, 10, 10, 255]) } else { Rgba([0, 255, 0, 0]) });
        assert!(tool.make(&half, (400, 100), (99, 25)).unwrap().pixels().filter(|p| p[3] > 8).all(|p| p[1] < 20 && p[0] > 180));
        assert!(tool.make(&half, (400, 100), (0, 0)).is_none_or(|p| p.is_empty()));
    }
}
