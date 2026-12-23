//! Puts a picture on the clipboard.

use std::borrow::Cow;

use anyhow::Result;
use image::RgbaImage;

/// Keeps the picture on the clipboard. On Linux the program that copied
/// something hands it out itself, so this has to live as long as Sharecrab.
pub struct Clipboard(arboard::Clipboard);

impl Clipboard {
    pub fn new() -> Result<Self> {
        Ok(Self(arboard::Clipboard::new()?))
    }

    pub fn copy(&mut self, picture: &RgbaImage) -> Result<()> {
        Ok(self.0.set_image(arboard::ImageData {
            width: picture.width() as usize,
            height: picture.height() as usize,
            bytes: Cow::Borrowed(picture),
        })?)
    }
}
