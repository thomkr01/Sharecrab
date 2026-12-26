//! The index of an MP4 or MOV file: where each picture and piece of sound is, when it is shown and
//! which pictures need no earlier one. Also of files in parts (`moof`).

use crate::mp4meta::{boxes, inside};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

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
    #[cfg_attr(windows, allow(dead_code))]
    pub begins: i64,
    #[cfg_attr(windows, allow(dead_code))]
    pub waits: i64,
    /// How its pictures are turned, and their size, as the file has it (44 bytes).
    pub seen: Vec<u8>,
}

/// More than this is no index of a real file.
const LARGEST: u64 = 256 << 20;
/// More pictures and pieces of sound than any video has (10 hours at 144 a second and their sound are
/// half as many). A few bytes can name four thousand million.
const MOST_SAMPLES: usize = 1 << 24;
/// A time further away than this is damage, whatever it is counted in. Two of them can still be added.
const LATEST: i64 = i64::MAX / 4;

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

fn track(trak: &[u8], movie: u32, room: &mut usize) -> Option<Track> {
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
    let samples = samples(table, sound.then(|| plain_sound(entries.first()?)).flatten(), *room).unwrap_or_default();
    *room -= samples.len();
    let (begins, waits) = edits(trak).unwrap_or_default();
    let waits = (i128::from(waits) * 10_000_000 / i128::from(movie.max(1))).min(LATEST.into()) as i64;
    (!entries.is_empty()).then_some(Track { id, sound, clock, entries, samples, begins, waits, seen })
}

/// Where the file begins in a track, in the track's own time, and how long it waits before that, in the
/// movie's.
fn edits(trak: &[u8]) -> Option<(i64, i64)> {
    let list = Table(inside(inside(trak, b"edts")?, b"elst")?);
    let wide = *list.0.first()? == 1;
    let mut waits = 0i64;
    for e in list.0.get(8..)?.chunks_exact(if wide { 20 } else { 12 }).map(Table) {
        let (long, from) = if wide { (i64::try_from(e.u64(0)?).unwrap_or(i64::MAX), e.u64(8)? as i64) } else { (e.u32(0)?.into(), (e.u32(4)? as i32).into()) };
        if from >= 0 {
            return Some((from.min(LATEST), waits));
        }
        waits = waits.saturating_add(long);
    }
    None
}

fn samples(table: &[u8], plain: Option<u32>, room: usize) -> Option<Vec<Sample>> {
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
            if all.len() >= room {
                return None;
            }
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
            at = at.checked_add(size.into())?;
            here -= many;
        }
    }
    Some(all)
}

/// What a part of the file doesn't say, by the number of the track: how long a sample stays, its
/// size and its flags.
type Usual = HashMap<u32, [u32; 3]>;

/// What a file's index says, and its parts when it has some.
pub struct Index {
    pub tracks: Vec<Track>,
    /// None: it's no file in parts.
    usual: Option<Usual>,
    room: usize,
}

impl Index {
    /// From what is in a `moov` box.
    pub fn of(moov: &[u8]) -> Option<Index> {
        let head = Table(inside(moov, b"mvhd")?);
        let movie = head.u32(if *head.0.first()? == 1 { 20 } else { 12 })?;
        let mut room = MOST_SAMPLES;
        let tracks = boxes(moov).filter(|b| b.0 == b"trak").filter_map(|b| track(b.1, movie, &mut room)).collect();
        let usual = inside(moov, b"mvex").map(|more| {
            let of = |t: Table| Some((t.u32(4)?, [t.u32(12)?, t.u32(16)?, t.u32(20)?]));
            boxes(more).filter(|b| b.0 == b"trex").filter_map(|b| of(Table(b.1))).collect()
        });
        Some(Index { tracks, usual, room })
    }

    /// One more part, from what is in its `moof` box, which begins at `start` in the file. None: it's broken.
    pub fn part(&mut self, moof: &[u8], start: u64) -> Option<()> {
        part(moof, start, self.usual.as_ref()?, &mut self.tracks, &mut self.room)
    }

    /// The pictures of the parts so far, to be handled: they aren't kept.
    #[cfg(any(windows, test))]
    pub fn take_pictures(&mut self) -> Vec<Sample> {
        let taken = self.tracks.iter_mut().find(|t| !t.sound).map(|t| std::mem::take(&mut t.samples)).unwrap_or_default();
        self.room += taken.len();
        taken
    }
}

/// The samples of one part of a file in parts, which begins at `start`.
fn part(moof: &[u8], start: u64, usual: &Usual, tracks: &mut [Track], room: &mut usize) -> Option<()> {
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
            decoded = if *t.0.first()? == 1 { i64::try_from(t.u64(4)?).ok().filter(|t| *t < LATEST)? } else { t.u32(4)?.into() };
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
            // (Plain sound that's stored moment by moment goes in pieces, as in `samples`.)
            let together = if flags & 0xF00 == 0 && track.sound && track.entries.first().and_then(|e| plain_sound(e)) == Some(here[1]) { TOGETHER } else { 1 };
            for n in (0..count).step_by(together as usize) {
                let many = together.min(count - n);
                let stays = next(flags & 0x100 != 0)?.unwrap_or(here[0]).checked_mul(many)?;
                let size = next(flags & 0x200 != 0)?.unwrap_or(here[1]).checked_mul(many)?;
                let own = next(flags & 0x400 != 0)?;
                let moved = next(flags & 0x800 != 0)?.unwrap_or(0) as i32;
                let how = own.or(first.filter(|_| n == 0)).unwrap_or(here[2]);
                // (A run that says nothing at all has no end but its count.)
                if stays == 0 && size == 0 && flags & 0xF00 == 0 {
                    break;
                }
                let after = place.checked_add(size.into())?;
                *room = room.checked_sub(1)?;
                track.samples.push(Sample { at: place, size, decoded, shown: decoded + i64::from(moved), stays, key: how & 0x1_0000 == 0, kind });
                decoded += i64::from(stays);
                place = after;
            }
        }
    }
    Some(())
}

