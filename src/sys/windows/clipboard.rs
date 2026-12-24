//! Putting things on the clipboard. Pictures have their own way (`tasks::copy_image_with`).

use std::path::Path;

pub fn text(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| e.to_string())
}

/// The file itself, ready to paste into a folder.
pub fn file(file: &Path) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set().file_list(&[file])).map_err(|e| e.to_string())
}
