//! A video's sound on its way to the sound device, on a thread of its own: a device that sleeps takes a
//! second to wake, and whoever gives it sound waits for that. When the device is opened, kept awake and
//! closed is decided here; what each system has to do for it is `Output`.

use crate::audio::output::Device;
use crate::playback::Audio;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// A sound device, for 16-bit samples.
pub trait Output: Sized {
    /// For this rate and number of channels.
    fn open(format: (u32, u16)) -> Option<Self>;
    fn format(&self) -> (u32, u16);
    /// Play this after what it has already. False: the device is gone.
    fn write(&mut self, samples: Vec<i16>) -> bool;
    /// How long what it has takes to play. None: it can't tell.
    fn left(&self) -> Option<Duration>;
    fn pause(&self, paused: bool);
    /// Forget what it has, and be ready for more, also when it was paused.
    fn empty(&mut self);
}

/// How long the device is kept awake, and open, without anything to play.
const AWAKE: Duration = Duration::from_secs(30);
/// Sound this much behind its time had to wait for a device that woke.
const BEHIND: Duration = Duration::from_millis(150);
/// The least silence before the first sound: a device that starts asks for more than there is yet, which
/// would be heard as a hole.
const LEAD: Duration = Duration::from_millis(30);
/// What was paused this long ago isn't kept for when it goes on: the device would sleep by then.
const KEPT: Duration = Duration::from_secs(2);

const WAKES: u8 = 0;
const READY: u8 = 1;
const LOST: u8 = 2;

enum Do {
    /// Rate and channels of what comes.
    Wake((u32, u16)),
    /// With the time it's meant for.
    Play(Audio, Instant),
    Pause(bool),
    Empty,
}

pub struct Speaker {
    to: mpsc::Sender<Do>,
    state: Arc<AtomicU8>,
    made: Instant,
}

impl Speaker {
    pub fn new() -> Self {
        Self::on::<Device>()
    }
    fn on<D: Output>() -> Self {
        let (to, asked) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(WAKES));
        let says = state.clone();
        std::thread::spawn(move || run::<D>(&asked, &says));
        Self { to, state, made: Instant::now() }
    }
    /// Have the device ready for sound like this. True: it is, or it takes too long to wait for.
    pub fn wake(&self, rate: u32, channels: u16) -> bool {
        let _ = self.to.send(Do::Wake((rate, channels)));
        self.state.load(Ordering::Relaxed) != WAKES || self.made.elapsed() > Duration::from_secs(2)
    }
    /// Play this sound at `at`. False: there's no device.
    pub fn write(&self, audio: Audio, at: Instant) -> bool {
        let _ = self.to.send(Do::Play(audio, at));
        self.state.load(Ordering::Relaxed) != LOST
    }
    pub fn pause(&self, paused: bool) {
        let _ = self.to.send(Do::Pause(paused));
    }
    /// Forget what is still to be heard.
    pub fn empty(&self) {
        let _ = self.to.send(Do::Empty);
    }
}

