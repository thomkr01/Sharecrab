//! The kinds of pictures that the picture library can't read, each with a reader of its own: iPhone
//! photos (photos.rs), AVIF and JPEG XL. Whoever opens a picture asks here first what a file is.

mod avif;
pub(crate) mod heif;
mod jxl;

use crate::colours::{self, LIMIT};
use image::{Delay, DynamicImage, Frame, RgbaImage};
use moxcms::ColorProfile;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Photo,
    Avif,
    Jxl,
}

const TOO_LARGE: &str = "Image exceeds the decoded size limit";

/// Which of these kinds a file is, whatever its name says.
pub fn kind(path: &Path) -> Option<Kind> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(256).read_to_end(&mut start)).ok()?;
    kind_of(&start)
}

fn kind_of(start: &[u8]) -> Option<Kind> {
    if crate::photos::is_photo(start) {
        Some(Kind::Photo)
    } else if avif::is_one(start) {
        Some(Kind::Avif)
    } else {
        jxl::is_one(start).then_some(Kind::Jxl)
    }
}

impl Kind {
    /// The pictures in a file, `most` at most: one, or those of an animation. They have no more bytes than `limit`.
    pub fn frames(self, path: &Path, most: usize, limit: u64) -> Result<Vec<Frame>, String> {
        let mut to = Frames { frames: Vec::new(), left: limit, most };
        match self {
            Kind::Photo => {
                let (img, colours) = crate::photos::read(path, limit)?;
                let light = matches!(img, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_));
                to.frames.push(Frame::new(if light { colours::from_light(img) } else { colours::on_screen(img, colours.as_ref()) }));
            }
            Kind::Avif => avif::read(whole(path)?, &mut to)?,
            Kind::Jxl => jxl::read(&whole(path)?, &mut to)?,
        }
        if to.frames.is_empty() {
            return Err("There is no picture in this file".into());
        }
        Ok(to.frames)
    }
}

impl Kind {
    /// Whether it's an animation. (None of its pictures is unpacked for that.)
    pub fn moves(self, path: &Path) -> Result<bool, String> {
        match self {
            Kind::Photo => Ok(false),
            Kind::Avif => avif::moves(&whole(path)?),
            Kind::Jxl => jxl::moves(&whole(path)?),
        }
    }
}

/// A picture file in memory. (Packed, none is as large as the most a picture may take unpacked.)
fn whole(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(LIMIT).read_to_end(&mut data)).map_err(|e| e.to_string())?;
    Ok(data)
}

/// The pictures read so far, as the screen shows them.
struct Frames {
    frames: Vec<Frame>,
    /// The bytes there is still room for.
    left: u64,
    most: usize,
}

impl Frames {
    /// Whether another picture is wanted.
    fn more(&self) -> bool {
        self.frames.len() < self.most
    }

    /// Before a picture is unpacked: whether there is room for one of this size.
    fn room(&self, (w, h): (u32, u32)) -> Result<(), String> {
        if w == 0 || h == 0 || w as u64 * h as u64 > self.left / 4 {
            return Err(if self.frames.is_empty() { TOO_LARGE } else { "Animation exceeds the 512 MiB decoded frame limit" }.into());
        }
        Ok(())
    }

    fn add(&mut self, img: DynamicImage, colours: &Colours, milliseconds: f64) -> Result<(), String> {
        self.room((img.width(), img.height()))?;
        self.left -= img.width() as u64 * img.height() as u64 * 4;
        let shown = std::time::Duration::try_from_secs_f64(milliseconds / 1000.0).unwrap_or_default();
        self.frames.push(Frame::from_parts(colours.on_screen(img), 0, 0, Delay::from_saturating_duration(shown)));
        Ok(())
    }
}

/// What the numbers of a picture mean.
enum Colours {
    /// Colours in this profile; None: the screen's.
    Profile(Option<ColorProfile>),
    /// Light, in this curve and in the red, green and blue of this profile.
    Light(Curve, ColorProfile),
}

/// How the numbers of an HDR picture, 0 to 1, become light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// 1 is so many times white.
    Linear(f32),
    Pq,
    Hlg,
}

/// White in an HDR picture, in nits (ITU-R BT.2408).
pub const WHITE: f32 = 203.0;

impl Colours {
    fn on_screen(&self, img: DynamicImage) -> RgbaImage {
        let (curve, primaries) = match self {
            Colours::Profile(profile) => return colours::on_screen(img, profile.as_ref()),
            Colours::Light(curve, primaries) => (*curve, primaries),
        };
        let to_screen = primaries.transform_matrix(&ColorProfile::new_srgb()).v.map(|row| row.map(|v| v as f32));
        let mixed = |c: [f32; 3]| to_screen.map(|row| row[0] * c[0] + row[1] * c[1] + row[2] * c[2]);
        let size = (img.width(), img.height());
        match img {
            DynamicImage::ImageRgba8(img) => {
                let light = curve.table(u8::MAX as usize);
                colours::from_light_values(img.as_raw(), 4, size, |p| {
                    let [r, g, b] = mixed(curve.shown([p[0], p[1], p[2]].map(|v| light[v as usize])));
                    [r, g, b, p[3] as f32 / u8::MAX as f32]
                })
            }
            DynamicImage::ImageRgba32F(img) => colours::from_light_values(img.as_raw(), 4, size, |p| {
                let [r, g, b] = mixed(curve.shown([p[0], p[1], p[2]].map(|v| curve.light(v))));
                [r, g, b, p[3].clamp(0.0, 1.0)]
            }),
            img => {
                let light = curve.table(u16::MAX as usize);
                colours::from_light_values(img.into_rgba16().as_raw(), 4, size, |p| {
                    let [r, g, b] = mixed(curve.shown([p[0], p[1], p[2]].map(|v| light[v as usize])));
                    [r, g, b, p[3] as f32 / u16::MAX as f32]
                })
            }
        }
    }
}

impl Curve {
    /// One number as light, where 1 is white. (HLG: the camera's light, see `shown`.)
    pub fn light(self, v: f32) -> f32 {
        match self {
            Curve::Linear(times) => v * times,
            Curve::Pq => (moxcms::TransferCharacteristics::Smpte2084.linearize(v as f64) * 10_000.0) as f32 / WHITE,
            Curve::Hlg => {
                let v = v.max(0.0);
                if v <= 0.5 { v * v / 3.0 } else { (((v - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0 }
            }
        }
    }

    /// `light` for each of the numbers 0 to `most`.
    fn table(self, most: usize) -> Vec<f32> {
        (0..=most).map(|v| self.light(v as f32 / most as f32)).collect()
    }

    /// Light as a screen of 1000 nits shows it: HLG holds what the camera saw.
    pub fn shown(self, c: [f32; 3]) -> [f32; 3] {
        if self != Curve::Hlg {
            return c;
        }
        let bright = 0.2627 * c[0] + 0.6780 * c[1] + 0.0593 * c[2];
        c.map(|v| v * bright.powf(0.2) * 1000.0 / WHITE)
    }
}

#[cfg(test)]
mod tests;
