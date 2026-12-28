//! What can be drawn on a picture. A shape is a kind, a place and a style. All that a kind can do
//! and looks like stands here: a new one is a line in `Kind`, and the compiler names each table
//! that doesn't know it yet.

use crate::letters::{label_rect, text_rect};
use crate::icons::geo::*;
use crate::style::{BODY, LABEL_BACK, ROUND_SMALL};

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: Kind,
    pub place: Place,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlight,
    Text(String),
    /// A numbered step.
    Step { series: u32, n: u32 },
}

/// Where a shape is (picture pixels).
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// From one corner to the other, turned by `angle` (radians, clockwise) about the middle.
    Area { a: Pos2, b: Pos2, angle: f32 },
    /// Through these points, in this order. They turn by themselves.
    Way(Vec<Pos2>),
    /// At one point: the top left of a text (turned about the middle of its letters), the middle of a step.
    Spot { pos: Pos2, angle: f32 },
}

/// How a shape looks. Each has it all; `Can` tells what counts for its kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub color: Color32,
    /// How thick its line is.
    pub width: f32,
    /// Filled, not an outline.
    pub fill: bool,
    /// The size of its letters.
    pub size: f32,
    /// Its letters stand on a background.
    pub back: bool,
}

/// How a shape comes into the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drawn {
    /// Dragged from corner to corner.
    Across,
    /// Dragged from its start to its end.
    Along,
    /// Along the pointer's way.
    Freely,
    /// With a click.
    Click,
}

/// What a kind of shape can do: the controls, grips and guidelines go by this.
#[derive(Clone, Copy)]
pub struct Can {
    pub drawn: Drawn,
    /// Its line can be thicker or thinner.
    pub width: bool,
    /// It can be filled.
    pub fill: bool,
    /// Its letters can be bigger or smaller, from and to. It keeps its proportions then.
    pub size: Option<(f32, f32)>,
    /// Its letters can have a background.
    pub back: bool,
    /// It can have bends between its ends.
    pub bends: bool,
    /// It looks different when it's turned.
    pub turns: bool,
    /// How far outside it its selection outline is drawn (screen points): a text's own box is the
    /// outline (so it lines up exactly with what it meets), others get a little room.
    pub outline: f32,
}

impl Kind {
    pub fn can(&self) -> Can {
        let none = Can { drawn: Drawn::Click, width: false, fill: false, size: None, back: false, bends: false, turns: true, outline: 3.0 };
        match self {
            Kind::Rect | Kind::Ellipse => Can { drawn: Drawn::Across, width: true, fill: true, ..none },
            Kind::Arrow | Kind::Line => Can { drawn: Drawn::Along, width: true, bends: true, ..none },
            Kind::Pen => Can { drawn: Drawn::Freely, width: true, ..none },
            Kind::Highlight => Can { drawn: Drawn::Across, ..none },
            Kind::Text(_) => Can { size: Some((4.0, 400.0)), back: true, outline: 0.0, ..none },
            Kind::Step { .. } => Can { size: Some((6.0, 300.0)), turns: false, ..none },
        }
    }

    /// Where one drawn from `a` to `b` is.
    fn place(&self, a: Pos2, b: Pos2) -> Place {
        match self.can().drawn {
            Drawn::Across => Place::Area { a, b, angle: 0.0 },
            Drawn::Along | Drawn::Freely => Place::Way(vec![a, b]),
            Drawn::Click => Place::Spot { pos: a, angle: 0.0 },
        }
    }
}

impl Place {
    /// Change every point it stands on.
    fn each_point(&mut self, mut f: impl FnMut(&mut Pos2)) {
        match self {
            Place::Area { a, b, .. } => {
                f(a);
                f(b);
            }
            Place::Way(points) => points.iter_mut().for_each(f),
            Place::Spot { pos, .. } => f(pos),
        }
    }

    fn angle(&mut self) -> Option<&mut f32> {
        match self {
            Place::Area { angle, .. } | Place::Spot { angle, .. } => Some(angle),
            Place::Way(_) => None,
        }
    }
}

