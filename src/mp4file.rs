//! Writing MP4 files: one H.264 or H.265 track and any number of AAC tracks, with pictures that stay
//! up unevenly long; or tracks as another file has them. What the tracks hold comes last, so nothing is written twice.
//!
//! A recording is written in parts (`live`): a crash can come at any moment, and what is in the file by then
//! plays. At its end it becomes a file like the others, in which the heads of the parts mean nothing any more.

use crate::mixfirst::Layout;
use crate::mp4meta::Heard;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::time::{Duration, Instant};

/// Times in a file, in parts of a second. (100 ns would overflow the 32 bits of older players in 7 minutes.)
pub const CLOCK: u32 = 90_000;

/// What a track holds.
#[derive(Clone)]
pub enum Holds {
    /// `config` is the decoder's configuration box, with its head.
    Video { coded: &'static [u8; 4], config: Vec<u8>, size: (u16, u16) },
    /// AAC. `bits` a second.
    Aac { config: Vec<u8>, rate: u32, channels: u16, bits: u32 },
    Copied(Copied),
}

/// A track taken over from another file.
#[derive(Clone)]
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
#[derive(Clone, Copy)]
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
    heard: Heard,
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
    /// Of a file in parts: what isn't in one yet.
    next: Next,
}

/// What the next part of a file has of one track.
#[derive(Default)]
struct Next {
    data: Vec<u8>,
    /// The size of each picture or packet, and what else is known of it.
    pieces: Vec<(u32, Piece)>,
    /// When the first one is decoded.
    from: u64,
}

/// A file that is written in parts.
struct Live {
    /// A part is written after so long.
    every: Duration,
    last: Instant,
    /// How many there are.
    parts: u32,
    /// What the file's head says of the tracks.
    head: Vec<u8>,
}

impl Live {
    fn of(every: Duration) -> Live {
        Live { every, last: Instant::now(), parts: 0, head: Vec::new() }
    }
}

/// A recording gets a part this often. As much is lost in a crash, and what the encoders have in hand.
pub const PART: Duration = Duration::from_secs(1);

/// So many bytes at the beginning of a file in parts are for what its tracks hold, which can still change.
const HEAD: usize = 4096;
/// The box that is there until the file is finished, and takes no room of its own then.
const OPEN: [u8; 16] = *b"\0\0\0\x10free\0\0\0\0\0\0\0\0";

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
    /// One that nothing is known of but what it holds.
    fn of(holds: Holds) -> Track {
        Track { holds, heard: Heard::ALWAYS, sizes: Vec::new(), times: Vec::new(), moved: Vec::new(), keys: Vec::new(), runs: Vec::new(), begins: 0, waits: 0, length: 0, ends: 0, next: Next::default() }
    }

    /// One that was read, with where its data is.
    fn again(from: &crate::mp4read::Track) -> Track {
        let mut t = Track::of(Holds::Copied(Copied { sound: from.sound, clock: from.clock, entries: from.entries.clone(), seen: from.seen.clone(), plain: None }));
        t.heard = from.heard;
        let mut ends = 0;
        for s in &from.samples {
            match t.runs.last_mut().filter(|_| s.at == ends) {
                Some(run) => run.1 += 1,
                None => t.runs.push((s.at, 1, 0)),
            }
            ends = s.at + u64::from(s.size);
            t.count(s.size, Piece { stays: s.stays, key: s.key, moved: (s.shown - s.decoded) as i32, kind: 0 });
        }
        t
    }

    /// Counts one more picture or packet of so many bytes.
    fn count(&mut self, size: u32, Piece { stays, key, moved, .. }: Piece) {
        self.sizes.push(size);
        if key {
            self.keys.push(self.sizes.len() as u32);
        }
        match self.times.last_mut().filter(|r| r.1 == stays) {
            Some(run) => run.0 += 1,
            None => self.times.push((1, stays)),
        }
        match self.moved.last_mut().filter(|r| r.1 == moved) {
            Some(run) => run.0 += 1,
            None => self.moved.push((1, moved)),
        }
        self.length += u64::from(stays);
        self.ends = self.ends.max(self.length.saturating_add_signed(moved.into()));
    }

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

    /// What was written so far is on the drive when this returns, and not only on its way there.
    fn keep(&mut self) -> io::Result<()>;
}

