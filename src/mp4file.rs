//! Writing MP4 files: one H.264 or H.265 track and any number of AAC tracks, with pictures that stay
//! up unevenly long; or tracks as another file has them. What the tracks hold comes last, so nothing is written twice.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};

/// Times in a file, in parts of a second. (100 ns would overflow the 32 bits of older players in 7 minutes.)
pub const CLOCK: u32 = 90_000;

/// What a track holds.
pub enum Holds {
    /// `config` is the decoder's configuration box, with its head.
    Video { coded: &'static [u8; 4], config: Vec<u8>, size: (u16, u16) },
    /// AAC. `bits` a second.
    Aac { config: Vec<u8>, rate: u32, channels: u16, bits: u32 },
    Copied(Copied),
}

/// A track taken over from another file.
pub struct Copied {
    pub sound: bool,
    /// Parts of a second its times are in.
    pub clock: u32,
    /// The boxes that say how it's coded, with their heads.
    pub entries: Vec<Vec<u8>>,
    /// How its pictures are turned, and their size: the end of the track's head (44 bytes).
    pub seen: Vec<u8>,
    /// Bytes of one moment of sound that isn't compressed.
    pub plain: Option<u32>,
}

/// One picture or packet of a track.
pub struct Piece {
    /// How long it stays, in the track's own time.
    pub stays: u32,
    pub key: bool,
    /// How much later than it's decoded it's shown.
    pub moved: i32,
    /// Which of the track's `entries` it goes by.
    pub kind: u32,
}

struct Track {
    holds: Holds,
    /// Bytes of each picture or packet.
    sizes: Vec<u32>,
    /// How long each stays, one entry for a run of the same.
    times: Vec<(u32, u32)>,
    /// How much later than it's decoded each is shown, in runs of the same.
    moved: Vec<(u32, i32)>,
    keys: Vec<u32>,
    /// Where each run of this track's data begins, how many are in it, and which entry they go by.
    runs: Vec<(u64, u32, u32)>,
    /// Where in the track's own time the file begins, and how long the track waits (in the file's time).
    begins: u64,
    waits: u64,
    length: u64,
    /// Where the picture that's shown last ends.
    ends: u64,
}

/// Takes one off a list that counts runs. Its run, if there was one.
fn one_less<A: Copy>(runs: &mut Vec<A>, count: fn(&mut A) -> &mut u32) -> Option<A> {
    let run = runs.last_mut()?;
    let was = *run;
    *count(run) -= 1;
    if *count(run) == 0 {
        runs.pop();
    }
    Some(was)
}

impl Track {
    /// Leaves out what ends behind this place of the file.
    fn keep_to(&mut self, end: u64) {
        while let Some(&(start, count, _)) = self.runs.last() {
            let size: u64 = self.sizes[self.sizes.len() - count as usize..].iter().map(|s| u64::from(*s)).sum();
            if start + size <= end {
                break;
            }
            one_less(&mut self.runs, |r| &mut r.1);
            self.length -= one_less(&mut self.times, |t| &mut t.0).map_or(0, |t| u64::from(t.1));
            one_less(&mut self.moved, |t| &mut t.0);
            self.sizes.pop();
        }
        self.ends = self.ends.min(self.length);
        let left = self.sizes.len() as u32;
        self.keys.retain(|k| *k <= left);
    }

    fn clock(&self) -> u32 {
        match self.holds {
            Holds::Video { .. } => CLOCK,
            Holds::Aac { rate, .. } => rate,
            Holds::Copied(Copied { clock, .. }) => clock,
        }
    }

