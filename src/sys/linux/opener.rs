//! Opening files, folders and links with the person's own programs.

use std::ffi::OsStr;
use std::path::Path;

/// (In the background: the desktop can take a moment to start a program.)
pub fn open(target: &OsStr) {
    let target = target.to_owned();
    std::thread::spawn(move || {
        if let Err(e) = sharecrab_linux::open::open(&target) {
            crate::applog::line(&format!("Error: couldn't open it: {e:#}"));
        }
    });
}

pub fn show_in_folder(p: &Path) {
    let p = p.to_owned();
    std::thread::spawn(move || {
        if let Err(e) = sharecrab_linux::open::show_in_folder(&p) {
            crate::applog::line(&format!("Error: couldn't show it in its folder: {e:#}"));
        }
    });
}
