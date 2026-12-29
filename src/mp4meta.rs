//! Private details out of a recording's MP4, without touching its video or sound.
//!
//! Windows' writer stores the time the recording was made (in the movie, track and media
//! headers), its own version ("6.2.09200.0", in a `uuid` box) and an empty tag list (`udta`). The
//! times become zero and the other boxes become `free` (padding players skip), each in place:
//! the file keeps its size and every offset, so nothing is re-encoded and no quality is lost.

use std::path::Path;

/// Containers whose children are looked into.
const CONTAINERS: [&[u8; 4]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];

/// Clean the boxes in `d[start..end]`; returns how many were changed.
fn clean(d: &mut [u8], start: usize, end: usize, depth: u32) -> usize {
    let mut changed = 0;
    let mut i = start;
    while i + 8 <= end {
        let mut size = u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as u64;
        let mut head = 8usize;
        if size == 1 {
            if i + 16 > end {
                break;
            }
            size = u64::from_be_bytes(d[i + 8..i + 16].try_into().unwrap_or([0; 8]));
            head = 16;
        } else if size == 0 {
            size = (end - i) as u64;
        }
        let Some(box_end) = i.checked_add(size as usize).filter(|e| *e <= end && size as usize >= head) else { break };
        let kind: [u8; 4] = [d[i + 4], d[i + 5], d[i + 6], d[i + 7]];
        match &kind {
            // The writer's version, and the (empty) tag list: padding now.
            b"uuid" => {
                d[i + 4..i + 8].copy_from_slice(b"free");
                d[i + head..box_end].iter_mut().for_each(|b| *b = 0);
                changed += 1;
            }
            b"udta" if depth >= 1 => {
                d[i + 4..i + 8].copy_from_slice(b"free");
                d[i + head..box_end].iter_mut().for_each(|b| *b = 0);
                changed += 1;
            }
            // Creation and change times: version 0 has 32-bit times, version 1 64-bit.
            b"mvhd" | b"tkhd" | b"mdhd" => {
                let body = i + head;
                if body + 4 <= box_end {
                    let n = if d[body] == 1 { 16 } else { 8 };
                    if body + 4 + n <= box_end {
                        d[body + 4..body + 4 + n].iter_mut().for_each(|b| *b = 0);
                        changed += 1;
                    }
                }
            }
            k if CONTAINERS.iter().any(|c| *c == k) && depth < 6 => {
                changed += clean(d, i + head, box_end, depth + 1);
            }
            _ => {}
        }
        i = box_end;
    }
    changed
}

/// The boxes in `d`, with what is in them.
pub(crate) fn boxes(mut d: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(d.get(..4)?.try_into().ok()?) as usize;
        let (head, size) = match size {
            0 => (8, d.len()),
            1 => (16, u64::from_be_bytes(d.get(8..16)?.try_into().ok()?) as usize),
            n => (8, n),
        };
        let it = (d.get(4..8)?, d.get(head..size)?);
        d = &d[size..];
        Some(it)
    })
}

pub(crate) fn inside<'a>(d: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(d).find(|b| b.0 == kind).map(|b| b.1)
}

/// What a file says about its tracks.
fn moov(path: &Path) -> Option<Vec<u8>> {
    moov_at(path).map(|m| m.0)
}

/// The same, with its place in the file.
fn moov_at(path: &Path) -> Option<(Vec<u8>, u64)> {
    next(&mut std::fs::File::open(path).ok()?, b"moov")
}

/// What is in the next box of a kind in the file itself, and its place. The file is then at its end.
fn next(f: &mut std::fs::File, kind: &[u8; 4]) -> Option<(Vec<u8>, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut head = [0u8; 16];
    loop {
        f.read_exact(&mut head[..8]).ok()?;
        let (mut size, mut read) = (u32::from_be_bytes(head[..4].try_into().ok()?) as u64, 8);
        if size == 1 {
            f.read_exact(&mut head[8..]).ok()?;
            (size, read) = (u64::from_be_bytes(head[8..].try_into().ok()?), 16);
        }
        // (Not an MP4, or the last box, which is as long as the rest of the file.)
        if size < read || !head[4..8].is_ascii() {
            return None;
        }
        if &head[4..8] == kind {
            let (mut d, at) = (Vec::new(), f.stream_position().ok()?);
            f.take((size - read).min(256 * 1024 * 1024)).read_to_end(&mut d).ok()?;
            return Some((d, at));
        }
        f.seek(SeekFrom::Current(i64::try_from(size - read).ok()?)).ok()?;
    }
}

pub(crate) fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// What a part of a file has of one track, in the track's units.
#[cfg(any(windows, test))]
#[derive(Default)]
pub struct Run {
    pub count: usize,
    pub length: u64,
    /// How far in its last sample is, and its first key picture.
    pub last: u64,
    pub key: Option<u64>,
}

