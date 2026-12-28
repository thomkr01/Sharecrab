//! What waits for the person in the window, and all ways out of it. No way loses anything: it asks first, or it saves.
//!
//! (Only Linux has a window without a screen, for a test. The code is the same on both systems.)

use super::*;

crate::every::every! {
/// What can be lost with the window. A new kind gets a line in `put` and `is_there`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unsaved {
    EditedPicture,
    CaptureInEditor,
    WaitsForEditor,
    AskedInOwnWindow,
    AskedHere,
    NoFolderTookIt,
}
}

impl Unsaved {
    fn put(self, app: &mut App, cx: &mut Context<App>) {
        let picture = || image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let editor = |pending| crate::editor::Editor::new(picture(), None, pending);
        match self {
            Unsaved::EditedPicture => {
                let mut edited = editor(None);
                edited.draw_something();
                app.put_editor(edited, cx)
            }
            Unsaved::CaptureInEditor => app.put_editor(editor(Some(as_it_is("Region"))), cx),
            Unsaved::WaitsForEditor => app.next_editors.push_back(editor(Some(as_it_is("Region")))),
            Unsaved::AskedInOwnWindow => app.reviews.push((Arc::new(picture()), as_it_is("Region"))),
            Unsaved::AskedHere => app.after_view.push_back(AfterView { img: Arc::new(picture()), pending: as_it_is("Region") }),
            Unsaved::NoFolderTookIt => {
                let trouble = tasks::Trouble { path: PathBuf::from("/nowhere/a.png"), error: std::io::ErrorKind::StorageFull.into() };
                let held = tasks::Held::Capture(Box::new((picture(), as_it_is("Region"))), 100);
                app.not_saved(*tasks::NotSaved::new(&trouble, &app.shared.settings(), "", held), cx);
            }
        }
    }

    fn is_there(self, app: &App, cx: &Cx) -> bool {
        match self {
            Unsaved::EditedPicture | Unsaved::CaptureInEditor | Unsaved::WaitsForEditor => app.at_stake(cx).is_some(),
            Unsaved::AskedInOwnWindow => !app.reviews.is_empty(),
            Unsaved::AskedHere => !app.after_view.is_empty(),
            Unsaved::NoFolderTookIt => app.holds(),
        }
    }

    fn in_the_editor(self) -> bool {
        matches!(self, Unsaved::EditedPicture | Unsaved::CaptureInEditor | Unsaved::WaitsForEditor)
    }
}

type Way = (&'static str, bool, fn(&mut App, &mut Context<App>));

/// Each way out, and whether all of Sharecrab goes, or only the editor's window.
const WAYS: &[Way] = &[
    ("the window's cross", true, |app, cx| _ = app.closing(cx)),
    ("Exit in the tray", true, |app, cx| {
        app.shared.send(Event::Exit { ask: true });
        app.handle_events(cx);
    }),
    ("Install now", true, |app, cx| app.leave_all(Leave::Install, cx)),
    ("the cross of the editor's window", false, |app, cx| _ = app.editor_closing(cx)),
    ("Close in the editor", false, |app, cx| {
        if let Some(ed) = app.editor.clone() {
            app.editor_says(&ed, &crate::editor::Outcome::Close, cx);
        }
    }),
    ("another picture for the editor", false, |app, cx| app.editor_ready(crate::editor::Editor::new(image::RgbaImage::new(4, 4), None, None), cx)),
];

#[test]
fn no_way_out_loses_anything() {
    // Where `leave_all` goes in the end: a new one needs a way in `WAYS`.
    let _ = |to: Leave| match to {
        Leave::Close | Leave::Next | Leave::Quit | Leave::Install => {}
    };
    for unsaved in Unsaved::ALL {
        for &(way, all_goes, out) in WAYS {
            in_a_window(move |app, cx| {
                unsaved.put(app, cx);
                assert!(unsaved.is_there(app, cx), "{unsaved:?}");
                app.toasts.clear();
                // (Should it really go, then without ending the test.)
                app.quitting = true;
                out(app, cx);
                assert!(unsaved.is_there(app, cx), "{way}: {unsaved:?} is gone");
                let asked = app.leaving.is_some() || !app.toasts.is_empty() || app.waiting.as_ref().is_some_and(|w| w.open && w.then.is_some());
                // (The picture that waits for the editor comes up when another one is closed.)
                let has_to_ask = all_goes || unsaved.in_the_editor() && unsaved != Unsaved::WaitsForEditor;
                assert!(asked || !has_to_ask, "{way}: nothing is asked about {unsaved:?}");
            });
        }
    }
}

/// A colour is chosen, and at once the picture is closed, Sharecrab ends, or the next picture opens.
#[test]
fn the_last_colour_is_kept_on_every_way() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::the_last_colour_is_kept_on_every_way").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        let editor = || crate::editor::Editor::new(image::RgbaImage::new(4, 4), None, None);
        let ways: [fn(&mut App, &mut Context<App>); 4] = [
            |app, cx| _ = app.editor_closing(cx),
            |app, cx| app.close_editor(cx),
            |app, cx| _ = app.next_editor(cx),
            |app, cx| app.quit(cx),
        ];
        for (n, way) in (1..).zip(ways) {
            app.put_editor(editor(), cx);
            app.next_editors = Default::default();
            if n == 3 {
                app.next_editors.push_back(editor());
            }
            let style = crate::kinds::EditorStyle { color: [n, 2, 3, 255], line: 5.0, text: 30.0, back: false };
            app.editor.clone().unwrap().update(cx, |ed, cx| {
                ed.set_style(style);
                ed.style_chosen(cx);
            });
            way(app, cx);
            assert_eq!(app.shared.settings().editor_style.map(|s| s.color), Some([n, 2, 3, 255]));
            // (On the way out it's written before anything else.)
            let kept = if app.quitting { Settings::load() } else { keeping::written() };
            assert_eq!(kept.editor_style.map(|s| s.color), Some([n, 2, 3, 255]));
        }
    });
}

