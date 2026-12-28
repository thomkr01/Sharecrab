//! Closing, quitting, the tray, and taking a picture of the screen.

use super::*;

/// Wait for all work: a capture is made and saved, a recording finished. `cut_off`: nothing can be
/// picked on the screen any more.
fn finish(cut_off: bool) {
    if !cut_off {
        crate::actions::all_done(Duration::from_secs(180));
    }
    crate::native::shutdown();
    // (Before the wait too: the computer can go off during it.)
    crate::unfinished::called_off();
    crate::working::finish_work();
    crate::unfinished::called_off();
}

impl App {
    // ------------------------------------------------------------- closing, the tray

    /// The window's close button. Returns whether the window really goes.
    pub(super) fn closing(&mut self, cx: &mut Context<Self>) -> bool {
        // (Closing the test build ends it: the hotkeys are the installed one's again.)
        if !cfg!(debug_assertions) && !self.quitting && self.shot.is_none() && self.shared.settings().close_to_tray && crate::native::works_unseen() {
            // The tray menu has Exit.
            self.hide_to_tray(cx);
            // Closed with X: it opens in the middle of the screen next time.
            crate::native::center_next_show();
            return false;
        }
        self.leave_all(Leave::Quit, cx);
        false
    }

    /// Out of sight at once, and gone when what still runs (a recording, an upload) is finished.
    pub(super) fn quit(&mut self, cx: &mut Context<Self>) {
        if crate::native::signing_out() {
            // (Also when Exit waits for it already.)
            self.give_up_delayed(cx);
        }
        if std::mem::replace(&mut self.quitting, true) {
            return;
        }
        crate::rescue::leaving();
        self.leave_faults();
        hide(self.hwnd);
        self.close_pins(cx);
        self.leave_move();
        if self.shot.is_some() {
            return cx.quit();
        }
        self.keep_style(cx);
        self.keep_last_changes(cx);
        self.shared.save();
        if self.at_work() || self.holds() {
            crate::updates::only_setup(crate::updates::FINISHING);
        }
        // (After the other: a start between the two waits long enough.)
        crate::updates::only_setup(crate::updates::LEAVING);
        self.end(cx);
    }