/// What's in a `traf` box. Unless it says otherwise, a sample lasts `duration` and has these `flags`.
#[cfg(any(windows, test))]
pub fn run(traf: &[u8], mut duration: u32, mut flags: u32) -> Option<Run> {
    let tfhd = inside(traf, b"tfhd")?;
    let has = u32_at(tfhd, 0)?;
    let mut at = 8 + if has & 1 != 0 { 8 } else { 0 } + if has & 2 != 0 { 4 } else { 0 };
    for (bit, to) in [(0x8, Some(&mut duration)), (0x10, None), (0x20, Some(&mut flags))] {
        if has & bit != 0 {
            let v = u32_at(tfhd, at)?;
            to.into_iter().for_each(|to| *to = v);
            at += 4;
        }
    }
    let mut run = Run::default();
    for (_, d) in boxes(traf).filter(|b| b.0 == b"trun") {
        let has = u32_at(d, 0)?;
        let mut at = 8 + if has & 1 != 0 { 4 } else { 0 };
        let mut first = None;
        if has & 4 != 0 {
            first = Some(u32_at(d, at)?);
            at += 4;
        }
        for _ in 0..u32_at(d, 4)? {
            // (No part has a million: such a number is damaged.)
            if run.count > 1 << 20 {
                return None;
            }
            let mut own = |bit: u32, usual: u32| {
                if has & bit == 0 {
                    return Some(usual);
                }
                at += 4;
                u32_at(d, at - 4)
            };
            let lasts = own(0x100, duration)?;
            own(0x200, 0)?;
            let kind = own(0x400, flags)?;
            own(0x800, 0)?;
            // (This bit: it needs other pictures.)
            if first.take().unwrap_or(kind) & 0x1_0000 == 0 {
                run.key.get_or_insert(run.length);
            }
            run.last = run.length;
            run.length += u64::from(lasts);
            run.count += 1;
        }
    }
    Some(run)
}

/// When the parts of a file are that was written in parts, as browsers and some recorders do.
#[cfg(any(windows, test))]
pub struct Parts(Vec<Times>);

/// The parts of a track: where each starts, where its last sample does, and its end (100 ns).
#[cfg(any(windows, test))]
struct Times {
    sound: bool,
    parts: Vec<(i64, i64, i64)>,
}

/// The parts of an MP4, if it's in parts.
#[cfg(any(windows, test))]
pub fn parts(path: &Path) -> Option<Parts> {
    let mut f = std::fs::File::open(path).ok()?;
    let (moov, _) = next(&mut f, b"moov")?;
    let usual = inside(&moov, b"mvex")?;
    struct Track {
        id: u32,
        clock: u32,
        duration: u32,
        next: u64,
        times: Times,
    }
    let mut tracks: Vec<Track> = boxes(&moov)
        .filter(|b| b.0 == b"trak")
        .filter_map(|(_, trak)| {
            let (tkhd, media) = (inside(trak, b"tkhd")?, inside(trak, b"mdia")?);
            let id = u32_at(tkhd, if *tkhd.first()? == 1 { 20 } else { 12 })?;
            let trex = boxes(usual).find(|b| b.0 == b"trex" && u32_at(b.1, 4) == Some(id));
            let kind = inside(media, b"hdlr")?.get(8..12)?;
            let track = Track {
                id,
                clock: clock(media).filter(|c| *c > 0)?,
                duration: trex.and_then(|b| u32_at(b.1, 12)).unwrap_or(0),
                next: 0,
                times: Times { sound: kind == b"soun", parts: Vec::new() },
            };
            [b"vide", b"soun"].iter().any(|k| *k == kind).then_some(track)
        })
        .collect();
    while let Some((moof, _)) = next(&mut f, b"moof") {
        for (_, traf) in boxes(&moof).filter(|b| b.0 == b"traf") {
            let id = inside(traf, b"tfhd").and_then(|d| u32_at(d, 4));
            let Some(t) = tracks.iter_mut().find(|t| Some(t.id) == id) else { continue };
            let Some(run) = run(traf, t.duration, 0).filter(|r| r.count > 0) else { continue };
            // (Without a time, it follows on the one before.)
            let start = inside(traf, b"tfdt").and_then(|d| if *d.first()? == 1 { Some(u64::from_be_bytes(d.get(4..12)?.try_into().ok()?)) } else { u32_at(d, 4).map(u64::from) }).unwrap_or(t.next);
            t.next = start.saturating_add(run.length);
            // (Rounded up: a little before it, there may be nothing.)
            let at = |n: u64| i64::try_from((n as u128 * 10_000_000).div_ceil(u128::from(t.clock))).unwrap_or(i64::MAX);
            t.times.parts.push((at(start), at(start.saturating_add(run.last)), at(t.next)));
        }
    }
    Some(Parts(tracks.into_iter().map(|t| t.times).collect()))
}

#[cfg(any(windows, test))]
impl Parts {
    /// Where the last one ends.
    fn end(&self) -> i64 {
        self.0.iter().flat_map(|t| &t.parts).map(|p| p.2).max().unwrap_or(0)
    }

    /// The last time up to `time` at which there are pictures, and also sound in every track that is `heard`
    /// and hasn't ended, or 0. (A picture can stay long after its part has ended, until the next part.)
    pub fn filled(&self, mut time: i64, heard: &[bool]) -> i64 {
        let mut heard = heard.iter();
        let tracks: Vec<&Times> = self.0.iter().filter(|t| (!t.sound || heard.next() == Some(&true)) && !t.parts.is_empty()).collect();
        loop {
            // (Times are rounded.)
            let last = |t: &&Times| match t.parts.iter().rfind(|p| p.0 <= time + 1) {
                None => 0,
                Some(p) if t.sound && t.parts.iter().all(|p| p.1 < time) => time.max(p.1),
                Some(p) => time.clamp(p.0, p.1.max(p.0)),
            };
            let (least, most) = tracks.iter().map(last).fold((i64::MAX, time), |(least, most), t| (least.min(t), most.max(t)));
            if least >= time {
                return most;
            }
            time = least;
        }
    }

    /// Whether each sound track has ended by `time`.
    pub fn ended(&self, time: i64) -> impl Iterator<Item = bool> + '_ {
        self.0.iter().filter(|t| t.sound).map(move |t| t.parts.iter().all(|p| p.1 < time))
    }
}

