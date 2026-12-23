//! Replay: the last seconds of the screen, kept in memory as finished video.
//!
//! Windows' writer for MP4 files in parts writes into a stream of ours instead of a file. Such a
//! file is a head (what the video is like) and then parts, each with its own pictures,
//! so the oldest parts can go while new ones come. The writer only ever adds to the end, and its
//! parts don't say when they are: that's counted here and written into a clip. Nothing is on the disk until a clip is saved.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{implement, Ref, Result as WinResult, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;

use crate::audio::{Chunk, Mixer, Source, RATE};
use crate::capture::Rect;
use crate::clock::{RecClock, SLEPT};
use crate::mp4meta::{boxes, inside};
use crate::rec_native::{mf, Direct, Extras, Pace, REFRESH_AT_LEAST};
use crate::settings::Settings;

const SECOND: i64 = 10_000_000;

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

/// The picture track, as the head describes it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Track {
    /// Units in a second.
    clock: u32,
    /// What holds for its pictures unless a part says otherwise.
    duration: u32,
    flags: u32,
}

fn track(head: &[u8]) -> Option<Track> {
    let moov = inside(head, b"moov")?;
    let mdhd = inside(inside(inside(moov, b"trak")?, b"mdia")?, b"mdhd")?;
    let clock = u32_at(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 })?;
    let usual = inside(moov, b"mvex").and_then(|e| inside(e, b"trex"));
    let of = |at| usual.and_then(|b| u32_at(b, at)).unwrap_or(0);
    (clock > 0).then(|| Track { clock, duration: of(12), flags: of(20) })
}

/// `n` of `per` units a second as 100 ns, and back, to the nearest one.
fn ticks(n: u64, per: u32) -> i64 {
    ((n as i128 * SECOND as i128 + per as i128 / 2) / per as i128) as i64
}

fn units(t: i64, per: u32) -> u64 {
    ((t.max(0) as i128 * per as i128 + SECOND as i128 / 2) / SECOND as i128) as u64
}

/// How many pictures a part has, how long they last, and how far in the first key picture is (in
/// the track's units), from what's in its `moof` box.
fn pictures(moof: &[u8], track: Track) -> Option<(usize, u64, Option<u64>)> {
    let traf = inside(moof, b"traf")?;
    let tfhd = inside(traf, b"tfhd")?;
    let flags = u32_at(tfhd, 0)?;
    let (mut duration, mut kind) = (track.duration, track.flags);
    let mut at = 8 + if flags & 1 != 0 { 8 } else { 0 } + if flags & 2 != 0 { 4 } else { 0 };
    for (bit, to) in [(0x8, Some(&mut duration)), (0x10, None), (0x20, Some(&mut kind))] {
        if flags & bit != 0 {
            let v = u32_at(tfhd, at)?;
            to.into_iter().for_each(|to| *to = v);
            at += 4;
        }
    }
    let (mut count, mut length, mut key) = (0, 0, None);
    for (_, run) in boxes(traf).filter(|b| b.0 == b"trun") {
        let flags = u32_at(run, 0)?;
        let mut at = 8 + if flags & 1 != 0 { 4 } else { 0 };
        let mut first = None;
        if flags & 4 != 0 {
            first = Some(u32_at(run, at)?);
            at += 4;
        }
        for _ in 0..u32_at(run, 4)? {
            let mut own = |bit: u32, usual: u32| {
                if flags & bit == 0 {
                    return Some(usual);
                }
                at += 4;
                u32_at(run, at - 4)
            };
            let lasts = own(0x100, duration)?;
            own(0x200, 0)?;
            let kind = own(0x400, kind)?;
            own(0x800, 0)?;
            // (This bit: it needs other pictures.)
            if first.take().unwrap_or(kind) & 0x1_0000 == 0 {
                key.get_or_insert(length);
            }
            length += u64::from(lasts);
            count += 1;
        }
    }
    Some((count, length, key))
}

/// A finished part. Its bytes count as used until the last holder lets go of it.
pub struct Part {
    bytes: Vec<u8>,
    /// Where it was in the endless file.
    at: u64,
    /// 100 ns, since the writer began.
    start: i64,
    end: i64,
    /// When its first key picture is: a clip can begin there.
    key: Option<i64>,
    used: Arc<AtomicUsize>,
}

impl Drop for Part {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes.len(), Ordering::SeqCst);
    }
}

/// The endless file: its head, its newest parts, and the sound that goes with them.
///
/// The sound isn't in the file. Windows' writer puts at most 0.3 s of it in each part, and a part
/// holds at least one picture: while the screen is still, the sound fell further and further
/// behind the pictures. It's kept as it is (11 MB a minute) and encoded when a clip is saved.
pub struct Shelf {
    head: Vec<u8>,
    track: Track,
    parts: VecDeque<Arc<Part>>,
    /// What came after the last finished part, and where that begins.
    open: Vec<u8>,
    base: u64,
    /// Where the writer is.
    at: u64,
    /// When the pictures on their way through the writer are (100 ns). It rounds how long each one
    /// lasts, which would add up over hours.
    times: VecDeque<i64>,
    /// 48 kHz stereo, and which frame since the start is the first one here.
    sound: VecDeque<i16>,
    sound_at: u64,
    /// The most to keep: 100 ns, and bytes with those a save still holds.
    length: i64,
    most: usize,
    used: Arc<AtomicUsize>,
    /// Why it can't be used any more.
    fault: Option<String>,
    /// Each write: its place, its size, and where the open part began.
    #[cfg(test)]
    log: Vec<(u64, usize, u64)>,
}

/// The most memory `seconds` of a video of `kbps` with sound can need. A clip begins at a key
/// picture, up to 2 s earlier than asked, and up to 2 s more are on their way.
pub fn most_bytes(seconds: u32, kbps: u32) -> usize {
    (seconds as usize + 4) * (kbps as usize * 125 + RATE as usize * 4)
}

impl Shelf {
    pub fn new(seconds: u32, most: usize) -> Shelf {
        Shelf {
            head: Vec::new(),
            track: Track::default(),
            parts: VecDeque::new(),
            open: Vec::new(),
            base: 0,
            at: 0,
            times: VecDeque::new(),
            sound: VecDeque::new(),
            sound_at: 0,
            length: i64::from(seconds) * SECOND,
            most,
            used: Default::default(),
            fault: None,
            #[cfg(test)]
            log: Vec::new(),
        }
    }

    /// A picture for this time goes to the writer now.
    pub fn picture(&mut self, time: i64) {
        self.times.push_back(time);
    }

    /// The next sound: 48 kHz stereo, without a gap.
    pub fn sound(&mut self, samples: &[i16]) {
        self.sound.extend(samples);
        self.drop_old();
    }

    /// Until when (100 ns) the finished parts have pictures.
    pub fn until(&self) -> i64 {
        self.parts.back().map_or(0, |p| p.end)
    }

    fn len(&self) -> u64 {
        self.base + self.open.len() as u64
    }

    /// The sound is there up to `time`.
    fn heard(&self, time: i64) -> bool {
        self.sound_at + self.sound.len() as u64 / 2 >= units(time, RATE)
    }

    /// Pictures and sound are there up to `time`.
    fn covers(&self, time: i64) -> bool {
        self.until() >= time && self.heard(time)
    }

    /// Bytes in memory: the parts kept, those a save holds, the one being written, and the sound.
    pub fn used(&self) -> usize {
        self.used.load(Ordering::SeqCst) + self.rest()
    }

    fn rest(&self) -> usize {
        self.open.len() + self.head.len() + self.sound.len() * 2
    }

    fn write(&mut self, d: &[u8]) {
        if self.fault.is_some() {
            return;
        }
        #[cfg(test)]
        self.log.push((self.at, d.len(), self.base));
        let end = self.at + d.len() as u64;
        if self.at < self.base {
            // (At its end the writer puts the length into the head: no part needs that.)
            if end > self.head.len() as u64 {
                self.fault = Some(format!("the writer changed a finished part (at {}, {} bytes, open from {})", self.at, d.len(), self.base));
            }
        } else {
            let from = (self.at - self.base) as usize;
            // A writer that jumps far ahead, or never ends a part, can't fill the memory either.
            if from + d.len() > self.most {
                self.fault = Some("a part is bigger than what may be kept".into());
                self.open = Vec::new();
                return;
            }
            if self.open.len() < from + d.len() {
                self.open.resize(from + d.len(), 0);
            }
            self.open[from..from + d.len()].copy_from_slice(d);
        }
        self.at = end;
        while self.fault.is_none() && self.cut() {}
        self.drop_old();
    }

