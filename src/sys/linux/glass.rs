//! The glass effect needs the picture behind the window, which no desktop here gives a program. The
//! window is drawn solid, and the setting isn't shown.

use crate::glass::{Look, State};

/// Why there can be no glass now, when that is so.
pub fn missing() -> Option<&'static str> {
    Some("This desktop doesn't show a program what is behind its window.")
}

/// A window's glass: there is none here.
pub enum Live {}

impl Live {
    pub fn new(_: isize, _: Look, _: impl Fn() + Send + 'static) -> Option<Live> {
        None
    }

    pub fn state(&self) -> State {
        match *self {}
    }

    pub fn look(&mut self, _: Look) {
        match *self {}
    }
}

/// A sample of a glass over a picture.
pub enum Sample {}

impl Sample {
    pub fn new(_: &image::RgbaImage) -> Result<Sample, String> {
        Err(missing().unwrap_or_default().into())
    }

    pub fn picture(&mut self, _: &Look, _: (u32, u32)) -> Result<image::RgbaImage, String> {
        match *self {}
    }
}
