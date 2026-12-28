//! Pick a region on the live screen: a dim, see-through
//! layer over every monitor with the picked area clear, so videos, games and anything moving stay
//! visible and keep running while picking. Nothing is frozen: the picture is taken once the layer
//! is gone, so it shows the screen at the moment the area was picked.

use crate::capture::Rect;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How dark the layer is (black at this alpha).
const DIM: u8 = 110;
/// The picked area: clear to the eye, but the layer still takes the mouse there (alpha 0 wouldn't).
const CLEAR: u8 = 1;
/// The accent colour as B, G, R, A.
pub fn accent() -> [u8; 4] {
    let c = crate::icons::screen_accent();
    [c.b(), c.g(), c.r(), 0xFF]
}

/// The screen the pointer is on, with text and sizes in that screen's scale. Everything is in the
/// picker's own coordinates.
pub struct Look {
    screens: Vec<(Rect, u32)>,
    pub screen: Rect,
    dpi: i32,
    pub font: HFONT,
}

impl Look {
    /// For a picker over `area`, with the screens as they are now.
    pub fn new(area: Rect, pointer: (i32, i32)) -> Look {
        Look::on(crate::capture::monitor_list().into_iter().map(|(s, dpi)| (Rect { x: s.x - area.x, y: s.y - area.y, ..s }, dpi)).collect(), pointer)
    }

    pub fn on(screens: Vec<(Rect, u32)>, pointer: (i32, i32)) -> Look {
        let mut look = Look { screens, screen: Rect { x: 0, y: 0, w: 0, h: 0 }, dpi: 0, font: null_mut() };
        look.at(pointer);
        look
    }

    /// The pointer is here now.
    pub fn at(&mut self, (x, y): (i32, i32)) {
        let Some(&(screen, dpi)) = self.screens.iter().find(|(s, _)| s.contains(x, y)).or(self.screens.first().filter(|_| self.dpi == 0)) else { return };
        self.screen = screen;
        if self.dpi != dpi as i32 {
            self.dpi = dpi as i32;
            unsafe {
                DeleteObject(self.font as _);
                self.font = CreateFontW(-self.px(15), 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, wide("Segoe UI").as_ptr());
            }
        }
    }

    /// A size meant for 100 % in this screen's pixels.
    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }

    /// Where an area's label of this size goes: above it, else below it, else in it.
    pub fn label_at(&self, area: Rect, (w, h): (i32, i32)) -> (i32, i32) {
        let (s, gap) = (self.screen, self.px(4));
        let (above, below) = (area.y - gap - h, area.y + area.h + gap);
        let y = if above >= s.y {
            above
        } else if below + h <= s.y + s.h {
            below
        } else {
            area.y.max(s.y) + gap
        };
        (area.x.min(s.x + s.w - w).max(s.x), y)
    }

    /// The help: at the top of the screen, in the middle.
    pub fn hint_at(&self, (w, _): (i32, i32)) -> (i32, i32) {
        (self.screen.x + ((self.screen.w - w) / 2).max(0), self.screen.y + self.px(16))
    }

    /// Where something of this size goes beside the pointer: right of it and below it where the screen
    /// has the room.
    pub fn beside(&self, (x, y): (i32, i32), (w, h): (i32, i32)) -> (i32, i32) {
        let (s, gap) = (self.screen, self.px(20));
        let side = |at: i32, size: i32, end: i32| if at + gap + size > end { at - gap - size } else { at + gap };
        (side(x, w, s.x + s.w), side(y, h, s.y + s.h))
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.font as _) };
    }
}

/// Between the parts of a help line.
pub const HINT_GAP: &str = "  \u{00B7}  ";

/// The help both pickers show. `scrolls`: turning the wheel takes a scrolling capture.
pub fn hint(scrolls: bool) -> String {
    format!(" {} ", crate::overlays::picker_hint(scrolls, true, None).join(HINT_GAP))
}

/// The help for a screen that is too narrow for all of it.
pub const SHORT_HINT: &str = " Esc = cancel ";

/// In a key message's lparam: the key was down before.
pub const REPEATED: isize = 1 << 30;

