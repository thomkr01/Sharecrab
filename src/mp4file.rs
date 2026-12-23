//! Writing MP4 files: one H.264 or H.265 track and any number of AAC tracks, with pictures that stay
//! up unevenly long. What the tracks hold comes last, so nothing is written twice.

use std::io::{self, Seek, SeekFrom, Write};

/// Times in a file, in parts of a second. (100 ns would overflow the 32 bits of older players in 7 minutes.)
const CLOCK: u32 = 90_000;

/// What a track holds.
pub enum Holds {
    /// `config` is the decoder's configuration box, with its head.
    Video { coded: &'static [u8; 4], config: Vec<u8>, size: (u16, u16) },
    /// AAC. `bits` a second.
    Aac { config: Vec<u8>, rate: u32, channels: u16, bits: u32 },
}

struct Track {
    holds: Holds,
    /// Bytes of each picture or packet.
    sizes: Vec<u32>,
    /// How long each stays, one entry for a run of the same.
    times: Vec<(u32, u32)>,
    keys: Vec<u32>,
    /// Where each run of this track's data begins, and how many are in it.
    runs: Vec<(u64, u32)>,
    length: u64,
}

impl Track {
    fn clock(&self) -> u32 {
        match self.holds {
            Holds::Video { .. } => CLOCK,
            Holds::Aac { rate, .. } => rate,
        }
    }

    /// How long it plays, in the file's time.
    fn plays(&self) -> u64 {
        self.length * u64::from(CLOCK) / u64::from(self.clock())
    }
}

pub struct Mp4<W> {
    file: W,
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

fn sized(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
    let size = 8 + body.iter().map(|b| b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend((size as u32).to_be_bytes());
    out.extend(kind);
    body.iter().for_each(|b| out.extend(*b));
    out
}

/// The configuration of an H.264 track (`avcC`), from its parameter sets: those of the sequence and those
/// of the pictures. None without them.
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

impl<W: Write + Seek> Mp4<W> {
    pub fn new(mut file: W, tracks: Vec<Holds>) -> io::Result<Self> {
        let head = sized(b"ftyp", &[b"isom", &512u32.to_be_bytes(), b"isomiso2avc1mp41"]);
        file.write_all(&head)?;
        // The data: how much isn't known yet.
        file.write_all(&[0, 0, 0, 1])?;
        file.write_all(b"mdat")?;
        file.write_all(&[0; 8])?;
        let tracks = tracks.into_iter().map(|holds| Track { holds, sizes: Vec::new(), times: Vec::new(), keys: Vec::new(), runs: Vec::new(), length: 0 }).collect();
        Ok(Mp4 { file, at: head.len() as u64 + 16, start: head.len() as u64, tracks, last: usize::MAX })
    }

    /// The next picture or packet of a track, and how long it stays in the track's own time.
    pub fn add(&mut self, track: usize, data: &[u8], stays: u32, key: bool) -> io::Result<()> {
        self.file.write_all(data)?;
        let t = &mut self.tracks[track];
        match t.runs.last_mut().filter(|r| self.last == track && r.1 < 64) {
            Some(run) => run.1 += 1,
            None => t.runs.push((self.at, 1)),
        }
        t.sizes.push(data.len() as u32);
        if key {
            t.keys.push(t.sizes.len() as u32);
        }
        match t.times.last_mut().filter(|r| r.1 == stays) {
            Some(run) => run.0 += 1,
            None => t.times.push((1, stays)),
        }
        t.length += u64::from(stays);
        self.at += data.len() as u64;
        self.last = track;
        Ok(())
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
        if run.0 == 1 {
            run.1 += more;
        } else {
            run.0 -= 1;
            let stays = run.1 + more;
            t.times.push((1, stays));
        }
    }

    pub fn finish(mut self) -> io::Result<W> {
        // (A track without anything in it confuses players.)
        self.tracks.retain(|t| !t.sizes.is_empty());
        let long = self.tracks.iter().map(Track::plays).max().unwrap_or(0);
        let mut moov = vec![movie_head(long, self.tracks.len() as u32 + 1)];
        moov.extend(self.tracks.iter().enumerate().map(|(i, t)| t.told(i as u32 + 1)));
        let moov: Vec<&[u8]> = moov.iter().map(Vec::as_slice).collect();
        self.file.write_all(&sized(b"moov", &moov))?;
        self.file.seek(SeekFrom::Start(self.start + 8))?;
        self.file.write_all(&(self.at - self.start).to_be_bytes())?;
        self.file.flush()?;
        Ok(self.file)
    }
}

const UPRIGHT: [u8; 36] = {
    let mut m = [0; 36];
    (m[1], m[17], m[32]) = (1, 1, 0x40);
    m
};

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
        let (sound, (w, h)) = match self.holds {
            Holds::Video { size, .. } => (false, size),
            Holds::Aac { .. } => (true, (0, 0)),
        };
        let loud: [u8; 8] = [0, 0, 0, u8::from(sound), if sound { 1 } else { 0 }, 0, 0, 0];
        let wide = pair(u32::from(w) << 16, u32::from(h) << 16);
        let head = sized(b"tkhd", &[&[1, 0, 0, 3], &[0; 16], &id.to_be_bytes(), &[0; 4], &plays.to_be_bytes(), &[0; 8], &loud, &UPRIGHT, &wide]);
        let clock = sized(b"mdhd", &[&[1, 0, 0, 0], &[0; 16], &self.clock().to_be_bytes(), &self.length.to_be_bytes(), &[0x55, 0xC4, 0, 0]]);
        let (kind, name): (&[u8; 4], &[u8]) = if sound { (b"soun", b"Sound\0") } else { (b"vide", b"Video\0") };
        let handler = sized(b"hdlr", &[&[0; 8], kind, &[0; 12], name]);
        let about = if sound { sized(b"smhd", &[&[0; 8]]) } else { sized(b"vmhd", &[&[0, 0, 0, 1], &[0; 8]]) };
        let here = sized(b"dinf", &[&sized(b"dref", &[&[0; 4], &[0, 0, 0, 1], &sized(b"url ", &[&[0, 0, 0, 1]])])]);
        let mut parts = vec![sized(b"stsd", &[&[0; 4], &[0, 0, 0, 1], &self.holds.entry()]), table(b"stts", self.times.iter().map(|t| pair(t.0, t.1)))];
        if !sound {
            parts.push(table(b"stss", self.keys.iter().map(|k| k.to_be_bytes())));
        }
        let mut counts: Vec<[u8; 12]> = Vec::new();
        let mut before = 0;
        for (i, run) in self.runs.iter().enumerate() {
            if run.1 != before {
                before = run.1;
                let mut e = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
                e[..8].copy_from_slice(&pair(i as u32 + 1, run.1));
                counts.push(e);
            }
        }
        parts.push(table(b"stsc", counts.into_iter()));
        let sizes: Vec<u8> = self.sizes.iter().flat_map(|s| s.to_be_bytes()).collect();
        parts.push(sized(b"stsz", &[&[0; 8], &(self.sizes.len() as u32).to_be_bytes(), &sizes]));
        parts.push(table(b"co64", self.runs.iter().map(|r| r.0.to_be_bytes())));
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let info = sized(b"minf", &[&about, &here, &sized(b"stbl", &parts)]);
        sized(b"trak", &[&head, &sized(b"mdia", &[&clock, &handler, &info])])
    }
}

/// A piece of an MPEG-4 descriptor.
fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    [&[tag, body.len() as u8], body].concat()
}

