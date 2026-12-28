//! Captures that could not be saved, and moving the screenshots folder.

use super::*;

/// One more box, for when those before it are closed. One of auto capture takes the place of the last one that waits:
/// else hours of it would fill the window. `opened`: the first one is open, and stays.
pub(super) fn wait_behind<T>(boxes: &mut std::collections::VecDeque<T>, opened: bool, new: T, by_itself: impl Fn(&T) -> tasks::ByItself) {
    if by_itself(&new) {
        let mut first = opened;
        boxes.retain(|b| std::mem::take(&mut first) || !by_itself(b));
    }
    boxes.push_back(new);
}

impl App {
    /// A capture is only in this window, because no folder takes it.
    pub(super) fn holds(&self) -> bool {
        self.waiting.as_ref().is_some_and(|w| !w.captures.is_empty())
    }

    /// A folder couldn't take a capture or a recording. One question for all of them, and what isn't
    /// saved waits here until there's room.
    pub(super) fn not_saved(&mut self, n: tasks::NotSaved, cx: &mut Context<Self>) {
        let code = n.code();
        // (Without the folder's name: from there on the log leaves everything out.)
        faults::log(code, if n.full { n.says.replacen(&*n.folder.to_string_lossy(), "the folder", 1) } else { n.says.clone() });
        let with_code = |says: String| format!("{says} Error code: {}.", code.text());
        let nothing = matches!(n.held, tasks::Held::Nothing);
        if nothing && self.quitting {
            return self.say_at_next_start(with_code(n.says), cx);
        }
        // Another folder took it: asked about once while this one is full, or not at all when the
        // folder just isn't there.
        if nothing && (!n.full || self.waiting.is_some() || self.full_told.as_ref() == Some(&n.folder)) {
            return self.fail(with_code(n.says));
        }
        let w = self.waiting.get_or_insert_with(|| Waiting { full: true, folder: PathBuf::new(), says: String::new(), captures: Vec::new(), size: 0, files: Vec::new(), open: false, shown: false, then: None });
        (w.full, w.folder, w.says) = (n.full, n.folder, n.says);
        match n.held {
            tasks::Held::Nothing => {}
            tasks::Held::Capture(c, size) => {
                // A series would fill the memory instead.
                if c.1.source == tasks::AUTO && crate::native::auto_capture_on() {
                    crate::native::run(Action::AutoCapture, false);
                }
                w.captures.push(crate::rescue::hold(c.0, c.1));
                w.size += size;
            }
            tasks::Held::Recording { files, rest } => w.files.push(Partial { files, rest }),
        }
        w.open = true;
        w.shown &= visible(self.hwnd);
        // (On the way out `end` shows it.)
        if !self.quitting {
            self.show_waiting(cx);
        }
        self.look_for_room(cx);
        cx.notify();
    }

    /// Bring the question forward, once. Never over a fullscreen game or a capture: it waits.
    pub(super) fn show_waiting(&mut self, cx: &Cx) {
        let Some(w) = self.waiting.as_mut().filter(|w| w.open && !w.shown) else { return };
        if crate::native::busy() || crate::gamecap::fullscreen_foreground().is_some() {
            return;
        }
        w.shown = true;
        self.bring_to_front(cx);
    }

    /// The window comes to the front for what was just put into it, or once no fullscreen program is there any more.
    pub(super) fn come_up(&mut self, cx: &mut Context<Self>) {
        self.front_later = true;
        self.come_up_now(cx);
    }

    /// The second half, looked at again after each capture and every minute.
    pub(super) fn come_up_now(&mut self, cx: &mut Context<Self>) {
        if self.update_later && !crate::native::busy() {
            self.update_later = false;
            // (The open window has asked meanwhile: not once more when it was answered, or is offered no longer.)
            if !self.update_hidden && self.offered().is_some() {
                self.show_update_window(cx);
            }
        }
        if self.back_later && !crate::native::busy() && crate::gamecap::fullscreen_foreground().is_none() {
            self.back_later = false;
            self.bring_to_front(cx);
        }
        // (Not into a capture either, which tells when it is over.)
        if self.front_later && !crate::native::busy() && crate::gamecap::fullscreen_foreground().is_none() {
            self.front_later = false;
            // (Unless it was opened and answered meanwhile.)
            if self.qr.is_some() || !self.ocr.is_empty() || !self.after_upload.is_empty() || !self.before_view.is_empty() {
                self.bring_to_front(cx);
            }
        }
    }

