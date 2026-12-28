//! Questions and results over the page, and the small windows of their own.

use super::*;
use crate::sharex_import::FileAction;
use gpui::{Pixels, Point, WeakEntity, WindowKind};

mod updates;
mod files;
mod takeover_ask;
mod importing;
mod sharing;
mod capture_asks;
mod pins;
mod fault;

pub(in crate::ui) use fault::Faults;
pub(in crate::ui) use updates::*;
pub(super) use importing::Report;
#[cfg(test)]
use importing::*;
#[cfg(test)]
use sharing::*;
use capture_asks::*;
#[cfg(test)]
use pins::*;

/// A box says how many more there are: they come when it is closed.
fn more_wait(n: usize, what: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("One more {what} comes after this.")),
        n => Some(format!("{n} more {what}s come after this.")),
    }
}

impl App {
    /// Whether a question or result is open over the page (going back waits for it).
    pub(super) fn dialog_open(&self) -> bool {
        self.takeover.is_some()
            || !self.ocr.is_empty()
            || self.clip.is_some()
            || !self.after_view.is_empty()
            || !self.after_upload.is_empty()
            || self.leaving.is_some()
            || self.installed_note.is_some()
            || self.update_over_page()
            || self.deleting.is_some()
            || self.move_asked.is_some()
            || self.waiting.as_ref().is_some_and(|w| w.open)
            || self.faults.over_page()
            || self.over_questions()
    }

    /// One of those in front of the questions that Esc answers.
    fn over_questions(&self) -> bool {
        !self.before_view.is_empty() || self.qr.is_some() || self.text_upload.is_some() || self.link_upload.is_some() || self.report.is_some() || self.import.is_some()
    }

    /// What's open over the page, the one in front last.
    pub(super) fn dialogs(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let all = [
            self.takeover_view(cx),
            self.ocr_view(cx),
            self.clip_view(window, cx),
            self.after_capture_view(window, cx),
            self.after_upload_view(window, cx),
            // Pictures of the app show the editor, and its question, inside the main window.
            if self.shot.is_some() { self.leaving_view(cx) } else { None },
            self.installed_view(cx),
            self.update_view(cx),
            self.before_upload_view(s, window, cx),
            self.qr_view(window, cx),
            self.text_upload_view(cx),
            self.link_upload_view(cx),
            self.report_view(cx),
            self.import_view(window, cx),
            self.delete_view(cx),
            self.move_view(cx),
            self.waiting_view(cx),
            self.fault_view(cx),
        ];
        all.into_iter().flatten().collect()
    }

    /// The keys of what's open over the page. Esc closes a box that has a cross, and answers the update
    /// questions (and the editor's); the others wait for a button. Returns whether one took the key.
    pub(super) fn dialog_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if e.keystroke.key == "escape" && !e.is_held && close_box(window, cx) {
            return true;
        }
        if self.faults.over_page() {
            if e.keystroke.key == "escape" && !e.is_held {
                self.fault_seen(cx);
            }
            return true;
        }
        if self.waiting.as_ref().is_some_and(|w| w.open) {
            return false;
        }
        if self.move_asked.is_some() && e.keystroke.key == "escape" {
            self.leave_pictures();
            return true;
        }
        if self.deleting.is_some() {
            let yes = e.keystroke.key == "enter";
            let takes = (yes || e.keystroke.key == "escape") && !for_control(e, window, cx);
            if takes && !e.is_held && !e.keystroke.modifiers.modified() {
                self.delete_asked(yes, cx);
            }
            return takes;
        }
        if self.over_questions() {
            return false;
        }
        if e.keystroke.key == "escape" {
            if self.update_over_page() {
                self.update_hidden = true;
                return true;
            }
            if self.installed_note.take().is_some() {
                return true;
            }
        }
        self.shot.is_some() && self.leaving_key(e, cx)
    }

    /// Ask where to save a picture, and save it there.
    fn save_as(&mut self, img: Arc<image::RgbaImage>, name: &'static str, cx: &mut Context<Self>) {
        let save = move || {
            let to = tasks::ask_where(rfd::FileDialog::new().add_filter("PNG picture", &["png"]).set_file_name(name), "png")?;
            let mut png = Vec::new();
            let saved = crate::encode::png_bytes(&img, false, &mut png).and_then(|()| crate::savefile::write_whole(&to, &png).map_err(|e| e.to_string()));
            Some(saved.map(|_| format!("Saved {}", to.display())))
        };
        ask(cx, save, |app, r, _| match r {
            Ok(done) => app.toast(done, false),
            Err(e) => crate::faults::report(Code::SaveAs, e),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_starts_within_its_screen_and_zooms_within_limits() {
        let screen = crate::capture::Rect { x: 0, y: 0, w: 1920, h: 1080 };
        assert_eq!(first_scale((300, 200), screen), 1.0);
        assert!((first_scale((3840, 1000), screen) - 0.3).abs() < 1e-6);
        assert_eq!(first_scale((100_000, 10), screen), 0.1);
        assert!((zoomed(1.0, true) - 1.1).abs() < 1e-6);
        assert_eq!(zoomed(3.9, true), 4.0);
        assert_eq!(zoomed(0.05, false), 0.05);
    }

    #[test]
    fn a_place_left_alone_is_not_transferred() {
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let mut t = Vec::new();
        set_action(&mut t, &a, FileAction::Copy);
        set_action(&mut t, &b, FileAction::Move);
        set_action(&mut t, &a, FileAction::Move);
        assert_eq!(t.len(), 2);
        assert!(action_for(&t, &a) == FileAction::Move);
        set_action(&mut t, &a, FileAction::Leave);
        assert!(t.len() == 1 && action_for(&t, &a) == FileAction::Leave);
    }

    #[test]
    fn only_web_links_upload() {
        assert!(is_link(" https://example.com/a.png "));
        assert!(!is_link("example.com/a.png"));
    }
}
