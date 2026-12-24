//! An MKV or WebM file for the reader here, without the exact places in its index. The index can name the
//! place of a picture inside its cluster (a part of the file, with its own time). The reader then goes
//! straight there without reading the cluster's time, and can land seconds too late. Without these
//! places it reads the cluster from its start.
//!
//! A file that was cut off ends before it says. The reader takes no such file, so it's told that the size
//! isn't known, and nothing of parts that are missing.

use crate::marks::{elements, find, inside, number, uint, CLUSTER, CUES, HEADER, SEGMENT};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use symphonia::core::io::MediaSource;

const SEEK_HEAD: u32 = 0x114D_9B74;
/// The place of a picture inside its cluster, and an element that says nothing.
const INSIDE: u32 = 0xF0;
const VOID: u8 = 0xEC;
/// An index of more bytes than this is damage.
const MOST: u64 = 64 << 20;

pub struct Source {
    file: File,
    long: u64,
    at: u64,
    /// The bytes that are read as others, in order.
    others: Vec<(u64, u8)>,
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Source> {
        let file = File::open(path)?;
        let long = file.metadata()?.len();
        let mut others: Vec<_> = [places(path), size(path, long), missing(path, long)].into_iter().flatten().flatten().collect();
        others.sort_unstable();
        Ok(Source { file, long, at: 0, others })
    }
}

/// Whether a file ends before it says.
pub fn was_cut(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| size(path, m.len()).is_some())
}

/// The size of everything as one that isn't known, when the file ends before that.
fn size(path: &Path, long: u64) -> Option<Vec<(u64, u8)>> {
    let mut head = find(path, 0, &[], |id, _| id == HEADER)?;
    let at = head.at.checked_add(head.size)?;
    let mut start = Vec::new();
    head.file.seek(SeekFrom::Start(at)).ok()?;
    head.file.take(12).read_to_end(&mut start).ok()?;
    let (_, id) = number(&start, true).filter(|n| n.0 == u64::from(SEGMENT))?;
    let (size, bytes) = number(&start[id..], false)?;
    let at = at + id as u64;
    let ends = (at + bytes as u64).saturating_add(size);
    (ends > long).then(|| (0..bytes).map(|n| (at + n as u64, if n == 0 { 0xFF >> (bytes - 1) } else { 0xFF })).collect())
}

/// The file's list of its parts, with its place and what the places in it are counted from.
fn list(path: &Path) -> Option<(Vec<u8>, u64, u64)> {
    let segment = find(path, 0, &[], |id, _| id != HEADER)?.start;
    let found = find(path, 0, &[], |id, _| [SEEK_HEAD, CLUSTER].contains(&id)).filter(|f| f.id == SEEK_HEAD)?;
    let mut list = Vec::new();
    found.file.take(found.size.min(1 << 16)).read_to_end(&mut list).ok()?;
    Some((list, found.at, segment))
}

/// The names of parts in that list that would come after the end, or end there.
fn missing(path: &Path, long: u64) -> Option<Vec<(u64, u8)>> {
    let (list, at, segment) = list(path)?;
    let name = |part| {
        let there = segment.saturating_add(uint(part, 0x53AC)?);
        let whole = there < long && find(path, there, &[], |_, _| true).is_none_or(|f| f.at.saturating_add(f.size) <= long);
        let id = inside(part, 0x53AB).filter(|id| !whole && !id.is_empty())?;
        Some((at + (id.as_ptr() as usize - list.as_ptr() as usize) as u64, VOID))
    };
    Some(elements(&list).filter_map(|e| name(e.1)).collect())
}

/// An MKV or WebM file without an index, as a recording that was written straight to its end.
#[cfg(target_os = "linux")]
pub fn lacks_index(path: &Path) -> bool {
    find(path, 0, &[], |_, _| true).is_some() && places(path).is_none()
}

/// The ids of all exact places in a file's index. None: it has no index, or isn't an MKV.
fn places(path: &Path) -> Option<Vec<(u64, u8)>> {
    let cues = |id, _: &[u8]| id == CUES;
    // Before the pictures, or where the file's list of its parts says.
    let (mut file, at, long) = match find(path, 0, &[], |id, _| [CUES, CLUSTER].contains(&id)) {
        Some(found) if found.id == CUES => (found.file, found.at, found.size),
        _ => {
            let (list, _, segment) = list(path)?;
            let there = elements(&list).find(|e| inside(e.1, 0x53AB) == Some(&CUES.to_be_bytes())).and_then(|e| uint(e.1, 0x53AC))?;
            let found = find(path, segment.checked_add(there)?, &[], cues)?;
            (found.file, found.at, found.size)
        }
    };
    let mut index = Vec::new();
    file.by_ref().take(long.min(MOST)).read_to_end(&mut index).ok()?;
    let place = |d: &[u8]| at + (d.as_ptr() as usize - index.as_ptr() as usize) as u64;
    let mut ids = Vec::new();
    for (_, point) in elements(&index).filter(|e| e.0 == 0xBB) {
        for (_, track) in elements(point).filter(|e| e.0 == 0xB7) {
            // (An element's id comes right after what is in the one before.)
            let mut id = place(track);
            for (kind, body) in elements(track) {
                if kind == INSIDE {
                    ids.push((id, VOID));
                }
                id = place(body) + body.len() as u64;
            }
        }
    }
    Some(ids)
}

impl Read for Source {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(into)?;
        let end = self.at + read as u64;
        let first = self.others.partition_point(|o| o.0 < self.at);
        for (at, byte) in self.others[first..].iter().take_while(|o| o.0 < end) {
            into[(at - self.at) as usize] = *byte;
        }
        self.at = end;
        Ok(read)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = self.file.seek(to)?;
        Ok(self.at)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        self.file.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.long)
    }
}