    pub(super) fn in_a_game(&self) -> bool {
        self.shared.settings().never_leave_fullscreen && crate::gamecap::fullscreen_foreground().is_some()
    }

    /// A text that was found or read. (In front of a game the window would throw it out of fullscreen: a message says
    /// it, and the text waits in the window.)
    pub(super) fn show_text(&mut self, title: &'static str, text: String, copied: bool, by_itself: tasks::ByItself, cx: &Cx) {
        let in_a_game = self.in_a_game();
        if in_a_game {
            crate::native::message(if copied { "Text copied" } else { title }, &format!("{} — open Sharecrab to see it all.", text.chars().take(80).collect::<String>()));
        }
        // (Behind one that is still open: words can be typed in it. Only one of the same kind gives way to a newer one.)
        wait_behind(&mut self.ocr, true, OcrView { title, text, copied, link: 0, by_itself }, |v| v.by_itself && v.title == title);
        if crate::native::busy() {
            self.front_later = true;
        } else if !in_a_game {
            self.bring_to_front(cx);
        }
    }

    pub(super) fn reopen_waiting(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.waiting.as_mut() {
            (w.open, w.shown) = (true, false);
        }
        self.show_waiting(cx);
        cx.notify();
    }

    /// The question is closed: captures go on waiting, a recording is kept as it is.
    pub(super) fn close_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.as_mut() else { return };
        (w.open, w.then) = (false, None);
        w.files.drain(..).for_each(|f| (f.rest)());
        if w.captures.is_empty() {
            self.full_told = w.full.then(|| w.folder.clone());
            self.waiting = None;
        }
        cx.notify();
    }

    /// Every few seconds, for as long as something waits.
    pub(super) fn look_for_room(&mut self, cx: &mut Context<Self>) {
        if self.waiting.as_ref().is_none_or(|w| w.captures.is_empty() && w.files.is_empty()) || std::mem::replace(&mut self.looking_for_room, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let asked = this.update(cx, |app, _| {
                let w = app.waiting.as_ref().filter(|w| !w.captures.is_empty() || !w.files.is_empty());
                app.looking_for_room = w.is_some();
                w.map(|w| (w.folder.clone(), if w.files.is_empty() { w.size } else { 0 }, !w.captures.is_empty()))
            });
            let Ok(Some((folder, size, other))) = asked else { break };
            let look = move || crate::savefile::takes(&folder, size) || other && tasks::other_folders().iter().any(|f| crate::savefile::takes(f, size));
            let room = faults::background(cx.background_executor(), Code::Folder, look).await == Some(true);
            if room && this.update(cx, |app, cx| app.save_waiting(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    /// There's room, or another folder: what waited is saved, with the steps that were left.
    pub(super) fn save_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.take() else { return };
        w.files.into_iter().for_each(|f| (f.rest)());
        if w.captures.is_empty() {
            return self.answered(w.then, cx);
        }
        let (shared, then) = (self.shared.clone(), w.then);
        let (tx, saved) = std::sync::mpsc::channel();
        crate::working::spawn_as(Code::Capture, move || {
            let done = w.captures.into_iter().map(|(img, p)| crate::rescue::let_go(img, p)).filter_map(|(img, p)| faults::run(Code::Capture, || tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, p.steps.unwrap_or_default()))).filter(|saved| *saved).count();
            match done {
                0 => {}
                1 => shared.send(Event::Status("Your capture is saved now.".into())),
                n => shared.send(Event::Status(format!("Your {n} captures are saved now."))),
            }
            let _ = tx.send(());
        });
        // (Without an answer the job broke off: whoever waits goes on all the same.)
        in_background_as(cx, Code::Capture, move || _ = saved.recv(), move |app, _, cx| {
            app.handle_events(cx);
            // It didn't work after all: it's asked about again, and Exit waits for that.
            match app.waiting.as_mut().filter(|w| !w.captures.is_empty()) {
                Some(w) if !app.quitting => w.then = then,
                _ => app.answered(then, cx),
            }
        });
    }

    /// Another screenshots folder ("": Sharecrab's own). Then it's asked whether earlier captures move too.
    pub(super) fn change_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        let before = self.shared.settings().screenshots_root();
        self.edit(cx, |s| s.screenshots_folder = folder);
        self.full_told = None;
        let leaves = self.waiting.as_ref().is_some_and(|w| w.then.is_some());
        self.save_waiting(cx);
        if !leaves {
            self.folder_changed(before, cx);
        }
    }

    /// The screenshots folder was another one before: its pictures can move along.
    pub(super) fn folder_changed(&mut self, before: PathBuf, cx: &mut Context<Self>) {
        let to = self.shared.settings().screenshots_root();
        // (The same one again goes on with a move that failed.)
        if before == to && self.move_from.is_empty() {
            return;
        }
        if before != to && !self.move_from.contains(&before) {
            self.move_from.push(before);
        }
        match &self.moving {
            // It ends first, unless its folder is the chosen one again.
            Some(m) => m.control.stop.store(m.to != to, std::sync::atomic::Ordering::Relaxed),
            None => self.ask_to_move(cx),
        }
    }

    /// "Move your old pictures too?", when there are any.
    pub(super) fn ask_to_move(&mut self, cx: &mut Context<Self>) {
        self.move_asked = None;
        let (mut from, to) = (self.move_from.clone(), self.shared.settings().screenshots_root());
        let items = self.items.clone();
        let look = move || {
            from.retain(|f| !movefiles::same_place(f, &to));
            Some((movefiles::look_over(&movefiles::lying_in(&items, &from, &to), &to), from, to))
        };
        in_background(cx, look, |app, (found, from, to), _| {
            // (Changed again meanwhile.)
            if app.quitting || app.moving.is_some() || app.shared.settings().screenshots_root() != to {
                return;
            }
            if found.files == 0 {
                return app.move_from.clear();
            }
            match found.too_little {
                Some((needed, free)) => app.toast(format!("Your old pictures stay where they are. To move them, the new folder needs {} and has {} free.", human_size(needed), human_size(free)), true),
                None => app.move_asked = Some((from, to, found)),
            }
        });
    }

    pub(super) fn start_move(&mut self, from: Vec<PathBuf>, to: PathBuf) {
        if self.moving.is_some() {
            return;
        }
        let data = settings::data_dir();
        let alone = match crate::native::alone() {
            Ok(a) => a,
            // (The question stays, to try again.)
            Err(other) => return self.toast(format!("Close {other} first."), true),
        };
        self.move_asked = None;
        // One that waited for its drive.
        let mut held = Holding { app: self, old: Vec::new() };
        if let Repaired::Waits(why) = movefiles::repair(&mut held, &data, &to) {
            return self.fail(why);
        }
        self.move_from.clear();
        let control = Arc::new(movefiles::Control::default());
        self.moving = Some(Moving { control: control.clone(), from: from.clone(), to: to.clone(), places: None });
        let (ask, end) = (self.shared.clone(), self.shared.clone());
        let mover = movefiles::Mover {
            from,
            to,
            data,
            control,
            ask: Box::new(move |job| ask.send(Event::Move(job))),
            #[cfg(test)]
            copy: false,
        };
        crate::working::spawn_as(Code::MoveFiles, move || {
            let report = mover.run();
            drop(alone);
            end.send(Event::MoveEnded(report));
        });
    }

    pub(super) fn move_ended(&mut self, r: movefiles::Report, cx: &mut Context<Self>) {
        let was = self.moving.take();
        // (No names of folders in the log.)
        crate::applog::line(&format!("Moved {} files to the new folder; {} in use, {} not moved{}", r.moved, r.in_use, r.failed, if r.early.is_some() { ", ended early" } else { "" }));
        self.look_for_files(cx);
        let changed = !self.move_from.is_empty();
        match r.says() {
            Some(_) if matches!(r.early, Some(movefiles::Early::Gone(_))) && movefiles::was_told(&settings::data_dir()) => {}
            Some((says, true)) => {
                // (Without the folder's name: from there on the log leaves everything out.)
                let cause = match &r.early {
                    Some(movefiles::Early::Full(_)) => "the drive is full",
                    Some(movefiles::Early::Gone(_)) => "the drive is gone",
                    _ => &says,
                }
                .to_string();
                faults::report_as(Code::MoveFiles, says, cause);
            }
            // (Stopped for another folder: the next question says enough.)
            Some((says, false)) if !changed || r.early.is_none() => self.toast(says, false),
            _ => {}
        }
        // What is still in this one's old folders is asked about with the next folder, or this one chosen again,
        // unless a click on Stop said no to that.
        let left = r.early.is_none() && r.in_use + r.failed > 0 || r.early.as_ref().is_some_and(|e| changed || *e != movefiles::Early::Stopped);
        for f in was.filter(|_| left).into_iter().flat_map(|m| m.from) {
            if !self.move_from.contains(&f) {
                self.move_from.push(f);
            }
        }
        if changed {
            self.ask_to_move(cx);
        }
    }

    /// "Discard": all that waits goes, also what there is of a recording, and nothing follows.
    pub(super) fn discard_waiting(&mut self, cx: &mut Context<Self>) {
        let Some(w) = self.waiting.take() else { return };
        for (file, id) in w.files.into_iter().flat_map(|f| f.files) {
            match self.change_picture(&file, || std::fs::remove_file(&file)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => self.toast(format!("Couldn't delete {}: {e}", file.display()), true),
                _ => {
                    crate::unfinished::forget(&file);
                    self.remove_items(&id.into_iter().collect(), None, cx);
                }
            }
        }
        self.answered(w.then, cx);
    }

    /// Nothing waits any more: on with Exit, if that was asked.
    pub(super) fn answered(&mut self, then: Option<Leave>, cx: &mut Context<Self>) {
        if self.quitting {
            self.edit(cx, |s| s.at_next_start.retain(|t| !t.ends_with(LOST)));
            hide(self.hwnd);
            self.end(cx);
        } else if let Some(to) = then {
            self.leave_all(to, cx);
        }
        cx.notify();
    }

    /// Something didn't work: said in the window, or as a Windows notification.
    pub(super) fn fail(&mut self, says: String) {
        with_the_last(&mut self.failure, &says);
        self.toast(says, true);
        self.tell_failure();
    }

    /// What went wrong while the window isn't there to say it: a Windows notification, unless those
    /// are off. Never over a fullscreen game: it waits until that's gone.
    pub(super) fn tell_failure(&mut self) {
        let shown = visible(self.hwnd) && !window::minimised(self.hwnd);
        self.failure_covered &= shown && !self.failure.is_empty();
        if shown && !self.failure.is_empty() && crate::gamecap::fullscreen_foreground().is_some() {
            // (The window is there, but behind the game: said again after it.)
            self.failure_covered = true;
        } else if shown && std::mem::take(&mut self.failure_covered) {
            let says = std::mem::take(&mut self.failure).join("\n");
            self.toast(says, true);
        } else if shown || !self.shared.settings().show_notification {
            self.failure.clear();
        // (During a capture the window can be away for a moment.)
        } else if !self.failure.is_empty() && !crate::native::busy() && crate::gamecap::fullscreen_foreground().is_none() {
            let says = told_together(&std::mem::take(&mut self.failure));
            // The same again and again, as by auto capture: once a minute.
            if !self.failure_told.as_ref().is_some_and(|(told, at)| *told == says && at.elapsed().as_secs() < 60) {
                crate::native::failure(&says);
                self.failure_told = Some((says, Instant::now()));
            }
        }
    }
}

