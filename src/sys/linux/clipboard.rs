//! Putting things on the clipboard. They stay there when Sharecrab ends.

use sharecrab_linux::{clipboard, Error};
use std::path::Path;

pub fn text(text: &str) -> Result<(), String> {
    copied(|program| clipboard::copy_text(program, text))
}

/// The file itself, ready to paste into a folder.
pub fn file(file: &Path) -> Result<(), String> {
    copied(|program| clipboard::copy_file(program, file))
}

/// The picture is a PNG file.
pub fn picture(png: &[u8]) -> Result<(), String> {
    copied(|program| clipboard::copy_picture(program, png))
}

fn copied(copy: impl FnOnce(&Path) -> Result<(), Error>) -> Result<(), String> {
    let program = super::files::own_program().map_err(|e| e.to_string())?;
    copy(&program).map_err(|e| format!("{e:#}"))
}