impl Output for &mut File {
    fn cut(&mut self) -> io::Result<()> {
        Output::cut(*self)
    }

    fn keep(&mut self) -> io::Result<()> {
        Output::keep(*self)
    }
}

impl Output for File {
    fn cut(&mut self) -> io::Result<()> {
        let at = self.stream_position()?;
        self.set_len(at)
    }

    fn keep(&mut self) -> io::Result<()> {
        self.sync_data()
    }
}

/// A video lasts this long at least, in the file's time. (One that is stopped at once has one picture, and Windows opens
/// no video that is as short as one step of the clock.)
const SHORTEST: u64 = CLOCK as u64 / 30;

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
    live: Option<Live>,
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

/// Whether a file of `live` was never finished.
pub fn is_open(file: &mut File) -> bool {
    let begins = [&first_box()[..], &OPEN].concat();
    let mut there = vec![0; begins.len()];
    file.seek(SeekFrom::Start(0)).is_ok() && file.read_exact(&mut there).is_ok() && there == begins
}

/// Finishes such a file with what it has. Nothing in it is written over but that it's open, and that is
/// put back when the finished file doesn't hold the same.
pub fn mend(file: &mut File) -> io::Result<()> {
    let wrong = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what);
    let end = file.metadata()?.len();
    let mut tracks = crate::mp4read::read(file).ok_or(wrong("it doesn't say what is in it"))?;
    for t in &mut tracks {
        // The last ones can be missing: the drive has a file's length before it has all that is in it.
        if let Some(gone) = t.samples.iter().position(|s| s.at.saturating_add(UNSURE) > end && !is_there(file, s, end)) {
            t.samples.truncate(gone);
        }
        // (One can have stayed longer than its part said.)
        let next: Vec<i64> = t.samples.iter().skip(1).map(|s| s.decoded).collect();
        for (s, next) in t.samples.iter_mut().zip(next) {
            s.stays = u32::try_from(next - s.decoded).map_err(|_| wrong("its times go back"))?;
        }
    }
    if !tracks.iter().any(|t| !t.sound && t.samples.first().is_some_and(|s| s.key)) {
        return Err(wrong("there is no picture in it"));
    }
    let known: Vec<Track> = tracks.iter().map(Track::again).collect();
    let mut whole = Mp4 { file: &mut *file, piece: Vec::new(), broken: None, at: end, start: first_box().len() as u64, tracks: known, last: usize::MAX, live: Some(Live::of(Duration::MAX)) };
    let closed = whole.close();
    let same = |now: Vec<crate::mp4read::Track>| {
        let had = tracks.iter().filter(|t| !t.samples.is_empty());
        now.len() == had.clone().count() && now.iter().zip(had).all(|(a, b)| a.samples == b.samples && a.entries == b.entries)
    };
    let why = match closed {
        Ok(()) if crate::mp4read::read(file).is_some_and(same) => return file.sync_data(),
        Ok(()) => wrong("the finished file isn't whole"),
        Err(e) => e,
    };
    file.seek(SeekFrom::Start(first_box().len() as u64))?;
    file.write_all(&OPEN)?;
    file.set_len(end)?;
    Err(why)
}

/// What is before so many bytes from the end was on the drive for sure when the power went (see `keeper`).
const UNSURE: u64 = 64 << 20;

/// Whether all of a picture or packet was written: no kind begins with four zeros or ends with one.
fn is_there(file: &mut File, s: &crate::mp4read::Sample, end: u64) -> bool {
    let (mut begins, mut ends) = (vec![0; s.size.min(4) as usize], [0]);
    let last = s.at + u64::from(s.size);
    let mut read = |at, to: &mut [u8]| file.seek(SeekFrom::Start(at)).and_then(|_| file.read_exact(to)).is_ok();
    last <= end && read(s.at, &mut begins) && begins.iter().any(|b| *b != 0) && read(last - 1, &mut ends) && ends != [0]
}

