//! A line drawn by hand. The pointer goes over whole pixels and a hand shakes: the line keeps where it goes and
//! loses the steps. It begins and ends where the pointer did.

use super::shapes::between;
use crate::icons::geo::*;

/// How far apart its points are, and how far around each the shaking is taken out (screen points).
const APART: f32 = 1.5;
const SOFT: f32 = 4.5;

/// So far (screen points) the pointer can slip after Shift was let go, and the line still ends straight.
const SLIP: f32 = 6.0;

/// The pointer's way so far, in picture pixels.
pub struct Hand {
    parts: Vec<Part>,
    /// Where the pointer was when a straight part was over.
    let_go: Option<Pos2>,
}

enum Part {
    /// As the hand went. A screen point was this many pixels then.
    Free(f32, Vec<Pos2>),
    Straight(Pos2, Pos2),
}

impl Part {
    fn end(&self) -> Pos2 {
        match self {
            Part::Free(_, points) => points[points.len() - 1],
            Part::Straight(_, end) => *end,
        }
    }
}

impl Hand {
    pub fn new(at: Pos2, point: f32) -> Hand {
        Hand { parts: vec![Part::Free(point, vec![at])], let_go: None }
    }

    fn end(&self) -> Pos2 {
        self.parts[self.parts.len() - 1].end()
    }

    /// The pointer went on. `point`: the pixels of a screen point.
    pub fn go(&mut self, to: Pos2, point: f32) {
        let end = self.end();
        // (The pointer is beside a straight part, as that goes its own way.)
        let slips = matches!(self.parts.last(), Some(Part::Straight(..))) && self.let_go.get_or_insert(to).distance(to) <= SLIP * point;
        if slips || end.distance(to) <= point {
            return;
        }
        self.let_go = None;
        match self.parts.last_mut() {
            Some(Part::Free(p, points)) if *p == point => points.push(to),
            _ => self.parts.push(Part::Free(point, vec![end, to])),
        }
    }

    /// It goes straight from where that began, to what `to` makes of that place.
    pub fn straight(&mut self, to: impl FnOnce(Pos2) -> Pos2) {
        let goes_on = self.let_go.take().is_none();
        match self.parts.last_mut() {
            Some(Part::Straight(from, end)) if goes_on => *end = to(*from),
            _ => {
                let from = self.end();
                self.parts.push(Part::Straight(from, to(from)));
            }
        }
    }

    /// The line.
    pub fn way(&self) -> Vec<Pos2> {
        let mut way: Vec<Pos2> = Vec::new();
        for part in &self.parts {
            // (Each part begins where the last one ended.)
            way.pop();
            match part {
                Part::Free(point, points) => way.extend(calm(points, *point)),
                Part::Straight(from, to) => way.extend([*from, *to]),
            }
        }
        way
    }
}

fn calm(points: &[Pos2], point: f32) -> Vec<Pos2> {
    if points.len() < 3 {
        return points.to_vec();
    }
    // Evenly spaced, on a curve through where the pointer was seen: a fast hand is seen only here and there.
    let mut way = vec![points[0]];
    for n in 0..points.len() - 1 {
        let steps = (points[n].distance(points[n + 1]) / (APART * point)).ceil().max(1.0) as usize;
        way.extend_from_slice(&between(points, n, steps)[1..]);
    }
    let way: Vec<Vec2> = way.into_iter().map(Pos2::to_vec2).collect();
    // The mean alone would make every bend tighter. What it took away is averaged too and put back:
    // bends stay, and what goes up and down from one point to the next is still gone.
    let soft = mean(&way);
    let taken: Vec<Vec2> = way.iter().zip(&soft).map(|(a, b)| *a - *b).collect();
    soft.iter().zip(mean(&taken)).map(|(a, b)| (*a + b).to_pos2()).collect()
}

