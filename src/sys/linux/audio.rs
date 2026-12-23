//! Sound from the desktop's sound server for recordings, and to it for videos.

use crate::audio::{Hearing, Limiter, Resampler, Source, Track};
pub use crate::audio::RATE;
use sharecrab_linux::{sound, Listen, Sensed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Sound comes at most so many samples after it was heard.
const LATEST: u64 = RATE as u64 * 3 / 2;
/// How long to wait for another device.
const NEXT_ONE: Duration = Duration::from_secs(5);

/// The microphones, by name.
pub fn microphones() -> Vec<String> {
    sound::microphones().unwrap_or_default()
}

/// Puts what a source hears on its track until `stop`. It ends without an error when another device is
/// chosen while replay runs; a recording goes on with that one.
pub fn hear(source: &Source, t: &mut Track, volume: f32, stop: &AtomicBool) -> Result<(), String> {
    let listen = |to: &Listen| sound::listen(to).map_err(|e| format!("{e:#}"));
    let mut to = match source {
        Source::Desktop => Listen::Played,
        Source::Microphone(name) => Listen::Microphone(Some(name.clone()).filter(|n| !n.is_empty())),
    };
    let mut ear = match listen(&to) {
        // Not plugged in now: the chosen one rather than nothing.
        Err(_) if !t.mixed && matches!(to, Listen::Microphone(Some(_))) => {
            to = Listen::Microphone(None);
            listen(&to)?
        }
        ear => ear?,
    };
    let _hearing = matches!(source, Source::Microphone(_)).then(Hearing::new);
    let mut limit = Limiter::new();
    // The recording begins, or goes on after a pause: the next sound goes exactly where it was heard.
    let mut anew = true;
    // How long before now the last sound began.
    let mut behind = 0;
    while !stop.load(Ordering::SeqCst) {
        let rate = ear.rate();
        let mut rs = Resampler::new(rate);
        let ended = loop {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            match ear.next(Duration::from_millis(10)) {
                // (Paused: nothing is kept.)
                Ok(Sensed::Sound { .. }) if t.clock.paused() => anew = true,
                // The device's clock is a little faster than the PC's: over days that adds up.
                Ok(Sensed::Sound { .. }) if t.mixed && t.written > t.due() + RATE as u64 / 20 => {}
                Ok(Sensed::Sound { samples, age }) => {
                    // Where this sound begins: so long before now it was heard.
                    let here = (age.as_secs_f64() * RATE as f64) as u64 + samples.len() as u64 / 2 * RATE as u64 / rate as u64;
                    behind = here;
                    if anew && t.written + here > t.due() {
                        // From before the recording's first moment, or from the pause.
                        continue;
                    }
                    // A source that started late: catch up with silence first. (Later on not for a little:
                    // a device whose clock is a bit slow would get a hole each time the difference showed.)
                    let late = if std::mem::take(&mut anew) { 0 } else { RATE as u64 / 20 };
                    if t.written + here + late < t.due() {
                        t.fill_silence(here);
                    }
                    let mut sound = rs.run(samples);
                    limit.run(&mut sound, volume);
                    t.send(&sound);
                }
                // Nothing comes: keep the track in step, with room for sound that is on its way.
                Ok(Sensed::Nothing) => t.fill_silence(if anew { LATEST } else { behind + RATE as u64 / 10 }),
                Ok(Sensed::AnotherIsChosen) => break Ok(()),
                Err(e) => break Err(format!("{e:#}")),
            }
        };
        if t.mixed {
            return ended;
        }
        // Unplugged, or another one is chosen: the recording goes on with what's there now. But a
        // microphone chosen by name is never replaced.
        if matches!(to, Listen::Microphone(Some(_))) {
            return ended;
        }
        // The desktop can take a moment to choose the next one.
        let end = Instant::now() + NEXT_ONE;
        ear = loop {
            match listen(&to) {
                Ok(ear) => break ear,
                Err(_) if stop.load(Ordering::SeqCst) => return Ok(()),
                Err(e) if Instant::now() > end => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
            if !t.clock.paused() {
                t.fill_silence(LATEST);
            }
        };
        anew = true;
    }
    Ok(())
}

pub(crate) mod speaker {
    //! Gives already decoded sound to the desktop's sound server.
    use crate::playback::Audio;
    use sharecrab_linux::sound;

    pub struct Speaker {
        out: sound::Speaker,
        format: (u32, u16),
    }

    impl Speaker {
        pub fn new(audio: &Audio) -> Option<Self> {
            let out = sound::Speaker::new(audio.rate, audio.channels.try_into().ok()?).ok()?;
            Some(Self { out, format: (audio.rate, audio.channels) })
        }

        pub fn pause(&self, paused: bool) {
            self.out.pause(paused);
        }

        /// Whether this sound can go to the server as it was opened.
        pub fn fits(&self, audio: &Audio) -> bool {
            self.format == (audio.rate, audio.channels)
        }

        /// Forget what is still to be heard. It stays ready.
        pub fn empty(&mut self) {
            self.out.empty();
        }

        /// False: the speakers are gone.
        pub fn write(&mut self, audio: Audio) -> bool {
            !self.fits(&audio) || self.out.write(&audio.samples)
        }
    }
}
