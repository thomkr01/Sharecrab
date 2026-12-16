//! Capturing fullscreen games without leaving them.
//!
//! Opening any window over an exclusive-fullscreen game takes focus away and Windows minimises
//! the game (what happens with the original's region picker). So when a fullscreen program is
//! in front, Sharecrab shows nothing and steals no focus: it reads the game's screen through the
//! graphics driver (DXGI Desktop Duplication), which also avoids the black pictures plain GDI
//! copies give for many games, and falls back to GDI if the driver can't.

use crate::capture::Rect;
use image::RgbaImage;

/// The monitor the window in front fills, if it does: fullscreen, and every borderless window.
/// Some games (World of Tanks) keep the style of a title bar on their borderless window, so
/// `fullscreen_foreground` doesn't know them. A maximised window isn't one.
#[cfg(windows)]
pub fn filled_monitor() -> Option<Rect> {
    fullscreen_foreground().or_else(|| unsafe {
        let fg = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if fg.is_null() { None } else { filled_by(fg) }
    })
}

/// The monitor that the inside of a window (no title bar, no edges) covers completely.
#[cfg(windows)]
unsafe fn filled_by(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<Rect> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let mut class = [0u16; 64];
    let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    if IsZoomed(hwnd) != 0 || class == "Progman" || class == "WorkerW" {
        return None;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let (mut c, mut p): (RECT, POINT) = (std::mem::zeroed(), std::mem::zeroed());
    if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 || GetClientRect(hwnd, &mut c) == 0 || ClientToScreen(hwnd, &mut p) == 0 {
        return None;
    }
    let m = mi.rcMonitor;
    (p.x <= m.left && p.y <= m.top && p.x + c.right >= m.right && p.y + c.bottom >= m.bottom)
        .then_some(Rect { x: m.left, y: m.top, w: m.right - m.left, h: m.bottom - m.top })
}

/// The monitor a fullscreen program in front covers, if one is in front.
#[cfg(windows)]
pub fn fullscreen_foreground() -> Option<Rect> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == GetDesktopWindow() || fg == GetShellWindow() {
            return None;
        }
        // The desktop itself (icons) is not a game.
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        if class == "Progman" || class == "WorkerW" || class == "Shell_TrayWnd" {
            return None;
        }
        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let m = mi.rcMonitor;
        let monitor = Rect { x: m.left, y: m.top, w: m.right - m.left, h: m.bottom - m.top };
        // Windows says a Direct3D program runs fullscreen…
        let mut state = 0;
        let d3d_full = SHQueryUserNotificationState(&mut state) >= 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN;
        // …or the front window covers its whole monitor (borderless fullscreen).
        let mut r: RECT = std::mem::zeroed();
        let covers = GetWindowRect(fg, &mut r) != 0
            && r.left <= m.left
            && r.top <= m.top
            && r.right >= m.right
            && r.bottom >= m.bottom
            && (GetWindowLongW(fg, GWL_STYLE) as u32 & WS_CAPTION) != WS_CAPTION;
        (d3d_full || covers).then_some(monitor)
    }
}

#[cfg(not(windows))]
pub fn fullscreen_foreground() -> Option<Rect> {
    None
}

