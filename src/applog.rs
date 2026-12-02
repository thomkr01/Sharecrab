//! Sharecrab's own log, kept on this PC only, the way ShareX keeps one (Documents\ShareX\Logs,
//! ShareX-Log-YYYY-MM.txt): one file a month in Documents\Sharecrab\Logs, a line per event in
//! ShareX's form "YYYY-MM-DD HH:MM:SS.mmm - what happened". It holds how Sharecrab started (version,
//! Windows, folders, start-up time), which hotkeys it got, and what it did (captures, uploads,
//! problems). Nothing in it is ever sent anywhere; Settings can switch it off.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static OFF: AtomicBool = AtomicBool::new(false);
static FILE: Mutex<Option<(String, std::fs::File)>> = Mutex::new(None);

pub fn set_enabled(on: bool) {
    OFF.store(!on, Ordering::SeqCst);
}

pub fn folder() -> PathBuf {
    crate::settings::data_dir().join("Logs")
}

/// This month's log file.
pub fn path() -> PathBuf {
    let now = crate::naming::now().text();
    folder().join(format!("Sharecrab-Log-{}.txt", now.get(..7).unwrap_or("log")))
}

/// Add a line (with the time to the millisecond).
pub fn line(msg: &str) {
    if OFF.load(Ordering::SeqCst) || cfg!(test) {
        return;
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(0);
    let text = format!("{}.{ms:03} - {}\r\n", crate::naming::now().text(), msg.replace(['\r', '\n'], " "));
    let p = path();
    let key = p.display().to_string();
    let Ok(mut g) = FILE.lock() else { return };
    if g.as_ref().is_none_or(|(k, _)| *k != key) {
        let _ = std::fs::create_dir_all(folder());
        *g = std::fs::OpenOptions::new().create(true).append(true).open(&p).ok().map(|f| (key, f));
    }
    if let Some((_, f)) = g.as_mut() {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Windows' name and version, as the log's start says it (from the registry).
pub fn windows_version() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let get = |name: &str| -> Option<String> {
            let key: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\0".encode_utf16().collect();
            let n: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let mut buf = vec![0u16; 256];
            let mut size = (buf.len() * 2) as u32;
            let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut size) } == 0;
            ok.then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
        };
        let display = get("DisplayVersion").unwrap_or_default();
        let build = get("CurrentBuild").unwrap_or_default();
        // Windows 11 still calls itself "Windows 10" there (ShareX's log repeats that): build 22000
        // and later is Windows 11.
        let mut product = get("ProductName").unwrap_or_else(|| "Windows".into());
        if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
            product = product.replace("Windows 10", "Windows 11");
        }
        format!("{product} {display} (build {build}, {})", std::env::consts::ARCH)
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}
