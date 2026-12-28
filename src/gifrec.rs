//! GIFs with steady colours. While recording, only the changed part of each picture is kept
//! (exactly, LZ4-compressed, in a temporary file) together with which colours were used. At the
//! end, one set of colours is chosen for the whole recording (one per scene when the scenes
//! really differ) and every frame is written with it, so nothing flickers:
//! - a pixel that didn't change in the recording never changes in the GIF;
//! - the same colour at the same place always gets the same GIF colour (in-between colours are
//!   mixed with a pattern fixed to the picture, not with noise that moves).
//! Up to 255 different colours are kept exactly.
//! The same stored pictures also make the exact copy (a lossless animated WebP): every pixel as it
//! was on screen.
//! - the first picture (often the whole still background) may have its own set.

use crate::area::Rect;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

mod apng;
mod colours;
mod left;
mod room;
use colours::{choose_palettes, Mapper};
pub use left::{finish_left, is_done, Kept};
pub use room::needs;
use room::{end_at, Room};

/// Colour bins: 6 bits per channel.
const BINS: usize = 1 << 18;
/// Colours use 0..255; index 255 is the see-through one.
const COLOURS: usize = 255;

#[derive(Clone, Copy, Default)]
struct Bin {
    n: u64,
    sum: [u64; 3],
    /// The colour most of the bin's pixels have, if one does (majority vote).
    cand: u32,
    /// Which bin it is. (Here it fills a gap of the same size: a long GIF keeps many of these.)
    place: u32,
    votes: u64,
}

/// Colours used in one stretch of the recording.
#[derive(Clone, Default)]
struct Scene {
    bins: Vec<Bin>,
    /// Every colour and how often, while there aren't too many to count one by one.
    exact: Option<Vec<(u32, u64)>>,
}

struct Meta {
    rect: Rect,
    time: i64,
    offset: u64,
    len: u32,
    scene: usize,
    /// The see-through pixels (see `holes_of`); none: nothing is.
    holes: Option<Arc<Vec<u8>>>,
    /// Some of them were seen in the picture before: that one is taken away first.
    cleared: bool,
}

pub struct GifRecorder {
    w: usize,
    h: usize,
    /// The newest picture (B,G,R,X).
    last: Vec<u8>,
    /// Its see-through pixels.
    holes: Option<Arc<Vec<u8>>>,
    /// A window's round corners (their radius): see-through in the GIF.
    pub round: f32,
    /// How far the writing is (its second half), and whether it's to stop.
    pub look: crate::movie::Look,
    first: bool,
    frames: Vec<Meta>,
    kept: Kept,
    /// The temporary file stays when this goes: the next start makes the GIF.
    pub for_later: bool,
    /// Count colours (needed for a GIF, not for the exact copy).
    colours: bool,
    /// What fits is enough: a recording can't be made again. The GIF is then shorter when a drive gets full.
    pub short: bool,
    /// Why it's shorter.
    pub cut: Option<String>,
    /// How often it plays. `Finite(0)`: the file doesn't say it, and then it's once.
    pub repeat: gif::Repeat,
    /// The most bytes a file can take (a full drive in tests).
    most: u64,
    store: Option<std::thread::JoinHandle<Stored>>,
    to_store: Option<std::sync::mpsc::SyncSender<(Rect, i64, Vec<u8>)>>,
    spare: std::sync::mpsc::Receiver<Vec<u8>>,
    // The current scene.
    bins: Vec<Bin>,
    coarse: Vec<u32>,
    coarse_total: u64,
    counts: Option<Counts>,
    /// Frames in the current scene.
    in_scene: usize,
    scenes: Vec<Scene>,
}

/// Where each picture is in the temporary file and its size, and why no more could be written.
type Stored = (Vec<(u64, u32)>, Option<String>);

/// Colours counted one by one (open addressing), up to `MOST` of them.
struct Counts {
    slots: Vec<(u32, u64)>,
    used: usize,
}

const MOST: usize = 40_000;
const NONE: u32 = u32::MAX;

impl Counts {
    fn new() -> Counts {
        Counts { slots: vec![(NONE, 0); 1 << 17], used: 0 }
    }

    /// False when there are too many different colours.
    fn add(&mut self, c: u32, n: u64) -> bool {
        let mut i = (c.wrapping_mul(0x9E37_79B1) >> 15) as usize;
        loop {
            let s = &mut self.slots[i];
            if s.0 == c {
                s.1 += n;
                return true;
            }
            if s.0 == NONE {
                *s = (c, n);
                self.used += 1;
                return self.used <= MOST;
            }
            i = (i + 1) & (self.slots.len() - 1);
        }
    }
}

fn bin_of(b: u8, g: u8, r: u8) -> usize {
    ((r as usize >> 2) << 12) | ((g as usize >> 2) << 6) | (b as usize >> 2)
}

fn coarse_of(p: &[u8]) -> usize {
    ((p[2] as usize >> 4) << 8) | ((p[1] as usize >> 4) << 4) | (p[0] as usize >> 4)
}

/// The smallest rectangle where two pictures (B,G,R,X) differ; None when they're the same.
pub fn changed_rect(px: &[u8], shown: &[u8], w: usize, h: usize) -> Option<Rect> {
    let row = w * 4;
    let same = |a: &[u8], b: &[u8]| a == b || a.chunks_exact(4).zip(b.chunks_exact(4)).all(|(p, q)| p[..3] == q[..3]);
    let line = |y: usize| (&px[y * row..][..row], &shown[y * row..][..row]);
    let differs = |y: &usize| {
        let (a, b) = line(*y);
        !same(a, b)
    };
    let top = (0..h).find(differs)?;
    let bottom = (top..h).rev().find(differs).unwrap_or(top);
    let (mut left, mut right) = (w, 0usize);
    for y in top..=bottom {
        let (r, s) = line(y);
        let diff = |x: &usize| r[x * 4..x * 4 + 3] != s[x * 4..x * 4 + 3];
        if let Some(x) = (0..left).find(diff) {
            left = x;
        }
        if let Some(x) = (right..w).rev().find(diff) {
            right = right.max(x);
        }
    }
    Some(Rect { x: left as i32, y: top as i32, w: (right - left + 1) as i32, h: (bottom - top + 1) as i32 })
}

/// Before picture `i` of so many is written: tells how far it is, and an error when it is cancelled.
fn before_picture(look: &crate::movie::Look, all: usize, i: usize) -> Result<(), String> {
    look.saved((all + i) as i64, 2 * all as i64);
    look.goes_on()
}

/// A pixel that is less than this opaque isn't seen in a GIF.
pub const SEEN: u8 = 128;
/// No colour is here in the GIF yet.
const NOTHING: u32 = 0xFF00_0000;

/// One bit for each pixel that isn't seen; None: all are.
fn holes_of(img: &image::RgbaImage) -> Option<Arc<Vec<u8>>> {
    let mut holes = vec![0u8; (img.width() * img.height()) as usize / 8 + 1];
    for (n, _) in img.pixels().enumerate().filter(|(_, p)| p[3] < SEEN) {
        holes[n / 8] |= 1 << (n % 8);
    }
    holes.iter().any(|h| *h != 0).then(|| Arc::new(holes))
}

/// Said before the first picture is kept: they take gigabytes.
pub fn exact_fits(w: usize, h: usize) -> Result<(), String> {
    if w > 16_383 || h > 16_383 { Err("too big for an exact copy (16,383 pixels a side)".into()) } else { Ok(()) }
}

impl GifRecorder {
    pub fn new(w: u32, h: u32) -> Result<GifRecorder, String> {
        Self::with(w, h, true, u64::MAX, Kept::new(), None)
    }

    /// For a recording, whose temporary file the next start can finish (`finish_left`). `round`: see there.
    pub fn for_recording(w: u32, h: u32, kept: Kept, round: f32) -> Result<GifRecorder, String> {
        let mut rec = Self::with(w, h, true, u64::MAX, kept, Some(round))?;
        rec.short = true;
        Ok(rec)
    }

