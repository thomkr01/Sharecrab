//! When a recording gets a key picture beside the encoder's own. The encoder sets one after so many pictures, and
//! a still screen gives only two a second: then they would be half a minute apart, and a trim without loss, which
//! starts at one, could start that much too early.

/// Pictures from one of the encoder's own to the next.
const OWN: u32 = 60;
/// The longest time without one (100 ns). Often enough for a trim, and rare enough that a still scene stays small.
const LONGEST: i64 = 10 * 10_000_000;

#[derive(Clone, Copy, Default)]
pub struct KeyPictures {
    /// Pictures since the last one, and when that was.
    since: u32,
    at: i64,
}

impl KeyPictures {
    /// Whether the picture of `time` has to be made one.
    pub fn wants(&mut self, time: i64) -> bool {
        let own = self.since % OWN == 0;
        let late = !own && time - self.at >= LONGEST;
        if own || late {
            (self.since, self.at) = (0, time);
        }
        self.since += 1;
        late
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The times (in seconds) of the asked ones, for this many pictures a second.
    fn asked(rate: f64, secs: f64) -> Vec<f64> {
        let mut keys = KeyPictures::default();
        (0..(rate * secs) as i64).map(|n| n as f64 / rate).filter(|t| keys.wants((t * 1e7) as i64)).collect()
    }

    #[test]
    fn a_still_scene_gets_more_and_a_moving_one_none() {
        assert_eq!(asked(2., 35.), [10., 20., 30.]);
        assert!(asked(30., 60.).is_empty() && asked(60., 60.).is_empty());
        // Something moves, then nothing does: the time counts from the encoder's last one.
        let mut keys = KeyPictures::default();
        assert!((0..70).all(|n| !keys.wants(n * 333_333)));
        let still: Vec<i64> = (0..40).map(|n| 23_333_310 + n * 5_000_000).filter(|t| keys.wants(*t)).collect();
        assert!(still.len() == 1 && (0..=5_000_000).contains(&(still[0] - 60 * 333_333 - LONGEST)), "{still:?}");
    }
}
