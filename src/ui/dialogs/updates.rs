//! The update window and what was installed.

use super::*;
use crate::sys::cardpicture::UPDATE_CARD;

pub(super) const UPDATE_SIZE: (f32, f32) = (460.0, 270.0);

// ------------------------------------------------------------- the update window on its own

pub(super) struct UpdateWindow {
    pub(super) app: Entity<App>,
    pub(super) _seen: gpui::Subscription,
    /// Made a bare card for the download, since then.
    pub(super) card: Option<std::time::Instant>,
}

/// The version being installed, once its download is done.
pub(in crate::ui) static UPDATE_INSTALLING: crate::locks::Mutex<Option<String>> = crate::locks::Mutex::new(None);

impl Render for UpdateWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (body, filling) = self.app.update(cx, |app, cx| (app.update_body(cx), app.update_downloading));
        if body.is_none() {
            // Answered, or said elsewhere.
            window.defer(cx, |window, _| window.remove_window());
        } else if filling {
            // (The download's progress isn't told to the window: it looks at each frame.)
            window.request_animation_frame();
            let downloading = crate::updates::progress();
            let installing = UPDATE_INSTALLING.lock().ok().and_then(|v| v.clone());
            let progress = match (&downloading, &installing) {
                (_, Some(_)) => Some(1.0),
                (Some((_, f)), None) => *f,
                _ => None,
            };
            let line = match (downloading, installing) {
                (_, Some(v)) => format!("Installing {v}\u{2026}"),
                (Some((v, Some(f))), None) => format!("Downloading {v} \u{B7} {}%", (f * 100.0).round() as u32),
                (Some((v, None)), None) => format!("Downloading {v}\u{2026}"),
                (None, None) => "Downloading\u{2026}".to_string(),
            };
            // Only the README banner, with the turning logo as its C and the download as a bar along its
            // bottom: the window becomes the card.
            let hwnd = hwnd_of(window);
            // (Once it's shown: its first placing gives it the size of a window with a title bar.)
            // (Made a card after this frame: a new size given while it's drawn doesn't reach the window's
            // layout, and the card would keep the question's size.)
            if self.card.is_none() && visible(hwnd) {
                self.card = Some(crate::sys::cardpicture::begins());
                // (Over Sharecrab's window, where the setup's card and the new window come too.)
                let over = self.app.read(cx).shared.settings().after_update_window;
                outside(cx, move || crate::native::as_card(hwnd, UPDATE_CARD, over.as_deref()));
            }
            let room = window.viewport_size();
            let banner = crate::icons::banner(
                crate::icons::Banner { key: "update-banner", width: f32::from(room.width), height: f32::from(room.height), title: Some("Update in progress"), line: Some(line), progress, began: self.card.map(|began| [began; 2]), ..Default::default() },
                window,
                cx,
            );
            // It moves with the pointer, as by a title bar.
            return banner.on_mouse_down(MouseButton::Left, move |_, _, cx| crate::native::drag_card(hwnd, UPDATE_CARD, cx)).into_any_element();
        }
        // (Long notes get the room that's left.)
        window::framed(UPDATE_TITLE, crate::titlebar::Bar::Other, sheet().p(px(18.0)).children(body.map(|b| b.h_full())), window)
    }
}

impl App {
    // ------------------------------------------------------------- updates

    /// The update question is shown inside the app's window.
    pub(super) fn update_over_page(&self) -> bool {
        !self.update_hidden && self.page != Page::About && self.update_window.is_none() && self.offered().is_some()
    }

