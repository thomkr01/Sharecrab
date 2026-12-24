//! Rows of the menu and cards.

use super::*;
use crate::glass::lens;

// ------------------------------------------------------------- rows and cards

/// A line between groups of the menu.
pub(super) fn separator() -> Div {
    div().flex_none().h(px(1.0)).my(px(5.0)).ml(px(SPACE_S)).mr(px(SPACE_M)).bg(pal().sep)
}

/// A row of the menu, at a place from 0 (top) to 1 (end), which gives its icon's colour; `more`
/// shows that it opens something beside it.
pub(super) fn menu_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, more: bool) -> Stateful<Div> {
    let p = pal();
    any_row(id, at, i, label, more, None).hover(move |d| d.bg(p.hover))
}

/// `under`: what lies under its text.
fn any_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, more: bool, under: Option<AnyElement>) -> Stateful<Div> {
    let p = pal();
    row()
        .id(id)
        .relative()
        .flex_none()
        .w_full()
        .h(px(30.0))
        .pl(px(SPACE_L))
        .pr(px(SPACE_M))
        .gap(px(SPACE_L))
        .rounded(px(ROUND_SMALL))
        .cursor_pointer()
        .children(under)
        .child(icon(i, 16.0, p.icon_at(at)))
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(label.to_string())))
        .children(more.then(|| icon("\u{E76C}", 10.0, p.weak)))
}

/// A menu row that opens a page; marked while that page is showing. `list`: as `lens::under_row` has it.
pub(super) fn page_row(id: impl Into<ElementId>, at: f32, i: &str, label: &str, current: bool, list: Option<&gpui::ScrollHandle>) -> Stateful<Div> {
    let label = label.trim_end_matches("...");
    reach(if current { any_row(id, at, i, label, false, Some(lens::under_row(list.cloned()).into_any_element())) } else { menu_row(id, at, i, label, false) })
}

pub(crate) fn card_box() -> Div {
    let p = pal();
    div().relative().flex_none().w_full().mb(px(CARD_ROUND)).px(px(CARD_GAP)).py(px(SPACE_XL)).rounded(px(CARD_ROUND)).bg(p.tile).border_1().border_color(p.sep)
}

pub(crate) fn card_head(i: &str, title: &str, sub: &str) -> Div {
    head(icon(i, CARD_ICON, pal().text).ml(px(SPACE_XXS)), title, sub)
}

pub(super) fn head(first: impl IntoElement, title: &str, sub: &str) -> Div {
    let lines = col().flex_1().min_w_0().gap(px(3.0)).child(text(title.to_string()).text_size(px(CARD_TITLE))).children((!sub.is_empty()).then(|| small(sub.to_string()).line_height(px(16.0))));
    row().flex_1().min_w_0().gap(px(18.0)).child(first).child(lines)
}

/// A card: an icon, a title with a line under it, and something on the right.
pub(super) fn card(i: &str, title: &str, sub: &str, right: impl IntoElement) -> Div {
    if !crate::sys::shows(title) {
        return div();
    }
    setsearch::setting(title, sub, card_box().child(row().gap(px(CARD_GAP)).child(card_head(i, title, sub)).child(row().flex_none().child(right))))
}

/// One setting as a card with an On/Off switch on the right.
pub(crate) fn card_switch(id: &'static str, i: &str, title: &str, sub: &str, on: bool, set: impl Fn(bool, &mut Window, &mut Cx) + 'static) -> Div {
    card(i, title, sub, switch(id, on, set))
}

/// A card whose controls sit under its title (a row of buttons, a list of choices).
pub(crate) fn card_below(i: &str, title: &str, sub: &str, body: impl IntoElement) -> Div {
    if !crate::sys::shows(title) {
        return div();
    }
    setsearch::setting(title, sub, panel(i, title, sub, body))
}

/// A card that opens something when clicked (the arrow on the right says so).
pub(super) fn link_card(id: &'static str, i: &str, title: &str, sub: &str, act: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
    let p = pal();
    reach(card(i, title, sub, icon("\u{E8A7}", 14.0, p.weak)).id(id)).cursor_pointer().hover(move |d| d.border_color(p.accent.gamma_multiply(0.6))).on_click(move |_, w, cx| act(w, cx))
}