    /// How long it plays, in the file's time.
    fn plays(&self) -> u64 {
        self.waits + self.ends.saturating_sub(self.begins) * u64::from(CLOCK) / u64::from(self.clock())
    }
}

/// What an MP4 is written to.
pub trait Output: Write + Seek {
    /// Nothing is left behind the place it's at.
    fn cut(&mut self) -> io::Result<()>;
}

impl Output for File {
    fn cut(&mut self) -> io::Result<()> {
        let at = self.stream_position()?;
        self.set_len(at)
    }
}

/// Data is written in pieces of this size.
const PIECE: usize = 1 << 20;

pub struct Mp4<W> {
    file: W,
    /// Not written yet.
    piece: Vec<u8>,
    /// Why no more could be written.
    broken: Option<io::Error>,
    at: u64,
    /// Where the data's box begins.
    start: u64,
    tracks: Vec<Track>,
    /// The track whose data came last.
    last: usize,
}

/// 100 ns to the file's time.
pub fn video_time(ticks: i64) -> u64 {
    (ticks.max(0) as u64 * u64::from(CLOCK) + 5_000_000) / 10_000_000
}

pub fn sized(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let size = 8 + body.iter().map(|b| b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend((size as u32).to_be_bytes());
    out.extend(kind);
    body.iter().for_each(|b| out.extend(*b));
    out
}

/// The configuration of an H.264 track (`avcC`), from its parameter sets: those of the sequence and those
/// of the pictures. None without them.
#[cfg(any(test, feature = "h264"))]
pub fn avc_config(sequence: &[Vec<u8>], picture: &[Vec<u8>]) -> Option<Vec<u8>> {
    let first = sequence.first().filter(|s| s.len() > 3 && !picture.is_empty())?;
    let mut c = vec![1, first[1], first[2], first[3], 0xFF];
    let all = |c: &mut Vec<u8>, sets: &[Vec<u8>]| {
        for set in sets {
            c.extend((set.len() as u16).to_be_bytes());
            c.extend(set);
        }
    };
    c.push(0xE0 | u8::try_from(sequence.len()).ok().filter(|n| *n < 32)?);
    all(&mut c, sequence);
    c.push(picture.len().try_into().ok()?);
    all(&mut c, picture);
    // High and above also say how pictures are stored: 4:2:0 with 8 bits.
    if ![66, 77, 88].contains(&first[1]) {
        c.extend([0xFD, 0xF8, 0xF8, 0]);
    }
    Some(sized(b"avcC", &[&c]))
}

impl<W: Output> Mp4<W> {
    pub fn new(mut file: W, tracks: Vec<Holds>) -> io::Result<Self> {
        let head = sized(b"ftyp", &[b"isom", &512u32.to_be_bytes(), b"isomiso2avc1mp41"]);
        file.write_all(&head)?;
        // The data: how much isn't known yet.
        file.write_all(&[0, 0, 0, 1])?;
        file.write_all(b"mdat")?;
        file.write_all(&[0; 8])?;
        let tracks = tracks.into_iter().map(|holds| Track { holds, sizes: Vec::new(), times: Vec::new(), moved: Vec::new(), keys: Vec::new(), runs: Vec::new(), begins: 0, waits: 0, length: 0, ends: 0 }).collect();
        Ok(Mp4 { file, piece: Vec::with_capacity(PIECE), broken: None, at: head.len() as u64 + 16, start: head.len() as u64, tracks, last: usize::MAX })
    }

    /// The next picture or packet of a track, and how long it stays in the track's own time.
    pub fn add(&mut self, track: usize, data: &[u8], stays: u32, key: bool) -> io::Result<()> {
        self.take(track, data, Piece { stays, key, moved: 0, kind: 0 })
    }

    /// The file begins this far into a track (in the track's own time), after a wait (in 100 ns).
    pub fn begins(&mut self, track: usize, at: u64, waits: i64) {
        let t = &mut self.tracks[track];
        (t.begins, t.waits) = (at, video_time(waits));
    }

    /// How long the file plays so far (100 ns).
    pub fn length(&self) -> i64 {
        let long = self.tracks.iter().map(Track::plays).max().unwrap_or(0);
        (long * 10_000_000 / u64::from(CLOCK)) as i64
    }

    /// The next picture or packet of a track.
    pub fn take(&mut self, track: usize, data: &[u8], piece: Piece) -> io::Result<()> {
        let Piece { stays, key, moved, kind } = piece;
        if let Some(e) = &self.broken {
            return Err(io::Error::new(e.kind(), e.to_string()));
        }
        self.piece.extend(data);
        let t = &mut self.tracks[track];
        match t.runs.last_mut().filter(|r| self.last == track && r.1 < 64 && r.2 == kind) {
            Some(run) => run.1 += 1,
            None => t.runs.push((self.at, 1, kind)),
        }
        t.sizes.push(data.len() as u32);
        if key {
            t.keys.push(t.sizes.len() as u32);
        }
        match t.times.last_mut().filter(|r| r.1 == stays) {
            Some(run) => run.0 += 1,
            None => t.times.push((1, stays)),
        }
        match t.moved.last_mut().filter(|r| r.1 == moved) {
            Some(run) => run.0 += 1,
            None => t.moved.push((1, moved)),
        }
        t.length += u64::from(stays);
        t.ends = t.ends.max(t.length.saturating_add_signed(moved.into()));
        self.at += data.len() as u64;
        self.last = track;
        if self.piece.len() >= PIECE { self.write_piece() } else { Ok(()) }
    }

    fn write_piece(&mut self) -> io::Result<()> {
        let written = self.file.write_all(&self.piece);
        if let Err(e) = &written {
            self.broken = Some(io::Error::new(e.kind(), e.to_string()));
        } else {
            self.piece.clear();
        }
        written
    }

    /// What a track holds, when more is known about it than at first.
    pub fn describe(&mut self, track: usize, holds: Holds) {
        self.tracks[track].holds = holds;
    }

    /// The last picture stays longer.
    pub fn longer(&mut self, track: usize, more: u32) {
        let t = &mut self.tracks[track];
        let Some(run) = t.times.last_mut() else { return };
        t.length += u64::from(more);
        t.ends += u64::from(more);
        if run.0 == 1 {
            run.1 += more;
        } else {
            run.0 -= 1;
            let stays = run.1 + more;
            t.times.push((1, stays));
        }
    }

    /// The file, and why it holds less than it was given if no more could be written.
    pub fn finish(mut self) -> io::Result<(W, Option<io::Error>)> {
        if self.broken.is_none() && self.write_piece().is_ok() {
            match self.close() {
                Ok(()) => return Ok((self.file, None)),
                Err(e) => self.broken = Some(e),
            }
        }
        // The table goes where the last pictures are: the file goes on to here, and no further.
        let end = self.file.stream_position()?;
        let mut table = 0;
        loop {
            let kept = end.saturating_sub(table).min(self.at);
            self.tracks.iter_mut().for_each(|t| t.keep_to(kept));
            let needs = self.table().len() as u64;
            if needs <= table {
                self.at = kept.max(self.start + 16);
                break;
            }
            table = needs;
        }
        if self.tracks.iter().all(|t| t.sizes.is_empty()) {
            return Err(self.broken.unwrap_or_else(|| io::ErrorKind::StorageFull.into()));
        }
        self.close()?;
        Ok((self.file, self.broken))
    }

    fn close(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(self.at))?;
        self.file.write_all(&self.table())?;
        self.file.cut()?;
        self.file.seek(SeekFrom::Start(self.start + 8))?;
        self.file.write_all(&(self.at - self.start).to_be_bytes())?;
        self.file.flush()
    }

    /// What the tracks hold. (A track without anything in it confuses players.)
    fn table(&self) -> Vec<u8> {
        let tracks = || self.tracks.iter().filter(|t| !t.sizes.is_empty());
        let long = tracks().map(Track::plays).max().unwrap_or(0);
        let mut moov = vec![movie_head(long, tracks().count() as u32 + 1)];
        moov.extend(tracks().enumerate().map(|(i, t)| t.told(i as u32 + 1)));
        let moov: Vec<&[u8]> = moov.iter().map(Vec::as_slice).collect();
        sized(b"moov", &moov)
    }
}

const UPRIGHT: [u8; 36] = {
    let mut m = [0; 36];
    (m[1], m[17], m[32]) = (1, 1, 0x40);
    m
};

/// The end of a track's head: nothing is turned, and the pictures' size.
pub fn upright((w, h): (u16, u16)) -> Vec<u8> {
    [&UPRIGHT[..], &pair(u32::from(w) << 16, u32::from(h) << 16)].concat()
}

/// (Version 1: with 64-bit times.)
fn movie_head(long: u64, next: u32) -> Vec<u8> {
    sized(b"mvhd", &[&[1, 0, 0, 0], &[0; 16], &CLOCK.to_be_bytes(), &long.to_be_bytes(), &[0, 1, 0, 0, 1, 0], &[0; 10], &UPRIGHT, &[0; 24], &next.to_be_bytes()])
}

fn table<const N: usize>(kind: &[u8; 4], entries: impl ExactSizeIterator<Item = [u8; N]>) -> Vec<u8> {
    let count = entries.len() as u32;
    let mut all = Vec::with_capacity(entries.len() * N);
    entries.for_each(|e| all.extend(e));
    sized(kind, &[&[0; 4], &count.to_be_bytes(), &all])
}

fn pair(a: u32, b: u32) -> [u8; 8] {
    (u64::from(a) << 32 | u64::from(b)).to_be_bytes()
}

impl Track {
    fn told(&self, id: u32) -> Vec<u8> {
        let plays = self.plays();
        let (sound, seen) = match &self.holds {
            Holds::Video { size, .. } => (false, upright(*size)),
            Holds::Aac { .. } => (true, upright((0, 0))),
            Holds::Copied(c) => (c.sound, c.seen.clone()),
        };
        let loud: [u8; 8] = [0, 0, 0, u8::from(sound), if sound { 1 } else { 0 }, 0, 0, 0];
        let head = sized(b"tkhd", &[&[1, 0, 0, 3], &[0; 16], &id.to_be_bytes(), &[0; 4], &plays.to_be_bytes(), &[0; 8], &loud, &seen]);
        let edits = self.edits(plays);
        let clock = sized(b"mdhd", &[&[1, 0, 0, 0], &[0; 16], &self.clock().to_be_bytes(), &self.length.to_be_bytes(), &[0x55, 0xC4, 0, 0]]);
        let (kind, name): (&[u8; 4], &[u8]) = if sound { (b"soun", b"Sound\0") } else { (b"vide", b"Video\0") };
        let handler = sized(b"hdlr", &[&[0; 8], kind, &[0; 12], name]);
        let about = if sound { sized(b"smhd", &[&[0; 8]]) } else { sized(b"vmhd", &[&[0, 0, 0, 1], &[0; 8]]) };
        let here = sized(b"dinf", &[&sized(b"dref", &[&[0; 4], &[0, 0, 0, 1], &sized(b"url ", &[&[0, 0, 0, 1]])])]);
        let entries = self.holds.entries();
        // (Of plain sound each moment is one, all of the same size.)
        let plain = if let Holds::Copied(c) = &self.holds { c.plain } else { None };
        let times = if plain.is_some() { &vec![(self.length as u32, 1)] } else { &self.times };
        let mut parts = vec![sized(b"stsd", &[&[0; 4], &(entries.len() as u32).to_be_bytes(), &entries.concat()]), table(b"stts", times.iter().map(|t| pair(t.0, t.1)))];
        if self.moved.iter().any(|m| m.1 != 0) {
            // (Version 1: also earlier than decoded.)
            let mut moved = table(b"ctts", self.moved.iter().map(|m| pair(m.0, m.1 as u32)));
            moved[8] = 1;
            parts.push(moved);
        }
        if !sound {
            parts.push(table(b"stss", self.keys.iter().map(|k| k.to_be_bytes())));
        }
        let mut counts: Vec<[u8; 12]> = Vec::new();
        let (mut before, mut sizes) = ((0, 0), self.sizes.iter());
        for (i, run) in self.runs.iter().enumerate() {
            let bytes: u32 = sizes.by_ref().take(run.1 as usize).sum();
            let now = (plain.map_or(run.1, |one| bytes / one), run.2 + 1);
            if now != before {
                before = now;
                let mut e = [0; 12];
                e[..8].copy_from_slice(&pair(i as u32 + 1, now.0));
                e[8..].copy_from_slice(&now.1.to_be_bytes());
                counts.push(e);
            }
        }
        parts.push(table(b"stsc", counts.into_iter()));
        parts.push(match plain {
            Some(one) => sized(b"stsz", &[&[0; 4], &pair(one, self.length as u32)]),
            None => {
                let sizes: Vec<u8> = self.sizes.iter().flat_map(|s| s.to_be_bytes()).collect();
                sized(b"stsz", &[&[0; 8], &(self.sizes.len() as u32).to_be_bytes(), &sizes])
            }
        });
        parts.push(table(b"co64", self.runs.iter().map(|r| r.0.to_be_bytes())));
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let info = sized(b"minf", &[&about, &here, &sized(b"stbl", &parts)]);
        sized(b"trak", &[&head, &edits, &sized(b"mdia", &[&clock, &handler, &info])])
    }

