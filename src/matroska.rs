//! Copies a part of an MKV or WebM file into a new one of the same kind, with every picture and all
//! sound as they are.

use crate::marks::{elements, first, float, inside, number, uint, BLOCK, CLUSTER, CUES, GROUP, HEADER, SEGMENT, SIMPLE_BLOCK, TRACKS};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const INFO: u32 = 0x1549_A966;
/// How many nanoseconds each step of a time is, and how many steps the file is long.
const SCALE: u32 = 0x2A_D7B1;
const LENGTH: u32 = 0x4489;
/// More than any block has: that's damage.
const MOST: u64 = 256 << 20;

/// An element, with its size in 8 bytes.
pub fn el(id: u32, body: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
    out.extend((body.len() as u64 | 1 << 56).to_be_bytes());
    out.extend(body);
    out
}

pub fn num(id: u32, v: u64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

pub fn real(id: u32, v: f64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

/// How long a file is in seconds, when it says. Otherwise, or when it was cut off, it's read to its last picture.
pub fn length(path: &Path) -> Option<f64> {
    let mut blocks = Blocks::open(path)?;
    let step = blocks.scale as f64 / 1e9;
    if let Some(said) = float(&blocks.info, LENGTH).filter(|l| *l > 0. && l.is_finite() && !crate::mkvcues::was_cut(path)) {
        return Some(said * step);
    }
    let mut end = End::new(&blocks);
    while let Some(b) = blocks.next() {
        end.add(b.time, b.track == blocks.picture);
        blocks.skip(&b);
    }
    Some(end.at() as f64 * step).filter(|_| end.any && blocks.failed.is_none())
}

/// Whether each sound track is one that is played when nobody chooses. None: it's no such file.
pub fn sounds_on(path: &Path) -> Option<Vec<bool>> {
    let tracks = first(path, &[], |id, _| id == TRACKS, 64 << 20)?;
    Some(elements(&tracks).filter(|e| e.0 == 0xAE && uint(e.1, 0x83) == Some(2)).map(|e| uint(e.1, 0x88) != Some(0)).collect())
}

/// The time of the first thing in a file, in seconds. A piece of a longer video can keep its times.
pub fn begins(path: &Path) -> Option<f64> {
    let mut blocks = Blocks::open(path)?;
    Some(blocks.next()?.time as f64 * blocks.scale as f64 / 1e9)
}

/// When its pictures are shown, in seconds and in that order, and whether each is stored before any sound that
/// is heard more than `by` seconds after it. The file is read through for this.
pub fn picture_times(path: &Path, by: f64) -> Option<(Vec<f64>, bool)> {
    let mut blocks = Blocks::open(path)?;
    let step = blocks.scale as f64 / 1e9;
    let of = |kind| elements(&blocks.tracks).filter(|e| e.0 == 0xAE && uint(e.1, 0x83) == Some(kind)).filter_map(|e| uint(e.1, 0xD7)).collect::<Vec<_>>();
    let (pictures, sounds) = (of(1), of(2));
    let (mut times, mut in_step, mut heard) = (Vec::new(), true, 0f64);
    while let Some(b) = blocks.next() {
        let t = b.time as f64 * step;
        if pictures.contains(&b.track) {
            in_step &= t >= heard - by;
            times.push(t);
        } else if sounds.contains(&b.track) {
            heard = heard.max(t);
        }
        blocks.skip(&b);
    }
    times.sort_by(f64::total_cmp);
    blocks.failed.is_none().then_some((times, in_step))
}

/// Where everything ends. The last picture is taken to last as long as the one before, but not more than a
/// second. (They can be stored out of order.)
struct End {
    any: bool,
    last: i64,
    before: Option<i64>,
    sound: i64,
    second: i64,
}

impl End {
    fn new(blocks: &Blocks) -> End {
        End { any: false, last: 0, before: None, sound: 0, second: (1_000_000_000 / blocks.scale) as i64 }
    }

    fn add(&mut self, time: i64, picture: bool) {
        self.any = true;
        if !picture {
            self.sound = self.sound.max(time);
        } else if time > self.last {
            (self.last, self.before) = (time, Some(self.last));
        } else if time < self.last && self.before.is_none_or(|b| time > b) {
            self.before = Some(time);
        }
    }

    fn at(&self) -> i64 {
        (self.last + self.before.map_or(0, |b| self.last - b).min(self.second)).max(self.sound).max(1)
    }
}

/// A picture or a piece of sound.
struct Block {
    track: u64,
    time: i64,
    key: bool,
    /// One in a group is read whole, with the place of its time in it. Of any other one, only the start.
    group: Option<usize>,
    data: Vec<u8>,
    /// How much is still to be read.
    rest: u64,
}

struct Blocks {
    file: BufReader<File>,
    /// How large the file is, and how far it was read.
    size: u64,
    at: u64,
    info: Vec<u8>,
    tracks: Vec<u8>,
    /// Nanoseconds.
    scale: u64,
    /// The first track with pictures.
    picture: u64,
    cluster: i64,
    /// Why the file couldn't be read further, when that isn't its end.
    failed: Option<io::Error>,
}

impl Blocks {
    fn open(path: &Path) -> Option<Blocks> {
        let info = first(path, &[], |id, _| id == INFO, 1 << 20)?;
        let tracks = first(path, &[], |id, _| id == TRACKS, 64 << 20)?;
        let picture = elements(&tracks).filter(|e| e.0 == 0xAE).find(|e| uint(e.1, 0x83) == Some(1)).and_then(|e| uint(e.1, 0xD7))?;
        let scale = uint(&info, SCALE).filter(|s| (1..=1_000_000_000).contains(s)).unwrap_or(1_000_000);
        let file = File::open(path).ok()?;
        let size = file.metadata().ok()?.len();
        Some(Blocks { file: BufReader::new(file), size, at: 0, info, tracks, scale, picture, cluster: 0, failed: None })
    }

    fn read(&mut self, long: u64) -> Option<Vec<u8>> {
        let mut d = Vec::new();
        let done = (&mut self.file).take(long).read_to_end(&mut d);
        self.said(done)?;
        self.at += d.len() as u64;
        (d.len() as u64 == long).then_some(d)
    }

    fn said<T>(&mut self, done: io::Result<T>) -> Option<T> {
        done.map_err(|e| self.failed = Some(e)).ok()
    }

    fn pass(&mut self, long: u64) -> Option<()> {
        let done = self.file.seek_relative(i64::try_from(long).ok()?);
        self.said(done)?;
        self.at += long;
        Some(())
    }

    /// An id, with the bits that say how long it is, or a size (None: it isn't known).
    fn number(&mut self, id: bool) -> Option<Option<u64>> {
        let mut d = self.read(1)?;
        d.extend(self.read(d[0].leading_zeros().min(7).into())?);
        Some(number(&d, id).map(|n| n.0))
    }

    /// The next block. None at the end, which is also where a file was cut off or is damaged.
    fn next(&mut self) -> Option<Block> {
        loop {
            let id = u32::try_from(self.number(true)??).ok()?;
            let size = self.number(false)?;
            if [SEGMENT, CLUSTER].contains(&id) {
                continue;
            }
            let size = size.filter(|s| *s <= self.size - self.at.min(self.size))?;
            match id {
                0xE7 if size <= 8 => {
                    let time = self.read(size)?.iter().fold(0, |n, b| n << 8 | u64::from(*b));
                    // (A later one is damage.)
                    self.cluster = i64::try_from(time).ok().filter(|t| *t < i64::MAX / 4)?;
                }
                GROUP if size <= MOST => {
                    let data = self.read(size)?;
                    let Some(block) = inside(&data, BLOCK) else { continue };
                    let place = block.as_ptr() as usize - data.as_ptr() as usize;
                    let Some((track, long, time, _)) = start(block) else { continue };
                    // (One that names no other picture needs none.)
                    let key = inside(&data, 0xFB).is_none();
                    return Some(Block { track, time: self.cluster + time, key, group: Some(place + long), data, rest: 0 });
                }
                SIMPLE_BLOCK if size <= MOST => {
                    let data = self.read(size.min(12))?;
                    let rest = size - data.len() as u64;
                    let Some((track, _, time, flags)) = start(&data) else {
                        self.pass(rest)?;
                        continue;
                    };
                    return Some(Block { track, time: self.cluster + time, key: flags & 0x80 != 0, group: None, data, rest });
                }
                _ => self.pass(size)?,
            }
        }
    }

    fn skip(&mut self, b: &Block) -> Option<()> {
        self.pass(b.rest)
    }

    /// The whole element of a block, and the place of its time in it.
    fn whole(&mut self, mut b: Block) -> Option<(Vec<u8>, usize)> {
        b.data.extend(self.read(b.rest)?);
        let place = b.group.or_else(|| number(&b.data, false).map(|n| n.1))?;
        let id = if b.group.is_some() { GROUP } else { SIMPLE_BLOCK };
        // (An id of one byte and a size of 8.)
        Some((el(id, &b.data), place + 9))
    }
}

/// A block's track, the length of that, its time after its cluster's and its flags.
fn start(block: &[u8]) -> Option<(u64, usize, i64, u8)> {
    let (track, long) = number(block, false)?;
    let [a, b, flags] = block.get(long..long + 3)?.try_into().ok()?;
    Some((track, long, i16::from_be_bytes([a, b]).into(), flags))
}

/// Copies what plays from `start` to `end` seconds (`end` <= `start`: to the end). It begins at the key
/// picture at or before `start`. How long it is, in seconds, and whether nothing
/// is missing: a file can be cut off or damaged before its end.
pub fn copy(from: &Path, to: &Path, start: f64, end: f64) -> Result<(f64, bool), String> {
    let open = || Blocks::open(from).ok_or("This video can't be read.");
    let mut blocks = open()?;
    let step = blocks.scale as f64 / 1e9;
    let until = if end > start { (end / step).round() as i64 } else { i64::MAX };
    let start = (start / step).round() as i64;
    let (mut key, mut sound, mut ends) = (None, None::<i64>, End::new(&blocks));
    while let Some(b) = blocks.next() {
        let picture = b.track == blocks.picture;
        ends.add(b.time, picture);
        // (Those shown before a key picture can be stored after it, so only a later one ends this.)
        if picture && b.key {
            if b.time > start && key.is_some() {
                break;
            }
            key = Some(b.time);
        }
        if !picture && b.time >= start {
            sound = Some(sound.map_or(b.time, |s| s.min(b.time)));
        }
        blocks.skip(&b);
    }
    if let Some(e) = blocks.failed {
        return Err(format!("Couldn't read the file: {e}"));
    }
    let key = key.ok_or("There is no picture in this video that can be started at.")?;
    if start > ends.at() {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    if key >= until {
        return Err("There is no picture in that part.".into());
    }
    // (Where the first picture comes later than the start, the sound before it isn't lost.)
    let begin = sound.map_or(key, |s| s.min(key));
    let mut blocks = open()?;
    let made = File::create(to).map_err(|e| format!("Couldn't create the file: {e}"))?;
    let part = Part { out: BufWriter::new(made), at: 0, cluster: Vec::new(), time: 0, cues: Vec::new(), ends: End::new(&blocks) };
    let (steps, all) = part.write(&mut blocks, from, (begin, until)).map_err(|e| format!("Couldn't copy the video: {e}"))?;
    Ok((steps as f64 * step, all))
}

/// The new file.
struct Part {
    out: BufWriter<File>,
    /// How much of the segment is written.
    at: u64,
    /// What isn't written yet, and its time.
    cluster: Vec<u8>,
    time: i64,
    cues: Vec<u8>,
    ends: End,
}

impl Part {
    /// Its length, and whether nothing is missing: a file can be cut off or damaged before the end.
    fn write(mut self, blocks: &mut Blocks, from: &Path, (key, until): (i64, i64)) -> io::Result<(i64, bool)> {
        let header = first(from, &[], |id, _| id == HEADER, 4096).ok_or(io::ErrorKind::InvalidData)?;
        self.out.write_all(&el(HEADER, &header))?;
        let segment = self.out.stream_position()?;
        self.out.write_all(&el(SEGMENT, &[]))?;
        // (Written again at the end, with the same size.)
        let tracks = el(TRACKS, &blocks.tracks);
        let top = top(blocks, 0, 0.);
        self.add(&top)?;
        self.add(&tracks)?;
        let far = (5_000_000_000 / blocks.scale) as i64;
        // Pictures after the end that some before it may still need.
        let mut later = Vec::new();
        // (Nothing after the first picture past the end is missed.)
        let (mut all, mut past) = (true, false);
        loop {
            let Some(b) = blocks.next() else {
                all = past || blocks.at >= blocks.size;
                break;
            };
            let picture = b.track == blocks.picture;
            if picture && b.time.saturating_sub(until) > far {
                past = true;
                break;
            }
            if b.time < key || (!picture && b.time >= until) {
                blocks.skip(&b);
                continue;
            }
            let (time, is_key) = (b.time - key, picture && b.key);
            let after = b.time >= until;
            past |= after;
            let Some((data, place)) = blocks.whole(b) else {
                all = past;
                break;
            };
            if after {
                later.push((time, data, place));
                continue;
            }
            if picture {
                for (time, data, place) in later.drain(..) {
                    self.block(blocks.picture, time, (true, false), data, place)?;
                }
            }
            self.block(blocks.picture, time, (picture, is_key), data, place)?;
        }
        if let Some(e) = blocks.failed.take() {
            return Err(e);
        }
        self.close()?;
        let cues = self.at;
        let list = el(CUES, &std::mem::take(&mut self.cues));
        self.add(&list)?;
        // (The last picture stands until the next one, which isn't here, or as long as the file says.)
        let said = float(&blocks.info, LENGTH).filter(|_| all && !crate::mkvcues::was_cut(from)).map_or(0, |l| l as i64);
        let length = self.ends.at().max(if past { until } else { said.min(until) } - key);
        self.out.seek(SeekFrom::Start(segment + 4))?;
        self.out.write_all(&(self.at | 1 << 56).to_be_bytes())?;
        self.out.write_all(&self::top(blocks, cues, length as f64))?;
        self.out.flush()?;
        Ok((length, all))
    }

    fn add(&mut self, d: &[u8]) -> io::Result<()> {
        self.at += d.len() as u64;
        self.out.write_all(d)
    }

    fn block(&mut self, track: u64, time: i64, (picture, key): (bool, bool), mut data: Vec<u8>, place: usize) -> io::Result<()> {
        // (A block's time is given in 16 bits, from its cluster's.)
        if self.cluster.is_empty() || key || self.cluster.len() > 5 << 20 || !(-30_000..30_000).contains(&(time - self.time)) {
            self.close()?;
            self.time = time;
            self.cluster = num(0xE7, time as u64);
            if key {
                self.cues.extend(el(0xBB, &[num(0xB3, time as u64), el(0xB7, &[num(0xF7, track), num(0xF1, self.at)].concat())].concat()));
            }
        }
        data[place..place + 2].copy_from_slice(&((time - self.time) as i16).to_be_bytes());
        self.cluster.extend(data);
        self.ends.add(time, picture);
        Ok(())
    }

    fn close(&mut self) -> io::Result<()> {
        let cluster = std::mem::take(&mut self.cluster);
        if cluster.is_empty() { Ok(()) } else { self.add(&el(CLUSTER, &cluster)) }
    }
}

/// What comes before the tracks: where to find the rest, and what is said of the whole file.
fn top(blocks: &Blocks, cues: u64, length: f64) -> Vec<u8> {
    let kept = elements(&blocks.info).filter(|e| [0x7BA9, 0x4D80, 0x5741].contains(&e.0)).flat_map(|(id, d)| el(id, d));
    let info: Vec<u8> = num(SCALE, blocks.scale).into_iter().chain(real(LENGTH, length)).chain(kept).collect();
    let info = el(INFO, &info);
    let places = |info: u64, tracks: u64| el(0x114D_9B74, &[(INFO, info), (TRACKS, tracks), (CUES, cues)].iter().flat_map(|(id, at)| el(0x4DBB, &[el(0x53AB, &id.to_be_bytes()), num(0x53AC, *at)].concat())).collect::<Vec<_>>());
    let long = places(0, 0).len() as u64;
    [places(long, long + info.len() as u64), info].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every block of a file: its track, its time, whether it's a key picture, and what's in it.
    fn all(file: &Path) -> Vec<(u64, i64, bool, Vec<u8>)> {
        let mut blocks = Blocks::open(file).unwrap();
        std::iter::from_fn(|| {
            let b = blocks.next()?;
            let (track, time, key) = (b.track, b.time, b.key);
            let (data, place) = blocks.whole(b)?;
            Some((track, time, key, data[place + 2..].to_vec()))
        }).collect()
    }

    /// Pictures stored out of order and in groups, sound, a part that isn't known, and sizes that aren't:
    /// a part has all that plays in it as it was, and the places its index names are right.
    #[test]
    fn a_part_has_the_same_blocks() {
        let track = |n: u64, kind: u64, codec: &[u8]| el(0xAE, &[num(0xD7, n), num(0x83, kind), el(0x86, codec)].concat());
        let tracks = el(TRACKS, &[track(1, 2, b"A_OPUS"), track(2, 1, b"V_VP9")].concat());
        let block = |track: u8, time: i16, flags: u8| [&[0x80 + track][..], &time.to_be_bytes(), &[flags, track, time as u8, 7]].concat();
        // (Each second has a key picture, then one at 0.8 s that those before it need.)
        let second = |n: u64| {
            let mut d = [num(0xE7, n * 1000), el(SIMPLE_BLOCK, &block(1, 0, 0x80)), el(SIMPLE_BLOCK, &block(2, 0, 0x80)), el(0xEC, &[SIMPLE_BLOCK as u8; 30])].concat();
            d.extend(el(GROUP, &[num(0x9B, 200), el(BLOCK, &block(2, 800, 0)), num(0xFB, 1)].concat()));
            for t in [200, 400, 600] {
                d.extend(el(SIMPLE_BLOCK, &block(2, t, 0)));
                d.extend(el(SIMPLE_BLOCK, &block(1, t, 0x80)));
            }
            d
        };
        let file = std::env::temp_dir().join(format!("sharecrab-blocks-{:x}.webm", crate::naming::random_u64()));
        let to = file.with_extension("part.webm");
        for known in [true, false] {
            let size = |mut e: Vec<u8>| {
                if !known {
                    e[5..12].fill(0xFF);
                }
                e
            };
            let info = el(INFO, &[num(SCALE, 1_000_000), if known { real(LENGTH, 5000.) } else { Vec::new() }, el(0x4D80, b"test"), el(0x5741, b"test")].concat());
            let clusters: Vec<u8> = (0..5).flat_map(|n| size(el(CLUSTER, &second(n)))).collect();
            let whole = [el(HEADER, &el(0x4282, b"webm")), size(el(SEGMENT, &[info, tracks.clone(), clusters].concat()))].concat();
            std::fs::write(&file, &whole).unwrap();
            assert_eq!((crate::vidtools::part_ext(&file), length(&file)), ("webm", Some(5.)));
            assert_eq!(copy(&file, &to, 1.5, 3.5), Ok((3.2, true)));
            let (from, made) = (all(&file), all(&to));
            // The picture at 3.8 s stays, as that at 3.2 and 3.4 s need it.
            let wanted: Vec<_> = from.iter().filter(|b| b.1 >= 1000 && (b.1 < 3500 || b.1 == 3800)).map(|b| (b.0, b.1 - 1000, b.2, b.3.clone())).collect();
            assert_eq!(made, wanted);
            assert_eq!(length(&to), Some(3.2));
            // What the index names is there.
            let d = std::fs::read(&to).unwrap();
            let segment = inside(&d, SEGMENT).unwrap();
            let at = |place: u64| elements(&segment[place as usize..]).next().unwrap();
            let named: Vec<u32> = elements(inside(segment, 0x114D_9B74).unwrap()).map(|e| at(uint(e.1, 0x53AC).unwrap()).0).collect();
            assert_eq!(named, [INFO, TRACKS, CUES]);
            for (n, cue) in elements(inside(segment, CUES).unwrap()).enumerate() {
                let (id, cluster) = at(uint(inside(cue.1, 0xB7).unwrap(), 0xF1).unwrap());
                assert_eq!((id, uint(cluster, 0xE7), uint(cue.1, 0xB3)), (CLUSTER, Some(n as u64 * 1000), Some(n as u64 * 1000)));
            }
            // (The first sound comes before its picture.)
            assert_eq!(elements(segment).filter(|e| e.0 == CLUSTER).count(), 4);
            copy(&file, &to, 60., 0.).unwrap_err();
            // Cut off in a block, it goes as far as there are whole ones.
            std::fs::write(&file, &whole[..whole.len() - 3]).unwrap();
            assert_eq!(copy(&file, &to, 3., 0.), Ok((2., false)));
            assert!(copy(&file, &to, 1., 3.).unwrap().1, "the part is whole");
        }
        // Sound that comes late takes no picture after the end along, and one that goes on longer than the
        // pictures counts. Times that aren't exact as a float start at their picture, and a damaged one ends it.
        let info = el(INFO, &num(SCALE, 1_000_000));
        let simple = |b: Vec<u8>| el(SIMPLE_BLOCK, &b);
        let one = [num(0xE7, 0), simple(block(1, 0, 0x80)), simple(block(2, 1500, 0x80)), simple(block(2, 3300, 0x80)), simple(block(2, 3400, 0)), simple(block(2, 3500, 0)), simple(block(1, 3350, 0x80)), simple(block(2, 13_500, 0)), simple(block(1, 20_000, 0x80))].concat();
        let two = [num(0xE7, i64::MAX as u64), simple(block(2, 0, 0))].concat();
        std::fs::write(&file, [el(HEADER, &el(0x4282, b"webm")), el(SEGMENT, &[info.clone(), tracks.clone(), el(CLUSTER, &one), el(CLUSTER, &two)].concat())].concat()).unwrap();
        assert_eq!(length(&file), Some(20.));
        assert_eq!(copy(&file, &to, 3.3, 3.4), Ok((0.1, true)));
        assert_eq!(all(&to).iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(2, 0), (1, 50)]);
        assert_eq!(copy(&file, &to, 15., 0.), Ok((16.7, false)));
        assert_eq!(copy(&file, &to, 0., 1.), Err("There is no picture in that part.".into()));
        // The sound before a first picture that comes later than the start is kept.
        copy(&file, &to, 0., 1.6).unwrap();
        assert_eq!(all(&to).iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(1, 0), (2, 1500)]);
        // Pictures that are stored behind later sound.
        let ahead = [num(0xE7, 0), simple(block(2, 0, 0x80)), simple(block(1, 6000, 0x80)), simple(block(2, 500, 0))].concat();
        std::fs::write(&file, [el(HEADER, &el(0x4282, b"webm")), el(SEGMENT, &[info, tracks, el(CLUSTER, &ahead)].concat())].concat()).unwrap();
        assert_eq!([5., 6.].map(|by| picture_times(&file, by)), [false, true].map(|in_step| Some((vec![0., 0.5], in_step))));
        // A picture that stands at the end does so until then, whether the file says its length or not.
        for said in [Some(40_000.), None] {
            let info = el(INFO, &[num(SCALE, 1_000_000), said.map_or(Vec::new(), |l| real(LENGTH, l))].concat());
            let some = [num(0xE7, 0), simple(block(2, 0, 0x80)), simple(block(2, 100, 0)), simple(block(2, 25_000, 0))].concat();
            std::fs::write(&file, [el(HEADER, &el(0x4282, b"webm")), el(SEGMENT, &[info, el(TRACKS, &track(2, 1, b"V_VP9")), el(CLUSTER, &some)].concat())].concat()).unwrap();
            assert_eq!(copy(&file, &to, 0., 20.), Ok((20., true)));
            if said.is_some() {
                assert_eq!(copy(&file, &to, 0., 0.), Ok((40., true)));
            }
        }
        [file, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }
}