/// Adds this to what went wrong with nobody told yet: each once, and the last three.
fn with_the_last(all: &mut Vec<String>, says: &str) {
    all.retain(|before| before != says);
    all.push(says.into());
    all.drain(..all.len().saturating_sub(3));
}

/// In one message, each with its share of the 255 letters that Windows shows.
fn told_together(all: &[String]) -> String {
    let share = (255 / all.len().max(1)).saturating_sub(2);
    let cut = |says: &String| {
        let mut left = share;
        let fits: String = says.chars().take_while(|c| left.checked_sub(c.len_utf16()).inspect(|l| left = *l).is_some()).collect();
        if all.len() > 1 && fits.len() < says.len() { fits + "\u{2026}" } else { says.clone() }
    };
    all.iter().map(cut).collect::<Vec<_>>().join("\n")
}

#[test]
fn several_failures_are_told_together() {
    let told = told_together(&["a".repeat(200), "b".repeat(200), "c".repeat(200)]);
    assert!(told.encode_utf16().count() <= 255 && ["a", "b", "c"].iter().all(|x| told.contains(&x.repeat(80))), "{told}");
    assert_eq!(told_together(&["a".repeat(300)]).len(), 300);
    let mut all = Vec::new();
    ["one", "two\nlines", "one", "three", "four"].iter().for_each(|says| with_the_last(&mut all, says));
    assert_eq!(all, ["one", "three", "four"]);
    with_the_last(&mut all, "a\nb\nc\nd");
    assert_eq!(all, ["three", "four", "a\nb\nc\nd"]);
}