/// An arrow key moves the pointer by a pixel, with Shift by ten. False: it's another key.
pub unsafe fn move_pointer(key: u16) -> bool {
    let step = if GetKeyState(VK_SHIFT as i32) < 0 { 10 } else { 1 };
    let (x, y) = match key {
        VK_LEFT => (-step, 0),
        VK_RIGHT => (step, 0),
        VK_UP => (0, -step),
        VK_DOWN => (0, step),
        _ => return false,
    };
    let mut p = POINT { x: 0, y: 0 };
    if GetCursorPos(&mut p) != 0 {
        SetCursorPos(p.x + x, p.y + y);
    }
    true
}

/// Watches for another program coming to the front while an area is picked: the picker then closes, as
/// it would stay on top of that program without the keyboard.
pub struct Front {
    seen: isize,
    since: std::time::Instant,
    settled: bool,
}

impl Front {
    /// How long the front may still change hands by itself: open menus and Start close as the picker opens.
    const SETTLES: std::time::Duration = std::time::Duration::from_millis(500);
    const TIMER: usize = 1;

    /// For a picker that has just opened: it looks ten times a second.
    pub unsafe fn watch(picker: HWND) -> Front {
        SetTimer(picker, Self::TIMER, 100, None);
        LEFT.with(|l| l.set(false));
        Front { seen: GetForegroundWindow() as isize, since: std::time::Instant::now(), settled: false }
    }

    pub fn left(&mut self) -> bool {
        let (window, mut pid) = (unsafe { GetForegroundWindow() }, 0);
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        // (What came to the front before the first look after that time still doesn't count.)
        let left = self.now(window as isize, pid == std::process::id()) && self.settled;
        self.settled = self.since.elapsed() > Self::SETTLES;
        if left {
            LEFT.with(|l| l.set(true));
        }
        left
    }

    /// Another program's window is in front, and wasn't before. (A window that was there all along
    /// doesn't count: Windows can refuse a picker the front.)
    fn now(&mut self, window: isize, ours: bool) -> bool {
        window != 0 && std::mem::replace(&mut self.seen, window) != window && !ours
    }
}

/// Whether the last pick ended because another program came to the front.
pub fn take_left() -> bool {
    LEFT.with(|l| l.take())
}

struct Pick {
    w: i32,
    h: i32,
    origin: Rect,
    windows: Vec<Rect>,
    mem: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    look: Look,
    start: Option<(i32, i32)>,
    /// The right button went down in the picker.
    right_down: bool,
    cursor: (i32, i32),
    /// What the last drawing changed, to put the plain layer back there.
    drawn: Vec<RECT>,
    result: Option<Rect>,
    done: bool,
    front: Option<Front>,
}

thread_local! {
    static LEFT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PICK: RefCell<Option<Pick>> = const { RefCell::new(None) };
    /// The wheel turned while dragging: the turn (a scrolling capture of the area follows).
    static SCROLL: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Whether the last pick ended with the wheel (and its turn).
pub fn take_scroll() -> Option<i32> {
    SCROLL.with(|s| s.take())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Let the person drag an area on the live screen (or click a window); screen coordinates.
/// `origin` is the whole virtual screen; `windows` the windows a click can take, front first.
pub unsafe fn pick(origin: Rect, windows: Vec<Rect>) -> Option<Rect> {
    let hinst = GetModuleHandleW(null());
    let class = wide("SharecrabLivePick");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: class.as_ptr(), hCursor: LoadCursorW(null_mut(), IDC_CROSS), ..std::mem::zeroed() };
    RegisterClassW(&wc);
    SCROLL.with(|s| s.set(None));
    crate::capture::clicked(None);
    if !begin(origin, windows) {
        return None;
    }
    let (w, h) = (origin.w, origin.h);
    let title = wide("Select a region");
    let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_POPUP, origin.x, origin.y, w, h, null_mut(), null_mut(), hinst, null());
    if !hwnd.is_null() {
        redraw(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let front = Front::watch(hwnd);
        PICK.with(|p| p.borrow_mut().as_mut().map(|st| st.front = Some(front)));
        let mut msg: MSG = std::mem::zeroed();
        loop {
            if PICK.with(|p| p.borrow().as_ref().map(|x| x.done).unwrap_or(true)) {
                break;
            }
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                PostQuitMessage(0);
                break;
            }
            if msg.hwnd.is_null() || msg.message == WM_HOTKEY {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        DestroyWindow(hwnd);
    }
    let st = end()?;
    st.result.map(|r| Rect { x: r.x + origin.x, y: r.y + origin.y, w: r.w, h: r.h })
}

/// Make the layer's picture and the picking state (no window yet).
unsafe fn begin(origin: Rect, windows: Vec<Rect>) -> bool {
    let (w, h) = (origin.w, origin.h);
    let screen = GetDC(null_mut());
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
    let mut bits: *mut core::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), screen);
    if bmp.is_null() || bits.is_null() {
        return false;
    }
    let mem = CreateCompatibleDC(null_mut());
    let old = SelectObject(mem, bmp as _);
    // The plain layer everywhere.
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
    px.fill(u32::from_le_bytes([0, 0, 0, DIM]));
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let cursor = (pt.x - origin.x, pt.y - origin.y);
    PICK.with(|p| {
        *p.borrow_mut() = Some(Pick {
            w,
            h,
            origin,
            windows,
            mem,
            bmp,
            old,
            bits: bits as *mut u8,
            look: Look::new(origin, cursor),
            start: None,
            right_down: false,
            cursor,
            drawn: Vec::new(),
            result: None,
            done: false,
            front: None,
        })
    });
    true
}