/// How an area is painted.
#[derive(Clone, Copy)]
pub enum Ink {
    Full,
    /// Only its edge, this thick.
    Edge(f32),
    /// Like a marker: the picture shows through.
    Marker,
}

/// What shapes are drawn on: the screen, or the picture that's saved.
pub trait Surface {
    fn area(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32);
    fn oval(&mut self, r: Rect, angle: f32, ink: Ink, color: Color32);
    /// A line with round ends through these points.
    fn way(&mut self, points: &[Pos2], width: f32, color: Color32);
    /// The area between these corners, filled.
    fn corners(&mut self, points: &[Pos2], color: Color32);
    fn dot(&mut self, at: Pos2, radius: f32, color: Color32);
    /// A line of text from its top left, turned about the middle of its letters.
    fn text(&mut self, pos: Pos2, text: &str, size: f32, angle: f32, color: Color32);
    /// Its middle here.
    fn label(&mut self, middle: Pos2, text: &str, size: f32, color: Color32);
}

impl Shape {
    /// One drawn from `a` to `b` (or put at `a`).
    pub fn new(kind: Kind, a: Pos2, b: Pos2, style: Style) -> Shape {
        Shape { place: kind.place(a, b), kind, style }
    }

    pub fn can(&self) -> Can {
        self.kind.can()
    }