/// How long an MP4 in parts is (100 ns). Its head may not say it, as it was written first.
#[cfg(any(windows, test))]
pub fn length(path: &Path) -> Option<i64> {
    parts(path).map(|p| p.end()).filter(|l| *l > 0)
}

/// The tracks of a kind.
fn tracks<'a>(moov: &'a [u8], kind: &'a [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
    let is = move |trak: &[u8]| inside(trak, b"mdia").and_then(|m| inside(m, b"hdlr")).and_then(|h| h.get(8..12)) == Some(kind);
    boxes(moov).filter(move |b| b.0 == b"trak" && is(b.1)).map(|b| b.1)
}

/// The first track of a kind.
fn track<'a>(moov: &'a [u8], kind: &'a [u8; 4]) -> Option<&'a [u8]> {
    tracks(moov, kind).next()
}

/// How the pictures of an MP4 are to look. None: it's no MP4.
pub fn marks(path: &Path) -> Option<crate::marks::Marks> {
    let d = moov(path)?;
    let track = track(&d, b"vide");
    Some(crate::marks::Marks { turn: track.and_then(track_turn).unwrap_or(0), shape: track.and_then(track_shape), matrix: track.and_then(|t| vp9_matrix(path, t)), transfer: track.and_then(transfer) })
}

/// What the numbers of its pictures mean as light, where the track says it or the head of its H.264.
fn transfer(trak: &[u8]) -> Option<u8> {
    let d = first_kind(trak, None)?.get(78..)?;
    let colours = inside(d, b"colr").filter(|c| [&b"nclx"[..], b"nclc"].contains(&&c[..c.len().min(4)])).and_then(|c| c.get(7).copied());
    // (That box is only for VP9.)
    let vp9 = || inside(d, b"vpcC")?.get(8).copied();
    let known = |t: &u8| *t != 2;
    colours.filter(known).or_else(|| vp9().filter(known)).or_else(|| crate::marks::h264_transfer(inside(d, b"avcC")?.get(8..)?))
}

/// The colour standard of VP9, which Windows doesn't pass on: as the track says it, or its first picture.
fn vp9_matrix(path: &Path, trak: &[u8]) -> Option<u8> {
    use std::io::{Read, Seek, SeekFrom};
    let said = *inside(first_kind(trak, Some(b"vp09"))?.get(78..)?, b"vpcC")?.get(9)?;
    if said != 2 {
        return Some(said);
    }
    let table = samples(trak)?;
    let place = |d: &[u8]| d.iter().fold(0, |n, b| n << 8 | u64::from(*b));
    let at = inside(table, b"stco").and_then(|d| d.get(8..12)).or_else(|| inside(table, b"co64")?.get(8..16)).map(place)?;
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut picture = Vec::new();
    f.take(16).read_to_end(&mut picture).ok()?;
    crate::marks::vp9_matrix(&picture)
}

/// The tables of a track's samples.
fn samples(trak: &[u8]) -> Option<&[u8]> {
    [b"mdia", b"minf", b"stbl"].iter().try_fold(trak, |d, kind| inside(d, kind))
}

/// What says how the first pictures are stored, when it's of this `kind`.
fn first_kind<'a>(trak: &'a [u8], kind: Option<&[u8; 4]>) -> Option<&'a [u8]> {
    boxes(inside(samples(trak)?, b"stsd")?.get(8..)?).next().filter(|b| kind.is_none_or(|k| b.0 == k)).map(|b| b.1)
}

fn stored_size(trak: &[u8]) -> Option<(u32, u32)> {
    size_in(first_kind(trak, None)?)
}

/// Every size that the first picture track says its pictures have, and the shape of their pixels where only
/// their H.264 header says it.
#[allow(clippy::type_complexity)]
pub fn sizes(path: &Path) -> Vec<((u32, u32), Option<(u32, u32)>)> {
    let shape = |d: &[u8]| crate::marks::h264_shape(inside(d.get(78..)?, b"avcC")?.get(8..)?);
    let kinds = |d: &[u8]| Some(boxes(inside(samples(track(d, b"vide")?)?, b"stsd")?.get(8..)?).filter_map(|b| Some((size_in(b.1)?, shape(b.1)))).collect());
    moov(path).and_then(|d| kinds(&d)).unwrap_or_default()
}

fn size_in(kind: &[u8]) -> Option<(u32, u32)> {
    let d = kind.get(24..28)?;
    Some((u16::from_be_bytes([d[0], d[1]]).into(), u16::from_be_bytes([d[2], d[3]]).into()))
}

/// How wide and how high each pixel is, when the file says it: by itself, or by the size of the track.
fn track_shape(trak: &[u8]) -> Option<(u32, u32)> {
    let side = |d: &[u8], at: usize| Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?));
    if let Some(d) = first_kind(trak, None)?.get(78..).and_then(|d| inside(d, b"pasp")) {
        return crate::marks::shape(side(d, 0)?, side(d, 4)?);
    }
    let tkhd = inside(trak, b"tkhd")?;
    let (at, (w, h)) = (matrix_at(tkhd)? + 36, stored_size(trak)?);
    let shown = (side(tkhd, at)? >> 16, side(tkhd, at + 4)? >> 16);
    // (Some files have the size of the turned picture there.)
    if crate::marks::alike(shown, (h, w)) {
        return None;
    }
    crate::marks::shape(shown.0.checked_mul(h)?, shown.1.checked_mul(w)?).filter(|s| *s != (1, 1))
}

