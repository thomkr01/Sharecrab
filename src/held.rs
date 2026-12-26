//! What the person holds down in a window of ours. A value that changes meanwhile changes again in a moment.

use gpui::MouseButton;
use std::cell::Cell;

thread_local! {
    /// So many areas the pointer holds now.
    static AREAS: Cell<usize> = const { Cell::new(0) };
    /// An arrow key is held, and changes a number again and again.
    static KEY: Cell<bool> = const { Cell::new(false) };
}

/// The button that holds an area, which an area keeps.
#[derive(Default)]
pub struct Held(Cell<Option<MouseButton>>);

impl Held {
    pub fn get(&self) -> Option<MouseButton> {
        self.0.get()
    }

    pub fn set(&self, button: Option<MouseButton>) {
        let was = self.0.replace(button).is_some();
        AREAS.set(AREAS.get() + usize::from(button.is_some()) - usize::from(was));
    }
}

/// (The area can go while it is held.)
impl Drop for Held {
    fn drop(&mut self) {
        self.set(None);
    }
}

pub fn key(held: bool) {
    KEY.set(held);
}

/// The person still drags something, or holds an arrow key on a number. The window is drawn once more when they let go.
pub fn still() -> bool {
    AREAS.get() > 0 || KEY.get()
}
