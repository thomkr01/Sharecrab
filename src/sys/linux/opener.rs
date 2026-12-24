//! Opening files, folders and links with the person's own programs.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// (In the background: the desktop can take a moment to start a program.)
pub fn open(target: &OsStr) {
    let target = target.to_owned();
    std::thread::spawn(move || {
        if let Err(e) = sharecrab_linux::open::open(&target) {
            crate::applog::line(&format!("Error: couldn't open it: {e:#}"));
            crate::tasks::not_opened(&target);
        }
    });
}

pub fn show_in_folder(p: &Path) {
    let p = p.to_owned();
    std::thread::spawn(move || {
        if let Err(e) = sharecrab_linux::open::show_in_folder(&p) {
            crate::applog::line(&format!("Error: couldn't show it in its folder: {e:#}"));
            crate::tasks::not_opened(p.as_os_str());
        }
    });
}

/// What the desktop said last: the menus want to know it for each frame.
static PRINTS: AtomicBool = AtomicBool::new(false);

/// Whether the desktop has a print window.
pub fn can_print() -> bool {
    PRINTS.load(Ordering::Relaxed)
}

/// Asks the desktop for it. Like its hotkeys, that part can come later than Sharecrab after sign-in.
pub fn look_for_print() {
    PRINTS.store(sharecrab_linux::print::can() == sharecrab_linux::Can::Yes, Ordering::Relaxed);
}

/// Print a picture through the desktop's print window. That window closes when
/// Sharecrab ends, so Exit and an update wait for it, as for other work.
pub fn print(file: &Path, picture: &image::RgbaImage, failed: impl FnOnce(String) + Send + 'static) {
    let title = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let picture = picture.clone();
    crate::tasks::spawn(move || {
        if let Err(e) = sharecrab_linux::print::picture(&title, &picture) {
            crate::applog::line(&format!("Error: couldn't print: {e:#}"));
            failed("Couldn't print the picture.".into());
        }
    });
}