/// Where the marks are in the head of a track.
fn matrix_at(tkhd: &[u8]) -> Option<usize> {
    Some(if *tkhd.first()? == 1 { 52 } else { 40 })
}

/// Give the pictures of a new MP4 these marks (see `Marks`).
pub fn set_marks(path: &Path, turn: u8, shape: (u32, u32)) -> Result<(), String> {
    use std::io::{Seek, SeekFrom, Write};
    let e = |e: std::io::Error| e.to_string();
    let (moov, at) = moov_at(path).ok_or("not a readable MP4")?;
    let trak = track(&moov, b"vide").ok_or("no picture track")?;
    let tkhd = inside(trak, b"tkhd").ok_or("no picture track")?;
    let place = matrix_at(tkhd).ok_or("no picture track")?;
    let mirror = if turn < crate::gpu::MIRRORED { 1 } else { -1 };
    let [a, b, c, d] = [[1, 0, 0, 1], [0, 1, -1, 0], [-1, 0, 0, -1], [0, -1, 1, 0]][usize::from(turn % crate::gpu::MIRRORED)];
    let (a, b) = (a * mirror, b * mirror);
    // (And moved back to where it was: left of or above it, some players show nothing.)
    let one = 1 << 16;
    let size = crate::marks::squared(stored_size(trak).ok_or("no picture track")?, shape);
    let (w, h) = ((size.0.min(0x7FFF) << 16) as i32, (size.1.min(0x7FFF) << 16) as i32);
    let back = |x: i32, y: i32| -((x * w).min(0) + (y * h).min(0));
    let matrix: Vec<u8> = [a * one, b * one, 0, c * one, d * one, 0, back(a, c), back(b, d), 1 << 30, w, h].into_iter().flat_map(i32::to_be_bytes).collect();
    let mut f = std::fs::OpenOptions::new().write(true).open(path).map_err(e)?;
    let inside = tkhd.as_ptr() as usize - moov.as_ptr() as usize + place;
    f.seek(SeekFrom::Start(at + inside as u64)).map_err(e)?;
    f.write_all(&matrix).map_err(e)
}

/// What a file says of one sound track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heard {
    /// It's switched on.
    pub on: bool,
    /// Of the tracks with the same number only one is played. 0: it goes with all others.
    pub group: u16,
}

impl Heard {
    pub const ALWAYS: Heard = Heard { on: true, group: 0 };
}

/// What an MP4 says of each of its sound tracks, and whether it's of a recorder that leaves all of them switched on
/// though only one of a group is to be played. None: it's no MP4.
pub fn heard(path: &Path) -> Option<(Vec<Heard>, bool)> {
    let d = moov(path)?;
    let handler = |trak| inside(inside(trak, b"mdia")?, b"hdlr")?.get(24..);
    let recorder = tracks(&d, b"soun").all(|t| handler(t).is_some_and(|name| name.starts_with(b"OBS Audio Handler")));
    Some((tracks(&d, b"soun").map(|t| inside(t, b"tkhd").and_then(heard_in).unwrap_or(Heard::ALWAYS)).collect(), recorder))
}

/// The same from the head of a track.
pub fn heard_in(tkhd: &[u8]) -> Option<Heard> {
    let group = tkhd.get(group_at(tkhd)?..)?;
    Some(Heard { on: tkhd.get(3)? & 1 == 1, group: u16::from_be_bytes(group.get(..2)?.try_into().ok()?) })
}

/// Where the group of a track is in its head.
fn group_at(tkhd: &[u8]) -> Option<usize> {
    Some(matrix_at(tkhd)? - 6)
}

/// Where the highest and the average rate of an AAC track are in its box, 4 bytes each.
fn rates_at(esds: &[u8]) -> Option<usize> {
    // (The size of a descriptor takes one to four bytes.)
    let opens = |at: usize, tag: u8| (*esds.get(at)? == tag).then(|| esds.get(at + 1..)?.iter().take(4).position(|b| b & 0x80 == 0).map(|n| at + 2 + n))?;
    let track = opens(4, 3)?;
    // (With none of the three things that could stand before the next one.)
    let coded = opens(track + 3, 4).filter(|_| esds[track + 2] & 0xE0 == 0)?;
    esds.get(coded + 5..coded + 13).map(|_| coded + 5)
}

/// Makes each sound track of a finished MP4 say this of itself: `heard` gets which one it is, and `states` the
/// rate of the first and the highest of the others, for the one that the first states.
pub fn set_heard(path: &Path, heard: impl Fn(usize) -> Heard, states: impl Fn(u32, u32) -> u32) -> Result<(), String> {
    use std::io::{Seek, SeekFrom, Write};
    let e = |e: std::io::Error| e.to_string();
    // (A virus scanner can still have a new file.)
    let mut f = crate::savefile::when_free(crate::savefile::SHORT_WAIT, crate::os::files::used, || std::fs::OpenOptions::new().write(true).open(path)).map_err(e)?;
    let (moov, at) = moov_at(path).ok_or("not a readable MP4")?;
    let place = |part: &[u8]| at + (part.as_ptr() as usize - moov.as_ptr() as usize) as u64;
    let rates = |trak| {
        let esds = inside(first_kind(trak, Some(b"mp4a"))?.get(28..)?, b"esds")?;
        esds.get(rates_at(esds)?..)?.get(..8)
    };
    let highest = |rates: &[u8]| u32_at(rates, 0).max(u32_at(rates, 4)).unwrap_or(0);
    // (Where one of them says nothing, a number of ours could be wrong.)
    let all: Option<Vec<&[u8]>> = tracks(&moov, b"soun").map(rates).collect();
    let first = all.as_ref().and_then(|r| r.split_first()).map(|(own, others)| states(highest(own), others.iter().map(|r| highest(r)).max().unwrap_or(0)));
    // (Nothing is written before all of them are known to be whole.)
    let mut new: Vec<(u64, Vec<u8>)> = Vec::new();
    for (n, trak) in tracks(&moov, b"soun").enumerate() {
        let tkhd = inside(trak, b"tkhd").ok_or("no sound track")?;
        let (heard, group) = (heard(n), group_at(tkhd).filter(|g| tkhd.len() >= g + 2).ok_or("no sound track")?);
        new.push((place(tkhd) + 3, vec![tkhd[3] & !1 | u8::from(heard.on)]));
        new.push((place(tkhd) + group as u64, heard.group.to_be_bytes().to_vec()));
        if let (0, Some(first), Some(rates)) = (n, first, rates(trak)) {
            new.push((place(rates), [first.to_be_bytes(); 2].concat()));
        }
    }
    new.iter().try_for_each(|(at, d)| f.seek(SeekFrom::Start(*at)).and_then(|_| f.write_all(d))).map_err(e)
}

