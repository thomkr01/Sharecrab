//! Dragging files out of the window: the drawing library has no way for it on Linux.

use std::path::PathBuf;

/// What happened to a drag.
pub enum Outcome {
    Copied,
    Linked,
    OnItself,
    Cancelled,
}

pub fn take_own_drop() -> bool {
    false
}

pub fn files(_: isize, _: &[PathBuf]) -> Result<Outcome, String> {
    Ok(Outcome::Cancelled)
}
