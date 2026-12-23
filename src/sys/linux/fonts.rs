//! Every distribution brings other fonts, and none has icons for programs: Sharecrab has its own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Fonts for text and their files, the ones most like Arial first.
const TEXT: [(&str, &str); 12] = [
    ("Arial", "arial.ttf"),
    ("Arial", "Arial.ttf"),
    ("Liberation Sans", "LiberationSans-Regular.ttf"),
    ("Arimo", "Arimo-Regular.ttf"),
    ("Arimo", "Arimo[wght].ttf"),
    ("Noto Sans", "NotoSans-Regular.ttf"),
    ("Noto Sans", "NotoSans[wdth,wght].ttf"),
    ("Adwaita Sans", "AdwaitaSans-Regular.ttf"),
    ("Open Sans", "OpenSans-Regular.ttf"),
    ("Ubuntu Sans", "UbuntuSans[wdth,wght].ttf"),
    ("Ubuntu", "Ubuntu-R.ttf"),
    ("DejaVu Sans", "DejaVuSans.ttf"),
];
const MONO: [(&str, &str); 7] = [
    ("Liberation Mono", "LiberationMono-Regular.ttf"),
    ("Noto Sans Mono", "NotoSansMono-Regular.ttf"),
    ("Noto Sans Mono", "NotoSansMono[wdth,wght].ttf"),
    ("Adwaita Mono", "AdwaitaMono-Regular.ttf"),
    ("Ubuntu Sans Mono", "UbuntuSansMono[wght].ttf"),
    ("Ubuntu Mono", "UbuntuMono-R.ttf"),
    ("DejaVu Sans Mono", "DejaVuSansMono.ttf"),
];

/// The font files on this computer, by name.
fn files() -> &'static HashMap<String, PathBuf> {
    static FILES: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    FILES.get_or_init(|| {
        fn look(folder: &Path, deep: u8, found: &mut HashMap<String, PathBuf>) {
            let Ok(all) = std::fs::read_dir(folder) else { return };
            for path in all.flatten().map(|e| e.path()) {
                if path.is_dir() {
                    if deep > 0 {
                        look(&path, deep - 1, found);
                    }
                } else if let Some(name) = path.file_name() {
                    found.entry(name.to_string_lossy().into_owned()).or_insert(path);
                }
            }
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let own = std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
        let all = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut found = HashMap::new();
        for folder in std::iter::once(own).chain(all.split(':').map(PathBuf::from)).chain([PathBuf::from("/usr/share"), "/run/current-system/sw/share/X11".into()]) {
            look(&folder.join("fonts"), 4, &mut found);
        }
        look(&home.join(".fonts"), 4, &mut found);
        found
    })
}

fn first(of: &[(&'static str, &str)]) -> Option<(&'static str, &'static Path)> {
    of.iter().find_map(|(family, file)| Some((*family, files().get(*file)?.as_path())))
}

pub fn text_font() -> &'static str {
    static F: OnceLock<&'static str> = OnceLock::new();
    F.get_or_init(|| first(&TEXT).map_or("sans-serif", |f| f.0))
}

/// The file of the text's font.
pub fn text_file() -> Option<Vec<u8>> {
    std::fs::read(first(&TEXT)?.1).ok()
}

/// The file of the font for what's drawn into a picture.
pub fn drawing_file() -> Option<Vec<u8>> {
    text_file()
}

/// Every letter as wide.
pub fn mono_font() -> &'static str {
    static F: OnceLock<&'static str> = OnceLock::new();
    F.get_or_init(|| first(&MONO).map_or("monospace", |f| f.0))
}

/// Signs of Fluent System Icons (CREDITS.md), where Windows' font has the ones that mean the same.
pub fn icon_font() -> &'static str {
    "Sharecrab Icons"
}

const ICONS: &[u8] = include_bytes!("../../../assets/icons/linux.ttf");

/// Make the icons known before a window is drawn.
pub fn add(cx: &gpui::App) {
    if let Err(e) = cx.text_system().add_fonts(vec![ICONS.into()]) {
        crate::applog::line(&format!("Error: the icons couldn't be loaded: {e}"));
    }
}

/// Every icon that Sharecrab names has its sign in the font.
#[test]
fn no_icon_is_missing() {
    use ab_glyph::Font;
    fn look(folder: &Path, seen: &mut Vec<(char, PathBuf)>) {
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            if path.is_dir() {
                if !path.ends_with("src/sys") {
                    look(&path, seen);
                }
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for code in text.split("\\u{").skip(1).filter_map(|t| t.split_once('}')) {
                let c = u32::from_str_radix(code.0, 16).ok().and_then(char::from_u32);
                seen.extend(c.filter(|c| ('\u{E001}'..'\u{F8F0}').contains(c)).map(|c| (c, path.clone())));
            }
        }
    }
    let mut seen = Vec::new();
    look(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut seen);
    assert!(seen.len() > 100);
    let font = ab_glyph::FontRef::try_from_slice(ICONS).unwrap();
    for (c, path) in seen {
        assert!(font.glyph_id(c).0 != 0, "{:X} in {}", c as u32, path.display());
    }
    // Signs inside texts that common fonts don't have.
    for c in ['⛶', '🎚', '🌙'] {
        assert!(font.glyph_id(c).0 != 0, "{c}");
    }
}
