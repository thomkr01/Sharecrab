//! What undo and redo go back to. A step keeps only what its change took from the picture: a few hundred
//! kilobytes for a small area, where all of a 4K picture would be 33 MB.

use super::shapes::Shape;
use super::tools::Area;
use crate::stepnumbers::Numbering;
use image::RgbaImage;
use std::sync::Arc;

/// How many steps there are at most.
const MOST: usize = 60;

/// The picture, what's drawn on it, and the next number.
pub type State = (Arc<RgbaImage>, Vec<Shape>, Numbering);

struct Step {
    picture: Before,
    shapes: Vec<Shape>,
    number: Numbering,
}

/// The picture on the other side of a step, by how it differs from the one on this side.
enum Before {
    Same,
    /// Only here, from this corner.
    Area((u32, u32), RgbaImage),
    /// All of it: it was cut, turned or adjusted.
    Whole(Arc<RgbaImage>),
}

impl Before {
    /// The picture on the other side, from the one on this side.
    fn onto(&self, now: &Arc<RgbaImage>) -> Arc<RgbaImage> {
        match self {
            Before::Same => now.clone(),
            Before::Area(at, part) => {
                let mut img = (**now).clone();
                crate::shrink::put(&mut img, part, *at);
                Arc::new(img)
            }
            Before::Whole(img) => img.clone(),
        }
    }

    /// The same step seen from the other side.
    fn back(&self, now: &Arc<RgbaImage>) -> Before {
        match self {
            Before::Same => Before::Same,
            Before::Area((x, y), part) => Before::Area((*x, *y), crate::shrink::cut(now, (*x, *y, part.width(), part.height()))),
            Before::Whole(_) => Before::Whole(now.clone()),
        }
    }
}

pub struct Steps {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// So many steps lead to the picture that was opened or saved last. None: none does any more.
    saved: Option<usize>,
    /// The one before it, while that one is still being saved.
    before: Option<usize>,
}

impl Default for Steps {
    fn default() -> Steps {
        Steps { undo: Vec::new(), redo: Vec::new(), saved: Some(0), before: None }
    }
}

impl Steps {
    /// Something changes now: what was drawn before it. If the picture changes too, `changes` comes next.
    pub fn add(&mut self, shapes: Vec<Shape>, number: Numbering) {
        // (What comes after a step that was taken back takes the place of what was there.)
        let there = self.undo.len();
        self.each(|n| Some(n).filter(|n| *n <= there));
        self.undo.push(Step { picture: Before::Same, shapes, number });
        if self.undo.len() > MOST {
            self.undo.remove(0);
            self.each(|n| n.checked_sub(1));
        }
        self.redo.clear();
    }

    /// Something changed in the newest step, which can have been saved already.
    pub fn touched(&mut self) {
        let newest = self.undo.len();
        self.each(|n| Some(n).filter(|n| *n != newest));
    }

    fn each(&mut self, change: impl Fn(usize) -> Option<usize>) {
        [&mut self.saved, &mut self.before].into_iter().for_each(|n| *n = n.and_then(&change));
    }

    /// The picture is saved as it is now.
    pub fn mark_saved(&mut self) {
        self.before = self.saved.replace(self.undo.len());
    }

    /// Saving it went wrong: it's as it was before.
    pub fn not_saved(&mut self) {
        self.saved = self.before.take();
    }

    /// Whether it is the one that was opened or saved last.
    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.undo.len())
    }

    /// The picture `was` like this before the newest step's change, and differs only in `area` (None: anywhere).
    pub fn changes(&mut self, was: &Arc<RgbaImage>, area: Option<Area>) {
        let Some(step) = self.undo.last_mut() else { return };
        step.picture = match (&step.picture, area) {
            (Before::Same, Some(area)) => Before::Area((area.0, area.1), crate::shrink::cut(was, area)),
            // (Changed once more in the same step, as with the sliders: it goes back to before the first.)
            (before, _) => Before::Whole(before.onto(was)),
        };
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.undo.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, now: State) -> State {
        go(&mut self.undo, &mut self.redo, now)
    }

    pub fn redo(&mut self, now: State) -> State {
        go(&mut self.redo, &mut self.undo, now)
    }
}

/// Over the newest step of `from`, which is one of `to` then.
fn go(from: &mut Vec<Step>, to: &mut Vec<Step>, (base, shapes, number): State) -> State {
    let Some(step) = from.pop() else { return (base, shapes, number) };
    to.push(Step { picture: step.picture.back(&base), shapes, number });
    (step.picture.onto(&base), step.shapes, step.number)
}

