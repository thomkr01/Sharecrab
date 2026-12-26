//! Points, boxes and colours, as Sharecrab's drawing uses them.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pos2 {
    pub x: f32,
    pub y: f32,
}
pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}
pub const fn pos2(x: f32, y: f32) -> Pos2 {
    Pos2 { x, y }
}
impl Vec2 {
    pub const ZERO: Vec2 = vec2(0.0, 0.0);
    pub const fn new(x: f32, y: f32) -> Vec2 {
        vec2(x, y)
    }
    pub const fn splat(v: f32) -> Vec2 {
        vec2(v, v)
    }
    /// The direction at this angle (radians), one long.
    pub fn angled(a: f32) -> Vec2 {
        vec2(a.cos(), a.sin())
    }
    pub fn angle(self) -> f32 {
        self.y.atan2(self.x)
    }
    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }
    pub fn normalized(self) -> Vec2 {
        let l = self.length();
        if l > 0.0 { self / l } else { self }
    }
    pub fn dot(self, o: Vec2) -> f32 {
        self.x * o.x + self.y * o.y
    }
    pub fn rot90(self) -> Vec2 {
        vec2(self.y, -self.x)
    }
    pub fn abs(self) -> Vec2 {
        vec2(self.x.abs(), self.y.abs())
    }
    pub fn min_elem(self) -> f32 {
        self.x.min(self.y)
    }
    pub fn max_elem(self) -> f32 {
        self.x.max(self.y)
    }
    pub fn to_pos2(self) -> Pos2 {
        pos2(self.x, self.y)
    }
}
impl Pos2 {
    pub const ZERO: Pos2 = pos2(0.0, 0.0);
    pub const fn new(x: f32, y: f32) -> Pos2 {
        pos2(x, y)
    }
    pub fn to_vec2(self) -> Vec2 {
        vec2(self.x, self.y)
    }
    pub fn distance(self, o: Pos2) -> f32 {
        (self - o).length()
    }
    pub fn distance_sq(self, o: Pos2) -> f32 {
        (self - o).length_sq()
    }
    pub fn min(self, o: Pos2) -> Pos2 {
        pos2(self.x.min(o.x), self.y.min(o.y))
    }
    pub fn max(self, o: Pos2) -> Pos2 {
        pos2(self.x.max(o.x), self.y.max(o.y))
    }
    pub fn round(self) -> Pos2 {
        pos2(self.x.round(), self.y.round())
    }
    pub fn lerp(self, o: Pos2, t: f32) -> Pos2 {
        self + (o - self) * t
    }
}
impl Add<Vec2> for Pos2 {
    type Output = Pos2;
    fn add(self, r: Vec2) -> Pos2 {
        pos2(self.x + r.x, self.y + r.y)
    }
}
impl Sub<Vec2> for Pos2 {
    type Output = Pos2;
    fn sub(self, r: Vec2) -> Pos2 {
        pos2(self.x - r.x, self.y - r.y)
    }
}
impl Sub for Pos2 {
    type Output = Vec2;
    fn sub(self, r: Pos2) -> Vec2 {
        vec2(self.x - r.x, self.y - r.y)
    }
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, r: Vec2) -> Vec2 {
        vec2(self.x + r.x, self.y + r.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, r: Vec2) -> Vec2 {
        vec2(self.x - r.x, self.y - r.y)
    }
}
impl Neg for Vec2 {
    type Output = Vec2;
    fn neg(self) -> Vec2 {
        vec2(-self.x, -self.y)
    }
}
impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        vec2(self.x * k, self.y * k)
    }
}
impl Mul<Vec2> for f32 {
    type Output = Vec2;
    fn mul(self, v: Vec2) -> Vec2 {
        v * self
    }
}
impl Div<f32> for Vec2 {
    type Output = Vec2;
    fn div(self, k: f32) -> Vec2 {
        vec2(self.x / k, self.y / k)
    }
}
impl AddAssign<Vec2> for Pos2 {
    fn add_assign(&mut self, r: Vec2) {
        *self = *self + r;
    }
}
impl SubAssign<Vec2> for Pos2 {
    fn sub_assign(&mut self, r: Vec2) {
        *self = *self - r;
    }
}
impl AddAssign for Vec2 {
    fn add_assign(&mut self, r: Vec2) {
        *self = *self + r;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: Pos2,
    pub max: Pos2,
}
impl Rect {
    /// Holds nothing; grows to whatever is added.
    pub const NOTHING: Rect = Rect { min: pos2(f32::INFINITY, f32::INFINITY), max: pos2(f32::NEG_INFINITY, f32::NEG_INFINITY) };
    pub const fn from_min_max(min: Pos2, max: Pos2) -> Rect {
        Rect { min, max }
    }
    pub fn from_min_size(min: Pos2, size: Vec2) -> Rect {
        Rect { min, max: min + size }
    }
    pub fn from_center_size(c: Pos2, size: Vec2) -> Rect {
        Rect::from_min_size(c - size / 2.0, size)
    }
    pub fn from_two_pos(a: Pos2, b: Pos2) -> Rect {
        Rect { min: a.min(b), max: a.max(b) }
    }
    pub fn from_points(all: &[Pos2]) -> Rect {
        all.iter().fold(Rect::NOTHING, |r, p| Rect { min: r.min.min(*p), max: r.max.max(*p) })
    }
    pub fn width(&self) -> f32 {
        self.max.x - self.min.x
    }
    pub fn height(&self) -> f32 {
        self.max.y - self.min.y
    }
    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }
    pub fn center(&self) -> Pos2 {
        self.min.lerp(self.max, 0.5)
    }
    pub fn left(&self) -> f32 {
        self.min.x
    }
    pub fn right(&self) -> f32 {
        self.max.x
    }
    pub fn top(&self) -> f32 {
        self.min.y
    }
    pub fn bottom(&self) -> f32 {
        self.max.y
    }
    pub fn left_top(&self) -> Pos2 {
        self.min
    }
    pub fn right_top(&self) -> Pos2 {
        pos2(self.max.x, self.min.y)
    }
    pub fn left_bottom(&self) -> Pos2 {
        pos2(self.min.x, self.max.y)
    }
    pub fn right_bottom(&self) -> Pos2 {
        self.max
    }
    pub fn contains(&self, p: Pos2) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }
    pub fn intersects(&self, o: Rect) -> bool {
        self.min.x <= o.max.x && o.min.x <= self.max.x && self.min.y <= o.max.y && o.min.y <= self.max.y
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        Rect { min: self.min.max(o.min), max: self.max.min(o.max) }
    }
    pub fn union(&self, o: Rect) -> Rect {
        Rect { min: self.min.min(o.min), max: self.max.max(o.max) }
    }
    pub fn expand(&self, by: f32) -> Rect {
        Rect { min: self.min - Vec2::splat(by), max: self.max + Vec2::splat(by) }
    }
    pub fn shrink(&self, by: f32) -> Rect {
        self.expand(-by)
    }
    pub fn translate(&self, d: Vec2) -> Rect {
        Rect { min: self.min + d, max: self.max + d }
    }
    pub fn contains_rect(&self, o: Rect) -> bool {
        self.contains(o.min) && self.contains(o.max)
    }
    /// The part of a line that is in it.
    pub fn part_of(&self, [a, b]: [Pos2; 2]) -> Option<[Pos2; 2]> {
        let d = b - a;
        let (mut from, mut to) = (0.0f32, 1.0f32);
        for (at, way, least, most) in [(a.x, d.x, self.min.x, self.max.x), (a.y, d.y, self.min.y, self.max.y)] {
            if way == 0.0 {
                if at < least || at > most {
                    return None;
                }
            } else {
                let (one, other) = ((least - at) / way, (most - at) / way);
                (from, to) = (from.max(one.min(other)), to.min(one.max(other)));
            }
        }
        (from <= to).then(|| [a + d * from, a + d * to])
    }
    pub fn is_finite(&self) -> bool {
        [self.min.x, self.min.y, self.max.x, self.max.y].iter().all(|v| v.is_finite())
    }
    pub fn is_positive(&self) -> bool {
        self.width() > 0.0 && self.height() > 0.0
    }
}

