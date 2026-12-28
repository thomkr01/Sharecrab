//! The parts a page is put together from, beside the cards: its top row, a file with its small
//! picture, and the row with the button that does the work. Any page can use them.

use super::*;
use crate::thumbs::{Thumb, Thumbs};

/// The top of a page: its icon and title, and what's on the right.
pub(crate) fn page_bar(i: &str, title: String, right: Vec<AnyElement>) -> Div {
    // (In a narrow window the button goes to a line of its own.)
    wrap()
        .flex_none()
        .min_h(px(32.0))
        .pl(px(SPACE_XXS))
        .pr(px(SPACE_M))
        .child(icon(i, 20.0, pal().accent))
        .child(text(title).text_size(px(LARGE_TEXT)).line_height(px(28.0)).flex_1().min_w(px(130.0)).truncate())
        .children(right)
}

/// A button on the right of a page's top row.
pub(crate) fn bar_button(id: &'static str, i: &str, label: String) -> Stateful<Div> {
    let p = pal();
    reach(row().id(id).relative())
        .flex_none()
        .max_w_full()
        .h(px(CHOICE_H))
        .px(px(SPACE_XL))
        .rounded(px(CARD_ROUND))
        .bg(p.tile)
        .hover(move |d| d.bg(p.tile_hover))
        .cursor_pointer()
        .text_size(px(LINE_SIZE))
        .child(icon(i, 12.0, p.text))
        .child(div().min_w_0().truncate().child(label))
}

/// A page: its top row, a line under it, and below that what the caller adds.
pub(crate) fn under_bar(bar: Div) -> Div {
    div().flex().flex_col().size_full().min_h_0().child(bar).child(div().flex_none().h(px(1.0)).my(px(SPACE_XS)).mr(px(SPACE_M)).bg(pal().sep))
}

/// A video's length, in the corner of its small picture.
pub(crate) fn length_badge(length: String) -> Div {
    let dark = Color32::from_black_alpha(170);
    div().absolute().right(px(4.0)).bottom(px(4.0)).px(px(5.0)).rounded(px(ROUND_BAR)).bg(dark).text_color(Color32::WHITE).text_size(px(11.5)).line_height(px(16.0)).child(length)
}

/// A small picture, with its length on it when it's a video's.
pub(super) fn with_length(pic: impl IntoElement, facts: Option<crate::videothumb::Facts>) -> Div {
    div().relative().flex_none().child(pic).children(facts.filter(|f| f.seconds > 0.0).map(|f| length_badge(f.length())))
}

/// The small picture of a file in a box of this size; `glyph` stands in when there's none.
pub(crate) fn preview(thumbs: &mut Thumbs, path: &Path, w: f32, h: f32, scale: f32, glyph: &str) -> Div {
    let p = pal();
    let name = path.to_string_lossy();
    // (By its name alone: a drive that is away would hold the window up.)
    let visual = crate::videothumb::is_video(path) || crate::viewer::known(path);
    let mut shown = None;
    if visual {
        if let Some(Thumb::Ready(pic)) = thumbs.get(&name, w.max(h) * scale) {
            let [iw, ih] = pic.size.map(|v| v as f32);
            let k = (w / iw).min(h / ih);
            shown = Some(pic.sized(iw * k, ih * k));
        }
    }
    let base = div().relative().flex_none().w(px(w)).h(px(h)).flex().items_center().justify_center().rounded(px(TILE_ROUND));
    match shown {
        // (On a very small picture the length would cover it.)
        Some(pic) => base.child(with_length(pic, thumbs.facts(&name).filter(|_| w >= 64.0))),
        None => base.bg(p.bg.gamma_multiply(0.9)).child(icon(glyph, (h * 0.4).min(30.0), p.weak)),
    }
}

/// A file in a card: its small picture, its name over a line of details, and its buttons.
pub(crate) fn file_line(picture: Div, name: String, details: String, buttons: impl IntoElement) -> Div {
    let words = col().flex_1().min_w_0().gap(px(3.0)).child(div().min_w_0().truncate().text_size(px(CARD_TITLE)).child(name)).child(small(details));
    row().gap(px(CARD_GAP)).child(picture).child(words).child(buttons)
}

/// A card with an icon and a title over what the caller adds.
pub(crate) fn panel(i: &str, title: &str, sub: &str, body: impl IntoElement) -> Div {
    card_box().child(card_head(i, title, sub)).child(div().mt(px(SPACE_M)).pl(px(CARD_INDENT)).child(body))
}

/// Under the cards: the button that does the work, and what it's about to do.
pub(crate) fn action_row(button: impl IntoElement, note: Option<String>) -> Div {
    wrap().gap(px(SPACE_XL)).child(button).children(note.map(small))
}
