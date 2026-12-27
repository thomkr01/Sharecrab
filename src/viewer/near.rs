//! Pictures of a video that stands still, kept around the one that is shown: a step to one of them needs no
//! decoding. Those before it are decoded some at a time, from the last key picture on, while the key is held.

use super::video::SAME;
use std::collections::VecDeque;

/// The most bytes that they take together.
const MOST: u64 = 128 << 20;
/// More aren't needed, however small they are: a held key takes most of a second for them, and the next ones are
/// decoded by then.
const ENOUGH: u64 = 24;
/// So many of them are worth it: with fewer each step decodes for itself.
const FEWEST: u64 = 4;
/// While earlier ones come, so many after the shown one stay.
const PASSED: usize = 2;

/// One picture and its time. The next one's time is where it ends.
type Timed<P> = (f64, P);

/// What takes memory.
pub(super) trait Takes {
    fn bytes(&self) -> u64;
}

pub(super) struct Near<P> {
    /// Without a gap.
    all: VecDeque<Timed<P>>,
    /// Those that are being decoded, with where they begin and end. The end is the first of `all`.
    coming: Option<(f64, f64, VecDeque<Timed<P>>)>,
    /// Nothing comes before the first one.
    begins: bool,
}

impl<P> Default for Near<P> {
    fn default() -> Self {
        Near { all: VecDeque::new(), coming: None, begins: false }
    }
}

