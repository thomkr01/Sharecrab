//! A fixed test picture for the ShareX comparison: shown on screen at its exact size, captured
//! by each program, and compared with the original pixel by pixel. It has what screenshots are
//! hard on: smooth gradients (banding), pure colour bars and coloured text (colour blur from
//! JPEG's chroma subsampling), 1-pixel lines and checkerboards (ringing, softening), small
//! anti-aliased text (like any app's UI) and a photo-like area. It's made the same way every
//! time, so results from different runs can be compared.

#[cfg(windows)]
use crate::capture::Rect;
use image::{Rgba, RgbaImage};

/// The standard size (the layout's design size; tests use it).
#[cfg_attr(not(test), allow(dead_code))]
pub const W: u32 = 1280;
#[cfg_attr(not(test), allow(dead_code))]
pub const H: u32 = 720;

/// The test picture (opaque) at its standard size.
#[cfg_attr(not(test), allow(dead_code))]
pub fn make() -> RgbaImage {
    make_sized(W, H)
}

/// The test picture drawn at any size (for filling a screen without scaling): the layout follows
/// the size, while the fine detail (1-pixel lines and checks) and the gradients' 256 steps stay
/// exact real pixels.
pub fn make_sized(w: u32, h: u32) -> RgbaImage {
    let (w, h) = (w.max(320), h.max(180));
    let bg = Rgba([BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 255]);
    // Layout in "design" units of 1280 × 720.
    let dx = |x: u32| x as f32 * 1280.0 / w as f32;
    let dy = |y: u32| y as f32 * 720.0 / h as f32;
    let noise = |x: f32, y: f32, seed: u32| -> f32 {
        let hh = |ix: i32, iy: i32| -> f32 {
            let mut n = (ix as u32).wrapping_mul(374_761_393) ^ (iy as u32).wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_147_483_647);
            n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
            (n & 0xFFFF) as f32 / 65535.0
        };
        let (x0, y0) = (x.floor() as i32, y.floor() as i32);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let a = hh(x0, y0) + (hh(x0 + 1, y0) - hh(x0, y0)) * s(fx);
        let b = hh(x0, y0 + 1) + (hh(x0 + 1, y0 + 1) - hh(x0, y0 + 1)) * s(fx);
        a + (b - a) * s(fy)
    };
    let bars = [[255, 255, 255], [255, 255, 0], [0, 255, 255], [0, 255, 0], [255, 0, 255], [255, 0, 0], [0, 0, 255], [0, 0, 0]];
    let panels = [(496.0f32, [20u8, 40, 160]), (556.0, [250, 230, 60]), (616.0, [200, 40, 200])];
    let mut img = RgbaImage::from_pixel(w, h, bg);
    for y in 0..h {
        let fy = dy(y);
        for x in 0..w {
            let fx = dx(x);
            let c: Option<[u8; 3]> = if fy < 160.0 {
                // Smooth gradients: red, green, blue and grey ramps (all 256 steps).
                let v = (x * 255 / (w - 1)) as u8;
                Some(match (fy / 40.0) as u32 {
                    0 => [v, 0, 0],
                    1 => [0, v, 0],
                    2 => [0, 0, v],
                    _ => [v, v, v],
                })
            } else if fy < 240.0 {
                Some(bars[(x * 8 / w) as usize])
            } else if fy < 400.0 {
                // Fine detail in real pixels: checkerboard, lines, a 2-pixel grid.
                if fx < 420.0 {
                    let v = if (x + y) % 2 == 0 { 235 } else { 20 };
                    Some([v, v, v])
                } else if (430.0..850.0).contains(&fx) {
                    Some(match x % 4 {
                        0 => [255, 255, 255],
                        2 => [255, 40, 40],
                        _ => [10, 10, 10],
                    })
                } else if fx >= 860.0 {
                    Some(if (x / 2 + y / 2) % 2 == 0 { [40, 120, 255] } else { [250, 200, 40] })
                } else {
                    None
                }
            } else if fx < 640.0 {
                // A photo-like area: smooth, deterministic colour noise.
                let c = |seed: u32| {
                    let v = noise(fx / 48.0, fy / 48.0, seed) * 0.6 + noise(fx / 12.0, fy / 12.0, seed + 7) * 0.3 + noise(fx / 3.0, fy / 3.0, seed + 13) * 0.1;
                    (v * 255.0).clamp(0.0, 255.0) as u8
                };
                Some([c(1), c(2), c(3)])
            } else {
                panels.iter().find(|(py, _)| fy >= *py && fy < py + 40.0 && (660.0..1260.0).contains(&fx)).map(|p| p.1)
            };
            if let Some(c) = c {
                img.put_pixel(x, y, Rgba([c[0], c[1], c[2], 255]));
            }
        }
    }
    // Text, as apps show it: several sizes, white on dark and coloured on colour.
    let scale = h as f32 / 720.0;
    let lines: [(&str, f32, [u8; 3], f32); 6] = [
        ("Sharecrab test picture  ·  0123456789", 26.0, [240, 240, 240], 412.0),
        ("Small text: The quick brown fox jumps over the lazy dog.", 13.0, [220, 220, 220], 452.0),
        ("Tiny text: settings, history, upload, region, 12:34", 10.0, [200, 200, 200], 476.0),
        ("Red on blue", 22.0, [255, 40, 40], 503.0),
        ("Blue on yellow", 22.0, [30, 60, 255], 563.0),
        ("Green on magenta", 22.0, [0, 200, 0], 623.0),
    ];
    let mut pm = tiny_skia::Pixmap::new(w, h).expect("pixmap");
    for (text, size, c, y) in lines {
        let pos = crate::icons::geo::Pos2::new(672.0 * w as f32 / 1280.0, y * scale);
        crate::letters::draw_text(&mut pm, pos, text, crate::icons::geo::Color32::from_rgb(c[0], c[1], c[2]), (size * scale).round(), false);
    }
    for (i, p) in pm.data().chunks_exact(4).enumerate() {
        let a = p[3] as u32;
        if a == 0 {
            continue;
        }
        let (x, y) = (i as u32 % w, i as u32 / w);
        let d = img.get_pixel_mut(x, y);
        for k in 0..3 {
            // Premultiplied source over the picture.
            d[k] = (p[k] as u32 + d[k] as u32 * (255 - a) / 255).min(255) as u8;
        }
    }
    img
}

