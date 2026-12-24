//! The shutter between the setup and the app: the C that turns on the setup's card goes on turning, gets
//! its sixth blade, closes over the window and opens on the app. Only where Sharecrab is new.
//!
//! - here: how it moves, and what the shaders are told (shutter.hlsl and shutter.wgsl draw all of it).
//! - `sys::shutter`: on Windows a window of the setup over the card and the app, which covers both while
//!   the app starts; on Linux, where there is no card, a layer in the app's own window at its first start.
//!
//! The logo is a true iris with one blade missing: each blade turns around its place at the rim, and one
//! angle moves them all. The loading animation (icons.rs) is the same iris, so the shutter can begin at any
//! of its pictures: it shows that animation's own pictures first, and they give way to the blades drawn here
//! while both move alike.

use crate::icons::{blades, LOADING_FRAMES};

#[cfg(windows)]
pub use crate::sys::shutter::{behind, Under};
#[cfg(target_os = "linux")]
pub use crate::sys::shutter::{over, wanted};
#[cfg(test)]
mod tests;

/// Seconds: from the C on the card to the closed shutter, and from there to the clear window.
pub const CLOSES: f32 = 1.27;
pub const OPENS: f32 = 0.98;
/// How long it stays closed where nothing has to be waited for.
#[cfg(target_os = "linux")]
pub const RESTS: f32 = 0.12;

/// How far from the blades they are looked at: closed, and when they are out of sight.
const NEAR: f32 = 150.0;
const NEAREST: f32 = 126.0;
/// How large a blade is, and how many pixels one of its units has at a distance of 1 (the shaders: R, VIEW).
const BLADE: f32 = 70.0;
const VIEW: f32 = 1800.0;
/// From the middle to a corner of a window that the blades cover and clear at these distances.
const REACH: f32 = 702.0;
/// The angle of the blades: closed, a little past the middle so that no hole is left there, and from there
/// to where they are out of sight.
const SHUT: f32 = -0.15;
const CLEAR: f32 = 59.7;
/// The loading animation's C, in the size of its picture.
const RIM: f32 = 0.8;
/// Its pictures a second.
const RATE: f32 = 60.0;
/// Seconds: the animation's own pictures are gone, and from when to when its speed becomes the shutter's.
const FADES: f32 = 0.2;
const TAKES: [f32; 2] = [0.1, 0.8];
/// What the blades do in the loading animation, at every tenth picture: how far they are turned, their
/// angle, and how far the C leans to the side and to the back (all in degrees; measured from its pictures).
const LOADING: [[f32; 4]; LOADING_FRAMES / 10] = [
    [0.0, 17.9, -0.6, 0.1],
    [-5.0, 18.6, -0.2, 0.2],
    [-15.1, 20.0, 0.6, 0.6],
    [-15.5, 19.9, 3.2, 1.2],
    [-2.5, 17.3, 7.1, 1.0],
    [34.6, 11.7, 11.5, -1.2],
    [93.1, 6.2, 13.7, -5.0],
    [163.8, 3.2, 12.3, -6.2],
    [236.2, 3.6, 5.7, -3.7],
    [299.2, 5.8, -0.3, -0.4],
    [342.2, 10.7, -5.7, 3.8],
    [362.2, 16.0, -11.5, 7.0],
    [365.5, 18.9, -14.1, 7.1],
    [364.0, 19.4, -11.7, 2.7],
    [359.9, 18.4, -4.0, 0.2],
    [358.6, 17.5, -2.3, -0.9],
    [359.3, 17.6, -0.9, -0.3],
    [360.0, 17.9, -0.6, 0.1],
];
/// Degrees in a second: while it closes at its end, and while it waits. And the seconds from one to the other.
const TURNS: f32 = 63.0;
const WAITS: f32 = 12.0;
const SLOWS: f32 = 0.4;

