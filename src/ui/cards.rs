//! Rows of the menu and cards.

use super::*;

// ------------------------------------------------------------- rows and cards

/// A line between groups of the menu.
pub(super) fn separator() -> Div {
    div().flex_none().h(px(1.0)).my(px(5.0)).ml(px(6.0)).mr(px(8.0)).bg(pal().sep)
}

/// A row of the menu, at a place from 0 (top) to 1 (end), which gives its icon's colour; `more`
/// shows that it opens something beside it.
pub(super) fn menu_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, more: bool) -> Stateful<Div> {
    let p = pal();
    row()
        .id(id)
        .relative()
        .flex_none()
        .w_full()
        .h(px(30.0))
        .pl(px(10.0))
        .pr(px(8.0))
        .gap(px(10.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .hover(move |d| d.bg(p.hover))
        .child(icon(i, 16.0, p.icon_at(at)))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label.to_string())))
        .children(more.then(|| icon("\u{E76C}", 10.0, p.weak)))
}

/// A menu row that opens a page; marked while that page is showing.
pub(super) fn page_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, current: bool) -> Stateful<Div> {
    let p = pal();
    let r = reach(menu_row(id, at, i, label.trim_end_matches("..."), false));
    if current { r.bg(p.hover).child(div().absolute().left_0().top(px(7.0)).w(px(3.0)).h(px(16.0)).rounded(px(2.0)).bg(p.accent)) } else { r }
}

/// The size of the icons on cards: one of the sizes Windows' icon font is designed on (as Windows'
/// own settings cards use), so its lines fall on whole pixels.
pub(super) const CARD_ICON: f32 = 20.0;

/// A card's rounding, the room between its parts, its title's size, and where controls under the
/// title start.
pub(crate) const CARD_ROUND: f32 = 6.0;

pub(crate) const CARD_GAP: f32 = 16.0;
pub(crate) const CARD_TITLE: f32 = 14.5;
pub(crate) const CARD_INDENT: f32 = 40.0;

/// A gallery tile's rounding.
pub(super) const TILE_ROUND: f32 = 4.0;

pub(crate) fn card_box() -> Div {
    let p = pal();
    div().relative().flex_none().w_full().mb(px(CARD_ROUND)).px(px(CARD_GAP)).py(px(12.0)).rounded(px(CARD_ROUND)).bg(p.tile).border_1().border_color(p.sep)
}

pub(crate) fn card_head(i: &str, title: &str, sub: &str) -> Div {
    head(icon(i, CARD_ICON, pal().text).ml(px(2.0)), title, sub)
}

pub(super) fn head(first: impl IntoElement, title: &str, sub: &str) -> Div {
    let lines = col().flex_1().min_w_0().gap(px(3.0)).child(text(title.to_string()).text_size(px(CARD_TITLE))).children((!sub.is_empty()).then(|| small(sub.to_string()).line_height(px(16.0))));
    row().flex_1().min_w_0().gap(px(18.0)).child(first).child(lines)
}

/// A card: an icon, a title with a line under it, and something on the right.
pub(super) fn card(i: &str, title: &str, sub: &str, right: impl IntoElement) -> Div {
    setsearch::setting(title, sub, card_box().child(row().gap(px(CARD_GAP)).child(card_head(i, title, sub)).child(row().flex_none().child(right))))
}

/// One setting as a card with an On/Off switch on the right.
pub(crate) fn card_switch(id: &'static str, i: &str, title: &str, sub: &str, on: bool, set: impl Fn(bool, &mut Window, &mut Cx) + 'static) -> Div {
    card(i, title, sub, switch(id, on, set))
}

/// A card whose controls sit under its title (a row of buttons, a list of choices).
pub(crate) fn card_below(i: &str, title: &str, sub: &str, body: impl IntoElement) -> Div {
    setsearch::setting(title, sub, panel(i, title, sub, body))
}

/// A card that opens something when clicked (the arrow on the right says so).
pub(super) fn link_card(id: &'static str, i: &str, title: &str, sub: &str, act: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
    let p = pal();
    reach(card(i, title, sub, icon("\u{E8A7}", 14.0, p.weak)).id(id)).cursor_pointer().hover(move |d| d.border_color(p.accent.gamma_multiply(0.6))).on_click(move |_, w, cx| act(w, cx))
}