/// Moving pictures for encoder tests: text scrolling, or a game-like pan over detailed colour.
#[cfg(windows)]
pub fn moving(game: bool, w: u32, h: u32, n: u32) -> Vec<RgbaImage> {
    let (sw, sh) = (w + 4 * n, h + 5 * n);
    let src = if game {
        let hash = |x: u32, y: u32| ((x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177) >> 16) as u8;
        RgbaImage::from_fn(sw, sh, |x, y| {
            let (a, b, c) = (hash(x / 24, y / 24), hash(x / 5, y / 5) / 4, hash(x, y) / 16);
            let v = |k: u8| (k / 2).saturating_add(b).saturating_add(c);
            Rgba([v(a), v(a.wrapping_mul(3)), v(a.wrapping_mul(7)), 255])
        })
    } else {
        let Some(mut pm) = tiny_skia::Pixmap::new(sw, sh) else { return Vec::new() };
        pm.fill(tiny_skia::Color::from_rgba8(30, 30, 34, 255));
        for i in 0..(sh / 24) {
            let s = format!("{i:03}  The quick brown fox jumps over the lazy dog - settings, history, upload, region {}", i * 7919);
            crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(20.0, (i * 24) as f32), &s, crate::icons::geo::Color32::from_rgb(220, 220, 220), 17.0, false);
        }
        match RgbaImage::from_raw(sw, sh, pm.take()) {
            Some(i) => i,
            None => return Vec::new(),
        }
    };
    (0..n).map(|i| image::imageops::crop_imm(&src, if game { 3 * i } else { 0 }, if game { 3 * i } else { 5 * i }, w, h).to_image()).collect()
}

