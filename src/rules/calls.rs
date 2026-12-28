//! Calls that have caused faults, and the one way that takes their place. A new one fails here. Is it right
//! where it stands? Then it gets a line with its reason in the list of its rule.
//!
//! A new rule: a row in `RULES`, with samples of each way to write what it looks for.

use super::source::{program, uses_in, Use};
use std::collections::BTreeMap;

struct Rule {
    /// What is wrong, and what to do.
    says: &'static str,
    /// See `Use::is`.
    calls: &'static [&'static str],
    /// Which of them count.
    counts: fn(&Use) -> bool,
    /// The files that it looks at.
    of: fn(&str) -> bool,
    /// Where it is right: the file, how often, and why.
    known: &'static [(&'static str, usize, &'static str)],
    /// Code that it has to find, once in each.
    wrong: &'static [&'static str],
    /// Code that it has to leave alone.
    right: &'static [&'static str],
}

fn everywhere(_: &str) -> bool {
    true
}

fn all(_: &Use) -> bool {
    true
}

/// The windows and what they are made of. (The work of the tools has a thread of its own.)
fn windows(file: &str) -> bool {
    let of = file.split(['/', '.']).next().unwrap_or_default();
    ["ui", "viewer", "editor", "toolpage", "frozen", "overlays", "titlebar", "traymenu"].contains(&of) && file != "toolpage/work.rs"
}

/// Where hotkeys are heard, and the actions that they start.
fn hotkeys(file: &str) -> bool {
    ["sys/linux/native.rs", "sys/windows/native.rs", "actions.rs"].contains(&file)
}

const ONLY_TRIED: &str = "the comparison and the measuring of test builds";

