//! The tools of the editor, each in one place: its name, its key, its tip and what it does.

use super::shapes::{Can, Kind};
use super::Editor;

crate::every::every! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Tool {
        /// Pick what was drawn: click one, or drag a box around several; then move, resize, recolour,
        /// retype or delete them.
        Select,
        Rect,
        Ellipse,
        Arrow,
        Line,
        Pen,
        Highlight,
        Text,
        Step,
        Blur,
        Pixelate,
        /// Paint the area solid black: the pixels underneath are gone
        /// from the saved picture, so no text reading (OCR or AI) can bring them back.
        Redact,
        Crop,
    }
}

/// An area of the picture (whole pixels): from the left, from the top, how wide and how high.
pub type Area = (u32, u32, u32, u32);

/// What a tool does.
pub enum Does {
    Pick,
    Draw(Kind),
    /// Changes an area of the picture itself.
    Change(fn(&mut Editor, Area)),
}

pub struct Info {
    pub label: &'static str,
    /// The letter that chooses it.
    pub key: &'static str,
    pub tip: &'static str,
    pub does: Does,
}

impl Tool {
    pub fn info(self) -> Info {
        use Does::*;
        let row = |label, key, tip, does| Info { label, key, tip, does };
        match self {
            Tool::Select => row("\u{E8B0} Select", "V", "Pick what you drew: click it, or drag a box around several. Then move it, pull its corners, change its colour or size, or type on a text you picked.", Pick),
            Tool::Rect => row("▭ Box", "R", "", Draw(Kind::Rect)),
            Tool::Ellipse => row("◯ Circle", "E", "", Draw(Kind::Ellipse)),
            Tool::Arrow => row("➜ Arrow", "A", "", Draw(Kind::Arrow)),
            Tool::Line => row("╱ Line", "L", "", Draw(Kind::Line)),
            Tool::Pen => row("\u{F8F0} Pen", "P", "Draw freehand.", Draw(Kind::Pen)),
            Tool::Highlight => row("▮ Highlight", "H", "", Draw(Kind::Highlight)),
            Tool::Text => row("T Text", "T", "", Draw(Kind::Text(String::new()))),
            Tool::Step => row("① Step", "I", "", Draw(Kind::Step { series: 0, n: 1 })),
            Tool::Blur => row("◌ Blur", "B", "", Change(Editor::blur)),
            Tool::Pixelate => row("▦ Pixelate", "X", "", Change(Editor::pixelate)),
            Tool::Redact => row("■ Redact", "D", "", Change(Editor::redact)),
            Tool::Crop => row("⛶ Crop", "C", "", Change(Editor::crop)),
        }
    }

    /// The tip on its button, with its key.
    pub fn tip(self) -> String {
        let Info { key, tip, .. } = self.info();
        format!("{tip} Shortcut: {key}").trim_start().into()
    }

    /// The kind of shape it draws, and what that can do.
    pub fn draws(self) -> Option<Kind> {
        match self.info().does {
            Does::Draw(kind) => Some(kind),
            Does::Pick | Does::Change(_) => None,
        }
    }

    pub fn can(self) -> Option<Can> {
        self.draws().map(|k| k.can())
    }

    /// Changes an area of the picture itself.
    pub fn changes(self) -> bool {
        matches!(self.info().does, Does::Change(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_its_own_key() {
        for (i, t) in Tool::ALL.iter().enumerate() {
            let same = Tool::ALL[i + 1..].iter().find(|o| o.info().key == t.info().key);
            assert!(same.is_none(), "{t:?} and {same:?} have the same key");
        }
    }
}