/// Each with those around it, the near ones the most. Beyond an end the line is thought on, turned about that
/// end: so the end stays where it is, and what is near it is as calm as the rest.
fn mean(way: &[Vec2]) -> Vec<Vec2> {
    const FAR: usize = (3.0 * SOFT / APART) as usize;
    let weigh: [f32; FAR + 1] = std::array::from_fn(|k| (-0.5 * (k as f32 * APART / SOFT).powi(2)).exp());
    let last = way.len() - 1;
    let before = |i: usize, k: usize| if k <= i { way[i - k] } else { way[0] * 2.0 - way[k - i] };
    let after = |i: usize, k: usize| if i + k <= last { way[i + k] } else { way[last] * 2.0 - way[2 * last - i - k] };
    (0..=last)
        .map(|i| {
            let (mut sum, mut all) = (way[i], 1.0);
            for k in 1..=FAR.min(last) {
                sum += (before(i, k) + after(i, k)) * weigh[k];
                all += 2.0 * weigh[k];
            }
            sum / all
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far the line is from a way that the hand meant, at most.
    fn off(way: &[Pos2], meant: impl Fn(Pos2) -> f32) -> f32 {
        way.iter().map(|p| meant(*p).abs()).fold(0.0, f32::max)
    }

    fn drawn(points: impl IntoIterator<Item = Pos2>) -> Vec<Pos2> {
        let mut points = points.into_iter();
        let mut hand = Hand::new(points.next().unwrap(), 1.0);
        points.for_each(|p| hand.go(p, 1.0));
        hand.way()
    }

    /// How much it turns from one part to the next, all together.
    fn turns(way: &[Pos2]) -> f32 {
        way.windows(3).map(|w| super::super::norm_angle((w[2] - w[1]).angle() - (w[1] - w[0]).angle()).abs()).sum()
    }

    /// The pointer goes over whole pixels: a slanted line is a stair. Drawn, it's almost straight.
    #[test]
    fn a_slanted_line_has_no_stairs() {
        let stairs = || (0..400).map(|x| pos2(x as f32, (x as f32 * 0.23).round()));
        let way = drawn(stairs());
        let raw: Vec<Pos2> = stairs().collect();
        assert!(turns(&way) < turns(&raw) * 0.1, "{} of {}", turns(&way), turns(&raw));
        assert!(off(&way, |p| p.y - p.x * 0.23) < 0.6);
        assert!(way[0] == raw[0] && way[way.len() - 1].distance(raw[399]) <= 1.0);
    }

    /// Letters are small: their bends stay as large as the hand made them, and a corner stays a corner.
    #[test]
    fn bends_and_corners_stay() {
        for r in [7.0f32, 12.0, 60.0] {
            let circle = (0..=(r * 6.0) as usize).map(|i| pos2(100.0, 100.0) + Vec2::angled(i as f32 / r) * r);
            let way = drawn(circle.map(|p| p.round()));
            assert!(off(&way, |p| p.distance(pos2(100.0, 100.0)) - r) < 0.9, "{r}: {}", off(&way, |p| p.distance(pos2(100.0, 100.0)) - r));
        }
        let corner = (0..=80).map(|i| if i < 40 { pos2(i as f32 * 2.0, 0.0) } else { pos2(80.0, (i - 40) as f32 * 2.0) });
        let way = drawn(corner);
        assert!(way.iter().any(|p| p.distance(pos2(80.0, 0.0)) < 2.0));
    }

    /// A fast hand is seen only here and there: a curve goes through those places, not straight pieces.
    #[test]
    fn a_fast_bend_is_round() {
        let far = (0..=12).map(|i| pos2(300.0, 300.0) + Vec2::angled(i as f32 / 2.0) * 100.0);
        let way = drawn(far);
        assert!(off(&way, |p| p.distance(pos2(300.0, 300.0)) - 100.0) < 1.5);
        let sharpest = way.windows(3).map(|w| super::super::norm_angle((w[2] - w[1]).angle() - (w[1] - w[0]).angle()).abs()).fold(0.0, f32::max);
        assert!(sharpest < 0.05, "{sharpest}");
    }

    /// Straight parts are exact, and the rest goes on from their end.
    #[test]
    fn a_straight_part_stays_straight() {
        let mut hand = Hand::new(pos2(0.0, 0.0), 1.0);
        (1..30).for_each(|x| hand.go(pos2(x as f32 * 2.0, (x % 2) as f32), 1.0));
        let from = hand.end();
        for x in [80.0, 200.0, 160.0] {
            hand.straight(|p| pos2(x, p.y));
        }
        hand.go(pos2(160.0, 8.0), 1.0);
        hand.go(pos2(160.0, 40.0), 1.0);
        hand.go(pos2(160.0, 80.0), 1.0);
        let way = hand.way();
        let at = way.iter().position(|p| *p == from).unwrap();
        assert_eq!(way[at + 1], pos2(160.0, from.y));
        assert!(way[at + 1..].iter().all(|p| p.x == 160.0) && way[way.len() - 1] == pos2(160.0, 80.0));
    }
}
