//! Putting things on the clipboard. They stay there when Sharecrab ends.

use sharecrab_linux::{clipboard, Error};
use std::path::Path;

pub fn text(text: &str) -> Result<(), String> {
    copied(|program| clipboard::copy_text(program, text))
}

/// The way of a desktop that takes it only from the window in use, and only while that is there: without
/// data control and an X server, `text` has no other.
pub fn text_of_window(text: &str, cx: &mut gpui::App) -> bool {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into()));
    true
}

/// The files themselves, ready to paste into a folder.
pub fn files(files: &[&Path]) -> Result<(), String> {
    copied(|program| clipboard::copy_files(program, files))
}

/// The picture is a PNG file.
pub fn picture(png: &[u8]) -> Result<(), String> {
    copied(|program| clipboard::copy_picture(program, png))
}

fn copied(copy: impl FnOnce(&Path) -> Result<(), Error>) -> Result<(), String> {
    let program = super::files::own_program().map_err(|e| e.to_string())?;
    copy(&program).map_err(|e| format!("{e:#}"))
}
