//! Every system gets the same Sharecrab. These tests fail when a part of it is left out on one system,
//! or written for one system only, without a reason in the lists here.

use crate::settings::Action;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Why Linux leaves out these settings, steps and tools (`sys::shows`).
const LEFT_OUT: &[(&str, &str)] = &[
    ("Language", "the text reader there knows the letters of all its languages at once"),
    ("HDR screens", "no desktop gives a program the full light of an HDR screen"),
    ("Video", "H.265 is off in every release, so there is one kind of video to record"),
    ("ffmpeg", "Sharecrab makes AV1 itself there"),
    ("Use the graphics card", "the model for backgrounds runs on the processor there"),
    ("Start when you sign in", "a copy that isn't installed can't be started by the desktop"),
    ("Take test versions too", "a distribution updates the copy that it packed"),
    ("Updates", "a distribution updates the copy that it packed"),
    ("When an update is found", "a distribution updates the copy that it packed"),
    ("Show the mouse pointer", "there are no recordings on a desktop that lets nobody film its screens"),
    ("Highlight the mouse pointer", "not every desktop tells where the pointer is"),
    ("Network monitor", "a system can forbid programs to ping"),
    ("Print", "there is no printing without a print service"),
    ("Capture windows see-through, with their shadow", "it needs a compositor on X11, and Wayland lets no program do it"),
    ("Window", "GNOME on Wayland tells which windows there are only through Sharecrab's extension, which the person switches on"),
    ("Window inspector", "GNOME on Wayland tells it only through that extension"),
    ("Never take me out of fullscreen games", "GNOME on Wayland tells what is in front only through that extension"),
    ("Pin to screen", "a Wayland desktop with neither layers nor an X server lets no window lie over the others"),
    ("Scrolling capture", "not every desktop lets a program see and turn the page"),
    ("Actions toolbar", "a Wayland desktop with neither layers nor an X server lets no window lie over the others"),
    ("Buttons on the toolbar", "a Wayland desktop with neither layers nor an X server lets no window lie over the others"),
    ("Recording bar", "a Wayland desktop with neither layers nor an X server lets no window lie over the others"),
    ("Show the quick task menu (choose each time)", "a Wayland desktop with neither layers nor an X server lets no window lie over the others"),
    ("Glass effect", "a desktop must show or blur what is behind a window"),
    ("Borderless windows", "only X11 lets a program change the windows of others"),
];

/// Why Linux leaves out these actions on some desktops (`sys::offers`).
const NOT_OFFERED: &[(&[Action], &str)] = &[
    (
        &[
            Action::RecordVideo,
            Action::RecordGif,
            Action::StopRecording,
            Action::PauseRecording,
            Action::AbortRecording,
            Action::RecordCustomRegion,
            Action::RecordGifCustomRegion,
            Action::SaveReplay,
        ],
        "a desktop must let its screens be filmed",
    ),
    (&[Action::RecordActiveWindow, Action::RecordGifActiveWindow, Action::ActiveWindow, Action::ActiveMonitor], "a desktop must tell where its windows and the pointer are, or let the person choose a window"),
    (&[Action::ScrollingCapture], "a desktop must let a program see and turn the page"),
    (&[Action::RegionLive, Action::MouseHighlighter], "a desktop must let a clear window lie over the others"),
    (&[Action::PinRegion, Action::PinClipboard, Action::ClosePins, Action::ActionsToolbar, Action::RulerBar, Action::TrayMenu], "a desktop must let a window lie over the others"),
    (&[Action::TopMost, Action::Borderless, Action::BorderlessPicker], "a desktop must let a program change the windows of others"),
];

