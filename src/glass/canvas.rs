//! The steps from the picture behind a window to its glass, the same on every system. What draws a
//! step, and on what, is the system's (`Brush`).

use super::{Look, Pane, LEAST};

/// So much of the screen around the window is blurred with it, for its edges.
pub const AROUND: f32 = 96.0;
const PANES: usize = 4;

/// What the shaders are told (glass.hlsl and glass.wgsl: Look).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Told {
    pub frame: [f32; 4],
    pub step: [f32; 4],
    panes: [Pane; PANES],
}

impl Told {
    /// For `cut`: where the screen's picture is known.
    fn knows(area: [f32; 4]) -> Told {
        let mut told = Told::default();
        told.panes[0].area = area;
        told
    }

    /// For `cut`: all of a picture of this size, at half the size.
    pub fn halves(size: (u32, u32)) -> Told {
        Told { frame: [0.0, 0.0, size.0 as f32, size.1 as f32], step: [0.0, 0.0, 2.0, 0.0], ..Told::knows([f32::MIN, f32::MIN, f32::MAX, f32::MAX]) }
    }
}

/// The shaders, by their place in a brush's list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Cut,
    Down,
    Up,
    Glass,
}

/// What draws the steps.
pub trait Brush {
    /// A picture that can be drawn on and read.
    type Sheet;
    /// What a step draws on.
    type Target;
    type Error;

    fn sheet(&self, size: (u32, u32)) -> Result<Self::Sheet, Self::Error>;
    fn target(sheet: &Self::Sheet) -> &Self::Target;
    fn pass(&self, step: Step, from: &[&Self::Sheet], to: &Self::Target, size: (u32, u32), told: Told);
}

/// A sheet and its size.
struct Kept<S> {
    sheet: S,
    size: (u32, u32),
}

fn sheet<B: Brush>(b: &B, size: (u32, u32)) -> Result<Kept<B::Sheet>, B::Error> {
    let size = (size.0.max(1), size.1.max(1));
    Ok(Kept { sheet: b.sheet(size)?, size })
}

/// What depends on the window's size and the blur.
struct Fitted<S> {
    size: (u32, u32),
    /// What lies behind at half the size, before it is made soft.
    behind: Kept<S>,
    soft: Soft<S>,
    clearer: Soft<S>,
}

/// The sheets on which a picture is made soft: halved again and again, and back.
struct Soft<S> {
    small: Vec<Kept<S>>,
    back: Vec<Kept<S>>,
}

/// How often a picture is halved for a blur, and how far apart the reads lie: each time it is
/// halved, the blur is twice as wide, and the reads' distance does the rest.
fn halved(blur: f32) -> (usize, f32) {
    let halves = if blur > 0.0 { (blur.ceil() as usize).min(5) } else { 0 };
    (halves, (blur - halves as f32).clamp(-1.0, 0.0).exp2())
}

impl<S> Soft<S> {
    fn new<B: Brush<Sheet = S>>(b: &B, halves: usize, part: impl Fn(usize) -> (u32, u32)) -> Result<Soft<S>, B::Error> {
        let sheets = |r: std::ops::Range<usize>| r.map(|i| sheet(b, part(i))).collect::<Result<Vec<_>, _>>();
        Ok(Soft { small: sheets(1..halves + 1)?, back: sheets(0..halves)? })
    }

    /// The picture made soft; with no halving, as it is. `spread`: how far apart the reads lie (1: a full step).
    fn made<'a, B: Brush<Sheet = S>>(&'a self, b: &B, from: &'a Kept<S>, spread: f32) -> &'a S {
        let mut last = from;
        let steps = self.small.iter().map(|to| (Step::Down, to)).chain(self.back.iter().rev().map(|to| (Step::Up, to)));
        for (step, to) in steps {
            let told = Told { frame: [to.size.0 as f32, to.size.1 as f32, 0.0, 0.0], step: [spread / last.size.0 as f32, spread / last.size.1 as f32, 0.0, 0.0], ..Default::default() };
            b.pass(step, &[&last.sheet], B::target(&to.sheet), to.size, told);
            last = to;
        }
        &last.sheet
    }
}

/// What lies behind, and the glass over it.
pub struct Canvas<B: Brush> {
    pub brush: B,
    /// The screen at half the size, without the window, and how large that is.
    pub screen: Option<(B::Sheet, (u32, u32))>,
    fitted: Option<Fitted<B::Sheet>>,
}

impl<B: Brush> Canvas<B> {
    pub fn new(brush: B) -> Canvas<B> {
        Canvas { brush, screen: None, fitted: None }
    }

    /// The glass over the part of the screen at `x` and `y`. `goes_on`: the window is on another screen too.
    pub fn paint(&mut self, (x, y): (i32, i32), goes_on: bool, size: (u32, u32), look: &Look, to: &B::Target) -> Result<(), B::Error> {
        let ((halves, spread), (few, near)) = (halved(look.blur.max(LEAST)), halved(look.clearer));
        let b = &self.brush;
        if self.fitted.as_ref().is_none_or(|f| f.size != size || f.soft.back.len() != halves || f.clearer.back.len() != few) {
            self.fitted = None;
            let part = |i: usize| ((size.0 + 2 * AROUND as u32).div_ceil(2 << i), (size.1 + 2 * AROUND as u32).div_ceil(2 << i));
            self.fitted = Some(Fitted { size, behind: sheet(b, part(0))?, soft: Soft::new(b, halves, part)?, clearer: Soft::new(b, few, part)? });
        }
        let (Some((screen, half)), Some(f)) = (&self.screen, &self.fitted) else { return Ok(()) };
        // From the kept picture, which is half as large as the screen.
        let from = [(x as f32 - AROUND) / 2.0, (y as f32 - AROUND) / 2.0];
        // Beyond an edge of the screen the edge's colours go on, but where the window is on another
        // screen, nothing is known: it's plain glass there.
        let (sw, sh) = (half.0 as f32, half.1 as f32);
        let (right, bottom) = ((x as f32 + size.0 as f32) / 2.0, (y as f32 + size.1 as f32) / 2.0);
        // (The edges of a maximised window can lie a few pixels outside.)
        let known = [if goes_on && x < -24 { 0.0 } else { f32::MIN }, if goes_on && y < -24 { 0.0 } else { f32::MIN }, if goes_on && right > sw + 12.0 { sw } else { f32::MAX }, if goes_on && bottom > sh + 12.0 { sh } else { f32::MAX }];
        b.pass(Step::Cut, &[screen], B::target(&f.behind.sheet), f.behind.size, Told { frame: [0.0, 0.0, sw, sh], step: [from[0], from[1], 1.0, 0.0], ..Told::knows(known) });
        let (soft, clearer) = (f.soft.made(b, &f.behind, spread), f.clearer.made(b, &f.behind, near));
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut told = Told { frame: [w, h, w + 2.0 * AROUND, h + 2.0 * AROUND], step: [0.0, 0.0, AROUND, look.panes.len().min(PANES) as f32], ..Default::default() };
        for (to, p) in told.panes.iter_mut().zip(&look.panes) {
            *to = p.within(w, h);
        }
        b.pass(Step::Glass, &[soft, clearer], to, size, told);
        Ok(())
    }
}
