//! The graphics card a window is drawn with, and pictures that stay on it.

use gpui::Window;
use std::sync::Arc;

pub use gpui::D3D11Surface as Surface;
pub type Card = windows::Win32::Graphics::Direct3D11::ID3D11Device;

/// Makes a graphics card ready to decode while a window draws with it.
pub fn shared(card: Card) -> Option<Card> {
    use windows::{core::Interface, Win32::Graphics::Direct3D11::ID3D11Multithread};
    let _ = unsafe { card.cast::<ID3D11Multithread>().ok()?.SetMultithreadProtected(true) };
    Some(card)
}

/// Its driver was updated or started over.
pub fn is_gone(card: &Card) -> bool {
    fault(card).is_err()
}

pub fn fault(card: &Card) -> Result<(), String> {
    unsafe { card.GetDeviceRemovedReason() }.map_err(|e| format!("{}: {e}", crate::os::CARD_STOPPED))
}

/// The card that draws this window.
pub fn of(window: &Window) -> Option<Card> {
    shared(window.d3d11_device()?)
}

/// A picture's size.
pub fn size(p: &Surface) -> (u32, u32) {
    (p.visible().size.width.0 as u32, p.visible().size.height.0 as u32)
}

/// The picture, as large as its room and whole.
pub fn drawn(p: Arc<Surface>) -> gpui::AnyElement {
    use gpui::{IntoElement, Styled};
    gpui::surface(p).size_full().object_fit(gpui::ObjectFit::Contain).into_any_element()
}

/// The same, as it is: not made ready for decoding.
pub fn current(window: &Window) -> Option<Card> {
    window.d3d11_device()
}
