//! The temporary file of a GIF that is recorded. It says itself what is in it, so the next start can make a GIF
//! of one that was left behind.

use super::{GifRecorder, Style};
use crate::area::Rect;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The temporary file of a recording.
#[derive(Clone)]
pub struct Kept {
    pub path: PathBuf,
    /// Bytes in it so far.
    pub stored: Arc<AtomicU64>,
    /// Where its GIF is written before it comes to its place, and how large that file is.
    pub gif: Option<PathBuf>,
    pub written: Arc<AtomicU64>,
}

impl Kept {
    /// One that isn't there yet.
    pub fn new() -> Kept {
        Kept { path: crate::os::files::working_folder().join(format!("sharecrab-gif-{}.tmp", crate::naming::random_u64())), stored: Default::default(), gif: None, written: Default::default() }
    }
}

const BEGINS: [u8; 4] = *b"gif1";
const DONE: [u8; 4] = *b"done";
const PICTURE: [u8; 4] = *b"pict";
const ENDS: [u8; 4] = *b"ends";
/// Bytes at the beginning, before each picture, and at the end.
pub const HEAD: usize = 16;
const PICTURE_HEAD: usize = 32;
const END: usize = 12;

/// `round`: how round a window's corners are, as in `GifRecorder`.
pub fn head(w: u32, h: u32, round: f32) -> [u8; HEAD] {
    let mut head = [0; HEAD];
    [BEGINS, w.to_le_bytes(), h.to_le_bytes(), round.to_le_bytes()].iter().zip(head.chunks_exact_mut(4)).for_each(|(from, to)| to.copy_from_slice(from));
    head
}

/// What changed, and when (100 ns). So many bytes follow.
pub fn picture_head(rect: Rect, time: i64, bytes: u32) -> [u8; PICTURE_HEAD] {
    let mut head = [0; PICTURE_HEAD];
    let place = [rect.x, rect.y, rect.w, rect.h].map(i32::to_le_bytes);
    [&[PICTURE][..], &place, &[bytes.to_le_bytes()]].concat().iter().zip(head.chunks_exact_mut(4)).for_each(|(from, to)| to.copy_from_slice(from));
    head[24..].copy_from_slice(&time.to_le_bytes());
    head
}

/// False: the file ends before that. (A drive that can't be read is an error: the pictures can still be there.)
fn fill(file: &mut impl Read, to: &mut [u8]) -> Result<bool, String> {
    match file.read_exact(to) {
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(false),
        read => read.map(|()| true).map_err(|e| e.to_string()),
    }
}

/// Where the next picture changed, when, and the difference to the one before.
type Picture = (Rect, i64, Vec<u8>);

/// None: nothing whole comes any more.
fn next(file: &mut impl Read, size: (u32, u32)) -> Result<Option<Picture>, String> {
    let mut head = [0; PICTURE_HEAD];
    if !fill(file, &mut head)? {
        return Ok(None);
    }
    let Some((rect, packed)) = place(&head, size) else { return Ok(None) };
    let mut data = vec![0; packed];
    if !fill(file, &mut data)? {
        return Ok(None);
    }
    let bytes = rect.w as usize * rect.h as usize * 3;
    let change = lz4_flex::block::decompress(&data, bytes).ok().filter(|d| d.len() == bytes);
    Ok(change.map(|change| (rect, i64::from_le_bytes(head[24..].try_into().unwrap_or_default()), change)))
}

/// Where the picture of this head changed, and how many bytes it has. None: it's no such head.
fn place(head: &[u8; PICTURE_HEAD], (w, h): (u32, u32)) -> Option<(Rect, usize)> {
    let word = |i: usize| i32::from_le_bytes(head[i * 4..][..4].try_into().unwrap_or_default());
    let rect = Rect { x: word(1), y: word(2), w: word(3), h: word(4) };
    let within = |at: i32, long: i32, all: u32| at >= 0 && long > 0 && i64::from(at) + i64::from(long) <= i64::from(all);
    if head[..4] != PICTURE || !within(rect.x, rect.w, w) || !within(rect.y, rect.h, h) {
        return None;
    }
    let bytes = rect.w as usize * rect.h as usize * 3;
    let packed = usize::try_from(word(5)).ok().filter(|n| *n <= lz4_flex::block::get_maximum_output_size(bytes))?;
    Some((rect, packed))
}