/// A row of the picture by its "design" position (0–720).
#[cfg(any(windows, test))]
fn row(h: u32, design_y: f32) -> u32 {
    ((design_y * h as f32 / 720.0) as u32).min(h - 1)
}
/// How close a captured picture is to the original.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
pub struct Closeness {
    /// Share of pixels exactly right (0..1).
    pub exact: f64,
    /// Peak signal-to-noise ratio in dB; infinite when identical (higher = closer).
    pub psnr: f64,
    /// The largest difference of any colour channel (0..255).
    pub max_error: u8,
}

#[cfg(any(windows, test))]
pub fn closeness(original: &RgbaImage, got: &RgbaImage) -> Option<Closeness> {
    if original.dimensions() != got.dimensions() {
        return None;
    }
    let (mut same, mut sq, mut max) = (0u64, 0f64, 0u8);
    for (a, b) in original.pixels().zip(got.pixels()) {
        let mut exact = true;
        for k in 0..3 {
            let d = (a[k] as i32 - b[k] as i32).unsigned_abs() as u8;
            if d != 0 {
                exact = false;
            }
            max = max.max(d);
            sq += (d as f64) * (d as f64);
        }
        if exact {
            same += 1;
        }
    }
    let n = (original.width() * original.height()) as f64;
    let mse = sq / (n * 3.0);
    let psnr = if mse == 0.0 { f64::INFINITY } else { 10.0 * (255.0f64 * 255.0 / mse).log10() };
    Some(Closeness { exact: same as f64 / n, psnr, max_error: max })
}

/// Colour grading: whether a capture kept the picture's colours, tones and gradients.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
pub struct ColourCheck {
    /// Average colour difference over the whole picture (CIE ΔE 1976): under 1 can't be seen,
    /// 1–2 only side by side, above 5 is obvious.
    pub mean_de: f64,
    pub max_de: f64,
    /// The grey ramp: the largest brightness difference anywhere along it (0–255 steps).
    pub tone_error: f64,
    /// The darkest and brightest grey kept (originally 0 and 255): crushed blacks or clipped whites.
    pub black: u8,
    pub white: u8,
    /// Tint of the greys (how far from neutral, in Lab units; under 1 is neutral).
    pub cast: f64,
    /// Colourfulness against the original (100 % = same).
    pub saturation: f64,
    /// Distinct steps left in the red, green, blue and grey ramps (originally 256 each): fewer = banding.
    pub levels: [usize; 4],
}

/// Like `colour_check` but for any part of the picture (a video may be a few pixels smaller):
/// only the colour difference is meaningful then, so the rest is filled from it where possible.
#[cfg(windows)]
pub fn colour_check_any(original: &RgbaImage, got: &RgbaImage) -> Option<ColourCheck> {
    if original.dimensions() == got.dimensions() {
        if let Some(c) = colour_check(original, got) {
            return Some(c);
        }
    }
    None
}

/// sRGB (0–255) to CIE Lab (D65).
#[cfg(any(windows, test))]
fn lab(p: &Rgba<u8>) -> [f64; 3] {
    let lin = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(p[0]), lin(p[1]), lin(p[2]));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

