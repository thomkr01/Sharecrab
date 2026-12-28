//! Looking for a new version and installing it.

use super::*;
use crate::updates::NotStarted;

/// What each choice of "When an update is found" does (settings::UPDATE_WHEN), said under it.
pub(super) const UPDATE_WHEN_TEXT: [&str; 4] = [
    "Only a dot on the tray icon.",
    crate::sys::words::UPDATE_NOTIFIES,
    "Downloads, then tells you. You choose when to install.",
    crate::sys::words::UPDATES_UNSEEN,
];

/// The release was taken back.
const GONE: &str = "That version isn't offered any more.";

impl App {
    /// This copy installs updates by itself ("Update silently in the background" on, the installed release).
    pub(super) fn updates_itself(&self) -> bool {
        let s = self.shared.settings();
        let failed = s.update_failed.is_some() && s.update_failed == self.offered();
        self.shot.is_none() && s.auto_install_update && !failed && crate::updates::can_self_update()
    }

    /// A downloaded update waiting, and Sharecrab updating by itself: installed now if nothing is
    /// going on that it would show on (its window in the tray, no recording, no editor, question or
    /// pinned picture open); otherwise looked at again in a minute.
    pub(super) fn silent_update(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.update_ready.clone() else { return };
        // Started once: the setup is already replacing this copy.
        if crate::updates::started() || !self.updates_itself() || self.update_downloading {
            return;
        }
        let busy = self.at_work()
            || crate::updates::preparing()
            || crate::updates::asked_a_moment_ago()
            || self.editor.is_some()
            || self.opening > 0
            || OPENING.with_borrow(|o| !o.is_empty())
            || self.leaving.is_some()
            || self.waiting.is_some()
            || self.move_asked.is_some()
            || !self.reviews.is_empty()
            || !self.after_view.is_empty()
            || !self.before_view.is_empty()
            // What waits for the end of a game, and what was read or typed.
            || !self.failure.is_empty()
            || !self.after_upload.is_empty()
            || self.qr.is_some()
            || !self.ocr.is_empty()
            || self.clip.is_some()
            || self.text_upload.is_some()
            || self.link_upload.is_some()
            || self.report.is_some()
            || !self.pins.is_empty()
            // Another window of its own, as the viewer's.
            || cx.windows().len() > 1;
        // (It takes some milliseconds to look for viewers, and this can be called for every picture that is drawn.)
        if busy || self.viewer_looked.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.viewer_looked = Some(std::time::Instant::now());
        // A video or GIF, or an edit of one being saved, in a program of its own. (Said on About.)
        let open = std::env::current_exe().is_ok_and(|exe| crate::takeover::viewer_open(&exe));
        if open != std::mem::replace(&mut self.waits_for_viewer, open) {
            if open {
                crate::applog::line(&format!("The update to {v} waits until the viewer is closed."));
            }
            cx.notify();
        }
        // (A game in front is fine: the install shows nothing and Sharecrab starts again hidden.)
        if open || visible(self.hwnd) {
            return;
        }
        // Only a version that is still offered. What the person does until the answer comes counts too: from the
        // start again then.
        let shared = self.shared.clone();
        if !crate::updates::surely_offered(&v) {
            if !std::mem::replace(&mut self.update_asked, true) {
                let version = v.clone();
                in_background_as(cx, Code::Update, move || crate::updates::still_offered(&shared, &v), move |app, said, cx| {
                    app.update_asked = false;
                    match said {
                        Some(Ok(())) => {
                            app.viewer_looked = None;
                            app.silent_update(cx);
                        }
                        Some(Err(gone)) => app.update_gone(gone, &version),
                        None => {}
                    }
                });
            }
            return;
        }
        // The setup replaces this copy and starts the new one in the tray. (In the background: a package
        // is unpacked first.)
        let version = v.clone();
        in_background(cx, move || Some(crate::updates::apply_pending(&version, true)), move |app, setup, _| {
            // Not tried again by itself.
            let failed = |shared: &tasks::Shared, v: String| shared.change(|s| s.update_failed = Some(v));
            match setup {
                Ok(mut setup) => {
                    crate::applog::line(&format!("Updating by itself to {v}"));
                    // Still here when the setup has ended: it couldn't install.
                    let shared = app.shared.clone();
                    faults::spawn(Code::Update, move || {
                        let how = setup.wait();
                        faults::report_as(Code::Update, format!("The update to {v} didn't go through."), format!("the setup ended: {how:?}"));
                        failed(&shared, v);
                        crate::updates::stopped();
                    });
                }
                Err(NotStarted::Failed) => {
                    faults::report(Code::Update, "It couldn't be started.");
                    failed(&app.shared, v);
                }
                Err(gone) => app.update_gone(gone, &v),
            }
        });
    }

