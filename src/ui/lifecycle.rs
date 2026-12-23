//! Closing, quitting, the tray, and taking a picture of the screen.

use super::*;

impl App {
    // ------------------------------------------------------------- closing, the tray

    /// The window's close button. Returns whether the window really goes.
    pub(super) fn closing(&mut self, cx: &mut Context<Self>) -> bool {
        // (Closing the test build ends it: the hotkeys are the installed one's again.)
        if !cfg!(debug_assertions) && self.shot.is_none() && self.shared.settings().close_to_tray && crate::native::running() {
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
        if std::mem::replace(&mut self.quitting, true) {
            return;
        }
        hide(self.hwnd);
        self.close_pins(cx);
        // (It goes on at the next start.)
        if let Some(m) = &self.moving {
            m.control.quit.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if self.shot.is_some() {
            return cx.quit();
        }
        self.shared.settings().save();
        if self.recording || tasks::working() {
            crate::updates::only_setup(crate::updates::FINISHING);
        }
        self.end(cx);
    }

    /// End when all work is done. A capture that no folder takes keeps the window open: `end` again
    /// when that's answered.
    pub(super) fn end(&mut self, cx: &mut Context<Self>) {
        let done = cx.background_executor().spawn(async {
            crate::native::shutdown();
            tasks::finish_work();
        });
        cx.spawn(async move |this, cx| {
            done.await;
            let _ = this.update(cx, |app, cx| {
                // What it brought goes into the history.
                app.handle_events(cx);
                if app.holds() {
                    // (Also when it can wait: Windows may end Sharecrab meanwhile.)
                    let says = app.waiting.as_ref().map(|w| format!("{} {LOST}", w.says)).unwrap_or_default();
                    app.say_at_next_start(says, cx);
                    if !app.forced {
                        return app.show_waiting(cx);
                    }
                }
                // A recording that had no room for more is kept, and what comes after it is done first.
                if let Some(w) = app.waiting.take().filter(|w| !w.files.is_empty()) {
                    if w.captures.is_empty() {
                        app.say_at_next_start(w.says, cx);
                    }
                    w.files.into_iter().for_each(|f| (f.rest)());
                    return app.end(cx);
                }
                // Questions nobody can answer any more: the files stay, and the next start says so.
                let left: Vec<String> = app.before_view.drain(..).map(|v| v.item.file_name()).collect();
                if !left.is_empty() {
                    let what = if let [one] = &left[..] { format!("{one} was") } else { format!("{} files were", left.len()) };
                    // (The log gets no file names.)
                    crate::applog::line(&format!("Error: closed with {} unanswered upload question{}", left.len(), s_of(left.len())));
                    app.edit(cx, |s| s.at_next_start.push(format!("{what} not uploaded: Sharecrab closed before you answered. Every file is kept.")));
                }
                cx.quit();
            });
        })
        .detach();
    }

    /// Close the window to the tray. The first time ever, a notification says Sharecrab still runs there.
    pub(super) fn hide_to_tray(&mut self, cx: &mut Context<Self>) {
        hide(self.hwnd);
        self.thumbs.clear(cx);
        self.search.let_go();
        if !self.shared.settings().told_about_tray {
            self.edit(cx, |s| s.told_about_tray = true);
            crate::native::message("Still running in the tray", "Hotkeys keep working. Right-click the tray icon for the menu or to exit.");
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
                unsafe { crate::native::center_window(hwnd as _) };
            }
            raise_window(hwnd);
        });
    }

    // ------------------------------------------------------------- pictures of the app

    /// `--screenshot`: a picture of the window, then the end. A test build also plays
    /// SHARECRAB_PREVIEW_INPUT first, one step per `;`: `click 100,200`, `rclick x,y`,
    /// `dclick x,y`, `move x,y`, `drag x,y,x,y`, `wheel x,y,lines`, `back x,y`, `key ctrl-z`,
    /// `type some text`, `wait 300` (two clicks on one spot: wait 600 between them). Nothing touches the real pointer or keyboard.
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
                            Played::Pointer(what, with, at) => point_at(hwnd, what, with, at, window.scale_factor()),
                            Played::Key(k) => {
                                // (A control is pressed as the key comes up.)
                                let vk = ["enter", "space", "tab", "up", "down", "left", "right"].iter().position(|n| *n == k.key).map(|i| [0x0D, 0x20, 0x09, 0x26, 0x28, 0x25, 0x27][i]);
                                window.dispatch_keystroke(k, cx);
                                if let Some(vk) = vk {
                                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYUP, vk, 0) };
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
            let picture = cx.background_executor().spawn(async move {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Some(img) = client_picture(alone.unwrap_or(hwnd)) {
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