/// Free the layer's picture; the state as it ended.
unsafe fn end() -> Option<Pick> {
    let st = PICK.with(|p| p.borrow_mut().take())?;
    SelectObject(st.mem, st.old);
    DeleteObject(st.bmp as _);
    DeleteDC(st.mem);
    Some(st)
}

/// The area picked so far (client coordinates): the drag, else the window under the pointer.
fn selection(st: &Pick) -> Option<Rect> {
    if let Some((sx, sy)) = st.start {
        let (cx, cy) = st.cursor;
        let x = sx.min(cx).clamp(0, st.w);
        let y = sy.min(cy).clamp(0, st.h);
        let x2 = (sx.max(cx) + 1).clamp(0, st.w);
        let y2 = (sy.max(cy) + 1).clamp(0, st.h);
        return Some(Rect { x, y, w: x2 - x, h: y2 - y });
    }
    hover(st)
}

fn hover(st: &Pick) -> Option<Rect> {
    let (cx, cy) = (st.cursor.0 + st.origin.x, st.cursor.1 + st.origin.y);
    st.windows
        .iter()
        .find(|w| w.contains(cx, cy))
        .and_then(|w| w.intersect(&st.origin))
        .map(|w| Rect { x: w.x - st.origin.x, y: w.y - st.origin.y, w: w.w, h: w.h })
}

/// Fill part of the layer with one premultiplied colour.
unsafe fn fill(st: &Pick, r: RECT, c: [u8; 4]) {
    let (l, t, rr, b) = (r.left.max(0), r.top.max(0), r.right.min(st.w), r.bottom.min(st.h));
    if l >= rr || t >= b {
        return;
    }
    let v = u32::from_le_bytes(c);
    let px = std::slice::from_raw_parts_mut(st.bits as *mut u32, (st.w * st.h) as usize);
    for y in t..b {
        px[(y * st.w + l) as usize..(y * st.w + rr) as usize].fill(v);
    }
}

/// A label: dark box with white text, solid, put where `at` says for its size. Returns the box.
unsafe fn label(st: &Pick, text: &str, at: impl FnOnce((i32, i32)) -> (i32, i32)) -> RECT {
    let t: Vec<u16> = text.encode_utf16().collect();
    let of = SelectObject(st.mem, st.look.font as _);
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(st.mem, t.as_ptr(), t.len() as i32, &mut size);
    let (w, h) = (size.cx + st.look.px(8), size.cy + st.look.px(6));
    let (x, y) = at((w, h));
    let r = RECT { left: x, top: y, right: x + w, bottom: y + h };
    fill(st, r, [0x28, 0x26, 0x26, 0xFF]);
    SetBkMode(st.mem, TRANSPARENT as _);
    SetTextColor(st.mem, 0x00FFFFFF);
    let mut tr = r;
    DrawTextW(st.mem, t.as_ptr(), t.len() as i32, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(st.mem, of);
    GdiFlush();
    // GDI leaves the alpha at 0: the box is solid.
    let px = std::slice::from_raw_parts_mut(st.bits, (st.w * st.h * 4) as usize);
    for yy in r.top.max(0)..r.bottom.min(st.h) {
        for xx in r.left.max(0)..r.right.min(st.w) {
            px[((yy * st.w + xx) * 4 + 3) as usize] = 0xFF;
        }
    }
    r
}

unsafe fn redraw(hwnd: HWND) {
    draw();
    PICK.with(|p| {
        let b = p.borrow();
        let Some(st) = b.as_ref() else { return };
        let screen = GetDC(null_mut());
        let size = SIZE { cx: st.w, cy: st.h };
        let at = POINT { x: st.origin.x, y: st.origin.y };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, screen, &at, &size, st.mem, &src, 0, &blend, ULW_ALPHA);
        ReleaseDC(null_mut(), screen);
    });
}

