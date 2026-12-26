//! Putting things on the clipboard. Pictures have their own way (`tasks::copy_image_with`).

use std::path::Path;

pub fn text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
}

/// (Windows has one way for all: `text`.)
pub fn text_of_window(_: &str, _: &mut gpui::App) -> bool {
    false
}

/// The files themselves, ready to paste into a folder.
pub fn files(files: &[&Path]) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set().file_list(files)).map_err(|e| e.to_string())
}
