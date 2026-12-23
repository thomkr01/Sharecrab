//! Replay: the last seconds of the screen, kept in memory as finished video.
//!
//! Windows' writer for MP4 files in parts writes into a stream of ours instead of a file. Such a
//! file is a head (what the video is like) and then parts, each with its own pictures,
//! so the oldest parts can go while new ones come. The writer only ever adds to the end, and its
//! parts don't say when they are: that's counted here and written into a clip. Nothing is on the disk until a clip is saved.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{implement, Ref, Result as WinResult, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Media::MediaFoundation::*;

use crate::audio::RATE;
use crate::mp4meta::{boxes, inside};

/// 100 ns units in a second.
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

    /// Bytes in memory: the parts kept, those a save holds, the one being written, and the sound.
    pub fn used(&self) -> usize {
        self.used.load(Ordering::SeqCst) + self.open.len() + self.head.len() + self.sound.len() * 2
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
    /// fit: then whatever the length. Sound from before the first part goes too.
    fn drop_old(&mut self) {
        while let Some(last) = self.parts.back() {
            let second = self.parts.iter().enumerate().skip(1).find_map(|(i, p)| Some((i, p.key?)));
            let enough = second.is_some_and(|(_, key)| last.end - key >= self.length);
            if !enough && self.used() <= self.most {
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

    /// Everything a clip of now needs. The parts are shared, not copied.
    pub fn clip(&self) -> Result<Clip, String> {
        if let Some(why) = &self.fault {
            return Err(why.clone());
        }
        let parts: Vec<_> = self.parts.iter().skip_while(|p| p.key.is_none()).cloned().collect();
        let Some(key) = parts.first().and_then(|p| p.key) else { return Err("there is nothing to save yet".into()) };
        let end = self.until();
        let at = |t: i64| (units(t, RATE).saturating_sub(self.sound_at) as usize * 2).min(self.sound.len());
        Ok(Clip { head: self.head.clone(), clock: self.track.clock, key, end, sound: self.sound.range(at(key)..at(end)).copied().collect(), parts })
    }
}

/// The parts of one clip.
pub struct Clip {
    head: Vec<u8>,
    clock: u32,
    parts: Vec<Arc<Part>>,
    /// 100 ns: where it begins and ends. What's before the first key picture can't be shown.
    key: i64,
    end: i64,
    /// Its sound, from `key` on.
    pub sound: Vec<i16>,
}

impl Clip {
    /// 100 ns.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rec_native::mf;
    use std::time::{Duration, Instant};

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

    #[test]
    fn keeps_the_asked_length_from_a_key_picture() {
        let s = filled(10, 1 << 20, 100, 500);
        assert_eq!(s.fault, None);
        let c = s.clip().unwrap();
        assert_eq!((c.key, c.begins(), c.length()), (90 * SECOND, 0, 10 * SECOND));
    }

    #[test]
    fn the_byte_limit_wins() {
        for n in [5, 50, 200] {
            let s = filled(1000, 20_000, n, 3000);
            assert_eq!(s.fault, None);
            assert!(s.used() <= 20_000, "{} bytes after {n}", s.used());
            assert!(s.clip().unwrap().parts[0].key.is_some());
        }
        // What a save still holds counts too.
        let mut s = filled(1000, 20_000, 10, 3000);
        let held = s.clip().unwrap();
        let kept = held.parts.iter().map(|p| p.bytes.len()).sum::<usize>();
        for i in 10..30 {
            s.at = s.len();
            let p = part(i, true, s.len(), 3000);
            s.write(&p);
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
        s.clip().unwrap().write(&mut file).unwrap();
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
        let c = s.clip().unwrap();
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
        assert_eq!(s.clip().unwrap().parts.last().unwrap().key, Some(4999 * (SECOND + 80)));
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
        assert!(s.fault.is_some() && s.clip().is_err());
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
        let clip = shelf.lock().unwrap().clip().unwrap();
        let (key, begin, length, bytes) = (clip.key, clip.begins(), clip.length(), clip.bytes());
        assert!((2 * SECOND..=3 * SECOND + 100_000).contains(&length), "{length}");
        let dir = std::env::temp_dir().join(format!("sharecrab-clip-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, out) = (dir.join("parts.mp4"), dir.join("clip.mp4"));
        let sound = clip.write(&mut std::fs::File::create(&raw).unwrap()).unwrap();
        println!("begins {begin}, lasts {length}, {bytes} bytes");
        let made = mf::remux_from(&raw, &out, begin, &sound).unwrap();
        assert!((made - length).abs() < 100_000, "{made} for {length}");
        let (mut greys, mut heard) = (Vec::new(), 0);
        mf::play(&out, 0.0, |t, o| {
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
            s.clip().unwrap()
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
        let (mut flashes, mut tones, mut pictures, mut first) = (Vec::new(), Vec::new(), 0, None);
        let (mut lit, mut quiet) = (false, 0usize);
        mf::play(&out, 0.0, |t, o| {
            match o {
                crate::playback::Output::Picture { width, bgra, .. } => {
                    pictures += 1;
                    first.get_or_insert(t);
                    let now = bgra[(width as usize * 100 + 1000) * 4] > 200;
                    if now && !lit {
                        flashes.push(t);
                    }
                    lit = now;
                }
                crate::playback::Output::Sound(a) => {
                    for (i, s) in a.samples.chunks(2).enumerate() {
                        if s[0].unsigned_abs() > 3000 {
                            if quiet > 24_000 {
                                tones.push(t + i as f64 / 48_000.0);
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
        let _ = std::fs::remove_dir_all(&dir);
        println!("{pictures} pictures, the first at {first:?}; flashes {flashes:.3?}; tones {tones:.3?}");
        assert!((30.0..33.0).contains(&(length as f64 / 1e7)));
        assert!(first.unwrap() < 0.02);
        let off = |f: &f64| tones.iter().map(|t| (t - f).abs()).fold(9.0, f64::min);
        // (The first tone has no quiet before it.)
        let worst = flashes.iter().skip(1).map(off).fold(0.0, f64::max);
        println!("picture and sound are at most {:.0} ms apart", worst * 1000.0);
        assert!(flashes.len() >= 29 && worst < 0.04);
    }
}