/// Draw the layer: dim everywhere, the picked area clear with its frame and size, the help.
unsafe fn draw() {
    PICK.with(|p| {
        let mut b = p.borrow_mut();
        let Some(st) = b.as_mut() else { return };
        // Back to the plain layer where the last drawing was.
        for r in std::mem::take(&mut st.drawn) {
            fill(st, r, [0, 0, 0, DIM]);
        }
        st.look.at(st.cursor);
        let mut drawn = Vec::new();
        if let Some(s) = selection(st) {
            let outer = RECT { left: s.x - 2, top: s.y - 2, right: s.x + s.w + 2, bottom: s.y + s.h + 2 };
            fill(st, outer, accent());
            fill(st, RECT { left: s.x, top: s.y, right: s.x + s.w, bottom: s.y + s.h }, [0, 0, 0, CLEAR]);
            drawn.push(outer);
        }
        if st.start.is_none() {
            // Crosshair through the pointer.
            let (cx, cy) = st.cursor;
            let line = [0xA0, 0xA0, 0xA0, 0xA0];
            let hl = RECT { left: 0, top: cy, right: st.w, bottom: cy + 1 };
            let vl = RECT { left: cx, top: 0, right: cx + 1, bottom: st.h };
            fill(st, hl, line);
            fill(st, vl, line);
            drawn.push(hl);
            drawn.push(vl);
        }
        let at = |size| st.look.hint_at(size);
        let mut help = label(st, &hint(true), at);
        if help.right - help.left > st.look.screen.w {
            fill(st, help, [0, 0, 0, DIM]);
            help = label(st, SHORT_HINT, at);
        }
        drawn.push(help);
        // (Over the help: the area can be under it.)
        if let Some(s) = selection(st) {
            let text = format!(" X: {} Y: {} W: {} H: {} ", s.x + st.origin.x, s.y + st.origin.y, s.w, s.h);
            drawn.push(label(st, &text, |size| st.look.label_at(s, size)));
        }
        st.drawn = drawn;
    });
}

