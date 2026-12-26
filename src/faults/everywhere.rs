//! A new task that goes around the failsafe fails these tests.
//!
//! The numbers here may only go down. What stays has its reason.

use super::Code;
use std::collections::BTreeMap;

/// Threads and jobs without a code. A thread like that is still noticed when it breaks off
/// (`watch_over`), but all it can say is that something in the background stopped.
const WITHOUT_A_CODE: &[(&str, usize, &str)] = &[
    ("actions.rs", 1, "a picture that is waited for: a broken-off one counts as unread"),
    ("audio.rs", 3, "the sound of a recording"),
    ("extras.rs", 2, "the search for a code in a picture, a program of its own, and the wait for it"),
    ("frames.rs", 1, "the pictures of a video that is looked at"),
    ("gamecap.rs", 1, "lets go of the graphics card after a while"),
    ("gifrec.rs", 1, "the recorder of a GIF"),
    ("glass/live.rs", 1, "draws the glass"),
    ("history.rs", 1, "writes later what couldn't be written"),
    ("main.rs", 4, "the work at a start, and a test start that ends itself"),
    ("movie.rs", 1, "asks which encoder there is"),
    ("netmon.rs", 1, "the network monitor"),
    ("oddvideos.rs", 1, "only tests"),
    ("mf/linux/turns.rs", 1, "the encoder of a recording"),
    ("mf/windows.rs", 1, "ends a video apart: a stuck driver can hold it"),
    ("os/linux/pc.rs", 1, "the sound of a capture"),
    ("overlays.rs", 2, "waits for a recording's file"),
    ("playback.rs", 1, "lets go of memory"),
    ("rec_native.rs", 6, "recordings"),
    ("replay.rs", 1, "the replay"),
    ("rescue.rs", 3, "the last thing Sharecrab does when it has to start again: no wait there is without an end"),
    ("scrollcap.rs", 1, "moves the outline of a scrolling capture"),
    ("speaker.rs", 1, "plays the sound of a video"),
    ("squeeze.rs", 1, "makes saved pictures smaller"),
    ("strip.rs", 1, "the small pictures under a video"),
    ("sys/linux/dragout.rs", 1, "a file that is dragged out"),
    ("sys/linux/glass.rs", 1, "watches what is behind the glass"),
    ("sys/linux/native.rs", 8, "the hotkeys' thread itself, a recording that it leaves behind, and waits for answers of the desktop"),
    ("sys/linux/opener.rs", 2, "waits for the desktop to open something"),
    ("sys/linux/replay.rs", 2, "the replay"),
    ("sys/linux/rulerbar.rs", 1, "follows the pointer"),
    ("sys/linux/scrollui.rs", 1, "looks for keys during a scrolling capture"),
    ("sys/linux/toast.rs", 1, "waits for a recording's file"),
    ("sys/linux/window.rs", 2, "follow the pointer"),
    ("sys/windows/bgremove.rs", 2, "both programs end the one that waits too long for the graphics card"),
    ("sys/windows/capture.rs", 1, "a window that is asked for its picture"),
    ("sys/windows/native.rs", 9, "the hotkeys' thread itself, and small waits"),
    ("sys/windows/opener.rs", 2, "waits for Windows to open something"),
    ("sys/windows/rulerbar.rs", 1, "the ruler bar's window"),
    ("sys/windows/screens.rs", 1, "the monitor test's window"),
    ("sys/windows/shutter.rs", 1, "starts the shutter"),
    ("sys/windows/toast.rs", 1, "the card in the corner"),
    ("tasks.rs", 2, "the clipboard that is asked, and the end of another program"),
    ("testimage.rs", 1, "the test picture's window"),
    ("textindex.rs", 1, "forgets a text later"),
    ("textread.rs", 2, "the text reader, a program of its own"),
    ("thumbs.rs", 1, "the small pictures: each has a code"),
    ("ui/events.rs", 2, "a wait, and the question after a capture"),
    ("ui/pages/compare_page.rs", 1, "the comparison with ShareX, only in test builds"),
    ("ui/setup.rs", 1, "looks for pictures to read"),
    ("ui/takeover.rs", 1, "closes ShareX for its hotkeys"),
    ("updates.rs", 2, "the hourly check, where each has a code, and what an update leaves"),
    ("waves.rs", 1, "the sound curve under a video"),
    ("webcam.rs", 2, "the webcam in a recording"),
    ("working.rs", 1, "where work that is finished before the end starts: it has a code"),
];

