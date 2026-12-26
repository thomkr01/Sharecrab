//! The shutter between the setup and the app: the C that turns on the setup's card goes on turning, gets
//! its sixth blade, closes over the window and opens on the app: after an installation, over another Sharecrab too, and after
//! an update with "Install now".
//!
//! - here: how it moves, and what the shaders are told (shutter.hlsl and shutter.wgsl draw all of it).
//! - `sys::shutter`: on Windows a window of the setup over the card and the app, which covers both while
//!   the app starts; on Linux, where there is no card, a layer in the app's own window.
//!
//! The logo is a true iris with one blade missing: each blade turns around its place at the rim, and one
//! angle moves them all. The loading animation (icons.rs) is the same iris, so the shutter can begin at any
//! of its pictures: it shows that animation's own pictures first, and they give way to the blades drawn here
//! while both move alike.

use crate::icons::{blades, LOADING_FRAMES};

#[cfg(test)]
mod tests;

/// Seconds: from the turning C on the card to the closed shutter, and from there to the clear window. In the same
/// picture in which the shutter is closed, the card has the window's size (`grown`).
const CLOSES: f32 = 1.12;
pub const OPENS: f32 = 0.98;
/// When the card begins to grow, and when that would end. (What is left of it at `CLOSES` is less than a pixel.)
const GROWS: [f32; 2] = [0.3, 1.15];
/// The shutter begins only while the C turns: from the first to the last of these pictures of the loading animation.
const SPINS: [f32; 2] = [44.0, 88.0];
/// Between two turns the C nearly stands still, and swings back a little before the next one. From this picture on, the
/// next turn comes soon enough. From any other the blades drawn here, still as small as on the card, speed up for this
/// many seconds until they turn as fast and stand as they do at the first of `SPINS`.
const SWUNG: f32 = 20.0;
const HURRIES: f32 = 0.4;

