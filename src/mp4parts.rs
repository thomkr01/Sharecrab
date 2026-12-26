//! A recording from what Windows' writers make of it while it goes on: the pictures come as an MP4 in parts,
//! and each sound track as AAC packets with a head each (ADTS). Here they become one file of `Mp4::live`.

use crate::mp4file::{Holds, Mp4, Output};
use crate::mp4meta::{boxes, inside, u32_at};
use crate::mp4read::Index;
use std::collections::VecDeque;
use std::io;
use std::ops::Range;

/// More than this isn't a part of a video that comes as it's made.
const MOST: usize = 256 << 20;

fn wrong(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Cuts a file that only grows at its end into its head and its parts, each once it's finished.
#[derive(Default)]
struct Cutter {
    /// What came after the last finished one, and where that begins.
    open: Vec<u8>,
    base: u64,
}

impl Cutter {
    /// So many bytes for this place. (A writer comes back to the open part, for its size.)
    fn write(&mut self, at: u64, d: &[u8]) -> io::Result<()> {
        // (At its end it puts the length into the head, which is of no use here.)
        let Some(from) = at.checked_sub(self.base) else { return Ok(()) };
        let end = usize::try_from(from).ok().and_then(|from| from.checked_add(d.len())).filter(|end| *end <= MOST).ok_or(wrong("a part is too big"))?;
        if self.open.len() < end {
            self.open.resize(end, 0);
        }
        self.open[end - d.len()..end].copy_from_slice(d);
        Ok(())
    }

    /// The next finished one: where it begins, its bytes, and where in them its `moof` box is (None: the head).
    fn next(&mut self) -> Option<(u64, Vec<u8>, Option<Range<usize>>)> {
        let (mut end, mut moof) = (0, None);
        loop {
            let size = u32_at(&self.open, end)? as usize;
            let kind: [u8; 4] = self.open.get(end + 4..end + 8)?.try_into().ok()?;
            // (The head is finished once a part begins.)
            if &kind == b"moof" && end > 0 {
                break;
            }
            let (head, size) = if size == 1 { (16, u64::from_be_bytes(self.open.get(end + 8..end + 16)?.try_into().ok()?) as usize) } else { (8, size) };
            // (No size yet: the writer comes back for it.)
            if size < head || size > self.open.len() - end {
                return None;
            }
            if &kind == b"moof" {
                moof = Some(end + head..end + size);
            }
            end += size;
            if &kind == b"mdat" && moof.is_some() {
                break;
            }
        }
        let rest = self.open.split_off(end);
        let bytes = std::mem::replace(&mut self.open, rest);
        self.base += end as u64;
        Some((self.base - end as u64, bytes, moof))
    }
}

/// The packets of a sound track as they come, and what isn't a whole one yet.
#[derive(Default)]
struct Packets(Vec<u8>);

impl Packets {
    fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        let Some(head) = self.0.first_chunk::<7>() else { return Ok(None) };
        let size = usize::from(head[3] & 3) << 11 | usize::from(head[4]) << 3 | usize::from(head[5]) >> 5;
        // (Two bytes more where it has a checksum.)
        let long = if head[1] & 1 == 1 { 7 } else { 9 };
        if head[0] != 0xFF || head[1] & 0xF6 != 0xF0 || size < long {
            return Err(wrong("the sound encoder's packets can't be read"));
        }
        if self.0.len() < size {
            return Ok(None);
        }
        let rest = self.0.split_off(size);
        Ok(Some(std::mem::replace(&mut self.0, rest).split_off(long)))
    }
}

/// Moments of sound in a packet of AAC.
const PACKET: u32 = 1024;

/// The file, and what isn't in it yet.
pub struct Joined<W> {
    file: Mp4<W>,
    size: (u16, u16),
    cutter: Cutter,
    index: Option<Index>,
    /// When each picture that is on its way through the writer is shown, and when it ends (100 ns).
    given: VecDeque<(i64, i64)>,
    /// The writer's time of the last picture that came, less the time it was given for.
    off: Option<i64>,
    sounds: Vec<Packets>,
    /// Why nothing more is taken.
    pub broken: Option<String>,
}