    /// The words of a text.
    pub fn words(&self) -> Option<&str> {
        match &self.kind {
            Kind::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The series of a numbered step, and its number in it.
    pub fn step(&self) -> Option<(u32, u32)> {
        match self.kind {
            Kind::Step { series, n } => Some((series, n)),
            _ => None,
        }
    }

    pub fn step_mut(&mut self) -> Option<(&mut u32, &mut u32)> {
        match &mut self.kind {
            Kind::Step { series, n } => Some((series, n)),
            _ => None,
        }
    }

    pub fn draw(&self, on: &mut dyn Surface) {
        let Style { color, width, fill, size, back } = self.style;
        let ink = if fill { Ink::Full } else { Ink::Edge(width) };
        match (&self.kind, &self.place) {
            (Kind::Rect, &Place::Area { a, b, angle }) => on.area(Rect::from_two_pos(a, b), angle, ink, color),
            (Kind::Ellipse, &Place::Area { a, b, angle }) => on.oval(Rect::from_two_pos(a, b), angle, ink, color),
            (Kind::Highlight, &Place::Area { a, b, angle }) => on.area(Rect::from_two_pos(a, b), angle, Ink::Marker, highlight_color(color)),
            (Kind::Arrow, Place::Way(points)) => {
                let (shaft, head) = arrow_parts(points, width);
                on.way(&shaft, width, color);
                on.corners(&head, color);
            }
            (Kind::Line, Place::Way(points)) => on.way(&curve(points), width, color),
            (Kind::Pen, Place::Way(points)) => on.way(points, width, color),
            (Kind::Text(text), &Place::Spot { pos, angle }) => {
                if back {
                    self.draw_back(on);
                }
                on.text(pos, text, size, angle, color);
            }
            (Kind::Step { n, .. }, &Place::Spot { pos, .. }) => {
                on.dot(pos, size * STEP_REACH, color);
                on.label(pos, &n.to_string(), size * 0.9, step_text_color(color));
            }
            // (`Kind::place` gives each its own.)
            (Kind::Rect | Kind::Ellipse | Kind::Highlight | Kind::Arrow | Kind::Line | Kind::Pen | Kind::Text(_) | Kind::Step { .. }, _) => {}
        }
    }

    /// The background of a text, without its letters.
    pub fn draw_back(&self, on: &mut dyn Surface) {
        if let Some((r, angle)) = self.frame() {
            on.corners(&rounded(r, self.style.size * BACK_ROUND, angle), back_color(self.style.color));
        }
    }

    /// One that turns as a whole: its box before turning, and its turn.
    pub fn frame(&self) -> Option<(Rect, f32)> {
        match (&self.place, &self.kind) {
            (&Place::Area { a, b, angle }, _) => Some((Rect::from_two_pos(a, b), angle)),
            (&Place::Spot { pos, angle }, Kind::Text(text)) => {
                let letters = text_rect(pos, text, self.style.size);
                if !self.style.back {
                    return Some((letters, angle));
                }
                // It turns with its letters, about their middle.
                let r = label_rect(pos, text, self.style.size);
                let beside = r.center() - letters.center();
                Some((r.translate(rot(beside, angle) - beside), angle))
            }
            (Place::Spot { .. }, Kind::Step { .. } | Kind::Rect | Kind::Ellipse | Kind::Highlight | Kind::Arrow | Kind::Line | Kind::Pen) | (Place::Way(_), _) => None,
        }
    }

    /// What it turns about: the middle of a text's letters, with and without a background.
    pub fn pivot(&self) -> Option<Pos2> {
        match (&self.place, &self.kind) {
            (&Place::Spot { pos, .. }, Kind::Text(text)) => Some(text_rect(pos, text, self.style.size).center()),
            _ => self.frame().map(|f| f.0.center()),
        }
    }

    /// The points of a line that can be bent: its start, its bends, its end.
    pub fn line(&self) -> Option<&[Pos2]> {
        match &self.place {
            Place::Way(points) if self.can().bends => Some(points),
            _ => None,
        }
    }

    pub fn line_mut(&mut self) -> Option<&mut Vec<Pos2>> {
        let bends = self.can().bends;
        match &mut self.place {
            Place::Way(points) if bends => Some(points),
            _ => None,
        }
    }

    /// The box it takes, `pad` more on every side (turned shapes by the box around them).
    fn boxed(&self, pad: f32) -> Rect {
        match (self.frame(), &self.place) {
            (Some((r, angle)), _) if angle == 0.0 => r.expand(pad),
            (Some((r, angle)), _) if self.kind == Kind::Ellipse => ellipse_hull(r.expand(pad), angle),
            (Some((r, angle)), _) => hull(&corners(r.expand(pad), angle)),
            (None, Place::Way(points)) if self.can().bends => hull(&curve(points)).expand(pad),
            (None, Place::Way(points)) => hull(points).expand(pad),
            (None, Place::Area { a: pos, .. } | Place::Spot { pos, .. }) => Rect::from_center_size(*pos, Vec2::splat(self.style.size * STEP_REACH * 2.0)).expand(pad),
        }
    }

    /// The box it takes (lines without their thickness).
    pub fn bounds(&self) -> Rect {
        self.boxed(0.0)
    }

    /// How much its line reaches beyond its box: half its thickness, for outlines.
    pub fn line_pad(&self) -> f32 {
        match self.kind {
            Kind::Rect | Kind::Ellipse if self.style.fill => 0.0,
            Kind::Rect | Kind::Ellipse | Kind::Line | Kind::Pen => self.style.width / 2.0,
            Kind::Arrow | Kind::Highlight | Kind::Text(_) | Kind::Step { .. } => 0.0,
        }
    }

    /// The box it covers as drawn: lines with their thickness and an arrow with its head. Things
    /// line up with these edges (the outside of a line), and with their middles.
    pub fn outer_bounds(&self) -> Rect {
        match (&self.kind, &self.place) {
            (Kind::Arrow, Place::Way(points)) => {
                let (shaft, head) = arrow_parts(points, self.style.width);
                let shaft = if points.len() == 2 { &shaft[..1] } else { &shaft };
                hull(shaft).expand(self.style.width / 2.0).union(hull(&head))
            }
            _ => self.boxed(self.line_pad()),
        }
    }

    /// The outline drawn around it when it's picked, `pad` outside: its turned box (with its line), or its box.
    pub fn outline(&self, pad: f32) -> [Pos2; 4] {
        match self.frame() {
            Some((r, a)) => corners(r.expand(self.line_pad() + pad), a),
            None => corners(self.outer_bounds().expand(pad), 0.0),
        }
    }

    /// Whether a point is on it: 2 on it, 1 inside an outline (a weaker pick), 0 not.
    pub fn hit(&self, p: Pos2, tol: f32) -> u8 {
        // A turned shape: the point turned back with it, then tested as if it weren't turned.
        let p = self.frame().filter(|f| f.1 != 0.0).map_or(p, |(r, a)| rotate_about(p, r.center(), -a));
        let on = |b: bool| if b { 2 } else { 0 };
        let within = |inside: bool, edge: bool| match (self.style.fill, edge, inside) {
            (true, ..) => on(inside || edge),
            (_, true, _) => 2,
            (_, _, inside) => inside as u8,
        };
        let m = self.style.width / 2.0 + tol;
        match (&self.kind, &self.place) {
            (Kind::Rect, &Place::Area { a, b, .. }) => {
                let r = Rect::from_two_pos(a, b);
                within(r.contains(p), if self.style.fill { r.expand(tol).contains(p) } else { r.expand(m).contains(p) && !r.shrink(m).contains(p) })
            }
            (Kind::Ellipse, &Place::Area { a, b, .. }) => {
                let r = Rect::from_two_pos(a, b);
                let (rx, ry) = ((r.width() / 2.0).max(0.5), (r.height() / 2.0).max(0.5));
                let q = p - r.center();
                let d = ((q.x / rx).powi(2) + (q.y / ry).powi(2)).sqrt();
                within(d <= 1.0, (d - 1.0).abs() * rx.min(ry) <= m)
            }
            (Kind::Line, Place::Way(points)) => on(path_dist(p, &curve(points)) <= m),
            (Kind::Arrow, Place::Way(points)) => on(path_dist(p, &curve(points)) <= self.style.width * 1.75 + tol),
            (Kind::Pen, Place::Way(points)) => on(match points[..] {
                [only] => only.distance(p) <= m,
                _ => path_dist(p, points) <= m,
            }),
            (Kind::Highlight, &Place::Area { a, b, .. }) => on(Rect::from_two_pos(a, b).expand(tol).contains(p)),
            (Kind::Text(_), Place::Spot { .. }) => on(self.frame().is_some_and(|(r, _)| r.expand(tol).contains(p))),
            (Kind::Step { .. }, &Place::Spot { pos, .. }) => on(pos.distance(p) <= self.style.size * STEP_REACH + tol),
            (Kind::Rect | Kind::Ellipse | Kind::Highlight | Kind::Arrow | Kind::Line | Kind::Pen | Kind::Text(_) | Kind::Step { .. }, _) => 0,
        }
    }

    pub fn shift(&mut self, d: Vec2) {
        self.place.each_point(|p| *p += d);
    }

    /// Turn it by `d` radians about `about`.
    pub fn rotate(&mut self, about: Pos2, d: f32) {
        if let Some(c) = self.pivot() {
            self.shift(rotate_about(c, about, d) - c);
            if let Some(a) = self.place.angle() {
                *a = norm_angle(*a + d);
            }
            return;
        }
        self.place.each_point(|p| *p = rotate_about(*p, about, d));
    }

    /// Give one with a frame a new box (before turning), from `from`, its box now. Text grows
    /// with the box's height and keeps its place in it.
    pub fn set_frame(&mut self, from: Rect, to: Rect) {
        match &mut self.place {
            Place::Area { a, b, .. } => (*a, *b) = (to.min, to.max),
            Place::Spot { pos, .. } => {
                let k = if from.height() > 0.01 { to.height() / from.height() } else { 1.0 };
                *pos = to.center() - (from.center() - *pos) * k;
                self.resize_letters(k);
            }
            Place::Way(_) => {}
        }
    }

    /// Letters this many times as big, within what they can be.
    fn resize_letters(&mut self, k: f32) {
        if let Some((least, most)) = self.can().size {
            self.style.size = (self.style.size * k).clamp(least, most);
        }
    }

    /// Stretch it from one box to another (a selection being resized). Text and steps grow
    /// with the box's height; line thickness stays.
    pub fn remap(&mut self, from: Rect, to: Rect) {
        let kx = if from.width() > 0.01 { to.width() / from.width() } else { 1.0 };
        let ky = if from.height() > 0.01 { to.height() / from.height() } else { 1.0 };
        let m = |p: Pos2| Pos2::new(to.min.x + (p.x - from.min.x) * kx, to.min.y + (p.y - from.min.y) * ky);
        if let Some((r, a)) = self.frame().filter(|f| f.1 != 0.0) {
            // Turned: its middle follows the selection, its size grows along its own sides (across
            // for a quarter turn, evenly otherwise).
            let quarter = (a / std::f32::consts::FRAC_PI_2).round();
            let (lx, ly) = if (a - quarter * std::f32::consts::FRAC_PI_2).abs() < 1e-3 {
                if quarter as i32 % 2 == 0 { (kx, ky) } else { (ky, kx) }
            } else {
                let k = (kx * ky).abs().sqrt();
                (k, k)
            };
            self.set_frame(r, Rect::from_center_size(m(r.center()), vec2(r.width() * lx, r.height() * ly)));
            return;
        }
        self.place.each_point(|p| *p = m(*p));
        self.resize_letters(ky);
    }
}

/// Whether all of these keep their proportions when their size changes.
pub fn keep_proportions(which: &[usize], shapes: &[Shape]) -> bool {
    which.iter().all(|&i| shapes.get(i).is_some_and(|s| s.can().size.is_some()))
}

/// The least and the most times as large as before that these can get together: letters end somewhere.
pub fn grows(only_text: bool, which: &[usize], shapes: &[Shape]) -> (f32, f32) {
    let sizes = which.iter().filter(|_| only_text).filter_map(|&i| shapes.get(i)).filter_map(|s| Some((s.can().size?, s.style.size)));
    sizes.fold((0.05, f32::INFINITY), |(least, most), ((small, large), now)| (least.max(small / now), most.min(large / now)))
}

/// How far a step's circle reaches from its middle, as a share of its size.
const STEP_REACH: f32 = 0.75;

/// How round the background of a text is, as a share of its size: as a label in the window.
const BACK_ROUND: f32 = ROUND_SMALL / BODY;

/// Lighter than this (0 black, 1 white), a colour goes with dark. White is then at least three times as light as
/// those that go with it, as large letters need.
const LIGHT: f32 = 0.3;

/// What letters of this colour are easy to read on.
pub(super) fn back_color(letters: Color32) -> Color32 {
    if goes_with_dark(letters) { LABEL_BACK } else { Color32::WHITE }
}

/// The digits on a step of this colour.
pub(super) fn step_text_color(step: Color32) -> Color32 {
    if goes_with_dark(step) { Color32::BLACK } else { Color32::WHITE }
}

/// Whether this colour is easier to read together with a dark one than with white.
fn goes_with_dark(c: Color32) -> bool {
    let light = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    0.2126 * light(r) + 0.7152 * light(g) + 0.0722 * light(b) > LIGHT
}

/// The edge of a box with round corners, turned about its middle.
fn rounded(r: Rect, round: f32, a: f32) -> Vec<Pos2> {
    // (So many for each corner that none shows, however large it is.)
    const STEPS: usize = 24;
    let c = r.center();
    let inner = r.shrink(round);
    let arc = |(quarter, p): (usize, Pos2)| {
        (0..=STEPS).map(move |i| {
            let t = (quarter as f32 + i as f32 / STEPS as f32) * std::f32::consts::FRAC_PI_2;
            rotate_about(p + Vec2::angled(t) * round, c, a)
        })
    };
    [inner.right_bottom(), inner.left_bottom(), inner.left_top(), inner.right_top()].into_iter().enumerate().flat_map(arc).collect()
}

/// The four corners of a box turned about its middle (top-left, top-right, bottom-right, bottom-left).
pub fn corners(r: Rect, a: f32) -> [Pos2; 4] {
    let c = r.center();
    [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| rotate_about(p, c, a))
}

pub fn hull(pts: &[Pos2]) -> Rect {
    pts.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)))
}