/// To say something about the pictures that are in it.
fn opened(kept: &Path) -> std::io::Result<File> {
    File::options().write(true).open(kept)
}

/// Its GIF is in its place. (The pictures stay, for the exact copy.)
pub fn say_done(kept: &Path) -> std::io::Result<()> {
    opened(kept)?.write_all(&DONE)
}

pub fn is_done(kept: &Path) -> bool {
    let mut begins = [0; 4];
    File::open(kept).and_then(|mut f| f.read_exact(&mut begins)).is_ok() && begins == DONE
}

/// When the recording was stopped (100 ns), after its last whole picture. (Nothing comes after it.)
pub fn say_end(kept: &Kept, end: i64) -> std::io::Result<()> {
    let mut file = opened(&kept.path)?;
    file.set_len(kept.stored.load(Ordering::Relaxed))?;
    file.seek(SeekFrom::End(0))?;
    file.write_all(&[&ENDS[..], &end.to_le_bytes()].concat())
}

/// None: it broke off before it was stopped.
fn said_end(file: &mut (impl Read + Seek)) -> Option<i64> {
    let mut last = [0; END];
    file.seek(SeekFrom::End(-(END as i64))).ok()?;
    file.read_exact(&mut last).ok()?;
    (last[..4] == ENDS).then(|| i64::from_le_bytes(last[4..].try_into().unwrap_or_default()))
}

/// Makes the GIF of a recording that broke off, from its temporary file. How many pictures there were; without any
/// there's no GIF.
pub fn finish_left(kept: &Path, out: &Path, style: Style) -> Result<u64, String> {
    let mut file = BufReader::new(File::open(kept).map_err(|e| e.to_string())?);
    let mut head = [0; HEAD];
    if !fill(&mut file, &mut head)? || head[..4] != BEGINS {
        return Ok(0);
    }
    let word = |i: usize| -> [u8; 4] { head[i * 4..][..4].try_into().unwrap_or_default() };
    let (w, h) = (u32::from_le_bytes(word(1)), u32::from_le_bytes(word(2)));
    // (No GIF is larger.)
    if w.max(h) > u32::from(u16::MAX) {
        return Err("it says a wrong size".into());
    }
    let mut rec = GifRecorder::new(w, h)?;
    rec.round = f32::from_le_bytes(word(3));
    let (mut now, mut end, mut pictures) = (vec![0; w as usize * h as usize * 4], 0, 0);
    while let Some((rect, time, change)) = next(&mut file, (w, h))? {
        for (y, row) in change.chunks_exact(rect.w as usize * 3).enumerate() {
            let at = ((rect.y as usize + y) * w as usize + rect.x as usize) * 4;
            for (to, by) in now[at..].chunks_exact_mut(4).zip(row.chunks_exact(3)) {
                to.iter_mut().zip(by).for_each(|(to, by)| *to ^= by);
            }
        }
        rec.push(&now, time)?;
        (end, pictures) = (time, pictures + 1);
    }
    if pictures > 0 {
        end = said_end(&mut file).map_or(end, |said| said.max(end));
        if let Err(e) = rec.finish(out, end, style).and_then(|_| reads(out)) {
            let _ = std::fs::remove_file(out);
            return Err(e);
        }
    }
    Ok(pictures)
}