/// How `trak`'s pictures become upright (see `Marks`).
fn track_turn(trak: &[u8]) -> Option<u8> {
    let tkhd = inside(trak, b"tkhd")?;
    let matrix = tkhd.get(matrix_at(tkhd)?..)?;
    let at = |at: usize| Some(i32::from_be_bytes(matrix.get(at..at + 4)?.try_into().ok()?) as i64);
    let (a, b, c, d) = (at(0)?, at(4)?, at(12)?, at(16)?);
    // (Some files have a tiny rest where a zero belongs.)
    let across = b.abs() > a.abs() && c.abs() > d.abs();
    // Mirrored: the same mark without that is with its first two the other way around.
    let mirrored = if across { b * c > 0 } else { a * d < 0 };
    let (a, b, more) = if mirrored { (-a, -b, crate::gpu::MIRRORED) } else { (a, b, 0) };
    Some(more + match (across, a < 0 && d < 0) {
        (true, _) if b > 0 && c < 0 => 1,
        (true, _) if b < 0 && c > 0 => 3,
        (false, true) => 2,
        _ => 0,
    })
}

/// How far into each track the file starts to play (100 ns): the pictures, the sound. Windows'
/// reader doesn't look at this. A file with B pictures usually starts some pictures in.
#[cfg(any(windows, test))]
pub fn starts_at(path: &Path) -> (i64, i64) {
    moov(path).map_or((0, 0), |d| (track_start(&d, b"vide"), track_start(&d, b"soun")))
}

/// How much later than it's decoded the first picture is shown (100 ns): so long pictures that are stored out of
/// order are held back. None: it's no MP4, or one in parts.
#[cfg(any(windows, test))]
pub fn holds_back(path: &Path) -> Option<i64> {
    let d = moov(path)?;
    let trak = track(&d, b"vide").filter(|_| inside(&d, b"mvex").is_none())?;
    let clock = clock(inside(trak, b"mdia")?).filter(|c| *c > 0)?;
    let moved = inside(samples(trak)?, b"ctts").and_then(|c| u32_at(c, 12)).unwrap_or(0) as i32;
    Some(i64::from(moved.max(0)) * 10_000_000 / i64::from(clock))
}

/// When the pictures are shown, in seconds and in that order. None: it's no MP4, or one in parts.
pub fn picture_times(path: &Path) -> Option<Vec<f64>> {
    let d = moov(path)?;
    let trak = track(&d, b"vide").filter(|_| inside(&d, b"mvex").is_none())?;
    let clock = f64::from(clock(inside(trak, b"mdia")?)?.max(1));
    let from = start_of(trak) as f64 / 1e7 - wait_of(&d, trak);
    let pairs = |kind| inside(samples(trak)?, kind)?.get(8..).map(|d| d.as_chunks::<8>().0.iter().map(|e| (u32_at(e, 0).unwrap_or(0), u32_at(e, 4).unwrap_or(0))));
    let each = |list: (u32, u32)| std::iter::repeat_n(list.1, list.0 as usize);
    let mut moved = pairs(b"ctts").into_iter().flatten().flat_map(each);
    let mut decoded = 0u64;
    // (More pictures than that are damage.)
    let mut times: Vec<f64> = pairs(b"stts")?.flat_map(each).take(1 << 24).map(|stays| {
        let shown = decoded as f64 + f64::from(moved.next().unwrap_or(0) as i32);
        decoded += u64::from(stays);
        shown / clock - from
    }).collect();
    times.sort_by(f64::total_cmp);
    Some(times).filter(|t| !t.is_empty())
}

/// How long the file waits before each of its tracks begins, in seconds: the track's number, and how long. (None in
/// other files.)
pub fn waits(path: &Path) -> Vec<(u32, f64)> {
    let d = moov(path).unwrap_or_default();
    let number = |trak| inside(trak, b"tkhd").and_then(|h| u32_at(h, if *h.first()? == 1 { 20 } else { 12 }));
    boxes(&d).filter(|b| b.0 == b"trak").filter_map(|(_, trak)| Some((number(trak)?, wait_of(&d, trak)))).collect()
}

/// Whether it's an MP4 (or the like).
pub fn is_mp4(path: &Path) -> bool {
    moov(path).is_some()
}

/// The same for every sound track, in the file's order.
#[cfg(windows)]
pub fn sound_starts(path: &Path) -> Vec<i64> {
    moov(path).map_or(Vec::new(), |d| tracks(&d, b"soun").map(start_of).collect())
}

