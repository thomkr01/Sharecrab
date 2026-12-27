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

/// What Windows' own pictures of a window or a screen come with.
pub type Filmed = (
    windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    windows::Graphics::Capture::Direct3D11CaptureFramePool,
    windows::Graphics::Capture::GraphicsCaptureSession,
    windows::Graphics::SizeInt32,
);

/// Let Windows bring the pictures of a window or a screen to this graphics device, without the
/// pointer. `set` has the last word before the first one.
pub fn film(
    device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    item: &windows::Graphics::Capture::GraphicsCaptureItem,
    set: impl FnOnce(&windows::Graphics::Capture::Direct3D11CaptureFramePool, &windows::Graphics::Capture::GraphicsCaptureSession) -> windows::core::Result<()>,
) -> windows::core::Result<Filmed> {
    use windows::core::Interface;
    use windows::Graphics::{Capture::Direct3D11CaptureFramePool, DirectX::DirectXPixelFormat};
    use windows::Win32::{Graphics::Dxgi::IDXGIDevice, System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice};
    let device = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
    let session = pool.CreateCaptureSession(item)?;
    session.SetIsCursorCaptureEnabled(false)?;
    set(&pool, &session)?;
    session.StartCapture()?;
    Ok((device, pool, session, size))
}