    /// Only for an exact copy: colours aren't counted.
    pub fn for_exact(w: u32, h: u32) -> Result<GifRecorder, String> {
        Self::for_exact_in(w, h, Kept::new())
    }

    /// The same with its pictures in a file that is known.
    pub fn for_exact_in(w: u32, h: u32, kept: Kept) -> Result<GifRecorder, String> {
        Self::with(w, h, false, u64::MAX, kept, None)
    }

    fn with(w: u32, h: u32, colours: bool, most: u64, kept: Kept, recording: Option<f32>) -> Result<GifRecorder, String> {
        // (A GIF file can say that it's 0 pixels wide.)
        if w == 0 || h == 0 {
            return Err("the picture has no size".into());
        }
        let stored = kept.stored.clone();
        // (Each picture is written at once, so it's known which ones are there.)
        let mut file = Room { file: std::fs::File::create(&kept.path).map_err(|e| e.to_string())?, left: most };
        let keeper = recording.and_then(|_| crate::keeper::Keeper::of(&kept.path));
        let round = recording.unwrap_or_default();
        let (tx, rx) = std::sync::mpsc::sync_channel::<(Rect, i64, Vec<u8>)>(3);
        let (spare_tx, spare) = std::sync::mpsc::channel();
        let code = crate::faults::of_this_thread();
        let store = std::thread::Builder::new()
            .name("gif-store".into())
            .spawn(move || {
                crate::faults::part_of(code);
                let _keeper = keeper;
                let no_room = |e| Some(format!("no room for the recording: {e}"));
                let (mut at, mut list) = (left::HEAD as u64, Vec::new());
                if let Err(e) = file.write_all(&left::head(w, h, round)) {
                    return (list, no_room(e));
                }
                for (rect, time, block) in rx {
                    let packed = lz4_flex::block::compress(&block);
                    let head = left::picture_head(rect, time, packed.len() as u32);
                    if let Err(e) = file.write_all(&head).and_then(|()| file.write_all(&packed)) {
                        return (list, no_room(e));
                    }
                    list.push((at + head.len() as u64, packed.len() as u32));
                    at += (head.len() + packed.len()) as u64;
                    stored.store(at, Ordering::Relaxed);
                    let _ = spare_tx.send(block);
                }
                (list, None)
            })
            .map_err(|e| e.to_string())?;
        Ok(GifRecorder {
            w: w as usize,
            h: h as usize,
            last: vec![0; (w * h * 4) as usize],
            holes: None,
            round,
            look: Default::default(),
            first: true,
            frames: Vec::new(),
            kept,
            for_later: false,
            colours,
            short: false,
            cut: None,
            repeat: gif::Repeat::Infinite,
            most,
            store: Some(store),
            to_store: Some(tx),
            spare,
            bins: vec![Bin::default(); if colours { BINS } else { 0 }],
            coarse: vec![0; 4096],
            coarse_total: 0,
            counts: colours.then(Counts::new),
            in_scene: 0,
            scenes: Vec::new(),
        })
    }

    /// One picture (top-down B,G,R,X rows) at `time` (100 ns). An unchanged one costs nothing.
    pub fn push(&mut self, px: &[u8], time: i64) -> Result<(), String> {
        let rect = if self.first { Some(self.whole()) } else { changed_rect(px, &self.last, self.w, self.h) };
        rect.map_or(Ok(()), |rect| self.push_part(px, time, rect, false))
    }

    /// The same for a picture that can have see-through pixels, as those of a GIF. (A GIF has no half-clear ones.)
    pub fn push_see_through(&mut self, img: &image::RgbaImage, time: i64) -> Result<(), String> {
        let holes = holes_of(img);
        // What isn't seen gets a colour that is there already, so that it takes none of the GIF's.
        let any = img.pixels().find(|p| p[3] >= SEEN).map_or([0; 4], |p| [p[2], p[1], p[0], 0]);
        let mut px = Vec::with_capacity(self.last.len());
        for (p, last) in img.pixels().zip(self.last.chunks_exact(4)) {
            let seen = [p[2], p[1], p[0], 0];
            px.extend_from_slice(if p[3] >= SEEN { &seen } else if self.first { &any } else { last });
        }
        if holes == self.holes {
            return self.push(&px, time);
        }
        let none = vec![0; self.w * self.h / 8 + 1];
        let (now, before) = (holes.as_deref().unwrap_or(&none), self.holes.as_deref().unwrap_or(&none));
        let cleared = !self.first && now.iter().zip(before).any(|(now, before)| now & !before != 0);
        self.holes = holes;
        self.push_part(&px, time, self.whole(), cleared)
    }

