//! Sound, as far as videos ask for it. Nothing is recorded or played yet.

/// The sound's format: 48 kHz, stereo, 16 bit.
pub const RATE: u32 = 48_000;

/// The microphones, by name.
pub fn microphones() -> Vec<String> {
    Vec::new()
}

pub(crate) mod speaker {
    //! There is no sound yet: videos play without it.
    use crate::playback::Audio;

    pub enum Speaker {}

    impl Speaker {
        pub fn new(_: &Audio) -> Option<Self> {
            None
        }
        pub fn pause(&self, _: bool) {}
        pub fn write(&mut self, _: Audio) {}
    }
}
