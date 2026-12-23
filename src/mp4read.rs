//! The index of an MP4 or MOV file: where each picture and piece of sound is, when it is shown and
//! which pictures need no earlier one. Also of files in parts (`moof`).

use crate::mp4meta::{boxes, inside};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// A picture, or a piece of sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: u64,
    pub size: u32,
    /// In the track's own time: when it's decoded, when it's shown, and how long it stays.
    pub decoded: i64,
    pub shown: i64,
    pub stays: u32,
    /// It needs no earlier one.
    pub key: bool,
    /// Which of the track's `entries` it goes by.
    pub kind: u8,
}

pub struct Track {
    pub id: u32,
    pub sound: bool,
    /// Parts of a second its times are in.
    pub clock: u32,
    /// The boxes that say how it's coded, with their heads. Mostly one.
    pub entries: Vec<Vec<u8>>,
    pub samples: Vec<Sample>,
    /// Where in its own time the file starts to play, and how long it waits before (100 ns).
    pub begins: i64,
    pub waits: i64,
    /// How its pictures are turned, and their size, as the file has it (44 bytes).
    pub seen: Vec<u8>,
}

/// More than this is no index of a real file.
const LARGEST: u64 = 256 << 20;

struct Table<'a>(&'a [u8]);

impl<'a> Table<'a> {
    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.0.get(at..at + 4)?.try_into().ok()?))
    }

    fn u64(&self, at: usize) -> Option<u64> {
        Some(u64::from_be_bytes(self.0.get(at..at + 8)?.try_into().ok()?))
    }

    /// The entries of a list, of so many numbers each, after its count.
    fn list<const N: usize>(&self) -> impl Iterator<Item = [u32; N]> + use<'a, N> {
        let count = self.u32(4).unwrap_or(0) as usize;
        let all = self.0.get(8..).unwrap_or_default().chunks_exact(N * 4).take(count);
        all.map(|e| std::array::from_fn(|i| Table(e).u32(i * 4).unwrap_or(0)))
    }
}

/// Bytes of one moment of sound that isn't compressed: such a track has no pieces of its own.
fn plain_sound(entry: &[u8]) -> Option<u32> {
    let plain = [b"sowt", b"twos", b"in24", b"in32", b"fl32", b"fl64", b"lpcm", b"raw ", b"ipcm", b"fpcm"];
    let number = |at: usize| Some(u32::from(u16::from_be_bytes(entry.get(at..at + 2)?.try_into().ok()?)));
    let bits = match entry.get(4..8)? {
        b"in24" => 24,
        b"in32" | b"fl32" => 32,
        b"fl64" => 64,
        kind if plain.iter().any(|p| *p == kind) => number(26)?,
        _ => return None,
    };
    Some(number(24)? * bits / 8).filter(|n| *n > 0)
}

/// So many moments of plain sound go in one piece.
const TOGETHER: u32 = 2048;

fn track(trak: &[u8], movie: u32) -> Option<Track> {
    let tkhd = Table(inside(trak, b"tkhd")?);
    let id = tkhd.u32(if *tkhd.0.first()? == 1 { 20 } else { 12 })?;
    let seen = tkhd.0.get(if tkhd.0[0] == 1 { 52 } else { 40 }..)?.get(..44)?.to_vec();
    let mdia = inside(trak, b"mdia")?;
    let sound = match inside(mdia, b"hdlr")?.get(8..12)? {
        b"vide" => false,
        b"soun" => true,
        _ => return None,
    };
    let mdhd = Table(inside(mdia, b"mdhd")?);
    let clock = mdhd.u32(if *mdhd.0.first()? == 1 { 20 } else { 12 }).filter(|c| *c > 0)?;
    let table = inside(inside(mdia, b"minf")?, b"stbl")?;
    let mut kinds = inside(table, b"stsd")?.get(8..)?;
    let mut entries = Vec::new();
    while let Some((entry, rest)) = Table(kinds).u32(0).and_then(|size| kinds.split_at_checked(size as usize)).filter(|(e, _)| e.len() >= 36) {
        entries.push(entry.to_vec());
        kinds = rest;
    }
    let samples = samples(table, sound.then(|| plain_sound(entries.first()?)).flatten()).unwrap_or_default();
    let (begins, waits) = edits(trak).unwrap_or_default();
    let waits = (i128::from(waits) * 10_000_000 / i128::from(movie.max(1))) as i64;
    (!entries.is_empty()).then_some(Track { id, sound, clock, entries, samples, begins, waits, seen })
}

