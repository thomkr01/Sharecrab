//! What is drawn on now, and then the finished picture, until somebody takes it: who started the
//! drawing, or the way out when the system ends Sharecrab. Only one of them gets it.

use crate::locks::Mutex;
use super::{view::Frozen, Drawn};
use gpui::WeakEntity;
use std::sync::{MutexGuard, PoisonError};

pub enum Now {
    Open(WeakEntity<Frozen>),
    Made(Drawn),
}

pub struct Slot(Mutex<Option<Now>>);

impl Slot {
    pub const fn new() -> Slot {
        Slot(Mutex::new(None))
    }

    fn now(&self) -> MutexGuard<'_, Option<Now>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin(&self, view: WeakEntity<Frozen>) {
        *self.now() = Some(Now::Open(view));
    }

    /// What is still drawn on.
    pub fn open(&self) -> Option<WeakEntity<Frozen>> {
        match &*self.now() {
            Some(Now::Open(view)) => Some(view.clone()),
            Some(Now::Made(_)) | None => None,
        }
    }

    /// The drawing is over. None: called off. Only the first end counts.
    pub fn end(&self, drawn: Option<Drawn>) {
        let mut now = self.now();
        if matches!(*now, Some(Now::Open(_))) {
            *now = drawn.map(Now::Made);
        }
    }

    pub fn take(&self) -> Option<Now> {
        self.now().take()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Does, End};
    use super::*;
    use crate::capture::Rect;

    fn drawn(does: Does) -> Option<Drawn> {
        Some(Drawn { picture: image::RgbaImage::new(1, 1), area: Rect { x: 0, y: 0, w: 1, h: 1 }, end: End { edited: true, does, leaving: false } })
    }

    #[test]
    fn a_finished_picture_goes_to_one_side_only() {
        let slot = Slot::new();
        slot.begin(WeakEntity::new_invalid());
        assert!(slot.open().is_some());
        slot.end(drawn(Does::Copy));
        assert!(slot.open().is_none(), "nothing is drawn on any more");
        slot.end(drawn(Does::Save));
        assert!(matches!(slot.take(), Some(Now::Made(d)) if d.end.does == Does::Copy), "the first end counts, and it waits");
        assert!(slot.take().is_none());
        slot.end(drawn(Does::Save));
        assert!(slot.take().is_none(), "taken already");
    }

    #[test]
    fn a_drawing_that_is_called_off_leaves_nothing() {
        let slot = Slot::new();
        slot.begin(WeakEntity::new_invalid());
        slot.end(None);
        slot.end(drawn(Does::Steps));
        assert!(slot.take().is_none());
    }
}
