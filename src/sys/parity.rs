//! Every system gets the same Sharecrab. These tests fail when a part of it is left out on one system,
//! or written for one system only, without a reason in the lists here.

use super::Depends;
use crate::action::{Action, Needs};
use crate::rules::source::{program, source_of, texts_in};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Why Linux leaves out an action that needs this on some desktops (`sys::offers`).
fn why_not_offered(needs: Needs) -> Option<&'static str> {
    match needs {
        Needs::Nothing => None,
        Needs::Film => Some("a desktop must let its screens be filmed"),
        Needs::FilmWindow | Needs::Window | Needs::Pointer => Some("a desktop must tell where its windows and the pointer are, or let the person choose a window"),
        Needs::Scroll => Some("a desktop must let a program see and turn the page"),
        Needs::Clear | Needs::Highlight => Some("a desktop must let a clear window lie over the others"),
        Needs::Over => Some("a desktop must let a window lie over the others"),
        Needs::KeepOnTop | Needs::TakeBorder => Some("a desktop must let a program change the windows of others"),
    }
}

/// How often each file outside `src/sys`, `src/os` and `src/mf` has code for one system only (without its tests), and what that
/// is. A new place needs a reason here: can the system's folder answer the question instead?
const FOR_ONE_SYSTEM: &[(&str, usize, &str)] = &[
    ("applog.rs", 1, "how a full path begins"),
    ("audio.rs", 18, "each system hears and plays sound its own way"),
    ("capture.rs", 1, "what a window tells about itself on Windows"),
    ("cloud.rs", 1, "the uninstaller of Windows takes the sign-ins away; on Linux the system's crate does"),
    ("compare.rs", 21, "the comparison with ShareX, only in test builds on Windows"),
    ("convert.rs", 13, "WMV is Windows' own, MP4 hangs on the switches of the build, and ffmpeg has another file name and is ended another way"),
    ("extras.rs", 1, "the number that each system gives for links that lead in a circle"),
    ("folders.rs", 2, "a Linux desktop has a folder for what programs keep, and one for pictures"),
    ("gamecap.rs", 17, "reads a game through the graphics driver of Windows"),
    ("glass.rs", 12, "each system draws the glass through its own graphics"),
    ("gpu.rs", 5, "the graphics card of Windows"),
    ("history.rs", 9, "Windows refuses a file that another program has open"),
    ("icons.rs", 4, "measures of the setup, which is a window only on Windows"),
    ("imgtools.rs", 3, "iPhone photos, which cost a licence on Linux, and corners that only Windows cuts from a picture"),
    ("logreport.rs", 1, "what a line of the report says about the computer"),
    ("main.rs", 24, "which modules there are, how each system installs, and the program that runs a model on the graphics card"),
    ("marks.rs", 4, "H.264 between start codes, which only the encoders of Windows give"),
    ("mf.rs", 4, "each system reads and writes videos its own way, in src/mf"),
    ("mixfirst.rs", 1, "only the reader on Linux makes its own list of tracks, which can lack a damaged one"),
    ("movie.rs", 3, "WMV is Windows' own, and VP9 is what a build without H.264 records"),
    ("mp4file.rs", 3, "Windows only makes recordings and replay of very large screens with it, and has its own writer for the rest"),
    ("mp4meta.rs", 12, "Windows reads MP4 files that are written in parts itself, and refuses a file that another program has open"),
    ("mp4read.rs", 4, "Windows only looks through recordings with it, and has its own reader for the rest"),
    ("ocr.rs", 4, "Windows' text reader, which takes no long picture, or Sharecrab's own"),
    ("playback.rs", 5, "pictures that stay on the graphics card"),
    ("rec_native.rs", 55, "the screens, encoders and sound of Windows; Linux has its own in the system's folder"),
    ("record.rs", 12, "light of HDR screens, what is known about a window and a game, and a file that another program has open"),
    ("replay.rs", 6, "light of HDR screens, and how each encoder keeps its parts"),
    ("replay/films.rs", 1, "on Linux, the thread that looks after the films ends only when none is left"),
    ("settings.rs", 2, "which keys GNOME leaves free"),
    ("sharex_import.rs", 3, "ShareX is a program for Windows"),
    ("tables.rs", 1, "the text reader of Windows gives the places of the ink, not of the line"),
    ("tasks.rs", 5, "how a picture gets on the clipboard"),
    ("tasks/copying.rs", 3, "the forms that a picture has on the clipboard"),
    ("tasks/leftovers.rs", 1, "a working folder that nobody else empties"),
    ("testimage.rs", 21, "measures the capture of Windows"),
    ("textindex.rs", 2, "the uninstaller of Windows, and files that are kept only online"),
    ("textread.rs", 3, "reads what the person sees, where Windows' text reader isn't"),
    ("toolpage/table.rs", 1, "the video converter makes no WMV on Linux"),
    ("ui.rs", 9, "how the first window opens, and the comparison with ShareX"),
    ("ui/capture_review.rs", 5, "how the window that asks after a capture gives its answer"),
    ("ui/dialogs/pins.rs", 2, "the menu of a pinned picture is a menu of Windows, or Sharecrab's own with the same lines"),
    ("ui/events.rs", 1, "Windows ends a session in two steps"),
    ("ui/home/gallery.rs", 2, "Windows can drop a shortcut to a file"),
    ("ui/home/menu.rs", 1, "the comparison with ShareX, only in test builds"),
    ("ui/lifecycle.rs", 1, "pictures of the pages for tests"),
    ("ui/pages/general.rs", 2, "ShareX is on a PC with Windows, and where the log is"),
    ("ui/pages/hotkeys.rs", 5, "the Print Screen key of Windows, and the commands where a desktop has no hotkeys"),
    ("ui/pages/mod.rs", 1, "the comparison with ShareX, only in test builds"),
    ("ui/places.rs", 4, "the comparison with ShareX, only in test builds"),
    ("ui/pages/themes.rs", 1, "the window for tests, which only Linux has"),
    ("ui/setup.rs", 7, "where the first window comes up, and the comparison with ShareX"),
    ("ui/takeover.rs", 9, "only Windows lets a program take its hotkeys back"),
    ("ui/updating.rs", 2, "a copy that is not installed opens the setup, or the page with the package"),
    ("titlebar.rs", 6, "the bar has the measures and the look of the system's own"),
    ("units.rs", 7, "Windows always records H.264 and H.265, and Linux only in a build that has them"),
    ("updates.rs", 4, "how an update is started, with little of the processor; the downloads that Windows' uninstaller removes"),
    ("viewer.rs", 1, "where a window goes back to, which only its place on Windows asks"),
    ("viewer/files.rs", 2, "iPhone photos, which cost a licence on Linux"),
    ("viewer/look.rs", 1, "pictures that stay on the graphics card"),
    ("viewer/program.rs", 1, "where a window goes back to, which only its place on Windows asks"),
    ("viewer/shown.rs", 7, "pictures that stay on the graphics card"),
    ("viewer/video.rs", 1, "the same"),
    ("webcam.rs", 6, "each system reads a camera its own way"),
];