const RULES: &[Rule] = &[
    // An argument or a value of the environment can be a name that is no valid text: these end the program then.
    Rule {
        says: "`args()` and `vars()` end the program at a name that is no valid text. Use `args_os()` and `vars_os()`, and `to_string_lossy` where a text is needed.",
        calls: &["env::args", "env::vars"],
        counts: all,
        of: everywhere,
        known: &[],
        wrong: &[
            "fn a() { std::env::args().nth(1); }",
            "use std::env; fn a() { env::vars().count(); }",
            "use std::env::{args as given, temp_dir}; fn a() { given(); }",
            "use std::env::*; fn a() { for a in args() {} }",
            "fn a() { std::env::\n    args()\n    .skip(1); }",
            "fn a() { let all = std::env::args; }",
        ],
        right: &["fn a() { std::env::args_os(); }", "fn args() {} fn a() { args(); command.args([1]); }", "#[cfg(test)] mod tests { fn a() { std::env::args(); } }"],
    },
    // /tmp is open to every account of a Linux computer: captures, recordings and texts could be read there.
    Rule {
        says: "On Linux others can read what is in `temp_dir()`. Use `os::files::working_folder()`, which is the person's own.",
        calls: &["env::temp_dir"],
        counts: all,
        of: everywhere,
        known: &[
            ("compare/measured.rs", 1, ONLY_TRIED),
            ("crates/setup/src/main.rs", 1, "only Windows, where the folder is the person's own"),
            ("crates/system/src/linux/kwin.rs", 1, "a script without anything of the person, and only where the session has no folder"),
            ("folders.rs", 1, "where the system names no other folder at all"),
            ("main.rs", 1, "how long a start took, only when asked for"),
            ("mf/windows.rs", 1, "only Windows, where the folder is the person's own"),
            ("os/linux/files.rs", 2, "where the person has no folder at all"),
            ("os/windows/files.rs", 2, "only Windows, where the folder is the person's own"),
            ("sys/windows/install.rs", 3, "only Windows, where the folder is the person's own"),
            ("sys/windows/mechcheck.rs", 2, ONLY_TRIED),
            ("sys/windows/uninstallcopy.rs", 1, "only Windows, where the folder is the person's own"),
            ("textindex.rs", 2, "where the system names no other folder at all, and in tests"),
            ("textread.rs", 1, "a file that only the person can open, without a name after that"),
            ("thumbs.rs", 1, "only in tests"),
            ("updates.rs", 3, "a downloaded update, only on Windows, and where the system names no other folder at all"),
        ],
        wrong: &[
            "fn a() { std::env::temp_dir().join(name); }",
            "use std::env; fn a() { env::temp_dir(); }",
            "use std::env::temp_dir; fn a() { temp_dir(); }",
            "use std::{env as e, fs}; fn a() { e::temp_dir(); }",
            "fn a() { folder.unwrap_or_else(std::env::temp_dir); }",
            "fn a() { std::env\n    ::temp_dir(); }",
        ],
        right: &["fn temp_dir() {} fn a() { temp_dir(); }", "#[test] fn a() { std::env::temp_dir(); }", "// std::env::temp_dir()\nfn a() { say(\"env::temp_dir()\"); }"],
    },
    // Written straight to its final place, a failure leaves half a file, and what was there before is gone.
    Rule {
        says: "A failure would leave half a file. Use `savefile::write_whole` or `write_new`, `imgtools::save` for a picture, or `imgtools::make_beside` for what is made in steps.",
        calls: &["fs::write", "fs::copy", "File::create", "File::create_new", "File::create_buffered", ".save_with_format", "RgbaImage.save", "img.save", "File::options", "OpenOptions::new"],
        counts: all,
        of: everywhere,
        known: &[
            ("applog.rs", 1, "adds a line to the log"),
            ("audio.rs", 1, "a sound beside a recording, written while it goes on"),
            ("compare.rs", 5, ONLY_TRIED),
            ("crates/setup/build.rs", 2, "only while it is built"),
            ("crates/setup/src/main.rs", 2, "reads one, and writes one under another name first"),
            ("crates/swap/src/lib.rs", 2, "the new program beside the old one, and half a copy is removed"),
            ("crates/system/src/linux/cast.rs", 1, "the desktop's answer: with half of it the desktop asks again"),
            ("crates/system/src/linux/desktop.rs", 1, "under another name first"),
            ("crates/system/src/linux/instance.rs", 1, "a lock, which is empty"),
            ("crates/system/src/linux/kwin.rs", 1, "a script that is removed at once"),
            ("crates/system/src/linux/trash.rs", 1, "opens a file to move it"),
            ("extras.rs", 3, "working files for an upload, and half a package is removed"),
            ("fetch.rs", 1, "a part of a download, which goes on in it"),
            ("gifrec.rs", 3, "a working file, and recordings, whose half ones are removed"),
            ("gifrec/apng.rs", 1, "an animated PNG, whose half one is removed"),
            ("gifrec/left.rs", 1, "marks a working file: when it was stopped, and that its GIF is made"),
            ("gifrec/room.rs", 1, "ends a GIF after its last whole picture"),
            ("imgtools.rs", 2, "`make_beside` itself: tries the folder, then writes under another name first"),
            ("main.rs", 3, "how long a start took, and the reports of test builds"),
            ("matroska.rs", 1, "a place that `make_beside` gives"),
            ("keeper.rs", 1, "opens a file to bring it onto the drive, and writes nothing"),
            ("mf/linux/mod.rs", 1, "a recording, written while it goes on"),
            ("mf/linux/remux.rs", 1, "a place that `make_beside` gives"),
            ("mf/linux/transcode.rs", 1, "a place that `make_beside` gives"),
            ("mf/windows.rs", 2, "a place that `make_beside` gives"),
            ("mf/windows/live.rs", 1, "a recording, written while it goes on"),
            ("movefiles.rs", 1, "under another name first"),
            ("mp4meta.rs", 3, "changes some bytes in a file that was made just now"),
            ("namecount.rs", 1, "under another name first"),
            ("os/linux/files.rs", 4, "what opens a file for the others, and locks"),
            ("os/windows/files.rs", 5, "what opens a file for the others, what puts one in another's place for `savefile`, and a look at whether one can go, which writes nothing"),
            ("rescue.rs", 1, "the code of a fault, for the next start"),
            ("safecopy.rs", 1, "a copy under a free name"),
            ("savefile.rs", 5, "this is the one way itself"),
            ("replay.rs", 2, "a clip that a program reads, half of its copy is removed, and a clip is written to the drive before it gets its name"),
            ("sharex_import.rs", 1, "a copy, and half of one is removed"),
            ("squeeze.rs", 1, "under another name first"),
            ("sys/linux/replay.rs", 2, "a working file"),
            ("sys/windows/install.rs", 4, "earlier shortcuts, which count only once they are noted, and pictures for tests"),
            ("sys/windows/mechcheck.rs", 2, ONLY_TRIED),
            ("sys/windows/uninstallcopy.rs", 1, "a copy of the uninstaller, which only runs when it's whole"),
            ("sys/windows/native.rs", 3, "the helper for hotkeys and its task, tried before they count"),
            ("sys/windows/replay.rs", 1, "a working file"),
            ("textindex.rs", 7, "the stored text and its locks: half a line of it is left out"),
            ("thumbs.rs", 2, "small pictures, under another name first, and what is known of a video"),
            ("ui/lifecycle.rs", 3, "pictures of the pages for tests"),
            ("ui/pages/compare_page.rs", 1, ONLY_TRIED),
            ("ui/pages/destinations.rs", 1, "a working file, which is uploaded as a test"),
            ("updates.rs", 3, "the checksum of a download, which counts only with it, and notes that can be made again"),
            ("unfinished.rs", 3, "notes with locks, and recordings that are finished where they are: half a one is put back"),
        ],
        wrong: &[
            "fn a() { std::fs::write(&to, bytes); }",
            "use std::fs; fn a() { fs::copy(from, to); }",
            "use std::fs::{self, File}; fn a() { File::create(to); }",
            "use std::fs::write; fn a() { write(to, bytes); }",
            "fn a() { std::fs::OpenOptions::new()\n    .write(true)\n    .open(to); }",
            "use std::fs::File as F; fn a() { F::create_new(to); }",
        ],
        right: &["fn a() { std::fs::read(from); File::open(from); write!(to, text); file.write(bytes); }", "fn a() { crate::savefile::write_whole(to, bytes); }"],
    },
    // "Delete file" once removed the only copy at once.
    Rule {
        says: "What the person deletes goes into the bin: use `viewer::recycle` or `files::recycle`, after a question.",
        calls: &["fs::remove_file", "fs::remove_dir_all"],
        counts: all,
        of: windows,
        known: &[
            ("ui/pages/destinations.rs", 1, "the tiny picture that a test of a place made"),
            ("ui/waiting.rs", 1, "a capture that was never kept, after \"Discard\""),
        ],
        wrong: &[
            "fn a() { let _ = std::fs::remove_file(&p); }",
            "use std::fs; fn a() { fs::remove_file(&p); }",
            "use std::fs::remove_file; fn a() { remove_file(&p); }",
            "fn a() { std::fs::\n    remove_dir_all(&p); }",
        ],
        right: &["fn a() { crate::viewer::recycle(p); self.remove_file(id); }"],
    },
    // Uploading the clipboard once switched uploading on for every capture while it ran.
    Rule {
        says: "Everything else uses these settings at the same time. Hand on a changed copy (`Steps { upload: true, ..Steps::from(&settings) }`); to read them, `shared.settings()`; in a window, `App::edit` for what the person changes.",
        calls: &["settings.lock", "settings.try_lock"],
        counts: all,
        of: everywhere,
        known: &[
            ("actions.rs", 3, "the area taken last, the fixed area, and where the toolbar is"),
            ("frozen/view.rs", 1, "the drawing tool used last"),
            ("main.rs", 1, "takes what was kept to be said at the start"),
            ("replay/films.rs", 2, "replay is switched on or off by the person, or by itself for good"),
            ("rescue.rs", 1, "a copy for the file, from a thread that must not wait"),
            ("sharex_import/keep.rs", 1, "the import, when the person has asked for it"),
            ("sys/linux/native.rs", 3, "the area taken last, where the toolbar is, and the file type of the video editor"),
            ("sys/windows/native.rs", 4, "the area taken last, where the toolbar is, the file type of the video editor, and the keys over administrator programs"),
            ("tasks.rs", 1, "`Shared::settings` itself: gives a copy"),
            ("ui.rs", 1, "`App::edit` itself"),
            ("ui/keeping.rs", 1, "writes them to their file"),
            ("ui/setup.rs", 3, "pictures of the pages for tests, and the switch that a fault left behind"),
            ("ui/updating.rs", 2, "which update was installed"),
        ],
        wrong: &[
            "fn a() { shared.settings.lock().unwrap().upload_image = true; }",
            "fn a() { if let Ok(mut s) = self.shared\n    .settings\n    .lock() { s.upload_image = true; } }",
            "fn a(settings: &Mutex<Settings>) { settings.lock(); }",
        ],
        right: &["fn a() { let s = shared.settings(); shared.tx.lock(); }"],
    },
    // "Copied" and "installed" were said without a look at the result, and the only copy was deleted after a failure.
    Rule {
        says: "Nobody looks at the result of this. Say it when it failed (`faults::report`), and go on only after a yes.",
        calls: &[
            "fs::write", "fs::copy", "fs::rename", "fs::hard_link", "files::rename", "files::replace", "savefile::write_whole", "savefile::write_new", "imgtools::save", ".status()", ".output()",
            "clipboard::text", "clipboard::file", "clipboard::picture", "tasks::copy_image", "tasks::copy_image_with",
        ],
        counts: |u| u.thrown_away,
        of: everywhere,
        known: &[
            ("compare.rs", 4, ONLY_TRIED),
            ("convert.rs", 1, "ends a program that hangs, and the next line ends it once more"),
            ("history.rs", 1, "the next start does it again, and doubles nothing"),
            ("main.rs", 2, "the reports of test builds"),
            ("namecount.rs", 1, "the number given last is kept in memory too, and it goes on from there"),
            ("rescue.rs", 1, "the code of a fault for the next start: the program ends, and nobody is there to be told"),
            ("sys/windows/mechcheck.rs", 1, ONLY_TRIED),
            ("thumbs.rs", 1, "what is known of a video: without it, it is read again"),
            ("updates.rs", 4, "after an update that failed, which is said: the settings from before it; and two notes that are made again"),
            ("ui/lifecycle.rs", 2, "pictures of the pages for tests"),
        ],
        wrong: &[
            "fn a() { let _ = std::fs::rename(a, b); }",
            "use std::fs; fn a() { fs::copy(a, b).ok(); }",
            "use crate::tasks; fn a() { _ = tasks::copy_image(&img); }",
            "fn a() { let _done = Command::new(\"x\")\n    .arg(1)\n    .status(); }",
            "fn a() { drop(std::fs::rename(a, b)); }",
            "fn a() { std::fs::write(a, b).map_err(|e| say(e)).ok(); }",
            "fn a() { let _: R = std::fs::rename(a, b); }",
            "fn a() { std::fs::copy(a, b).unwrap_or_default(); }",
            "fn a() { std::fs::rename(a, b).is_ok(); }",
            "fn a() { if x { b(); } let _ = std::fs::rename(a, b); }",
        ],
        right: &["fn a() { let done = std::fs::rename(a, b); }", "fn a() -> R { std::fs::rename(a, b) }", "fn a() { let ok = std::fs::copy(a, b).ok(); }", "fn a() { if std::fs::copy(a, b).is_err() { say(); } }", "fn a() { let _ = tell.send(std::fs::rename(a, b)); }", "fn a() { let _ = std::fs::remove_file(a); }"],
    },
    // A drive that sleeps, a hung program or a large picture: the window stands still, and so do all others.
    Rule {
        says: "The window stands still while this waits. Do it in `in_background`, `faults::spawn` or `working::spawn`, and draw what is known until then.",
        calls: &[
            ".exists()", ".try_exists()", ".is_file()", ".is_dir()", ".metadata()", ".canonicalize()", ".read_dir()", ".wait()", ".join()", "File::open", "fs::metadata", "fs::read", "fs::read_to_string", "fs::read_dir", "thread::sleep", ".recv()", ".output()", "block_on",
            "picturefiles::still", "imgtools::open", "image::open", "imageops::resize", "Clipboard::new", "cloud::kept",
        ],
        counts: |u| !u.apart && !u.awaited,
        of: windows,
        known: &[
            ("toolpage.rs", 2, "how large a chosen file is, looked up once"),
            ("toolpage/table.rs", 1, "a file that is dropped on a tool"),
            ("ui/capture_review.rs", 1, "only tried when it is asked for, before there is a window"),
            ("ui/dialogs/capture_asks.rs", 1, "a file that was saved just now"),
            ("ui/dialogs/sharing.rs", 1, "a QR code: some points made larger"),
            ("ui/editing.rs", 3, "pictures of the pages for tests, and at Save: the edit that was saved before and the opened file, as a missing one must be saved before the editor closes"),
            ("ui/events.rs", 4, "a file that was saved just now, or that the person hands in"),
            ("ui/home/gallery.rs", 3, "the file that is clicked"),
            ("ui/home/menu.rs", 4, "the newest file that is still there, when a menu opens"),
            ("ui/home/undo.rs", 1, "in `change_text`, which has a thread of its own"),
            ("ui/pages/about.rs", 1, "how large the program itself is"),
            ("ui/pages/compare_page.rs", 1, ONLY_TRIED),
            ("ui/pages/themes.rs", 2, "a theme, glass or logo that was chosen: read on the thread of its question"),
            ("ui/setup.rs", 5, "pictures of the pages for tests, and the history's own file"),
            ("ui/takeover.rs", 1, "who calls it has a thread of its own"),
            ("viewer.rs", 3, "the file that is shown, and the bin, which goes on after the answer"),
            ("viewer/ahead.rs", 1, "the file of the next picture: whether it is as it was when it was read"),
            ("viewer/alarm.rs", 2, "a thread of its own"),
            ("viewer/editing.rs", 1, "the file that is shown, after a save that failed"),
            ("viewer/files.rs", 3, "the file that is shown, and its folder at a step to the next one"),
            ("viewer/video.rs", 3, "the video's own threads"),
        ],
        wrong: &[
            "fn a(p: &Path) { if p.exists() {} }",
            "fn a() { std::thread::sleep(d); }",
            "use std::thread; fn a() { thread::sleep(d); }",
            "use crate::picturefiles::still; fn a() { let img = still(&p); }",
            "fn a() { cx.spawn(async move |this, cx| { std::fs::read(&p); }); }",
            "fn a() { in_background(cx, move || Some(1), |app, n, _| { std::fs::read(&p); }); }",
            "use image::imageops::{self, crop}; fn a() { imageops::resize(&img, 1, 1, F); }",
            "fn a() { let answer = rx\n    .recv(); }",
            "fn a() { arboard::Clipboard::new(); }",
        ],
        right: &[
            "fn a() { in_background(cx, move || std::fs::read(&p).ok(), |app, n, _| {}); }",
            "use super::*; fn a() { in_background_as(cx, Code::Action, move || p.exists(), |app, n, _| {}); }",
            "fn a() { std::thread::spawn(move || { std::thread::sleep(d); }); }",
            "async fn a() { rx.recv().await; }",
            "use crate::picturefiles::*; fn a() { let still = |v| v.rests; still(1); }",
        ],
    },
    // The thread that hears the hotkeys, and the tray, wait along.
    Rule {
        says: "No hotkey is heard while this waits. Use a timer, `faults::spawn`, or `tasks::from_clipboard` for the clipboard.",
        calls: &["thread::sleep", ".recv()", "Clipboard::new", "cloud::kept", "picturefiles::still", "imgtools::open", "imageops::resize"],
        counts: |u| !u.apart && !u.awaited,
        of: hotkeys,
        known: HOTKEYS_WAIT,
        wrong: &["fn a() { std::thread::sleep(delay); }", "use std::thread::sleep; fn a() { sleep(delay); }", "fn a() { let done = answer\n    .recv(); }"],
        right: &["fn a() { crate::faults::spawn(Code::Action, move || std::thread::sleep(delay)); }", "fn a() { answer.recv_timeout(d); }"],
    },
    // The other side can hang, or end without an answer: then this waits for good.
    Rule {
        says: "This waits without an end. Use `recv_timeout`, and say what happens when nothing comes.",
        calls: &[".recv()"],
        counts: |u| !u.awaited,
        of: everywhere,
        known: &[
            ("crates/system/src/linux/keys.rs", 1, "the person's answer in a window of the desktop, and the end of the desktop's service is one too"),
            ("frames.rs", 1, "a thread that works until nobody asks any more"),
            ("mf/linux/turns.rs", 2, "the encoder and its own threads: one that breaks off is an answer too"),
            ("overlays.rs", 2, "until the recording is saved, or given up: both end it"),
            ("rescue.rs", 1, "the person's answer to the last message"),
            ("speaker.rs", 1, "a thread that works until nobody asks any more"),
            ("strip.rs", 1, "a thread that works until nobody asks any more"),
            ("sys/linux/glass/draw.rs", 1, "the graphics card, which was waited for the line before"),
            ("sys/linux/install.rs", 1, "the update's thread: its end is an answer too"),
            ("sys/linux/native.rs", 1, "the hotkeys' own thread, until the next one is pressed"),
            ("sys/linux/toast.rs", 1, "until the recording is saved, or given up: both end it"),
            ("sys/windows/native.rs", 2, "a recording that is being started: its end is an answer too"),
            ("tasks.rs", 1, "until the captures are saved: each save that ends or breaks off counts"),
            ("textread.rs", 1, "a thread that works until nobody asks any more"),
            ("ui/home/deleting.rs", 1, "the change to the text file before this one: one that breaks off has ended too"),
            ("ui/home/undo.rs", 1, "the text that is being taken from the file: one that breaks off is an answer too"),
            ("ui/waiting.rs", 1, "until the captures are saved: a job that breaks off is an answer too"),
            ("viewer/alarm.rs", 1, "a thread that works until nobody asks any more"),
            ("viewer/video.rs", 2, "the decoder's end is an answer too, and so is that of the video for the decoder"),
        ],
        wrong: &["fn a() { rx.recv(); }", "fn a() { let v = rx\n    .recv()\n    .ok(); }", "use std::sync::mpsc::Receiver; fn a() { Receiver::recv(&rx); }", "fn a() { block_on(told.recv()); }"],
        right: &["fn a() { rx.recv_timeout(d); rx.try_recv(); }", "async fn a() { rx.recv().await; }", "fn a() { socket.recv(&mut answer); }"],
    },
    // On Linux a program that has ended stays in the list until it is asked how it ended.
    Rule {
        says: "On Linux the ended program stays in the system's list. Start it with `tasks::Started::new(&mut command)`, or wait for it here.",
        calls: &[".spawn()"],
        counts: all,
        of: everywhere,
        known: &[
            ("compare.rs", 3, ONLY_TRIED),
            ("convert.rs", 1, "waited for here"),
            ("crates/setup/src/main.rs", 1, "only Windows"),
            ("crates/swap/src/lib.rs", 1, "waited for here"),
            ("crates/system/src/linux/clipboard.rs", 1, "waited for on a thread of its own"),
            ("crates/system/src/linux/install.rs", 1, "waited for here, until it goes on by itself"),
            ("crates/system/src/linux/open.rs", 1, "asked here until it has ended, or handed to a thread that waits"),
            ("crates/system/src/linux/tray.rs", 1, "no program: the thread of the tray icon"),
            ("extras.rs", 1, "waited for here"),
            ("picturefiles.rs", 1, "waited for here, and by a thread when it is ended before"),
            ("rescue.rs", 1, "this program ends right after it"),
            ("sys/linux/shutter.rs", 1, "waited for on a thread of its own"),
            ("sys/windows/bgremove.rs", 1, "only Windows"),
            ("sys/windows/install.rs", 1, "only Windows"),
            ("sys/windows/uninstallcopy.rs", 2, "only Windows"),
            ("sys/windows/mechcheck.rs", 1, ONLY_TRIED),
            ("sys/windows/opener.rs", 1, "only Windows"),
            ("sys/windows/shutter.rs", 1, "only Windows"),
            ("takeover.rs", 1, "waited for here"),
            ("tasks.rs", 1, "`Started` itself"),
            ("textread.rs", 1, "waited for when it is let go"),
            ("ui/capture_review.rs", 2, "waited for here"),
            ("updates.rs", 2, "who starts the setup waits for it, and only Windows"),
        ],
        wrong: &["fn a() { Command::new(exe).spawn(); }", "fn a() { let child = Command::new(exe)\n    .arg(1)\n    .spawn()?; }", "fn a() { std::process::Command::spawn(&mut c); }"],
        right: &["fn a() { cx.spawn(async move |_, _| {}); std::thread::Builder::new().spawn(move || {}); }", "fn a() { tasks::Started::new(&mut c); }"],
    },
    // The question for a place knows the folder used last, the endings and the room on the drive.
    Rule {
        says: "Ask with `tasks::ask_where`: it adds the ending that is missing.",
        calls: &[".save_file"],
        counts: all,
        of: everywhere,
        known: &[("tasks.rs", 1, "`ask_where` itself")],
        wrong: &["fn a() { rfd::FileDialog::new().save_file(); }", "fn a() { ask\n    .set_title(t)\n    .save_file(); }", "use rfd::FileDialog; fn a() { FileDialog::save_file(ask); }"],
        right: &["fn a() { tasks::ask_where(ask, ext); ask.pick_files(); }"],
    },
    // Without its limits, a silent server holds a request for good, and a redirect takes the keys to another one.
    Rule {
        says: "Send it through `cloud::get` or `cloud::post`: they have the time limits, and send keys to no other server.",
        calls: &[
            "ureq::get", "ureq::post", "ureq::put", "ureq::delete", "ureq::patch", "ureq::head", "ureq::request", "ureq::run", "ureq::agent", "Agent::new_with_defaults", "Agent::new_with_config",
            "Agent::config_builder", ".get_ref_agent",
        ],
        counts: all,
        of: everywhere,
        known: &[
            ("cloud.rs", 1, "this is the one way itself"),
            ("updates.rs", 1, "the check for updates, which has to be quick, sent through `cloud::get`"),
        ],
        wrong: &["fn a() { ureq::get(url).call(); }", "use ureq::post; fn a() { post(url); }", "use ureq::{self as web}; fn a() { web::put(url); }", "use ureq::Agent; fn a() { Agent::new_with_defaults(); }", "fn a() { ureq\n    ::get(url); }"],
        right: &["fn a() { crate::cloud::get(agent, url, &[]); map.get(key); }"],
    },
    // The graphics card reads four pixels for each one it draws, and leaves a picture over 16,384 pixels blank.
    Rule {
        says: "A picture larger than its place gets rough edges, and a very large one stays blank. Draw `icons::Fitted::drawn` or an `icons::Pic`.",
        calls: &["gpui::img", ".paint_image"],
        counts: all,
        of: everywhere,
        known: &[
            ("crates/picker/src/draw.rs", 1, "the screen itself, one pixel for each"),
            ("icons.rs", 6, "`Pic` itself, and the logo and the banner, which are made in just their size"),
            ("icons/waves.rs", 1, "the waves, made in just their size"),
            ("sys/linux/dragout.rs", 1, "the small picture at the pointer, made in its size"),
            ("sys/linux/screentest.rs", 1, "the monitor test, one pixel for each"),
            ("sys/linux/shutter/cover.rs", 1, "a part of the screen, shown again where it was"),
            ("sys/linux/toast.rs", 1, "the card in the corner, made in its size"),
            ("ui/capture_review.rs", 1, "`Fitted`"),
            ("ui/pages/glass.rs", 1, "a small sample, made in its size"),
            ("ui/pages/themes.rs", 1, "a logo, made in its size"),
            ("videoedit.rs", 1, "the small pictures under a video, made in their size"),
            ("viewer/look.rs", 1, "`Fitted`"),
            ("viewer/photo.rs", 1, "`Fitted`"),
        ],
        wrong: &["fn a() { gpui::img(picture); }", "use gpui::{div, img}; fn a() { img(picture).size_full(); }", "use gpui::*; fn a() { img(\n    picture\n); }", "fn a() { window.paint_image(b, picture); }"],
        right: &["use gpui::div; fn a() { let img = image::open(p); div().child(img); }", "fn a() { fitted.pic(b, picture); }"],
    },
    // Windows draws a window by itself wrongly in some programs: one place knows them.
    Rule {
        says: "Take the picture of a window through `capture::window_only`, which knows the windows that draw nothing or something old.",
        calls: &["PrintWindow"],
        counts: all,
        of: everywhere,
        known: &[("sys/windows/capture.rs", 1, "`window_only` itself")],
        wrong: &["fn a() { unsafe { PrintWindow(hwnd, dc, 2) }; }", "use windows_sys::Win32::Storage::Xps::*; fn a() { PrintWindow(hwnd, dc, 2); }", "use Xps::PrintWindow as draw; fn a() { draw(hwnd, dc, 2); }"],
        right: &["fn a() { capture::window_only(hwnd); }"],
    },
];