impl<W: Output> Joined<W> {
    /// `file` has a picture track that isn't known yet, and so many sound tracks.
    pub fn new(file: Mp4<W>, size: (u16, u16), sounds: usize) -> Joined<W> {
        Joined { file, size, cutter: Cutter::default(), index: None, given: VecDeque::new(), off: None, sounds: (0..sounds).map(|_| Packets::default()).collect(), broken: None }
    }

    /// The tracks that `new` wants: one of pictures, and so many of sound.
    pub fn tracks(size: (u16, u16), sounds: usize) -> Vec<Holds> {
        let sound = || Holds::Aac { config: vec![0x11, 0x90], rate: crate::sound::RATE, channels: 2, bits: 192_000 };
        let picture = Holds::Video { coded: b"avc1", config: Vec::new(), size };
        std::iter::once(picture).chain((0..sounds).map(|_| sound())).collect()
    }

    /// A picture goes to the writer now, and this is how long it's shown. (The writer rounds how long each one stays,
    /// which would add up over hours.)
    pub fn picture(&mut self, begin: i64, end: i64) {
        self.given.push_back((begin, end));
    }

    /// Bytes of the picture writer's file, for this place in it.
    pub fn pictures(&mut self, at: u64, d: &[u8]) -> Result<(), String> {
        self.step(|now| {
            now.cutter.write(at, d)?;
            while let Some((start, bytes, moof)) = now.cutter.next() {
                match moof {
                    None => now.head(&bytes)?,
                    Some(moof) => now.part(start, &bytes, &bytes[moof])?,
                }
            }
            Ok(())
        })
    }

    /// More bytes of a sound track.
    pub fn sound(&mut self, track: usize, d: &[u8]) -> Result<(), String> {
        self.step(|now| {
            now.sounds[track].0.extend(d);
            while let Some(packet) = now.sounds[track].next()? {
                now.file.add(track + 1, &packet, PACKET, true)?;
            }
            Ok(())
        })
    }

    /// (Each says it again, as not everyone looks at the first.)
    fn step(&mut self, step: impl FnOnce(&mut Self) -> io::Result<()>) -> Result<(), String> {
        if self.broken.is_none() {
            self.broken = step(self).err().map(|e| e.to_string());
        }
        self.broken.clone().map_or(Ok(()), Err)
    }

