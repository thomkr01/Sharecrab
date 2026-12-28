//! A recording's clock: picture and sound read the same one, and it stands still while the
//! recording is paused, so both stay in step and the pause isn't in the file. The time the PC sleeps
//! is left out too: hours of silence and of one still picture otherwise, made at once when it wakes.

use crate::locks::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Nobody asked for the time for so long: the PC slept. (The sound asks 100 times a second, and the
/// recording bar's timer 5 times.)
pub const SLEPT: Duration = Duration::from_secs(5);

/// Keeps a loop at its frame rate; when it falls far behind (or was paused) it starts over from
/// now instead of catching up in a rush.
pub struct Pace {
    frame: Duration,
    next: Instant,
}

impl Pace {
    pub fn new(frame: Duration) -> Pace {
        Pace { frame, next: Instant::now() }
    }

    pub fn wait(&mut self) {
        let now = Instant::now();
        if self.next > now {
            std::thread::sleep(self.next - now);
        } else if now - self.next > self.frame * 2 {
            self.next = now;
        }
        self.next += self.frame;
    }
}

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
    /// All finished pauses, and the PC's sleep.
    away: Duration,
    /// When it was last asked for the time, or went on after a pause.
    asked: Option<Instant>,
    /// The recording is over: it stands still for good.
    ended: bool,
}

impl At {
    fn elapsed(&mut self, now: Instant) -> Duration {
        let Some(start) = self.start else { return Duration::ZERO };
        if self.since.is_none() {
            let quiet = self.asked.replace(now).map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
            if quiet > SLEPT {
                self.away += quiet;
            }
        }
        self.since.unwrap_or(now).saturating_duration_since(start).saturating_sub(self.away)
    }

    fn stand_still(&mut self) {
        // (A sleep just before is left out here, as nobody asks during one.)
        let now = Instant::now();
        self.elapsed(now);
        self.since.get_or_insert(now);
    }
}

impl RecClock {
    /// Start counting (only the first call does). A pause from before now counts from now.
    pub fn begin(&self) {
        let Ok(mut a) = self.at.lock() else { return };
        if a.start.is_none() {
            let now = Instant::now();
            *a = At { start: Some(now), since: a.since.map(|_| now), asked: Some(now), ..At::default() };
        }
    }

    /// Recorded time so far, pauses and the PC's sleep left out.
    pub fn elapsed(&self) -> Duration {
        let Ok(mut a) = self.at.lock() else { return Duration::ZERO };
        a.elapsed(Instant::now())
    }

    /// As after a sleep of the PC.
    #[cfg(test)]
    pub fn sleep(&self, time: Duration) {
        let mut a = self.at.lock().unwrap();
        let before = |t: Option<Instant>| t.map(|t| t - time);
        (a.start, a.asked) = (before(a.start), before(a.asked));
    }

    /// The same in the video's units (100 ns).
    pub fn ticks(&self) -> i64 {
        (self.elapsed().as_nanos() / 100) as i64
    }

    /// The picture from `since` (-1: there is none) stands so long that it has to go out again: in an MP4 one lasts
    /// 13 hours at most.
    pub fn stands_long(&self, since: i64) -> bool {
        since >= 0 && self.ticks() - since >= 3600 * 10_000_000
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// The recording's end, as `ticks`: its pictures and its sound both end here, however long the rest takes.
    pub fn end(&self) -> i64 {
        if let Ok(mut a) = self.at.lock() {
            a.stand_still();
            a.ended = true;
        }
        self.ticks()
    }

    pub fn ended(&self) -> bool {
        self.at.lock().is_ok_and(|a| a.ended)
    }

    /// Pause or go on.
    pub fn set_paused(&self, on: bool) {
        let Ok(mut a) = self.at.lock() else { return };
        match (on, a.since) {
            (true, None) => a.stand_still(),
            (false, Some(t)) if !a.ended => {
                a.away += t.elapsed();
                a.since = None;
                a.asked = Some(Instant::now());
            }
            _ => {}
        }
        self.paused.store(on, Ordering::SeqCst);
    }
}

/// A recording goes on until it's stopped. One that is stopped at once still gets its first picture, if
/// that comes within a second.
pub fn goes_on(stop: &AtomicBool, taken: bool, begun: Instant) -> bool {
    !stop.load(Ordering::SeqCst) || (!taken && begun.elapsed() < Duration::from_secs(1))
}

/// A pause holds the pictures back, also once the recording is stopped: what's on the screen then was not to
/// be recorded. Only one that's stopped at once still takes its first picture.
pub fn held(clock: &RecClock, stop: &AtomicBool, taken: bool) -> bool {
    clock.paused() && (taken || !stop.load(Ordering::SeqCst))
}

/// However still the screen is, a fresh picture at least this often (in case a change wasn't
/// reported, for example video drawn straight by the graphics card).
pub const REFRESH_AT_LEAST: Duration = Duration::from_millis(500);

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
    fn sleep_is_left_out() {
        let second = Duration::from_secs(1);
        let start = Instant::now();
        let mut a = At { start: Some(start), asked: Some(start), ..Default::default() };
        for n in 1..=4 {
            assert_eq!(a.elapsed(start + 4 * n * second), 4 * n * second, "being busy for a moment isn't sleep");
        }
        // Eight hours, then it goes on where it was.
        let woke = start + 16 * second + 8 * 3600 * second;
        assert_eq!(a.elapsed(woke), 16 * second);
        assert_eq!(a.elapsed(woke + second), 17 * second);
        // A pause is as long as it is: the clock stands still, and nothing is taken off twice.
        a.since = Some(woke + second);
        assert_eq!(a.elapsed(woke + 60 * second), 17 * second);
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

    #[test]
    fn a_pause_does_not_hide_that_a_picture_stands_long() {
        const HOUR: i64 = 3600 * 10_000_000;
        let c = RecClock::default();
        c.begin();
        assert!(!c.stands_long(-1), "there is none yet");
        let long_ago = Instant::now().checked_sub(Duration::from_secs(3601));
        *c.at.lock().unwrap() = At { start: long_ago, asked: Some(Instant::now()), ..Default::default() };
        assert!(c.stands_long(0));
        c.set_paused(true);
        c.set_paused(false);
        assert!(c.stands_long(0), "also after a pause");
        assert!(!c.stands_long(c.ticks() - HOUR / 2));
    }
}
