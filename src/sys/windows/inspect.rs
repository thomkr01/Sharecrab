//! What Windows tells about the clipboard and about windows, for `crate::inspect`. Reading only.

use crate::inspect::Listed;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The formats on the clipboard with their sizes. Err: why it can't be read now.
pub fn formats() -> Result<Vec<(String, Option<u64>)>, String> {
    let mut formats = Vec::new();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("The clipboard is in use by another program; try again.".into());
        }
        let mut ids = Vec::new();
        let mut f = 0;
        loop {
            f = EnumClipboardFormats(f);
            if f == 0 {
                break;
            }
            ids.push(f);
        }
        for f in ids {
            // Pictures, palettes and metafiles are handles of their own, not memory: measuring them
            // as memory corrupts it. Only memory formats are asked for (and measured).
            let handle_kind = matches!(f, 2 | 9 | 14 | 0x80 | 0x82 | 0x8E);
            let h = if handle_kind { std::ptr::null_mut() } else { GetClipboardData(f) };
            let size = if h.is_null() { 0 } else { windows_sys::Win32::System::Memory::GlobalSize(h as _) };
            formats.push((format_name(f), (size > 0).then_some(size as u64)));
        }
        CloseClipboard();
    }
    Ok(formats)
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

/// The window in front.
pub fn front() -> Result<Vec<(&'static str, String)>, String> {
    window(unsafe { GetForegroundWindow() })
}

/// Everything known about one window, each fact with its name.
fn window(hwnd: HWND) -> Result<Vec<(&'static str, String)>, String> {
    let mut o = Vec::new();
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err("That window is gone.".into());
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
        o.push(("Title", text(hwnd)));
        o.push(("Class", class(hwnd)));
        o.push(("Handle", format!("0x{:X}", hwnd as usize)));
        o.push(("Program", format!("{} (process {}, thread {thread})", if info.process.is_empty() { "?" } else { &info.process }, info.pid)));
        o.push(("Place", format!("{}, {} to {}, {} ({} × {})", r.left, r.top, r.right, r.bottom, r.right - r.left, r.bottom - r.top)));
        o.push(("Inside", format!("{} × {}", c.right, c.bottom)));
        o.push(("DPI", format!("{dpi} ({}%)", dpi * 100 / 96)));
        o.push(("Style", format!("0x{style:08X}   extended 0x{ex:08X}")));
        o.push(("State", flags.iter().filter(|f| f.0).map(|f| f.1).collect::<Vec<_>>().join(", ")));
        let owner = GetWindow(hwnd, GW_OWNER);
        if !owner.is_null() {
            o.push(("Owner", format!("0x{:X} {}", owner as usize, text(owner))));
        }
        o.push(("Inner parts", children.to_string()));
    }
    Ok(o)
}

/// The windows on screen, front first.
pub fn windows() -> Vec<Listed> {
    let mut o: Vec<Listed> = Vec::new();
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> i32 {
        let o = &mut *(lp as *mut Vec<Listed>);
        if IsWindowVisible(w) == 0 || GetWindowTextLengthW(w) == 0 {
            return 1;
        }
        let mut b = [0u16; 512];
        let n = GetWindowTextW(w, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(w, &mut r);
        o.push(Listed { id: format!("0x{:X}", w as usize), program: crate::capture::window_info(w as _).process, size: (r.right - r.left, r.bottom - r.top), title: String::from_utf16_lossy(&b[..n]) });
        1
    }
    unsafe { EnumWindows(Some(each), &mut o as *mut Vec<Listed> as LPARAM) };
    o
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_window_is_gone() {
        assert!(super::window(std::ptr::null_mut()).is_err_and(|says| says.contains("gone")));
    }
}