/// A hotkey that another program has is asked about once, not at each change of another one.
#[test]
fn a_taken_hotkey_is_asked_about_once() {
    in_a_window(|app, cx| {
        let told = |app: &mut App, cx: &mut Context<App>, keys: &[&str]| {
            app.shared.send(Event::HotkeyProblems(keys.iter().map(|k| k.to_string()).collect()));
            app.handle_events(cx);
            app.takeover.take().is_some()
        };
        assert!(told(app, cx, &["Ctrl + A (x)"]));
        assert!(!told(app, cx, &["Ctrl + A (x)"]));
        assert!(told(app, cx, &["Ctrl + A (x)", "Ctrl + B (y)"]));
        assert!(!told(app, cx, &[]) && told(app, cx, &["Ctrl + A (x)"]));
    });
}

/// The PC shuts down, or the setup ends Sharecrab: there is no time for a question.
#[test]
fn without_a_question_all_is_saved() {
    in_a_window(|app, cx| {
        let folder = std::env::temp_dir().join(format!("sharecrab-ways-out-{}", std::process::id()));
        app.shared.settings.lock().unwrap().screenshots_folder = folder.to_string_lossy().into();
        for unsaved in Unsaved::ALL {
            unsaved.put(app, cx);
        }
        app.quitting = true;
        app.save_all(cx);
        let left: Vec<_> = Unsaved::ALL.iter().filter(|u| u.is_there(app, cx)).collect();
        let saved = app.items.iter().filter(|i| Path::new(&i.path).starts_with(&folder) && Path::new(&i.path).is_file()).count();
        let _ = std::fs::remove_dir_all(&folder);
        assert!(left.is_empty(), "{left:?}");
        // (The edited picture's window was taken by the capture after it.)
        assert_eq!(saved, Unsaved::ALL.len() - 1);
    });
}

/// A quick second one doesn't take the place of the first.
#[test]
fn two_in_a_row_are_both_asked_about() {
    in_a_window(|app, cx| {
        let picture = |n: u8| Box::new((image::RgbaImage::from_pixel(8, 8, image::Rgba([n, 0, 0, 255])), as_it_is("Region")));
        let item = |id: u64| Item { id, kind: Kind::Image, path: format!("/nowhere/{id}.png"), time: String::new(), unix: id, url: String::new(), source: String::new(), width: 8, height: 8, bytes: 100, uploads: Vec::new(), window: String::new(), more: Default::default() };
        // (In a preview the question is in this window; else it's a program of its own.)
        app.shot = Some(PathBuf::new());
        for n in [1, 2] {
            app.shared.send(Event::AfterCaptureWindow(picture(n)));
            app.shared.send(Event::BeforeUpload(Box::new((item(n.into()), false))));
            app.shared.send(Event::EditCapture(picture(n)));
        }
        app.handle_events(cx);
        assert_eq!(app.after_view.iter().map(|v| v.img[(0, 0)][0]).collect::<Vec<_>>(), [1, 2], "after a capture");
        assert_eq!(app.before_view.iter().map(|v| v.items[0].id).collect::<Vec<_>>(), [1, 2], "before an upload");
        let open = app.editor.as_ref().map(|e| e.read(cx).original_image()[(0, 0)][0]);
        assert_eq!((open, app.next_editors.len()), (Some(1), 1), "in the editor");
        app.shot = None;
        let trouble = |n: u8| tasks::Trouble { path: PathBuf::from(format!("/nowhere/{n}.png")), error: std::io::ErrorKind::StorageFull.into() };
        for n in [1, 2] {
            let held = tasks::Held::Capture(picture(n), 100);
            app.not_saved(*tasks::NotSaved::new(&trouble(n), &app.shared.settings(), "", held), cx);
        }
        assert_eq!(app.waiting.as_ref().map(|w| w.captures.len()), Some(2), "no folder takes them");
    });
}

