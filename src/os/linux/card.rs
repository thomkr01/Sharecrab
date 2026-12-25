//! The graphics card a window is drawn with, and pictures that stay on it. Here every picture of a
//! video goes through memory.

use gpui::Window;

#[derive(Clone, PartialEq)]
pub enum Card {}

/// The card that draws this window.
pub fn of(_: &Window) -> Option<Card> {
    None
}

/// For another thread than the window's.
#[cfg(test)]
pub fn shared(card: Card) -> Option<Card> {
    Some(card)
}

/// Its driver was updated or started over.
pub fn is_gone(card: &Card) -> bool {
    match *card {}
}

pub fn current(_: &Window) -> Option<Card> {
    None
}