/// The start of the first track of a kind, as the movie box says it.
#[cfg(any(windows, test))]
fn track_start(moov: &[u8], kind: &[u8; 4]) -> i64 {
    track(moov, kind).map_or(0, start_of)
}

/// The units in a second of a track, from its `mdia` box.
fn clock(media: &[u8]) -> Option<u32> {
    let mdhd = inside(media, b"mdhd")?;
    u32_at(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 })
}

fn start_of(trak: &[u8]) -> i64 {
    let of = || -> Option<i64> {
        let clock = clock(inside(trak, b"mdia")?)?;
        let elst = inside(inside(trak, b"edts")?, b"elst")?;
        let wide = *elst.first()? == 1;
        // (A part without a place in the track is a wait before it.)
        let from = elst.get(8..)?.chunks_exact(if wide { 20 } else { 12 }).find_map(|e| {
            let t = if wide { i64::from_be_bytes(e[8..16].try_into().ok()?) } else { i32::from_be_bytes(e[4..8].try_into().ok()?) as i64 };
            (t >= 0).then_some(t)
        })?;
        // (A quarter of what fits: later times are damage, and what is added to it still fits.)
        (clock > 0).then(|| (from as i128 * 10_000_000 / clock as i128).min(i128::from(i64::MAX / 4)) as i64)
    };
    of().unwrap_or(0)
}

/// How long the file waits before a track begins, in seconds.
fn wait_of(moov: &[u8], trak: &[u8]) -> f64 {
    let of = || -> Option<f64> {
        let head = inside(moov, b"mvhd")?;
        let clock = u32_at(head, if *head.first()? == 1 { 20 } else { 12 }).filter(|c| *c > 0)?;
        let elst = inside(inside(trak, b"edts")?, b"elst")?;
        let wide = *elst.first()? == 1;
        let mut waits = 0.;
        for e in elst.get(8..)?.chunks_exact(if wide { 20 } else { 12 }) {
            let (long, from) = if wide { (u64::from_be_bytes(e[..8].try_into().ok()?), e[8]) } else { (u32_at(e, 0)?.into(), e[4]) };
            // (A part without a place in the track is a wait.)
            if from < 0x80 {
                return Some(waits / f64::from(clock));
            }
            waits += long as f64;
        }
        None
    };
    of().unwrap_or(0.)
}

/// Clean an MP4 held in memory. Returns how many details were cleared.
pub fn clean_bytes(d: &mut [u8]) -> usize {
    let n = d.len();
    clean(d, 0, n, 0)
}

