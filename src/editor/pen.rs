//! A line drawn by hand, with straight parts.

use crate::icons::geo::*;

/// So far (screen points) the pointer can slip after Shift was let go, and the line still ends straight.
const SLIP: f32 = 6.0;

/// The pointer's way so far, in picture pixels.
pub struct Hand {
    parts: Vec<Part>,
    /// Where the pointer was when a straight part was over.
    let_go: Option<Pos2>,
}

enum Part {
    /// As the hand went.
    Free(Vec<Pos2>),
    Straight(Pos2, Pos2),
}

impl Part {
    fn end(&self) -> Pos2 {
        match self {
            Part::Free(points) => points[points.len() - 1],
            Part::Straight(_, end) => *end,
        }
    }
}

impl Hand {
    pub fn new(at: Pos2) -> Hand {
        Hand { parts: vec![Part::Free(vec![at])], let_go: None }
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
            Some(Part::Free(points)) => points.push(to),
            _ => self.parts.push(Part::Free(vec![end, to])),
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
                Part::Free(points) => way.extend_from_slice(points),
                Part::Straight(from, to) => way.extend([*from, *to]),
            }
        }
        way
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Straight parts are exact, and the rest goes on from their end.
    #[test]
    fn a_straight_part_stays_straight() {
        let mut hand = Hand::new(pos2(0.0, 0.0));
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