    /// Move the first finished part out of `open`: its pictures are all there. (The head is
    /// finished once a part begins.)
    fn cut(&mut self) -> bool {
        let mut end = 0;
        let mut moof = None;
        loop {
            let Some(size) = u32_at(&self.open, end) else { return false };
            let Some(kind) = self.open.get(end + 4..end + 8) else { return false };
            if kind == b"moof" && end > 0 {
                break;
            }
            let last = kind == b"mdat" && moof.is_some();
            let (head, size) = if size == 1 {
                let Some(size) = u64_at(&self.open, end + 8) else { return false };
                (16, size as usize)
            } else {
                (8, size as usize)
            };
            // (No size yet: the writer comes back for it.)
            if size < head || size > self.open.len() - end {
                return false;
            }
            if kind == b"moof" {
                moof = Some(end + head..end + size);
            }
            end += size;
            if last {
                break;
            }
        }
        let rest = self.open.split_off(end);
        let mut bytes = std::mem::replace(&mut self.open, rest);
        bytes.shrink_to_fit();
        let at = self.base;
        self.base += end as u64;
        let Some(moof) = moof else {
            match track(&bytes) {
                Some(t) => self.track = t,
                None => self.fault = Some("the writer's file has no head that can be read".into()),
            }
            self.head = bytes;
            return true;
        };
        let clock = self.track.clock;
        let Some((count, length, key)) = pictures(&bytes[moof], self.track).filter(|_| clock > 0) else {
            self.fault = Some("a part can't be read".into());
            return false;
        };
        let start = self.times.front().copied().unwrap_or(self.until());
        self.times.drain(..self.times.len().min(count));
        self.used.fetch_add(bytes.len(), Ordering::SeqCst);
        self.parts.push_back(Arc::new(Part { bytes, at, start, end: start + ticks(length, clock), key: key.map(|k| start + ticks(k, clock)), used: self.used.clone() }));
        true
    }

    /// Old parts go once the rest is long enough from a key picture on, or when the bytes don't
    /// fit: then whatever the length. Sound from before the first part goes too. Parts that only a
    /// save still holds may come on top of the limit, up to a quarter of it (64 MB at most): it
    /// lets go of them as it writes, and without this a slow drive would cost all that's kept.
    fn drop_old(&mut self) {
        while let Some(last) = self.parts.back() {
            let second = self.parts.iter().enumerate().skip(1).find_map(|(i, p)| Some((i, p.key?)));
            let enough = second.is_some_and(|(_, key)| last.end - key >= self.length);
            let own = self.parts.iter().map(|p| p.bytes.len()).sum::<usize>() + self.rest();
            if !enough && own <= self.most && self.used() <= self.most + (self.most / 4).min(64 << 20) {
                break;
            }
            self.parts.drain(..second.map_or(1, |s| s.0));
        }
        let now = self.sound_at + self.sound.len() as u64 / 2;
        let longest = units(self.length, RATE) + 4 * u64::from(RATE);
        let from = self.parts.front().map_or(0, |p| units(p.start, RATE)).max(now.saturating_sub(longest)).min(now);
        if from > self.sound_at {
            self.sound.drain(..(from - self.sound_at) as usize * 2);
            self.sound_at = from;
        }
    }

    /// Everything a clip up to `upto` needs. The parts are shared, not copied.
    pub fn clip(&self, upto: i64) -> Result<Clip, String> {
        if let Some(why) = &self.fault {
            return Err(why.clone());
        }
        let parts: Vec<_> = self.parts.iter().skip_while(|p| p.key.is_none()).take_while(|p| p.end <= upto).cloned().collect();
        let Some(key) = parts.first().and_then(|p| p.key) else { return Err("there is nothing to save yet".into()) };
        let end = parts.last().map_or(0, |p| p.end);
        let at = |t: i64| (units(t, RATE).saturating_sub(self.sound_at) as usize * 2).min(self.sound.len());
        Ok(Clip { head: self.head.clone(), clock: self.track.clock, key, #[cfg(test)] end, sound: self.sound.range(at(key)..at(end)).copied().collect(), parts })
    }
}

/// The parts of one clip.
pub struct Clip {
    head: Vec<u8>,
    clock: u32,
    parts: Vec<Arc<Part>>,
    /// 100 ns: where it begins and ends. What's before the first key picture can't be shown.
    key: i64,
    #[cfg(test)]
    end: i64,
    /// Its sound, from `key` on.
    pub sound: Vec<i16>,
}

impl Clip {
    /// 100 ns.
    #[cfg(test)]
    pub fn length(&self) -> i64 {
        self.end - self.key
    }

    /// Where in the written file it begins (100 ns).
    pub fn begins(&self) -> i64 {
        self.key - self.parts.first().map_or(0, |p| p.start)
    }

    pub fn bytes(&self) -> u64 {
        self.parts.iter().map(|p| p.bytes.len() as u64).sum()
    }

    /// Write its pictures as a file of their own, and let go of each part once it's written. The
    /// sound comes back.
    pub fn write(self, out: &mut impl std::io::Write) -> std::io::Result<Vec<i16>> {
        out.write_all(&self.head)?;
        let mut at = self.head.len() as u64;
        let zero = self.parts.first().map_or(0, |p| p.start);
        for p in self.parts {
            let (moof, rest) = p.bytes.split_at((u32_at(&p.bytes, 0).unwrap_or(0) as usize).min(p.bytes.len()));
            let start = units(p.start - zero, self.clock);
            // How much longer it gets is known once it's made.
            let longer = placed(moof, 0, 0, start).len() as i64 - moof.len() as i64;
            let moof = placed(moof, at as i64 - p.at as i64 + longer, longer, start);
            out.write_all(&moof)?;
            out.write_all(rest)?;
            at += (moof.len() + rest.len()) as u64;
        }
        Ok(self.sound)
    }
}

/// A part's `moof` box for its new place, with its time. Its pictures moved by `moved` bytes in the
/// file, and are `longer` bytes further away from it than they were.
fn placed(moof: &[u8], moved: i64, longer: i64, start: u64) -> Vec<u8> {
    fn boxed(kind: &[u8], inner: &[u8]) -> Vec<u8> {
        [&(inner.len() as u32 + 8).to_be_bytes()[..], kind, inner].concat()
    }
    let mut out = Vec::with_capacity(moof.len() + 32);
    for (kind, inner) in boxes(moof.get(8..).unwrap_or_default()) {
        if kind != b"traf" {
            out.extend(boxed(kind, inner));
            continue;
        }
        let mut traf = Vec::with_capacity(inner.len() + 32);
        // Where the pictures are is said from the file's start, or from this box.
        let from_start = inside(inner, b"tfhd").and_then(|t| u32_at(t, 0)).is_some_and(|f| f & 1 != 0);
        for (kind, inner) in boxes(inner) {
            let mut inner = inner.to_vec();
            let flags = u32_at(&inner, 0).unwrap_or(0);
            match kind {
                b"tfhd" => {
                    if let Some(place) = u64_at(&inner, 8).filter(|_| from_start) {
                        inner[8..16].copy_from_slice(&place.wrapping_add_signed(moved).to_be_bytes());
                    }
                    traf.extend(boxed(kind, &inner));
                    traf.extend(boxed(b"tfdt", &[&[1, 0, 0, 0][..], &start.to_be_bytes()].concat()));
                    continue;
                }
                b"tfdt" => continue,
                b"trun" if flags & 1 != 0 && !from_start => {
                    if let Some(far) = u32_at(&inner, 8) {
                        inner[8..12].copy_from_slice(&far.wrapping_add_signed(longer as i32).to_be_bytes());
                    }
                }
                _ => {}
            }
            traf.extend(boxed(kind, &inner));
        }
        out.extend(boxed(b"traf", &traf));
    }
    boxed(b"moof", &out)
}

/// The shelf as the "file" Windows writes to.
#[implement(IMFByteStream)]
struct Stream {
    shelf: Arc<Mutex<Shelf>>,
}

pub fn stream(shelf: Arc<Mutex<Shelf>>) -> IMFByteStream {
    Stream { shelf }.into()
}

impl Stream_Impl {
    fn shelf(&self) -> std::sync::MutexGuard<'_, Shelf> {
        self.shelf.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl IMFByteStream_Impl for Stream_Impl {
    fn GetCapabilities(&self) -> WinResult<u32> {
        Ok(MFBYTESTREAM_IS_WRITABLE | MFBYTESTREAM_IS_SEEKABLE)
    }

    fn GetLength(&self) -> WinResult<u64> {
        Ok(self.shelf().len())
    }

    fn SetLength(&self, _length: u64) -> WinResult<()> {
        Ok(())
    }

    fn GetCurrentPosition(&self) -> WinResult<u64> {
        Ok(self.shelf().at)
    }

    fn SetCurrentPosition(&self, at: u64) -> WinResult<()> {
        self.shelf().at = at;
        Ok(())
    }

    fn IsEndOfStream(&self) -> WinResult<BOOL> {
        let s = self.shelf();
        Ok((s.at >= s.len()).into())
    }

    fn Read(&self, _to: *mut u8, _len: u32, _read: *mut u32) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn BeginRead(&self, _to: *mut u8, _len: u32, _done: Ref<IMFAsyncCallback>, _state: Ref<windows::core::IUnknown>) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn EndRead(&self, _result: Ref<IMFAsyncResult>) -> WinResult<u32> {
        Err(E_NOTIMPL.into())
    }

    fn Write(&self, from: *const u8, len: u32) -> WinResult<u32> {
        if len == 0 {
            return Ok(0);
        }
        if from.is_null() {
            return Err(E_INVALIDARG.into());
        }
        self.shelf().write(unsafe { std::slice::from_raw_parts(from, len as usize) });
        Ok(len)
    }

    /// Memory is quick: it's written right away, and Windows is told so in its own way.
    fn BeginWrite(&self, from: *const u8, len: u32, done: Ref<IMFAsyncCallback>, state: Ref<windows::core::IUnknown>) -> WinResult<()> {
        let wrote = self.Write(from, len)?;
        unsafe {
            let count: IMFAttributes = {
                let mut a = None;
                MFCreateAttributes(&mut a, 1)?;
                a.ok_or(E_INVALIDARG)?
            };
            count.SetUINT32(&WROTE, wrote)?;
            let result = MFCreateAsyncResult(&count, done.as_ref(), state.as_ref())?;
            MFInvokeCallback(&result)
        }
    }

    fn EndWrite(&self, result: Ref<IMFAsyncResult>) -> WinResult<u32> {
        use windows::core::Interface;
        unsafe { result.ok()?.GetObject()?.cast::<IMFAttributes>()?.GetUINT32(&WROTE) }
    }

    fn Seek(&self, origin: MFBYTESTREAM_SEEK_ORIGIN, by: i64, _flags: u32) -> WinResult<u64> {
        let mut s = self.shelf();
        let from = if origin == msoCurrent { s.at } else { 0 };
        s.at = from.checked_add_signed(by).ok_or(E_INVALIDARG)?;
        Ok(s.at)
    }

    fn Flush(&self) -> WinResult<()> {
        Ok(())
    }

    fn Close(&self) -> WinResult<()> {
        Ok(())
    }
}

/// How much a finished `BeginWrite` wrote.
const WROTE: windows::core::GUID = windows::core::GUID::from_u128(0x5b0f7c52_6f1e_4c0b_9a4e_2f5a0f1c7d31);

/// What replay keeps, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub seconds: u32,
    pub fps: u32,
    pub cursor: bool,
    /// A ring around the mouse pointer.
    pub highlight: bool,
    pub hdr: crate::gpu::HdrMode,
    /// How loud the PC's sound is (1.0 = as it is).
    pub volume: f32,
    /// A microphone and how loud it is, None for none. "" is Windows' default one.
    pub mic: Option<(String, f32)>,
}

impl Plan {
    /// As these settings want it; None while replay is off.
    pub fn of(s: &Settings) -> Option<Plan> {
        let sound = s.audio_plan();
        s.replay.then(|| Plan {
            seconds: s.replay_seconds.clamp(15, 60),
            fps: s.record_fps.clamp(1, 120),
            cursor: s.record_cursor,
            highlight: s.record_highlight,
            hdr: s.hdr_mode,
            volume: sound.desktop_volume,
            // ("None" in the picker: no microphone, whatever the tick says.)
            mic: sound.mic.filter(|_| s.replay_mic).map(|name| (name, sound.mic_volume)),
        })
    }
}

/// Standard quality, whatever recordings use.
fn kbps(area: Rect, fps: u32) -> u32 {
    crate::settings::quality_bitrate_kbps(area.w, area.h, fps, 0)
}

/// The most memory (in MB) replay keeps of this PC's main screen, with these settings.
pub fn most_megabytes(s: &Settings) -> usize {
    let area = crate::rec_native::recorded_area(main_screen().map_or(crate::capture::virtual_screen(), |s| s.0));
    most_bytes(s.replay_seconds.clamp(15, 60), kbps(area, s.record_fps.clamp(1, 120))).div_ceil(1_000_000)
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Starting,
    On,
    /// Nothing is kept now, and why. It goes on by itself.
    Waiting(String),
}

/// Where the pictures and the sound come from. (The tests have their own.)
trait World: Send + 'static {
    /// The main screen: where it is, and its name (another one can have the same size).
    fn screen(&self) -> Option<(Rect, String)>;
    fn locked(&self) -> bool;
    fn open(&self, area: Rect, plan: &Plan) -> Result<Box<dyn Eyes>, String>;
    /// Sound goes to `tx` until what this gives is dropped.
    fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any>;
}

/// See `rec_native::Direct`.
trait Eyes {
    fn device(&self) -> &ID3D11Device;
    fn changed(&mut self) -> Option<bool>;
    fn reopen(&mut self) -> bool;
    fn ready(&mut self) -> bool;
    fn draw(&mut self) -> Option<ID3D11Texture2D>;
    /// Now and then: is a game in front?
    fn look_around(&mut self) {}
}

#[derive(Default)]
struct Pc {
    /// The person knows that the microphone is missing.
    told: Arc<AtomicBool>,
}

struct Screen {
    direct: Direct,
    screen: Rect,
}

fn game_on(screen: Rect) -> bool {
    crate::gamecap::fullscreen_foreground() == Some(screen)
}

/// The main screen: where it is, and its name.
pub fn main_screen() -> Option<(Rect, String)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY};
    unsafe {
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of_val(&mi) as u32;
        let main = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if GetMonitorInfoW(main, &mut mi as *mut _ as _) == 0 {
            return None;
        }
        let r = mi.monitorInfo.rcMonitor;
        Some((Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }, String::from_utf16_lossy(&mi.szDevice)))
    }
}