/// How far from the blades they are looked at: closed, and when they are out of sight.
const NEAR: f32 = 150.0;
const NEAREST: f32 = 126.0;
/// How large a blade is, and how many pixels one of its units has at a distance of 1 (the shaders: R, VIEW).
const BLADE: f32 = 70.0;
const VIEW: f32 = 1800.0;
/// From the middle to a corner of a window that the blades cover and clear at these distances.
const REACH: f32 = 702.0;
/// The angle of the blades: closed, a little past the middle so that no hole is left there, and from there
/// to where they are out of sight. They come from `COMES`, and don't stop as they close: they go on past the middle by
/// this part of the way and turn over there, until `TURNS_OVER`.
const SHUT: f32 = -0.05;
const COMES: f32 = 6.0;
const PAST: f32 = 0.15;
const TURNS_OVER: f32 = 1.468;
const CLEAR: f32 = 59.7;
/// The loading animation's C, in the size of its picture.
const RIM: f32 = 0.8;
/// Its pictures a second.
const RATE: f32 = 60.0;
/// Seconds: the animation's own pictures are gone, and from when to when its speed becomes the shutter's.
const FADES: f32 = 0.2;
const TAKES: [f32; 2] = [0.08, 0.35];
/// When it stands upright.
const UPRIGHT: f32 = 0.8;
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
const WAITS: f32 = 40.0;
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
    /// Its picture in a turn.
    fn first(&self) -> f32 {
        self.frame.rem_euclid(LOADING_FRAMES as f32)
    }

    /// Whether the C rests, so that its next turn has to be made here.
    fn rests(&self) -> bool {
        !(SWUNG..=SPINS[1]).contains(&self.first())
    }

    /// How many seconds go by until the C turns.
    fn waits(&self) -> f32 {
        if self.rests() { HURRIES } else { (SPINS[0] - self.first()).max(0.0) / RATE }
    }

    /// The loading animation's picture `t` seconds after the shutter came (or before).
    pub fn picture(&self, t: f32) -> usize {
        (self.frame + t * RATE).round().max(0.0) as usize % LOADING_FRAMES
    }

    /// How much of the loading animation's own pictures is left by then. They don't show a turn that is made here.
    fn left(&self, t: f32) -> f32 {
        let (from, fades) = if self.rests() { (0.0, FADES * 0.6) } else { (self.waits(), FADES) };
        1.0 - ease(t, from, from + fades)
    }

    pub fn loads(&self, t: f32) -> bool {
        self.left(t) > 0.0
    }

    /// What the blades do until the C turns, as in `LOADING`.
    fn before(&self, t: f32) -> [f32; 4] {
        let now = loading(self.frame + t * RATE);
        if t <= 0.0 || !self.rests() {
            return now;
        }
        let speed = |frame: f32| (loading(frame + 0.5)[0] - loading(frame - 0.5)[0]) * RATE;
        // (A swing that has begun ends smoothly. Otherwise it only goes forward.)
        let had = if self.first() < SWUNG { speed(self.frame) } else { speed(self.frame).max(0.0) };
        let then = loading(SPINS[0] + (t - HURRIES) * RATE);
        let [_, angle, side, back] = std::array::from_fn(|v| mix(now[v], then[v], ease(t, 0.0, HURRIES)));
        [loading(self.frame)[0] + goes_over(had, speed(SPINS[0]), HURRIES, t), angle, side, back]
    }

    /// Out of which picture the blades begin to move, and how far they have turned besides.
    fn taken(&self) -> (f32, f32) {
        if self.rests() { (SPINS[0], self.before(HURRIES)[0] - loading(SPINS[0])[0]) } else { (self.frame + self.waits() * RATE, 0.0) }
    }

    /// How long the blades have moved by then.
    fn moves(&self, t: f32) -> f32 {
        t - self.waits()
    }

    /// When the shutter is closed.
    pub fn closes(&self) -> f32 {
        self.waits() + CLOSES
    }

    /// How far the card has grown to the size of the window. (Only once it's solid: what is behind it would show
    /// around it.)
    pub fn grown(&self, t: f32) -> f32 {
        let t = self.moves(t);
        if t >= CLOSES { 1.0 } else { ease(t, GROWS[0], GROWS[1]) }
    }

    /// How many pixels wide it is on the card.
    pub fn pixels(&self) -> u32 {
        (self.half * 2.0).round().max(1.0) as u32
    }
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
pub fn ease(t: f32, from: f32, to: f32) -> f32 {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    k * k * k * (k * (6.0 * k - 15.0) + 10.0)
}

fn mix(a: f32, b: f32, part: f32) -> f32 {
    a + (b - a) * part
}

/// How far something goes in `t` seconds while its speed goes smoothly over to another one in `takes`.
fn goes_over(from: f32, to: f32, takes: f32, t: f32) -> f32 {
    let k = t / takes;
    from * t + (to - from) * takes * k * k * k * k * (k * (k - 3.0) + 2.5)
}

/// How far a turn at this speed goes on while it slows down.
fn slows(speed: f32, t: f32) -> f32 {
    speed * SLOWS * (1.0 - (-t / SLOWS).exp())
}

/// How far the shutter turns on its own. Its speed goes smoothly over from the C's to its own.
fn turns(speed: f32, t: f32, opens: Option<f32>) -> f32 {
    let closing = goes_over(speed, TURNS, CLOSES, t.min(CLOSES));
    let waited = (opens.unwrap_or(t).min(t) - CLOSES).max(0.0);
    let waiting = WAITS * waited + slows(TURNS - WAITS, waited);
    let opening = opens.map_or(0.0, |at| {
        let speed = WAITS + (TURNS - WAITS) * (-waited / SLOWS).exp();
        slows(speed, (t - at).max(0.0)) + 26.0 * ease(t - at, 0.0, OPENS)
    });
    closing + waiting + opening
}