/// Where the file begins in a track, in the track's own time, and how long it waits before that, in the
/// movie's.
fn edits(trak: &[u8]) -> Option<(i64, i64)> {
    let list = Table(inside(inside(trak, b"edts")?, b"elst")?);
    let wide = *list.0.first()? == 1;
    let mut waits = 0i64;
    for e in list.0.get(8..)?.chunks_exact(if wide { 20 } else { 12 }).map(Table) {
        let (long, from) = if wide { (e.u64(0)? as i64, e.u64(8)? as i64) } else { (e.u32(0)?.into(), (e.u32(4)? as i32).into()) };
        if from >= 0 {
            return Some((from, waits));
        }
        waits = waits.saturating_add(long);
    }
    None
}

fn samples(table: &[u8], plain: Option<u32>) -> Option<Vec<Sample>> {
    let places: Vec<u64> = match inside(table, b"stco") {
        Some(d) => Table(d).list::<1>().map(|[at]| at.into()).collect(),
        None => Table(inside(table, b"co64")?).list::<2>().map(|[a, b]| u64::from(a) << 32 | u64::from(b)).collect(),
    };
    let runs: Vec<[u32; 3]> = Table(inside(table, b"stsc")?).list().collect();
    let sizes = Table(inside(table, b"stsz")?);
    let same = plain.or(sizes.u32(4).filter(|n| *n > 0));
    let listed = if same.is_some() { &[] } else { sizes.0.get(12..)? };
    let mut left = sizes.u32(8)?;
    let mut times = Table(inside(table, b"stts")?).list::<2>().filter(|t| t[0] > 0);
    let mut time = times.next()?;
    let mut moved = inside(table, b"ctts").map(|d| Table(d).list::<2>().filter(|t| t[0] > 0).collect::<Vec<_>>()).unwrap_or_default().into_iter();
    let mut offset = moved.next();
    let keys = inside(table, b"stss").map(|d| Table(d).list::<1>().map(|[n]| n).collect::<Vec<_>>());
    let mut keys = keys.as_ref().map(|k| k.iter().copied().peekable());
    let mut all = Vec::new();
    let (mut decoded, mut run) = (0i64, 0);
    for (n, mut at) in places.into_iter().enumerate() {
        while runs.get(run + 1).is_some_and(|r| r[0] as usize <= n + 1) {
            run += 1;
        }
        let [_, many, kind] = *runs.get(run)?;
        let mut here = many.min(left);
        let kind = kind.saturating_sub(1).min(255) as u8;
        left -= here;
        while here > 0 {
            let many = plain.map_or(1, |_| TOGETHER.min(here));
            let size = match same {
                Some(one) => one.checked_mul(many)?,
                None => Table(listed).u32(all.len() * 4)?,
            };
            let mut stays = 0u32;
            for _ in 0..many {
                stays = stays.checked_add(time[1])?;
                time[0] -= 1;
                if time[0] == 0 {
                    // (A list that ends too early: the rest stays as long as the last.)
                    time = times.next().unwrap_or([u32::MAX, time[1]]);
                }
            }
            let mut shown = decoded;
            if let Some(o) = &mut offset {
                // (Also version 0 is meant with a sign by some that write it.)
                shown += i64::from(o[1] as i32);
                o[0] -= 1;
                if o[0] == 0 {
                    offset = moved.next();
                }
            }
            let number = all.len() as u32 + 1;
            let key = keys.as_mut().is_none_or(|k| {
                while k.next_if(|n| *n < number).is_some() {}
                k.next_if_eq(&number).is_some()
            });
            all.push(Sample { at, size, decoded, shown, stays, key, kind });
            decoded += i64::from(stays);
            at += u64::from(size);
            here -= many;
        }
    }
    Some(all)
}