    pub(super) fn update_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let body = self.update_body(cx).filter(|_| self.update_over_page())?;
        Some(over("update-popup", 440.0, App::on(cx, |app, _, _| app.update_hidden = true), body).into_any_element())
    }

    /// The update question's inside: what's new, Later and Install now. None once it's put away.
    pub(super) fn update_body(&self, cx: &Context<Self>) -> Option<Div> {
        let version = self.offered().filter(|_| !self.update_hidden)?;
        let notes = self.update.as_ref().filter(|r| r.version == version).map(|r| r.notes.clone()).unwrap_or_default();
        let said = format!("Version {version} is out; you have {}. Your settings and pictures are kept.", crate::updates::shown_version());
        let mut body = col().child(ask_head("\u{E896}", "Sharecrab has a new version", said));
        if !notes.trim().is_empty() {
            body = body.child(div().flex().flex_col().min_h_0().mt(px(SPACE_S)).child(scroll("update-notes", crate::icons::notes(&notes).text_size(px(SMALL))).most(110.0)));
        }
        let answer = App::with(cx, |app, k: usize, _, cx| if k == 1 { app.install_update(cx) } else { app.update_hidden = true });
        Some(body.child(ask_buttons(&[("Later", false), ("Install now", true)], answer)))
    }

    /// The update question as a window of its own, for when Sharecrab is in the tray.
    pub(in crate::ui) fn open_update_window(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        let comes = match self.shot {
            Some(_) => Comes::Aside,
            None if self.update_downloading => Comes::AsCard,
            None => Comes::InFront,
        };
        cx.defer(move |cx| {
            if let Some(w) = app.read(cx).update_window {
                if comes != Comes::Aside {
                    let _ = w.update(cx, |_, window, _| raise_window(hwnd_of(window)));
                }
                return;
            }
            own_window(cx, UPDATE_TITLE, UPDATE_SIZE, None, comes, move |window, cx| {
                let me = window.window_handle();
                app.update(cx, |app, _| app.update_window = Some(me));
                let closing = app.clone();
                window::on_closing(window, cx, move |_, cx| {
                    closing.update(cx, |app, _| app.update_hidden = true);
                    true
                });
                cx.new(|cx| {
                    cx.on_release(move |w: &mut UpdateWindow, cx| {
                        w.app.update(cx, |app, cx| {
                            if app.update_window == Some(me) {
                                app.update_window = None;
                                cx.notify();
                            }
                        })
                    })
                    .detach();
                    UpdateWindow { _seen: cx.observe(&app, |_, _, cx| cx.notify()), app, card: None }
                })
            });
        });
    }

    /// After an update, once the window is open (and again from About): what this version brought,
    /// one card per change of its release notes. A build without notes says only that it's updated.
    pub(super) fn installed_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let v = self.installed_note.as_ref()?;
        let answer = App::with(cx, |app, k: usize, _, _| {
            if k == 0 {
                let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
                tasks::open_url(&format!("{repo}/releases"));
            }
            app.installed_note = None;
        });
        let away = App::on(cx, |app, _, _| app.installed_note = None);
        let new = crate::updates::NOTES.map(crate::updates::whats_new).filter(|w| !w.changes.is_empty());
        let Some(new) = new else {
            let said = format!("Sharecrab is updated to version {v}. Your settings and pictures are kept.");
            let body = col().child(ask_head("\u{E930}", "Sharecrab is up to date", said)).child(ask_buttons(&[("See what's new", false), ("OK", true)], answer));
            return Some(over("update-installed", 420.0, away, body).into_any_element());
        };
        let mut body = col().child(ask_head("\u{E930}", format!("What's new in {v}"), format!("Sharecrab {v} is installed. Your settings and pictures are kept.")));
        if let Some(h) = new.highlight {
            body = body.child(strong(h).text_center().mt(px(SPACE_L)));
        }
        let (mut list, mut shown) = (col(), None);
        for (group, text) in new.changes {
            if shown != Some(group) {
                shown = Some(group);
                list = list.child(strong(group).mt(px(SPACE_XL)).mb(px(SPACE_S)));
            }
            let i = match group {
                "New" => "\u{E710}",
                "Changes" => "\u{E70F}",
                _ => "\u{E90F}",
            };
            list = list.child(card(i, &text, "", div()));
        }
        // A long list scrolls; the buttons stay in sight under it.
        let body = body.child(scroll("whats-new-list", list).most(460.0)).child(ask_buttons(&[("All releases", false), ("OK", true)], answer));
        Some(over("update-installed", 480.0, away, body).into_any_element())
    }
}