/// Runs this in the main window, which no screen shows.
pub fn in_a_window(test: impl FnOnce(&mut App, &mut Context<App>) + 'static) {
    beside_a_window(move |app, _, cx| app.update(cx, test));
}

/// What is done beside the window has an answer.
fn until_said(app: &mut App, cx: &mut Context<App>) {
    crate::replay::tests::until("an answer", || {
        app.handle_events(cx);
        !app.toasts.is_empty()
    });
}

/// Runs this with the main window beside it, which no screen shows.
pub(super) fn beside_a_window(test: impl FnOnce(&gpui::Entity<App>, gpui::AnyWindowHandle, &mut Cx) + 'static) {
    type Went = Option<std::thread::Result<()>>;
    let went: std::rc::Rc<std::cell::RefCell<Went>> = Default::default();
    let tell = went.clone();
    gpui::Application::new_inaccessible(gpui_platform_linux::current_platform(true)).run(move |cx| {
        let (tx, rx) = std::sync::mpsc::channel();
        let settings = Settings { sharex_import_asked: true, ..Default::default() };
        let shared = Arc::new(Shared { settings: crate::locks::Mutex::new(settings), tx: crate::locks::Mutex::new(tx), wake: Default::default() });
        window::start(cx);
        let made = cx.open_window(gpui::WindowOptions::default(), |window, cx| cx.new(|cx| App::new(hwnd_of(window), cx, shared, rx, None)));
        cx.spawn(async move |cx| {
            let made = made.await.unwrap();
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cx.update(|cx| test(&made.entity(cx).unwrap(), made.into(), cx))));
            *tell.borrow_mut() = Some(done);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let done = went.take().expect("the window didn't open");
    if let Err(panic) = done {
        std::panic::resume_unwind(panic);
    }
}

/// Only the end of the session leaves no time for a question about a capture that no folder takes.
#[test]
fn a_setup_waits_for_an_answer() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_setup_waits_for_an_answer").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        // (Without ending the test.)
        app.quitting = true;
        app.shared.send(Event::Exit { ask: false });
        app.handle_events(cx);
        assert!(!app.forced);
        // The question is open already: it stays, with its capture.
        app.quitting = false;
        let folder = std::env::temp_dir().join(format!("sharecrab-no-folder-{:x}", crate::naming::random_u64()));
        std::fs::write(&folder, "a file, where a folder can't be").unwrap();
        let settings = Settings { screenshots_folder: folder.join("in").to_string_lossy().into_owned(), ..app.shared.settings() };
        let trouble = tasks::Trouble { path: folder.join("in/a.png"), error: std::io::ErrorKind::NotADirectory.into() };
        let ask = |app: &mut App, cx: &mut Context<App>| {
            let held = tasks::Held::Capture(Box::new((image::RgbaImage::new(8, 8), as_it_is("Region"))), 100);
            app.not_saved(*tasks::NotSaved::new(&trouble, &settings, "", held), cx);
        };
        ask(app, cx);
        assert!(app.holds() && !app.quitting);
        app.shared.send(Event::Exit { ask: false });
        app.handle_events(cx);
        assert!(app.quitting && !app.forced && !app.ended, "it waits");
        // Linux' setup asks again and again: the question stays as it is.
        ask(app, cx);
        app.waiting.as_mut().unwrap().shown = true;
        app.shared.send(Event::Exit { ask: false });
        app.handle_events(cx);
        assert!(app.waiting.as_ref().unwrap().shown);
        // Closed by the person: the setup's next request asks again, or the capture is saved by then.
        app.close_waiting(cx);
        app.shared.send(Event::Exit { ask: false });
        app.handle_events(cx);
        assert!(app.waiting.as_ref().is_none_or(|w| w.open));
        let _ = std::fs::remove_file(&folder);
    });
}

