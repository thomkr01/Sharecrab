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

/// A graphics device of one's own. `video`: one that Windows' video pipeline can use too.
pub fn device(adapter: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>, video: bool) -> Option<(windows::Win32::Graphics::Direct3D11::ID3D11Device, windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext)> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
    use windows::Win32::Graphics::Direct3D11::*;
    let (mut device, mut ctx) = (None, None);
    let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
    let flags = if video { D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT } else { D3D11_CREATE_DEVICE_BGRA_SUPPORT };
    unsafe { D3D11CreateDevice(adapter, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).ok()? };
    Some((device?, ctx?))
}

/// Whether Windows draws with the processor there. (It doesn't always say so: where nothing else has a screen, only
/// the numbers of its maker and kind tell.)
pub fn by_processor(card: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE;
    unsafe { card.GetDesc1() }.is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (d.VendorId, d.DeviceId) == (0x1414, 0x8c))
}

/// A picture-sized texture on the graphics card, `gdi`: one that Windows' older drawing can draw on.
pub fn texture(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device, w: u32, h: u32, gdi: bool) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: if gdi { D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32 } else { 0 },
    };
    let mut t: Option<ID3D11Texture2D> = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t)).ok()? };
    t
}

/// The same screen as Windows has it now, and its place. (An output that was asked for before doesn't learn of
/// another mode, place or HDR.)
pub fn as_now(old: &windows::Win32::Graphics::Dxgi::IDXGIOutput1) -> Option<(windows::Win32::Graphics::Dxgi::IDXGIOutput1, windows::Win32::Foundation::RECT)> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1};
    unsafe {
        let name = old.GetDesc().ok()?.DeviceName;
        let card = old.GetParent::<IDXGIAdapter>().ok()?.GetDesc().ok()?.AdapterLuid;
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(|a| a.GetDesc1().is_ok_and(|d| d.AdapterLuid == card))?;
        let output = (0..).map_while(|i| adapter.EnumOutputs(i).ok()).find(|o| o.GetDesc().is_ok_and(|d| d.DeviceName == name))?;
        Some((output.cast().ok()?, output.GetDesc().ok()?.DesktopCoordinates))
    }
}

/// A screen that is turned: its reader's pictures aren't.
pub fn turned(screen: &windows::Win32::Graphics::Dxgi::IDXGIOutput) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED};
    unsafe { screen.GetDesc() }.is_ok_and(|d| d.Rotation != DXGI_MODE_ROTATION_IDENTITY && d.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED)
}
