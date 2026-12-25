//! The fonts that Windows brings.

use std::path::PathBuf;
use std::sync::OnceLock;

fn folder() -> PathBuf {
    std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into()).join("Fonts")
}

fn font_there(file: &str) -> bool {
    folder().join(file).exists()
}

/// Arial: plain and easy to read, small text included; Segoe UI when it's missing.
pub fn text_font() -> &'static str {
    static F: OnceLock<&'static str> = OnceLock::new();
    F.get_or_init(|| if font_there("arial.ttf") { "Arial" } else { "Segoe UI" })
}

/// The font on the banner's card.
pub fn banner_font() -> &'static str {
    "Segoe UI"
}

fn read(files: [&str; 2]) -> Option<Vec<u8>> {
    files.iter().find_map(|f| std::fs::read(folder().join(f)).ok())
}

/// The file of the text's font.
pub fn text_file() -> Option<Vec<u8>> {
    read(["arial.ttf", "segoeui.ttf"])
}

/// The file of the font for what's drawn into a picture.
pub fn drawing_file() -> Option<Vec<u8>> {
    read(["segoeui.ttf", "arial.ttf"])
}

/// Where to look for signs that the text's font doesn't have, and which of a file's fonts.
pub fn other_files() -> Vec<(PathBuf, u32)> {
    const FILES: [&str; 15] = [
        "segoeui.ttf", "seguiemj.ttf", "seguisym.ttf", "msyh.ttc", "YuGothR.ttc", "malgun.ttf", "msjh.ttc", "simsun.ttc", "msgothic.ttc", "Nirmala.ttc", "Nirmala.ttf", "leelawui.ttf", "ebrima.ttf",
        "gadugi.ttf", "seguihis.ttf",
    ];
    FILES.iter().filter(|f| font_there(f)).map(|f| (folder().join(f), 0)).collect()
}

/// Every letter as wide.
pub fn mono_font() -> &'static str {
    "Consolas"
}

/// Windows' own icons.
pub fn icon_font() -> &'static str {
    static F: OnceLock<&'static str> = OnceLock::new();
    F.get_or_init(|| if font_there("segmdl2.ttf") { "Segoe MDL2 Assets" } else { "Segoe Fluent Icons" })
}

/// They are all there already.
pub fn add(_: &gpui::App) {}