/// The shared code's files. `sys`, `os` and `mf` have a part of their own for each system.
fn sources() -> Vec<(String, String)> {
    every_source().into_iter().filter(|(name, _)| !["sys/", "os/", "mf/"].iter().any(|of| name.starts_with(of))).collect()
}

/// Every .rs file under src (its name from there) without its tests and comment lines.
pub(crate) fn every_source() -> Vec<(String, String)> {
    under("src")
}

/// The same with those of the program's own crates, which are named `crates/..`.
pub(crate) fn every_source_and_crate() -> Vec<(String, String)> {
    let crates = under("crates").into_iter().filter(|(name, _)| name.split('/').nth(1) == Some("src"));
    every_source().into_iter().chain(crates.map(|(name, text)| (format!("crates/{name}"), text))).collect()
}

/// The .rs files in a folder of the repository, by their name in it.
fn under(folder: &str) -> Vec<(String, String)> {
    fn look(folder: &Path, found: &mut Vec<PathBuf>) {
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            if path.is_dir() {
                look(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
    let mut found = Vec::new();
    look(&root, &mut found);
    let named = found.iter().map(|p| (p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"), p));
    named.map(|(name, p)| (name, without_tests(&std::fs::read_to_string(p).unwrap()))).collect()
}

/// The lines of a file without its test modules, which are at its ends.
fn without_tests(text: &str) -> String {
    let mut kept = String::new();
    let mut inside: Option<usize> = None;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let depth = line.len() - line.trim_start().len();
        if let Some(of) = inside {
            if depth == of && line.trim_start().starts_with('}') {
                inside = None;
            }
        } else if ["#[cfg(test)]", "#[cfg(all(test, windows))]"].contains(&line.trim()) && lines.peek().is_some_and(|next| next.contains("mod ") && next.ends_with('{')) {
            inside = Some(depth);
            lines.next();
        } else if !line.trim_start().starts_with("//") {
            kept += line;
            kept.push('\n');
        }
    }
    kept
}

#[test]
fn what_is_left_out_has_a_reason() {
    let without: Vec<_> = Action::ALL.iter().filter(|a| !super::offers(**a) && why_not_offered(a.info().needs).is_none()).collect();
    assert!(without.is_empty(), "not offered here without a reason: {without:?}");
}

/// A card or a menu line that not every desktop has takes its name from the table: with another
/// name it would be shown everywhere.
#[test]
fn what_depends_on_the_desktop_is_named_once() {
    let typed_in = |code: &str| -> Vec<Depends> {
        let lines: Vec<_> = code.lines().collect();
        // (The name can stand on a line of its own below the call.)
        let texts = texts_in(code).into_iter().filter(|(line, _)| lines[line.saturating_sub(3)..*line].iter().any(|line| SHOWN.iter().any(|s| line.contains(s))));
        texts.filter_map(|(_, text)| Depends::ALL.iter().find(|d| d.name() == text).copied()).collect()
    };
    const SHOWN: [&str; 9] = ["card(", "card_below(", "card_switch(", "toggle(", "box_line(", "heading(", "does(", "label: ", "SettingsPart {"];
    let typed: Vec<_> = sources().into_iter().flat_map(|(file, text)| typed_in(&text).into_iter().map(move |d| format!("{file}: {d:?}"))).collect();
    assert!(typed.is_empty(), "use Depends::..name() for these: {typed:?}");
    let name = Depends::Print.name();
    for code in [format!("card(1, {name:?}, 2)"), format!("card(\n    1,\n    {name:?})"), format!("does('\"', {name:?})"), format!("card(1, r#{name:?}#)")] {
        assert_eq!(typed_in(&code), [Depends::Print], "not found: {code}");
    }
    let unused: Vec<_> = Depends::ALL.iter().filter(|d| !sources().iter().any(|(_, text)| text.contains(&format!("Depends::{d:?}")))).collect();
    assert!(unused.is_empty(), "nothing is shown by these names: {unused:?}");
}

/// Windows has a Recycle Bin and Linux desktops have the Trash: texts take the name from `words::BIN`. (Their folders
/// on a drive have the same names on both.)
#[test]
fn the_bin_has_one_name() {
    let typed = |code: &str| texts_in(code).into_iter().map(|(_, text)| text).filter(|text| !text.starts_with(['.', '$'])).filter(|text| {
        let text = format!(" {} ", text.to_lowercase().replace(['.', ',', '?', ':'], " "));
        ["recycle bin ", " the bin ", " trash "].iter().any(|name| text.contains(name))
    }).collect::<Vec<_>>();
    let found: Vec<_> = every_source().into_iter().filter(|(file, _)| !["words.rs", "sys/parity.rs", "rules/calls.rs"].iter().any(|of| file.ends_with(of))).flat_map(|(file, text)| typed(&text).into_iter().map(move |t| format!("{file}: {t}"))).collect();
    assert!(found.is_empty(), "use words::BIN in these: {found:?}");
    assert_eq!(typed(r#"say("It goes to the trash."); say("Not in the Recycle Bin, or the bin?"); say("binary")"#).len(), 2);
}

#[test]
fn code_for_one_system_has_a_reason() {
    let shared = |name: &str| !["sys/", "os/", "mf/", "crates/"].iter().any(|of| name.starts_with(of));
    let found: BTreeMap<_, _> = program().iter().filter(|s| shared(&s.name) && s.for_one_system > 0).map(|s| (s.name.clone(), s.for_one_system)).collect();
    let known: BTreeMap<_, _> = FOR_ONE_SYSTEM.iter().map(|(name, number, _)| (name.to_string(), *number)).collect();
    assert_eq!(found, known, "ask the system's folder instead, or give the place a reason here. (Is there one less? Lower its number.)");
    let ways = [
        "#[cfg(windows)] fn a() {}",
        "#[cfg(not(windows))] fn a() {}",
        "#[cfg(\n    windows\n)] fn a() {}",
        "fn a() { if cfg!(windows) {} }",
        "#[cfg(any(feature = \"h264\", windows))] fn a() {}",
        "#[cfg(target_os = \"linux\")] fn a() {}",
        "#[cfg(unix)] fn a() {}",
        "#[cfg_attr(not(windows), allow(dead_code))] fn a() {}",
    ];
    let missed: Vec<_> = ways.iter().filter(|code| source_of(code).for_one_system != 1).collect();
    assert!(missed.is_empty(), "not found: {missed:#?}");
    assert_eq!(source_of("#[cfg(feature = \"h264\")] fn a() { windows(); } #[cfg(all(test, windows))] fn b() {}").for_one_system, 0);
}

/// Texts of the pages name no system: `words` does.
#[test]
fn shared_texts_name_no_system() {
    // (Shown only where they are true.)
    const KNOWN: [&str; 7] = [
        "Saves a picture as a Windows icon.",
        "the Windows Snipping Tool",
        "Some keys are still taken. Windows may only",
        "Opens this page in Windows Settings",
        "Windows settings",
        "Instead of Windows' Snipping Tool",
        "For Print Screen and other hotkeys without Ctrl or Alt, when Task Manager",
    ];
    let of_a_page = |name: &str| name.starts_with("ui/") || name.starts_with("toolpage/") || ["ui.rs", "toolpage.rs", "overlays.rs", "titlebar.rs", "traymenu.rs", "actions.rs"].contains(&name);
    let names_one = |code: &str| -> Vec<String> {
        let word = |text: &str, w: &str| text.split(|c: char| !c.is_alphanumeric()).any(|t| t == w);
        let texts = texts_in(code).into_iter().map(|(_, text)| text);
        texts.filter(|text| (word(text, "Windows") || word(text, "Linux")) && !KNOWN.iter().any(|k| text.starts_with(k))).collect()
    };
    let named: Vec<_> = sources().into_iter().filter(|(name, _)| of_a_page(name)).flat_map(|(name, text)| names_one(&text).into_iter().map(move |text| format!("{name}: {text}"))).collect();
    assert!(named.is_empty(), "a word of `words` says it for each system: {named:#?}");
    for code in [r#"say("Starts with Windows.")"#, r#"say("Starts.\nWindows does it.")"#, "say(\"Starts with \\\n    Windows.\")", r##"say(r#"With "Linux"."#)"##, r#"say('"', "On Linux")"#, r#"say("a \"b\" on Linux")"#] {
        assert_eq!(names_one(code).len(), 1, "not found: {code}");
    }
    assert!(names_one("// \"Windows\"\nwindows(\"WindowsApps\")").is_empty());
}
