//! The menu, the gallery, the history and the messages in the corner.

use super::*;
use crate::thumbs::Thumb;

mod history_page;
mod menu;
mod gallery;
mod deleting;
mod welcome;

#[cfg(test)]
use history_page::*;
pub(in crate::ui) use menu::*;
pub(in crate::ui) use gallery::*;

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

type Lines = fn(&mut App, &mut Context<App>) -> Vec<Mi>;

impl App {
    // ------------------------------------------------------------- messages in the corner

    pub(super) fn toasts_view(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        div()
            .absolute()
            .right(px(14.0))
            .bottom(px(20.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(SPACE_XL))
            .children(self.toasts.iter().map(|t| {
                div()
                    .max_w(px(404.0))
                    .px(px(SPACE_XL))
                    .py(px(SPACE_M))
                    .rounded(px(ROUND))
                    .border_1()
                    .border_color(p.sep)
                    .bg(if t.error { TOAST_ERROR } else if self.on_glass { p.window } else { p.tile_hover })
                    .text_color(if t.error { Color32::WHITE } else { p.text })
                    .child(t.text.clone())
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
