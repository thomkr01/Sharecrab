//! Waits a moment for a picture that is late. A film is looked at once for each picture of the video. While
//! the screen moves, one that comes a few milliseconds after that look would wait for the next one, and be
//! covered by the picture after it.

use std::time::{Duration, Instant};

/// So long at most, and never more than half the time from one picture to the next.
const MOST: Duration = Duration::from_millis(8);
/// How often it is looked meanwhile.
const AGAIN: Duration = Duration::from_millis(1);
/// The screen moves while its pictures come this soon after each other.
const MOVES: Duration = Duration::from_millis(100);

pub struct Late {
    most: Duration,
    /// When the last two pictures came.
    came: [Option<Instant>; 2],
}

impl Late {
    pub fn new(fps: u32) -> Late {
        Late { most: MOST.min(Duration::from_secs(1) / fps.max(1) / 2), came: [None; 2] }
    }

    /// Looks if there is a new picture, and again for a moment if one is about to come.
    pub fn look<E>(&mut self, mut look: impl FnMut() -> Result<Option<Instant>, E>) -> Result<Option<Instant>, E> {
        let mut new = look()?;
        let from = Instant::now();
        if new.is_none() && self.moves(from) {
            while new.is_none() && from.elapsed() < self.most {
                std::thread::sleep(AGAIN.min(self.most.saturating_sub(from.elapsed())));
                new = look()?;
            }
        }
        if new.is_some() {
            self.came = [self.came[1], Some(Instant::now())];
        }
        Ok(new)
    }

    /// Two pictures came just now. (After a single one, such as a cursor that blinks, nothing is waited for.)
    fn moves(&self, now: Instant) -> bool {
        matches!(self.came, [Some(first), Some(last)] if last.duration_since(first) <= MOVES && now.duration_since(last) <= MOVES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_only_while_the_screen_moves() {
        let begin = Instant::now();
        // The last two pictures and the look, in milliseconds.
        let moves = |first, last, now| {
            let [first, last, now] = [first, last, now].map(|ms| begin + Duration::from_millis(ms));
            Late { came: [Some(first), Some(last)], ..Late::new(60) }.moves(now)
        };
        assert!(moves(0, 16, 33) && moves(0, 100, 200), "it moves");
        assert!(!moves(0, 500, 516), "two changes a second");
        assert!(!moves(0, 16, 117), "it moved before");
    }

    #[test]
    fn it_looks_once_after_a_single_change() {
        let mut late = Late::new(60);
        let mut looks = 0;
        for new in [None, Some(Instant::now()), None, None] {
            late.look(|| {
                looks += 1;
                Ok::<_, ()>(new)
            })
            .unwrap();
        }
        assert_eq!(looks, 4);
    }

    #[test]
    fn a_late_picture_is_taken() {
        // (A busy computer may sleep longer.)
        let mut late = Late { most: Duration::from_secs(9), ..Late::new(30) };
        let now = Some(Instant::now());
        for _ in 0..2 {
            late.look(|| Ok::<_, ()>(now)).unwrap();
        }
        let mut comes = [None, None, now].into_iter();
        assert_eq!(late.look(|| Ok::<_, ()>(comes.next().unwrap())), Ok(now));
        assert_eq!(late.look(|| Err("gone")), Err("gone"));
    }

    #[test]
    fn it_never_waits_longer_than_half_a_picture() {
        assert_eq!([1, 30, 60, 120].map(|fps| Late::new(fps).most.as_micros()), [8000, 8000, 8000, 4166]);
    }
}
