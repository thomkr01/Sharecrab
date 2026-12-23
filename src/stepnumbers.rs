//! The numbers of numbered steps. "Restart at 1" begins another series.

/// The series that new steps belong to, and the next number in it.
#[derive(Clone, Copy)]
pub struct Numbering {
    pub series: u32,
    pub next: u32,
}

impl Numbering {
    pub fn new() -> Self {
        Self { series: 0, next: 1 }
    }

    pub fn restart(&mut self) {
        *self = Self { series: self.series + 1, next: 1 };
    }

    /// Steps were removed: those after them in their series move down, so there's no gap. A number
    /// that another step still has leaves none. `removed` and `kept` are (series, number).
    pub fn close_gaps<'a>(&mut self, removed: &[(u32, u32)], kept: impl Iterator<Item = (u32, &'a mut u32)>) {
        let kept: Vec<_> = kept.collect();
        let mut gone = removed.to_vec();
        gone.retain(|&(series, n)| !kept.iter().any(|k| (k.0, *k.1) == (series, n)));
        gone.sort_unstable();
        gone.dedup();
        let below = |series: u32, n: u32| gone.iter().filter(|g| g.0 == series && g.1 < n).count() as u32;
        for (series, n) in kept {
            *n -= below(series, *n);
        }
        self.next -= below(self.series, self.next);
    }

    /// Copies of steps are put in: each takes the next number of its series, in the order they had.
    /// One whose series has no step here joins the current one. `here` and `copies` are
    /// (series, number).
    pub fn number_copies<'a>(&mut self, here: &[(u32, u32)], copies: impl Iterator<Item = (&'a mut u32, &'a mut u32)>) {
        let mut copies: Vec<_> = copies.collect();
        copies.sort_by_key(|(series, n)| (**series, **n));
        let mut last = std::collections::HashMap::new();
        for (series, n) in copies {
            match here.iter().filter(|h| h.0 == *series).map(|h| h.1).max() {
                Some(max) if *series != self.series => {
                    let last = last.entry(*series).or_insert(max);
                    *last += 1;
                    *n = *last;
                }
                _ => {
                    (*series, *n) = (self.series, self.next);
                    self.next += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Delete the steps at `at`, and give the numbers left and the next one.
    fn delete(steps: &[(u32, u32)], next: Numbering, at: &[usize]) -> (Vec<u32>, u32) {
        let removed: Vec<_> = at.iter().map(|&i| steps[i]).collect();
        let mut kept: Vec<_> = steps.iter().enumerate().filter(|(i, _)| !at.contains(i)).map(|(_, s)| *s).collect();
        let mut next = next;
        next.close_gaps(&removed, kept.iter_mut().map(|(series, n)| (*series, n)));
        (kept.iter().map(|k| k.1).collect(), next.next)
    }

    #[test]
    fn later_steps_move_down() {
        let steps: Vec<_> = (1..=7).map(|n| (0, n)).collect();
        let next = Numbering { series: 0, next: 8 };
        assert_eq!(delete(&steps, next, &[1]), (vec![1, 2, 3, 4, 5, 6], 7));
        assert_eq!(delete(&steps, next, &[0, 3, 4]), (vec![1, 2, 3, 4], 5));
        assert_eq!(delete(&steps, next, &[6]), (vec![1, 2, 3, 4, 5, 6], 7));
        // In drawing order, not in that of the numbers.
        assert_eq!(delete(&[(0, 3), (0, 1), (0, 2)], Numbering { series: 0, next: 4 }, &[1]), (vec![2, 1], 3));
    }

    #[test]
    fn only_the_same_series_moves() {
        let mut next = Numbering { series: 0, next: 4 };
        next.restart();
        next.next = 4;
        let steps = [(0, 1), (0, 2), (0, 3), (1, 1), (1, 2), (1, 3)];
        assert_eq!(delete(&steps, next, &[1]), (vec![1, 2, 1, 2, 3], 4));
        assert_eq!(delete(&steps, next, &[3]), (vec![1, 2, 3, 1, 2], 3));
    }

    #[test]
    fn copies_take_the_next_numbers() {
        let mut numbering = Numbering { series: 1, next: 3 };
        let here = [(0, 1), (0, 2), (1, 1), (1, 2)];
        // Two of the current series, one of the first, one from another picture.
        let mut copies = [(1, 2), (1, 1), (0, 1), (7, 5)];
        numbering.number_copies(&here, copies.iter_mut().map(|(series, n)| (series, n)));
        assert_eq!(copies, [(1, 4), (1, 3), (0, 3), (1, 5)]);
        assert_eq!(numbering.next, 6);
    }

    #[test]
    fn a_number_still_there_leaves_no_gap() {
        assert_eq!(delete(&[(0, 1), (0, 2), (0, 2), (0, 3)], Numbering { series: 0, next: 4 }, &[1]), (vec![1, 2, 3], 4));
    }
}