impl Holds {
    /// What a player needs to know before the first picture or packet.
    fn entry(&self) -> Vec<u8> {
        const ONE: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
        match self {
            Holds::Video { coded, config, size: (w, h) } => {
                let per_inch = pair(72 << 16, 72 << 16);
                // The colours the video means: BT.709, 16 to 235.
                let colours = sized(b"colr", &[b"nclx", &[0, 1, 0, 1, 0, 1, 0]]);
                sized(coded, &[&ONE, &[0; 16], &w.to_be_bytes(), &h.to_be_bytes(), &per_inch, &[0; 4], &[0, 1], &[0; 32], &[0, 0x18, 0xFF, 0xFF], config, &colours])
            }
            Holds::Aac { config, rate, channels, bits, .. } => {
                let how = [&[0x40, 0x15, 0, 0, 0][..], &bits.to_be_bytes(), &bits.to_be_bytes(), &descriptor(5, config)].concat();
                let all = [&[0, 0, 0][..], &descriptor(4, &how), &descriptor(6, &[2])].concat();
                let esds = sized(b"esds", &[&[0; 4], &descriptor(3, &all)]);
                sized(b"mp4a", &[&ONE, &[0; 8], &channels.to_be_bytes(), &[0, 16, 0, 0, 0, 0], &(rate << 16).to_be_bytes(), &esds])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4meta::{boxes, inside};

    fn number(d: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn a_file_tells_where_everything_is() {
        let video = Holds::Video { coded: b"avc1", config: avc_config(&[vec![0x67, 77, 0, 42, 9]], &[vec![0x68, 1]]).unwrap(), size: (640, 360) };
        let sound = Holds::Aac { config: vec![0x11, 0x90], rate: 48_000, channels: 2, bits: 192_000 };
        let mut mp4 = Mp4::new(io::Cursor::new(Vec::new()), vec![video, sound]).unwrap();
        mp4.add(0, b"key", 3000, true).unwrap();
        mp4.add(0, b"next", 3000, false).unwrap();
        mp4.add(1, b"tone", 1024, true).unwrap();
        mp4.add(1, b"tones", 1024, true).unwrap();
        mp4.add(0, b"last", 3000, false).unwrap();
        mp4.longer(0, 90_000);
        let file = mp4.finish().unwrap().into_inner();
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