/// Whether a GIF can be read to its end.
fn reads(gif: &Path) -> Result<(), String> {
    let mut all = gif::Decoder::new(BufReader::new(File::open(gif).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())?;
    while all.read_next_frame().map_err(|e| e.to_string())?.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gifrec::tests::MIXED;

    /// Nothing moved any more for some seconds before the stop, and the GIF couldn't be written then.
    #[test]
    fn a_still_end_is_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-still-end-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (whole, made, left) = (dir.join("whole.gif"), dir.join("made.gif"), dir.join("left.tmp"));
        let mut rec = GifRecorder::for_recording(20, 10, Kept::new(), 0.0, None).unwrap();
        (0..3).for_each(|i| rec.push(&[60 * i as u8; 800], i * 1_000_000).unwrap());
        assert!(rec.finish(&dir.join("gone/film.gif"), 50_000_000, MIXED).is_err());
        std::fs::copy(&rec.kept.path, &left).unwrap();
        assert_eq!(finish_left(&left, &made, MIXED), Ok(3));
        let mut rec = GifRecorder::for_recording(20, 10, Kept::new(), 0.0, None).unwrap();
        (0..3).for_each(|i| rec.push(&[60 * i as u8; 800], i * 1_000_000).unwrap());
        rec.finish(&whole, 50_000_000, MIXED).unwrap();
        assert!(std::fs::read(&whole).unwrap() == std::fs::read(&made).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A temporary file that ends anywhere gives the GIF of what is whole in it, and the same one as a recording
    /// that was stopped there.
    #[test]
    fn a_gif_is_made_of_what_was_left() {
        let (w, h) = (96u32, 64u32);
        let picture = |i: u32| -> Vec<u8> {
            (0..w * h).flat_map(|p| if (p % w) / 8 == i { [200, i as u8 * 20, 10, 0] } else { [p as u8, 40, (p / w) as u8 * 3, 0] }).collect()
        };
        let own = |name: &str| std::env::temp_dir().join(format!("sharecrab-left-{name}-{:x}.gif", crate::naming::random_u64()));
        let (whole, made, left) = (own("whole"), own("made"), own("left"));
        let record = |count: u32| {
            let kept = Kept::new();
            let mut rec = GifRecorder::for_recording(w, h, kept.clone(), 8.0, None).unwrap();
            (0..count).for_each(|i| rec.push(&picture(i), i64::from(i) * 1_000_000).unwrap());
            rec.seal().unwrap();
            std::fs::copy(&kept.path, &left).unwrap();
            rec
        };
        let ends: Vec<u64> = (1..=6).map(|n| { drop(record(n)); left.metadata().unwrap().len() }).collect();
        for (n, end) in ends.iter().enumerate() {
            // Just whole, with a piece of the next one, and with the length of more that was never written.
            for (cut, blank) in [(*end, 0), (end + 20, 0), (end + 50, 0), (*end, 5000)] {
                if n + 1 == ends.len() && cut > *end {
                    continue;
                }
                drop(record(6));
                let mut now = std::fs::read(&left).unwrap();
                now.truncate(cut as usize);
                now.extend(vec![0; blank]);
                std::fs::write(&left, now).unwrap();
                assert_eq!(finish_left(&left, &made, MIXED), Ok(n as u64 + 1), "{cut} {blank}");
            }
            let mut rec = GifRecorder::for_recording(w, h, Kept::new(), 8.0, None).unwrap();
            (0..=n as u32).for_each(|i| rec.push(&picture(i), i64::from(i) * 1_000_000).unwrap());
            rec.finish(&whole, n as i64 * 1_000_000, MIXED).unwrap();
            assert!(std::fs::read(&whole).unwrap() == std::fs::read(&made).unwrap(), "{n}");
        }
        // Nothing yet.
        for len in [0, 10, HEAD as u64, HEAD as u64 + 40] {
            drop(record(1));
            File::options().write(true).open(&left).unwrap().set_len(len).unwrap();
            assert_eq!(finish_left(&left, &made, MIXED), Ok(0));
        }
        [whole, made, left].iter().for_each(|p| _ = std::fs::remove_file(p));
    }
}