impl<P: Clone + Takes> Near<P> {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.coming.is_none()
    }

    /// Where the decoding of earlier ones began, while that goes on.
    pub fn fills(&self) -> Option<f64> {
        self.coming.as_ref().map(|c| c.0)
    }

    /// The picture that is on the screen at `time`, when it's here.
    pub fn at(&self, time: f64) -> Option<Timed<P>> {
        let lists = self.coming.iter().map(|c| &c.2).chain([&self.all]);
        let found = lists.filter_map(|list| {
            let next = list.partition_point(|(t, _)| *t <= time + SAME);
            let last = list.get(next.checked_sub(1)?)?;
            // (The last one can have ended before.)
            (next < list.len() || last.0 >= time - SAME).then(|| last.clone())
        });
        // (A video can begin with nothing.)
        found.last().or_else(|| self.all.front().filter(|_| self.begins && self.coming.is_none()).filter(|(t, _)| *t > time).cloned())
    }

    /// The last one here up to `time`: it's on the screen then, when the next one to come is later.
    pub fn last_at(&self, time: f64) -> Option<Timed<P>> {
        let lists = [Some(&self.all), self.coming.as_ref().map(|c| &c.2)];
        lists.into_iter().flatten().find_map(|list| list.iter().rev().find(|(t, _)| *t <= time + SAME)).cloned()
    }

    /// Where to decode from, for a step back to `time` or the ones after it, with the time between two
    /// pictures. None: there are enough, or they aren't worth it.
    pub fn before(&self, time: f64, each: f64) -> Option<f64> {
        let (first, one) = self.all.front().map(|(t, p)| (*t, p.bytes().max(1)))?;
        let room = (MOST / one).min(ENOUGH);
        if self.coming.is_some() || self.begins || room < FEWEST || each <= 0. {
            return None;
        }
        let left = self.all.partition_point(|(t, _)| *t < time - SAME) as u64;
        // (Early enough to be there in time. Those that were passed are let go of as these come.)
        let some = room * 3 / 4;
        let from = first - some as f64 * each;
        (left <= some && time > from).then_some(from.max(0.))
    }

    /// Those from `from` on up to the first one here come now.
    pub fn come(&mut self, from: f64) {
        self.coming = self.all.front().map(|(until, _)| (from, *until, VecDeque::new()));
    }

    /// The next one that was decoded, while the one at `shown` is on the screen, or `waits` to be.
    pub fn put(&mut self, time: f64, picture: P, shown: f64, waits: bool) {
        match &mut self.coming {
            Some((_, until, made)) if time < *until - SAME => {
                made.push_back((time, picture));
                return self.fit(shown, waits);
            }
            Some((from, until, made)) => {
                // (The first one after a jump has the time of the jump: it's the last one of these, too.)
                if time > *until + SAME && !made.is_empty() {
                    self.all.pop_front();
                }
                // (Or nothing was before.)
                self.begins = *from <= 0. || made.is_empty();
                made.append(&mut self.all);
                self.all = std::mem::take(made);
                self.coming = None;
            }
            None => {}
        }
        if self.all.back().is_none_or(|(last, _)| time > last + SAME) {
            // (Moved in above when it's one of them.)
            self.all.push_back((time, picture));
        }
        self.fit(shown, waits);
    }

    /// Nothing more comes: what was on its way is dropped, as something is missing after it.
    pub fn stop(&mut self) {
        self.coming = None;
    }

    /// Another one can come. (While there is none, the decoder waits: the next step makes some.)
    pub fn has_room(&mut self, shown: f64) -> bool {
        self.fit(shown, false);
        let (count, bytes) = self.takes();
        count < ENOUGH && bytes + bytes / count.max(1) <= MOST
    }

    /// How many there are, and their bytes.
    fn takes(&self) -> (u64, u64) {
        let all = self.all.iter().chain(self.coming.iter().flat_map(|c| &c.2));
        all.fold((0, 0), |(count, bytes), (_, p)| (count + 1, bytes + p.bytes()))
    }

    /// Let go of those far from the shown one, when they're too many. (A step that `waits` takes all that come up
    /// to its time: more can be there than were reckoned with.)
    fn fit(&mut self, shown: f64, waits: bool) {
        let (mut count, mut bytes) = self.takes();
        while count >= ENOUGH || bytes + bytes / count.max(1) > MOST {
            let (Some(first), Some(last)) = (self.all.front(), self.all.back()) else { return };
            let gone = if let Some((from, _, made)) = &mut self.coming {
                // (The key is held: it won't go forwards.)
                let passed = self.all.len() - self.all.partition_point(|(t, _)| *t <= shown + SAME);
                if passed > PASSED {
                    self.all.pop_back()
                } else if waits && made.len() > 1 {
                    let gone = made.pop_front();
                    *from = made.front().map_or(*from, |(t, _)| *t);
                    gone
                } else {
                    return;
                }
            } else if shown - first.0 > last.0 - shown {
                self.begins = false;
                self.all.pop_front()
            } else {
                self.all.pop_back()
            };
            count -= 1;
            bytes -= gone.map_or(0, |(_, p)| p.bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// There's room for ten of these.
    #[derive(Clone, Debug, PartialEq)]
    struct Tenth(i32);

    impl Takes for Tenth {
        fn bytes(&self) -> u64 {
            MOST / 10
        }
    }

    /// Pictures 0.1 s apart, each with its number.
    fn put(near: &mut Near<Tenth>, numbers: impl IntoIterator<Item = i32>, shown: i32) {
        numbers.into_iter().for_each(|n| near.put(f64::from(n) / 10., Tenth(n), f64::from(shown) / 10., false));
    }

    fn at(near: &Near<Tenth>, time: f64) -> Option<i32> {
        near.at(time).map(|p| p.1 .0)
    }

    #[test]
    fn a_time_gives_the_picture_on_the_screen_then() {
        let mut near = Near::default();
        put(&mut near, 5..8, 5);
        assert_eq!([0.5, 0.55, 0.5995, 0.7].map(|t| at(&near, t)), [Some(5), Some(5), Some(6), Some(7)]);
        // (How long the last one stays isn't known, nor what was before.)
        assert_eq!([0.45, 0.75].map(|t| at(&near, t)), [None, None]);
    }

    /// Those before are decoded in time, and what was passed goes.
    #[test]
    fn a_held_key_finds_all_of_them() {
        // How many pictures the decoder makes while one is shown.
        for quick in [2, 50] {
            let mut near = Near::default();
            put(&mut near, [100], 100);
            let (mut decodes, mut next) = (0, 0);
            for shown in (0..100).rev() {
                let time = f64::from(shown) / 10.;
                if let Some(from) = near.before(time, 0.1) {
                    assert!(near.fills().is_none());
                    near.come(from);
                    decodes += 1;
                    assert_eq!(near.before(time, 0.1), None, "one at a time");
                    next = (from * 10.).round() as i32;
                }
                let mut made = 0;
                // (A step that has to wait takes all that comes.)
                while near.fills().is_some() && (at(&near, time).is_none() || made < quick && near.has_room(time)) {
                    put(&mut near, [next], shown);
                    (next, made) = (next + 1, made + 1);
                }
                assert!(shown > 90 || made <= quick, "{shown} had to wait");
                assert_eq!(at(&near, time), Some(shown));
                assert!(near.takes().0 <= 10, "{:?} {:?}", near.all, near.coming);
                assert!(near.all.iter().zip(near.all.iter().skip(1)).all(|(a, b)| a.1 .0 + 1 == b.1 .0), "{:?}", near.all);
            }
            assert!(decodes <= 100 / 7 + 1, "{decodes}");
            assert!(near.begins && near.before(0., 0.1).is_none());
        }
    }

    /// Small ones are no more than are needed.
    #[test]
    fn small_ones_are_not_piled_up() {
        #[derive(Clone)]
        struct Small;
        impl Takes for Small {
            fn bytes(&self) -> u64 {
                1000
            }
        }
        let mut near = Near::default();
        (0..100).for_each(|n| near.put(f64::from(n), Small, f64::from(n), false));
        assert_eq!(near.takes().0, ENOUGH - 1);
        assert!(near.at(99.).is_some() && near.at(98.).is_some() && near.at(10.).is_none());
    }

    /// The first picture after a jump has the time of the jump. The real one takes its place.
    #[test]
    fn a_picture_with_the_time_of_a_jump_comes_once() {
        let mut near = Near::default();
        near.put(1.05, Tenth(10), 1.05, false);
        put(&mut near, 11..13, 11);
        near.come(0.7);
        put(&mut near, 7..12, 11);
        assert!(near.fills().is_none());
        assert_eq!(near.all.iter().map(|p| p.1 .0).collect::<Vec<_>>(), [7, 8, 9, 10, 11, 12]);
        assert_eq!(at(&near, 1.02), Some(10));
    }

    /// Between those that came and the old ones is a gap.
    #[test]
    fn what_is_missing_is_not_guessed() {
        let mut near = Near::default();
        put(&mut near, [9], 9);
        near.come(0.5);
        put(&mut near, 5..7, 9);
        assert_eq!([0.5, 0.6, 0.65, 0.7, 0.9].map(|t| at(&near, t)), [Some(5), Some(6), None, None, Some(9)]);
        near.stop();
        assert_eq!([0.5, 0.9].map(|t| at(&near, t)), [None, Some(9)]);
    }

    /// More pictures lie before the one that is waited for than was reckoned: the nearest ones stay.
    #[test]
    fn a_step_that_waits_takes_no_more_room() {
        let mut near = Near::default();
        put(&mut near, [90], 90);
        near.come(1.);
        for n in 10..70 {
            near.put(f64::from(n) / 10., Tenth(n), 8., true);
            assert!(near.takes().0 <= 10);
        }
        assert_eq!([6.8, 1.].map(|t| at(&near, t)), [Some(68), None]);
        assert_eq!(near.last_at(8.).map(|p| p.1 .0), Some(69));
        put(&mut near, [90], 80);
        assert!(!near.begins);
    }

    /// Nothing is before the first picture: that is known after one look.
    #[test]
    fn a_late_beginning_is_looked_for_once() {
        let mut near = Near::default();
        put(&mut near, [50], 50);
        let from = near.before(5., 0.1).unwrap();
        near.come(from);
        put(&mut near, [50], 50);
        assert_eq!((near.before(5., 0.1), at(&near, 4.9)), (None, Some(50)));
    }

    /// Before the first picture of a video that begins with nothing, that one is shown.
    #[test]
    fn a_late_first_picture_is_found() {
        let mut near = Near::default();
        put(&mut near, [5], 5);
        near.come(0.);
        put(&mut near, 2..6, 5);
        assert_eq!((at(&near, 0.), near.before(0., 0.1)), (Some(2), None));
        // (It's let go of when there's no room: then that isn't known any more.)
        put(&mut near, 6..15, 14);
        assert!(near.takes().0 <= 10);
        assert_eq!(at(&near, 0.), None);
    }

    /// Too large for a few of them to stay: each step decodes for itself.
    #[test]
    fn too_large_ones_are_not_decoded_ahead() {
        #[derive(Clone)]
        struct Half;
        impl Takes for Half {
            fn bytes(&self) -> u64 {
                MOST / 2
            }
        }
        let mut near = Near::default();
        near.put(1., Half, 1., false);
        assert_eq!(near.before(0.9, 0.1), None);
    }
}
