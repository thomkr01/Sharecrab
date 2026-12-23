//! The after-capture question: the capture and its steps, one card for each group. The window of
//! its own and the question over the main window both show it.

use super::{card_box, card_head};
use crate::style::*;
use crate::icons::{ask_buttons, check, col, icon, pal, row, text, weak};
use crate::tasks::Steps;
use gpui::{div, prelude::*, px, relative, rgb, AnyElement, App, Div, Window};
use std::rc::Rc;

/// The groups: icon, title and the places of their steps in `Steps::rows`.
const GROUPS: [(&str, &str, &[usize]); 5] = [
    ("\u{E91B}", "Picture", &[0, 1, 2, 4, 5]),
    ("\u{E74E}", "Files", &[6, 7, 8, 9, 13]),
    ("\u{E8C8}", "Clipboard", &[3, 10, 11, 12]),
    ("\u{E721}", "Analysis", &[14, 15, 16]),
    ("\u{E898}", "Sharing", &[17, 18, 19]),
];

/// The question, as large as its room. `picture` fills the card on the left, `size` is the
/// capture's own size, `tick` turns one step over and `answer` says whether to go on.
pub(super) fn view(
    picture: AnyElement,
    size: (u32, u32),
    steps: &Steps,
    tick: impl Fn(usize, &mut Window, &mut App) + 'static,
    answer: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Div {
    let p = pal();
    let tick = Rc::new(tick);
    let mut steps = steps.clone();
    let delete = steps.upload && steps.delete_after;
    let rows = steps.rows();
    let enabled = rows.iter().filter(|(_, on)| **on).count();

    let header = row()
        .flex_none()
        .gap(px(SPACE_XL))
        .pb(px(SPACE_M))
        .border_b_1()
        .border_color(p.sep)
        .child(icon("\u{E70F}", CARD_ICON, p.accent))
        .child(text("After capture").text_size(px(23.0)).line_height(px(30.0)));
    let left = card_box()
        .mb_0()
        .w(relative(0.37))
        .h_full()
        .flex()
        .flex_col()
        .gap(px(SPACE_M))
        .child(div().relative().flex_1().min_h_0().rounded(px(ROUND_SMALL)).overflow_hidden().bg(p.field).child(picture))
        .child(weak(format!("{} × {} pixels", size.0, size.1)));
    let groups = GROUPS.iter().map(|&(glyph, title, places)| {
        let cells = places.iter().filter(|&&i| crate::sys::shows(rows[i].0)).map(|&i| {
            let (name, on) = (rows[i].0, *rows[i].1);
            let tick = tick.clone();
            div().w(relative(0.5)).child(check(("step", i), on, name, move |_, w, cx| tick(i, w, cx)))
        });
        card_box().py(px(SPACE_M)).child(card_head(glyph, title, "")).child(div().flex().flex_wrap().mt(px(SPACE_XXS)).pl(px(CARD_INDENT)).children(cells))
    });
    let right = div().id("steps").flex_1().min_w_0().h_full().overflow_y_scroll().children(groups);
    let warning = rgb(if p.dark { 0xffb792 } else { 0xa33c00 });
    let footer = row()
        .flex_none()
        .gap(px(SPACE_M))
        .child(weak(format!("{enabled} selected for this capture")))
        .children(delete.then(|| weak("·")))
        .children(delete.then(|| text("Deletes local file after upload").text_color(warning)))
        .child(div().flex_1())
        .child(ask_buttons(&[("Cancel", false), ("Continue", true)], move |k, w, cx| answer(k == 1, w, cx)).mt_0());

    col()
        .size_full()
        .gap(px(SPACE_L))
        .child(header)
        .child(div().flex_1().min_h_0().flex().gap(px(SPACE_XL)).child(left).child(right))
        .child(footer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_is_in_one_group() {
        let mut places: Vec<usize> = GROUPS.iter().flat_map(|g| g.2.iter().copied()).collect();
        places.sort_unstable();
        assert_eq!(places, (0..Steps::default().rows().len()).collect::<Vec<_>>());
    }
}
