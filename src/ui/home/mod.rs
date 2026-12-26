//! The menu, the gallery, the history and the messages in the corner.

use super::*;
use crate::thumbs::Thumb;

mod history_page;
mod menu;
mod gallery;
mod deleting;
mod picks;
mod undo;
mod welcome;

#[cfg(test)]
use history_page::*;
pub(in crate::ui) use menu::*;
pub(in crate::ui) use gallery::*;
pub(in crate::ui) use picks::Picks;
pub(in crate::ui) use undo::Undo;
use picks::{picked_tint, Laid};
use undo::take_out;

/// Where the gallery and the history were scrolled to, and what's pressed.
#[derive(Default)]
pub(super) struct Seen {
    gallery: gpui::UniformListScrollHandle,
    history: gpui::UniformListScrollHandle,
    /// How far Settings went sideways.
    pub(super) sideways: gpui::ScrollHandle,
    /// How far down each part of Settings is.
    pub(super) down: [gpui::ScrollHandle; super::SETTINGS.len()],
    /// How far down the menu on the left is.
    left: gpui::ScrollHandle,
    pressed: Option<Pos2>,
    /// The capture whose right-click menu is open: it says nothing beside it.
    menu: Option<u64>,
}

/// The messages beside an upload are all as wide as this, so nothing moves while it counts.
const UPLOADS_W: f32 = 440.0;
/// The place for "99 %".
const FAR_W: f32 = 36.0;

type Lines = fn(&mut App, &mut Context<App>) -> Vec<Mi>;

impl App {
    // ------------------------------------------------------------- messages in the corner

    pub(super) fn toasts_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let uploads = self.toasts.iter().any(|t| t.way.is_some() && t.says().is_some());
        div()
            .absolute()
            .right(px(14.0))
            .bottom(px(20.0))
            .flex()
            .flex_col()
            .when(uploads, |d| d.w(px(UPLOADS_W)))
            .gap(px(SPACE_XL))
            .children(self.toasts.iter().enumerate().filter_map(|(n, t)| {
                let (says, far) = t.says()?;
                let toast = div()
                    .when(!uploads, |d| d.max_w(px(404.0)))
                    .px(px(SPACE_XL))
                    .py(px(SPACE_M))
                    .rounded(px(ROUND))
                    .border_1()
                    .border_color(p.sep)
                    .bg(if t.error { TOAST_ERROR } else if self.on_glass { p.window } else { p.tile_hover })
                    .text_color(if t.error { Color32::WHITE } else { p.text })
                    .child(div().flex_1().min_w_0().child(says));
                // (One that stays as long as its upload runs is in the way at times.)
                let close = t.way.clone().map(|way| {
                    let close = App::on(cx, move |app, _, _| app.toasts.retain(|t| !t.is_about(&way)));
                    crate::ui::pages::cross(format!("close-upload-{n}"), "Hide this message. The upload goes on.".into(), close)
                });
                let undo = t.undo.then(|| link("undo-removal", "Undo", App::on(cx, |app, _, cx| _ = app.undo_removal(cx))).tip("Ctrl+Z"));
                Some(match (close, undo) {
                    (Some(close), _) => toast.occlude().flex().items_center().gap(px(SPACE_M)).child(div().flex_none().w(px(FAR_W)).text_right().child(far)).child(close),
                    (None, Some(undo)) => toast.occlude().flex().items_center().gap(px(SPACE_XL)).child(undo),
                    _ => toast,
                })
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_without_the_repeated_one() {
        let path = |p: &str| if cfg!(windows) { p.replace('/', r"\") } else { p.trim_start_matches("C:").to_string() };
        assert_eq!(folder_words(&path("C:/Pics/Sharecrab/Screenshots/2026-11/a.png")), "Sharecrab › 2026-11");
        #[cfg(windows)]
        assert_eq!(folder_words(r"C:\Sharecrab\Screenshots\a.png"), " › Sharecrab");
        assert_eq!(folder_words("a.png"), "folder");
    }

    /// The message of an upload stays until it ends, tells how far it is, and others don't push it out.
    #[cfg(target_os = "linux")]
    #[test]
    fn messages_of_uploads_stay() {
        use crate::outgoing::{Turn, Way};
        let _alone = crate::outgoing::tests::line_alone();
        crate::ui::ways_out::in_a_window(|app, cx| {
            app.toasts.clear();
            let ways: Vec<_> = (0..4).map(|_| Way::new()).collect();
            let line: Vec<_> = ways.iter().map(Turn::queue).collect();
            for way in &ways {
                app.toasts.push(Toast { way: Some(way.clone()), at: Instant::now() - Duration::from_secs(60), ..Toast::new("Uploading\u{2026}", false) });
            }
            assert!(line[0].wait());
            (0..6).for_each(|n| app.toast(n.to_string(), false));
            app.tick(cx);
            let says: Vec<_> = app.toasts.iter().filter_map(Toast::says).map(|(text, _)| text).collect();
            assert_eq!(says, ["Uploading\u{2026}\n1 more waiting", "2", "3", "4", "5"]);
            let waits = app.toasts.len();
            app.toasts.retain(|t| !t.is_about(&ways[1]));
            assert!(app.toasts.len() == waits - 1 && !ways[1].ended(), "only the message goes");
            drop(line);
            app.tick(cx);
            assert_eq!(app.toasts.len(), 4);
        });
    }

    #[test]
    fn tiles_fill_the_width() {
        for room in [331.0f32, 700.0, 951.0, 2300.0] {
            let w = tile_width(room);
            let cols = ((room + TILE_GAP + 0.5) / (w + TILE_GAP)).floor();
            let left = room - (cols * (w + TILE_GAP) - TILE_GAP);
            assert!((0.0..cols.max(1.0)).contains(&left), "{room}: {w}, {left} left");
        }
    }
}