/// The exact box around a turned ellipse.
fn ellipse_hull(r: Rect, a: f32) -> Rect {
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let (s, c) = a.sin_cos();
    let ex = ((rx * c).powi(2) + (ry * s).powi(2)).sqrt();
    let ey = ((rx * s).powi(2) + (ry * c).powi(2)).sqrt();
    Rect::from_center_size(r.center(), vec2(ex * 2.0, ey * 2.0))
}

/// An angle between -half a turn and half a turn; a hair from a quarter turn counts as one.
pub fn norm_angle(a: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let mut a = (a + PI).rem_euclid(TAU) - PI;
    let q = (a / FRAC_PI_2).round() * FRAC_PI_2;
    if (a - q).abs() < 1e-4 {
        a = q;
    }
    if (a + PI).abs() < 1e-4 {
        a = PI;
    }
    if a.abs() < 1e-6 {
        0.0
    } else {
        a
    }
}

/// The nearest place to `p` on the way from `a` to `b`.
pub fn seg_near(p: Pos2, a: Pos2, b: Pos2) -> Pos2 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    a + ab * t
}

fn path_dist(p: Pos2, path: &[Pos2]) -> f32 {
    path.windows(2).map(|w| seg_near(p, w[0], w[1]).distance(p)).fold(f32::INFINITY, f32::min)
}