/// A job for a window that breaks off takes the window's thread along, which waits for its answer. So these
/// have a reason of their own.
const FOR_A_WINDOW: &[(&str, usize, &str)] = &[
    ("sys/linux/install.rs", 1, "the question before removing, a program of its own"),
    ("sys/windows/install.rs", 6, "the setup, a program of its own, and its shutter, which catches what breaks off"),
];

const THREADS: [&str; 3] = ["thread::spawn(", "thread::Builder::new()", "working::spawn("];
const JOBS: [&str; 2] = ["background_spawn(", "background_executor().spawn("];

fn compare(ways: &[&str], known: &[(&str, usize, &str)]) {
    let mut found = BTreeMap::new();
    for (name, text) in crate::sys::parity::every_source().into_iter().filter(|(name, _)| !name.starts_with("faults")) {
        let number = ways.iter().map(|way| text.matches(way).count()).sum::<usize>();
        if number > 0 {
            found.insert(name, number);
        }
    }
    let known: BTreeMap<_, _> = known.iter().map(|(name, number, _)| (name.to_string(), *number)).collect();
    assert_eq!(found, known, "a new one goes through crate::faults, with a code from the table");
}

#[test]
fn every_thread_has_a_code() {
    compare(&THREADS, WITHOUT_A_CODE);
}

#[test]
fn every_job_of_a_window_has_a_code() {
    compare(&JOBS, FOR_A_WINDOW);
}

/// A code that nothing uses is a place that was forgotten.
#[test]
fn every_code_is_used() {
    let sources = crate::sys::parity::every_source();
    let used = |code: &Code| sources.iter().any(|(_, text)| text.contains(&format!("Code::{code:?}")));
    let without: Vec<_> = Code::ALL.iter().filter(|c| !used(c)).collect();
    assert!(without.is_empty(), "{without:?}");
}

/// A file that a window deletes says that it's still there when the job breaks off, also on the thread of its own where
/// the system deletes it.
#[test]
fn every_delete_has_its_code() {
    let sources = crate::sys::parity::every_source();
    let jobs: Vec<_> = sources.iter().filter(|(name, _)| !name.starts_with("faults")).flat_map(|(name, text)| text.lines().filter(|line| ["viewer::recycle(", "files::recycle("].iter().any(|way| line.contains(way))).map(move |line| (name, line.trim()))).collect();
    assert!(jobs.len() > 1 && jobs.iter().all(|(_, line)| line.contains("Code::Delete,")), "{jobs:?}");
}

/// A lock that a broken-off task leaves locked for ever stops everything after it.
#[test]
fn every_lock_opens_again() {
    let lists = |line: &str| line.split_once("use std::sync::{").is_some_and(|(_, names)| names.split([',', '}']).any(|name| name.trim() == "Mutex"));
    let theirs = |line: &str| lists(line) || ["std::sync::Mutex;", "std::sync::Mutex<", "std::sync::Mutex::"].iter().any(|way| line.contains(way));
    let all = crate::sys::parity::every_source().into_iter().filter(|(name, _)| name != "faults/everywhere.rs");
    let own: Vec<_> = all.filter(|(_, text)| text.lines().any(theirs)).map(|(name, _)| name).collect();
    assert!(own.is_empty(), "std's Mutex instead of crate::locks::Mutex: {own:?}");
}