impl World for Pc {
    fn screen(&self) -> Option<(Rect, String)> {
        main_screen()
    }

    fn locked(&self) -> bool {
        use windows_sys::Win32::System::RemoteDesktop::*;
        let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
        unsafe {
            if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut len) == 0 || info.is_null() {
                return false;
            }
            let told = len as usize >= std::mem::size_of::<WTSINFOEXW>();
            let info = info as *mut WTSINFOEXW;
            let locked = told && (*info).Level == 1 && (*info).Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK;
            WTSFreeMemory(info as _);
            locked
        }
    }

    fn open(&self, area: Rect, plan: &Plan) -> Result<Box<dyn Eyes>, String> {
        let screen = self.screen().map_or(area, |s| s.0);
        let extras = Extras { hdr: plan.hdr, highlight: plan.highlight, ..Default::default() };
        Ok(Box::new(Screen { direct: Direct::open(area, plan.cursor, game_on(screen), &extras)?, screen }))
    }

    fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any> {
        let mic = plan.mic.clone().map(|(name, volume)| (Source::Microphone(name), volume));
        let sources = std::iter::once((Source::Desktop, plan.volume)).chain(mic).collect();
        Box::new(crate::audio::listen(sources, clock, tx, self.told.clone()))
    }
}

impl Eyes for Screen {
    fn device(&self) -> &ID3D11Device {
        self.direct.device()
    }
    fn changed(&mut self) -> Option<bool> {
        self.direct.changed()
    }
    fn reopen(&mut self) -> bool {
        self.direct.reopen()
    }
    fn ready(&mut self) -> bool {
        self.direct.ready()
    }
    fn draw(&mut self) -> Option<ID3D11Texture2D> {
        self.direct.draw()
    }
    fn look_around(&mut self) {
        self.direct.set_game(game_on(self.screen));
    }
}

/// What one run of the engine keeps. A save holds it too, so it can end meanwhile.
#[derive(Clone)]
struct Kept {
    shelf: Arc<Mutex<Shelf>>,
    clock: Arc<RecClock>,
    size: (u32, u32),
}

struct Own {
    stop: AtomicBool,
    /// A save waits for the newest pictures.
    hurry: AtomicBool,
    kept: Mutex<Option<Kept>>,
    state: Mutex<State>,
}

fn open<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Own {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn say(&self, s: State) {
        *open(&self.state) = s;
    }

    /// Wait so long, or until it's switched off.
    fn rest(&self, time: Duration) {
        let until = Instant::now() + time;
        while !self.stopped() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }
}

/// Replay while it's on: the main screen's last seconds stay in memory. Dropping it switches it
/// off, and nothing is left.
pub struct Replay {
    own: Arc<Own>,
    thread: Option<JoinHandle<()>>,
}

impl Replay {
    pub fn start(plan: Plan) -> Result<Replay, String> {
        Self::on(plan, Pc::default())
    }

    fn on(plan: Plan, world: impl World) -> Result<Replay, String> {
        let own = Arc::new(Own { stop: false.into(), hurry: false.into(), kept: Mutex::new(None), state: Mutex::new(State::Starting) });
        let own2 = own.clone();
        let thread = std::thread::Builder::new().name("replay".into()).spawn(move || keep_going(&plan, &world, &own2)).map_err(|e| e.to_string())?;
        crate::applog::line("Replay on.");
        Ok(Replay { own, thread: Some(thread) })
    }

    pub fn state(&self) -> State {
        open(&self.own.state).clone()
    }

    /// Saves clips, on a thread of its own: replay goes on meanwhile, or can be switched off.
    pub fn saver(&self) -> Saver {
        Saver(self.own.clone())
    }
}

impl Drop for Replay {
    fn drop(&mut self) {
        self.own.stop.store(true, Ordering::SeqCst);
        // A stuck driver or sound service must not hold up the caller too: then it ends by itself later.
        let until = Instant::now() + Duration::from_secs(5);
        let Some(t) = self.thread.take() else { return };
        while !t.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ended = t.is_finished() && t.join().is_ok();
        crate::applog::line(if ended { "Replay off." } else { "Replay off, but its thread has not ended." });
    }
}