/// What a part of the file doesn't say, by the number of the track: how long a sample stays, its
/// size and its flags.
type Usual = HashMap<u32, [u32; 3]>;

/// The samples of one part of a file in parts, which begins at `start`.
fn part(moof: &[u8], start: u64, usual: &Usual, tracks: &mut [Track]) -> Option<()> {
    for traf in boxes(moof).filter(|b| b.0 == b"traf").map(|b| b.1) {
        let head = Table(inside(traf, b"tfhd")?);
        let (flags, id) = (head.u32(0)?, head.u32(4)?);
        let Some(track) = tracks.iter_mut().find(|t| t.id == id) else { continue };
        let mut at = 8;
        let mut base = start;
        if flags & 1 != 0 {
            base = head.u64(at)?;
            at += 8;
        }
        let mut kind = 0;
        if flags & 2 != 0 {
            kind = head.u32(at)?.saturating_sub(1).min(255) as u8;
            at += 4;
        }
        let mut here = usual.get(&id).copied().unwrap_or_default();
        for (bit, value) in [8, 0x10, 0x20].into_iter().zip(&mut here) {
            if flags & bit != 0 {
                *value = head.u32(at)?;
                at += 4;
            }
        }
        let mut decoded = track.samples.last().map_or(0, |s| s.decoded + i64::from(s.stays));
        if let Some(t) = inside(traf, b"tfdt").map(Table) {
            decoded = if *t.0.first()? == 1 { t.u64(4)? as i64 } else { t.u32(4)?.into() };
        }
        let mut place = base;
        for run in boxes(traf).filter(|b| b.0 == b"trun").map(|b| Table(b.1)) {
            let (flags, count) = (run.u32(0)?, run.u32(4)?);
            let mut at = 8;
            let mut next = |wanted: bool| -> Option<Option<u32>> {
                if !wanted {
                    return Some(None);
                }
                at += 4;
                run.u32(at - 4).map(Some)
            };
            if let Some(from) = next(flags & 1 != 0)? {
                place = base.checked_add_signed((from as i32).into())?;
            }
            let first = next(flags & 4 != 0)?;
            for n in 0..count {
                let stays = next(flags & 0x100 != 0)?.unwrap_or(here[0]);
                let size = next(flags & 0x200 != 0)?.unwrap_or(here[1]);
                let own = next(flags & 0x400 != 0)?;
                let moved = next(flags & 0x800 != 0)?.unwrap_or(0) as i32;
                let how = own.or(first.filter(|_| n == 0)).unwrap_or(here[2]);
                // (A run that says nothing at all has no end but its count.)
                if stays == 0 && size == 0 && flags & 0xF00 == 0 {
                    break;
                }
                track.samples.push(Sample { at: place, size, decoded, shown: decoded + i64::from(moved), stays, key: how & 0x1_0000 == 0, kind });
                decoded += i64::from(stays);
                place += u64::from(size);
            }
        }
    }
    Some(())
}

