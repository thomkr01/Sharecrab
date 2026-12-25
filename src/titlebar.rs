//! What every window of Sharecrab has: the bar that it draws itself, with the measures of the system's
//! own, and the sheet below it. What the bar does when it's dragged or clicked is each system's part
//! (`sys::window`). Here are also the titles by which the setup knows the windows.

use crate::icons::geo::Color32;
use crate::icons::{icon, icon_over, logo, pal, text, text_font, theme};
use crate::style::*;
use gpui::{div, prelude::*, px, Div, Stateful, Window};

pub const HEIGHT: f32 = if cfg!(windows) { 32.0 } else { 34.0 };
const BUTTON_WIDTH: f32 = if cfg!(windows) { 46.0 } else { 42.0 };
const TITLE_SIZE: f32 = if cfg!(windows) { 12.0 } else { BODY };
const LOGO: f32 = 16.0;

/// The windows' titles; the uninstaller knows them by these.
pub fn editor_title() -> String {
    format!("{} editor", crate::APP_NAME)
}

pub fn after_capture_title() -> String {
    format!("After capture — {}", crate::APP_NAME)
}

pub const PIN_TITLE: &str = "Pinned picture";

/// The lone update window's title (Sharecrab's own window is "Sharecrab").
pub const UPDATE_TITLE: &str = if cfg!(debug_assertions) { "DevSharecrab update" } else { "Sharecrab update" };

/// The size inside the main window at 100 %, before it's changed.
pub const ROOM: (f32, f32) = (1180.0, 760.0);

/// What every window starts from: the theme's colours and the text's font and size.
pub fn sheet() -> Div {
    let p = pal();
    div().size_full().bg(p.panel).text_color(p.text).font_family(text_font()).text_size(px(BODY)).line_height(px(18.0)).cursor_default()
}

/// A window's size, with the bar if it has one.
pub fn with_bar((w, h): (f32, f32), bar: bool) -> (f32, f32) {
    (w, if bar { h + HEIGHT } else { h })
}

/// Of the main window, whether its bar lies on glass.
#[derive(Clone, Copy, PartialEq)]
pub enum Bar {
    Other,
    Main { on_glass: bool },
}

impl Bar {
    pub fn on_glass(self) -> bool {
        self == Bar::Main { on_glass: true }
    }
}

/// The bar with its title. The buttons come after it, from the left.
pub fn title_bar(title: &str, bar: Bar, window: &Window) -> Stateful<Div> {
    let p = pal();
    // (Windows shows it on every bar, and most Linux desktops on none.)
    let logo = (cfg!(windows) || bar.on_glass()).then(|| logo(theme(), LOGO, window));
    div()
        .id("title-bar")
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(HEIGHT))
        .text_color(p.text)
        .when(!bar.on_glass(), |d| d.bg(p.bg))
        .when(!bar.on_glass() && !cfg!(windows), |d| d.border_b_1().border_color(p.sep))
        .child(div().flex().flex_1().min_w_0().items_center().gap(px(SPACE_M)).pl(px(SPACE_XL)).children(logo).child(text(title.to_string()).text_size(px(TITLE_SIZE)).truncate()))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Button {
    Minimise,
    Maximise,
    Close,
}

pub fn button(which: Button, window: &Window) -> Stateful<Div> {
    let p = pal();
    let (id, glyph) = match which {
        Button::Minimise => ("minimise", "\u{E921}"),
        Button::Maximise if window.is_maximized() => ("maximise", "\u{E923}"),
        Button::Maximise => ("maximise", "\u{E922}"),
        Button::Close => ("close", "\u{E8BB}"),
    };
    let red = cfg!(windows) && which == Button::Close;
    div()
        .id(id)
        .group(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .hover(move |d| d.bg(if red { CLOSE_HOVER } else { p.hover }))
        .child(if red { icon_over(id, glyph, 10.0, p.text, Color32::WHITE) } else { icon(glyph, 10.0, p.text) })
}