/// What the shaders are told, in pixels where nothing else is said.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// Width, height, how large the blades are drawn, and how round the window's corners are.
    pub frame: [f32; 4],
    /// How far away they are, how far they are turned, their angle, and how much of the sixth is there.
    pub blades: [f32; 4],
    /// Their middle, from the window's; the light on their sides; and how solid the card is.
    pub place: [f32; 4],
    /// The card: left, top, right and bottom.
    pub card: [f32; 4],
    /// How far they lean to the side and to the back, each as a sine and a cosine.
    pub lean: [f32; 4],
    /// The loading animation's picture: half its width, how much of it is there; and how far from the
    /// blades' middle the letters of the card are covered.
    pub loading: [f32; 4],
    /// The colours of its two glows.
    pub glow: [[f32; 4]; 2],
    /// The blades' colours in light: where it falls on them, and away from it.
    pub lit: [[f32; 4]; 6],
    pub shade: [[f32; 4]; 6],
}

/// Where the shutter comes from: a card and the C that turns on it, from the window's middle.
#[derive(Clone, Copy, Debug)]
pub struct Start {
    /// The middle of the loading animation and half its width.
    pub at: (f32, f32),
    pub half: f32,
    /// Which of its pictures it's at, counted on over the turns.
    pub frame: f32,
    /// Left, top, right and bottom.
    pub card: [f32; 4],
    /// The card isn't on the screen yet: the shutter draws all of it.
    pub alone: bool,
}

impl Start {
    /// The loading animation's picture `t` seconds after the shutter took over (or before).
    pub fn picture(&self, t: f32) -> usize {
        (self.frame + t * RATE).round().max(0.0) as usize % LOADING_FRAMES
    }

    /// How many pixels wide it is on the card.
    pub fn pixels(&self) -> u32 {
        (self.half * 2.0).round().max(1.0) as u32
    }
}

/// Whether anything of the loading animation's own pictures is left by then.
pub fn loads(t: f32) -> bool {
    t < FADES
}

/// What the blades do at this picture of the loading animation, as in `LOADING`.
fn loading(frame: f32) -> [f32; 4] {
    let all = LOADING.len() as isize;
    let x = frame / 10.0;
    let (k, f) = (x.floor() as isize, x - x.floor());
    // (Each turn begins where the last one ended.)
    let at = |i: isize, value: usize| LOADING[i.rem_euclid(all) as usize][value] + if value == 0 { 360.0 * i.div_euclid(all) as f32 } else { 0.0 };
    std::array::from_fn(|v| {
        let [a, b, c, d] = [at(k - 1, v), at(k, v), at(k + 1, v), at(k + 2, v)];
        b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
    })
}

/// Smooth at both ends, also in its speed.
fn ease(t: f32, from: f32, to: f32) -> f32 {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    k * k * k * (k * (6.0 * k - 15.0) + 10.0)
}

fn mix(a: f32, b: f32, part: f32) -> f32 {
    a + (b - a) * part
}

/// How far a turn at this speed goes on while it slows down.
fn slows(speed: f32, t: f32) -> f32 {
    speed * SLOWS * (1.0 - (-t / SLOWS).exp())
}

/// How far the shutter turns on its own, from standing still.
fn turns(t: f32, opens: Option<f32>) -> f32 {
    let moving = t.min(CLOSES);
    let closing = 50.0 * ease(moving, 0.0, CLOSES) + TURNS * moving * moving * (1.0 / CLOSES - moving / (3.0 * CLOSES * CLOSES));
    let waited = (opens.unwrap_or(t).min(t) - CLOSES).max(0.0);
    let waiting = WAITS * waited + slows(TURNS - WAITS, waited);
    let opening = opens.map_or(0.0, |at| {
        let speed = WAITS + (TURNS - WAITS) * (-waited / SLOWS).exp();
        slows(speed, (t - at).max(0.0)) + 26.0 * ease(t - at, 0.0, OPENS)
    });
    closing + waiting + opening
}

/// How far the blades are turned (in degrees), without a jump in their speed: it goes over from the loading
/// animation's to the shutter's.
fn turned(frame: f32, t: f32, opens: Option<f32>) -> f32 {
    const STEPS: usize = 64;
    let of_loading = |t: f32| loading(frame + t * RATE)[0];
    let taken = t.min(TAKES[1]);
    if taken <= 0.0 {
        return of_loading(t);
    }
    let at = |i: usize| taken * i as f32 / STEPS as f32;
    let steps = (0..STEPS).map(|i| {
        let (a, b) = (at(i), at(i + 1));
        mix(of_loading(b) - of_loading(a), turns(b, opens) - turns(a, opens), ease((a + b) / 2.0, TAKES[0], TAKES[1]))
    });
    of_loading(0.0) + steps.sum::<f32>() + turns(t, opens) - turns(taken, opens)
}