/// Run after run, until it's switched off. After a fault the next one waits longer and longer.
fn keep_going(plan: &Plan, world: &dyn World, own: &Own) {
    const LONGEST: u64 = 10;
    let mut wait = 0;
    while !own.stopped() {
        let from = Instant::now();
        let ended = run(plan, world, own);
        *open(&own.kept) = None;
        if own.stopped() {
            return;
        }
        if from.elapsed() > Duration::from_secs(60) {
            wait = 0;
        }
        match ended {
            Ok(()) => {
                own.say(State::Starting);
                own.rest(Duration::from_millis(200));
            }
            Err(why) => {
                own.say(State::Waiting(why));
                if world.locked() {
                    own.rest(Duration::from_secs(1));
                    continue;
                }
                wait = (wait * 2).clamp(1, LONGEST);
                own.rest(Duration::from_secs(wait));
            }
        }
    }
}

/// Read, encode and keep, until it's switched off or has to start again (Ok: at once), as after
/// another screen size.
fn run(plan: &Plan, world: &dyn World, own: &Own) -> Result<(), String> {
    const LOOK: Duration = Duration::from_millis(250);
    /// Unreadable for so long: maybe the screen's output is another one now.
    const AFRESH: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
    const KEY: Duration = Duration::from_secs(2);
    if world.locked() {
        return Err("The PC is locked.".into());
    }
    let _session = mf::Session::start()?;
    let screen = world.screen().ok_or("There is no main screen.")?;
    let area = crate::rec_native::recorded_area(screen.0);
    let fps = plan.fps.clamp(1, 120);
    let kbps = kbps(area, fps);
    let mut eyes = world.open(area, plan)?;
    let shelf = Arc::new(Mutex::new(Shelf::new(plan.seconds, most_bytes(plan.seconds, kbps))));
    let size = (area.w as u32, area.h as u32);
    let file = stream(shelf.clone());
    let writer = mf::Writer::with_device(mf::Target::Parts(&file), size.0, size.1, fps, kbps, eyes.device().clone(), mf::manager_for(eyes.device())?, 0)?;
    let clock = Arc::new(RecClock::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let mut mixer = Mixer::new(1 + usize::from(plan.mic.is_some()));
    let mut ears: Option<Box<dyn std::any::Any>> = None;
    let mut pace = Pace::new(Duration::from_nanos(1_000_000_000 / u64::from(fps)));
    let mut pending: Option<(IMFSample, i64)> = None;
    let (mut last_time, mut last_taken, mut key_at): (i64, Option<Instant>, Option<Instant>) = (-1, None, None);
    let mut lost: Option<Instant> = None;
    let mut tried = Instant::now();
    let (mut turn, mut looked, mut locked) = (Instant::now(), Instant::now(), false);
    while !own.stopped() {
        pace.wait();
        if turn.elapsed() > SLEPT {
            // (What's kept is from before.)
            return Ok(());
        }
        turn = Instant::now();
        if looked.elapsed() >= LOOK {
            looked = turn;
            locked = world.locked();
            if !locked && world.screen().is_some_and(|s| s != screen) {
                return Ok(());
            }
        }
        let seen = if locked { None } else { eyes.changed() };
        let Some(changed) = seen else {
            // Locked, a Windows prompt, a mode change: the time stands still, and after a moment
            // the sound (with the microphone) is closed too.
            clock.set_paused(true);
            let since = *lost.get_or_insert_with(|| {
                tried = turn;
                turn
            });
            if since.elapsed() > Duration::from_secs(1) || locked {
                ears = None;
                own.say(State::Waiting(if locked { "The PC is locked." } else { "The screen can't be read now." }.into()));
            }
            unsafe { eyes.device().GetDeviceRemovedReason() }.map_err(|e| format!("The graphics card stopped: {e}"))?;
            if locked {
                tried = turn;
            } else if eyes.reopen() {
                continue;
            } else if tried.elapsed() > AFRESH {
                // (While Windows asks for an administrator a new one can't be opened either: what's
                // kept stays.)
                tried = Instant::now();
                if world.open(area, plan).is_ok() {
                    return Ok(());
                }
            }
            own.rest(Duration::from_millis(250));
            continue;
        };
        if lost.take().is_some() {
            clock.set_paused(false);
            (last_taken, key_at) = (None, None);
        }
        for c in rx.try_iter() {
            mixer.add(c);
        }
        let sound = mixer.take(units(clock.ticks(), RATE));
        if !sound.is_empty() {
            open(&shelf).sound(&sound);
        }
        let due = last_taken.is_none_or(|at| at.elapsed() >= REFRESH_AT_LEAST) || own.hurry.load(Ordering::SeqCst);
        if !eyes.ready() || !(changed || due) {
            continue;
        }
        let Some(tex) = eyes.draw() else { continue };
        // The time begins with the first picture.
        clock.begin();
        if ears.is_none() {
            ears = Some(world.listen(plan, clock.clone(), tx.clone()));
            *open(&own.kept) = Some(Kept { shelf: shelf.clone(), clock: clock.clone(), size });
            own.say(State::On);
        }
        let t = if last_time < 0 { 0 } else { clock.ticks().max(last_time + 1) };
        (last_time, last_taken) = (t, Some(Instant::now()));
        // Each picture is written once the next one is there, and lasts until then.
        if let Some((p, pt)) = pending.replace((mf::texture_sample(&tex, t)?, t)) {
            if key_at.is_none_or(|at| at.elapsed() >= KEY) {
                key_at = Some(Instant::now());
                writer.key_picture();
                eyes.look_around();
                if let Some(why) = &open(&shelf).fault {
                    return Err(why.clone());
                }
            }
            open(&shelf).picture(pt);
            writer.write_sample(&p, t - pt)?;
        }
    }
    Ok(())
}

/// A clip that was saved.
#[derive(Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// Saves what replay keeps (see `Replay::saver`).
pub struct Saver(Arc<Own>);

impl Saver {
    /// The size of what's kept now.
    pub fn size(&self) -> Option<(u32, u32)> {
        open(&self.0.kept).as_ref().map(|k| k.size)
    }

    /// The last seconds as an MP4: `to`, or another free name or folder when that one can't be used.
    /// Takes a moment.
    pub fn save(&self, to: &Path) -> Result<Saved, String> {
        self.save_or(to, &crate::tasks::other_folders())
    }

    fn save_or(&self, to: &Path, others: &[PathBuf]) -> Result<Saved, String> {
        let _saving = match SAVING.try_lock() {
            Ok(s) => s,
            Err(TryLockError::Poisoned(s)) => s.into_inner(),
            Err(TryLockError::WouldBlock) => return Err("The last replay is still being saved.".into()),
        };
        let kept = open(&self.0.kept).clone().ok_or("Replay has nothing to save yet.")?;
        // Up to this moment: the newest pictures are still in the encoder.
        let (now, until) = (kept.clock.ticks(), Instant::now() + Duration::from_millis(1500));
        self.0.hurry.store(true, Ordering::SeqCst);
        while !open(&kept.shelf).covers(now) && Instant::now() < until && !self.0.stopped() {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.0.hurry.store(false, Ordering::SeqCst);
        // Sound comes a little after the pictures, up to 0.2 s with a silent source (a microphone
        // that's gone): it's waited for, so the clip doesn't end without it.
        let end = open(&kept.shelf).until();
        while !open(&kept.shelf).heard(end) && Instant::now() < until && !self.0.stopped() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let clip = open(&kept.shelf).clip(end)?;
        let path = make(clip, to, others)?;
        Ok(Saved { path, width: kept.size.0, height: kept.size.1 })
    }
}

/// One save at a time: another would use the same working files, also one from before an off and on.
static SAVING: Mutex<()> = Mutex::new(());

/// The working files of a save, beside its clip.
const WORKING: [&str; 2] = ["sharecrab-replay-parts.mp4", "sharecrab-replay.mp4"];

fn clean(folder: &Path) {
    for name in WORKING {
        let _ = std::fs::remove_file(folder.join(name));
    }
}

/// Delete the working files a crash left where clips go: a clip nobody knows of must not stay.
pub fn clean_up(s: &Settings) {
    let root = s.screenshots_root();
    let now = root.join(crate::naming::expand_folder(&s.subfolder_pattern, None));
    // As deep as the pattern goes.
    let mut folders = vec![root.clone()];
    let mut level = folders.clone();
    for _ in 0..now.strip_prefix(&root).map_or(1, |p| p.components().count()) {
        let inside = |f: &PathBuf| std::fs::read_dir(f).into_iter().flatten().flatten();
        level = level.iter().flat_map(inside).filter(|f| f.file_type().is_ok_and(|t| t.is_dir())).map(|f| f.path()).collect();
        folders.extend(level.iter().cloned());
    }
    for folder in folders.into_iter().chain([now]).chain(crate::tasks::other_folders()) {
        let _saving = open(&SAVING);
        clean(&folder);
    }
}

fn make(clip: Clip, to: &Path, others: &[PathBuf]) -> Result<PathBuf, String> {
    let own = to.parent().unwrap_or(Path::new(""));
    // The parts and the clip are there at once.
    let needed = clip.bytes() * 2 + clip.sound.len() as u64;
    let folder = std::iter::once(own)
        .chain(others.iter().map(|o| o.as_path()))
        .find(|f| crate::tasks::takes(f, needed))
        .ok_or_else(|| format!("There is no room for the replay in {}.", own.display()))?;
    let done = write_in(clip, folder, to.file_stem().unwrap_or_default());
    clean(folder);
    done.map_err(|e| format!("The replay couldn't be saved: {e}"))
}

fn write_in(clip: Clip, folder: &Path, name: &std::ffi::OsStr) -> Result<PathBuf, String> {
    let _session = mf::Session::start()?;
    let [parts, whole] = WORKING.map(|n| folder.join(n));
    let begins = clip.begins();
    let mut file = std::io::BufWriter::new(std::fs::File::create(&parts).map_err(|e| e.to_string())?);
    let sound = clip.write(&mut file).and_then(|s| file.into_inner().map(|_| s).map_err(|e| e.into_error())).map_err(|e| e.to_string())?;
    mf::remux_from(&parts, &whole, begins, &sound)?;
    // Nothing about this PC or the time in the file.
    crate::mp4meta::clean_file(&whole)?;
    let name = name.to_string_lossy();
    let mut to = folder.join(format!("{name}.mp4"));
    let mut n = 1;
    while to.exists() {
        to = folder.join(format!("{name} ({n}).mp4"));
        n += 1;
    }
    std::fs::rename(&whole, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], inner: &[&[u8]]) -> Vec<u8> {
        let inner = inner.concat();
        [&(inner.len() as u32 + 8).to_be_bytes()[..], kind, &inner].concat()
    }

    fn words(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    /// A head for pictures that last a second, with 90 000 units in one.
    fn head() -> Vec<u8> {
        let trak = boxed(b"trak", &[&boxed(b"mdia", &[&boxed(b"mdhd", &[&words(&[0, 0, 0, 90_000, 0, 0])])])]);
        let mvex = boxed(b"mvex", &[&boxed(b"trex", &[&words(&[0, 1, 1, 90_000, 0, 0])])]);
        [boxed(b"ftyp", &[b"mp42"]), boxed(b"moov", &[&trak, &mvex])].concat()
    }

    /// One second of one picture, from second `n`, at `at` in the file, with `size` bytes in it.
    fn part(n: u32, key: bool, at: u64, size: usize) -> Vec<u8> {
        // (As Windows' writer does it: where the pictures are in the file, and nothing on top.)
        let made = |place: u64| {
            let tfhd = [&words(&[1, 1])[..], &place.to_be_bytes()].concat();
            let trun = words(&[0x1 | 0x4 | 0x200, 1, 0, if key { 0x200_0000 } else { 0x101_0000 }, size as u32]);
            boxed(b"moof", &[&boxed(b"mfhd", &[&words(&[0, n])]), &boxed(b"traf", &[&boxed(b"tfhd", &[&tfhd]), &boxed(b"trun", &[&trun])])])
        };
        [made(at + made(0).len() as u64 + 8), boxed(b"mdat", &[&vec![n as u8; size]])].concat()
    }

    /// `n` seconds of made-up parts, a key picture in every second one, written in small pieces.
    fn filled(seconds: u32, most: usize, n: u32, size: usize) -> Shelf {
        let mut s = Shelf::new(seconds, most);
        let mut at = 0u64;
        let mut put = |s: &mut Shelf, d: Vec<u8>| {
            at += d.len() as u64;
            d.chunks(77).for_each(|c| s.write(c));
            at
        };
        let mut next = put(&mut s, head());
        for i in 0..n {
            next = put(&mut s, part(i, i % 2 == 0, next, size));
        }
        s
    }

    /// Replay hears the chosen microphone only with its tick, and choosing one never adds the tick.
    #[test]
    fn a_plan_follows_the_settings() {
        let mut s = Settings { record_mic: "Mine".into(), mic_volume: 50, record_fps: 60, video_quality: 2, ..Default::default() };
        assert_eq!(Plan::of(&s), None);
        s.replay = true;
        let plan = Plan::of(&s).unwrap();
        assert_eq!((plan.seconds, plan.fps, plan.mic), (30, 60, None));
        s.replay_mic = true;
        assert_eq!(Plan::of(&s).unwrap().mic, Some(("Mine".into(), 0.5)));
        // "None": no microphone, also with the tick still saved.
        s.record_mic.clear();
        assert_eq!(Plan::of(&s).unwrap().mic, None);
        s.set_record_mic(crate::settings::DEFAULT_MIC.into());
        assert_eq!((s.replay_mic, Plan::of(&s).unwrap().mic), (false, None));
        s.replay_mic = true;
        assert_eq!(Plan::of(&s).unwrap().mic, Some((String::new(), 0.5)));
        s.set_record_mic("Mine".into());
        assert!(s.replay_mic, "another microphone keeps the tick");
        s.set_record_mic(String::new());
        assert!(!s.replay_mic);
        s.replay_seconds = 36_000;
        assert_eq!(Plan::of(&s).unwrap().seconds, 60);
    }

    /// What a crash left goes, wherever a clip can be, and nothing else.
    #[test]
    fn a_crash_leaves_no_clip() {
        let root = folder();
        let month = root.join("26").join("11");
        std::fs::create_dir_all(&month).unwrap();
        for f in [&root, &month] {
            for name in [WORKING[0], WORKING[1], "mine.mp4"] {
                std::fs::write(f.join(name), "x").unwrap();
            }
        }
        clean_up(&Settings { screenshots_folder: root.display().to_string(), subfolder_pattern: r"%y\%mo".into(), ..Default::default() });
        assert_eq!((files(&root), files(&month)), (vec!["26".to_string(), "mine.mp4".into()], vec!["mine.mp4".to_string()]));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn keeps_the_asked_length_from_a_key_picture() {
        let s = filled(10, 1 << 20, 100, 500);
        assert_eq!(s.fault, None);
        let c = s.clip(i64::MAX).unwrap();
        assert_eq!((c.key, c.begins(), c.length()), (90 * SECOND, 0, 10 * SECOND));
    }

    #[test]
    fn the_byte_limit_wins() {
        for n in [5, 50, 200] {
            let s = filled(1000, 20_000, n, 3000);
            assert_eq!(s.fault, None);
            assert!(s.used() <= 20_000, "{} bytes after {n}", s.used());
            assert!(s.clip(i64::MAX).unwrap().parts[0].key.is_some());
        }
        // What a save still holds counts too, but the newest seconds stay beside it for a while.
        let mut s = filled(1000, 20_000, 10, 3000);
        let held = s.clip(i64::MAX).unwrap();
        let kept = held.parts.iter().map(|p| p.bytes.len()).sum::<usize>();
        for i in 10..30 {
            s.at = s.len();
            let p = part(i, true, s.len(), 3000);
            s.write(&p);
            assert!(s.used() <= 25_000 || s.parts.len() <= 1, "{} bytes", s.used());
            if i == 10 {
                // (One key picture's two parts made room.)
                assert!(s.parts.len() + 1 >= held.parts.len(), "{} parts left of {}, {} bytes used", s.parts.len(), held.parts.len(), s.used());
            }
        }
        assert!(s.used() >= kept);
        drop(held);
        let p = part(30, true, s.len(), 3000);
        s.write(&p);
        assert!(s.used() <= 20_000);
        // A part without an end doesn't grow for ever.
        let mut s = filled(10, 20_000, 1, 100);
        for _ in 0..100 {
            s.write(&[&u32::MAX.to_be_bytes()[..], b"mdat", &[0; 1000]].concat());
        }
        assert!(s.fault.is_some() && s.used() <= 21_000);
    }

    #[test]
    fn a_clip_starts_at_zero_and_says_where_its_pictures_are() {
        let s = filled(10, 1 << 20, 50, 500);
        let mut file = Vec::new();
        s.clip(i64::MAX).unwrap().write(&mut file).unwrap();
        let (mut at, mut second) = (0, 0);
        for (kind, inner) in boxes(&file) {
            if kind == b"moof" {
                let traf = inside(inner, b"traf").unwrap();
                assert_eq!(u64_at(inside(traf, b"tfdt").unwrap(), 4), Some(second * 90_000));
                // The bytes it points to are its own.
                let from = u64_at(inside(traf, b"tfhd").unwrap(), 8).unwrap() + u64::from(u32_at(inside(traf, b"trun").unwrap(), 8).unwrap());
                assert_eq!(file[from as usize..][..500], [40 + second as u8; 500]);
                assert_eq!(from, at + inner.len() as u64 + 16);
                second += 1;
            }
            at += inner.len() as u64 + 8;
        }
        assert_eq!(second, 10);
    }

    /// The sound of a clip is that of its pictures, and old sound goes with old parts.
    #[test]
    fn sound_belongs_to_its_pictures() {
        let mut s = Shelf::new(10, 1 << 27);
        s.write(&head());
        for i in 0..100u32 {
            // (Sound is ahead of the pictures, which come out of the encoder later.)
            let second: Vec<i16> = (0..96_000).map(|n| if n < 2 { i as i16 } else { -1 }).collect();
            s.sound(&second);
            if i > 0 {
                let p = part(i - 1, i % 2 == 1, s.len(), 10);
                s.write(&p);
            }
        }
        let c = s.clip(i64::MAX).unwrap();
        assert_eq!((c.key / SECOND, c.sound.len(), c.sound[0]), (88, 11 * 96_000, 88));
        assert_eq!(s.sound.len(), 12 * 96_000);
        // Without any part it doesn't grow for ever either.
        let mut s = Shelf::new(10, 1 << 27);
        (0..100).for_each(|_| s.sound(&[0; 96_000]));
        assert_eq!(s.sound.len(), 14 * 96_000);
    }

    /// The times of the pictures count, not the sum of the lengths the writer rounded.
    #[test]
    fn rounding_does_not_add_up() {
        let mut s = Shelf::new(10, 1 << 20);
        s.write(&head());
        for i in 0..5000u32 {
            s.picture(i64::from(i) * (SECOND + 80));
            let p = part(i, true, s.len(), 10);
            s.write(&p);
        }
        assert_eq!(s.clip(i64::MAX).unwrap().parts.last().unwrap().key, Some(4999 * (SECOND + 80)));
        assert!(s.times.is_empty());
    }

    #[test]
    fn a_change_to_a_finished_part_is_seen() {
        let mut s = filled(10, 1 << 20, 5, 500);
        s.at = 4;
        s.write(b"head");
        assert_eq!(s.fault, None, "the head may change");
        s.at = s.base - 10;
        s.write(b"late");
        assert!(s.fault.is_some() && s.clip(i64::MAX).is_err());
    }

    /// The whole way in small: pictures through Windows' encoder into memory, the oldest dropped, and
    /// a normal MP4 from the rest, with its sound.
    #[test]
    fn a_clip_plays() {
        let (w, h, fps) = (320u32, 240u32, 30i64);
        let _s = mf::Session::start().unwrap();
        let shelf = Arc::new(Mutex::new(Shelf::new(2, 50 << 20)));
        let file = stream(shelf.clone());
        let Some((device, mgr)) = mf::gpu_manager() else { return };
        let wr = mf::Writer::with_device(mf::Target::Parts(&file), w, h, fps as u32, 4000, device, mgr, 0).unwrap();
        for i in 0..8 * fps {
            // (Not quite even, as real ones are.)
            let at = |i: i64| i * SECOND / fps + i % 7 * 1111;
            if i % fps == 0 {
                assert!(wr.key_picture());
            }
            let mut s = shelf.lock().unwrap();
            s.picture(at(i));
            s.sound(&vec![1000; 96_000 / fps as usize]);
            drop(s);
            wr.write(&vec![(i % fps * 8) as u8; (w * h * 4) as usize], at(i), at(i + 1) - at(i)).unwrap();
        }
        wr.finish().unwrap();
        let clip = shelf.lock().unwrap().clip(i64::MAX).unwrap();
        let (key, begin, length, bytes) = (clip.key, clip.begins(), clip.length(), clip.bytes());
        assert!((2 * SECOND..=4 * SECOND).contains(&length), "{length}");
        let dir = std::env::temp_dir().join(format!("sharecrab-clip-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, out) = (dir.join("parts.mp4"), dir.join("clip.mp4"));
        let sound = clip.write(&mut std::fs::File::create(&raw).unwrap()).unwrap();
        println!("begins {begin}, lasts {length}, {bytes} bytes");
        let made = mf::remux_from(&raw, &out, begin, &sound).unwrap();
        assert!((made - length).abs() < 100_000, "{made} for {length}");
        let (mut greys, mut heard) = (Vec::new(), 0);
        mf::play_for(&Default::default(), &out, 0.0, |t, o| {
            match o {
                crate::playback::Output::Picture { bgra, .. } => greys.push((t, bgra[4000])),
                crate::playback::Output::Sound(a) => heard += a.samples.len() / 2,
                _ => {}
            }
            true
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(greys[0].0 < 0.001, "{:?}", greys[0]);
        // Each picture is there at its own time.
        for (t, grey) in &greys {
            let i = ((key as f64 / 1e7 + t) * fps as f64 + 0.01) as i64;
            assert!((i % fps * 8 - i64::from(*grey)).abs() < 5, "picture {i} at {t}: {grey}");
        }
        assert_eq!(greys.len() as i64, (length * fps + SECOND / 2) / SECOND);
        assert!((heard as i64 - units(length, RATE) as i64).abs() < 3000, "{heard} frames of sound");
    }

    /// The proof that Windows' writer can be used this way, in real time with made-up pictures and
    /// sound: still for 25 s (2 pictures a second), moving for 20 s, still again. Each whole second
    /// has a flash and a tone (cargo test -- --ignored --nocapture windows_writes_parts).
    #[test]
    #[ignore = "takes a minute"]
    fn windows_writes_parts() {
        let (w, h, fps, kbps) = (2560u32, 1600u32, 60u32, 34_400u32);
        let _s = mf::Session::start().unwrap();
        let shelf = Arc::new(Mutex::new(Shelf::new(30, most_bytes(30, kbps))));
        let file = stream(shelf.clone());
        let (device, mgr) = mf::gpu_manager().expect("a graphics card");
        let wr = mf::Writer::with_device(mf::Target::Parts(&file), w, h, fps, kbps, device, mgr, 0).unwrap();
        println!("encoder: {}", wr.encoder_name());
        let row = w as usize * 4;
        let mut seed = 1u32;
        let noise: Vec<u8> = (0..row * (h as usize + 512) / 16)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(seed >> 24) as u8 / 2; 16]
            })
            .collect();
        let began = Instant::now();
        let (mut frame, mut sound, mut key, mut keys) = (0i64, 0u64, 0i64, 0);
        let mut arrived: Vec<(f64, i64, Option<i64>, usize)> = Vec::new();
        let mut most = 0;
        while frame < 60 * i64::from(fps) {
            let second = frame / i64::from(fps);
            let moving = (25..45).contains(&second);
            let step = if moving { 1 } else { i64::from(fps) / 2 };
            let t = frame * SECOND / i64::from(fps);
            std::thread::sleep(Duration::from_nanos(t as u64 * 100).saturating_sub(began.elapsed()));
            let from = if moving { (frame as usize * 3) % 512 } else { 0 } * row;
            let mut px = noise[from..from + row * h as usize].to_vec();
            if frame % i64::from(fps) < 6 {
                px[..row * 200].fill(255);
            }
            if t >= key {
                keys += i32::from(wr.key_picture());
                key = t + 2 * SECOND;
            }
            shelf.lock().unwrap().picture(t);
            wr.write(&px, t, step * SECOND / i64::from(fps)).unwrap();
            frame += step;
            // Sound up to the next picture, in pieces of 10 ms.
            while sound * 60 < frame as u64 * 48_000 {
                let tone: Vec<i16> = (sound..sound + 480)
                    .flat_map(|i| [if i % 48_000 < 4800 { ((i as f32 * 0.13).sin() * 12_000.0) as i16 } else { 0 }; 2])
                    .collect();
                shelf.lock().unwrap().sound(&tone);
                sound += 480;
            }
            let s = shelf.lock().unwrap();
            assert_eq!(s.fault, None);
            most = most.max(s.used());
            for p in &s.parts {
                if arrived.last().is_none_or(|l| p.end > l.1) {
                    arrived.push((began.elapsed().as_secs_f64(), p.end, p.key, p.bytes.len()));
                }
            }
        }
        println!("{keys} key pictures asked for; most in memory {most} bytes");
        let late = arrived.iter().map(|p| p.0 - p.1 as f64 / 1e7).fold(0.0, f64::max);
        println!("{} parts, the slowest {late:.2} s after its last picture, the biggest {} bytes", arrived.len(), arrived.iter().map(|p| p.3).max().unwrap());
        let keyed: Vec<f64> = arrived.iter().filter_map(|p| Some(p.2? as f64 / 1e7)).collect();
        println!("key pictures {keyed:.2?}");
        assert!(keyed.windows(2).all(|k| k[1] - k[0] <= 2.02), "a key picture is missing");
        let clip = {
            let s = shelf.lock().unwrap();
            println!("head {} bytes, {:?}", s.head.len(), s.track);
            let back: Vec<_> = s.log.windows(2).filter(|w| w[1].0 != w[0].0 + w[0].1 as u64).map(|w| w[1]).collect();
            println!("{} writes, {} of them not after the one before; the first of those: {:?}", s.log.len(), back.len(), &back[..back.len().min(12)]);
            s.clip(i64::MAX).unwrap()
        };
        let (begin, length) = (clip.begins(), clip.length());
        wr.finish().unwrap();
        println!("after the end: {:?}", shelf.lock().unwrap().fault);

        let dir = std::env::temp_dir().join(format!("sharecrab-parts-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, out) = (dir.join("parts.mp4"), dir.join("clip.mp4"));
        let sound = clip.write(&mut std::fs::File::create(&raw).unwrap()).unwrap();
        let made = mf::remux_from(&raw, &out, begin, &sound).unwrap();
        println!("clip {:.2} s, as a normal MP4 {:.2} s, {} bytes", length as f64 / 1e7, made as f64 / 1e7, std::fs::metadata(&out).unwrap().len());
        let s = watch(&out);
        let _ = std::fs::remove_dir_all(&dir);
        println!("{s:.3?}");
        assert!((30.0..33.0).contains(&(length as f64 / 1e7)));
        assert!(s.first < 0.02);
        assert!(s.flashes.len() >= 29 && s.apart < 0.04);
    }

    /// A made-up PC: its screen and its sound have a flash and a tone in the first 0.1 s of each
    /// second of the kept time.
    #[derive(Clone, Default)]
    struct Fake(Arc<Knobs>);

    struct Knobs {
        screen: Mutex<(Rect, String)>,
        still: AtomicBool,
        locked: AtomicBool,
        /// The screen can't be read.
        dark: AtomicBool,
        /// After a lock or that it has to be opened again.
        gone: AtomicBool,
        /// A new output can be opened, the old one can't.
        replaced: AtomicBool,
        broken: AtomicBool,
        /// The microphone is gone.
        unplugged: AtomicBool,
        opened: AtomicUsize,
        listening: Arc<AtomicUsize>,
        clock: Mutex<Option<Arc<RecClock>>>,
    }

    impl Default for Knobs {
        fn default() -> Self {
            Knobs {
                screen: Mutex::new((Rect { x: 0, y: 0, w: 640, h: 360 }, "1".into())),
                still: false.into(),
                locked: false.into(),
                dark: false.into(),
                gone: false.into(),
                replaced: false.into(),
                broken: false.into(),
                unplugged: false.into(),
                opened: 0.into(),
                listening: Default::default(),
                clock: Mutex::new(None),
            }
        }
    }

    struct FakeEyes {
        knobs: Arc<Knobs>,
        device: ID3D11Device,
        painter: crate::gpu::Painter,
        picture: ID3D11Texture2D,
        size: (u32, u32),
        _trim: mf::Trim,
    }

    struct FakeEars(Arc<AtomicBool>, Option<JoinHandle<()>>);

    impl Drop for FakeEars {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            let _ = self.1.take().unwrap().join();
        }
    }

    impl World for Fake {
        fn screen(&self) -> Option<(Rect, String)> {
            Some(open(&self.0.screen).clone())
        }
        fn locked(&self) -> bool {
            let locked = self.0.locked.load(Ordering::SeqCst);
            self.0.gone.fetch_or(locked, Ordering::SeqCst);
            locked
        }
        fn open(&self, area: Rect, _plan: &Plan) -> Result<Box<dyn Eyes>, String> {
            if self.0.broken.load(Ordering::SeqCst) {
                return Err("no graphics card".into());
            }
            if self.0.dark.load(Ordering::SeqCst) && !self.0.replaced.load(Ordering::SeqCst) {
                return Err("dark".into());
            }
            self.0.opened.fetch_add(1, Ordering::SeqCst);
            self.0.gone.store(false, Ordering::SeqCst);
            let (device, _) = mf::gpu_manager().ok_or("no graphics card")?;
            let painter = crate::gpu::Painter::new(&device)?;
            let size = (area.w as u32, area.h as u32);
            let picture = painter.picture_texture(size.0, size.1).unwrap();
            Ok(Box::new(FakeEyes { knobs: self.0.clone(), _trim: mf::Trim(device.clone()), device, painter, picture, size }))
        }
        fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any> {
            *open(&self.0.clock) = Some(clock.clone());
            let stop = Arc::new(AtomicBool::new(false));
            let (stop2, listening, mic, knobs) = (stop.clone(), self.0.listening.clone(), plan.mic.is_some(), self.0.clone());
            listening.fetch_add(1, Ordering::SeqCst);
            let job = move || {
                let mut at = units(clock.ticks(), RATE);
                while !stop2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                    let now = units(clock.ticks(), RATE);
                    if now > at && !clock.paused() {
                        let samples = (at..now).flat_map(|i| [if i % 48_000 < 4800 { (i as f32 * 0.1).sin() * 10_000.0 } else { 0.0 } as i16; 2]).collect();
                        let _ = tx.send(Chunk { track: 0, start: at, samples });
                        // The microphone hears a quiet hum all the time.
                        if mic && !knobs.unplugged.load(Ordering::SeqCst) {
                            let samples = (at..now).flat_map(|i| [((i as f32 * 0.05).sin() * 2000.0) as i16; 2]).collect();
                            let _ = tx.send(Chunk { track: 1, start: at, samples });
                        }
                        at = now;
                    }
                }
                listening.fetch_sub(1, Ordering::SeqCst);
            };
            Box::new(FakeEars(stop, Some(std::thread::spawn(job))))
        }
    }

    impl Eyes for FakeEyes {
        fn device(&self) -> &ID3D11Device {
            &self.device
        }
        fn changed(&mut self) -> Option<bool> {
            self.knobs.gone.fetch_or(self.knobs.dark.load(Ordering::SeqCst), Ordering::SeqCst);
            (!self.knobs.gone.load(Ordering::SeqCst)).then(|| !self.knobs.still.load(Ordering::SeqCst))
        }
        fn reopen(&mut self) -> bool {
            let dark = self.knobs.dark.load(Ordering::SeqCst);
            self.knobs.gone.store(dark, Ordering::SeqCst);
            !dark
        }
        fn ready(&mut self) -> bool {
            true
        }
        fn draw(&mut self) -> Option<ID3D11Texture2D> {
            // How bright the flash is says how long after its second this picture was taken (1 step
            // for 2 ms, 255 is on the dot): a busy PC takes some late, and `watch` allows for that.
            let into = open(&self.knobs.clock).as_ref().map(|c| c.ticks() % SECOND).filter(|t| *t < SECOND / 10);
            let level = into.map_or(20, |t| 255 - (t / (SECOND / 500)) as u8);
            let (w, h) = self.size;
            self.painter.upload(&self.picture, &vec![level; (w * h * 4) as usize], w);
            let tex = self.painter.video_texture(w, h)?;
            self.painter.to_video(&self.picture, &tex, w, h).then_some(tex)
        }
    }

    fn plan(seconds: u32) -> Plan {
        Plan { seconds, fps: 60, cursor: true, highlight: false, hdr: Default::default(), volume: 1.0, mic: None }
    }

    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !is() {
            assert!(Instant::now() < end, "not in time: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sharecrab-replay-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// (Only one save goes at a time, and other tests save too.)
    fn save(s: &Saver, to: &Path) -> Saved {
        loop {
            match s.save_or(to, &[]) {
                Err(e) if e.contains("still being saved") => std::thread::sleep(Duration::from_millis(5)),
                saved => return saved.unwrap(),
            }
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn saves_the_last_seconds() {
        let pc = Fake::default();
        let r = Replay::on(plan(2), pc.clone()).unwrap();
        assert!(r.saver().save_or(Path::new("x.mp4"), &[]).unwrap_err().contains("nothing"));
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(5));
        let dir = folder();
        let to = dir.join("a.mp4");
        let from = Instant::now();
        let saver = r.saver();
        // While one save goes, another is turned away.
        let going = open(&SAVING);
        assert!(saver.save_or(&to, &[]).unwrap_err().contains("still being saved"));
        drop(going);
        let first = save(&saver, &to);
        println!("saved in {:.2} s", from.elapsed().as_secs_f64());
        assert_eq!((first.path.clone(), first.width, first.height), (to.clone(), 640, 360));
        let s = watch(&to);
        println!("{s:.3?}");
        assert!((1.98..5.0).contains(&s.length) && s.first < 0.001 && s.pictures as f64 > s.length * 40.0, "{s:?}");
        assert!(s.flashes.len() >= 2 && s.apart < 0.04, "{s:?}");
        // On a still screen, to the same name, and then to a full drive.
        pc.0.still.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(1));
        let from = Instant::now();
        assert_eq!(save(&r.saver(), &to).path, dir.join("a (1).mp4"));
        println!("saved a still screen in {:.2} s", from.elapsed().as_secs_f64());
        let (full, other) = (dir.join("full"), dir.join("other"));
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join("drive is full"), "").unwrap();
        assert!(r.saver().save_or(&full.join("b.mp4"), &[]).unwrap_err().contains("no room"));
        assert_eq!(r.saver().save_or(&full.join("b.mp4"), &[other.clone()]).unwrap().path, other.join("b.mp4"));
        assert_eq!(r.state(), State::On);
        // Only the clips are left.
        assert_eq!((files(&dir), files(&full), files(&other)), (vec!["a (1).mp4".into(), "a.mp4".into(), "full".into(), "other".into()], vec!["drive is full".into()], vec!["b.mp4".into()]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_locked_pc_is_not_kept() {
        let pc = Fake::default();
        let r = Replay::on(plan(15), pc.clone()).unwrap();
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(2));
        for (knob, says) in [(&pc.0.locked, "locked"), (&pc.0.dark, "can't be read")] {
            knob.store(true, Ordering::SeqCst);
            until(says, || matches!(r.state(), State::Waiting(w) if w.contains(says)));
            assert_eq!(pc.0.listening.load(Ordering::SeqCst), 0, "nothing listens");
            let at = open(&r.own.kept).as_ref().unwrap().clock.ticks();
            std::thread::sleep(Duration::from_secs(2));
            assert_eq!(open(&r.own.kept).as_ref().unwrap().clock.ticks(), at, "the time stands still");
            knob.store(false, Ordering::SeqCst);
            until("going on", || r.state() == State::On && pc.0.listening.load(Ordering::SeqCst) == 1);
            std::thread::sleep(Duration::from_secs(2));
        }
        let dir = folder();
        let s = watch(&save(&r.saver(), &dir.join("a.mp4")).path);
        println!("{s:.3?}");
        // It is one clip without the time between, and still in step.
        assert!((5.5..9.0).contains(&s.length) && s.apart < 0.04, "{s:?}");
        assert_eq!(pc.0.opened.load(Ordering::SeqCst), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The PC's sound and the microphone are one track, also after the microphone is gone.
    #[test]
    fn the_microphone_is_mixed_in() {
        let pc = Fake::default();
        let r = Replay::on(Plan { mic: Some((String::new(), 1.0)), ..plan(15) }, pc.clone()).unwrap();
        until("the start", || r.state() == State::On);
        std::thread::sleep(Duration::from_secs(3));
        pc.0.unplugged.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(3));
        let dir = folder();
        let clip = save(&r.saver(), &dir.join("a.mp4")).path;
        let s = watch(&clip);
        println!("{s:.3?}");
        assert!(s.flashes.len() >= 5 && s.apart < 0.04, "{s:?}");
        // The PC's sound is there to the end, also with the microphone gone.
        assert!(s.length - s.heard < 0.05, "{s:?}");
        // How loud it is between the tones (0.3 s to 0.8 s of each second).
        let _session = mf::Session::start().unwrap();
        let mut hum = [0i32; 6];
        mf::play_for(&Default::default(), &clip, 0.0, |t, o| {
            if let crate::playback::Output::Sound(a) = o {
                for (i, v) in a.samples.chunks(2).enumerate() {
                    let at = t + i as f64 / f64::from(RATE);
                    if let Some(h) = hum.get_mut(at as usize).filter(|_| (0.3..0.8).contains(&at.fract())) {
                        *h = (*h).max(i32::from(v[0]).abs());
                    }
                }
            }
            true
        })
        .unwrap();
        println!("{hum:?}");
        assert!(hum[..2].iter().all(|h| (1800..2300).contains(h)) && hum[4..].iter().all(|h| *h < 100), "{hum:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn starts_again_by_itself() {
        let pc = Fake::default();
        pc.0.broken.store(true, Ordering::SeqCst);
        let r = Replay::on(plan(2), pc.clone()).unwrap();
        until("the reason", || r.state() == State::Waiting("no graphics card".into()));
        pc.0.broken.store(false, Ordering::SeqCst);
        until("the start", || r.state() == State::On);
        let old = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
        open(&pc.0.screen).0 = Rect { x: 0, y: 0, w: 801, h: 600 };
        until("the new size", || open(&r.own.kept).as_ref().is_some_and(|k| k.size == (800, 600)));
        until("letting go of the old one", || old.strong_count() == 0);
        // Another main screen of the same size.
        let old = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
        open(&pc.0.screen).1 = "2".into();
        until("the new screen", || old.strong_count() == 0 && r.state() == State::On);
        // The screen's output is gone for good, and there is a new one.
        let opened = pc.0.opened.load(Ordering::SeqCst);
        pc.0.replaced.store(true, Ordering::SeqCst);
        pc.0.dark.store(true, Ordering::SeqCst);
        until("a new output", || pc.0.opened.load(Ordering::SeqCst) >= opened + 2);
    }

    #[test]
    fn nothing_is_left_after_off() {
        let pc = Fake::default();
        for i in 0..8 {
            let r = Replay::on(plan(2), pc.clone()).unwrap();
            // (Also switched off at once.)
            if i % 4 == 0 {
                continue;
            }
            until("the start", || r.state() == State::On);
            std::thread::sleep(Duration::from_millis(300));
            let shelf = Arc::downgrade(&open(&r.own.kept).as_ref().unwrap().shelf);
            drop(r);
            assert_eq!(pc.0.listening.load(Ordering::SeqCst), 0);
            until("letting go of the memory", || shelf.strong_count() == 0);
        }
    }

    /// This program's own memory in MB.
    fn memory() -> f64 {
        use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
        unsafe {
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as _, std::mem::size_of_val(&m) as u32);
            m.PrivateUsage as f64 / f64::from(1 << 20)
        }
    }

    /// Switched on and off 50 times at a big screen's size, with a save now and then: the memory
    /// doesn't grow. (cargo test -- --ignored --nocapture on_and_off)
    #[test]
    #[ignore = "takes a minute"]
    fn on_and_off_leaves_no_memory() {
        let pc = Fake::default();
        open(&pc.0.screen).0 = Rect { x: 0, y: 0, w: 2560, h: 1600 };
        let dir = folder();
        println!("{:.0} MB before", memory());
        let mut after = Vec::new();
        let times = std::env::var("REPLAY_TIMES").ok().and_then(|s| s.parse().ok()).unwrap_or(50usize).max(20);
        for i in 0..times {
            let r = Replay::on(plan(15), pc.clone()).unwrap();
            until("the start", || r.state() == State::On);
            std::thread::sleep(Duration::from_millis(400));
            if i % 5 == 4 {
                save(&r.saver(), &dir.join("a.mp4"));
            }
            drop(r);
            std::thread::sleep(Duration::from_millis(200));
            after.push(memory());
        }
        println!("after each off: {after:.0?}");
        std::fs::remove_dir_all(&dir).unwrap();
        // (It goes up and down by 10 MB, so the most of ten rounds. In 150 rounds it levelled off.)
        let most = |m: &[f64]| m.iter().copied().fold(0.0, f64::max);
        assert!(most(&after[times - 10..]) - most(&after[10..20]) < 10.0 && most(&after) < 100.0);
    }

    /// The real screen and the PC's sound, for a minute (or REPLAY_SECONDS), with the memory used.
    /// (cargo test -- --ignored --nocapture keeps_the_real_screen)
    #[test]
    #[ignore = "records the real screen"]
    fn keeps_the_real_screen() {
        let seconds = std::env::var("REPLAY_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        println!("main screen {:?}, locked {}, {:.0} MB before", Pc::default().screen(), Pc::default().locked(), memory());
        let r = Replay::start(plan(30)).unwrap();
        for i in 0..seconds {
            std::thread::sleep(Duration::from_secs(1));
            if i % 10 == 9 {
                let kept = open(&r.own.kept).as_ref().map(|k| open(&k.shelf).used() as f64 / f64::from(1 << 20));
                println!("{} s: {:?}, {kept:.0?} MB kept, {:.0} MB in all", i + 1, r.state(), memory());
            }
        }
        let dir = folder();
        let saved = r.saver().save(&dir.join("real.mp4")).unwrap();
        println!("{saved:?}");
        drop(r);
        std::thread::sleep(Duration::from_secs(2));
        println!("{:.0} MB after", memory());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What a clip shows: its flashes and tones, and how far they're apart at most.
    #[derive(Debug)]
    struct Seen {
        length: f64,
        pictures: usize,
        first: f64,
        flashes: Vec<f64>,
        tones: Vec<f64>,
        apart: f64,
        /// Where the sound ends.
        heard: f64,
    }

    fn watch(clip: &Path) -> Seen {
        let mut s = Seen { length: 0.0, pictures: 0, first: 9.0, flashes: Vec::new(), tones: Vec::new(), apart: 0.0, heard: 0.0 };
        let _session = mf::Session::start().unwrap();
        s.length = mf::duration(clip).unwrap() as f64 / 1e7;
        let (mut lit, mut quiet, mut late) = (false, 0usize, Vec::new());
        mf::play_for(&Default::default(), clip, 0.0, |t, o| {
            match o {
                crate::playback::Output::Picture { width, bgra, .. } => {
                    s.pictures += 1;
                    s.first = s.first.min(t);
                    let level = bgra[(width as usize * 100 + 500) * 4];
                    let now = level > 200;
                    if now && !lit {
                        s.flashes.push(t);
                        late.push(f64::from(255 - level) * 0.002);
                    }
                    lit = now;
                }
                crate::playback::Output::Sound(a) => {
                    s.heard = s.heard.max(t + (a.samples.len() / 2) as f64 / f64::from(RATE));
                    for (i, v) in a.samples.chunks(2).enumerate() {
                        if v[0].unsigned_abs() > 3000 {
                            if quiet > 24_000 {
                                s.tones.push(t + i as f64 / f64::from(RATE));
                            }
                            quiet = 0;
                        } else {
                            quiet += 1;
                        }
                    }
                }
                _ => {}
            }
            true
        })
        .unwrap();
        // (A flash or a tone the clip begins with has nothing before it.)
        let off = |(f, late): (&f64, &f64)| s.tones.iter().map(|t| (t + late - f).abs()).fold(9.0, f64::min);
        s.apart = s.flashes.iter().zip(&late).filter(|(f, _)| **f > 0.6).map(off).fold(0.0, f64::max);
        s
    }
}
