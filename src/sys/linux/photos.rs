//! iPhone photos (HEIC) aren't read here yet.

use image::DynamicImage;
use moxcms::ColorProfile;
use std::path::Path;

pub fn needs_a_part(_: &str) -> bool {
    false
}

pub fn is_photo(_: &[u8]) -> bool {
    false
}

pub fn read(_: &Path, _: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
    Err("iPhone photos can't be read here".into())
}