    /// Where in the track the file begins, when that isn't its first moment.
    fn edits(&self, plays: u64) -> Vec<u8> {
        if self.begins == 0 && self.waits == 0 {
            return Vec::new();
        }
        let edit = |long: u64, from: i64| [&long.to_be_bytes()[..], &from.to_be_bytes(), &[0, 1, 0, 0]].concat();
        let wait = if self.waits > 0 { edit(self.waits, -1) } else { Vec::new() };
        let all = [wait, edit(plays - self.waits, self.begins as i64)].concat();
        sized(b"edts", &[&sized(b"elst", &[&[1, 0, 0, 0], &(all.len() as u32 / 20).to_be_bytes(), &all])])
    }
}

/// A piece of an MPEG-4 descriptor.
fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    [&[tag, body.len() as u8], body].concat()
}

const ONE: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];

/// How pictures are coded: `config` is the decoder's configuration box, `matrix` their colour standard (as
/// H.264 numbers them) when it's known.
pub fn video_entry(coded: &[u8; 4], config: &[u8], (w, h): (u16, u16), matrix: Option<u8>) -> Vec<u8> {
    let per_inch = pair(72 << 16, 72 << 16);
    // (All of BT.709, or only that much. From 16 to 235.)
    let colours = matrix.map_or(Vec::new(), |m| {
        let other = if m == 1 { 1 } else { 2 };
        sized(b"colr", &[b"nclx", &[0, other, 0, other, 0, m, 0]])
    });
    sized(coded, &[&ONE, &[0; 16], &w.to_be_bytes(), &h.to_be_bytes(), &per_inch, &[0; 4], &[0, 1], &[0; 32], &[0, 0x18, 0xFF, 0xFF], config, &colours])
}