/// The picture and sound tracks of a file. None when it's no such file.
pub fn read(file: &mut File) -> Option<Vec<Track>> {
    let length = file.metadata().ok()?.len();
    let mut tracks: Option<Vec<Track>> = None;
    let mut usual = Usual::new();
    let mut at = 0;
    while at + 8 <= length {
        let mut head = [0u8; 16];
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut head[..8]).ok()?;
        let (mut size, mut read) = (u64::from(Table(&head).u32(0)?), 8);
        if size == 1 {
            file.read_exact(&mut head[8..]).ok()?;
            (size, read) = (Table(&head).u64(8)?, 16);
        } else if size == 0 {
            size = length - at;
        }
        if size < read || !head[4..8].is_ascii() {
            break;
        }
        let kind = &head[4..8];
        if (kind == b"moov" && tracks.is_none() || kind == b"moof") && size <= LARGEST {
            let mut body = Vec::new();
            file.take(size - read).read_to_end(&mut body).ok()?;
            if let Some(tracks) = &mut tracks {
                // (A broken part: what's before it is still there.)
                if part(&body, at, &usual, tracks).is_none() {
                    break;
                }
            } else if kind == b"moov" {
                let head = Table(inside(&body, b"mvhd")?);
                let movie = head.u32(if *head.0.first()? == 1 { 20 } else { 12 })?;
                tracks = Some(boxes(&body).filter(|b| b.0 == b"trak").filter_map(|b| track(b.1, movie)).collect());
                let more = inside(&body, b"mvex");
                for t in more.into_iter().flat_map(boxes).filter(|b| b.0 == b"trex").map(|b| Table(b.1)) {
                    usual.insert(t.u32(4)?, [t.u32(12)?, t.u32(16)?, t.u32(20)?]);
                }
                if more.is_none() {
                    break;
                }
            }
        }
        at = at.checked_add(size)?;
    }
    tracks
}

impl Track {
    /// The colour standard that stands beside its pictures, as H.264 numbers them.
    pub fn matrix(&self) -> Option<u8> {
        let colours = inside(self.entries.first()?.get(86..)?, b"colr")?;
        let known = matches!(colours.get(..4)?, b"nclx" | b"nclc");
        colours.get(9).copied().filter(|m| known && !matches!(m, 0 | 2))
    }

    /// 100 ns to the track's time.
    pub fn to_clock(&self, time: i64) -> i64 {
        ((i128::from(time) * i128::from(self.clock) + 5_000_000).div_euclid(10_000_000)) as i64
    }

    /// The track's time in 100 ns.
    pub fn from_clock(&self, time: i64) -> i64 {
        // (To the nearest, so that a picture at 1/30 s is found again by its own time.)
        let (time, clock) = (i128::from(time) * 10_000_000, i128::from(self.clock));
        ((time + clock / 2).div_euclid(clock)) as i64
    }

    /// When a sample is shown, from where the file starts to play (100 ns).
    pub fn shown(&self, sample: &Sample) -> i64 {
        self.at(sample.shown)
    }

    /// The same for when it's decoded.
    pub fn decoded(&self, sample: &Sample) -> i64 {
        self.at(sample.decoded)
    }

    /// A moment of the track's own time, from where the file starts to play (100 ns).
    fn at(&self, time: i64) -> i64 {
        self.from_clock(time - self.begins) + self.waits
    }

    /// Bytes of one moment of sound that isn't compressed.
    pub fn plain(&self) -> Option<u32> {
        plain_sound(self.entries.first()?).filter(|_| self.sound)
    }

    /// The last key picture shown at or before `time` (100 ns), or the first one.
    pub fn key_before(&self, time: i64) -> usize {
        // (Times are rounded: 0.1 ms before a key picture is that picture.)
        let keys = || self.samples.iter().enumerate().filter(|(_, s)| s.key);
        keys().take_while(|(_, s)| self.shown(s) <= time + 1000).last().or(keys().next()).map_or(0, |(n, _)| n)
    }

    /// How long it plays (100 ns).
    pub fn length(&self) -> i64 {
        let end = self.samples.iter().rev().take(64).map(|s| s.shown + i64::from(s.stays)).max().unwrap_or(0);
        self.at(end).max(0)
    }
}

/// The tracks of the file at `path`, and the file.
pub fn open(path: &Path) -> Option<(File, Vec<Track>)> {
    let mut file = File::open(path).ok()?;
    let tracks = read(&mut file)?;
    Some((file, tracks))
}
