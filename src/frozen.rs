//! Drawing on the frozen screen: the area that was picked stays there with the editor's tools beside it,
//! and is taken when the person is done. The pickers of each system start it, with a window that lies
//! over the screen already. Nothing of it exists before that or stays after it.

mod area;
mod now;
mod view;

use crate::capture::Rect;
use crate::editor::Editor;
use crate::icons::geo::{pos2, vec2, Pos2, Rect as Place};
use crate::icons::Pic;
use crate::tasks::{Shared, Steps};
use gpui::{prelude::*, App, Window};
use image::RgbaImage;
use now::{Now, Slot};
use std::sync::Arc;

/// The screen that is drawn on.
pub struct Screen {
    pub picture: RgbaImage,
    /// The same on the graphics card.
    pub pic: Pic,
    /// What was picked, in its pixels.
    pub area: Rect,
}

crate::every::every! {
    /// What becomes of the finished picture.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Does {
        /// The after-capture steps of the settings.
        Steps,
        Copy,
        Save,
        Upload,
    }
}

impl Does {
    /// Its button and what that says.
    pub fn button(self) -> (&'static str, &'static str) {
        match self {
            Does::Steps => ("✔ Done", "Save, copy and upload as your after-capture steps say (Enter)"),
            Does::Copy => ("Copy", "Only copy it (Ctrl+C)"),
            Does::Save => ("Save", "Only save it (Ctrl+Shift+S)"),
            Does::Upload => ("Upload", "Only upload it"),
        }
    }

    /// Only these steps. None: those of the settings.
    pub fn only(self) -> Option<Steps> {
        let mut steps = Steps::default();
        match self {
            Does::Steps => return None,
            Does::Copy => steps.copy_image = true,
            Does::Save => steps.save = true,
            Does::Upload => steps.upload = true,
        }
        Some(steps)
    }
}

pub struct Drawn {
    pub picture: RgbaImage,
    /// Where it was, in the pixels of the screen's picture.
    pub area: Rect,
    pub end: End,
}

/// How the drawing ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct End {
    /// What was drawn is still in it.
    pub edited: bool,
    pub does: Does,
    /// Sharecrab ends: nothing can be asked any more.
    pub leaving: bool,
}

/// Where the screen's picture is in the window.
#[derive(Clone)]
pub struct On {
    /// Its corner, in the window's pixels.
    pub at: (i32, i32),
    /// How many of those one pixel of the picture is.
    pub finer: f32,
    /// The screens that the picture shows, in its pixels. The bar stays on one of them.
    pub screens: Vec<Rect>,
    /// The picture's size.
    size: (i32, i32),
}

/// The same for a window that is drawn at this scale: in its own units.
#[derive(Clone, Copy)]
struct Scaled {
    corner: Pos2,
    scale: f32,
}

impl On {
    pub fn new(at: (i32, i32), finer: f32, screens: Vec<Rect>) -> On {
        On { at, finer, screens, size: (0, 0) }
    }

    fn at(&self, scale: f32) -> Scaled {
        Scaled { corner: pos2(self.at.0 as f32 / scale, self.at.1 as f32 / scale), scale: self.finer / scale }
    }

    /// The screen with most of this area.
    fn screen_of(&self, area: Rect) -> Rect {
        let shows = |s: &&Rect| s.intersect(&area).map_or(0, |r| r.w as i64 * r.h as i64);
        self.screens.iter().max_by_key(shows).copied().unwrap_or(Rect { x: 0, y: 0, w: self.size.0, h: self.size.1 })
    }
}

impl Scaled {
    fn place(&self, (x, y): (i32, i32)) -> Pos2 {
        self.corner + vec2(x as f32, y as f32) * self.scale
    }

    fn rect(&self, r: Rect) -> Place {
        Place::from_min_size(self.place((r.x, r.y)), vec2(r.w as f32, r.h as f32) * self.scale)
    }

    fn pixel(&self, at: Pos2) -> (i32, i32) {
        let p = (at - self.corner) / self.scale;
        (p.x.round() as i32, p.y.round() as i32)
    }
}

static NOW: Slot = Slot::new();

/// Sharecrab ends: what is drawn on now is taken as it is.
pub fn finish_now() {
    if let Some(view) = NOW.open() {
        crate::sys::window::later(move |cx| {
            let _ = view.update(cx, |f, cx| f.finish_now(cx));
        });
    }
}

/// The system ends Sharecrab, and who started the drawing may not get to its picture any more: that picture
/// as it is, and whether something was drawn. For who started it, the drawing was called off.
pub fn take(cx: &mut App) -> Option<(RgbaImage, bool)> {
    match NOW.take()? {
        Now::Open(view) => view.update(cx, |f, cx| f.take(cx)).ok(),
        Now::Made(drawn) => Some((drawn.picture, drawn.end.edited)),
    }
}

/// What the person made, once the drawing is over. None: called off.
pub fn made() -> Option<Drawn> {
    match NOW.take()? {
        Now::Made(drawn) => Some(drawn),
        // (The window went with its screen, and nothing was drawn.)
        Now::Open(_) => None,
    }
}

/// Waits for the end of the drawing. The picture is then in `made`.
pub struct Answer(async_channel::Receiver<()>);

impl Answer {
    pub async fn wait(self) {
        // (An error: the window is gone.)
        let _ = self.0.recv().await;
    }
}

/// What to show over the frozen screen in this window, and the answer to wait for. The window gets the
/// keyboard from who opened it.
pub fn show(screen: Screen, mut on: On, shared: Arc<Shared>, window: &mut Window, cx: &mut App) -> (gpui::AnyView, Answer) {
    let Screen { picture, pic, area } = screen;
    on.size = (picture.width() as i32, picture.height() as i32);
    let picture = Arc::new(picture);
    let mut editor = Editor::new(picture.clone(), None, None);
    editor.set_drawn((picture, pic));
    let (tell, told) = async_channel::bounded(1);
    let view = cx.new(|cx| view::Frozen::new(editor, area, on, shared, tell, cx));
    NOW.begin(view.downgrade());
    let of = view.downgrade();
    window.on_window_should_close(cx, move |_, cx| {
        let _ = of.update(cx, |f, cx| f.leave(cx));
        // (All windows over the screens close together.)
        false
    });
    (view.into(), Answer(told))
}