#[cfg(any(windows, test))]
pub fn colour_check(original: &RgbaImage, got: &RgbaImage) -> Option<ColourCheck> {
    if original.dimensions() != got.dimensions() {
        return None;
    }
    let (w, h) = original.dimensions();
    // Colour difference everywhere.
    let (mut sum, mut max, mut n) = (0.0f64, 0.0f64, 0u64);
    for (a, b) in original.pixels().zip(got.pixels()) {
        let (la, lb) = (lab(a), lab(b));
        let d = ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt();
        sum += d;
        max = max.max(d);
        n += 1;
    }
    // The grey ramp (rows 120–159; its middle row).
    let gy = row(h, 140.0);
    let grey = |img: &RgbaImage, x: u32| {
        let p = img.get_pixel(x, gy);
        (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0
    };
    let tone_error = (0..w).map(|x| (grey(original, x) - grey(got, x)).abs()).fold(0.0, f64::max);
    let (mut black, mut white) = (255u8, 0u8);
    let (mut ca, mut cb) = (0.0, 0.0);
    for x in 0..w {
        let p = got.get_pixel(x, gy);
        let v = ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8;
        black = black.min(v);
        white = white.max(v);
        let l = lab(p);
        ca += l[1];
        cb += l[2];
    }
    let cast = ((ca / w as f64).powi(2) + (cb / w as f64).powi(2)).sqrt();
    // Colourfulness over the colour bars and the photo-like area.
    let chroma = |img: &RgbaImage| {
        let mut s = 0.0;
        let mut k = 0.0;
        for y in (row(h, 160.0)..row(h, 240.0)).chain(row(h, 400.0)..h).step_by(2) {
            let xs = if y < row(h, 240.0) { 0..w } else { 0..w / 2 };
            for x in xs.step_by(2) {
                let l = lab(img.get_pixel(x, y));
                s += (l[1] * l[1] + l[2] * l[2]).sqrt();
                k += 1.0;
            }
        }
        s / k
    };
    let saturation = chroma(got) / chroma(original).max(1e-9) * 100.0;
    // Steps left in each ramp (red in red, green in green, blue in blue, grey's average).
    let steps = |y: u32, ch: usize| {
        let mut seen = [false; 256];
        for x in 0..w {
            let p = got.get_pixel(x, y);
            let v = if ch == 3 { ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as usize } else { p[ch] as usize };
            seen[v] = true;
        }
        seen.iter().filter(|s| **s).count()
    };
    Some(ColourCheck {
        mean_de: sum / n as f64,
        max_de: max,
        tone_error,
        black,
        white,
        cast,
        saturation,
        levels: [steps(row(h, 20.0), 0), steps(row(h, 60.0), 1), steps(row(h, 100.0), 2), steps(row(h, 140.0), 3)],
    })
}

/// Whether a picture file says which colours it means (a colour profile), so colour-managed
/// apps show it right. Without one, apps assume sRGB, which is what screens show anyway.
#[cfg(any(windows, test))]
pub fn colour_tag(bytes: &[u8]) -> String {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut tags = Vec::new();
        let mut i = 8;
        while i + 8 <= bytes.len() {
            let len = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
            let kind = &bytes[i + 4..i + 8];
            match kind {
                b"sRGB" => tags.push("sRGB"),
                b"iCCP" => tags.push("ICC profile"),
                b"gAMA" => tags.push("gamma"),
                b"cHRM" => tags.push("primaries"),
                b"IDAT" | b"IEND" => break,
                _ => {}
            }
            i += 12 + len;
        }
        if tags.is_empty() { "no profile (shown as sRGB)".into() } else { tags.join(" + ") }
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        if bytes.windows(12).take(65_536).any(|w| w == b"ICC_PROFILE\0") { "ICC profile".into() } else { "no profile (shown as sRGB)".into() }
    } else {
        "no profile (shown as sRGB)".into()
    }
}

/// Where the differences are: black where exact, brighter where further off (×8).
pub fn difference_picture(original: &RgbaImage, got: &RgbaImage) -> RgbaImage {
    RgbaImage::from_fn(original.width(), original.height(), |x, y| {
        let (a, b) = (original.get_pixel(x, y), got.get_pixel(x, y));
        let d = |k: usize| ((a[k] as i32 - b[k] as i32).unsigned_abs() * 8).min(255) as u8;
        Rgba([d(0), d(1), d(2), 255])
    })
}

/// The test picture on screen at its exact size, in a borderless window that stays on top and
/// never takes focus. Closed when dropped.
#[cfg(windows)]
pub struct Shown {
    hwnd: isize,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Where the picture is on the screen.
    pub at: Rect,
    /// The monitor the test fills.
    pub monitor: Rect,
}

/// The plain colour around the picture (the picture's own background).
pub const BACKGROUND: [u8; 3] = [24, 24, 28];