/// A change that is no step yet.
impl super::Editor {
    /// Something was moved, and the button is still down: that is a change too.
    pub(super) fn dragged(&self) -> bool {
        use super::SelDrag::*;
        matches!(&self.sel_drag, Some(Move { orig, .. } | Resize { orig, .. } | Point { orig, .. } | Rotate { orig, .. }) if *orig != self.shapes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{shapes::{Kind, Style}, Editor, Tool};
    use super::*;
    use crate::icons::geo::*;
    use crate::imgtools::Adjust;

    impl Steps {
        /// The pixels that are kept only to go back and forth.
        fn pixels(&self) -> usize {
            let of = |s: &Step| match &s.picture {
                Before::Same => 0,
                Before::Area(_, part) => part.pixels().len(),
                Before::Whole(img) => img.pixels().len(),
            };
            self.undo.iter().chain(&self.redo).map(of).sum()
        }
    }

    fn editor() -> Editor {
        Editor::new(RgbaImage::from_fn(300, 200, |x, y| image::Rgba([(x * 7) as u8, (y * 5) as u8, (x ^ y) as u8, 255])), None, None)
    }

    fn draw(e: &mut Editor, x: f32) {
        let style = Style { color: Color32::WHITE, width: 3.0, fill: false, size: 20.0, back: false };
        e.commit(Shape::new(Kind::Rect, pos2(x, 10.0), pos2(x + 20.0, 40.0), style));
    }

    /// Back and forth through every kind of change, the picture is what it was after each, to the pixel.
    #[test]
    fn each_step_goes_back_and_forth_exactly() {
        let mut e = editor();
        let light = |e: &mut Editor, light: f32| {
            e.sliding = Some(Adjust { light, ..Default::default() });
            e.apply_levels();
        };
        let changes: [&dyn Fn(&mut Editor); 14] = [
            &|e| draw(e, 10.0),
            &|e| e.raster_op(Tool::Redact, pos2(20.0, 20.0), pos2(60.0, 50.0)),
            // Over the one before it, and twice the same.
            &|e| e.raster_op(Tool::Pixelate, pos2(40.0, 30.0), pos2(140.0, 90.0)),
            &|e| e.raster_op(Tool::Blur, pos2(40.0, 30.0), pos2(140.0, 90.0)),
            &|e| draw(e, 50.0),
            &|e| light(e, 30.0),
            &|e| draw(e, 90.0),
            &|e| e.raster_op(Tool::Redact, pos2(-10.0, 150.0), pos2(400.0, 400.0)),
            &|e| e.raster_op(Tool::Crop, pos2(30.0, 20.0), pos2(280.0, 180.0)),
            &|e| e.raster_op(Tool::Blur, pos2(100.0, 60.0), pos2(180.0, 120.0)),
            &|e| e.turn_picture(crate::photo_edit::Turn::Left),
            &|e| e.raster_op(Tool::Redact, pos2(0.0, 0.0), pos2(50.0, 50.0)),
            &|e| {
                // The sliders moved twice are one step.
                light(e, 20.0);
                light(e, -20.0);
            },
            &|e| draw(e, 100.0),
        ];
        let mut after = vec![(e.base.clone(), e.shapes.clone())];
        for change in changes {
            change(&mut e);
            after.push((e.base.clone(), e.shapes.clone()));
        }
        assert_eq!(e.steps.len(), changes.len());
        let same = |e: &Editor, n: usize| assert!(e.base == after[n].0 && e.shapes == after[n].1, "not as it was after {n} changes");
        for _ in 0..2 {
            for n in (0..changes.len()).rev() {
                e.undo();
                same(&e, n);
            }
            e.undo();
            same(&e, 0);
            for n in 1..=changes.len() {
                e.redo();
                same(&e, n);
            }
            e.redo();
            same(&e, changes.len());
        }
        // Back a little and on another way: what was undone is gone.
        (0..5).for_each(|_| e.undo());
        e.raster_op(Tool::Redact, pos2(10.0, 10.0), pos2(30.0, 30.0));
        assert!(!e.steps.can_redo());
        e.undo();
        same(&e, changes.len() - 5);
    }

    /// The sliders after a shape was drawn, without a step of their own: it goes back to before them.
    #[test]
    fn a_change_without_a_step_goes_with_the_one_before_it() {
        let mut e = editor();
        let first = e.base.clone();
        for light in [20.0, 40.0] {
            e.sliding = Some(Adjust { light, ..Default::default() });
            e.apply_levels();
            draw(&mut e, light);
        }
        assert_eq!(e.steps.len(), 3);
        (0..3).for_each(|_| e.undo());
        assert!(e.base == first && e.shapes.is_empty());
    }

    #[test]
    fn a_small_change_keeps_little() {
        let mut e = editor();
        for n in 0..80 {
            draw(&mut e, n as f32);
            e.raster_op(Tool::Redact, pos2(n as f32, 60.0), pos2(n as f32 + 20.0, 70.0));
        }
        assert_eq!((e.steps.len(), e.steps.pixels()), (MOST, MOST / 2 * 200));
        (0..30).for_each(|_| e.undo());
        assert_eq!(e.steps.pixels(), MOST / 2 * 200);
    }
}