/// The way from point `n` to the next in a smooth curve through all of them, as short straight
/// pieces. With only two points it's straight; with one between them it's one even arc.
pub fn piece(pts: &[Pos2], n: usize) -> Vec<Pos2> {
    if pts.len() == 2 {
        return pts.to_vec();
    }
    between(pts, n, (pts[n].distance(pts[n + 1]) / 4.0).clamp(16.0, 96.0) as usize)
}

/// The same way, of at least three points, in this many pieces.
pub fn between(pts: &[Pos2], n: usize, steps: usize) -> Vec<Pos2> {
    let last = pts.len() - 2;
    // The time each way takes grows with the root of its length: no loops where points are uneven.
    let time = |i: usize| pts[i].distance(pts[i + 1]).sqrt().max(0.01);
    let speed = |i: usize| (pts[i + 1] - pts[i]) / time(i);
    // The speed through a point between two ways, and at the ends as an even arc has it.
    let through = |i: usize| (speed(i) * time(i - 1) + speed(i - 1) * time(i)) / (time(i - 1) + time(i));
    let v0 = if n == 0 { speed(0) * 2.0 - through(1) } else { through(n) };
    let v1 = if n == last { speed(last) * 2.0 - through(last) } else { through(n + 1) };
    let (p0, p1, h) = (pts[n], pts[n + 1], time(n));
    (0..=steps)
        .map(|k| {
            let t = k as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            p0 + (p1 - p0) * (3.0 * t2 - 2.0 * t3) + v0 * (h * (t3 - 2.0 * t2 + t)) + v1 * (h * (t3 - t2))
        })
        .collect()
}

/// A line's whole way through its points.
pub fn curve(pts: &[Pos2]) -> Vec<Pos2> {
    let mut way = vec![pts[0]];
    for n in 0..pts.len() - 1 {
        way.extend_from_slice(&piece(pts, n)[1..]);
    }
    way
}

/// An arrow's line up to its head, and the head's corners. The head points along the last part.
pub fn arrow_parts(pts: &[Pos2], width: f32) -> (Vec<Pos2>, [Pos2; 3]) {
    let mut way = curve(pts);
    let b = pts[pts.len() - 1];
    let all: f32 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
    let len = (width * 3.5).max(12.0).min(all * 0.6);
    // Back along the way to where the head starts.
    let mut left = len;
    let mut base = b;
    while let Some(p) = way.pop() {
        let step = p.distance(base);
        if step >= left {
            base = base + (p - base).normalized() * left;
            way.push(p);
            break;
        }
        left -= step;
        base = p;
    }
    let dir = (b - base).normalized();
    let n = vec2(-dir.y, dir.x) * len * 0.55;
    way.push(base + dir * 1.0);
    (way, [b, base + n, base - n])
}

fn highlight_color(c: Color32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (90 * a as u32 / 255) as u8)
}