/// A file that was dropped or copied and is gone by now isn't left out without a word.
#[test]
fn a_file_that_is_gone_is_said() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_file_that_is_gone_is_said").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        app.toasts.clear();
        app.upload_paths(&["/nowhere/a.png".into(), "/nowhere/b.png".into()]);
        until_said(app, cx);
        assert_eq!(app.toasts.len(), 1);
    });
}

/// A later text waits until the one before it is closed.
#[test]
fn a_later_text_waits_behind_the_first() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_later_text_waits_behind_the_first").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        app.show_text("Text from your screenshot", "one".into(), false, false, cx);
        app.show_text("What the picture shows", "two".into(), false, false, cx);
        assert_eq!(app.ocr.iter().map(|v| v.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
    });
}

/// Auto capture goes on for hours: only the newest of its results waits behind the open one.
#[test]
fn a_series_fills_no_window() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_series_fills_no_window").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        for n in 0..4 {
            let mut item = tasks::from_outside(Path::new(&format!("/nowhere/{n}.png")), "Upload");
            item.source = tasks::AUTO.into();
            app.shared.send(Event::BeforeUpload(Box::new((item.clone(), false))));
            app.shared.send(Event::AfterUpload(Box::new((item, format!("https://a/{n}"))), true));
            app.shared.send(Event::ShowQr(format!("{n}"), true));
            app.shared.send(Event::OcrText(Ok((format!("{n}"), false)), true));
        }
        app.shared.send(Event::OcrText(Ok(("asked for".into(), false)), false));
        app.shared.send(Event::OcrText(Ok(("newest".into(), false)), true));
        app.handle_events(cx);
        assert_eq!(app.after_upload.iter().map(|v| v.url.as_str()).collect::<Vec<_>>(), ["https://a/0", "https://a/3"]);
        assert_eq!(app.before_view.iter().map(|v| v.items.len()).collect::<Vec<_>>(), [1, 3], "all others in one question");
        assert_eq!(app.qr_next, [("3".to_string(), true)]);
        assert_eq!(app.ocr.iter().map(|v| v.text.as_str()).collect::<Vec<_>>(), ["0", "asked for", "newest"]);
    });
}

#[test]
fn the_log_follows_its_setting() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::the_log_follows_its_setting").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        for off in [true, false] {
            app.edit(cx, |s| s.disable_logging = off);
            assert_eq!(crate::applog::OFF.load(std::sync::atomic::Ordering::SeqCst), off);
        }
    });
}

/// (It would lie over what is captured.)
#[test]
fn a_text_waits_for_the_capture() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_text_waits_for_the_capture").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        crate::actions::set_busy(&app.shared, true);
        app.show_text("What the picture shows", "one".into(), false, false, cx);
        app.show_update_window(cx);
        assert!(app.front_later && app.update_later, "it came up into the capture");
        crate::actions::set_busy(&app.shared, false);
        app.handle_events(cx);
        assert!(!app.front_later && !app.update_later);
    });
}

#[test]
fn a_text_and_an_answer_both_wait() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_text_and_an_answer_both_wait").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        for (title, text) in [("Text from your screenshot", "open"), ("Text from your screenshot", "text"), ("What the picture shows", "answer")] {
            app.show_text(title, text.into(), false, true, cx);
        }
        assert_eq!(app.ocr.iter().map(|v| v.text.as_str()).collect::<Vec<_>>(), ["open", "text", "answer"]);
    });
}