#[cfg(test)]
mod tests {
    use crate::testvideos::{el, num, real, temp};
    use crate::vidtools::playback;
    use symphonia::core::formats::{SeekMode, SeekTo};
    use symphonia::core::units::Timestamp;

    /// A picture every half second for 15 s in clusters of 5 s, each picture with its number in it. The
    /// index names only the one at 7.5 s, inside its cluster, and says that it is in the cluster at `cluster`.
    fn file(index_first: bool, cluster: usize) -> std::path::PathBuf {
        let look = el(0xE0, &[num(0xB0, 64), num(0xBA, 64)].concat());
        let track = el(0xAE, &[num(0xD7, 1), num(0x73C5, 1), num(0x83, 1), el(0x86, b"V_VP9"), num(0x23_E383, 500_000_000), look].concat());
        let head = [el(0x1549_A966, &[num(0x2A_D7B1, 1_000_000), real(0x4489, 15_000.), el(0x4D80, b"test"), el(0x5741, b"test")].concat()), el(0x1654_AE6B, &track)].concat();
        let picture = |n: u8, start: u8| el(0xA3, &[&[0x81][..], &(i16::from(n - start) * 500).to_be_bytes(), &[0x80, n, n, n]].concat());
        let clusters: Vec<Vec<u8>> = [0u8, 10, 20].iter().map(|&s| el(0x1F43_B675, &[num(0xE7, u64::from(s) * 500), (s..s + 10).flat_map(|n| picture(n, s)).collect()].concat())).collect();
        // (Sizes and places are always 8 bytes, so they change no other place.)
        let inside = (num(0xE7, 0).len() + 5 * picture(0, 0).len()) as u64;
        let cues = |first: u64| el(0x1C53_BB6B, &el(0xBB, &[num(0xB3, 7500), el(0xB7, &[num(0xF7, 1), num(0xF1, first), num(0xF0, inside)].concat())].concat()));
        let list = |at: u64| el(0x114D_9B74, &el(0x4DBB, &[el(0x53AB, &0x1C53_BB6Bu32.to_be_bytes()), num(0x53AC, at)].concat()));
        let before: usize = clusters[..cluster].iter().map(Vec::len).sum();
        let body = if index_first {
            let index = |first| [head.clone(), cues(first)].concat();
            [index((index(0).len() + before) as u64), clusters.concat()].concat()
        } else {
            let first = list(0).len() + head.len();
            [list((first + clusters.concat().len()) as u64), head, clusters.concat(), cues((first + before) as u64)].concat()
        };
        let to = temp("cues").with_extension("mkv");
        std::fs::write(&to, [el(0x1A45_DFA3, &el(0x4282, b"matroska")), el(0x1853_8067, &body)].concat()).unwrap();
        to
    }

    /// A file that was cut off, with its index behind that: all its whole pictures are read.
    #[test]
    fn a_file_that_was_cut_off_is_read() {
        let to = file(false, 1);
        let whole = std::fs::read(&to).unwrap();
        let pictures = || {
            let mut reader = playback::reader(&to).unwrap();
            std::iter::from_fn(|| reader.next_packet().ok().flatten()).map(|p| p.data[0]).collect::<Vec<_>>()
        };
        assert_eq!(pictures(), (0..30).collect::<Vec<_>>());
        // (In the middle of the index.)
        std::fs::write(&to, &whole[..whole.len() - 3]).unwrap();
        assert_eq!(pictures(), (0..30).collect::<Vec<_>>());
        // (In the middle of the picture with this number.)
        let there = whole.windows(3).position(|d| d == [22; 3]).unwrap();
        std::fs::write(&to, &whole[..=there]).unwrap();
        assert_eq!(pictures(), (0..22).collect::<Vec<_>>());
        assert_eq!(crate::matroska::length(&to), Some(11.));
        std::fs::remove_file(to).unwrap();
    }

    /// The number of a picture is its time in half seconds, whichever way it's reached.
    #[test]
    fn a_jump_lands_on_the_right_time() {
        for (index_first, cluster) in [(true, 1), (false, 1), (true, 2), (false, 2)] {
            let to = file(index_first, cluster);
            let mut reader = playback::reader(&to).unwrap();
            if cluster == 1 {
                reader.seek(SeekMode::Accurate, SeekTo::Timestamp { ts: Timestamp::new(8200), track_id: 1 }).unwrap();
                let p = reader.next_packet().unwrap().unwrap();
                assert_eq!((p.pts.get(), p.data[0]), (8000, 16), "{index_first}");
            }
            // Every fourth one is a key picture. The index can also be wrong about the cluster.
            let clock = reader.tracks()[0].time_base.unwrap();
            for (secs, first) in [(8.9, 16), (14., 28), (3., 4)] {
                let (mut there, at_key) = playback::jump(&to, playback::reader(&to).unwrap(), 1, clock, &|d| d[0].is_multiple_of(4), secs).unwrap();
                let p = there.next_packet().unwrap().unwrap();
                assert_eq!(p.pts.get(), i64::from(p.data[0]) * 500, "{index_first} {cluster} {secs}");
                // (It can be the one that ends where the key picture begins.)
                assert!(if at_key { p.data[0] == first || p.data[0] + 1 == first } else { p.data[0] == 0 }, "{index_first} {cluster} {secs}: {}", p.data[0]);
            }
            std::fs::remove_file(to).unwrap();
        }
    }
}
