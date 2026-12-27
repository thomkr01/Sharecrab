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
    crate::sys::capture::filled_screen()
}

#[cfg(not(windows))]
pub fn filled_monitor() -> Option<Rect> {
    fullscreen_foreground()
}

#[cfg(not(windows))]
pub fn exclusive_fullscreen() -> bool {
    false
}

/// Read one monitor's picture through the graphics driver. None when the driver can't (then
/// the caller uses GDI).
#[cfg(windows)]
pub fn grab_monitor(target: Rect) -> Option<RgbaImage> {
    // A game on an HDR screen: its full-range picture, turned into normal colours.
    if let Some((part, mut px)) = crate::rec_native::hdr_parts(target, crate::gpu::HdrMode::Auto, true).pop() {
        if part == target {
            crate::cores::swap_red_blue(&mut px);
            px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            return RgbaImage::from_raw(target.w as u32, target.h as u32, px);
        }
    }
    let mut px = read_screen(target, target, true)?;
    crate::cores::swap_red_blue(&mut px);
    RgbaImage::from_raw(target.w as u32, target.h as u32, px)
}

#[cfg(windows)]
type Device = (windows::Win32::Graphics::Direct3D11::ID3D11Device, windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext);

/// The graphics devices the screens are read with, by graphics card. Making one takes about 0.2 s,
/// and having one about 40 MB: so they are kept between pictures taken soon after each other, and
/// let go of after that. Locked while a screen is read.
#[cfg(windows)]
static DEVICES: crate::locks::Mutex<Kept> = crate::locks::Mutex::new(Kept { devices: Vec::new(), used: None });

#[cfg(windows)]
struct Kept {
    devices: Vec<((u32, i32), Device)>,
    /// When a screen was last read. Set: a thread waits to let the devices go.
    used: Option<std::time::Instant>,
}

#[cfg(windows)]
const KEEP: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(windows)]
impl Kept {
    fn in_use(&mut self) {
        if self.used.replace(std::time::Instant::now()).is_some() {
            return;
        }
        std::thread::spawn(|| loop {
            let left = {
                let Ok(mut kept) = DEVICES.lock() else { return };
                let left = KEEP.saturating_sub(kept.used.map_or(KEEP, |t| t.elapsed()));
                if left.is_zero() {
                    kept.used = None;
                    kept.devices.clear();
                    return;
                }
                left
            };
            std::thread::sleep(left);
        });
    }
}

/// Every screen, with the graphics card it is connected to (a laptop can have two).
#[cfg(windows)]
fn screens() -> Vec<(windows::Win32::Graphics::Dxgi::IDXGIAdapter1, windows::Win32::Graphics::Dxgi::IDXGIOutput, windows::Win32::Graphics::Dxgi::DXGI_OUTPUT_DESC)> {
    use windows::Win32::Graphics::Dxgi::*;
    let mut all = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return all };
        let mut ai = 0;
        while let Ok(adapter) = factory.EnumAdapters1(ai) {
            ai += 1;
            let mut oi = 0;
            while let Ok(output) = adapter.EnumOutputs(oi) {
                oi += 1;
                if let Ok(desc) = output.GetDesc() {
                    all.push((adapter.clone(), output, desc));
                }
            }
        }
    }
    all
}

/// The kept device of this graphics card. `make`: or a new one.
#[cfg(windows)]
unsafe fn device(kept: &mut Kept, adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1, make: bool) -> Option<Device> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::*;
    // A card that was reset or taken out: its device is of no use any more.
    kept.devices.retain(|(_, (d, _))| d.GetDeviceRemovedReason().is_ok());
    let luid = adapter.GetDesc1().ok()?.AdapterLuid;
    let id = (luid.LowPart, luid.HighPart);
    if let Some((_, d)) = kept.devices.iter().find(|(i, _)| *i == id) {
        let d = d.clone();
        kept.in_use();
        return Some(d);
    }
    if !make {
        return None;
    }
    let (mut device, mut ctx) = (None, None);
    D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)).ok()?;
    let made: Device = (device?, ctx?);
    kept.devices.push((id, made.clone()));
    kept.in_use();
    Some(made)
}