/// The same for AAC, of `bits` a second (0: unknown).
pub fn aac_entry(config: &[u8], rate: u32, channels: u16, bits: u32) -> Vec<u8> {
    let how = [&[0x40, 0x15, 0, 0, 0][..], &bits.to_be_bytes(), &bits.to_be_bytes(), &descriptor(5, config)].concat();
    let all = [&[0, 0, 0][..], &descriptor(4, &how), &descriptor(6, &[2])].concat();
    let esds = sized(b"esds", &[&[0; 4], &descriptor(3, &all)]);
    sized(b"mp4a", &[&ONE, &[0; 8], &channels.to_be_bytes(), &[0, 16, 0, 0, 0, 0], &(rate << 16).to_be_bytes(), &esds])
}

impl Holds {
    /// What a player needs to know before the first picture or packet.
    fn entries(&self) -> Vec<Vec<u8>> {
        match self {
            Holds::Video { coded, config, size } => vec![video_entry(coded, config, *size, Some(1))],
            Holds::Aac { config, rate, channels, bits } => vec![aac_entry(config, *rate, *channels, *bits)],
            Holds::Copied(c) => c.entries.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4meta::{boxes, inside};

    /// A file on a drive that takes so many bytes.
    struct Drive(io::Cursor<Vec<u8>>, usize);

    impl Write for Drive {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let room = self.1.saturating_sub(self.0.position() as usize).min(data.len());
            if room == 0 && !data.is_empty() {
                return Err(io::ErrorKind::QuotaExceeded.into());
            }
            self.0.write(&data[..room])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Drive {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    impl Output for Drive {
        fn cut(&mut self) -> io::Result<()> {
            let at = self.0.position() as usize;
            self.0.get_mut().truncate(at);
            Ok(())
        }
    }

    /// Whether it's full while pictures come or only at the end.
    #[test]
    fn a_full_drive_keeps_what_fits() {
        for room in [1_500_000, 2_990_000] {
            let video = Holds::Video { coded: b"avc1", config: avc_config(&[vec![0x67, 77, 0, 42, 9]], &[vec![0x68, 1]]).unwrap(), size: (640, 360) };
            let sound = Holds::Aac { config: vec![0x11, 0x90], rate: 48_000, channels: 2, bits: 192_000 };
            let mut mp4 = Mp4::new(Drive(io::Cursor::new(Vec::new()), room), vec![video, sound]).unwrap();
            let mut full = false;
            for i in 0..299u32 {
                full |= mp4.add(0, &[i as u8; 9000], 3000, i % 60 == 0).is_err() || mp4.add(1, &[i as u8; 1000], 1600, true).is_err();
            }
            assert_eq!(full, room == 1_500_000);
            let (file, why) = mp4.finish().unwrap();
            assert_eq!(why.unwrap().kind(), io::ErrorKind::QuotaExceeded);
            let file = file.0.into_inner();
            assert!(file.len() <= room);
            assert_eq!(boxes(&file).map(|b| b.0.to_vec()).collect::<Vec<_>>(), [b"ftyp", b"mdat", b"moov"]);
            let moov = inside(&file, b"moov").unwrap();
            for (track, size) in boxes(moov).filter(|b| b.0 == b"trak").zip([9000, 1000]) {
                let table = ["mdia", "minf", "stbl"].iter().fold(track.1, |d, k| inside(d, k.as_bytes().try_into().unwrap()).unwrap());
                let (places, sizes, times) = (inside(table, b"co64").unwrap(), inside(table, b"stsz").unwrap(), inside(table, b"stts").unwrap());
                let count = number(places, 4) as usize;
                assert!((140..299).contains(&count), "{count}");
                assert_eq!((number(sizes, 8) as usize, number(times, 8) as usize), (count, count));
                let last = u64::from_be_bytes(places[count * 8..][..8].try_into().unwrap()) as usize;
                assert!(file[last..last + size].iter().all(|b| *b == (count - 1) as u8));
            }
        }
    }

    fn number(d: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn a_file_tells_where_everything_is() {
        let video = Holds::Video { coded: b"avc1", config: avc_config(&[vec![0x67, 77, 0, 42, 9]], &[vec![0x68, 1]]).unwrap(), size: (640, 360) };
        let sound = Holds::Aac { config: vec![0x11, 0x90], rate: 48_000, channels: 2, bits: 192_000 };
        let mut mp4 = Mp4::new(Drive(io::Cursor::new(Vec::new()), usize::MAX), vec![video, sound]).unwrap();
        mp4.add(0, b"key", 3000, true).unwrap();
        mp4.add(0, b"next", 3000, false).unwrap();
        mp4.add(1, b"tone", 1024, true).unwrap();
        mp4.add(1, b"tones", 1024, true).unwrap();
        mp4.add(0, b"last", 3000, false).unwrap();
        mp4.longer(0, 90_000);
        let file = mp4.finish().unwrap().0.0.into_inner();
        let all: Vec<_> = boxes(&file).map(|b| (b.0.to_vec(), b.1.len())).collect();
        assert_eq!(all.iter().map(|b| &b.0[..]).collect::<Vec<_>>(), [b"ftyp", b"mdat", b"moov"]);
        assert_eq!(all[1].1, 20);
        let moov = inside(&file, b"moov").unwrap();
        let tables: Vec<&[u8]> = boxes(moov).filter(|b| b.0 == b"trak").map(|t| ["mdia", "minf", "stbl"].iter().fold(t.1, |d, k| inside(d, k.as_bytes().try_into().unwrap()).unwrap())).collect();
        let (v, s) = (tables[0], tables[1]);
        let places = inside(v, b"co64").unwrap();
        let place = |i: usize| u64::from_be_bytes(places[8 + i * 8..16 + i * 8].try_into().unwrap()) as usize;
        assert_eq!((&file[place(0)..][..7], &file[place(1)..][..4]), (&b"keynext"[..], &b"last"[..]));
        // Two pictures of 1/30 s, and one that stayed a second longer.
        let times = inside(v, b"stts").unwrap();
        assert_eq!((number(times, 4), number(times, 8), number(times, 12), number(times, 16), number(times, 20)), (2, 2, 3000, 1, 93_000));
        assert_eq!(number(inside(v, b"stss").unwrap(), 4), 1);
        assert!(inside(s, b"stss").is_none());
        assert_eq!(number(inside(s, b"stsz").unwrap(), 16), 5);
        // The movie is as long as its longest track.
        let head = inside(moov, b"mvhd").unwrap();
        assert_eq!((number(head, 20), number(head, 28)), (CLOCK, 99_000));
    }
}
