//! Looking for a new version and installing it.

use super::*;

/// The lone update window's title (Sharecrab's own window is "Sharecrab").
pub const UPDATE_TITLE: &str = if cfg!(debug_assertions) { "DevSharecrab update" } else { "Sharecrab update" };

/// What each choice of "When an update is found" does (settings::UPDATE_WHEN), said under it.
pub(super) const UPDATE_WHEN_TEXT: [&str; 4] = [
    "Only a dot on the tray icon.",
    "A Windows notification.",
    "Downloads, then tells you. You choose when to install.",
    "Installs unseen. Never during a recording. Tells you when you next open Sharecrab or start Windows.",
];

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
        if self.update_started || !self.updates_itself() || self.update_downloading {
            return;
        }
        let busy = visible(self.hwnd)
            || self.recording
            || tasks::working()
            || crate::native::busy()
            || self.editor.is_some()
            || self.opening > 0
            || OPENING.with_borrow(|o| !o.is_empty())
            || self.leaving.is_some()
            || self.waiting.is_some()
            || self.move_asked.is_some()
            || !self.reviews.is_empty()
            || !self.after_view.is_empty()
            || !self.before_view.is_empty()
            || !self.pins.is_empty()
            // Another window of its own, as the viewer's.
            || cx.windows().len() > 1
            // A video or GIF, or an edit of one being saved, in a program of its own.
            || crate::updates::held(crate::viewer::OPEN);
        // (A game in front is fine: the install shows nothing and Sharecrab starts again hidden.)
        if busy {
            return;
        }
        // Said the next time the window opens; then the setup replaces this copy and starts
        // the new one in the tray.
        self.edit(cx, |s| s.update_installed = Some(v.clone()));
        if crate::updates::apply_pending(true) {
            self.update_started = true;
            // (The setup asks this copy to end. When it can't install, this one just stays.)
            crate::applog::line(&format!("Updating by itself to {v}"));
        } else {
            // Not installed: no "What's new" waits for it.
            self.edit(cx, |s| s.update_installed = None);
            self.update_ready = None;
            self.update = None;
        }
    }

    /// Once the window is open after an update, "Sharecrab is updated" is said there.
    pub(super) fn look_for_installed(&mut self) {
        if self.installed_note.is_some() || self.shot.is_some() || !visible(self.hwnd) {
            return;
        }
        let Some(v) = self.shared.settings.lock().ok().and_then(|mut s| s.update_installed.take()) else { return };
        self.shared.settings().save();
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
        if crate::updates::held(crate::viewer::OPEN) {
            // The update would stop an open video: it's closed first, and asks if an edit isn't saved.
            if !std::mem::replace(&mut self.closing_videos, true) {
                in_background(cx, || Some(crate::install::close_videos()), |app, closed, cx| {
                    app.closing_videos = false;
                    if closed {
                        app.install_update(cx);
                    } else {
                        app.toast("A video is still open: the update would stop it.", true);
                    }
                });
            }
            return;
        }
        let place = crate::native::place_of(self.hwnd);
        self.edit(cx, |s| s.after_update_window = place);
        self.leave_all(Leave::Install, cx);
        cx.notify();
    }

    pub(super) fn install_now(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared.clone();
        if !crate::updates::can_self_update() {
            self.update_hidden = true;
            let Some(r) = self.update.clone().filter(|r| r.setup.is_some()) else { return };
            if cfg!(debug_assertions) {
                self.toast("The test build doesn't update: the setup would change the installed Sharecrab.", false);
            } else {
                // Not the installed copy (one run from elsewhere): its setup opens.
                std::thread::spawn(move || match crate::updates::download_and_run(&r) {
                    Ok(()) => shared.send(tasks::Event::Status("The new version's setup is open.".into())),
                    Err(e) => shared.send(tasks::Event::Failed(format!("Couldn't download the update: {e}"))),
                });
            }
            return;
        }
        let Some(version) = self.offered() else { return };
        let download = if self.update_ready.is_some() { None } else { self.update.clone().filter(|r| r.setup.is_some()) };
        // Sharecrab's window closes. The update card shows the download, then the new version's setup
        // shows the install on a card in the same place, closes this copy and starts the new one.
        self.update_downloading = true;
        self.update_hidden = false;
        hide(self.hwnd);
        self.open_update_window(cx);
        std::thread::spawn(move || {
            if let Some(r) = download {
                if let Err(e) = crate::updates::download(&r, &crate::updates::folder()) {
                    return shared.send(tasks::Event::UpdateFailed(format!("Couldn't download the update: {e}")));
                }
            }
            if let Ok(mut v) = dialogs::UPDATE_INSTALLING.lock() {
                *v = Some(version.clone());
            }
            if !crate::updates::apply_pending(false) {
                return shared.send(tasks::Event::UpdateFailed("Couldn't start the update.".into()));
            }
            if let Ok(mut s) = shared.settings.lock() {
                s.update_installed = Some(version);
                s.save();
            }
            // The setup closes this copy once its card is up. Still here long after: the setup stopped
            // before that, and this copy stays, with its window back.
            std::thread::sleep(Duration::from_secs(30));
            // (Or this copy is still finishing its work.)
            while crate::updates::held(crate::updates::FINISHING) {
                std::thread::sleep(Duration::from_secs(1));
            }
            if let Ok(mut s) = shared.settings.lock() {
                s.update_installed = None;
                s.save();
            }
            crate::updates::stopped();
            shared.send(tasks::Event::UpdateFailed("The update didn't go through. Sharecrab keeps the version it has.".into()));
        });
    }

    /// Show the update window now when nothing fullscreen is in front (a game keeps its screen;
    /// the notification and the tray dot tell instead): on its own when Sharecrab is in the tray,
    /// else inside the app, brought forward.
    pub(super) fn show_update_window(&mut self, cx: &mut Context<Self>) {
        self.update_hidden = false;
        if crate::gamecap::fullscreen_foreground().is_some() {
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