/// The picture and sound tracks of a file. None when it's no such file.
pub fn read(file: &mut File) -> Option<Vec<Track>> {
    let length = file.metadata().ok()?.len();
    let mut index: Option<Index> = None;
    let mut at = 0;
    while length.saturating_sub(at) >= 8 {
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
        if (kind == b"moov" && index.is_none() || kind == b"moof") && size <= LARGEST {
            let mut body = Vec::new();
            file.take(size - read).read_to_end(&mut body).ok()?;
            if let Some(index) = &mut index {
                // (A broken part: what's before it is still there.)
                if index.part(&body, at).is_none() {
                    break;
                }
            } else if kind == b"moov" {
                let read = Index::of(&body)?;
                let more = read.usual.is_some();
                index = Some(read);
                if !more {
                    break;
                }
            }
        }
        at = at.checked_add(size)?;
    }
    index.map(|i| i.tracks)
}

#[cfg(target_os = "linux")]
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
        (time + clock / 2).div_euclid(clock).clamp((-LATEST).into(), LATEST.into()) as i64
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
#[cfg(any(test, target_os = "linux"))]
pub fn open(path: &std::path::Path) -> Option<(File, Vec<Track>)> {
    let mut file = File::open(path).ok()?;
    let tracks = read(&mut file)?;
    Some((file, tracks))
}

#[cfg(test)]
mod tests {
    use crate::testvideos::{boxed, temp};

    /// A few hundred bytes that name four thousand million pictures, in the tables and in a part.
    #[test]
    fn a_few_bytes_name_no_billions() {
        let be = |n: &[u32]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
        let entry = boxed(b"avc1", &[0; 78]);
        let file = temp("billions").with_extension("mp4");
        let film = |kind: &[u8], entry: &[u8], tables: [Vec<u8>; 4], more: Vec<u8>, part: Vec<u8>| {
            let table = boxed(b"stbl", &[boxed(b"stsd", &[be(&[0, 1]), entry.to_vec()].concat()), tables.concat()].concat());
            let media = [boxed(b"mdhd", &be(&[0, 0, 0, 1000, 1000])), boxed(b"hdlr", &[&[0; 8], kind, &[0; 13]].concat()), boxed(b"minf", &table)].concat();
            let trak = boxed(b"trak", &[boxed(b"tkhd", &[be(&[0, 0, 0, 1]), vec![0; 68]].concat()), boxed(b"mdia", &media)].concat());
            let moov = boxed(b"moov", &[boxed(b"mvhd", &be(&[0, 0, 0, 1000, 1000])), trak, more].concat());
            std::fs::write(&file, [boxed(b"ftyp", b"isom"), moov, part].concat()).unwrap();
            super::open(&file).unwrap().1.remove(0).samples
        };
        let of = |tables, more, part| film(b"vide", &entry, tables, more, part).len();
        let tables = |places: &[u32], runs: &[u32], sizes: &[u32], times: &[u32]| [boxed(b"stco", &be(places)), boxed(b"stsc", &be(runs)), boxed(b"stsz", &be(sizes)), boxed(b"stts", &be(times))];
        let n = u32::MAX;
        assert!(of(tables(&[0, 1, 0], &[0, 1, 1, n, 1], &[0, 1, n], &[0, 1, n, 1]), Vec::new(), Vec::new()) <= super::MOST_SAMPLES);
        let usual = boxed(b"mvex", &boxed(b"trex", &be(&[0, 1, 1, 1, 1, 0])));
        let part = boxed(b"moof", &boxed(b"traf", &[boxed(b"tfhd", &be(&[0, 1])), boxed(b"trun", &be(&[0, n]))].concat()));
        let none = || tables(&[0, 0], &[0, 0], &[0, 0, 0], &[0, 0]);
        assert!(of(none(), usual, part) <= super::MOST_SAMPLES);

        // An hour of plain sound in a part, where each moment counts as one, is all there.
        let hour = 3600 * 48_000;
        let entry = boxed(b"sowt", &[&[0; 16][..], &[0, 2, 0, 16], &[0; 8]].concat());
        let usual = boxed(b"mvex", &boxed(b"trex", &be(&[0, 1, 1, 1, 4, 0])));
        let part = boxed(b"moof", &boxed(b"traf", &[boxed(b"tfhd", &be(&[0, 1])), boxed(b"trun", &be(&[0, hour]))].concat()));
        let sound = film(b"soun", &entry, none(), usual, part);
        // Packets of 1024 moments stay what they are, so that a trim can end between them.
        let usual = boxed(b"mvex", &boxed(b"trex", &be(&[0, 1, 1, 1024, 4096, 0])));
        let part = boxed(b"moof", &boxed(b"traf", &[boxed(b"tfhd", &be(&[0, 1])), boxed(b"trun", &be(&[0, 47]))].concat()));
        let packets = film(b"soun", &entry, none(), usual, part);
        assert!(packets.len() == 47 && packets.iter().all(|s| (s.stays, s.size) == (1024, 4096)));
        assert_eq!(sound.iter().map(|s| (u64::from(s.stays), u64::from(s.size))).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)), (u64::from(hour), u64::from(hour) * 4));
        assert!(sound.len() < 100_000);
        std::fs::remove_file(file).unwrap();
    }
}
