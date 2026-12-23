//! The part that reads and writes videos through the system's own coders. There is none here yet:
//! every call says so, and `sys::offers` keeps what needs it out of sight.

pub use crate::movie::*;
use crate::icons::Room;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const NOT_YET: &str = "Video isn't available on Linux yet";

type Answer<T> = Result<T, String>;

fn not_yet<T>() -> Answer<T> {
    Err(NOT_YET.into())
}

pub enum Session {}

impl Session {
    pub fn start() -> Answer<Session> {
        not_yet()
    }
}

pub static H265: Maker = Maker::of(|| None);
pub static AV1: Maker = Maker::of(|| None);

/// A picture as it was read, before `Stills::picture` makes pixels of it.
pub enum Still {}

pub enum Stills {}

impl Stills {
    pub fn open(_: &Path, _card: bool, _: &Room) -> Answer<Stills> {
        not_yet()
    }

    pub fn jump(&mut self, _time: i64) -> Answer<()> {
        match *self {}
    }

    pub fn read(&mut self) -> Answer<Option<(Still, i64)>> {
        match *self {}
    }

    pub fn whole_size(&self) -> (u32, u32) {
        match *self {}
    }

    pub fn picture(&self, _: &Still) -> Answer<(u32, u32, Vec<u8>)> {
        match *self {}
    }
}

pub fn duration(_: &Path) -> Option<i64> {
    None
}

/// Its length in seconds, its sound tracks and its pictures a second.
pub fn facts(_: &Path) -> Option<(f64, usize, f64)> {
    None
}

#[allow(clippy::too_many_arguments)]
pub fn transcode(_from: &Path, _to: &Path, _: Kind, _width: u32, _start: i64, _end: i64, _sound: bool, _: &Edit) -> Answer<Transcoded> {
    not_yet()
}

pub fn remux(_from: &Path, _to: &Path, _start: i64, _end: i64) -> Answer<i64> {
    not_yet()
}

pub fn decode_from(_: &Path, _start: i64, _each: impl FnMut(Vec<u8>, u32, u32, i64) -> bool) -> Answer<()> {
    not_yet()
}

pub fn every_sound(_: &Path, _stop: &AtomicBool, _opened: impl FnOnce(usize), _each: impl FnMut(usize, u64, &[i16])) -> Answer<()> {
    not_yet()
}

pub fn play_for(_: &crate::playback::View, _: &Path, _start: f64, _emit: impl FnMut(f64, crate::playback::Output) -> bool) -> Answer<()> {
    not_yet()
}