/// Ends when its `Speaker` is dropped.
fn run<D: Output>(asked: &mpsc::Receiver<Do>, state: &AtomicU8) {
    let mut out: Option<D> = None;
    let mut failed: Option<Instant> = None;
    // Since when it only plays silence, to stay awake; and since when it's paused.
    let (mut silent, mut paused) = (None::<Instant>, None::<Instant>);
    // Sound whose time is over is left out, so the rest is in step with the picture.
    let mut late = false;
    // It has nothing to play yet.
    let mut fresh = true;
    // Whether sound may still be left out to catch up: once for each start. (A wireless device can
    // always be behind.)
    let mut catches_up = true;
    loop {
        let next = match &out {
            Some(_) => asked.recv_timeout(AWAKE),
            None => asked.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        let next = match next {
            Ok(next) => next,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                (out, silent, paused) = (None, None, None);
                continue;
            }
            Err(_) => return,
        };
        let format = match &next {
            Do::Wake(format) => Some(*format),
            Do::Play(audio, _) => Some((audio.rate, audio.channels)),
            _ => None,
        };
        if let Some(format) = format {
            if out.as_ref().is_none_or(|d| d.format() != format) {
                if failed.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                    continue;
                }
                // (The old one closes first.)
                drop(out.take());
                (out, silent, paused, late, fresh) = (D::open(format), None, None, true, true);
                catches_up = true;
                failed = out.is_none().then(Instant::now);
                if failed.is_some() {
                    state.store(LOST, Ordering::Relaxed);
                }
            }
        }
        let Some(device) = &mut out else { continue };
        let works = match next {
            Do::Wake((rate, channels)) => {
                let busy = silent.is_none() && device.left() != Some(Duration::ZERO) && paused.is_none_or(|at| at.elapsed() < KEPT);
                if busy || (paused.is_none() && silent.is_some_and(|at| at.elapsed() < AWAKE / 2)) {
                    continue;
                }
                device.empty();
                (silent, paused, late) = (Some(Instant::now()), None, false);
                device.write(vec![0; rate as usize * channels as usize * AWAKE.as_secs() as usize])
            }
            Do::Play(audio, at) => {
                if silent.take().is_some() {
                    device.empty();
                    (fresh, catches_up) = (true, true);
                }
                if late && at < Instant::now() {
                    continue;
                }
                late = false;
                let ends = at + Duration::from_secs_f64(audio.samples.len() as f64 / f64::from(audio.channels.max(1)) / f64::from(audio.rate.max(1)));
                if std::mem::take(&mut fresh) || device.left() == Some(Duration::ZERO) {
                    // (Sound comes a little before its time.)
                    let lead = at.saturating_duration_since(Instant::now()).max(LEAD);
                    device.write(vec![0; (f64::from(audio.rate) * lead.as_secs_f64()) as usize * audio.channels as usize]);
                }
                let works = device.write(audio.samples);
                if catches_up && Instant::now() + device.left().unwrap_or_default() > ends + BEHIND {
                    device.empty();
                    (late, fresh, catches_up) = (true, true, false);
                }
                works
            }
            Do::Pause(on) => {
                device.pause(on);
                paused = on.then(Instant::now);
                catches_up = true;
                true
            }
            Do::Empty => {
                device.empty();
                (silent, paused, fresh, catches_up) = (None, None, true, true);
                true
            }
        };
        if !works {
            (out, failed) = (None, Some(Instant::now()));
        }
        state.store(if works { READY } else { LOST }, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use crate::locks::Mutex;
    use super::*;

    /// What a made-up device was asked: a test's own, as each runs `Speaker` with its own type.
    macro_rules! device {
        ($name:ident, $wakes:expr) => {
            static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
            /// When what it has ends.
            static ENDS: Mutex<Option<Instant>> = Mutex::new(None);
            /// Asleep at first: the first sound takes `$wakes` ms.
            struct $name((u32, u16), Option<Instant>);
            impl Output for $name {
                fn open(format: (u32, u16)) -> Option<Self> {
                    LOG.lock().unwrap().push("open".into());
                    Some(Self(format, None))
                }
                fn format(&self) -> (u32, u16) {
                    self.0
                }
                fn write(&mut self, samples: Vec<i16>) -> bool {
                    if self.1.is_none() {
                        std::thread::sleep(Duration::from_millis($wakes));
                    }
                    let from = self.1.unwrap_or_else(Instant::now).max(Instant::now());
                    self.1 = Some(from + Duration::from_secs_f64(samples.len() as f64 / 2. / f64::from(self.0 .0)));
                    *ENDS.lock().unwrap() = self.1;
                    LOG.lock().unwrap().push(if samples.iter().all(|s| *s == 0) { "silence".into() } else { format!("sound {}", samples[0]) });
                    true
                }
                fn left(&self) -> Option<Duration> {
                    Some(self.1.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now())))
                }
                fn pause(&self, _: bool) {}
                fn empty(&mut self) {
                    self.1 = self.1.map(|_| Instant::now());
                    LOG.lock().unwrap().push("empty".into());
                }
            }
        };
    }

    fn sound(n: i16) -> Audio {
        Audio { samples: vec![n; 1920], channels: 2, rate: 48_000 }
    }

    /// Whoever plays never waits for a device that wakes. Sound that is too late by then is left out,
    /// and what comes after it is on time.
    #[test]
    fn a_waking_device_is_not_waited_for() {
        device!(Slow, 700);
        let speaker = Speaker::on::<Slow>();
        let from = Instant::now();
        for n in 1..=40 {
            assert!(speaker.write(sound(n), from + Duration::from_millis(300 + 20 * n as u64)));
        }
        assert!(from.elapsed() < Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(1500));
        let log = LOG.lock().unwrap().clone();
        assert_eq!(log[..5], ["open", "silence", "sound 1", "empty", "silence"]);
        let first: i16 = log[5].strip_prefix("sound ").unwrap().parse().unwrap();
        assert!((2..40).contains(&first), "{log:?}");
        assert_eq!(log.len() as i16, 5 + 41 - first, "{log:?}");
    }

    /// A device that is always behind, such as a wireless one, isn't emptied over and over.
    #[test]
    fn a_device_with_a_delay_plays_on() {
        static EMPTIED: Mutex<usize> = Mutex::new(0);
        struct Far;
        impl Output for Far {
            fn open(_: (u32, u16)) -> Option<Self> {
                Some(Self)
            }
            fn format(&self) -> (u32, u16) {
                (48_000, 2)
            }
            fn write(&mut self, _: Vec<i16>) -> bool {
                true
            }
            fn left(&self) -> Option<Duration> {
                Some(Duration::from_millis(400))
            }
            fn pause(&self, _: bool) {}
            fn empty(&mut self) {
                *EMPTIED.lock().unwrap() += 1;
            }
        }
        let speaker = Speaker::on::<Far>();
        for n in 1..=20 {
            speaker.write(sound(n), Instant::now() + Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*EMPTIED.lock().unwrap(), 1);
    }

    /// Kept awake with silence, the device plays the first sound when it's due.
    #[test]
    fn a_device_kept_awake_is_ready() {
        device!(Kept, 300);
        let speaker = Speaker::on::<Kept>();
        assert!(!speaker.wake(48_000, 2));
        std::thread::sleep(Duration::from_millis(600));
        assert!(speaker.wake(48_000, 2));
        let due = Instant::now() + Duration::from_millis(400);
        speaker.write(sound(7), due);
        std::thread::sleep(Duration::from_millis(200));
        let ends = ENDS.lock().unwrap().unwrap();
        assert!(ends >= due && ends < due + Duration::from_millis(150), "{:?}", ends - due);
        assert_eq!(*LOG.lock().unwrap(), ["open", "empty", "silence", "empty", "silence", "sound 7"]);
        // It ran out, as when the window was held up: what comes next is heard when it's due too.
        std::thread::sleep(Duration::from_millis(500));
        let due = Instant::now() + Duration::from_millis(400);
        speaker.write(sound(8), due);
        std::thread::sleep(Duration::from_millis(200));
        let ends = ENDS.lock().unwrap().unwrap();
        assert!(ends >= due && ends < due + Duration::from_millis(150), "{:?}", ends - due);
    }
}