fn first_box() -> Vec<u8> {
    sized(b"ftyp", &[b"isom", &512u32.to_be_bytes(), b"isomiso2avc1mp41"])
}

/// A box of so many bytes that says nothing.
fn room(bytes: usize) -> Vec<u8> {
    sized(b"free", &[&vec![0; bytes - 8]])
}

impl<W: Output> Mp4<W> {
    pub fn new(mut file: W, tracks: Vec<Holds>) -> io::Result<Self> {
        let head = first_box();
        file.write_all(&head)?;
        // The data: how much isn't known yet.
        file.write_all(&[0, 0, 0, 1])?;
        file.write_all(b"mdat")?;
        file.write_all(&[0; 8])?;
        Ok(Mp4 { file, piece: Vec::with_capacity(PIECE), broken: None, at: head.len() as u64 + 16, start: head.len() as u64, tracks: tracks.into_iter().map(Track::of).collect(), last: usize::MAX, live: None })
    }

    /// A file that plays up to its last part when it's never finished. A part is written after so long, or when
    /// there's a megabyte for it.
    pub fn live(mut file: W, tracks: Vec<Holds>, every: Duration) -> io::Result<Self> {
        let head = first_box();
        file.write_all(&head)?;
        file.write_all(&OPEN)?;
        file.write_all(&room(HEAD))?;
        Ok(Mp4 { file, piece: Vec::new(), broken: None, at: (head.len() + OPEN.len() + HEAD) as u64, start: head.len() as u64, tracks: tracks.into_iter().map(Track::of).collect(), last: usize::MAX, live: Some(Live::of(every)) })
    }

    /// The sound tracks belong together like this.
    pub fn sounds(mut self, layout: Layout) -> Self {
        let sounds = self.tracks.iter_mut().filter(|t| matches!(t.holds, Holds::Aac { .. }));
        for (n, t) in sounds.enumerate() {
            t.heard = layout.heard(n);
            // (All have the same rate here.)
            if let (0, Holds::Aac { bits, .. }) = (n, &mut t.holds) {
                *bits = layout.states(*bits, *bits);
            }
        }
        self
    }

    /// The next picture or packet of a track, and how long it stays in the track's own time.
    pub fn add(&mut self, track: usize, data: &[u8], stays: u32, key: bool) -> io::Result<()> {
        self.take(track, data, Piece { stays, key, moved: 0, kind: 0 })
    }

    /// The next picture of a track in the file's time, and when it ends (100 ns): counted from the file's beginning,
    /// so that nothing adds up. No data: the one before it stays.
    pub fn until(&mut self, track: usize, data: &[u8], end: i64, key: bool) -> io::Result<()> {
        let at = self.tracks[track].length;
        let stays = u32::try_from(video_time(end).max(at + 1) - at).map_err(|_| io::Error::other("a picture stayed too long"))?;
        if data.is_empty() {
            self.longer(track, stays);
            return Ok(());
        }
        self.add(track, data, stays, key)
    }

    /// How far a track goes, in its own time.
    #[cfg(windows)]
    pub fn reaches(&self, track: usize) -> u64 {
        self.tracks[track].length
    }

    /// The file begins this far into a track (in the track's own time), after a wait (in 100 ns).
    #[cfg(target_os = "linux")]
    pub fn begins(&mut self, track: usize, at: u64, waits: i64) {
        let t = &mut self.tracks[track];
        (t.begins, t.waits) = (at, video_time(waits));
    }

    /// How long the file plays so far (100 ns).
    #[cfg(target_os = "linux")]
    pub fn length(&self) -> i64 {
        let long = self.tracks.iter().map(Track::plays).max().unwrap_or(0);
        (long * 10_000_000 / u64::from(CLOCK)) as i64
    }