/// Red, green, blue and how solid it is (not multiplied into the others).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color32([u8; 4]);
impl Color32 {
    pub const TRANSPARENT: Color32 = Color32([0, 0, 0, 0]);
    pub const BLACK: Color32 = Color32::from_rgb(0, 0, 0);
    pub const WHITE: Color32 = Color32::from_rgb(255, 255, 255);
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Color32 {
        Color32([r, g, b, 255])
    }
    pub const fn from_rgba_unmultiplied(r: u8, g: u8, b: u8, a: u8) -> Color32 {
        Color32([r, g, b, a])
    }
    pub const fn from_gray(v: u8) -> Color32 {
        Color32::from_rgb(v, v, v)
    }
    pub const fn from_black_alpha(a: u8) -> Color32 {
        Color32([0, 0, 0, a])
    }
    pub const fn from_white_alpha(a: u8) -> Color32 {
        Color32([255, 255, 255, a])
    }
    pub const fn r(&self) -> u8 {
        self.0[0]
    }
    pub const fn g(&self) -> u8 {
        self.0[1]
    }
    pub const fn b(&self) -> u8 {
        self.0[2]
    }
    pub const fn a(&self) -> u8 {
        self.0[3]
    }
    pub const fn to_srgba_unmultiplied(&self) -> [u8; 4] {
        self.0
    }
    /// As much see-through as `k` says (1 leaves it alone).
    pub fn gamma_multiply(self, k: f32) -> Color32 {
        let [r, g, b, a] = self.0;
        Color32([r, g, b, (a as f32 * k).round().clamp(0.0, 255.0) as u8])
    }
    pub fn lerp_to_gamma(&self, o: Color32, t: f32) -> Color32 {
        Color32(std::array::from_fn(|i| (self.0[i] as f32 + (o.0[i] as f32 - self.0[i] as f32) * t).round() as u8))
    }
    /// Part of the way to another colour, both see-through or not: what lies under them goes the same way.
    pub fn towards(self, o: Color32, t: f32) -> Color32 {
        let (here, there) = (self.a() as f32 * (1.0 - t), o.a() as f32 * t);
        let all = here + there;
        let [r, g, b, _] = self.lerp_to_gamma(o, if all > 0.0 { there / all } else { t }).0;
        Color32([r, g, b, all.round() as u8])
    }
    /// What is seen where this lies on a solid colour.
    pub fn on(self, under: Color32) -> Color32 {
        let [r, g, b, a] = self.0;
        under.lerp_to_gamma(Color32::from_rgb(r, g, b), a as f32 / 255.0)
    }
}
impl From<Color32> for gpui::Hsla {
    fn from(c: Color32) -> gpui::Hsla {
        gpui::rgba(u32::from_be_bytes(c.0)).into()
    }
}
impl From<Color32> for gpui::Background {
    fn from(c: Color32) -> gpui::Background {
        gpui::Hsla::from(c).into()
    }
}
impl From<Color32> for gpui::Fill {
    fn from(c: Color32) -> gpui::Fill {
        gpui::Hsla::from(c).into()
    }
}

/// "#RRGGBB", or "#RRGGBBAA" when it's see-through.
pub fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// Turn a vector by `a` radians (clockwise on screen, where y grows downwards).
pub fn rot(v: Vec2, a: f32) -> Vec2 {
    let (s, c) = a.sin_cos();
    vec2(v.x * c - v.y * s, v.x * s + v.y * c)
}

pub fn rotate_about(p: Pos2, c: Pos2, a: f32) -> Pos2 {
    c + rot(p - c, a)
}