    /// The files that are being moved: that goes on at the next start.
    fn leave_move(&self) {
        if let Some(m) = &self.moving {
            m.control.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// End when all work is done. A capture that no folder takes keeps the window open: `end` again
    /// when that's answered.
    pub(super) fn end(&mut self, cx: &mut Context<Self>) {
        let cut_off = crate::native::signing_out();
        let done = faults::background(cx.background_executor(), Code::Program, move || finish(cut_off));
        cx.spawn(async move |this, cx| {
            done.await;
            let _ = this.update(cx, |app, cx| match app.settled(cx) {
                Some(true) => {
                    app.ended = true;
                    cx.quit();
                }
                Some(false) => app.end(cx),
                None => app.show_waiting(cx),
            });
        })
        .detach();
    }

    /// Windows ends the window system without `quit`, when it signs out or shuts down: everything is
    /// saved and finished before this returns, as the program is gone right after.
    pub(super) fn cut_off(&mut self, cx: &mut Context<Self>) {
        if self.ended || self.shot.is_some() {
            return;
        }
        (self.quitting, self.forced, self.ended) = (true, true, true);
        crate::rescue::leaving();
        self.leave_faults();
        self.leave_move();
        self.handle_events(cx);
        self.save_all(cx);
        self.give_up_delayed(cx);
        self.keep_style(cx);
        self.keep_last_changes(cx);
        self.shared.save();
        loop {
            finish(true);
            if self.settled(cx) != Some(false) {
                return;
            }
        }
    }

    /// Windows doesn't wait for a capture's delay: the next start says what became of it.
    fn give_up_delayed(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = crate::actions::give_up_delayed() {
            self.say_at_next_start(format!("\"{}\" wasn't done: your PC signed out or shut down before its delay was over.", action.label()), cx);
        }
    }

    /// All work is done: is that the end? Some(false): there is more work now. None: a capture that no
    /// folder takes needs an answer.
    pub(super) fn settled(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        // What it brought goes into the history.
        self.handle_events(cx);
        if self.holds() {
            // (Also when it can wait: Windows may end Sharecrab meanwhile.)
            let says = self.waiting.as_ref().map(|w| format!("{} {LOST}", w.says)).unwrap_or_default();
            if !self.forced {
                self.keep_for_next_start(says, cx);
                return None;
            }
            self.say_at_next_start(says, cx);
        }
        // A recording that had no room for more is kept, and what comes after it is done first.
        if let Some(w) = self.waiting.take().filter(|w| !w.files.is_empty()) {
            if w.captures.is_empty() {
                self.say_at_next_start(w.says, cx);
            }
            w.files.into_iter().for_each(|f| (f.rest)());
            return Some(false);
        }
        if std::mem::take(&mut self.more_to_do) {
            return Some(false);
        }
        // Questions nobody can answer any more: the files stay, and the next start says so.
        let left: Vec<String> = self.before_view.drain(..).flat_map(|v| v.items).map(|i| i.file_name()).collect();
        if !left.is_empty() {
            let what = if let [one] = &left[..] { format!("{one} was") } else { format!("{} files were", left.len()) };
            // (The log gets no file names.)
            crate::applog::line(&format!("Error: closed with {} unanswered upload question{}", left.len(), s_of(left.len())));
            self.edit(cx, |s| s.at_next_start.push(format!("{what} not uploaded: Sharecrab closed before you answered. Every file is kept.")));
        }
        if tasks::saving() {
            self.say_at_next_start("A picture was still being saved when Sharecrab closed, as its folder didn't answer. It can be missing.".into(), cx);
        }
        if !history::leave() {
            self.say_at_next_start("The last changes to your history couldn't be saved. Every file is kept.".into(), cx);
        }
        Some(true)
    }

    /// Close the window to the tray. The first time ever, a notification says Sharecrab still runs there.
    pub(super) fn hide_to_tray(&mut self, cx: &mut Context<Self>) {
        hide(self.hwnd);
        self.thumbs.clear(cx);
        self.search.let_go();
        self.fault_left(cx);
        if !self.shared.settings().told_about_tray {
            self.edit(cx, |s| s.told_about_tray = true);
            let (title, how) = crate::native::still_runs();
            crate::native::message(title, how);
        }
    }

    /// Show the main window (it may be hidden in the tray) so a result can be seen.
    pub(super) fn bring_to_front(&mut self, cx: &Cx) {
        // (On the way out only for what can't be left behind.)
        if self.shot.is_some() || self.quitting && self.waiting.is_none() {
            return;
        }
        let hwnd = self.hwnd;
        outside(cx, move || {
            // Closed with X before: back in the middle of the screen.
            if crate::native::take_center_next() {
                window::center(hwnd);
            }
            raise_window(hwnd);
        });
    }

    // ------------------------------------------------------------- pictures of the app

    /// `--screenshot`: a picture of the window, then the end. A test build also plays
    /// SHARECRAB_PREVIEW_INPUT first, one step per `;`: `click 100,200`, `rclick x,y`,
    /// `dclick x,y`, `move x,y`, `drag x,y,x,y`, `wheel x,y,lines`, `back x,y`, `key ctrl-z`,
    /// `type some text`, `wait 300` (two clicks on one spot: wait 600 between them). Nothing touches the real pointer or keyboard.
    #[cfg(windows)]
    pub(super) fn take_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.shot.clone() else { return };
        let hwnd = self.hwnd;
        if std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some() {
            // A check of the tray (main window hidden): the update window comes as at start-up.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let _ = this.update(cx, |app, cx| app.show_update_window(cx));
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = std::fs::write(path.with_extension("hidden-ok"), "ok");
                let _ = this.update(cx, |app, cx| app.quit(cx));
            })
            .detach();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            if cfg!(debug_assertions) {
                for step in std::env::var("SHARECRAB_PREVIEW_INPUT").unwrap_or_default().split(';') {
                    let step = step.trim_start();
                    let wait = step.strip_prefix("wait ").and_then(|n| n.trim().parse().ok()).unwrap_or(120);
                    for event in preview_input(step) {
                        let _ = cx.update(|window, cx| match event {
                            Played::Pointer(what, with, at) => window::point_at(hwnd, what, with, at, window.scale_factor()),
                            Played::Key(k) => {
                                // (A control is pressed as the key comes up.)
                                let vk = ["enter", "space", "tab", "up", "down", "left", "right"].iter().position(|n| *n == k.key).map(|i| [0x0D, 0x20, 0x09, 0x26, 0x28, 0x25, 0x27][i]);
                                window.dispatch_keystroke(k, cx);
                                if let Some(vk) = vk {
                                    window::key_up(hwnd, vk);
                                }
                            }
                        });
                        cx.background_executor().timer(Duration::from_millis(30)).await;
                    }
                    cx.background_executor().timer(Duration::from_millis(wait)).await;
                }
            }
            // The update window on its own, when it's open (the card while an update downloads).
            let alone = this.update(cx, |app, cx| app.update_window.and_then(|w| w.update(cx, |_, window, _| hwnd_of(window)).ok())).ok().flatten();
            let picture = faults::background(cx.background_executor(), Code::Background, move || {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Some(img) = window::client_picture(alone.unwrap_or(hwnd)) {
                    let (w, h) = img.dimensions();
                    let _ = img.save(&path);
                    // Layout facts beside the picture (the values check reads them).
                    let menu = MENU_SHOWN_PX.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = std::fs::write(path.with_extension("layout.json"), format!("{{\"menu_width\": {menu}, \"width\": {w}, \"height\": {h}}}"));
                }
            });
            picture.await;
            let _ = this.update(cx, |app, cx| app.quit(cx));
        })
        .detach();
    }
}
