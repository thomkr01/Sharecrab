//! Captures that are only in the window: one that waits for a question, for room on the drive, or in the editor.
//! When the window's thread breaks off, they are saved as they were taken.

use crate::editor::Pending;
use crate::locks::Mutex;
use image::RgbaImage;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static HELD: Mutex<Vec<(u64, Arc<RgbaImage>, Pending)>> = Mutex::new(Vec::new());

/// As long as a `Pending` has this, its capture is on the list.
pub struct Held(u64);

impl Drop for Held {
    fn drop(&mut self) {
        // (Dropped after the lock is free again: it holds a picture.)
        let _gone = HELD.lock().ok().and_then(|mut held| held.iter().position(|h| h.0 == self.0).map(|i| held.remove(i)));
    }
}

/// The window has this capture now, until the last copy of `pending` is dropped. (The list shares the picture.)
pub fn hold(img: RgbaImage, pending: Pending) -> (Arc<RgbaImage>, Pending) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (img, id) = (Arc::new(img), NEXT.fetch_add(1, Ordering::Relaxed));
    let pending = Pending { held: None, ..pending };
    if let Ok(mut held) = HELD.lock() {
        held.push((id, img.clone(), pending.clone()));
    }
    (img, Pending { held: Some(Arc::new(Held(id))), ..pending })
}

/// It's saved or dropped now.
pub fn let_go(img: Arc<RgbaImage>, mut pending: Pending) -> (RgbaImage, Pending) {
    drop(pending.held.take());
    (Arc::unwrap_or_clone(img), pending)
}

pub(super) fn take_all() -> Vec<(RgbaImage, Pending)> {
    let held = HELD.lock().map(|mut held| std::mem::take(&mut *held)).unwrap_or_default();
    held.into_iter().map(|(_, img, pending)| (Arc::unwrap_or_clone(img), pending)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_is_held_until_it_is_answered() {
        // (Other tests can hold captures too.)
        let there = |id: u64| HELD.lock().unwrap().iter().any(|h| h.0 == id);
        let pending = Pending { info: Default::default(), window: false, source: "Region".into(), steps: None, held: None };
        let (img, pending) = hold(RgbaImage::new(2, 2), pending);
        let id = pending.held.as_ref().unwrap().0;
        let copy = pending.clone();
        let (img, pending) = let_go(img, pending);
        assert!(there(id) && pending.held.is_none(), "a copy of it still waits");
        drop(copy);
        assert!(!there(id) && img.dimensions() == (2, 2));
    }
}
