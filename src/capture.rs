//! Places on the screen and facts about windows; reading them is the system's part (sys).

pub use crate::area::Rect;

#[cfg(windows)]
#[derive(Clone, Debug, Default)]
pub struct WindowInfo {
    pub process: String,
    pub pid: u32,
    pub title: String,
}

pub use crate::sys::capture::*;