    fn head(&mut self, bytes: &[u8]) -> io::Result<()> {
        let index = inside(bytes, b"moov").and_then(Index::of).ok_or(wrong("the picture writer's file has no head that can be read"))?;
        let entry = index.tracks.iter().find(|t| !t.sound).and_then(|t| t.entries.first()).ok_or(wrong("the picture writer's file has no pictures"))?;
        let coded: &'static [u8; 4] = match entry.get(4..8) {
            Some(b"avc1") => b"avc1",
            Some(b"hvc1") => b"hvc1",
            Some(b"hev1") => b"hev1",
            _ => return Err(wrong("the pictures are of an unknown kind")),
        };
        // (Behind what every kind of picture has.)
        let config = entry.get(86..).and_then(|d| boxes(d).find(|b| [&b"avcC"[..], b"hvcC"].contains(&b.0))).ok_or(wrong("the pictures aren't described"))?;
        let config = [&(config.1.len() as u32 + 8).to_be_bytes()[..], config.0, config.1].concat();
        self.file.describe(0, Holds::Video { coded, config, size: self.size });
        self.index = Some(index);
        Ok(())
    }

    fn part(&mut self, start: u64, bytes: &[u8], moof: &[u8]) -> io::Result<()> {
        let index = self.index.as_mut().ok_or(wrong("a part comes before the head"))?;
        index.part(moof, start).ok_or(wrong("a part can't be read"))?;
        let clock = index.tracks.iter().find(|t| !t.sound).map_or(1, |t| i64::from(t.clock.max(1)));
        for s in index.take_pictures() {
            let from = s.at.checked_sub(start).and_then(|from| usize::try_from(from).ok());
            let data = from.and_then(|from| bytes.get(from..)?.get(..s.size as usize)).ok_or(wrong("a picture isn't in its part"))?;
            if s.shown != s.decoded {
                return Err(wrong("the pictures are out of order"));
            }
            let time = (i128::from(s.shown) * 10_000_000 / i128::from(clock)) as i64;
            let (begin, end) = self.given_for(time).ok_or(wrong("more pictures came than were given"))?;
            // (The one before stays for those that the encoder left out.)
            if crate::mp4file::video_time(begin) > self.file.reaches(0) + 1 && self.off.is_some() {
                self.file.until(0, &[], begin, false)?;
            }
            self.off = Some(time - begin);
            self.file.until(0, data, end, s.key)?;
        }
        Ok(())
    }

    /// Which picture this is, by the writer's time. (An encoder can leave one out.)
    fn given_for(&mut self, time: i64) -> Option<(i64, i64)> {
        let mut now = self.given.pop_front()?;
        // (Its time can drift. From one picture to the next it's right.)
        let at = time - self.off.unwrap_or(time - now.0);
        while self.given.front().is_some_and(|next| (next.0 - at).abs() < (now.0 - at).abs()) {
            now = self.given.pop_front()?;
        }
        Some(now)
    }

    /// The end, once all writers are done. Why the file holds less than it was given, if it does.
    pub fn finish(self) -> Result<(W, Option<String>), String> {
        if !self.given.is_empty() {
            crate::applog::line(&format!("{} pictures of the recording didn't come out of the encoder.", self.given.len()));
        }
        if self.index.is_none() {
            return Err(self.broken.unwrap_or_else(|| "there was no picture".into()));
        }
        let (file, short) = self.file.finish().map_err(|e| format!("Couldn't finish the video: {e}"))?;
        Ok((file, short.map(|e| e.to_string()).or(self.broken)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4file::is_open;
    use std::fs::File;
    use std::time::Duration;

    fn own_file(what: &str) -> (std::path::PathBuf, File) {
        let path = std::env::temp_dir().join(format!("sharecrab-{what}-{:x}.mp4", crate::naming::random_u64()));
        (path.clone(), File::options().read(true).write(true).create_new(true).open(path).unwrap())
    }

    /// Windows' writer puts the sizes in when a box is done, and its file comes in pieces of any size.
    #[test]
    fn pictures_and_sound_come_together() {
        let config = crate::mp4file::sized(b"avcC", &[&[1, 77, 0, 42, 0xFF, 0xE1, 0, 4, 0x67, 77, 0, 42, 1, 0, 2, 0x68, 1]]);
        let (theirs, file) = own_file("theirs");
        let mut from = Mp4::live(file, vec![Holds::Video { coded: b"avc1", config: config.clone(), size: (640, 360) }], Duration::ZERO).unwrap();
        // (It rounds: each picture of a sixtieth is a little too short.)
        for i in 0..100u32 {
            from.add(0, &vec![i as u8 + 1; 300 + i as usize], 1499, i % 30 == 0).unwrap();
        }
        drop(from);
        let theirs_all = std::fs::read(&theirs).unwrap();
        let (ours, file) = own_file("ours");
        let size = (640, 360);
        let mut joined = Joined::new(Mp4::live(file, Joined::<File>::tracks(size, 2), Duration::from_secs(1)).unwrap(), size, 2);
        let packet = |track: u8, n: u8| {
            let long = 7 + 50 + usize::from(n);
            let mut d = vec![0xFF, 0xF1, 0x4C, 0x80 | (long >> 11) as u8, (long >> 3) as u8, (long << 5) as u8 | 0x1F, 0xFC];
            d.resize(long, track * 100 + n + 1);
            d
        };
        for i in 1..=100i64 {
            joined.picture((i - 1) * 10_000_000 / 60, i * 10_000_000 / 60);
        }
        for track in 0..2u8 {
            let all: Vec<u8> = (0..80).flat_map(|n| packet(track, n)).collect();
            all.chunks(61).for_each(|c| joined.sound(track.into(), c).unwrap());
        }
        // The first size of each part comes last.
        let mut at = 0u64;
        for (kind, inner) in boxes(&theirs_all) {
            let whole = &theirs_all[at as usize..][..inner.len() + 8];
            if kind == b"moof" {
                joined.pictures(at, &[0; 4]).unwrap();
                whole[4..].chunks(77).enumerate().for_each(|(n, c)| joined.pictures(at + 4 + n as u64 * 77, c).unwrap());
                joined.pictures(at, &whole[..4]).unwrap();
            } else {
                whole.chunks(99).enumerate().for_each(|(n, c)| joined.pictures(at + n as u64 * 99, c).unwrap());
            }
            at += whole.len() as u64;
        }
        // At its end their writer changes the head.
        joined.pictures(4, b"head").unwrap();
        let (mut file, short) = joined.finish().unwrap();
        assert!(short.is_none() && !is_open(&mut file));
        let tracks = crate::mp4read::read(&mut file).unwrap();
        assert_eq!(tracks.iter().map(|t| t.samples.len()).collect::<Vec<_>>(), [100, 80, 80]);
        let all = std::fs::read(&ours).unwrap();
        for (i, s) in tracks[0].samples.iter().enumerate() {
            assert!(all[s.at as usize..][..s.size as usize].iter().all(|b| usize::from(*b) == i + 1) && s.size as usize == 300 + i);
            assert!((s.decoded - i as i64 * 1500).abs() <= 1 && s.key == (i % 30 == 0), "picture {i} at {}", s.decoded);
        }
        for (track, t) in tracks[1..].iter().enumerate() {
            assert!(t.samples.iter().enumerate().all(|(n, s)| all[s.at as usize] as usize == track * 100 + n + 1 && s.size as usize == 50 + n && s.decoded == n as i64 * 1024));
        }
        assert!(tracks[0].entries[0].windows(config.len()).any(|w| w == config));
        [theirs, ours].iter().for_each(|p| std::fs::remove_file(p).unwrap());
    }

    /// The writer's times drift, and the encoder leaves out two pictures: the others keep their time.
    #[test]
    fn a_picture_that_was_left_out_moves_no_other() {
        let config = crate::mp4file::sized(b"avcC", &[&[1, 77, 0, 42, 0xFF, 0xE1, 0, 4, 0x67, 77, 0, 42, 1, 0, 2, 0x68, 1]]);
        let size = (640, 360);
        let (theirs, file) = own_file("less");
        let mut from = Mp4::live(file, vec![Holds::Video { coded: b"avc1", config, size }], Duration::ZERO).unwrap();
        let came: Vec<u32> = (0..60).filter(|i| ![20, 21].contains(i)).collect();
        for (n, i) in came.iter().enumerate() {
            let next = came.get(n + 1).unwrap_or(&60);
            from.add(0, &[*i as u8 + 1; 50], (next - i) * 1499, *i == 0).unwrap();
        }
        drop(from);
        let (ours, file) = own_file("kept");
        let mut joined = Joined::new(Mp4::live(file, Joined::<File>::tracks(size, 0), Duration::from_secs(1)).unwrap(), size, 0);
        (0..60i64).for_each(|i| joined.picture(i * 10_000_000 / 60, (i + 1) * 10_000_000 / 60));
        joined.pictures(0, &std::fs::read(&theirs).unwrap()).unwrap();
        let (mut file, short) = joined.finish().unwrap();
        assert!(short.is_none());
        let samples = crate::mp4read::read(&mut file).unwrap().remove(0).samples;
        assert_eq!(samples.len(), 58);
        for (s, i) in samples.iter().zip(&came) {
            assert!((s.decoded - i64::from(*i) * 1500).abs() <= 1, "picture {i} at {}", s.decoded);
        }
        [theirs, ours].iter().for_each(|p| std::fs::remove_file(p).unwrap());
    }

    #[test]
    fn what_can_not_be_read_ends_it() {
        let (path, file) = own_file("wrong");
        let size = (64, 64);
        let mut joined = Joined::new(Mp4::live(file, Joined::<File>::tracks(size, 1), Duration::ZERO).unwrap(), size, 1);
        assert!(joined.sound(0, b"nothing like it").is_err() && joined.pictures(0, &[0; 8]).is_err());
        assert!(joined.finish().is_err());
        std::fs::remove_file(path).unwrap();
        assert!(Cutter::default().write(u64::MAX - 3, &[0; 8]).is_err());
    }
}