fn cancel_or_reset() {
    PICK.with(|p| {
        if let Some(st) = p.borrow_mut().as_mut() {
            if st.start.is_some() {
                st.start = None;
            } else {
                st.result = None;
                st.done = true;
            }
        }
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    crate::sys::asked(|| does(hwnd, msg, wp, lp)).unwrap_or_else(|| {
        // (The picker goes, instead of staying over the screen.)
        PICK.with(|p| _ = p.try_borrow_mut().map(|mut p| p.as_mut().map(|st| st.done = true)));
        DefWindowProcW(hwnd, msg, wp, lp)
    })
}

unsafe fn does(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    let with = |f: &mut dyn FnMut(&mut Pick)| PICK.with(|p| p.borrow_mut().as_mut().map(|st| f(st)));
    match msg {
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
            1
        }
        WM_MOUSEMOVE => {
            let moved = PICK.with(|p| {
                p.borrow_mut().as_mut().is_some_and(|st| {
                    let m = st.cursor != (x, y);
                    st.cursor = (x, y);
                    m
                })
            });
            if moved {
                redraw(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            with(&mut |st| {
                st.start = Some((x, y));
                st.cursor = (x, y);
            });
            redraw(hwnd);
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            with(&mut |st| {
                // (Without a press here it isn't a click: the button was down when the picker opened,
                // or Esc has ended the drag.)
                let Some((sx, sy)) = st.start else { return };
                st.cursor = (x, y);
                let dragged = (sx - x).abs() > 3 || (sy - y).abs() > 3;
                let sel = if dragged {
                    selection(st)
                } else {
                    st.start = None;
                    crate::capture::clicked(Some((x + st.origin.x, y + st.origin.y)));
                    hover(st).or(Some(Rect { x: 0, y: 0, w: st.w, h: st.h }))
                };
                match sel.filter(|s| s.w > 0 && s.h > 0) {
                    Some(s) => {
                        st.result = Some(s);
                        st.done = true;
                    }
                    None => st.start = None,
                }
            });
            redraw(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            // Holding the button over an area and turning the wheel: a scrolling capture of it.
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16 as i32;
            with(&mut |st| {
                if st.start.is_some() {
                    if let Some(s) = selection(st).filter(|s| s.w >= 16 && s.h >= 16) {
                        st.result = Some(s);
                        st.done = true;
                        SCROLL.with(|c| c.set(Some(delta)));
                    }
                }
            });
            0
        }
        WM_RBUTTONDOWN => {
            with(&mut |st| st.right_down = true);
            0
        }
        WM_RBUTTONUP => {
            if PICK.with(|p| p.borrow_mut().as_mut().is_some_and(|st| std::mem::take(&mut st.right_down))) {
                cancel_or_reset();
                redraw(hwnd);
            }
            0
        }
        WM_TIMER => {
            with(&mut |st| {
                if st.front.as_mut().is_some_and(|f| f.left()) {
                    st.result = None;
                    st.done = true;
                }
            });
            0
        }
        // Alt+F4, or a screen came, went or changed its size: called off. (The window goes once the
        // picking has ended.)
        WM_CLOSE | WM_DISPLAYCHANGE => {
            if msg == WM_DISPLAYCHANGE {
                crate::native::screen_changed();
            }
            with(&mut |st| {
                st.result = None;
                st.done = true;
            });
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                // (Held, it is still one step back.)
                if lp & REPEATED != 0 {
                    return 0;
                }
                cancel_or_reset();
                redraw(hwnd);
            } else if wp as u16 == VK_RETURN || wp as u16 == VK_F {
                // Still down from the hotkey that opened the picker: not meant for it.
                if lp & REPEATED != 0 {
                    return 0;
                }
                with(&mut |st| {
                    st.result = Some(if wp as u16 == VK_F { st.look.screen } else { Rect { x: 0, y: 0, w: st.w, h: st.h } });
                    st.done = true;
                });
            } else {
                move_pointer(wp as u16);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layer drawn off screen (no window): dim around, clear inside the dragged area with an
    /// accent frame, and back to plain dim where the last drawing was once the area moves.
    #[test]
    fn layer_drawing() {
        unsafe {
            let origin = Rect { x: 0, y: 0, w: 900, h: 600 };
            assert!(begin(origin, Vec::new()));
            let px = |x: i32, y: i32| PICK.with(|p| {
                let b = p.borrow();
                let st = b.as_ref().unwrap();
                let i = ((y * st.w + x) * 4) as usize;
                let s = std::slice::from_raw_parts(st.bits, (st.w * st.h * 4) as usize);
                [s[i], s[i + 1], s[i + 2], s[i + 3]]
            });
            PICK.with(|p| {
                let mut b = p.borrow_mut();
                let st = b.as_mut().unwrap();
                st.start = Some((100, 150));
                st.cursor = (500, 450);
            });
            draw();
            assert_eq!(px(300, 300), [0, 0, 0, CLEAR], "inside is clear");
            assert_eq!(px(50, 500), [0, 0, 0, DIM], "outside is dim");
            assert_eq!(px(99, 300), accent(), "frame");
            // Save it to look at (white behind the layer).
            if let Ok(dir) = std::env::var("SHARECRAB_SHOT_DIR") {
                let mut img = image::RgbaImage::new(900, 600);
                for (x, y, p) in img.enumerate_pixels_mut() {
                    let [b, g, r, a] = px(x as i32, y as i32);
                    let k = 255 - a as u32;
                    *p = image::Rgba([(r as u32 + 255 * k / 255) as u8, (g as u32 + 255 * k / 255) as u8, (b as u32 + 255 * k / 255) as u8, 255]);
                }
                img.save(std::path::Path::new(&dir).join("livepick.png")).unwrap();
            }
            // Smaller: the old area goes back to dim.
            PICK.with(|p| p.borrow_mut().as_mut().unwrap().cursor = (200, 250));
            draw();
            assert_eq!(px(300, 300), [0, 0, 0, DIM]);
            assert_eq!(px(150, 200), [0, 0, 0, CLEAR]);
            assert!(end().is_some());
        }
    }

    /// Labels and the magnifier stay on the pointer's screen, in that screen's scale.
    #[test]
    fn each_screen_has_its_own_look() {
        let (left, right) = (Rect { x: 0, y: 0, w: 1920, h: 1080 }, Rect { x: 1920, y: 200, w: 3840, h: 2160 });
        let mut look = Look::on(vec![(left, 96), (right, 192)], (5, 5));
        let small = look.font;
        assert_eq!((look.screen, look.px(15)), (left, 15));
        // Above the area, below it, in it.
        assert_eq!(look.label_at(Rect { x: 300, y: 200, w: 400, h: 300 }, (120, 26)), (300, 170));
        assert_eq!(look.label_at(Rect { x: 1900, y: 10, w: 20, h: 300 }, (120, 26)), (1800, 314));
        assert_eq!(look.label_at(left, (120, 26)), (0, 4));
        assert_eq!(look.beside((100, 100), (150, 180)), (120, 120));
        assert_eq!(look.beside((1900, 1070), (150, 180)), (1730, 870), "not over to the other screen");
        look.at((2000, 300));
        assert_eq!((look.screen, look.px(15)), (right, 30));
        assert!(!look.font.is_null() && look.font != small);
        // The other screen begins at 200: there is no room above this one.
        assert_eq!(look.label_at(Rect { x: 1800, y: 210, w: 600, h: 300 }, (240, 52)), (1920, 518));
        assert_eq!(look.hint_at((840, 52)), (3420, 232));
        // Between the screens nothing changes.
        look.at((5, 5000));
        assert_eq!(look.screen, right);
    }

    /// F takes the screen the pointer is on, Enter everything.
    #[test]
    fn whole_screens_by_key() {
        let (one, two) = (Rect { x: 0, y: 0, w: 300, h: 400 }, Rect { x: 300, y: 0, w: 300, h: 300 });
        for (key, takes) in [(VK_F, two), (VK_RETURN, Rect { x: 0, y: 0, w: 600, h: 400 })] {
            unsafe {
                assert!(begin(Rect { x: 0, y: 0, w: 600, h: 400 }, Vec::new()));
                PICK.with(|p| p.borrow_mut().as_mut().unwrap().look = Look::on(vec![(one, 96), (two, 96)], (400, 50)));
                proc_(null_mut(), WM_KEYDOWN, key as WPARAM, 0);
                assert_eq!(end().unwrap().result, Some(takes));
            }
        }
    }

    /// Only another program that comes to the front closes the picker.
    #[test]
    fn another_program_in_front() {
        let mut f = Front { seen: 7, since: std::time::Instant::now(), settled: true };
        assert!(!f.now(7, false), "in front all along: the picker didn't get the front");
        assert!(!f.now(0, false), "nothing is, for a moment");
        assert!(!f.now(8, true), "the picker, or another window of Sharecrab");
        assert!(f.now(7, false));
        assert!(!f.now(7, false));
    }

    /// The live picker: letting go of a button that wasn't pressed in it takes nothing.
    #[test]
    fn a_click_begins_in_the_picker() {
        unsafe {
            assert!(begin(Rect { x: 0, y: 0, w: 600, h: 400 }, Vec::new()));
            proc_(null_mut(), WM_LBUTTONUP, 0, (50 << 16) | 60);
            proc_(null_mut(), WM_RBUTTONUP, 0, 0);
            assert!(!PICK.with(|p| p.borrow().as_ref().unwrap().done));
            proc_(null_mut(), WM_LBUTTONDOWN, 0, (50 << 16) | 60);
            proc_(null_mut(), WM_LBUTTONUP, 0, (50 << 16) | 60);
            assert_eq!(end().unwrap().result, Some(Rect { x: 0, y: 0, w: 600, h: 400 }));
        }
    }

    /// The live picker: the wheel while dragging ends the pick with that area and the turn.
    #[test]
    fn wheel_while_dragging() {
        unsafe {
            assert!(begin(Rect { x: 0, y: 0, w: 600, h: 400 }, Vec::new()));
            SCROLL.with(|s| s.set(None));
            PICK.with(|p| {
                let mut b = p.borrow_mut();
                let st = b.as_mut().unwrap();
                st.start = Some((50, 60));
                st.cursor = (249, 159);
            });
            proc_(null_mut(), WM_MOUSEWHEEL, ((120u16 as usize) << 16) as WPARAM, 0);
            let st = end().unwrap();
            assert_eq!((st.done, st.result), (true, Some(Rect { x: 50, y: 60, w: 200, h: 100 })));
            assert_eq!(take_scroll(), Some(120));
        }
    }
}
