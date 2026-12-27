//! The colour and sizes to draw with, which are kept for the next picture.

use super::{Editor, Outcome, Style, LINE_WIDTHS, TEXT_SIZES};
use crate::icons::geo::*;
use crate::kinds::EditorStyle;
use gpui::Context;
use std::ops::RangeInclusive;

/// Not changed for so long, a colour or size is kept.
const STYLE_RESTS: std::time::Duration = std::time::Duration::from_millis(300);

impl Editor {
    /// What was drawn with last.
    pub fn set_style(&mut self, EditorStyle { color: [r, g, b, a], line, text, back }: EditorStyle) {
        let within = |v: f32, sizes: RangeInclusive<f32>| v.clamp(*sizes.start(), *sizes.end());
        self.style = Style { color: Color32::from_rgba_unmultiplied(r, g, b, a), width: within(line, LINE_WIDTHS), size: within(text, TEXT_SIZES), back, ..self.style };
    }

    pub(super) fn style_now(&self) -> EditorStyle {
        EditorStyle { color: self.style.color.to_srgba_unmultiplied(), line: self.style.width, text: self.style.size, back: self.style.back }
    }

    /// A colour or size that nobody was told of yet.
    pub fn style_left(&mut self) -> Option<EditorStyle> {
        self.style_rests.take().map(|_| self.style_now())
    }

    /// Told once it rests: a slider that is dragged changes it all the time.
    pub(crate) fn style_chosen(&mut self, cx: &mut Context<Self>) {
        self.style_rests = Some(cx.spawn(async move |e, cx| {
            cx.background_executor().timer(STYLE_RESTS).await;
            let _ = e.update(cx, |e, cx| e.style_left().into_iter().for_each(|style| cx.emit(Outcome::Style(style))));
        }));
    }
}