/// The window waits for no drive: the editor stays as it is until the edit is saved, and keeps what couldn't be.
#[test]
fn an_edit_is_saved_beside_the_window() {
    let Some(home) = crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::an_edit_is_saved_beside_the_window") else { return };
    in_a_window(move |app, cx| {
        app.edit(cx, |s| s.screenshots_folder = home.join("shots").to_string_lossy().into_owned());
        // (A drive that is slow.)
        let slow = || {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            tasks::save_later(move || _ = wait.recv());
            go
        };
        let done = |app: &mut App, cx: &mut Context<App>| {
            let ed = app.editor.clone().unwrap();
            let img = ed.update(cx, |ed, _| ed.finish());
            app.editor_says(&ed, &crate::editor::Outcome::Done(img), cx);
        };
        Unsaved::EditedPicture.put(app, cx);
        let go = slow();
        done(app, cx);
        assert!(app.editor.is_some() && app.items.is_empty());
        // It couldn't be saved: it's as unsaved as before.
        let id = app.saving_edits[0].id;
        let trouble = tasks::Trouble { path: home.join("a.png"), error: std::io::ErrorKind::StorageFull.into() };
        app.edit_saved(tasks::Edited { id, img: Default::default(), done: tasks::Done::Not(trouble) }, cx);
        assert!(app.editor.is_some() && app.at_stake(cx).is_some() && app.saving_edits.is_empty());
        // Saved twice while the drive is slow, it's one picture, and the editor closes after it.
        done(app, cx);
        done(app, cx);
        drop(go);
        tasks::saves_done();
        app.handle_events(cx);
        assert!(app.editor.is_none() && app.items.iter().filter(|i| Path::new(&i.path).is_file()).count() == app.items.len());
        let saved = app.items.len();
        // Drawn on meanwhile: the editor stays with that.
        Unsaved::EditedPicture.put(app, cx);
        let go = slow();
        done(app, cx);
        app.editor.clone().unwrap().update(cx, |ed, _| ed.draw_something());
        drop(go);
        tasks::saves_done();
        app.handle_events(cx);
        assert!(app.items.len() == saved + 1 && app.editor.is_some() && app.at_stake(cx).is_some());
    });
}

/// Saved for its upload first, then more is asked of it, or the editor or all of Sharecrab goes.
#[test]
fn an_edit_that_is_being_saved_takes_more() {
    let Some(home) = crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::an_edit_that_is_being_saved_takes_more") else { return };
    in_a_window(move |app, cx| {
        app.edit(cx, |s| s.screenshots_folder = home.join("shots").to_string_lossy().into_owned());
        let begin = |app: &mut App, cx: &mut Context<App>, uploads: bool| {
            Unsaved::EditedPicture.put(app, cx);
            let (go, wait) = std::sync::mpsc::channel::<()>();
            tasks::save_later(move || _ = wait.recv());
            let ed = app.editor.clone().unwrap();
            let img = ed.update(cx, |ed, _| ed.finish());
            if uploads {
                app.editor_says(&ed, &crate::editor::Outcome::Upload(img.clone()), cx);
            }
            (go, ed, img)
        };
        // "Save" after "Upload": the same picture, and it's said.
        let (go, ed, img) = begin(app, cx, true);
        app.editor_says(&ed, &crate::editor::Outcome::Done(img), cx);
        drop(go);
        for _ in 0..2 {
            tasks::saves_done();
            app.handle_events(cx);
        }
        assert!(app.editor.is_none() && app.items.len() == 1 && app.saving_edits.is_empty());
        assert!(app.toasts.iter().any(|t| t.text.starts_with("Saved as")));
        // "Save changes" on the way out, and the editor is closed before that is done.
        let (go, ..) = begin(app, cx, false);
        app.leaving = Some(Leave::Quit);
        app.leave_editor(true, cx);
        app.editor_closing(cx);
        assert!(app.editor.is_none() && !app.quitting);
        drop(go);
        tasks::saves_done();
        app.handle_events(cx);
        assert!(app.quitting && app.items.len() == 2);
        // The end waits for an upload that begins only then.
        let (go, ..) = begin(app, cx, true);
        drop(go);
        tasks::saves_done();
        assert_eq!(app.settled(cx), Some(false));
        assert_eq!(app.settled(cx), Some(true));
    });
}

/// A name that isn't text makes no row for a file that doesn't exist.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_no_text_is_said() {
    use std::os::unix::ffi::OsStrExt;
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_name_that_is_no_text_is_said").is_none() {
        return;
    }
    let file = std::env::temp_dir().join(std::ffi::OsStr::from_bytes(b"sharecrab-\xe9.txt"));
    std::fs::write(&file, "x").unwrap();
    let shut = file.clone();
    in_a_window(move |app, cx| {
        app.toasts.clear();
        let before = app.items.len();
        app.upload_paths(&[shut]);
        until_said(app, cx);
        assert_eq!((app.items.len(), app.toasts.len()), (before, 1));
    });
    let _ = std::fs::remove_file(&file);
}