    fn whole(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.w as i32, h: self.h as i32 }
    }

    fn push_part(&mut self, px: &[u8], time: i64, rect: Rect, cleared: bool) -> Result<(), String> {
        if self.colours {
            self.scene_check(px, rect);
        }
        let (first, row) = (self.first, self.w * 4);
        self.first = false;
        // The changed part as the difference to the last picture: zero where nothing changed.
        let mut block = self.spare.try_recv().unwrap_or_default();
        block.clear();
        block.reserve((rect.w * rect.h * 3) as usize);
        let (mut run, mut run_colour) = (0u64, u32::MAX);
        let (mut coarse, mut total) = (std::mem::take(&mut self.coarse), 0u64);
        for y in rect.y as usize..(rect.y + rect.h) as usize {
            let at = y * row + rect.x as usize * 4;
            let line = &px[at..][..rect.w as usize * 4];
            let old = &mut self.last[at..][..rect.w as usize * 4];
            for (p, o) in line.chunks_exact(4).zip(old.chunks_exact_mut(4)) {
                let d = [p[0] ^ o[0], p[1] ^ o[1], p[2] ^ o[2]];
                block.extend_from_slice(&d);
                if !self.colours {
                    o.copy_from_slice(p);
                } else if first || d != [0, 0, 0] {
                    let c = u32::from_le_bytes([p[0], p[1], p[2], 0]);
                    if c == run_colour {
                        run += 1;
                    } else {
                        add(&mut self.bins, &mut coarse, &mut self.counts, run_colour, run);
                        total += run;
                        (run_colour, run) = (c, 1);
                    }
                    o.copy_from_slice(p);
                }
            }
        }
        add(&mut self.bins, &mut coarse, &mut self.counts, run_colour, run);
        self.coarse = coarse;
        self.coarse_total += total + run;
        self.in_scene += 1;
        self.frames.push(Meta { rect, time, offset: 0, len: 0, scene: self.scenes.len(), holes: self.holes.clone(), cleared });
        match self.to_store.as_ref().map(|t| t.send((rect, time, block))) {
            Some(Ok(())) => Ok(()),
            _ => Err("the recording's temporary file can't be written".into()),
        }
    }

    /// A new scene starts when much of the picture changed to mostly other colours.
    fn scene_check(&mut self, px: &[u8], rect: Rect) {
        if self.first || self.coarse_total == 0 {
            return;
        }
        // After the first picture, and every 2 seconds or so, a new stretch: it keeps sharing the
        // colours chosen before it unless it'd be worse for it (see choose_palettes).
        if self.scenes.is_empty() || self.in_scene >= 30 {
            return self.close_scene();
        }
        let row = self.w * 4;
        let mut hist = vec![0u32; 4096];
        let (mut looked, mut changed) = (0u64, 0u64);
        for y in (rect.y as usize..(rect.y + rect.h) as usize).step_by(5) {
            let at = y * row;
            for x in (rect.x as usize..(rect.x + rect.w) as usize).step_by(7) {
                looked += 1;
                let (p, o) = (&px[at + x * 4..][..3], &self.last[at + x * 4..][..3]);
                if p != o {
                    changed += 1;
                    hist[coarse_of(p)] += 1;
                }
            }
        }
        let area = rect.w as f64 * rect.h as f64 / (self.w * self.h) as f64;
        if looked == 0 || changed as f64 / looked as f64 * area < 0.3 {
            return;
        }
        let same: f64 = hist.iter().zip(&self.coarse).map(|(a, b)| (*a as f64 / changed as f64).min(*b as f64 / self.coarse_total as f64)).sum();
        if same < 0.35 {
            self.close_scene();
        }
    }

    fn close_scene(&mut self) {
        let bins: Vec<Bin> = self.bins.iter().enumerate().filter(|(_, b)| b.n > 0).map(|(i, b)| Bin { place: i as u32, ..*b }).collect();
        for b in &bins {
            self.bins[b.place as usize] = Bin::default();
        }
        self.coarse.fill(0);
        self.coarse_total = 0;
        self.in_scene = 0;
        let exact = self.counts.take().map(|c| {
            let mut v: Vec<(u32, u64)> = c.slots.into_iter().filter(|s| s.0 != NONE).collect();
            v.sort_unstable();
            v
        });
        self.counts = Some(Counts::new());
        self.scenes.push(Scene { bins, exact });
    }

    /// Bytes stored so far.
    pub fn stored(&self) -> u64 {
        self.kept.stored.load(Ordering::Relaxed)
    }

    /// Everything is in the temporary file, or as much as it took.
    fn seal(&mut self) -> Result<(), String> {
        drop(self.to_store.take());
        let (list, cut) = self.store.take().ok_or("already finished")?.join().map_err(|_| "the recording's temporary file failed")?;
        if let Some(why) = cut {
            if !self.short || list.is_empty() {
                return Err(why);
            }
            self.frames.truncate(list.len());
            self.cut = Some(why);
        }
        for (m, (at, len)) in self.frames.iter_mut().zip(list) {
            m.offset = at;
            m.len = len;
        }
        Ok(())
    }

    /// Before picture `i` is written.
    fn goes_on(&self, i: usize) -> Result<(), String> {
        before_picture(&self.look, self.frames.len(), i)
    }

    /// The GIF is in its place: the next start needs nothing of the temporary file.
    pub fn done(&self) {
        let _ = left::say_done(&self.kept.path);
    }

    /// Write the exact copy: a lossless animated WebP. Works after `finish` too (for a GIF's copy).
    pub fn finish_exact(&mut self, out: &Path, end: i64, stop: &std::sync::atomic::AtomicBool) -> Result<u64, String> {
        if self.store.is_some() {
            self.seal()?;
        }
        let r = self.write_exact(out, end, stop);
        if r.is_err() {
            let _ = std::fs::remove_file(out);
        }
        r
    }

    fn write_exact(&self, out: &Path, end: i64, stop: &std::sync::atomic::AtomicBool) -> Result<u64, String> {
        if self.frames.is_empty() {
            return Err("nothing was recorded".into());
        }
        exact_fits(self.w, self.h)?;
        let e = |e: std::io::Error| e.to_string();
        let mut file = BufWriter::with_capacity(1 << 20, std::fs::File::create(out).map_err(e)?);
        let u24 = |v: usize| [v as u8, (v >> 8) as u8, (v >> 16) as u8];
        let mut head = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        head.extend_from_slice(&10u32.to_le_bytes());
        head.extend_from_slice(&[0x02, 0, 0, 0]); // animated
        head.extend(u24(self.w - 1));
        head.extend(u24(self.h - 1));
        head.extend_from_slice(b"ANIM");
        head.extend_from_slice(&6u32.to_le_bytes());
        head.extend_from_slice(&[0, 0, 0, 255, 0, 0]); // plays forever
        file.write_all(&head).map_err(e)?;
        let mut size = head.len() as u64;
        let mut src = std::fs::File::open(&self.kept.path).map_err(e)?;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let mut picture = vec![0u8; self.w * self.h * 3];
        // Every frame is solid and replaces what's there: see-through parts would be smaller, but
        // some players' mixing is 1 of 255 off even for solid pixels (measured).
        type Job = (Rect, usize, Vec<u8>);
        let mut batch: Vec<Job> = Vec::new();
        let encode = |j: &Job| -> Result<Vec<u8>, String> {
            let (r, _, px) = j;
            crate::webpfile::chunk(1, px, 3, (r.w as u32, r.h as u32))
        };
        let mut flush = |batch: &mut Vec<Job>| -> Result<(), String> {
            let jobs = std::mem::take(batch);
            let done: Vec<Result<Vec<u8>, String>> = std::thread::scope(|s| {
                let h: Vec<_> = jobs.iter()
                    .map(|j| {
                        s.spawn(|| {
                            crate::os::pc::step_back();
                            encode(j)
                        })
                    })
                    .collect();
                h.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("a frame failed".into()))).collect()
            });
            for ((r, dur, _), chunk) in jobs.iter().zip(done) {
                let chunk = chunk?;
                let mut f = b"ANMF".to_vec();
                f.extend_from_slice(&((16 + chunk.len()) as u32).to_le_bytes());
                f.extend(u24(r.x as usize / 2));
                f.extend(u24(r.y as usize / 2));
                f.extend(u24(r.w as usize - 1));
                f.extend(u24(r.h as usize - 1));
                f.extend(u24(*dur));
                f.push(2); // replace
                f.extend_from_slice(&chunk);
                size += f.len() as u64;
                if size > u32::MAX as u64 - 1024 {
                    return Err("the exact copy would be over 4 GB".into());
                }
                file.write_all(&f).map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        // (The file has 24 bits for the time.)
        let shown = self.exact_pictures(end, 0xFF_FFFF);
        for (of, part, _, lasts) in &shown {
            if stop.load(Ordering::SeqCst) {
                return Err("called off".into());
            }
            self.goes_on(*of.end())?;
            self.frames[of.clone()].iter().try_for_each(|m| m.put_on(&mut src, &mut picture, self.w))?;
            // Frames start on even places.
            let (x, y) = (part.x & !1, part.y & !1);
            let r = Rect { x, y, w: part.x + part.w - x, h: part.y + part.h - y };
            batch.push((r, *lasts as usize, rgb_of(&picture, self.w, r)));
            if batch.len() >= cores {
                flush(&mut batch)?;
            }
        }
        flush(&mut batch)?;
        file.flush().map_err(e)?;
        let mut f = file.into_inner().map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(4)).and_then(|_| f.write_all(&((size - 8) as u32).to_le_bytes())).map_err(e)?;
        Ok(shown.len() as u64)
    }

    /// Choose the colours and write the GIF; the last picture lasts until `end`.
    pub fn finish(&mut self, out: &Path, end: i64, dither: bool) -> Result<u64, String> {
        if self.frames.is_empty() {
            return Err("nothing was recorded".into());
        }
        self.close_scene();
        self.seal()?;
        // (For the next start, should this not come to its end. Without it, a still end would be lost.)
        let _ = left::say_end(&self.kept, end);
        let (palettes, of_scene) = choose_palettes(&self.scenes, &self.look)?;
        self.scenes = Vec::new();
        self.bins = Vec::new();
        self.counts = None;
        let mut safe = (0, 0);
        let r = self.write(out, end, dither, &palettes, &of_scene, &mut safe);
        r.or_else(|why| {
            let (pictures, bytes) = safe;
            if self.short && pictures > 0 && self.look.goes_on().is_ok() && end_at(out, bytes).is_ok() {
                self.cut = Some(why);
                return Ok(pictures);
            }
            let _ = std::fs::remove_file(out);
            Err(why)
        })
    }

    /// `safe`: how many pictures are in the file for certain, and where the last of them ends.
    fn write(&self, out: &Path, end: i64, dither: bool, palettes: &[Vec<[u8; 3]>], of_scene: &[usize], safe: &mut (u64, u64)) -> Result<u64, String> {
        let table = |p: &[[u8; 3]]| -> Vec<u8> {
            // Index 255 is "leave as it is".
            let mut t: Vec<u8> = p.iter().flatten().copied().collect();
            if p.len() < COLOURS {
                // Few colours: the next free index is the transparent one (smaller codes).
                t.extend_from_slice(&[0, 0, 0]);
            } else {
                t.resize(768, 0);
            }
            t
        };
        let first = &palettes[0];
        let file = Room { file: std::fs::File::create(out).map_err(|e| e.to_string())?, left: self.most };
        let side = |long: usize| u16::try_from(long).map_err(|_| format!("a GIF holds at most 65535×65535 pixels, this one has {}×{}", self.w, self.h));
        let mut enc = gif::Encoder::new(BufWriter::with_capacity(1 << 20, file), side(self.w)?, side(self.h)?, &table(first)).map_err(|e| e.to_string())?;
        if self.repeat != gif::Repeat::Finite(0) {
            enc.set_repeat(self.repeat).map_err(|e| e.to_string())?;
        }
        let mappers: Vec<Mapper> = palettes.iter().map(|p| Mapper::new(p, dither)).collect();
        let mut src = std::fs::File::open(&self.kept.path).map_err(|e| e.to_string())?;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        // The recording's pictures (B,G,R) and what the GIF shows (a colour, or NOTHING).
        let mut picture = vec![0u8; self.w * self.h * 3];
        let mut shown = vec![NOTHING; self.w * self.h];
        let lasting = self.lasting(end, 100_000, 2);
        // A picture that is left out: what changed in it waits for the next one.
        let mut waiting: Option<(Rect, Vec<u8>)> = None;
        let mut written = 0;
        // The picture before is taken away when its time is over.
        let mut goes = self.frames[0].cleared;
        // What each thread found out about the colours of palette `known_of`.
        let (mut known, mut known_of) = (Vec::new(), 0);
        let mut batch: Vec<(gif::Frame<'static>, Option<Vec<u8>>)> = Vec::new();
        for (i, m) in self.frames.iter().enumerate() {
            self.goes_on(i)?;
            let mut packed = vec![0u8; m.len as usize];
            src.seek(SeekFrom::Start(m.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(|e| e.to_string())?;
            let delta = lz4_flex::block::decompress(&packed, (m.rect.w * m.rect.h) as usize * 3).map_err(|e| e.to_string())?;
            let (mut rect, delta) = match waiting.take() {
                Some(before) => both_changes(before, (m.rect, delta)),
                None => (m.rect, delta),
            };
            let Some(mut lasts) = lasting[i] else {
                waiting = Some((rect, delta));
                continue;
            };
            // (Those that are left out after this one count for it too.)
            let next = lasting[i + 1..].iter().position(Option::is_some).map_or(i, |n| i + 1 + n);
            let cleared = |from: usize, to: usize| self.frames[from..=to].iter().any(|m| m.cleared);
            let (rw, rh) = (rect.w as usize, rect.h as usize);
            let which = of_scene[m.scene];
            let map = &mappers[which];
            let clear = (palettes[which].len().min(COLOURS)) as u8;
            let mut idx = vec![0u8; rw * rh];
            let mut idx_clear = vec![0u8; rw * rh];
            let whole = written == 0;
            if goes {
                shown.fill(NOTHING);
            }
            // Rows are independent: spread them over the processor's cores when there's much to do.
            let rows_per = if rw * rh < 60_000 { rh } else { rh.div_ceil(cores) }.max(1);
            let (x0, y0, w) = (rect.x as usize, rect.y as usize, self.w);
            let all_same = std::sync::atomic::AtomicBool::new(true);
            {
                let pic_rows = &mut picture[y0 * w * 3..(y0 + rh) * w * 3];
                let shown_rows = &mut shown[y0 * w..(y0 + rh) * w];
                let (h, round) = (self.h, self.round);
                // Outside the window's round corners.
                let outside = |x: usize, y: usize| {
                    let from_edge = |v: usize, size: usize| round - (v.min(size - 1 - v) as f32 + 0.5);
                    let (dx, dy) = (from_edge(x, w), from_edge(y, h));
                    dx > 0.0 && dy > 0.0 && dx.hypot(dy) > round
                };
                let hole = |x: usize, y: usize| m.holes.as_ref().is_some_and(|h| h[(y * w + x) / 8] >> ((y * w + x) % 8) & 1 != 0);
                if known_of != which {
                    known.clear();
                    known_of = which;
                }
                known.resize_with(rh.div_ceil(rows_per).max(known.len()), || map.cache());
                let work = |k: usize, cache: &mut colours::Cache, pic: &mut [u8], shown: &mut [u32], idx: &mut [u8], idx_clear: &mut [u8]| {
                    let mut same = true;
                    for y in 0..idx.len() / rw {
                        let delta = &delta[(k * rows_per + y) * rw * 3..][..rw * 3];
                        let pic = &mut pic[(y * w + x0) * 3..][..rw * 3];
                        let shown = &mut shown[y * w + x0..][..rw];
                        let (idx, idx_clear) = (&mut idx[y * rw..][..rw], &mut idx_clear[y * rw..][..rw]);
                        let py = y0 + k * rows_per + y;
                        let at_corners = (py.min(h - 1 - py) as f32) < round;
                        for x in 0..rw {
                            let (d, p) = (&delta[x * 3..][..3], &mut pic[x * 3..][..3]);
                            let changed = whole || d != [0, 0, 0] || shown[x] == NOTHING;
                            for c in 0..3 {
                                p[c] ^= d[c];
                            }
                            if at_corners && outside(x0 + x, py) || hole(x0 + x, py) {
                                (idx[x], idx_clear[x]) = (clear, clear);
                                continue;
                            }
                            let n = map.pick(cache, [p[2], p[1], p[0]], x0 + x, py);
                            let colour = map.rgb[n as usize];
                            idx[x] = n;
                            if !changed && colour != shown[x] {
                                // Didn't change: it keeps the colour it has.
                                same = false;
                                idx_clear[x] = clear;
                            } else if colour == shown[x] {
                                idx_clear[x] = clear;
                            } else {
                                idx_clear[x] = n;
                                shown[x] = colour;
                            }
                        }
                    }
                    if !same {
                        all_same.store(false, std::sync::atomic::Ordering::Relaxed);
                    }
                };
                if rows_per >= rh {
                    work(0, &mut known[0], pic_rows, shown_rows, &mut idx, &mut idx_clear);
                } else {
                    std::thread::scope(|s| {
                        let parts = pic_rows
                            .chunks_mut(rows_per * w * 3)
                            .zip(shown_rows.chunks_mut(rows_per * w))
                            .zip(idx.chunks_mut(rows_per * rw).zip(idx_clear.chunks_mut(rows_per * rw)));
                        for ((k, cache), ((p, sh), (a, b))) in known.iter_mut().enumerate().zip(parts) {
                            let work = &work;
                            s.spawn(move || work(k, cache, p, sh, a, b));
                        }
                    });
                }
            }
            // Writing unchanged pixels again (when that gives exactly the same picture) sometimes
            // compresses better than leaving them out: both are tried, the smaller one is kept.
            let mut other = (!whole && all_same.into_inner()).then_some(idx);
            // The next one has see-through pixels where this one is seen: after its time all of the picture goes.
            goes = next > i && cleared(i + 1, next);
            if goes {
                idx_clear = placed(&idx_clear, rect, self.whole(), clear);
                other = other.map(|o| placed(&o, rect, self.whole(), clear));
                rect = self.whole();
            }
            let frame = gif::Frame {
                transparent: Some(clear),
                left: rect.x as u16,
                top: rect.y as u16,
                width: rect.w as u16,
                height: rect.h as u16,
                palette: (which != 0).then(|| table(&palettes[which])),
                ..Default::default()
            };
            let mut pixels = (idx_clear, other);
            loop {
                // A picture stands for at most 655 s: a longer one goes on with one that changes nothing.
                let part = if lasts > LONGEST { (lasts - 2).min(LONGEST) } else { lasts };
                lasts -= part;
                let dispose = if goes && lasts == 0 { gif::DisposalMethod::Background } else { gif::DisposalMethod::Keep };
                let (idx_clear, other) = std::mem::take(&mut pixels);
                pixels.0 = if lasts > 0 { vec![clear; idx_clear.len()] } else { Vec::new() };
                batch.push((gif::Frame { delay: part as u16, dispose, buffer: idx_clear.into(), ..frame.clone() }, other));
                if lasts == 0 {
                    break;
                }
            }
            written += 1;
            if batch.len() >= cores {
                write_batch(&mut enc, &mut batch)?;
                let file = enc.get_mut();
                file.flush().map_err(|e| e.to_string())?;
                *safe = (written, file.get_mut().file.stream_position().map_err(|e| e.to_string())?);
            }
        }
        write_batch(&mut enc, &mut batch)?;
        let mut file = enc.into_inner().map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        Ok(written)
    }

    /// How long each picture is shown, in parts of a second of `unit` ticks. Programs play a time below `least` of them
    /// far too slowly, so a picture that has less borrows from the next one. One that nothing is left for is
    /// left out (None): the file keeps the recording's own clock, never more than that behind.
    fn lasting(&self, end: i64, unit: i64, least: i64) -> Vec<Option<i64>> {
        let parts = |t: i64| (t + unit / 2) / unit;
        let mut at = self.frames.first().map_or(0, |m| parts(m.time));
        let next = self.frames.iter().skip(1).map(|m| Some(m.time)).chain([None]);
        let lasts = |(m, next): (&Meta, Option<i64>)| {
            let left = parts(next.unwrap_or(end.max(m.time + least * unit))) - at;
            // (The last one always stays.)
            (left > 0 || next.is_none()).then(|| {
                let lasts = left.max(least);
                at += lasts;
                lasts
            })
        };
        self.frames.iter().zip(next).map(lasts).collect()
    }

    /// The pictures of an exact copy: the recorded ones that each is made of (it looks like the last of them), the part
    /// that changed, and when it begins and how long it stays, in ms. One that stays for more than `longest` goes on with
    /// one point that stays as it is, and is made of none.
    fn exact_pictures(&self, end: i64, longest: i64) -> Vec<(RangeInclusive<usize>, Rect, i64, i64)> {
        let (mut from, mut at) = (0, 0);
        let mut shown = Vec::with_capacity(self.frames.len());
        for (i, lasts) in self.lasting(end, 10_000, crate::pace::LEAST_MS).into_iter().enumerate() {
            let Some(lasts) = lasts else { continue };
            let changed = self.frames[from..=i].iter().map(|m| m.rect).reduce(both).unwrap_or(self.whole());
            let (mut of, mut part, mut left) = (from..=i, changed, lasts);
            while left > 0 {
                let now = if left > longest { (left - crate::pace::LEAST_MS).min(longest) } else { left };
                shown.push((of, part, at, now));
                (of, part) = (i + 1..=i, Rect { x: 0, y: 0, w: 1, h: 1 });
                (at, left) = (at + now, left - now);
            }
            from = i + 1;
        }
        shown
    }
}

impl Meta {
    /// Put what changed into `picture` (B,G,R, `w` wide).
    fn put_on(&self, src: &mut std::fs::File, picture: &mut [u8], w: usize) -> Result<(), String> {
        let mut packed = vec![0u8; self.len as usize];
        src.seek(SeekFrom::Start(self.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(|e| e.to_string())?;
        let (rw, rh) = (self.rect.w as usize, self.rect.h as usize);
        let delta = lz4_flex::block::decompress(&packed, rw * rh * 3).map_err(|e| e.to_string())?;
        for (row, from) in delta.chunks_exact(rw * 3).enumerate() {
            let at = ((self.rect.y as usize + row) * w + self.rect.x as usize) * 3;
            picture[at..][..from.len()].iter_mut().zip(from).for_each(|(to, d)| *to ^= d);
        }
        Ok(())
    }
}

/// A part of `picture` (B,G,R, `w` wide) as R,G,B.
fn rgb_of(picture: &[u8], w: usize, part: Rect) -> Vec<u8> {
    let rows = picture.chunks_exact(w * 3).skip(part.y as usize).take(part.h as usize);
    rows.flat_map(|row| row[part.x as usize * 3..][..part.w as usize * 3].chunks_exact(3)).flat_map(|p| [p[2], p[1], p[0]]).collect()
}

/// The smallest area that holds two.
fn both(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
}

/// What changed in two pictures, one after the other, as one change.
fn both_changes((a, first): (Rect, Vec<u8>), (b, second): (Rect, Vec<u8>)) -> (Rect, Vec<u8>) {
    let all = both(a, b);
    let mut both = vec![0u8; (all.w * all.h) as usize * 3];
    for (part, change) in [(a, first), (b, second)] {
        for (row, from) in change.chunks_exact(part.w as usize * 3).enumerate() {
            let at = ((part.y - all.y) as usize + row) * all.w as usize + (part.x - all.x) as usize;
            both[at * 3..][..from.len()].iter_mut().zip(from).for_each(|(to, v)| *to ^= v);
        }
    }
    (all, both)
}

impl Drop for GifRecorder {
    fn drop(&mut self) {
        drop(self.to_store.take());
        if let Some(s) = self.store.take() {
            let _ = s.join();
        }
        if !self.for_later {
            let _ = std::fs::remove_file(&self.kept.path);
        }
    }
}

/// The most time that a GIF can give one picture, in hundredths of a second.
const LONGEST: i64 = u16::MAX as i64;

/// The pixels of `rect` in a larger picture that is `clear` all around.
fn placed(pixels: &[u8], rect: Rect, whole: Rect, clear: u8) -> Vec<u8> {
    let mut all = vec![clear; (whole.w * whole.h) as usize];
    for (y, row) in pixels.chunks_exact(rect.w as usize).enumerate() {
        all[(rect.y as usize + y) * whole.w as usize + rect.x as usize..][..row.len()].copy_from_slice(row);
    }
    all
}

fn add(bins: &mut [Bin], coarse: &mut [u32], counts: &mut Option<Counts>, c: u32, n: u64) {
    if n == 0 {
        return;
    }
    let [b, g, r, _] = c.to_le_bytes();
    let bin = &mut bins[bin_of(b, g, r)];
    bin.n += n;
    for (s, v) in bin.sum.iter_mut().zip([r, g, b]) {
        *s += v as u64 * n;
    }
    if bin.cand == c && bin.votes > 0 {
        bin.votes += n;
    } else if bin.votes >= n {
        bin.votes -= n;
    } else {
        bin.cand = c;
        bin.votes = n - bin.votes;
    }
    let k = &mut coarse[coarse_of(&[b, g, r])];
    *k = k.saturating_add(n.min(u32::MAX as u64) as u32);
    if counts.as_mut().is_some_and(|l| !l.add(c, n)) {
        *counts = None;
    }
}

fn write_batch<W: Write>(enc: &mut gif::Encoder<W>, batch: &mut Vec<(gif::Frame<'static>, Option<Vec<u8>>)>) -> Result<(), String> {
    let frames = std::mem::take(batch);
    let ready: Result<Vec<gif::Frame>, _> = std::thread::scope(|s| {
        let jobs: Vec<_> = frames
            .into_iter()
            .map(|(mut a, other)| {
                s.spawn(move || {
                    crate::os::pc::step_back();
                    let b = other.map(|buf| {
                        let mut f = a.clone();
                        f.buffer = buf.into();
                        f.make_lzw_pre_encoded();
                        f
                    });
                    a.make_lzw_pre_encoded();
                    match b {
                        Some(b) if b.buffer.len() < a.buffer.len() => b,
                        _ => a,
                    }
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join()).collect()
    });
    // (One that is missing would damage all after it.)
    for f in ready.map_err(|_| "a picture of it failed")? {
        enc.write_lzw_pre_encoded_frame(&f).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn record(frames: &[Vec<u8>], w: u32, h: u32, fps: u32) -> Vec<u8> {
        let out = std::env::temp_dir().join(format!("sharecrab-gt-{}.gif", crate::naming::random_u64()));
        let mut g = GifRecorder::new(w, h).unwrap();
        let d = 10_000_000 / fps as i64;
        for (i, f) in frames.iter().enumerate() {
            g.push(f, i as i64 * d).unwrap();
        }
        g.finish(&out, frames.len() as i64 * d, true).unwrap();
        let b = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        b
    }

    /// Every picture the GIF shows (R,G,B,A) and how long.
    fn play(data: &[u8]) -> Vec<(Vec<u8>, u32)> {
        let mut o = gif::DecodeOptions::new();
        o.set_color_output(gif::ColorOutput::RGBA);
        let mut dec = o.read_info(data).unwrap();
        let w = dec.width() as usize;
        let mut canvas = vec![0u8; w * dec.height() as usize * 4];
        let mut v = Vec::new();
        while let Some(f) = dec.read_next_frame().unwrap() {
            for y in 0..f.height as usize {
                for x in 0..f.width as usize {
                    let s = &f.buffer[(y * f.width as usize + x) * 4..][..4];
                    if s[3] > 0 {
                        canvas[((y + f.top as usize) * w + x + f.left as usize) * 4..][..4].copy_from_slice(s);
                    }
                }
            }
            v.push((canvas.clone(), f.delay as u32));
        }
        v
    }

    pub fn noise(x: u32, y: u32, s: u32) -> u8 {
        ((x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ s.wrapping_mul(2_147_483_647)).wrapping_mul(1_274_126_177) >> 16) as u8
    }

    /// 60 and 100 pictures a second are more than a GIF can show: some are left out, and it's as long as the
    /// recording. Every picture comes at its time, and the last one is there.
    #[test]
    fn a_quick_recording_keeps_its_speed() {
        for fps in [10u32, 25, 30, 50, 60, 75, 100] {
            // (A square that moves, so that each picture changes in another place.)
            let picture = |i: u32| -> Vec<u8> { (0..64 * 40).flat_map(|p| { let (x, y) = (p % 64, p / 64); [if x / 4 == i % 16 && y > 9 { 255 } else { 40 }, (i / 2) as u8, 90, 255] }).collect() };
            let pictures: Vec<Vec<u8>> = (0..fps * 2).map(picture).collect();
            let shown = play(&record(&pictures, 64, 40, fps));
            let long: u32 = shown.iter().map(|(_, cs)| cs).sum();
            // (The last one stays for 2 hundredths too, however late it comes.)
            assert!(long.abs_diff(200) <= 2, "{fps}: {long}");
            assert!(shown.iter().all(|(_, cs)| *cs >= 2));
            assert!((2 * fps.min(50)..=2 * fps.min(50) + u32::from(fps > 50)).contains(&(shown.len() as u32)), "{fps}: {}", shown.len());
            let which = |p: &[u8]| pictures.iter().position(|q| q.chunks(4).zip(p.chunks(4)).all(|(q, p)| [q[2], q[1], q[0]] == p[..3])).unwrap() as f32;
            let mut at = 0;
            for (p, cs) in &shown {
                let late = at as f32 / 100.0 - which(p) / fps as f32;
                assert!((-0.011..0.021).contains(&late), "{fps}: {late} at {at}");
                at += cs;
            }
            assert_eq!(which(&shown.last().unwrap().0) as u32, fps * 2 - 1);
        }
    }

    /// A picture that stands longer than a GIF can say of one, here for half an hour, keeps its time.
    #[test]
    fn a_still_picture_keeps_its_time() {
        let out = std::env::temp_dir().join(format!("sharecrab-still-{}.gif", crate::naming::random_u64()));
        let mut g = GifRecorder::new(8, 8).unwrap();
        const S: i64 = 10_000_000;
        g.push(&[9; 256], 0).unwrap();
        g.push(&[200; 256], 1800 * S).unwrap();
        g.finish(&out, 1801 * S, false).unwrap();
        let shown = play(&std::fs::read(&out).unwrap());
        let time = |light: bool| shown.iter().filter(|(p, _)| (p[0] > 99) == light).map(|(_, cs)| *cs as u64).sum::<u64>();
        assert_eq!((time(false), time(true)), (180_000, 100));
        std::fs::remove_file(out).unwrap();
    }

    /// A drive that gets full while it records or while the GIF is written: what fits is a GIF that plays.
    /// Something that can be made again is whole or nothing.
    #[test]
    fn a_full_drive_makes_a_recording_shorter() {
        let out = std::env::temp_dir().join(format!("sharecrab-full-{}.gif", crate::naming::random_u64()));
        let pictures: Vec<Vec<u8>> = (0..60).map(|t| (0..160 * 120 * 4).map(|i| noise(i, t, 1)).collect()).collect();
        let made = |most: u64, room_after: u64, short: bool| {
            let mut g = GifRecorder::with(160, 120, true, most, Kept::new(), None).unwrap();
            g.short = short;
            let lost = pictures.iter().zip(0i64..).any(|(px, t)| g.push(px, t * 1_000_000).is_err());
            g.most = room_after;
            let n = g.finish(&out, 60_000_000, true);
            // (Nothing is left of the pictures that the temporary file didn't take.)
            assert!(n.is_err() || most == u64::MAX || n == Ok(g.frames.len() as u64));
            (n, g.cut.is_some() || lost)
        };
        // 57,600 bytes for a picture in the temporary file, and about half of that in the GIF.
        for (most, room_after) in [(1_000_000, u64::MAX), (u64::MAX, 1_000_000)] {
            let (n, cut) = made(most, room_after, true);
            let n = n.unwrap();
            assert!(cut && (1..60).contains(&n), "{n} pictures");
            assert_eq!(play(&std::fs::read(&out).unwrap()).len() as u64, n);
            std::fs::remove_file(&out).unwrap();
            assert!(made(most, room_after, false).0.is_err() && !out.exists());
        }
        assert!(made(1000, u64::MAX, true).0.is_err() && made(u64::MAX, 1000, true).0.is_err() && !out.exists(), "not one picture");
        assert_eq!(made(u64::MAX, u64::MAX, true), (Ok(60), false));
        let _ = std::fs::remove_file(&out);
    }

    /// A GIF is less than half as large as its temporary file: `needs` counts on it.
    #[test]
    #[ignore = "takes a while"]
    fn a_gif_needs_less_than_was_kept_free() {
        let (w, h) = (640u32, 400u32);
        let kinds: [(&str, fn(u32, u32, u32) -> [u8; 3]); 6] = [
            ("noise", |x, y, t| [noise(x, y, t), noise(y, x, t + 7), noise(x, t, y)]),
            ("slide", |x, y, t| [(x + t * 3) as u8, (y * 2 + t) as u8, ((x + y) / 3 + t) as u8]),
            ("fade", |_, _, t| [t as u8 * 3, 100, 200 - t as u8]),
            ("film", |x, y, t| {
                let (a, b) = ((x + t * 4) as f32 / 37.0, (y + t) as f32 / 23.0);
                let v = (a.sin() * b.cos() * 70.0 + (a * 2.3).cos() * 40.0 + 128.0) as i32 + i32::from(noise(x, y, t) % 5);
                [v as u8, (v * 3 / 4) as u8, (255 - v) as u8]
            }),
            ("text", |x, y, t| if noise(x / 2, (y + t * 5) / 2, 3) > 200 && (y + t * 5) % 20 > 6 { [20; 3] } else { [250; 3] }),
            ("still noise, moving", |x, y, t| [noise(x + t * 2, y, 1), noise(x + t * 2, y, 2), noise(x + t * 2, y, 3)]),
        ];
        for (name, of) in kinds {
            let mut g = GifRecorder::new(w, h).unwrap();
            for t in 0..40 {
                let bgrx = |i| {
                    let [b, g, r] = of(i % w, i / w, t);
                    [b, g, r, 0]
                };
                let px: Vec<u8> = (0..w * h).flat_map(bgrx).collect();
                g.push(&px, i64::from(t) * 1_000_000).unwrap();
            }
            let out = std::env::temp_dir().join(format!("sharecrab-share-{}.gif", crate::naming::random_u64()));
            g.finish(&out, 40_000_000, true).unwrap();
            let (gif, stored) = (std::fs::metadata(&out).unwrap().len(), g.stored());
            println!("{name}: stored {stored}, GIF {gif}, {:.2}", gif as f64 / stored as f64);
            assert!(gif < needs(stored), "{name}");
            let _ = std::fs::remove_file(&out);
        }
    }

    /// Cancelled while it's written as a WebP, PNG or GIF: no file is left.
    #[test]
    fn a_cancelled_animation_leaves_no_file() {
        let out = std::env::temp_dir().join(format!("sharecrab-cancelled-{}.gif", crate::naming::random_u64()));
        let ways: [fn(&mut GifRecorder, &Path) -> Result<u64, String>; 3] = [|g, out| g.finish_exact(out, 1_000_000, &Default::default()), |g, out| g.finish_apng(out, 1_000_000), |g, out| g.finish(out, 1_000_000, true)];
        for way in ways {
            let mut g = GifRecorder::new(160, 120).unwrap();
            for t in 0..24 {
                let px: Vec<u8> = (0..160 * 120 * 4).map(|i| noise(i, t, 1)).collect();
                g.push(&px, i64::from(t) * 1_000_000).unwrap();
            }
            let look = g.look.clone();
            std::thread::scope(|s| {
                let work = s.spawn(|| way(&mut g, &out));
                while !out.exists() && !work.is_finished() {
                    std::thread::yield_now();
                }
                look.stop();
                assert_eq!(work.join().unwrap(), Err("Cancelled.".into()));
            });
            assert!(!out.exists());
        }
    }

    /// A window's round corners are see-through in every picture; the rest isn't.
    #[test]
    fn round_corners_are_see_through() {
        let (w, h) = (64u32, 48u32);
        let out = std::env::temp_dir().join(format!("sharecrab-round-{}.gif", crate::naming::random_u64()));
        let mut g = GifRecorder::new(w, h).unwrap();
        g.round = 12.0;
        for i in 0..3u8 {
            g.push(&vec![40 * i + 10; (w * h * 4) as usize], i as i64 * 1_000_000).unwrap();
        }
        g.finish(&out, 3_000_000, true).unwrap();
        let shown = play(&std::fs::read(&out).unwrap());
        let _ = std::fs::remove_file(&out);
        assert_eq!(shown.len(), 3);
        for (px, _) in shown {
            let alpha = |x: u32, y: u32| px[((y * w + x) * 4 + 3) as usize];
            for (x, y) in [(0, 0), (63, 0), (0, 47), (63, 47), (2, 2)] {
                assert_eq!(alpha(x, y), 0, "corner {x},{y}");
            }
            for (x, y) in [(12, 0), (0, 12), (5, 5), (32, 24), (63, 24)] {
                assert_eq!(alpha(x, y), 255, "inside {x},{y}");
            }
        }
    }

    /// Few colours come back exactly; unchanged frames only last longer; only the changed part is stored.
    #[test]
    fn few_colours_are_exact() {
        let (w, h) = (64u32, 48u32);
        let mut px = vec![40u8; (w * h * 4) as usize];
        let one = px.clone();
        for y in 20..23 {
            for x in 10..14 {
                px[((y * w + x) * 4) as usize..][..3].copy_from_slice(&[0, 0, 255]);
            }
        }
        let data = record(&[one.clone(), one.clone(), one, px.clone(), px.clone()], w, h, 10);
        let mut dec = gif::DecodeOptions::new().read_info(&data[..]).unwrap();
        let f1 = dec.read_next_frame().unwrap().unwrap().clone();
        assert_eq!((f1.width, f1.height, f1.delay), (64, 48, 30));
        let f2 = dec.read_next_frame().unwrap().unwrap().clone();
        assert_eq!((f2.left, f2.top, f2.width, f2.height, f2.delay), (10, 20, 4, 3, 20));
        assert!(dec.read_next_frame().unwrap().is_none());
        let shown = play(&data);
        for (a, b) in shown[1].0.chunks_exact(4).zip(px.chunks_exact(4)) {
            assert_eq!([a[0], a[1], a[2]], [b[2], b[1], b[0]]);
        }
    }

    #[test]
    fn a_night_without_a_change_is_as_long_in_each_file() {
        use image::AnimationDecoder;
        const S: i64 = 10_000_000;
        for ending in ["webp", "png"] {
            let out = std::env::temp_dir().join(format!("sharecrab-night-{:x}.{ending}", crate::naming::random_u64()));
            let mut g = GifRecorder::for_exact(8, 8).unwrap();
            g.push(&[9; 256], 0).unwrap();
            g.push(&[200; 256], 5 * 3600 * S).unwrap();
            let end = (5 * 3600 + 1) * S;
            if ending == "png" { g.finish_apng(&out, end) } else { g.finish_exact(&out, end, &Default::default()) }.unwrap();
            let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
            let shown = if ending == "png" { image::codecs::png::PngDecoder::new(file).unwrap().apng().unwrap().into_frames() } else { image::codecs::webp::WebPDecoder::new(file).unwrap().into_frames() };
            let shown: Vec<_> = shown.map(Result::unwrap).collect();
            std::fs::remove_file(&out).unwrap();
            let long: u128 = shown.iter().map(|f| std::time::Duration::from(f.delay()).as_millis()).sum();
            assert_eq!(long, 18_001_000, "{ending}");
            assert!(shown.iter().rev().skip(1).all(|f| f.buffer().pixels().all(|p| p.0 == [9, 9, 9, 255])), "{ending}: it stands");
        }
    }

    /// An animated PNG keeps a picture that stands for longer than a minute as long as it was.
    #[test]
    fn a_long_picture_stays_in_a_png() {
        let out = std::env::temp_dir().join(format!("sharecrab-long-{}.png", crate::naming::random_u64()));
        let mut g = GifRecorder::for_exact(8, 8).unwrap();
        for (light, at) in [(10u8, 0), (90, 901_230_000), (200, 911_230_000)] {
            g.push(&[light; 256], at).unwrap();
        }
        g.finish_apng(&out, 921_230_000).unwrap();
        use image::AnimationDecoder;
        let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
        let shown = image::codecs::png::PngDecoder::new(file).unwrap().apng().unwrap().into_frames().collect_frames().unwrap();
        let _ = std::fs::remove_file(&out);
        let long: Vec<u32> = shown.iter().map(|f| f.delay().numer_denom_ms()).map(|(n, d)| n / d).collect();
        assert_eq!(long, [90_100, 1000, 1000]);
    }

    /// Programs show a picture of 10 ms or less for 100: none is that short in any kind of file, and each file is as
    /// long as the recording was, whatever its rate.
    #[test]
    fn no_picture_is_too_short_to_play() {
        use image::AnimationDecoder;
        let steady = |a_second: i64| (0..a_second).map(|n| n * 1000 / a_second).collect::<Vec<_>>();
        let place = |ending: &str| std::env::temp_dir().join(format!("sharecrab-short-{:x}.{ending}", crate::naming::random_u64()));
        for (times, most) in [(vec![0, 70, 71, 80, 81, 400], 6), (steady(30), 30), (steady(60), 60), (steady(120), 92), (steady(144), 92)] {
            for ending in ["webp", "png", "gif"] {
                let new = if ending == "gif" { GifRecorder::new } else { GifRecorder::for_exact };
                let (mut g, to) = (new(24, 16).unwrap(), place(ending));
                // (A light spot that wanders: what changed is another part each time.)
                let picture = |n: usize| (0..24 * 16).flat_map(|i| [if i == n * 7 % 384 { 250 } else { 9 }, 9, 9, 255]).collect::<Vec<u8>>();
                times.iter().enumerate().for_each(|(n, ms)| g.push(&picture(n), ms * 10_000).unwrap());
                let end = 10_000_000;
                let made = match ending {
                    "gif" => g.finish(&to, end, false),
                    "png" => g.finish_apng(&to, end),
                    _ => g.finish_exact(&to, end, &Default::default()),
                };
                let file = std::io::BufReader::new(std::fs::File::open(&to).unwrap());
                let shown = match ending {
                    "gif" => image::codecs::gif::GifDecoder::new(file).unwrap().into_frames(),
                    "png" => image::codecs::png::PngDecoder::new(file).unwrap().apng().unwrap().into_frames(),
                    _ => image::codecs::webp::WebPDecoder::new(file).unwrap().into_frames(),
                };
                let shown = shown.collect_frames().unwrap();
                std::fs::remove_file(&to).unwrap();
                let long: Vec<u128> = shown.iter().map(|f| std::time::Duration::from(f.delay()).as_millis()).collect();
                assert!(long.iter().all(|ms| *ms > 10), "{ending} {long:?}");
                // (The last one has its least time too, after one that borrowed.)
                assert!((1000..=1040).contains(&long.iter().sum::<u128>()), "{ending}, {} pictures", times.len());
                assert_eq!(made.unwrap(), shown.len() as u64);
                assert!(shown.len() <= most, "{ending} {}", shown.len());
                let last: Vec<u8> = picture(times.len() - 1).chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
                assert!(shown.last().unwrap().buffer().as_raw() == &last, "{ending} ends as the recording did");
            }
        }
    }

    /// Its size is stored in two bytes a side: a larger one isn't made with another size.
    #[test]
    fn a_gif_has_no_side_over_65535() {
        let out = std::env::temp_dir().join(format!("sharecrab-wide-{}.gif", crate::naming::random_u64()));
        for (w, made) in [(65_535, true), (65_536, false)] {
            let mut g = GifRecorder::new(w, 1).unwrap();
            g.push(&vec![90; w as usize * 4], 0).unwrap();
            assert_eq!(g.finish(&out, 1_000_000, false).is_ok(), made, "{w}");
            assert_eq!(std::fs::remove_file(&out).is_ok(), made, "{w}");
        }
    }

    /// The exact copy: every pixel of every picture identical (0 of 255 off), and the right length.
    #[test]
    fn exact_copy_is_exact() {
        let (w, h) = (202u32, 120u32);
        let frames: Vec<Vec<u8>> = (0..20u32)
            .map(|i| {
                (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| {
                    // Noise everywhere in some frames, a moving odd-sized block in others.
                    let k = if i % 5 == 0 { i } else { i / 5 * 5 };
                    if i % 5 != 0 && x >= 31 + i && x < 60 + i && y >= 17 && y < 52 {
                        [noise(x, y, i), (i * 12) as u8, 7, 255]
                    } else if i % 5 == 3 && (x + y * w) % 97 == i {
                        // Scattered dots: most of the changed rectangle stays as it was.
                        [20, 200, 30, 255]
                    } else {
                        [noise(x, y, k), noise(x, y, k + 50), noise(x / 2, y, k + 9), 255]
                    }
                })
                .collect()
            })
            .collect();
        let out = std::env::temp_dir().join(format!("sharecrab-ex-{}.webp", crate::naming::random_u64()));
        let mut g = GifRecorder::for_exact(w, h).unwrap();
        for (i, f) in frames.iter().enumerate() {
            g.push(f, i as i64 * 333_333).unwrap();
        }
        g.finish_exact(&out, 20 * 333_333, &Default::default()).unwrap();
        let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
        use image::AnimationDecoder;
        let shown = image::codecs::webp::WebPDecoder::new(file).unwrap().into_frames().collect_frames().unwrap();
        let _ = std::fs::remove_file(&out);
        assert_eq!(shown.len(), 20);
        let mut off = 0;
        let mut length = 0.0;
        for (s, f) in shown.iter().zip(&frames) {
            for (a, b) in s.buffer().pixels().zip(f.chunks_exact(4)) {
                off = off.max((0..3).map(|c| a[c].abs_diff(b[2 - c])).max().unwrap());
            }
            let (n, d) = s.delay().numer_denom_ms();
            length += n as f64 / d as f64;
        }
        assert_eq!(off, 0, "a pixel is {off} of 255 off");
        assert!((length - 666.7).abs() < 2.0, "{length} ms");
    }

    /// A photo-like still background with something noisy moving over it, and scene changes
    /// elsewhere on screen: pixels that didn't change in the recording don't change in the GIF.
    #[test]
    fn still_parts_never_flicker() {
        let (w, h) = (240u32, 160u32);
        let frames: Vec<Vec<u8>> = (0..24u32)
            .map(|i| {
                (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| {
                    // Left third: still. The rest: new noise every frame, in colours that change halfway.
                    if x < 80 {
                        [(x * 3) as u8, (y + x) as u8, noise(x / 3, y / 3, 1) / 2, 255]
                    } else if i < 12 {
                        [noise(x, y, i), noise(x, y, i + 99) / 3, 20, 255]
                    } else {
                        [10, noise(x, y, i) / 2 + 120, noise(x, y, i + 7), 255]
                    }
                })
                .collect()
            })
            .collect();
        let data = record(&frames, w, h, 15);
        let shown = play(&data);
        assert_eq!(shown.len(), 24);
        for f in &shown[1..] {
            for y in 0..h {
                let a = &shown[0].0[(y * w * 4) as usize..][..80 * 4];
                let b = &f.0[(y * w * 4) as usize..][..80 * 4];
                assert_eq!(a, b, "still part changed in row {y}");
            }
        }
        // And it looks like the recording.
        for (f, src) in shown.iter().zip(&frames) {
            let e: f64 = f.0.chunks_exact(4).zip(src.chunks_exact(4)).map(|(a, b)| (0..3).map(|c| (a[c] as f64 - b[2 - c] as f64).powi(2)).sum::<f64>()).sum::<f64>() / (w * h * 3) as f64;
            let psnr = 10.0 * (65025.0 / e.max(1e-9)).log10();
            assert!(psnr > 25.0, "only {psnr:.1} dB");
        }
        assert_eq!(shown.iter().map(|f| f.1).sum::<u32>(), 160);
    }

    #[test]
    fn a_day_without_a_change_is_as_long_in_a_png() {
        use image::AnimationDecoder;
        const S: i64 = 10_000_000;
        let out = std::env::temp_dir().join(format!("sharecrab-day-{:x}.png", crate::naming::random_u64()));
        let mut g = GifRecorder::for_exact(8, 8).unwrap();
        g.push(&[9; 256], 0).unwrap();
        g.push(&[200; 256], 19 * 3600 * S).unwrap();
        g.finish_apng(&out, (19 * 3600 + 1) * S).unwrap();
        let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
        let shown = image::codecs::png::PngDecoder::new(file).unwrap().apng().unwrap().into_frames();
        let long: u128 = shown.map(|f| std::time::Duration::from(f.unwrap().delay()).as_millis()).sum();
        std::fs::remove_file(&out).unwrap();
        assert_eq!(long, 68_401_000);
    }
}