/// How often each file outside `src/sys` has code for one system only (without its tests), and what that
/// is. A new place needs a reason here: can the system's folder answer the question instead?
const FOR_ONE_SYSTEM: &[(&str, usize, &str)] = &[
    ("applog.rs", 2, "what a log line says about the computer"),
    ("audio.rs", 16, "each system hears and plays sound its own way"),
    ("capture.rs", 1, "what a window tells about itself on Windows"),
    ("cloud.rs", 2, "the uninstaller of Windows takes the sign-ins away; on Linux the system's crate does"),
    ("compare.rs", 20, "the comparison with ShareX, only in test builds on Windows"),
    ("convert.rs", 13, "WMV is Windows' own, MP4 hangs on the switches of the build, and ffmpeg has another file name and is ended another way"),
    ("extras.rs", 1, "Windows plays the capture sound from a file in memory"),
    ("gamecap.rs", 17, "reads a game through the graphics driver of Windows"),
    ("glass.rs", 12, "each system draws the glass through its own graphics"),
    ("glass/tests.rs", 2, "the graphics that draw the test pictures"),
    ("gpu.rs", 5, "the graphics card of Windows"),
    ("history.rs", 5, "Windows refuses a file that another program has open"),
    ("icons.rs", 4, "measures of the setup, which is a window only on Windows"),
    ("imgtools.rs", 7, "iPhone photos, which cost a licence on Linux, and corners that only Windows cuts from a picture"),
    ("main.rs", 26, "which modules there are, how each system installs, and which part of it shows the shutter"),
    ("mkvcues.rs", 1, "a value that only one of the readers needs"),
    ("movie.rs", 3, "WMV is Windows' own, and VP9 is what a build without H.264 records"),
    ("mp4meta.rs", 11, "Windows reads MP4 files that are written in parts itself"),
    ("ocr.rs", 2, "Windows' text reader, or Sharecrab's own"),
    ("oddvideos.rs", 15, "files that only the encoders of Windows can make for a test"),
    ("rec_native.rs", 55, "the screens, encoders and sound of Windows; Linux has its own in the system's folder"),
    ("record.rs", 7, "light of HDR screens, and what is known about a window and a game"),
    ("replay.rs", 6, "light of HDR screens, and how each encoder keeps its parts"),
    ("settings.rs", 7, "where the folder of documents is, and which keys GNOME leaves free"),
    ("sharex_import.rs", 3, "ShareX is a program for Windows"),
    ("shutter.rs", 3, "a window of the setup shows it on Windows, and the first window of Sharecrab on Linux"),
    ("tasks.rs", 9, "how a picture gets on the clipboard, capital letters in file names, and a working folder that nobody else empties"),
    ("testimage.rs", 21, "measures the capture of Windows"),
    ("textindex.rs", 2, "the uninstaller of Windows, and files that are kept only online"),
    ("textread.rs", 3, "reads what the person sees, where Windows' text reader isn't"),
    ("toolpage/table.rs", 1, "the video converter makes no WMV on Linux"),
    ("ui.rs", 10, "how the first window opens, also behind the shutter, and the comparison with ShareX"),
    ("ui/capture_review.rs", 5, "how the window that asks after a capture gives its answer"),
    ("ui/dialogs/pins.rs", 2, "the menu of a pinned picture is a menu of Windows, or Sharecrab's own with the same lines"),
    ("ui/events.rs", 2, "Windows ends a session in two steps, and questions wait for the shutter over the app"),
    ("ui/home/gallery.rs", 2, "Windows can drop a shortcut to a file"),
    ("ui/home/menu.rs", 1, "the comparison with ShareX, only in test builds"),
    ("ui/lifecycle.rs", 1, "pictures of the pages for tests"),
    ("ui/pages/general.rs", 2, "ShareX is on a PC with Windows, and where the log is"),
    ("ui/pages/hotkeys.rs", 5, "the Print Screen key of Windows, and the commands where a desktop has no hotkeys"),
    ("ui/pages/mod.rs", 1, "the comparison with ShareX, only in test builds"),
    ("ui/places.rs", 4, "the comparison with ShareX, only in test builds"),
    ("ui/setup.rs", 6, "where the first window comes up, and the comparison with ShareX"),
    ("ui/takeover.rs", 9, "only Windows lets a program take its hotkeys back"),
    ("ui/titlebar.rs", 6, "the bar has the measures and the look of the system's own"),
    ("ui/updating.rs", 2, "a copy that is not installed opens the setup, or the page with the package"),
    ("updates.rs", 3, "how an update is started, with little of the processor"),
    ("vidtools.rs", 5, "pictures that stay on the graphics card"),
    ("viewer.rs", 1, "where a window goes back to, which only its place on Windows asks"),
    ("viewer/files.rs", 2, "iPhone photos, which cost a licence on Linux"),
    ("viewer/look.rs", 1, "pictures that stay on the graphics card"),
    ("viewer/program.rs", 1, "where a window goes back to, which only its place on Windows asks"),
    ("viewer/video.rs", 6, "pictures that stay on the graphics card"),
    ("webcam.rs", 6, "each system reads a camera its own way"),
];