    /// The next picture or packet of a track.
    pub fn take(&mut self, track: usize, data: &[u8], piece: Piece) -> io::Result<()> {
        if let Some(e) = &self.broken {
            return Err(io::Error::new(e.kind(), e.to_string()));
        }
        let t = &mut self.tracks[track];
        if let Some(live) = &self.live {
            if t.next.pieces.is_empty() {
                t.next.from = t.length;
            }
            t.next.data.extend(data);
            t.next.pieces.push((data.len() as u32, piece));
            t.count(data.len() as u32, piece);
            let waiting: usize = self.tracks.iter().map(|t| t.next.data.len()).sum();
            return if waiting >= PIECE || live.last.elapsed() >= live.every { self.write_part() } else { Ok(()) };
        }
        self.piece.extend(data);
        match t.runs.last_mut().filter(|r| self.last == track && r.1 < 64 && r.2 == piece.kind) {
            Some(run) => run.1 += 1,
            None => t.runs.push((self.at, 1, piece.kind)),
        }
        t.count(data.len() as u32, piece);
        self.at += data.len() as u64;
        self.last = track;
        if self.piece.len() >= PIECE { self.write_piece() } else { Ok(()) }
    }

    /// Writes what came since the last part as one, each track's by itself. The head comes before the first
    /// one, and again when more is known about a track.
    fn write_part(&mut self) -> io::Result<()> {
        let Some(live) = &mut self.live else { return Ok(()) };
        live.last = Instant::now();
        // (With a head of its own size: a place in it is always as long.)
        let long = part_head(live.parts + 1, &self.tracks, 0).len() as u64;
        let head = part_head(live.parts + 1, &self.tracks, long);
        self.at += long;
        for t in &mut self.tracks {
            let next = std::mem::take(&mut t.next);
            if !next.pieces.is_empty() {
                t.runs.push((self.at, next.pieces.len() as u32, 0));
                self.at += next.data.len() as u64;
                self.piece.extend(next.data);
            }
        }
        if self.piece.is_empty() {
            self.at -= long;
            return Ok(());
        }
        live.parts += 1;
        let written = self.file.write_all(&head).and_then(|()| self.file.write_all(&self.piece)).and_then(|()| self.say_what_is_in_it());
        self.wrote(written)
    }

    /// Of a file in parts: what its tracks hold goes to its beginning, when that is new.
    fn say_what_is_in_it(&mut self) -> io::Result<()> {
        let Some(live) = self.live.as_mut().filter(|_| self.tracks.iter().all(|t| t.holds.known())) else { return Ok(()) };
        let tracks: Vec<Vec<u8>> = self.tracks.iter().enumerate().map(|(i, t)| Track::of(t.holds.clone()).told(i as u32 + 1, t.heard)).collect();
        let mut head = open_head(&tracks);
        // (More than there is room for: then the file only plays once it's finished.)
        if head == live.head || head.len() + 8 > HEAD {
            return Ok(());
        }
        live.head.clone_from(&head);
        head.extend(room(HEAD - head.len()));
        self.file.seek(SeekFrom::Start(self.start + OPEN.len() as u64))?;
        let written = self.file.write_all(&head);
        self.file.seek(SeekFrom::Start(self.at))?;
        written
    }

    fn write_piece(&mut self) -> io::Result<()> {
        if self.live.is_some() {
            return self.write_part();
        }
        let written = self.file.write_all(&self.piece);
        self.wrote(written)
    }

    fn wrote(&mut self, written: io::Result<()>) -> io::Result<()> {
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
        if let Some((_, piece)) = t.next.pieces.last_mut() {
            piece.stays += more;
        }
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
        for i in 0..self.tracks.len() {
            let short = SHORTEST.saturating_sub(self.tracks[i].length);
            if short > 0 && matches!(self.tracks[i].holds, Holds::Video { .. }) {
                self.longer(i, short as u32);
            }
        }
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
        if self.live.is_some() {
            // (Until the table is on the drive, the parts are all there is.)
            self.file.flush()?;
            self.file.keep()?;
        }
        self.file.seek(SeekFrom::Start(self.start))?;
        self.file.write_all(&[&[0, 0, 0, 1], &b"mdat"[..], &(self.at - self.start).to_be_bytes()].concat())?;
        self.file.flush()
    }