    /// The waiting update isn't offered any more: it's forgotten here too. A newer one is fetched as any other.
    fn update_gone(&mut self, why: NotStarted, version: &str) {
        if let NotStarted::Gone(newer) = why {
            (self.update_ready, self.update) = (None, None);
            crate::native::no_update_notice();
            match newer {
                // (The same version again, as something takes its file away: that waits for the next hour.)
                Some(r) if r.version == version => {}
                Some(_) => crate::updates::check_now(),
                None => self.update_note = Some(GONE.into()),
            }
        }
    }

    /// A recording, a capture, an upload or a file being saved.
    pub(super) fn at_work(&self) -> bool {
        self.recording || crate::actions::at_work()
    }

    /// Once the window is open after an update, "Sharecrab is updated" is said there.
    pub(super) fn look_for_installed(&mut self) {
        if self.installed_note.is_some() || self.shot.is_some() || !visible(self.hwnd) {
            return;
        }
        let Some(v) = self.shared.settings.lock().ok().and_then(|mut s| s.update_installed.take()) else { return };
        let shared = self.shared.clone();
        crate::working::spawn_as(Code::Lists, move || shared.save());
        // (The setup may have been stopped before it was done.)
        if !crate::updates::newer(&v, &crate::updates::shown_version()) {
            self.installed_note = Some(v);
        }
    }

    /// The version the update window offers, when there's one to offer.
    pub(super) fn offered(&self) -> Option<String> {
        match (&self.update_ready, &self.update) {
            (Some(v), _) => Some(v.clone()),
            (None, Some(r)) if r.setup.is_some() => Some(r.version.clone()),
            _ => None,
        }
    }