fn sources() -> Vec<(String, String)> {
    fn look(folder: &Path, found: &mut Vec<PathBuf>) {
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            if path.is_dir() {
                look(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    look(&src, &mut found);
    let named = found.iter().map(|p| (p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/"), p));
    named.filter(|(name, _)| !name.starts_with("sys/")).map(|(name, p)| (name, without_tests(&std::fs::read_to_string(p).unwrap()))).collect()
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
        } else if line.trim() == "#[cfg(test)]" && lines.peek().is_some_and(|next| next.contains("mod ") && next.ends_with('{')) {
            inside = Some(depth);
            lines.next();
        } else if !line.trim_start().starts_with("//") {
            kept += line;
            kept.push('\n');
        }
    }
    kept
}

/// The texts in a line of code.
fn texts(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut letters = line.chars();
    while letters.by_ref().any(|c| c == '"') {
        let mut text = String::new();
        while let Some(c) = letters.next().filter(|c| *c != '"') {
            text.push(if c == '\\' { letters.next().unwrap_or(c) } else { c });
        }
        found.push(text);
    }
    found
}

#[test]
fn what_is_left_out_has_a_reason() {
    let named: Vec<String> = sources().iter().flat_map(|(_, text)| text.lines().flat_map(texts).collect::<Vec<_>>()).collect();
    let mut without: Vec<_> = named.iter().filter(|name| !super::shows(name) && !LEFT_OUT.iter().any(|(known, _)| known == name)).collect();
    without.dedup();
    assert!(without.is_empty(), "left out here without a reason: {without:?}");
    let old: Vec<_> = LEFT_OUT.iter().filter(|(known, _)| *known != "Start when you sign in" && !named.iter().any(|name| name == known)).collect();
    assert!(old.is_empty(), "nothing has these names: {old:?}");
    let without: Vec<_> = Action::ALL.iter().filter(|a| !super::offers(**a) && !NOT_OFFERED.iter().any(|(known, _)| known.contains(a))).collect();
    assert!(without.is_empty(), "not offered here without a reason: {without:?}");
}

#[test]
fn code_for_one_system_has_a_reason() {
    let one = ["cfg(windows)", "cfg!(windows)", "cfg(not(windows))", "cfg!(not(windows))", "any(windows", "all(windows", "target_os"];
    let mut found = BTreeMap::new();
    for (name, text) in sources() {
        let number = text.lines().filter(|line| one.iter().any(|one| line.contains(one))).count();
        if number > 0 {
            found.insert(name, number);
        }
    }
    let known: BTreeMap<_, _> = FOR_ONE_SYSTEM.iter().map(|(name, number, _)| (name.to_string(), *number)).collect();
    assert_eq!(found, known);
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
    let of_a_page = |name: &str| name.starts_with("ui/") || name.starts_with("toolpage/") || ["ui.rs", "toolpage.rs", "overlays.rs", "traymenu.rs", "actions.rs"].contains(&name);
    let mut named = Vec::new();
    for (name, text) in sources().into_iter().filter(|(name, _)| of_a_page(name)) {
        for text in text.lines().flat_map(texts) {
            let word = |w: &str| text.split(|c: char| !c.is_alphanumeric()).any(|t| t == w);
            if (word("Windows") || word("Linux")) && !KNOWN.iter().any(|k| text.starts_with(k)) {
                named.push(format!("{name}: {text}"));
            }
        }
    }
    assert!(named.is_empty(), "{named:#?}");
}