/// The person closed the test picture (or it timed out) before the test was done.
#[cfg(windows)]
pub static STOPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The test picture never stays on screen longer than this.
#[cfg(windows)]
pub const MAX_ON_SCREEN_MS: u32 = 15_000;

#[cfg(windows)]
static PIXELS: crate::locks::Mutex<Option<(Vec<u8>, i32, i32)>> = crate::locks::Mutex::new(None);

/// Fill the monitor under the pointer with the picture (made at that monitor's size, see
/// `make_sized`), in a window that comes to the front, so a capture of the active window or the
/// monitor holds nothing but the test. The pointer is hidden while it's over the window, so no
/// capture can include it.
#[cfg(windows)]
pub fn show(img: &RgbaImage) -> Option<Shown> {
    let mon = crate::capture::cursor_monitor();
    if (img.width() as i32, img.height() as i32) != (mon.w, mon.h) {
        return None;
    }
    STOPPED.store(false, std::sync::atomic::Ordering::SeqCst);
    let bgra: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
    if let Ok(mut px) = PIXELS.lock() {
        *px = Some((bgra, mon.w, mon.h));
    }
    let (tx, rx) = std::sync::mpsc::channel::<isize>();
    let thread = std::thread::Builder::new()
        .name("test-picture".into())
        .spawn(move || unsafe { window_thread(mon, tx) })
        .ok()?;
    let hwnd = rx.recv_timeout(std::time::Duration::from_secs(5)).ok()?;
    if hwnd == 0 {
        return None;
    }
    // Let Windows put it on screen (and hide the pointer) before anything is captured.
    std::thread::sleep(std::time::Duration::from_millis(600));
    Some(Shown { hwnd, thread: Some(thread), at: mon, monitor: mon })
}

/// The test window (to capture just it).
#[cfg(windows)]
impl Shown {
    pub fn window(&self) -> isize {
        self.hwnd
    }
}

/// The monitor the test would fill (the one under the pointer).
#[cfg(windows)]
pub fn screen_size() -> (u32, u32) {
    let m = crate::capture::cursor_monitor();
    (m.w.max(1) as u32, m.h.max(1) as u32)
}
#[cfg(windows)]
unsafe fn window_thread(at: Rect, tx: std::sync::mpsc::Sender<isize>) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // Real pixels: no scaling by Windows, whatever the display scale is.
    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let class: Vec<u16> = "SharecrabTestPicture\0".encode_utf16().collect();
    let hinst = GetModuleHandleW(std::ptr::null());
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(proc_),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc);
    let title: Vec<u16> = "Sharecrab test picture\0".encode_utf16().collect();
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        at.x,
        at.y,
        at.w,
        at.h,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinst,
        std::ptr::null(),
    );
    if !hwnd.is_null() {
        // Closes itself whatever happens.
        SetTimer(hwnd, 1, MAX_ON_SCREEN_MS, None);
        // In front, so "capture the active window" takes this window.
        SetForegroundWindow(hwnd);
        // Nudge the pointer where it is, so the window hides it (WM_SETCURSOR) right away.
        let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        if windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) != 0 {
            windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(p.x, p.y);
        }
    }
    let _ = tx.send(hwnd as isize);
    if hwnd.is_null() {
        return;
    }
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

