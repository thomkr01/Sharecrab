//! The endless file that Windows' writer for MP4 files in parts makes, cut into its parts as it comes.
//!
//! Such a file is a head (what the video is like) and then parts, each with its own pictures. The
//! writer only ever adds to the end, and its parts don't say when they are: that's counted here and
//! written into a clip.

use super::{open, units, Part, Shelf, SECOND};
use crate::mp4meta::{boxes, inside};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex};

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

/// `n` of `per` units a second as 100 ns, to the nearest one.
fn ticks(n: u64, per: u32) -> i64 {
    ((n as i128 * SECOND as i128 + per as i128 / 2) / per as i128) as i64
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

/// What Windows' writer writes: its finished parts go to the shelf.
pub struct Endless {
    shelf: Arc<Mutex<Shelf>>,
    track: Track,
    /// How long the head is.
    head: usize,
    /// What came after the last finished part, and where that begins.
    open: Vec<u8>,
    base: u64,
    /// Where the writer is.
    pub at: u64,
    /// When the pictures on their way through the writer are (100 ns). It rounds how long each one
    /// lasts, which would add up over hours.
    times: VecDeque<i64>,
    /// Each write: its place, its size, and where the open part began.
    #[cfg(test)]
    pub log: Vec<(u64, usize, u64)>,
}

impl Endless {
    pub fn new(shelf: Arc<Mutex<Shelf>>) -> Endless {
        Endless {
            shelf,
            track: Track::default(),
            head: 0,
            open: Vec::new(),
            base: 0,
            at: 0,
            times: VecDeque::new(),
            #[cfg(test)]
            log: Vec::new(),
        }
    }

    /// A picture for this time goes to the writer now.
    pub fn picture(&mut self, time: i64) {
        self.times.push_back(time);
    }

    pub fn len(&self) -> u64 {
        self.base + self.open.len() as u64
    }

    pub fn write(&mut self, d: &[u8]) {
        let shelf = self.shelf.clone();
        let mut shelf = open(&shelf);
        if shelf.fault.is_some() {
            return;
        }
        #[cfg(test)]
        self.log.push((self.at, d.len(), self.base));
        let end = self.at + d.len() as u64;
        if self.at < self.base {
            // (At its end the writer puts the length into the head: no part needs that.)
            if end > self.head as u64 {
                shelf.fault = Some(format!("the writer changed a finished part (at {}, {} bytes, open from {})", self.at, d.len(), self.base));
            }
        } else {
            let from = (self.at - self.base) as usize;
            // A writer that jumps far ahead, or never ends a part, can't fill the memory either.
            if from + d.len() > shelf.most {
                shelf.fault = Some("a part is bigger than what may be kept".into());
                self.open = Vec::new();
                shelf.beside = 0;
                return;
            }
            if self.open.len() < from + d.len() {
                self.open.resize(from + d.len(), 0);
            }
            self.open[from..from + d.len()].copy_from_slice(d);
        }
        self.at = end;
        while shelf.fault.is_none() && self.cut(&mut shelf) {}
        shelf.beside = self.open.len();
        shelf.drop_old();
    }

    /// Move the first finished part out of `open`: its pictures are all there. (The head is
    /// finished once a part begins.)
    fn cut(&mut self, shelf: &mut Shelf) -> bool {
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
        let base = self.base;
        self.base += end as u64;
        let Some(moof) = moof else {
            match track(&bytes) {
                Some(t) => self.track = t,
                None => shelf.fault = Some("the writer's file has no head that can be read".into()),
            }
            self.head = end;
            shelf.head = bytes;
            return true;
        };
        let clock = self.track.clock;
        let Some((count, length, key)) = pictures(&bytes[moof], self.track).filter(|_| clock > 0) else {
            shelf.fault = Some("a part can't be read".into());
            return false;
        };
        // Its place in the endless file means nothing in a clip.
        if let Some(place) = place(&bytes) {
            let was = u64_at(&bytes, place.start).unwrap_or(0);
            bytes[place].copy_from_slice(&was.wrapping_sub(base).to_be_bytes());
        }
        let start = self.times.front().copied().unwrap_or(shelf.until());
        self.times.drain(..self.times.len().min(count));
        shelf.beside = self.open.len();
        shelf.add(bytes, start, start + ticks(length, clock), key.map(|k| start + ticks(k, clock)));
        true
    }
}

/// Where a part says where its pictures are, when it counts that from the file's start.
fn place(part: &[u8]) -> Option<Range<usize>> {
    let tfhd = inside(inside(inside(part, b"moof")?, b"traf")?, b"tfhd")?;
    let at = tfhd.as_ptr() as usize - part.as_ptr() as usize + 8;
    (u32_at(tfhd, 0)? & 1 != 0 && tfhd.len() >= 16).then_some(at..at + 8)
}

/// Write the parts of a clip as a file of their own, after its head, and let go of each one once it's written.
pub fn write(head: &[u8], parts: Vec<Part>, out: &mut impl std::io::Write) -> std::io::Result<()> {
    out.write_all(head)?;
    let mut at = head.len() as u64;
    let clock = track(head).map_or(0, |t| t.clock).max(1);
    let zero = parts.first().map_or(0, |p| p.start);
    for p in parts {
        let (moof, rest) = p.data.split_at((u32_at(&p.data, 0).unwrap_or(0) as usize).min(p.data.len()));
        let start = units(p.start - zero, clock);
        // How much longer it gets is known once it's made.
        let longer = placed(moof, 0, 0, start).len() as i64 - moof.len() as i64;
        let moof = placed(moof, at as i64 + longer, longer, start);
        out.write_all(&moof)?;
        out.write_all(rest)?;
        at += (moof.len() + rest.len()) as u64;
    }
    Ok(())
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

    fn endless(seconds: u32, most: usize) -> Endless {
        Endless::new(Arc::new(Mutex::new(Shelf::new((640, 360), seconds, most))))
    }

    /// `n` seconds of made-up parts, a key picture in every second one, written in small pieces.
    pub fn filled(seconds: u32, most: usize, n: u32, size: usize) -> Endless {
        let mut s = endless(seconds, most);
        let mut at = 0u64;
        let mut put = |s: &mut Endless, d: Vec<u8>| {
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
        assert_eq!(open(&s.shelf).fault, None);
        let c = open(&s.shelf).clip(i64::MAX).unwrap();
        assert_eq!((c.key, c.begins(), c.length()), (90 * SECOND, 0, 10 * SECOND));
    }

    #[test]
    fn the_byte_limit_wins() {
        for n in [5, 50, 200] {
            let s = filled(1000, 20_000, n, 3000);
            assert_eq!(open(&s.shelf).fault, None);
            assert!(open(&s.shelf).used() <= 20_000, "{} bytes after {n}", open(&s.shelf).used());
            assert!(open(&s.shelf).clip(i64::MAX).unwrap().parts[0].key.is_some());
        }
        // What a save still holds counts too, but the newest seconds stay beside it for a while.
        let mut s = filled(1000, 20_000, 10, 3000);
        let held = open(&s.shelf).clip(i64::MAX).unwrap();
        let kept = held.parts.iter().map(|p| p.data.len()).sum::<usize>();
        for i in 10..30 {
            s.at = s.len();
            let p = part(i, true, s.len(), 3000);
            s.write(&p);
            assert!(open(&s.shelf).used() <= 25_000 || open(&s.shelf).parts.len() <= 1, "{} bytes", open(&s.shelf).used());
            if i == 10 {
                // (One key picture's two parts made room.)
                assert!(open(&s.shelf).parts.len() + 1 >= held.parts.len(), "{} parts left of {}, {} bytes used", open(&s.shelf).parts.len(), held.parts.len(), open(&s.shelf).used());
            }
        }
        assert!(open(&s.shelf).used() >= kept);
        drop(held);
        let p = part(30, true, s.len(), 3000);
        s.write(&p);
        assert!(open(&s.shelf).used() <= 20_000);
        // A part without an end doesn't grow for ever.
        let mut s = filled(10, 20_000, 1, 100);
        for _ in 0..100 {
            s.write(&[&u32::MAX.to_be_bytes()[..], b"mdat", &[0; 1000]].concat());
        }
        assert!(open(&s.shelf).fault.is_some() && open(&s.shelf).used() <= 21_000);
    }

    #[test]
    fn a_clip_starts_at_zero_and_says_where_its_pictures_are() {
        let s = filled(10, 1 << 20, 50, 500);
        let mut file = Vec::new();
        let clip = open(&s.shelf).clip(i64::MAX).unwrap();
        write(&clip.head, clip.parts, &mut file).unwrap();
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
        let mut s = endless(10, 1 << 27);
        s.write(&head());
        for i in 0..100u32 {
            // (Sound is ahead of the pictures, which come out of the encoder later.)
            let second: Vec<i16> = (0..96_000).map(|n| if n < 2 { i as i16 } else { -1 }).collect();
            open(&s.shelf).sound(&second);
            if i > 0 {
                let p = part(i - 1, i % 2 == 1, s.len(), 10);
                s.write(&p);
            }
        }
        let c = open(&s.shelf).clip(i64::MAX).unwrap();
        assert_eq!((c.key / SECOND, c.sound.len(), c.sound[0]), (88, 11 * 96_000, 88));
        assert_eq!(open(&s.shelf).sound.len(), 12 * 96_000);
        // Without any part it doesn't grow for ever either.
        let s = endless(10, 1 << 27);
        (0..100).for_each(|_| open(&s.shelf).sound(&[0; 96_000]));
        assert_eq!(open(&s.shelf).sound.len(), 14 * 96_000);
    }

    /// The times of the pictures count, not the sum of the lengths the writer rounded.
    #[test]
    fn rounding_does_not_add_up() {
        let mut s = endless(10, 1 << 20);
        s.write(&head());
        for i in 0..5000u32 {
            s.picture(i64::from(i) * (SECOND + 80));
            let p = part(i, true, s.len(), 10);
            s.write(&p);
        }
        assert_eq!(open(&s.shelf).clip(i64::MAX).unwrap().parts.last().unwrap().key, Some(4999 * (SECOND + 80)));
        assert!(s.times.is_empty());
    }

    #[test]
    fn a_change_to_a_finished_part_is_seen() {
        let mut s = filled(10, 1 << 20, 5, 500);
        s.at = 4;
        s.write(b"head");
        assert_eq!(open(&s.shelf).fault, None, "the head may change");
        s.at = s.base - 10;
        s.write(b"late");
        assert!(open(&s.shelf).fault.is_some() && open(&s.shelf).clip(i64::MAX).is_err());
    }
}