/// The shutter over a window of this size, `t` seconds after it took over the C (before, it only turns).
/// `opens`: when it opened or will, not before `CLOSES`.
pub fn pose(size: (u32, u32), corner: f32, start: &Start, t: f32, opens: Option<f32>) -> Pose {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let unit = w.hypot(h) / 2.0 / REACH;
    let open = opens.map_or(0.0, |at| (t - at).max(0.0));
    let whole = [-w / 2.0, -h / 2.0, w / 2.0, h / 2.0];
    let first = BLADE * VIEW * unit / (start.half * RIM).max(1.0);
    let far = (mix(first.ln(), NEAR.ln(), ease(t, 0.0, CLOSES)) + (NEAREST / NEAR).ln() * ease(open, 0.0, OPENS)).exp();
    let there = 1.0 - ease(t, 0.05, 1.1);
    // (The card only grows once it's solid: what is behind it would show around it.)
    let grown = ease(t, 0.3, 1.15);
    // The angle and the lean go on a little as in the loading animation, while the shutter takes them over.
    let on = t.min(FADES) + slows(1.0, (t - FADES).max(0.0)) / 2.0;
    let [_, angle, side, back] = loading(start.frame + on * RATE);
    let angle = mix(angle, SHUT, ease(t, FADES, CLOSES)) + CLEAR * ease(open, 0.0, 0.93);
    let lean = 1.0 - ease(t, FADES, TAKES[1]);
    let [side, back] = [side, back].map(|v| (v * lean).to_radians());
    let covers = opens.is_none_or(|at| t < at);
    let solid = if !covers { 0.0 } else if start.alone { 1.0 } else { ease(t, 0.0, 0.35) };
    let half = start.half * first / far;
    let letters = if !covers { 0.0 } else if start.alone { w + h } else { half * RIM + 1.5 };
    let five = blades();
    let (lit, shade) = colours(&five);
    Pose {
        frame: [w, h, unit, corner],
        blades: [far, turned(start.frame, t, opens), angle, ease(t, 0.37, 0.95)],
        place: [start.at.0 * there, start.at.1 * there, ease(open, 0.0, 0.4), solid],
        card: std::array::from_fn(|i| mix(start.card[i], whole[i], grown) + whole[i % 2 + 2]),
        lean: [side.sin(), side.cos(), back.sin(), back.cos()],
        loading: [half, 1.0 - ease(t, 0.0, FADES), letters, 0.0],
        // As on the card (icons.rs: `banner_back`).
        glow: [five[3].0, five[0].0].map(|[r, g, b]| [r, g, b, 1.0]),
        lit,
        shade,
    }
}

/// The logo's five blades in light, and the sixth, which it doesn't have: it leads from the last colour
/// back to the first.
fn colours(five: &[([f32; 3], [f32; 3]); 5]) -> ([[f32; 4]; 6], [[f32; 4]; 6]) {
    let light = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let mixed = |a: [f32; 3], b: [f32; 3], part| std::array::from_fn(|i| mix(a[i], b[i], part));
    let sixth = (mixed(five[3].0, five[0].0, 0.25), mixed(five[3].1, five[0].1, 0.5));
    let all: [([f32; 3], [f32; 3]); 6] = std::array::from_fn(|i| *five.get(i).unwrap_or(&sixth));
    let in_light = |c: [f32; 3]| [light(c[0]), light(c[1]), light(c[2]), 1.0];
    (all.map(|c| in_light(c.0)), all.map(|c| in_light(c.1)))
}

/// Whether nothing of it is left to see.
pub fn is_over(t: f32, opens: Option<f32>) -> bool {
    opens.is_some_and(|at| t >= at + OPENS)
}

/// The bytes of what the shaders are told.
pub fn bytes(pose: &Pose) -> &[u8] {
    // SAFETY: it holds only numbers of four bytes, without gaps between them.
    unsafe { std::slice::from_raw_parts((&raw const *pose).cast(), size_of::<Pose>()) }
}