/// Clean an MP4 file in place (its `moov` box only is read and rewritten).
pub fn clean_file(path: &Path) -> Result<usize, String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    // (A virus scanner can still have a new file.)
    let open = || std::fs::OpenOptions::new().read(true).write(true).open(path);
    let mut f = crate::savefile::when_free(crate::savefile::SHORT_WAIT, crate::os::files::used, open).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    // Walk the top-level boxes (the media data can be gigabytes): the writer's version box
    // becomes padding, and the moov box is cleaned.
    let mut at = 0u64;
    let mut changed = 0;
    let mut found_moov = false;
    while at + 8 <= len {
        let mut head = [0u8; 16];
        f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        f.read_exact(&mut head[..8]).map_err(|e| e.to_string())?;
        let (mut size, mut least) = (u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64, 8);
        if size == 1 {
            f.read_exact(&mut head[8..16]).map_err(|e| e.to_string())?;
            (size, least) = (u64::from_be_bytes(head[8..16].try_into().unwrap_or([0; 8])), 16);
        } else if size == 0 {
            size = len - at;
        }
        if size < least || size > len - at {
            return Err("not a readable MP4".into());
        }
        if &head[4..8] == b"uuid" && size <= 64 * 1024 {
            // Padding now, its words gone too.
            let mut blank = vec![0u8; size as usize - 4];
            blank[..4].copy_from_slice(b"free");
            if head[0..4] == 1u32.to_be_bytes() {
                // A 64-bit size follows the type: kept.
                blank[4..12].copy_from_slice(&head[8..16]);
            }
            f.seek(SeekFrom::Start(at + 4)).map_err(|e| e.to_string())?;
            f.write_all(&blank).map_err(|e| e.to_string())?;
            changed += 1;
        }
        if &head[4..8] == b"moov" {
            if size > 256 * 1024 * 1024 {
                return Err("its index is too big".into());
            }
            found_moov = true;
            let mut moov = vec![0u8; size as usize];
            f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            f.read_exact(&mut moov).map_err(|e| e.to_string())?;
            let n = clean_bytes(&mut moov);
            if n > 0 {
                f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
                f.write_all(&moov).map_err(|e| e.to_string())?;
            }
            changed += n;
        }
        at += size;
    }
    f.flush().map_err(|e| e.to_string())?;
    if found_moov { Ok(changed) } else { Err("no moov box".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testvideos::boxed;

    /// Where each track starts to play, in both sizes of the boxes; nothing said or no MP4: at 0.
    #[test]
    fn tracks_start_where_the_file_says() {
        let be = |n: &[u32]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
        let track = |kind: &[u8; 4], mdhd: &[u32], elst: &[u32]| {
            let hdlr = boxed(b"hdlr", &[&[0; 8], &kind[..], &[0; 13]].concat());
            let edts = if elst.is_empty() { Vec::new() } else { boxed(b"edts", &boxed(b"elst", &be(elst))) };
            boxed(b"trak", &[edts, boxed(b"mdia", &[boxed(b"mdhd", &be(mdhd)), hdlr].concat())].concat())
        };
        let file = std::env::temp_dir().join(format!("sharecrab-starts-{}.mp4", crate::naming::random_u64()));
        let of = |tracks: &[Vec<u8>]| {
            std::fs::write(&file, [boxed(b"ftyp", b"isom"), boxed(b"mdat", &[7; 40]), boxed(b"moov", &tracks.concat())].concat()).unwrap();
            starts_at(&file)
        };
        // 1024 of 12288 a second; after a wait of its own, 480 of 48000.
        let video = track(b"vide", &[0, 0, 0, 12_288, 0, 0], &[0, 1, 1000, 1024, 0x10000]);
        let sound = track(b"soun", &[1 << 24, 0, 0, 0, 0, 48_000, 0, 0, 0], &[1 << 24, 2, 0, 5, u32::MAX, u32::MAX, 0x10000, 0, 1000, 0, 480, 0x10000]);
        assert_eq!(of(&[sound.clone(), video.clone()]), (833_333, 100_000));
        // The wait is told in the movie's time.
        let with_id = |id: u32, trak: &[u8]| boxed(b"trak", &[&boxed(b"tkhd", &be(&[0, 0, 0, id])), &trak[8..]].concat());
        of(&[boxed(b"mvhd", &be(&[0, 0, 0, 1000])), with_id(1, &video), with_id(2, &sound)]);
        assert_eq!(waits(&file), [(1, 0.), (2, 0.005)]);
        assert_eq!(of(&[track(b"vide", &[0, 0, 0, 12_288, 0, 0], &[]), sound]), (0, 100_000));
        std::fs::write(&file, b"RIFF, and not an MP4 at all").unwrap();
        assert_eq!(starts_at(&file), (0, 0));
        std::fs::remove_file(&file).unwrap();
    }

    /// The first picture is shown 1024 of 12288 parts of a second after it's decoded.
    #[test]
    fn pictures_are_held_back() {
        let file = std::env::temp_dir().join(format!("sharecrab-held-{}.mp4", crate::naming::random_u64()));
        let of = |ctts: &[u32]| {
            let be = |n: &[u32]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
            let hdlr = boxed(b"hdlr", &[&[0; 8], &b"vide"[..], &[0; 13]].concat());
            let table = if ctts.is_empty() { Vec::new() } else { boxed(b"ctts", &be(ctts)) };
            let mdia = [boxed(b"mdhd", &be(&[0, 0, 0, 12_288, 0, 0])), hdlr, boxed(b"minf", &boxed(b"stbl", &table))].concat();
            std::fs::write(&file, [boxed(b"ftyp", b"isom"), boxed(b"moov", &boxed(b"trak", &boxed(b"mdia", &mdia)))].concat()).unwrap();
            holds_back(&file)
        };
        assert_eq!(of(&[0, 2, 1, 1024, 1, 80_000]), Some(833_333));
        assert_eq!(of(&[]), Some(0));
        std::fs::write(&file, b"no MP4").unwrap();
        assert_eq!(holds_back(&file), None);
        std::fs::remove_file(&file).unwrap();
    }

    /// VP9 in an MP4: the track says the colour standard, or leaves it to the first picture.
    #[test]
    fn the_colours_of_vp9_are_read() {
        let file = std::env::temp_dir().join(format!("sharecrab-vpcc-{}.mp4", crate::naming::random_u64()));
        let of = |kind: &[u8; 4], said: u8, place: Vec<u8>, picture: u8| {
            let kind = boxed(kind, &[&[0; 78][..], &boxed(b"vpcC", &[1, 0, 0, 0, 0, 10, 0x82, 2, 2, said, 0, 0])].concat());
            let table = boxed(b"stbl", &[boxed(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &kind].concat()), place].concat());
            let hdlr = boxed(b"hdlr", &[&[0; 8], &b"vide"[..], &[0; 13]].concat());
            let trak = boxed(b"trak", &boxed(b"mdia", &[hdlr, boxed(b"minf", &table)].concat()));
            // (The picture is 20 bytes into the file.)
            std::fs::write(&file, [boxed(b"ftyp", b"isom"), boxed(b"mdat", &[0x82, 0x49, 0x83, 0x42, picture << 5, 0, 0]), boxed(b"moov", &trak)].concat()).unwrap();
            marks(&file).unwrap().matrix
        };
        let near = || boxed(b"stco", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 20]);
        let far = boxed(b"co64", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 20]);
        assert_eq!(of(b"vp09", 6, near(), 2), Some(6));
        assert_eq!(of(b"vp09", 2, near(), 2), Some(1));
        assert_eq!(of(b"vp09", 2, far, 5), Some(9));
        assert_eq!(of(b"vp09", 2, near(), 0), None);
        assert_eq!(of(b"vp09", 2, Vec::new(), 2), None);
        assert_eq!(of(b"avc1", 6, near(), 2), None);
        std::fs::remove_file(&file).unwrap();
    }

    /// Marks that say how pictures become upright.
    /// Two parts of ten pictures, the second a while after the first and without sound.
    #[test]
    fn parts_say_when_they_are() {
        use crate::testvideos::*;
        let file = temp("times");
        exact_pictures(&file, 32, 32, Kind { sound: true, ..PLAIN }, &[HD; 20]);
        assert!(parts(&file).is_none() && length(&file).is_none());
        in_parts(&file, &[(10, 0., true), (10, 2., false)]);
        assert_eq!(length(&file), Some(23_333_334));
        let parts = parts(&file).unwrap();
        for (t, filled, ended) in [(0, 0, false), (2_900_000, 2_900_000, false), (10_000_000, 3_000_000, true), (21_000_000, 21_000_000, true), (90_000_000, 23_000_000, true)] {
            assert_eq!((parts.filled(t, &[true]), parts.ended(t).collect::<Vec<_>>()), (filled, vec![ended]), "{t}");
        }
        // Sound with a hole, and none at the beginning.
        exact_pictures(&file, 32, 32, Kind { sound: true, ..PLAIN }, &[HD; 40]);
        in_parts(&file, &[(10, 0., false), (10, 1., true), (10, 2., false), (10, 3., true)]);
        let parts = super::parts(&file).unwrap();
        for (t, pictures, all) in [(2_000_000, 2_000_000, 0), (11_000_000, 11_000_000, 11_000_000), (21_000_000, 21_000_000, 12_986_667), (31_000_000, 31_000_000, 31_000_000)] {
            assert_eq!((parts.filled(t, &[false]), parts.filled(t, &[true])), (pictures, all), "{t}");
        }
        // Just before a picture, only by how its time was rounded.
        let times = |sound, parts: &[(i64, i64, i64)]| Times { sound, parts: parts.to_vec() };
        let parts = Parts(vec![times(false, &[(0, 3_000_000, 3_333_334), (10_333_334, 20_000_000, 20_333_334)]), times(true, &[(0, 20_000_000, 20_213_334)])]);
        assert_eq!([10_333_332, 10_333_333, 10_333_334].map(|t| parts.filled(t, &[true])), [3_000_000, 10_333_334, 10_333_334]);
        let d = std::fs::read(&file).unwrap();
        let run = run(inside(inside(&d, b"moof").unwrap(), b"traf").unwrap(), 0, 0).unwrap();
        assert_eq!((run.count, run.length, run.last, run.key), (10, 10_000, 9000, Some(0)));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn turns_are_read() {
        let one = 1 << 16;
        // (The last four are mirrored.)
        for (matrix, turn) in [([one, 0, 0, one], 0), ([0, one, -one, 0], 1), ([1, one, -one, -1], 1), ([-one, 0, 0, -one], 2), ([0, -one, one, 0], 3), ([-one, 0, 0, one], 4), ([one, 0, 0, -one], 6), ([0, one, one, 0], 7), ([0, -one, -one, 0], 5)] {
            for (version, before) in [(0u8, 40), (1, 52)] {
                let mut head = vec![0; before + 36];
                head[0] = version;
                for (at, v) in [0, 4, 12, 16].into_iter().zip(matrix) {
                    head[before + at..][..4].copy_from_slice(&i32::to_be_bytes(v));
                }
                assert_eq!(track_turn(&boxed(b"tkhd", &head)), Some(turn), "{matrix:?}");
                assert_eq!(track_turn(&boxed(b"tkhd", &head[..before + 10])), None);
            }
        }
    }

    /// Times zeroed, the writer's version and tag list turned into padding, sizes unchanged.
    #[test]
    fn clears_times_and_writer() {
        let mut mvhd = vec![0u8; 100];
        mvhd[4..8].copy_from_slice(&0xE73A_0000u32.to_be_bytes());
        mvhd[8..12].copy_from_slice(&0xE73A_0001u32.to_be_bytes());
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale stays
        let uuid = boxed(b"uuid", b"0123456789abcdef6.2.09200.0");
        let udta = boxed(b"udta", &boxed(b"meta", &[0u8; 12]));
        let mut tkhd = vec![0u8; 84];
        tkhd[4..8].copy_from_slice(&7u32.to_be_bytes());
        let trak = boxed(b"trak", &boxed(b"tkhd", &tkhd));
        let moov_body = [boxed(b"mvhd", &mvhd), trak, uuid, udta].concat();
        let mut file = [boxed(b"ftyp", b"isom\0\0\0\0"), boxed(b"moov", &moov_body), boxed(b"mdat", &[1, 2, 3])].concat();
        let before = file.clone();
        assert_eq!(clean_bytes(&mut file), 4);
        assert_eq!(file.len(), before.len());
        let s = String::from_utf8_lossy(&file).to_string();
        assert!(!s.contains("uuid") && !s.contains("udta") && !s.contains("6.2.09200"), "{s}");
        let at = s.find("mvhd").unwrap();
        assert_eq!(&file[at + 8..at + 16], &[0; 8], "times cleared");
        assert_eq!(&file[at + 16..at + 20], &1000u32.to_be_bytes(), "timescale kept");
        assert!(file.ends_with(&[1, 2, 3]), "media untouched");
    }
}

#[cfg(test)]
mod real_file {
    /// A real recording (a copy, named by SHARECRAB_TEST_MP4): run on purpose with --ignored.
    #[test]
    #[ignore]
    fn cleans_a_real_recording() {
        let Ok(p) = std::env::var("SHARECRAB_TEST_MP4") else { return };
        let before = std::fs::metadata(&p).unwrap().len();
        let n = super::clean_file(std::path::Path::new(&p)).unwrap();
        eprintln!("cleared {n} details");
        assert!(n > 0);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), before);
    }
}

#[cfg(windows)]
#[test]
fn a_file_that_a_scanner_reads_is_cleaned_after_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let file = std::env::temp_dir().join(format!("sharecrab-scanned-{:x}.mp4", crate::naming::random_u64()));
    std::fs::write(&file, b"\0\0\0\x08moov").unwrap();
    let other = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let reads = crate::savefile::tests::let_go_later(other);
    let done = clean_file(&file);
    reads.join().unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(!done.is_err_and(|e| e.contains("os error 32")));
}
