//! Looking at what's on the clipboard, and at windows (the window inspector). Reading only.

use std::fmt::Write as _;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The clipboard's formats with their sizes, its text, the files on it, and its picture if any.
pub fn clipboard() -> (String, Option<image::RgbaImage>) {
    let mut out = String::new();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return ("The clipboard is in use by another program; try again.".into(), None);
        }
        let mut f = 0;
        let mut formats = Vec::new();
        loop {
            f = EnumClipboardFormats(f);
            if f == 0 {
                break;
            }
            formats.push(f);
        }
        let _ = writeln!(out, "Formats on the clipboard ({}):", formats.len());
        for f in &formats {
            // Pictures, palettes and metafiles are handles of their own, not memory: measuring them
            // as memory corrupts it. Only memory formats are asked for (and measured).
            let handle_kind = matches!(*f, 2 | 9 | 14 | 0x80 | 0x82 | 0x8E);
            let h = if handle_kind { std::ptr::null_mut() } else { GetClipboardData(*f) };
            let size = if h.is_null() { 0 } else { windows_sys::Win32::System::Memory::GlobalSize(h as _) };
            let _ = writeln!(out, "  {:<34} {}", format_name(*f), if size > 0 { crate::ui::human_size(size as u64) } else { String::new() });
        }
        CloseClipboard();
    }
    let mut cb = arboard::Clipboard::new().ok();
    if let Some(t) = cb.as_mut().and_then(|c| c.get_text().ok()) {
        let shown: String = t.chars().take(20_000).collect();
        let _ = write!(out, "\nText ({} characters, {} lines):\n{shown}", t.chars().count(), t.lines().count());
        if shown.len() < t.len() {
            out.push_str("\n… (cut)");
        }
        out.push('\n');
    }
    if let Some(files) = cb.as_mut().and_then(|c| c.get().file_list().ok()) {
        let _ = writeln!(out, "\nFiles ({}):", files.len());
        for f in files {
            let _ = writeln!(out, "  {}", f.display());
        }
    }
    let img = cb.as_mut().and_then(|c| c.get_image().ok()).and_then(|i| image::RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned()));
    if let Some(i) = &img {
        let _ = writeln!(out, "\nPicture: {} × {} pixels.", i.width(), i.height());
    }
    (out, img)
}

fn format_name(f: u32) -> String {
    let known = match f {
        1 => "Text",
        2 => "Bitmap",
        3 => "Metafile picture",
        7 => "OEM text",
        8 => "Device-independent bitmap (DIB)",
        13 => "Unicode text",
        15 => "Files (drop list)",
        16 => "Locale",
        17 => "DIB version 5",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClipboardFormatNameW(f, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    if n > 0 { String::from_utf16_lossy(&buf[..n]) } else { format!("format {f}") }
}

/// Everything known about one window.
pub fn window(hwnd: HWND) -> String {
    let mut o = String::new();
    unsafe {
        if IsWindow(hwnd) == 0 {
            return "That window is gone.".into();
        }
        let text = |w: HWND| {
            let mut b = [0u16; 512];
            let n = GetWindowTextW(w, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
            String::from_utf16_lossy(&b[..n])
        };
        let class = |w: HWND| {
            let mut b = [0u16; 256];
            let n = GetClassNameW(w, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
            String::from_utf16_lossy(&b[..n])
        };
        let thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let info = crate::capture::window_info(hwnd as _);
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        let mut c: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut c);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        let mut children = 0u32;
        unsafe extern "system" fn count(_: HWND, lp: LPARAM) -> i32 {
            *(lp as *mut u32) += 1;
            1
        }
        EnumChildWindows(hwnd, Some(count), &mut children as *mut u32 as LPARAM);
        let flags = [
            (style & WS_VISIBLE != 0, "visible"),
            (IsIconic(hwnd) != 0, "minimised"),
            (IsZoomed(hwnd) != 0, "maximised"),
            (ex & WS_EX_TOPMOST != 0, "always on top"),
            (style & WS_CAPTION == WS_CAPTION, "has a title bar"),
            (ex & WS_EX_TOOLWINDOW != 0, "tool window"),
            (ex & WS_EX_LAYERED != 0, "layered (see-through)"),
            (ex & WS_EX_NOACTIVATE != 0, "never takes the focus"),
        ];
        let _ = writeln!(o, "Title:       {}", text(hwnd));
        let _ = writeln!(o, "Class:       {}", class(hwnd));
        let _ = writeln!(o, "Handle:      0x{:X}", hwnd as usize);
        let _ = writeln!(o, "Program:     {} (process {}, thread {thread})", if info.process.is_empty() { "?" } else { &info.process }, info.pid);
        let _ = writeln!(o, "Place:       {}, {} to {}, {} ({} × {})", r.left, r.top, r.right, r.bottom, r.right - r.left, r.bottom - r.top);
        let _ = writeln!(o, "Inside:      {} × {}", c.right, c.bottom);
        let _ = writeln!(o, "DPI:         {dpi} ({}%)", dpi * 100 / 96);
        let _ = writeln!(o, "Style:       0x{style:08X}   extended 0x{ex:08X}");
        let _ = writeln!(o, "State:       {}", flags.iter().filter(|f| f.0).map(|f| f.1).collect::<Vec<_>>().join(", "));
        let owner = GetWindow(hwnd, GW_OWNER);
        if !owner.is_null() {
            let _ = writeln!(o, "Owner:       0x{:X} {}", owner as usize, text(owner));
        }
        let _ = writeln!(o, "Inner parts: {children}");
    }
    o
}

/// The windows on screen, front first: title and program.
pub fn windows() -> String {
    let mut o = String::from("Windows on screen, front first:\n\n");
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> i32 {
        let o = &mut *(lp as *mut String);
        if IsWindowVisible(w) == 0 || GetWindowTextLengthW(w) == 0 {
            return 1;
        }
        let mut b = [0u16; 512];
        let n = GetWindowTextW(w, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
        let info = crate::capture::window_info(w as _);
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(w, &mut r);
        let _ = writeln!(o, "0x{:<8X} {:<22} {:>5} × {:<5} {}", w as usize, info.process.chars().take(22).collect::<String>(), r.right - r.left, r.bottom - r.top, String::from_utf16_lossy(&b[..n]));
        1
    }
    unsafe { EnumWindows(Some(each), &mut o as *mut String as LPARAM) };
    o
}

/// The window in front.
pub fn front() -> HWND {
    unsafe { GetForegroundWindow() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reports() {
        if crate::capture::no_screen("reports") {
            return;
        }
        let list = super::windows();
        assert!(list.lines().count() > 3, "{list}");
        let me = super::window(super::front());
        assert!(me.contains("Class:") || me.contains("gone"));
        assert!(super::window(std::ptr::null_mut()).contains("gone"));
        let (text, _) = super::clipboard();
        assert!(text.contains("clipboard"));
    }
}
