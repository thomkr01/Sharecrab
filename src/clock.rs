//! A recording's clock: picture and sound read the same one, and it stands still while the
//! recording is paused, so both stay in step and the pause isn't in the file.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct RecClock {
    paused: AtomicBool,
    at: Mutex<At>,
}

#[derive(Default)]
struct At {
    start: Option<Instant>,
    /// When the current pause began.
    since: Option<Instant>,
    /// All finished pauses.
    away: Duration,
}

impl RecClock {
    /// Start counting (only the first call does). A pause from before now counts from now.
    pub fn begin(&self) {
        let Ok(mut a) = self.at.lock() else { return };
        if a.start.is_none() {
            let now = Instant::now();
            *a = At { start: Some(now), since: a.since.map(|_| now), away: Duration::ZERO };
        }
    }

    /// Recorded time so far, pauses left out.
    pub fn elapsed(&self) -> Duration {
        let Ok(a) = self.at.lock() else { return Duration::ZERO };
        let Some(start) = a.start else { return Duration::ZERO };
        a.since.unwrap_or_else(Instant::now).saturating_duration_since(start).saturating_sub(a.away)
    }

    /// The same in the video's units (100 ns).
    pub fn ticks(&self) -> i64 {
        (self.elapsed().as_nanos() / 100) as i64
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Pause or go on.
    pub fn set_paused(&self, on: bool) {
        let Ok(mut a) = self.at.lock() else { return };
        match (on, a.since) {
            (true, None) => a.since = Some(Instant::now()),
            (false, Some(t)) => {
                a.away += t.elapsed();
                a.since = None;
            }
            _ => {}
        }
        self.paused.store(on, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paused before the first picture: what passed before the start isn't taken off afterwards.
    #[test]
    fn a_pause_before_the_start_costs_nothing() {
        let c = RecClock::default();
        c.set_paused(true);
        std::thread::sleep(Duration::from_millis(150));
        c.begin();
        assert_eq!(c.elapsed(), Duration::ZERO);
        c.set_paused(false);
        std::thread::sleep(Duration::from_millis(60));
        assert!(c.elapsed() >= Duration::from_millis(55), "{:?}", c.elapsed());
    }

    #[test]
    fn pauses_are_left_out() {
        let c = RecClock::default();
        assert_eq!(c.elapsed(), Duration::ZERO);
        c.begin();
        std::thread::sleep(Duration::from_millis(60));
        c.set_paused(true);
        let at = c.elapsed();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(c.elapsed(), at, "the clock stands still while paused");
        c.set_paused(true); // twice changes nothing
        c.set_paused(false);
        let resumed = std::time::Instant::now();
        std::thread::sleep(Duration::from_millis(60));
        let e = c.elapsed();
        let since = resumed.elapsed();
        // What ran is counted, the pause isn't: compared with the time that really passed (a busy
        // computer oversleeps, so fixed numbers don't hold).
        let counted = e - at;
        let off = if counted > since { counted - since } else { since - counted };
        assert!(off < Duration::from_millis(20), "counted {counted:?} after the pause, {since:?} passed");
        assert!(at >= Duration::from_millis(55), "before the pause: {at:?}");
    }
}