    /// What the tracks hold. (A track without anything in it confuses players.)
    fn table(&self) -> Vec<u8> {
        let tracks = || self.tracks.iter().filter(|t| !t.sizes.is_empty());
        let long = tracks().map(Track::plays).max().unwrap_or(0);
        let mut moov = vec![movie_head(long, tracks().count() as u32 + 1)];
        // (Without their mix, the sounds are for themselves.)
        let first = self.tracks.iter().find(|t| t.holds.sound()).is_some_and(|t| !t.sizes.is_empty());
        moov.extend(tracks().enumerate().map(|(i, t)| t.told(i as u32 + 1, if first { t.heard } else { Heard::ALWAYS })));
        let moov: Vec<&[u8]> = moov.iter().map(Vec::as_slice).collect();
        sized(b"moov", &moov)
    }
}

/// The head of a file in parts: what the tracks hold, and that their pictures come later.
fn open_head(tracks: &[Vec<u8>]) -> Vec<u8> {
    let usual: Vec<u8> = (1..=tracks.len() as u32).flat_map(|id| sized(b"trex", &[&[0; 4], &pair(id, 1), &[0; 12]])).collect();
    sized(b"moov", &[&movie_head(0, tracks.len() as u32 + 1), &tracks.concat(), &sized(b"mvex", &[&usual])])
}