/// Read `part` of the screen at `target` through the graphics driver (Desktop Duplication): rows of
/// blue, green, red, 255. None when the driver can't (Remote Desktop, the screen is being recorded):
/// the caller uses GDI. `needed`: GDI can't see all that's shown, so this waits up to 1.5 s for a
/// picture and takes it as it is. Otherwise it soon gives up, and leaves to GDI what GDI does better:
/// any picture while no device is ready, a screen showing HDR, and a pointer that is part of the
/// driver's picture.
#[cfg(windows)]
pub fn read_screen(target: Rect, part: Rect, needed: bool) -> Option<Vec<u8>> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;

    let mut kept = DEVICES.lock().ok()?;
    if !needed && kept.devices.is_empty() {
        return None;
    }
    let (adapter, output, desc) = screens().into_iter().find(|(_, _, d)| {
        let r = d.DesktopCoordinates;
        (Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }) == target
    })?;
    unsafe {
        let output: IDXGIOutput1 = output.cast().ok()?;
        if !needed && crate::gpu::hdr_state(&output).is_some() {
            return None;
        }
        let (device, ctx) = device(&mut kept, &adapter, needed)?;
        let mut tries = 0;
        let dup = loop {
            if let Ok(dup) = output.DuplicateOutput(&device) {
                break dup;
            }
            tries += 1;
            if !needed || tries > 4 {
                return None;
            }
            // A recording reads this screen already: its picture, as GDI's may be an old one. (Or it only has it open for
            // a moment, as it begins.)
            if let Some(px) = crate::rec_native::from_reader(target, part, std::time::Duration::from_millis(1500)) {
                return Some(px);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        // The first frame holds the whole screen; wait briefly for one with content.
        let mut resource: Option<IDXGIResource> = None;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut got = false;
        let mut pointer_apart = true;
        let start = std::time::Instant::now();
        for attempt in 0..30 {
            if !needed && start.elapsed().as_millis() >= 50 {
                break;
            }
            match dup.AcquireNextFrame(if needed { 50 } else { 25 }, &mut info, &mut resource) {
                Ok(()) => {
                    if info.LastMouseUpdateTime != 0 {
                        pointer_apart = info.PointerPosition.Visible.as_bool();
                    }
                    if info.LastPresentTime != 0 || needed && attempt >= 4 {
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
        if !needed && !pointer_apart && crate::capture::cursor_top_left().is_some() && crate::capture::cursor_monitor() == target {
            return None;
        }
        let tex: ID3D11Texture2D = resource?.cast().ok()?;
        let mut td = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut td);
        if td.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return None;
        }
        // A turned monitor gives its picture sideways: that one is read whole, and turned back.
        let turned = [DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270].contains(&desc.Rotation);
        let at = Rect { x: part.x - target.x, y: part.y - target.y, w: part.w, h: part.h };
        let bx = if turned { D3D11_BOX { left: 0, top: 0, front: 0, right: td.Width, bottom: td.Height, back: 1 } } else { D3D11_BOX { left: at.x as u32, top: at.y as u32, front: 0, right: (at.x + at.w) as u32, bottom: (at.y + at.h) as u32, back: 1 } };
        let (w, h) = (bx.right - bx.left, bx.bottom - bx.top);
        let sd = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..td };
        let mut staging: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&sd, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex, 0, Some(&bx));
        let _ = dup.ReleaseFrame();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
        let (row, pitch) = (w as usize * 4, mapped.RowPitch as usize);
        let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h as usize - 1) + row);
        let mut out = vec![0; row * h as usize];
        crate::cores::rows(&mut out, row, |first, lines| {
            for (to, line) in lines.chunks_exact_mut(row).zip(src.chunks(pitch).skip(first)) {
                to.copy_from_slice(&line[..row]);
                to.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            }
        });
        ctx.Unmap(&staging, 0);
        // The copy's memory goes now, not with the next screenshot.
        drop(staging);
        ctx.Flush();
        if !turned {
            return Some(out);
        }
        let turns = match desc.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => 1,
            DXGI_MODE_ROTATION_ROTATE180 => 2,
            _ => 3,
        };
        let img = crate::imgtools::turned(&RgbaImage::from_raw(w, h, out)?, turns);
        if (img.width() as i32, img.height() as i32) != (target.w, target.h) {
            return None;
        }
        Some(image::imageops::crop_imm(&img, at.x as u32, at.y as u32, at.w as u32, at.h as u32).to_image().into_raw())
    }
}

#[cfg(not(windows))]
pub fn grab_monitor(_target: Rect) -> Option<RgbaImage> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use crate::rec_native::tests::not_compared;

    /// A scrolling capture asks the driver, also in a small area without a window drawn on the graphics
    /// card, where a screenshot is Windows' own copy.
    #[test]
    fn driver_gives_a_scrolling_area() {
        if crate::capture::no_screen("driver_gives_a_scrolling_area") {
            return;
        }
        let m = crate::capture::cursor_monitor();
        let area = super::Rect { x: m.x + 100, y: m.y + 100, w: 200, h: 150 };
        if crate::capture::gpu_drawn_window_over(area) || !crate::rec_native::hdr_parts(area, crate::gpu::HdrMode::Auto, false).is_empty() {
            return not_compared("the driver is asked here anyway");
        }
        super::DEVICES.lock().unwrap().devices.clear();
        crate::native::scrolling_picture(area).unwrap();
        assert!(!super::DEVICES.lock().unwrap().devices.is_empty());
    }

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

    /// The driver's picture of each screen, and of a part of it, is GDI's to the pixel. What moves on
    /// the screen meanwhile is left out: pixels that differ between a GDI copy before and one after.
    #[test]
    fn driver_picture_is_exact() {
        if crate::capture::no_screen("driver_picture_is_exact") {
            return;
        }
        for m in crate::capture::monitors() {
            for part in [m, crate::capture::Rect { x: m.x + 33, y: m.y + 57, w: 301, h: 203 }] {
                let mut gdi = crate::capture::GdiGrabber::new(part.w, part.h).unwrap();
                // So that a device is ready.
                super::read_screen(m, part, true);
                let mut best = None;
                for _ in 0..20 {
                    let before = gdi.grab(part.x, part.y, false).to_vec();
                    let Some(px) = super::read_screen(m, part, false) else { continue };
                    let after = gdi.grab(part.x, part.y, false);
                    let still = before.chunks_exact(4).zip(after.chunks_exact(4)).zip(px.chunks_exact(4)).filter(|((a, b), _)| a[..3] == b[..3]);
                    let (n, off) = still.fold((0, 0), |(n, off), ((a, _), p)| (n + 1, off + (a[..3] != p[..3]) as usize));
                    if n * 2 > (part.w * part.h) as usize && best.is_none_or(|(_, o)| off < o) {
                        best = Some((n, off));
                    }
                    if best.is_some_and(|(_, o)| o == 0) {
                        break;
                    }
                }
                eprintln!("{part:?}: pixels compared and different: {best:?}");
                // Not readable here (Remote Desktop, HDR), or a window GDI can't see is on the screen.
                match best {
                    Some(_) if crate::capture::gpu_drawn_window_shown(part) => not_compared("a window drawn on the graphics card covers the area"),
                    Some((_, off)) => assert_eq!(off, 0),
                    None => not_compared("the driver gives no picture, or too much moves"),
                }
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
