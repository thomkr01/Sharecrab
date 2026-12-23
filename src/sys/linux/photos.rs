//! Linux has no reader of its own for iPhone photos (HEIC).

use image::DynamicImage;
use moxcms::ColorProfile;
use std::path::Path;

/// What a photo's place in the gallery says then.
pub const MISSING: &str = "Can't be shown here";
const NO_READER: &str = "Sharecrab can't read iPhone photos (HEIC) on Linux";

/// Whether this is what `read` said because there is no reader.
pub fn needs_a_part(said: &str) -> bool {
    said == NO_READER
}

pub fn read(_: &Path, _: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
    Err(NO_READER.into())
}
