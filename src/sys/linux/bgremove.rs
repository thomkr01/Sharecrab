//! Taking a picture's background away: there is no engine for it on Linux yet.

use image::RgbaImage;
use std::path::{Path, PathBuf};

const NOT_YET: &str = "Removing the background isn't available on Linux yet";

pub fn download_small() -> Result<PathBuf, String> {
    Err(NOT_YET.into())
}

pub fn remove(_: &RgbaImage, _model: &Path, _gpu: bool) -> Result<RgbaImage, String> {
    Err(NOT_YET.into())
}