/// The head of a part, and the head of its data. The data is so many bytes after the beginning of the part.
fn part_head(number: u32, tracks: &[Track], mut data: u64) -> Vec<u8> {
    // (What a picture is: a key picture, or one that needs others.)
    const KEY: u32 = 0x200_0000;
    const OTHER: u32 = 0x101_0000;
    let mut parts = sized(b"mfhd", &[&pair(0, number)]);
    for (i, t) in tracks.iter().enumerate().filter(|(_, t)| !t.next.pieces.is_empty()) {
        let pieces = &t.next.pieces;
        // What all of them have in common is said once.
        let stays = Some(pieces[0].1.stays).filter(|s| pieces.iter().all(|p| p.1.stays == *s));
        let (moved, keys) = (pieces.iter().any(|p| p.1.moved != 0), pieces.iter().skip(1).any(|p| p.1.key != pieces[pieces.len() - 1].1.key));
        let flags = |key: bool| if key { KEY } else { OTHER }.to_be_bytes();
        let of = 0x2_0020 | if stays.is_some() { 8 } else { 0 };
        let usual = [&pair(of, i as u32 + 1)[..], stays.map(u32::to_be_bytes).as_ref().map_or(&[], |s| &s[..]), &flags(pieces[pieces.len() - 1].1.key)].concat();
        let has = 0x201 | if keys { 0x400 } else { 4 } | if stays.is_none() { 0x100 } else { 0 } | if moved { 0x800 } else { 0 };
        let mut run = [&pair(0x100_0000 | has, pieces.len() as u32)[..], &(data as u32).to_be_bytes()].concat();
        if !keys {
            run.extend(flags(pieces[0].1.key));
        }
        for (size, p) in pieces {
            if stays.is_none() {
                run.extend(p.stays.to_be_bytes());
            }
            run.extend(size.to_be_bytes());
            if keys {
                run.extend(flags(p.key));
            }
            if moved {
                run.extend(p.moved.to_be_bytes());
            }
        }
        let from = [&[1, 0, 0, 0][..], &t.next.from.to_be_bytes()].concat();
        parts.extend(sized(b"traf", &[&sized(b"tfhd", &[&usual]), &sized(b"tfdt", &[&from]), &sized(b"trun", &[&run])]));
        data += t.next.data.len() as u64;
    }
    let bytes: usize = tracks.iter().map(|t| t.next.data.len()).sum();
    let mut head = sized(b"moof", &[&parts]);
    head.extend((bytes as u32 + 8).to_be_bytes());
    head.extend(b"mdat");
    head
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
    fn told(&self, id: u32, heard: Heard) -> Vec<u8> {
        let plays = self.plays();
        let (sound, seen) = match &self.holds {
            Holds::Video { size, .. } => (false, upright(*size)),
            Holds::Aac { .. } => (true, upright((0, 0))),
            Holds::Copied(c) => (c.sound, c.seen.clone()),
        };
        let [group, of_it] = heard.group.to_be_bytes();
        let loud: [u8; 8] = [0, 0, group, of_it, if sound { 1 } else { 0 }, 0, 0, 0];
        let head = sized(b"tkhd", &[&[1, 0, 0, 2 | u8::from(heard.on)], &[0; 16], &id.to_be_bytes(), &[0; 4], &plays.to_be_bytes(), &[0; 8], &loud, &seen]);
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
        // (Without any, every picture would be none, also those in the parts of a file.)
        if !sound && !self.sizes.is_empty() {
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
/// H.264 numbers them) when it's known, and `transfer` what their numbers mean as light.
pub fn video_entry(coded: &[u8; 4], config: &[u8], (w, h): (u16, u16), matrix: Option<u8>, transfer: Option<u8>) -> Vec<u8> {
    let per_inch = pair(72 << 16, 72 << 16);
    // (All of BT.709, or only that much. From 16 to 235.)
    let hdr = transfer.filter(|t| crate::hdrfilm::Light::of(Some(*t)).is_some());
    let colours = matrix.or(hdr.map(|_| 9)).map_or(Vec::new(), |m| {
        let other = if m == 1 { 1 } else { 2 };
        sized(b"colr", &[b"nclx", &[0, hdr.map_or(other, |_| 9), 0, hdr.unwrap_or(other), 0, m, 0]])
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
    /// Whether a player could already begin with it.
    fn known(&self) -> bool {
        !matches!(self, Holds::Video { config, .. } if config.is_empty())
    }

    fn sound(&self) -> bool {
        matches!(self, Holds::Aac { .. } | Holds::Copied(Copied { sound: true, .. }))
    }

    /// What a player needs to know before the first picture or packet.
    fn entries(&self) -> Vec<Vec<u8>> {
        match self {
            Holds::Video { coded, config, size } => vec![video_entry(coded, config, *size, Some(1), None)],
            Holds::Aac { config, rate, channels, bits } => vec![aac_entry(config, *rate, *channels, *bits)],
            Holds::Copied(c) => c.entries.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::avc_config;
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

        fn keep(&mut self) -> io::Result<()> {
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

    fn film(file: File, live: bool, end: bool) -> (File, u32) {
        let config = || avc_config(&[vec![0x67, 77, 0, 42, 9]], &[vec![0x68, 1]]).unwrap();
        let video = |config| Holds::Video { coded: b"avc1", config, size: (640, 360) };
        let tracks = vec![video(Vec::new()), Holds::Aac { config: vec![0x11, 0x90], rate: 48_000, channels: 2, bits: 192_000 }];
        // (A part for each thing that comes: the shortest there are, and more of them than in any recording.)
        let mut mp4 = if live { Mp4::live(file, tracks, Duration::ZERO) } else { Mp4::new(file, tracks) }.unwrap();
        mp4.add(1, &[7; 90], 1024, true).unwrap();
        mp4.describe(0, video(config()));
        for i in 0..40u32 {
            mp4.add(0, &[i as u8 + 1; 200], 3000 + i % 3, i % 10 == 0).unwrap();
            if i % 7 == 3 {
                mp4.longer(0, 90_000);
            }
            if i % 2 == 0 {
                mp4.add(1, &[i as u8 + 1; 100], 1024, true).unwrap();
            }
        }
        let head = mp4.live.as_ref().map_or(0, |l| l.head.len()) as u32;
        (if end { mp4.finish().unwrap().0 } else { mp4.file }, head)
    }

    fn own_file(what: &str) -> (std::path::PathBuf, File) {
        let path = std::env::temp_dir().join(format!("sharecrab-{what}-{:x}.mp4", crate::naming::random_u64()));
        (path.clone(), File::options().read(true).write(true).create_new(true).open(path).unwrap())
    }

    /// What the tracks have, without where it is.
    fn holds(file: &mut File) -> Vec<Vec<(u32, i64, i64, u32, bool, u8)>> {
        let tracks = crate::mp4read::read(file).unwrap();
        let mut first = |s: &crate::mp4read::Sample| {
            let mut data = vec![0; s.size as usize];
            file.seek(SeekFrom::Start(s.at)).unwrap();
            file.read_exact(&mut data).unwrap();
            assert!(data.iter().all(|b| *b == data[0]));
            data[0]
        };
        tracks.iter().map(|t| t.samples.iter().map(|s| (s.size, s.decoded, s.shown, s.stays, s.key, first(s))).collect()).collect()
    }

    /// Written in parts or not: once it's finished, the file is the same kind and holds the same.
    #[test]
    fn a_file_in_parts_ends_as_any_other() {
        let ((one, plain), (two, live)) = (own_file("plain"), own_file("parts"));
        let (mut plain, (mut live, head)) = (film(plain, false, true).0, film(live, true, true));
        assert!(!is_open(&mut live) && holds(&mut plain) == holds(&mut live));
        for path in [&one, &two] {
            assert_eq!(boxes(&std::fs::read(path).unwrap()).map(|b| b.0.to_vec()).collect::<Vec<_>>(), [b"ftyp", b"mdat", b"moov"]);
        }
        // There is a lot of room at the beginning for what else is found out about the tracks.
        assert!((500..HEAD as u32 / 2).contains(&head), "{head}");
        [one, two].iter().for_each(|p| std::fs::remove_file(p).unwrap());
    }

    /// Cut off at any place: everything that is whole by then is there, before and after it's mended.
    #[test]
    fn a_file_that_was_cut_off_is_mended() {
        let (path, file) = own_file("cut");
        let (mut file, _) = film(file, true, false);
        let (all, long) = (std::fs::read(&path).unwrap(), file.metadata().unwrap().len());
        let mut whole = holds(&mut file);
        // (One that stayed longer than its part said goes on to the next one then.)
        for t in &mut whole {
            (1..t.len()).for_each(|i| t[i - 1].3 = (t[i].1 - t[i - 1].1) as u32);
        }
        let mut before = 0;
        // (Blank: the drive had the length, but not yet what is in it.)
        for (end, blank) in (4200..long).step_by(37).flat_map(|end| [(end, false), (end, true)]).chain([(long, false)]) {
            let mut now = all[..end as usize].to_vec();
            if blank {
                now.resize(all.len(), 0);
            }
            std::fs::write(&path, &now).unwrap();
            let mut file = File::options().read(true).write(true).open(&path).unwrap();
            assert!(is_open(&mut file));
            if mend(&mut file).is_err() {
                // (Nothing of a picture yet. Then not a byte is changed.)
                assert!(before == 0 && std::fs::read(&path).unwrap() == now, "at {end}");
                continue;
            }
            let has = holds(&mut file);
            for (now, whole) in has.iter().zip(&whole) {
                let last = now.len() - 1;
                // (How long the last one stayed isn't known.)
                assert!(now[..last] == whole[..last] && now[last].5 == whole[last].5, "at {end}");
            }
            let count = has.iter().map(Vec::len).sum::<usize>();
            assert!(count >= before, "{count} after {before} at {end}");
            before = if blank { before } else { count };
            assert!(!is_open(&mut file) && std::fs::read(&path).unwrap()[4200.min(end as usize)..end as usize] == all[4200.min(end as usize)..end as usize]);
        }
        assert_eq!(before, whole.iter().map(Vec::len).sum::<usize>());
        std::fs::remove_file(&path).unwrap();
    }
}