/// How far the blades are turned (in degrees), without a jump in their speed: it goes over from the loading
/// animation's to the shutter's. `frame`: the picture of the loading animation at which they began to move.
fn turned(frame: f32, t: f32, opens: Option<f32>) -> f32 {
    const STEPS: usize = 64;
    let of_loading = |t: f32| loading(frame + t * RATE)[0];
    let speed = (of_loading(TAKES[1]) - of_loading(0.0)) / TAKES[1];
    let taken = t.min(TAKES[1]);
    if taken <= 0.0 {
        return of_loading(t);
    }
    let at = |i: usize| taken * i as f32 / STEPS as f32;
    let steps = (0..STEPS).map(|i| {
        let (a, b) = (at(i), at(i + 1));
        mix(of_loading(b) - of_loading(a), turns(speed, b, opens) - turns(speed, a, opens), ease((a + b) / 2.0, TAKES[0], TAKES[1]))
    });
    of_loading(0.0) + steps.sum::<f32>() + turns(speed, t, opens) - turns(speed, taken, opens)
}

/// Their angle until the shutter opens. `from`: the loading animation's.
fn closing(from: f32, t: f32) -> f32 {
    let from = mix(from, COMES, ease(t, FADES, UPRIGHT));
    from * (1.0 - (1.0 + PAST) * ease(t, FADES, TURNS_OVER)) + SHUT * ease(t, FADES, CLOSES)
}

/// The shutter over a window of this size, `t` seconds after it came over the C (before, that only turns).
/// `opens`: when it opened or will, not before `Start::closes`.
pub fn pose(size: (u32, u32), corner: f32, start: &Start, t: f32, opens: Option<f32>) -> Pose {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let grown = start.grown(t);
    // From here on, the time counts from where the blades begin to move, out of the turning C.
    let (waits, left) = (start.waits(), start.left(t));
    let (taken, ahead) = start.taken();
    let before = start.before(t.min(waits));
    let (t, opens) = (t - waits, opens.map(|at| at - waits));
    let unit = w.hypot(h) / 2.0 / REACH;
    let open = opens.map_or(0.0, |at| (t - at).max(0.0));
    let whole = [-w / 2.0, -h / 2.0, w / 2.0, h / 2.0];
    let first = BLADE * VIEW * unit / (start.half * RIM).max(1.0);
    let far = (mix(first.ln(), NEAR.ln(), ease(t, 0.0, CLOSES)) + (NEAREST / NEAR).ln() * ease(open, 0.0, OPENS)).exp();
    let there = 1.0 - ease(t, 0.05, 1.1);
    // The angle and the lean go on a little as in the loading animation, while the shutter takes them over.
    let on = t.min(FADES) + slows(1.0, (t - FADES).max(0.0)) / 2.0;
    let [turn, angle, side, back] = if t < 0.0 { before } else { loading(taken + on * RATE) };
    let turn = if t < 0.0 { turn } else { ahead + turned(taken, t, opens) };
    let angle = closing(angle, t) + CLEAR * ease(open, 0.0, 0.93);
    let lean = 1.0 - ease(t, FADES, UPRIGHT);
    let [side, back] = [side, back].map(|v| (v * lean).to_radians());
    let covers = opens.is_none_or(|at| t < at);
    let solid = if !covers { 0.0 } else if start.alone { 1.0 } else { ease(t, 0.0, 0.35) };
    let half = start.half * first / far;
    let letters = if !covers { 0.0 } else if start.alone { w + h } else { half * RIM + 1.5 };
    let five = blades();
    let (lit, shade) = colours(&five);
    Pose {
        frame: [w, h, unit, corner],
        blades: [far, turn, angle, ease(t, 0.37, 0.95)],
        place: [start.at.0 * there, start.at.1 * there, ease(open, 0.0, 0.4), solid],
        card: std::array::from_fn(|i| mix(start.card[i], whole[i], grown) + whole[i % 2 + 2]),
        lean: [side.sin(), side.cos(), back.sin(), back.cos()],
        loading: [half, left, letters, 0.0],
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