#[test]
fn the_picture_copied_last_stays() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::the_picture_copied_last_stays").is_none() {
        return;
    }
    in_a_window(|_, cx| {
        let (done, order) = std::sync::mpsc::channel();
        let (second, seen) = std::sync::mpsc::channel();
        let mut goes = [Err(seen), Ok(second)].into_iter();
        for n in [1, 2] {
            let (done, go) = (done.clone(), goes.next().unwrap());
            copy_a_picture(cx, "", move || {
                // (The first one takes long: the second could overtake it.)
                match go {
                    Ok(tell) => _ = tell.send(()),
                    Err(seen) => _ = seen.recv_timeout(Duration::from_millis(300)),
                }
                done.send(n).unwrap();
                Err("none".into())
            });
        }
        drop(done);
        assert_eq!(order.iter().collect::<Vec<_>>(), [1, 2]);
    });
}

#[test]
fn another_folder_is_told_after_exit() {
    let Some(home) = crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::another_folder_is_told_after_exit") else { return };
    in_a_window(move |app, cx| {
        app.edit(cx, |s| s.screenshots_folder = home.to_string_lossy().into_owned());
        Unsaved::EditedPicture.put(app, cx);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        tasks::save_later(move || _ = wait.recv());
        app.leaving = Some(Leave::Quit);
        app.leave_editor(true, cx);
        let id = app.saving_edits[0].id;
        let item = tasks::new_picture(&app.shared.settings(), &image::RgbaImage::new(4, 4), as_it_is("Edited")).unwrap().0;
        let done = tasks::Done::Saved(item, Some(("It is elsewhere.".into(), true)));
        app.edit_saved(tasks::Edited { id, img: Default::default(), done }, cx);
        drop(go);
        assert!(app.shared.settings().at_next_start.iter().any(|t| t.contains("elsewhere")));
    });
}

#[test]
fn another_folder_is_told_at_once_when_the_editor_stays() {
    let Some(home) = crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::another_folder_is_told_at_once_when_the_editor_stays") else { return };
    in_a_window(move |app, cx| {
        app.edit(cx, |s| s.screenshots_folder = home.to_string_lossy().into_owned());
        Unsaved::EditedPicture.put(app, cx);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        tasks::save_later(move || _ = wait.recv());
        app.leaving = Some(Leave::Quit);
        app.leave_editor(true, cx);
        let id = app.saving_edits[0].id;
        app.editor.clone().unwrap().update(cx, |ed, _| ed.draw_something());
        let item = tasks::new_picture(&app.shared.settings(), &image::RgbaImage::new(4, 4), as_it_is("Edited")).unwrap().0;
        let done = tasks::Done::Saved(item, Some(("It is elsewhere.".into(), true)));
        app.edit_saved(tasks::Edited { id, img: Default::default(), done }, cx);
        drop(go);
        assert!(app.editor.is_some() && app.shared.settings().at_next_start.is_empty());
    });
}

#[test]
fn a_tool_without_files_reads_none() {
    in_a_window(|app, cx| {
        app.tool_page.set_files(vec![PathBuf::from("/nowhere/a.png")]);
        app.tool_page.set_tool(crate::toolpage::Tool::Network);
        app.tool_page.ask_drive(cx);
        assert!(!app.tool_page.asks());
        app.tool_page.set_tool(crate::toolpage::Tool::Resize);
        app.tool_page.ask_drive(cx);
        assert!(app.tool_page.asks());
    });
}

#[test]
fn a_said_line_waits_once_for_the_next_start() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::a_said_line_waits_once_for_the_next_start").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        for _ in 0..2 {
            app.say_at_next_start("The drive is full.".into(), cx);
        }
        assert_eq!(app.shared.settings().at_next_start.len(), 1);
    });
}

#[test]
fn an_answered_update_question_stays_away() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::an_answered_update_question_stays_away").is_none() {
        return;
    }
    in_a_window(|app, cx| {
        crate::actions::set_busy(&app.shared, true);
        app.show_update_window(cx);
        app.update_hidden = true;
        crate::actions::set_busy(&app.shared, false);
        app.handle_events(cx);
        assert!(app.update_hidden && !app.update_later);
    });
}

/// Each part of Settings is a place of its own.
#[test]
fn back_returns_to_the_part_of_settings() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::ways_out::back_returns_to_the_part_of_settings").is_none() {
        return;
    }
    in_a_window(|app, _| {
        let of = |name: &str| SETTINGS.iter().position(|p| p.name == name).unwrap();
        let parts = ["Image", "Hotkeys", "Appearance", "Capture"].map(of);
        parts.iter().for_each(|i| app.open_settings(*i));
        for i in parts.iter().rev().skip(1) {
            app.go_back();
            assert_eq!(app.settings_index(), *i);
        }
        app.go_back();
        assert!(app.page == Page::Home);
        app.go_forward();
        assert_eq!(app.settings_index(), parts[0]);
    });
}