#[cfg(windows)]
unsafe extern "system" fn proc_(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, wp: usize, lp: isize) -> isize {
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            if let Ok(px) = PIXELS.lock() {
                if let Some((bits, w, h)) = px.as_ref() {
                    let mut bmi: BITMAPINFO = std::mem::zeroed();
                    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    bmi.bmiHeader.biWidth = *w;
                    bmi.bmiHeader.biHeight = -*h;
                    bmi.bmiHeader.biPlanes = 1;
                    bmi.bmiHeader.biBitCount = 32;
                    bmi.bmiHeader.biCompression = BI_RGB as _;
                    SetDIBitsToDevice(dc, 0, 0, *w as u32, *h as u32, 0, 0, 0, *h as u32, bits.as_ptr() as _, &bmi, DIB_RGB_COLORS);
                }
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        // Never in the way: any key or click closes it at once (the test then skips what's left).
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            STOPPED.store(true, std::sync::atomic::Ordering::SeqCst);
            DestroyWindow(hwnd);
            0
        }
        WM_TIMER => {
            STOPPED.store(true, std::sync::atomic::Ordering::SeqCst);
            DestroyWindow(hwnd);
            0
        }
        // No pointer over the test: captures that include the pointer have nothing to add.
        WM_SETCURSOR => {
            SetCursor(std::ptr::null_mut());
            1
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(windows)]
impl Drop for Shown {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
            PostMessageW(self.hwnd as _, WM_CLOSE, 0, 0);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_is_the_same_every_time() {
        let a = make();
        let b = make();
        assert_eq!(a.as_raw(), b.as_raw());
        assert_eq!(a.dimensions(), (W, H));
        // Any size keeps all 256 steps in the gradients.
        let big = make_sized(2560, 1440);
        assert_eq!(colour_check(&big, &big).unwrap().levels, [256, 256, 256, 256]);
        // It has text: some pixels in the text area are bright.
        assert!((672..1200).any(|x| a.get_pixel(x, 420)[0] > 150));
    }

    #[test]
    fn closeness_measures() {
        let a = make();
        let c = closeness(&a, &a).unwrap();
        assert_eq!(c.exact, 1.0);
        assert!(c.psnr.is_infinite());
        let mut b = a.clone();
        b.get_pixel_mut(0, 0)[0] ^= 0x10;
        let c = closeness(&a, &b).unwrap();
        assert!(c.exact < 1.0 && c.psnr > 60.0 && c.max_error == 16);
    }

    /// The colour check sees nothing wrong in an exact copy, and notices JPEG and a tint.
    #[test]
    fn colour_check_notices_changes() {
        let a = make();
        let c = colour_check(&a, &a).unwrap();
        assert!(c.mean_de == 0.0 && c.tone_error == 0.0 && c.black == 0 && c.white == 255);
        assert!(c.cast < 1.0 && (c.saturation - 100.0).abs() < 0.01 && c.levels == [256, 256, 256, 256]);
        // A blue tint and washed-out blacks.
        let tinted = RgbaImage::from_fn(W, H, |x, y| {
            let p = a.get_pixel(x, y);
            Rgba([p[0] / 2 + 20, p[1] / 2 + 20, (p[2] / 2 + 40).min(255), 255])
        });
        let t = colour_check(&a, &tinted).unwrap();
        assert!(t.mean_de > 5.0 && t.black >= 20 && t.cast > 1.0 && t.saturation < 90.0 && t.levels[3] < 256);
        // JPEG: small but real differences.
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 90)
            .encode_image(&image::DynamicImage::ImageRgba8(a.clone()).to_rgb8())
            .unwrap();
        let back = image::load_from_memory(&jpg).unwrap().to_rgba8();
        let j = colour_check(&a, &back).unwrap();
        eprintln!("JPEG 90: mean dE {:.2}, max {:.1}, levels {:?}", j.mean_de, j.max_de, j.levels);
        assert!(j.mean_de > 0.1);
        assert_eq!(colour_tag(&jpg), "no profile (shown as sRGB)");
    }

    /// Shown on screen and captured by Sharecrab, every pixel comes back exactly. It fills the
    /// screen for about a second, so it only runs when asked for (cargo test -- --ignored).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn shown_and_captured_exactly() {
        let (w, h) = screen_size();
        let img = make_sized(w, h);
        let Some(shown) = show(&img) else { return };
        let got = crate::capture::grab(shown.at, false).unwrap();
        drop(shown);
        let c = closeness(&img, &got).unwrap();
        eprintln!("exact {:.4} %, psnr {}", c.exact * 100.0, c.psnr);
        assert!(c.exact > 0.999, "only {:.2} % exact", c.exact * 100.0);
    }
}
