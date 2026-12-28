//! Every distribution brings other fonts, and none has icons for programs: Sharecrab has its own for text
//! and icons.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The text's font, with letters as wide as Arial's, so that every page is laid out as on Windows
/// (CREDITS.md).
const TEXT: &[u8] = include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf");
const TEXT_BOLD: &[u8] = include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf");

/// Fonts with every letter as wide, and their files.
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
        let own = super::files::set_folder(std::env::var_os("XDG_DATA_HOME")).unwrap_or_else(|| home.join(".local/share"));
        let all = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut found = HashMap::new();
        for folder in std::iter::once(own).chain(all.split(':').map(PathBuf::from)).chain([PathBuf::from("/usr/share"), "/run/current-system/sw/share/X11".into()]) {
            look(&folder.join("fonts"), 4, &mut found);
        }
        look(&home.join(".fonts"), 4, &mut found);
        found
    })
}

pub fn text_font() -> &'static str {
    "Liberation Sans"
}

/// The font on the banner's card.
pub fn banner_font() -> &'static str {
    text_font()
}

/// The file of the text's font.
pub fn text_file() -> Option<Vec<u8>> {
    Some(TEXT.into())
}

/// The file of the font for what's drawn into a picture.
pub fn drawing_file() -> Option<Vec<u8>> {
    text_file()
}

/// Where to look for signs that the text's font doesn't have, and which of a file's fonts. First those that the
/// window's text looks at first.
pub fn other_files() -> Vec<(PathBuf, u32)> {
    const FIRST: [(&str, u32); 14] = [
        ("NotoSans-Regular.ttf", 0),
        ("NotoSans[wdth,wght].ttf", 0),
        ("DejaVuSans.ttf", 0),
        ("FreeSans.ttf", 0),
        ("NotoSansSymbols-Regular.ttf", 0),
        ("NotoSansSymbols[wght].ttf", 0),
        ("NotoSansSymbols2-Regular.ttf", 0),
        ("NotoColorEmoji.ttf", 0),
        ("NotoColorEmoji-Regular.ttf", 0),
        ("Noto-COLRv1.ttf", 0),
        // (The third is the one for Chinese, with all of the others' signs.)
        ("NotoSansCJK-Regular.ttc", 2),
        ("NotoSansCJK-VF.ttc", 2),
        ("NotoSansCJK-VF.otf.ttc", 2),
        ("wqy-zenhei.ttc", 0),
    ];
    // (A window looks at the font made for a script before all others.)
    const SCRIPTS: [&str; 18] = [
        "Arabic", "Armenian", "Bengali", "Devanagari", "Ethiopic", "Georgian", "Gujarati", "Gurmukhi", "Hebrew", "Kannada", "Khmer", "Lao", "Malayalam", "Myanmar", "Sinhala", "Tamil", "Telugu", "Thai",
    ];
    let of_scripts = SCRIPTS.iter().flat_map(|s| ["-Regular", "[wdth,wght]"].map(|kind| format!("NotoSans{s}{kind}.ttf"))).filter_map(|name| Some((files().get(&name)?.clone(), 0)));
    let first = FIRST.iter().filter_map(|(name, n)| Some((files().get(*name)?.clone(), *n)));
    let mut others: Vec<&String> = files().keys().filter(|name| [".ttf", ".otf", ".ttc"].iter().any(|e| name.ends_with(e)) && FIRST.iter().all(|f| f.0 != *name)).collect();
    // (Plain ones before bold and slanted ones.)
    others.sort_by_key(|name| (["Bold", "Italic", "Oblique", "Black", "Light", "Thin", "Medium"].iter().any(|w| name.contains(w)), *name));
    of_scripts.chain(first).chain(others.into_iter().map(|name| (files()[name].clone(), 0))).collect()
}

/// Every letter as wide.
pub fn mono_font() -> &'static str {
    static F: OnceLock<&'static str> = OnceLock::new();
    F.get_or_init(|| MONO.iter().find(|(_, file)| files().contains_key(*file)).map_or("monospace", |f| f.0))
}

/// Signs of Fluent System Icons (CREDITS.md), where Windows' font has the ones that mean the same.
pub fn icon_font() -> &'static str {
    "Sharecrab Icons"
}

const ICONS: &[u8] = include_bytes!("../../../assets/icons/linux.ttf");

/// Make them known before a window is drawn.
pub fn add(cx: &gpui::App) {
    if let Err(e) = cx.text_system().add_fonts([TEXT, TEXT_BOLD, ICONS].map(Into::into).into()) {
        super::log(&format!("Error: the fonts couldn't be loaded: {e}"));
    }
}

/// Every icon that Sharecrab names has its sign in the font.
#[test]
fn no_icon_is_missing() {
    use ab_glyph::Font;
    fn look(folder: &Path, seen: &mut Vec<(char, PathBuf)>) {
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            if path.is_dir() {
                if !path.ends_with("src/sys") && !path.ends_with("src/os") {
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