/// Read one monitor's picture through the graphics driver. None when the driver can't (then
/// the caller uses GDI).
#[cfg(windows)]
pub fn grab_monitor(target: Rect) -> Option<RgbaImage> {
    // A game on an HDR screen: its full-range picture, turned into normal colours.
    if let Some((part, mut px)) = crate::rec_native::hdr_parts(target, crate::gpu::HdrMode::Auto, true).pop() {
        if part == target {
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            return RgbaImage::from_raw(target.w as u32, target.h as u32, px);
        }
    }
    use windows::core::Interface;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Dxgi::*;

    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut ai = 0;
        while let Ok(adapter) = factory.EnumAdapters1(ai) {
            ai += 1;
            let mut oi = 0;
            while let Ok(output) = adapter.EnumOutputs(oi) {
                oi += 1;
                let Ok(desc) = output.GetDesc() else { continue };
                let r = desc.DesktopCoordinates;
                if r.left != target.x || r.top != target.y || r.right - r.left != target.w || r.bottom - r.top != target.h {
                    continue;
                }
                let mut device: Option<ID3D11Device> = None;
                let mut ctx: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut ctx),
                )
                .ok()?;
                let (device, ctx) = (device?, ctx?);
                let output1: IDXGIOutput1 = output.cast().ok()?;
                let dup = output1.DuplicateOutput(&device).ok()?;
                // The first frame holds the whole screen; wait briefly for one with content.
                let mut resource: Option<IDXGIResource> = None;
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut got = false;
                for attempt in 0..30 {
                    match dup.AcquireNextFrame(50, &mut info, &mut resource) {
                        Ok(()) => {
                            if info.LastPresentTime != 0 || attempt >= 4 {
                                got = true;
                                break;
                            }
                            resource = None;
                            let _ = dup.ReleaseFrame();
                        }
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                        Err(_) => return None,
                    }
                }
                if !got {
                    return None;
                }
                let tex: ID3D11Texture2D = resource?.cast().ok()?;
                let mut td = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut td);
                if td.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                    // HDR or unusual formats: let GDI handle it.
                    let _ = dup.ReleaseFrame();
                    return None;
                }
                let mut sd = td;
                sd.Usage = D3D11_USAGE_STAGING;
                sd.BindFlags = 0;
                sd.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                sd.MiscFlags = 0;
                sd.MipLevels = 1;
                sd.ArraySize = 1;
                let mut staging: Option<ID3D11Texture2D> = None;
                device.CreateTexture2D(&sd, None, Some(&mut staging)).ok()?;
                let staging = staging?;
                ctx.CopyResource(&staging, &tex);
                let _ = dup.ReleaseFrame();
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
                let (w, h) = (td.Width as usize, td.Height as usize);
                let mut out = vec![0u8; w * h * 4];
                let src = std::slice::from_raw_parts(mapped.pData as *const u8, mapped.RowPitch as usize * h);
                for y in 0..h {
                    let row = &src[y * mapped.RowPitch as usize..][..w * 4];
                    for (d, s) in out[y * w * 4..][..w * 4].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                        d.copy_from_slice(&[s[2], s[1], s[0], 255]);
                    }
                }
                ctx.Unmap(&staging, 0);
                let img = RgbaImage::from_raw(w as u32, h as u32, out)?;
                // A rotated monitor gives the picture sideways; fix it.
                use windows::Win32::Graphics::Dxgi::Common::{
                    DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90,
                };
                let rot = desc.Rotation;
                return Some(if rot == DXGI_MODE_ROTATION_ROTATE90 {
                    image::imageops::rotate90(&img)
                } else if rot == DXGI_MODE_ROTATION_ROTATE180 {
                    image::imageops::rotate180(&img)
                } else if rot == DXGI_MODE_ROTATION_ROTATE270 {
                    image::imageops::rotate270(&img)
                } else {
                    img
                });
            }
        }
        None
    }
}

#[cfg(not(windows))]
pub fn grab_monitor(_target: Rect) -> Option<RgbaImage> {
    None
}

/// The output number ffmpeg's ddagrab uses for this monitor (outputs of the first adapter).
#[cfg(windows)]
pub fn ddagrab_output(target: Rect) -> Option<u32> {
    use windows::Win32::Graphics::Dxgi::*;
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = factory.EnumAdapters1(0).ok()?;
        let mut oi = 0;
        while let Ok(output) = adapter.EnumOutputs(oi) {
            if let Ok(d) = output.GetDesc() {
                let r = d.DesktopCoordinates;
                if r.left == target.x && r.top == target.y && r.right - r.left == target.w && r.bottom - r.top == target.h {
                    return Some(oi);
                }
            }
            oi += 1;
        }
        None
    }
}

#[cfg(not(windows))]
pub fn ddagrab_output(_target: Rect) -> Option<u32> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    /// Windows that are never shown: one with a title bar doesn't fill the screen, one as
    /// large as the screen without one does, a smaller one doesn't.
    #[test]
    fn only_a_borderless_window_fills_the_screen() {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let m = crate::capture::monitors()[0];
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        for (style, h, fills) in [(WS_POPUP, m.h, true), (WS_OVERLAPPEDWINDOW, m.h, false), (WS_POPUP, m.h - 48, false)] {
            unsafe {
                let w = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), std::ptr::null(), style, m.x, m.y, m.w, h, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                assert!(!w.is_null());
                assert_eq!(super::filled_by(w), fills.then_some(m), "{style:x} {h}");
                DestroyWindow(w);
            }
        }
    }

    /// Reads the primary monitor through the driver (falls back quietly where not supported).
    #[test]
    fn driver_capture_matches_monitor() {
        let mons = crate::capture::monitors();
        let Some(m) = mons.first().copied() else { return };
        let got = super::grab_monitor(m);
        eprintln!("driver capture of {:?}: {:?}", m, got.as_ref().map(|i| (i.width(), i.height())));
        eprintln!("fullscreen program in front: {:?}", super::fullscreen_foreground());
        if let Some(img) = got {
            assert!(img.width() > 0 && img.height() > 0);
            let lit = img.pixels().filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 30).count();
            eprintln!("non-black pixels: {lit} of {}", img.width() * img.height());
            assert!(img.width() as i32 == m.w || img.height() as i32 == m.w, "size {}x{} vs {:?}", img.width(), img.height(), m);
        }
    }
}

/// A game has the screen to itself (exclusive Direct3D fullscreen): switching to another window
/// would knock it out of fullscreen. Borderless and maximised windows don't count.
#[cfg(windows)]
pub fn exclusive_fullscreen() -> bool {
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    let mut state = 0;
    unsafe { SHQueryUserNotificationState(&mut state) >= 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN }
}
