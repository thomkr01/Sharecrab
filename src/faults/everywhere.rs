//! A new task that goes around the failsafe fails these tests.
//!
//! The numbers here may only go down. What stays has its reason.

use super::Code;
use crate::rules::source::{program, source_of, uses_in, Source, Use};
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
    ("main.rs", 3, "the work at a start, and a test start that ends itself"),
    ("movie.rs", 1, "asks which encoder there is"),
    ("netmon.rs", 1, "the network monitor"),
    ("mf/linux/turns.rs", 1, "the encoder of a recording"),
    ("mf/windows.rs", 1, "ends a video apart: a stuck driver can hold it"),
    ("mf/windows/jump.rs", 1, "lets go of a graphics card that a stuck decoder can hold"),
    ("mf/windows/play.rs", 1, "the same"),
    ("os/linux/pc.rs", 1, "the sound of a capture"),
    ("overlays.rs", 2, "waits for a recording's file"),
    ("picturefiles.rs", 3, "the program that reads a picture: what it sends, its end, and its limit"),
    ("playback.rs", 1, "lets go of memory"),
    ("reading.rs", 1, "a picture that is waited for: a broken-off one counts as a decoder that doesn't answer"),
    ("rec_native.rs", 5, "recordings"),
    ("rec_native/exact.rs", 1, "the exact copy of a recording"),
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
    ("sys/windows/keyhook.rs", 1, "the keyboard hook's own thread, which writes in the log when Windows gives no hook"),
    ("sys/windows/mod.rs", 1, "a message box while the program waits, before it has a window"),
    ("sys/windows/native.rs", 8, "the hotkeys' thread itself, and small waits"),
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
    ("webcam.rs", 1, "the webcam in a recording"),
    ("working.rs", 1, "where work that is finished before the end starts: it has a code"),
];

/// A job for a window that breaks off takes the window's thread along, which waits for its answer. So these
/// have a reason of their own.
const FOR_A_WINDOW: &[(&str, usize, &str)] = &[
    ("sys/linux/install.rs", 1, "the question before removing, a program of its own"),
    ("sys/windows/install.rs", 6, "the setup, a program of its own, and its shutter, which catches what breaks off"),
];

const THREADS: [&str; 3] = ["thread::spawn", "thread::Builder::new", "working::spawn"];
const JOBS: [&str; 2] = [".background_spawn", "background_executor.spawn"];

fn number_of(ways: &[&str], uses: &[Use]) -> usize {
    uses.iter().filter(|u| ways.iter().any(|way| u.is(way))).count()
}

/// Each way to write it is found: as a whole, with a short name, and over several lines.
#[test]
fn a_new_one_is_found_however_it_is_written() {
    let threads = [
        "fn a() { std::thread::spawn(work); }",
        "use std::thread; fn a() { thread::spawn(work); }",
        "use std::thread::spawn; fn a() { spawn(work); }",
        "use std::thread::{self as t}; fn a() { t::spawn(work); }",
        "fn a() { std::thread::Builder::new().spawn(work); }",
        "use std::thread::Builder; fn a() { Builder::new()\n    .name(n)\n    .spawn(work); }",
        "fn a() { std::thread\n    ::spawn(work); }",
        "fn a() { crate::working::spawn(work); }",
    ];
    let jobs = ["fn a() { cx.background_spawn(work); }", "fn a() { cx.background_executor().spawn(work); }", "fn a() { cx.background_executor()\n    .spawn(work); }", "fn a() { cx\n    .background_spawn(work); }"];
    let locks = [
        "use std::sync::Mutex;",
        "use std::sync::{Arc, Mutex};",
        "use std::sync::{\n    Arc,\n    Mutex,\n};",
        "use std::{fs, sync::{Arc, Mutex as Lock}}; fn a() { Lock::new(1); }",
        "use std::sync; fn a() { sync::Mutex::new(1); }",
        "use std::sync::*; fn a() { Mutex::new(1); }",
        "static A: std::sync::Mutex<u8> = b();",
    ];
    let missed: Vec<_> = threads.iter().filter(|code| number_of(&THREADS, &uses_in(code)) != 1).chain(jobs.iter().filter(|code| number_of(&JOBS, &uses_in(code)) != 1)).chain(locks.iter().filter(|code| !stays_locked(&source_of(code)))).collect();
    assert!(missed.is_empty(), "not found: {missed:#?}");
    let right = ["fn a() { crate::faults::spawn(Code::Action, work); }", "fn a() { cx.spawn(work); scope.spawn(work); }", "#[cfg(test)] fn a() { std::thread::spawn(work); }"];
    assert!(right.iter().all(|code| number_of(&THREADS, &uses_in(code)) + number_of(&JOBS, &uses_in(code)) == 0));
    assert!(!stays_locked(&source_of("use crate::locks::Mutex; use std::sync::Arc; fn a() { Mutex::new(1); }")));
}

fn compare(ways: &[&str], known: &[(&str, usize, &str)]) {
    let mut found = BTreeMap::new();
    for source in program().iter().filter(|s| !s.name.starts_with("faults") && !s.name.starts_with("crates/")) {
        let number = number_of(ways, &source.uses);
        if number > 0 {
            found.insert(source.name.clone(), number);
        }
    }
    let known: BTreeMap<_, _> = known.iter().map(|(name, number, _)| (name.to_string(), *number)).collect();
    assert_eq!(found, known, "a new one goes through crate::faults, with a code from the table. (Is there one less? Lower its number.)");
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
    let mut looked = 0;
    let mut wrong = Vec::new();
    for source in program().iter().filter(|s| !s.name.starts_with("faults") && !s.name.starts_with("crates/")) {
        let calls = source.uses.iter().filter(|u| ["viewer::recycle", "files::recycle"].iter().any(|name| u.is(name)));
        for call in calls {
            looked += 1;
            let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(&source.name)).unwrap();
            // (The job's head can be some lines above.)
            if !text.lines().take(call.line).skip(call.line.saturating_sub(6)).any(|line| line.contains("Code::Delete,")) {
                wrong.push(format!("{}:{}", source.name, call.line));
            }
        }
    }
    assert!(looked > 1 && wrong.is_empty(), "run these with `Code::Delete`: {wrong:?} (of {looked})");
}

/// A lock that a broken-off task leaves locked for ever stops everything after it.
#[test]
fn every_lock_opens_again() {
    let own: Vec<_> = program().iter().filter(|s| !s.name.starts_with("crates/") && s.name != "os/locks.rs" && stays_locked(s)).map(|s| &s.name).collect();
    assert!(own.is_empty(), "std's Mutex instead of crate::locks::Mutex: {own:?}");
}

fn stays_locked(source: &Source) -> bool {
    source.brought.iter().any(|name| name == "std::sync::Mutex") || source.uses.iter().any(|u| u.ways.iter().any(|way| way == "std::sync::Mutex" || way.starts_with("std::sync::Mutex::")))
}
