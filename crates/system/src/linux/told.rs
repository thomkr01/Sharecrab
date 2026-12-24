//! What a script inside the desktop tells about its windows. KDE and GNOME run such a
//! script, and both answer in the same form.

use std::time::Duration;

use serde::Deserialize;

use super::front;
use crate::{FILLS_SCREEN, ON_TOP, Place, Seen};

/// The desktop answers within some thousandths of a second, but it can be busy.
pub const LONGEST_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Deserialize)]
pub struct Rect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl From<Rect> for Place {
    fn from(rect: Rect) -> Self {
        let Rect {
            x,
            y,
            width,
            height,
        } = rect;
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Deserialize)]
struct Owner {
    id: String,
    title: String,
}

#[derive(Deserialize)]
pub struct Window {
    pub id: String,
    title: String,
    kind: String,
    process: Option<u32>,
    pub place: Rect,
    inside: Rect,
    /// All that the program draws, also its own shadow. Only GNOME tells it.
    pub drawn: Option<Rect>,
    front: bool,
    above: bool,
    below: bool,
    full: bool,
    frameless: bool,
    everywhere: bool,
    /// It was made for X11.
    old: bool,
    /// It is not minimised or on another workspace.
    pub seen: bool,
    owner: Option<Owner>,
}

impl From<Window> for Seen {
    fn from(window: Window) -> Self {
        let states = [
            (window.above, ON_TOP),
            (window.below, "always below"),
            (window.full, FILLS_SCREEN),
            (window.frameless, "without a border"),
            (window.everywhere, "on every workspace"),
            (window.old, "made for X11"),
        ];
        Self {
            program: window
                .process
                .and_then(front::program_of)
                .unwrap_or_else(|| front::short(&window.kind).to_owned()),
            id: window.id,
            title: window.title,
            kind: window.kind,
            process: window.process,
            place: window.place.into(),
            inside: Some((window.inside.width, window.inside.height)),
            front: window.front,
            states: Self::those(&states),
            owner: window.owner.map(|owner| (owner.id, owner.title)),
            parts: None,
        }
    }
}