    /// Install the new version: the downloaded one, or download it first. Sharecrab restarts with it,
    /// where its window is now.
    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        if crate::install::held_by_videos() {
            // The update would stop an open video: it's closed first, and asks if an edit isn't saved.
            if !std::mem::replace(&mut self.closing_videos, true) {
                in_background_as(cx, Code::Update, crate::install::close_videos, |app, closed, cx| {
                    app.closing_videos = false;
                    match closed {
                        Some(true) => app.install_update(cx),
                        Some(false) => app.toast("A video is still open: the update would stop it.", true),
                        None => {}
                    }
                });
            }
            return;
        }
        let place = crate::native::place_of(self.hwnd);
        let page = format!("{:?}", self.page);
        self.edit(cx, |s| (s.after_update_window, s.after_update_page) = (place, Some(page)));
        self.leave_all(Leave::Install, cx);
        cx.notify();
    }

    /// The update that Sharecrab's window was closed for isn't installed: its card goes, and the window comes back.
    pub(super) fn update_ended(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.update_downloading) {
            return;
        }
        if let Ok(mut v) = dialogs::UPDATE_INSTALLING.lock() {
            *v = None;
        }
        self.update_hidden = true;
        // (An older one that waited made room for the one that didn't come.)
        if self.update_ready.is_some() {
            self.update_ready = crate::updates::pending();
        }
        // (Not into a capture, and not over a game.)
        self.back_later = crate::native::busy();
        if !self.back_later && crate::gamecap::fullscreen_foreground().is_none() {
            self.bring_to_front(cx);
        }
    }

    pub(super) fn install_now(&mut self, cx: &mut Context<Self>) {
        // What runs is finished first. (Then again from the start: a picture may be open by then.)
        if self.at_work() {
            if !std::mem::replace(&mut self.install_waits, true) {
                self.update_hidden = true;
                self.toast("The update starts when Sharecrab has finished what it's doing.", false);
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let goes_on = this.update(cx, |app, cx| {
                        let ready = !app.at_work();
                        if ready {
                            app.install_waits = false;
                            app.install_update(cx);
                        }
                        !ready
                    });
                    if !goes_on.unwrap_or(false) {
                        break;
                    }
                })
                .detach();
            }
            return;
        }
        let shared = self.shared.clone();
        if !crate::updates::can_self_update() {
            self.update_hidden = true;
            let Some(r) = self.update.clone().filter(|r| r.setup.is_some()) else { return };
            if cfg!(debug_assertions) {
                self.toast("The test build doesn't update: the setup would change the installed Sharecrab.", false);
            } else {
                // Not the installed copy (one run from elsewhere): its setup opens.
                #[cfg(windows)]
                faults::spawn(Code::Download, move || {
                    if faults::attempt(Code::Download, || crate::updates::download_and_run(&r)).is_some() {
                        shared.send(tasks::Event::Status("The new version's setup is open.".into()));
                    }
                });
                // (Its package holds its own way to install it.)
                #[cfg(not(windows))]
                tasks::open_url(&r.page);
            }
            return;
        }
        let Some(mut version) = self.offered() else { return };
        let mut download = if self.update_ready.is_some() { None } else { self.update.clone().filter(|r| r.setup.is_some()) };
        // Sharecrab's window closes. The update card shows the download, then the new version's setup
        // shows the install on a card in the same place, closes this copy and starts the new one.
        self.update_downloading = true;
        self.update_hidden = false;
        window::gives_way_to_card(self.hwnd);
        self.open_update_window(cx);
        faults::spawn(Code::Update, move || {
            match crate::updates::still_offered(&shared, &version) {
                // (Offline: the person asked for it, and its file was checked.)
                Ok(()) | Err(NotStarted::Unknown) => {}
                // A newer one is there instead.
                Err(NotStarted::Gone(Some(r))) => {
                    version = r.version.clone();
                    download = Some(*r);
                }
                Err(_) => return shared.send(Event::NoUpdate(GONE.into())),
            }
            if let Some(r) = download {
                let Some(setup) = faults::attempt(Code::Download, || crate::updates::download(&r, &crate::updates::folder())) else { return };
                // (While this copy still takes captures.)
                crate::updates::prepare(&setup);
            }
            if let Ok(mut v) = dialogs::UPDATE_INSTALLING.lock() {
                *v = Some(version.clone());
            }
            // (Started by a hotkey during the download.)
            while crate::actions::at_work() {
                std::thread::sleep(Duration::from_millis(100));
            }
            let mut setup = match crate::updates::apply_pending(&version, false) {
                Ok(setup) => setup,
                Err(NotStarted::Already) => return,
                Err(_) => return faults::report(Code::Update, "It couldn't be started."),
            };
            // The setup closes this copy. When it ends before that, nothing was installed, and this copy
            // stays, with its window back.
            let how = setup.wait();
            crate::updates::stopped();
            faults::report_as(Code::Update, "", format!("the setup ended: {how:?}"));
        });
    }

    /// Show the update window now when nothing fullscreen is in front (a game keeps its screen;
    /// the notification and the tray dot tell instead): on its own when Sharecrab is in the tray,
    /// else inside the app, brought forward.
    pub(super) fn show_update_window(&mut self, cx: &mut Context<Self>) {
        self.update_hidden = false;
        self.update_later = crate::native::busy();
        if self.update_later || crate::gamecap::fullscreen_foreground().is_some() {
            return;
        }
        if visible(self.hwnd) {
            if let Some(w) = self.update_window.take() {
                close_window(w, cx);
            }
            self.bring_to_front(cx);
        } else if self.offered().is_some() {
            self.open_update_window(cx);
        }
    }
}
