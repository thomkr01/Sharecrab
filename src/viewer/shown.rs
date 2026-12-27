//! A picture of a video as it is shown: in memory, or only on the graphics card.

use super::near::Takes;
use crate::icons::{Fitted, Room};
#[cfg(windows)]
use crate::sys::card::Surface;
use gpui::RenderImage;
use std::sync::Arc;

/// A picture of a video.
#[derive(Clone)]
pub(super) enum Shown {
    /// With its size in the file: it can have been made smaller for the window.
    Memory(Fitted, (u32, u32)),
    /// It never leaves the graphics card, which also makes it the right size.
    #[cfg(windows)]
    Card(Arc<Surface>),
}

impl Shown {
    /// Its size in the file.
    pub(super) fn size(&self) -> (u32, u32) {
        match self {
            Shown::Memory(_, whole) => *whole,
            #[cfg(windows)]
            Shown::Card(p) => crate::sys::card::size(p),
        }
    }

    /// What has to be taken off the graphics card afterwards.
    pub(super) fn uploaded(&self) -> Option<Arc<RenderImage>> {
        match self {
            Shown::Memory(p, _) => Some(p.drawn().clone()),
            #[cfg(windows)]
            Shown::Card(_) => None,
        }
    }

    /// Only what is drawn of it.
    pub(super) fn drawn(&self) -> Shown {
        match self {
            Shown::Memory(p, whole) => Shown::Memory(Fitted::plain(p.drawn().clone()), *whole),
            #[cfg(windows)]
            Shown::Card(p) => Shown::Card(p.clone()),
        }
    }

    /// It was made for a smaller window than there is now.
    pub(super) fn too_small(&self, room: &Room) -> bool {
        match self {
            Shown::Memory(p, whole) => p.size().0 < room.smaller(*whole).unwrap_or(*whole).0,
            #[cfg(windows)]
            Shown::Card(_) => false,
        }
    }
}

impl Takes for Shown {
    fn bytes(&self) -> u64 {
        match self {
            Shown::Memory(p, _) => p.bytes(),
            // (A brightness for each pixel, and two colours for each four.)
            #[cfg(windows)]
            Shown::Card(_) => u64::from(self.size().0) * u64::from(self.size().1) * 3 / 2,
        }
    }
}