/// Waits of the hotkeys' thread that are there today. The number only goes down.
const HOTKEYS_WAIT: &[(&str, usize, &str)] = &[
    ("actions.rs", 3, "short: until a menu or window of ours is off the screen"),
    ("sys/linux/native.rs", 7, "its own wait for the next hotkey, the end of the program, and short ones until something is on the screen or off it"),
    ("sys/windows/native.rs", 12, "threads and programs of their own in this file, the end of the program, and short ones until something is on the screen or off it"),
];

fn found<'a>(rule: &'a Rule, uses: &'a [Use]) -> impl Iterator<Item = &'a Use> {
    uses.iter().filter(|u| rule.calls.iter().any(|call| u.is(call)) && (rule.counts)(u))
}

#[test]
fn calls_that_caused_faults_have_a_reason() {
    let mut wrong = Vec::new();
    for rule in RULES {
        let mut known: BTreeMap<_, _> = rule.known.iter().map(|(file, most, _)| (*file, *most)).collect();
        for source in program().iter().filter(|s| (rule.of)(&s.name)) {
            let places: Vec<String> = found(rule, &source.uses).map(|u| format!("{} in {}", u.line, u.inside)).collect();
            let most = known.remove(source.name.as_str()).unwrap_or(0);
            if places.len() > most {
                wrong.push(format!("{}: {} times, and {most} are known. {}\n  lines: {}", source.name, places.len(), rule.says, places.join(", ")));
            } else if places.len() < most {
                wrong.push(format!("{}: only {} of {most} are left. Lower the number in rules/calls.rs, so that it stays. ({})", source.name, places.len(), rule.calls.join(", ")));
            }
        }
        wrong.extend(known.keys().map(|file| format!("{file} is gone: take it off the list in rules/calls.rs. ({})", rule.calls.join(", "))));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// A rule that misses a way to write the call lets the next one through.
#[test]
fn the_rules_find_each_way_to_write_a_call() {
    for rule in RULES {
        assert!(rule.wrong.len() > 2, "{:?} needs samples: the full path, the short name, and split over lines", rule.calls);
        for code in rule.wrong {
            assert_eq!(found(rule, &uses_in(code)).count(), 1, "not found: {code}");
        }
        for code in rule.right {
            assert_eq!(found(rule, &uses_in(code)).count(), 0, "found, but it is right: {code}");
        }
        assert!(rule.known.iter().all(|(file, _, _)| (rule.of)(file)), "{:?} lists a file that it doesn't look at", rule.calls);
    }
}
