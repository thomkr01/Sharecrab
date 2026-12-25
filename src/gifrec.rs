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

use crate::capture::Rect;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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
    votes: u64,
}

/// Colours used in one stretch of the recording.
#[derive(Clone, Default)]
struct Scene {
    bins: Vec<(u32, Bin)>,
    /// Every colour and how often, while there aren't too many to count one by one.
    exact: Option<Vec<(u32, u64)>>,
}

struct Meta {
    rect: Rect,
    time: i64,
    offset: u64,
    len: u32,
    scene: usize,
}

pub struct GifRecorder {
    w: usize,
    h: usize,
    /// The newest picture (B,G,R,X).
    last: Vec<u8>,
    /// A window's round corners (their radius): see-through in the GIF.
    pub round: f32,
    /// How far the writing is (its second half), and whether it's to stop.
    pub look: crate::movie::Look,
    first: bool,
    frames: Vec<Meta>,
    /// Bytes in the temporary file so far.
    stored: Arc<AtomicU64>,
    /// Count colours (needed for a GIF, not for the exact copy).
    colours: bool,
    path: PathBuf,
    store: Option<std::thread::JoinHandle<Result<Vec<(u64, u32)>, String>>>,
    to_store: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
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

impl GifRecorder {
    pub fn new(w: u32, h: u32) -> Result<GifRecorder, String> {
        Self::with(w, h, true)
    }

    /// Only for an exact copy: colours aren't counted.
    pub fn for_exact(w: u32, h: u32) -> Result<GifRecorder, String> {
        Self::with(w, h, false)
    }

    fn with(w: u32, h: u32, colours: bool) -> Result<GifRecorder, String> {
        // (A GIF file can say that it's 0 pixels wide.)
        if w == 0 || h == 0 {
            return Err("the picture has no size".into());
        }
        let stored = Arc::new(AtomicU64::new(0));
        let stored2 = stored.clone();
        let path = crate::sys::files::working_folder().join(format!("sharecrab-gif-{}.tmp", crate::naming::random_u64()));
        let mut file = BufWriter::with_capacity(1 << 20, std::fs::File::create(&path).map_err(|e| e.to_string())?);
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(3);
        let (spare_tx, spare) = std::sync::mpsc::channel();
        let code = crate::faults::of_this_thread();
        let store = std::thread::Builder::new()
            .name("gif-store".into())
            .spawn(move || {
                crate::faults::part_of(code);
                let (mut at, mut list) = (0u64, Vec::new());
                for block in rx {
                    let packed = lz4_flex::block::compress(&block);
                    file.write_all(&packed).map_err(|e| format!("no room for the recording: {e}"))?;
                    list.push((at, packed.len() as u32));
                    at += packed.len() as u64;
                    stored2.store(at, Ordering::Relaxed);
                    let _ = spare_tx.send(block);
                }
                file.flush().map_err(|e| e.to_string())?;
                Ok(list)
            })
            .map_err(|e| e.to_string())?;
        Ok(GifRecorder {
            w: w as usize,
            h: h as usize,
            last: vec![0; (w * h * 4) as usize],
            round: 0.0,
            look: Default::default(),
            first: true,
            frames: Vec::new(),
            stored,
            colours,
            path,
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
        let rect = if self.first {
            Rect { x: 0, y: 0, w: self.w as i32, h: self.h as i32 }
        } else {
            match changed_rect(px, &self.last, self.w, self.h) {
                Some(r) => r,
                None => return Ok(()),
            }
        };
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
        self.frames.push(Meta { rect, time, offset: 0, len: 0, scene: self.scenes.len() });
        match self.to_store.as_ref().map(|t| t.send(block)) {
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
        let bins: Vec<(u32, Bin)> = self.bins.iter().enumerate().filter(|(_, b)| b.n > 0).map(|(i, b)| (i as u32, *b)).collect();
        for (i, _) in &bins {
            self.bins[*i as usize] = Bin::default();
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
        self.stored.load(Ordering::Relaxed)
    }

    /// Everything is in the temporary file.
    fn seal(&mut self) -> Result<(), String> {
        drop(self.to_store.take());
        let list = self.store.take().ok_or("already finished")?.join().unwrap_or_else(|_| Err("the recording's temporary file failed".into()))?;
        for (m, (at, len)) in self.frames.iter_mut().zip(list) {
            m.offset = at;
            m.len = len;
        }
        Ok(())
    }

    /// Before picture `i` is written.
    fn goes_on(&self, i: usize) -> Result<(), String> {
        let all = self.frames.len();
        self.look.saved((all + i) as i64, 2 * all as i64);
        self.look.goes_on()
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
        if self.w > 16_383 || self.h > 16_383 {
            return Err("too big for an exact copy (16,383 pixels a side)".into());
        }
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
        let mut src = std::fs::File::open(&self.path).map_err(e)?;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let mut picture = vec![0u8; self.w * self.h * 3];
        let ms = |t: i64| (t + 5_000) / 10_000;
        // Every frame is solid and replaces what's there: see-through parts would be smaller, but
        // some players' mixing is 1 of 255 off even for solid pixels (measured).
        type Job = (Rect, usize, Vec<u8>);
        let mut batch: Vec<Job> = Vec::new();
        let encode = |j: &Job| -> Result<Vec<u8>, String> {
            let (r, _, px) = j;
            let mut b = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut b).encode(px, r.w as u32, r.h as u32, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
            // Only the picture's own chunk goes into the animation.
            let at = b.windows(4).position(|w| w == b"VP8L").ok_or("unexpected picture")?;
            let len = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
            let end = (at + 8 + len + (len & 1)).min(b.len());
            let mut chunk = b[at..end].to_vec();
            if chunk.len() & 1 == 1 {
                chunk.push(0);
            }
            Ok(chunk)
        };
        let mut flush = |batch: &mut Vec<Job>| -> Result<(), String> {
            let jobs = std::mem::take(batch);
            let done: Vec<Result<Vec<u8>, String>> = std::thread::scope(|s| {
                let h: Vec<_> = jobs.iter()
                    .map(|j| {
                        s.spawn(|| {
                            crate::sys::pc::step_back();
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
                f.extend(u24((*dur).min(0xFF_FFFF)));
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
        for (i, m) in self.frames.iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                return Err("called off".into());
            }
            self.goes_on(i)?;
            let mut packed = vec![0u8; m.len as usize];
            src.seek(SeekFrom::Start(m.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(e)?;
            let (rw, rh) = (m.rect.w as usize, m.rect.h as usize);
            let delta = lz4_flex::block::decompress(&packed, rw * rh * 3).map_err(|e| e.to_string())?;
            let (x0, y0) = (m.rect.x as usize, m.rect.y as usize);
            // Frames start on even places.
            let r = Rect { x: (x0 & !1) as i32, y: (y0 & !1) as i32, w: (rw + (x0 & 1)) as i32, h: (rh + (y0 & 1)) as i32 };
            let mut px = Vec::with_capacity((r.w * r.h) as usize * 3);
            for y in r.y as usize..y0 + rh {
                for x in r.x as usize..x0 + rw {
                    let p = &mut picture[(y * self.w + x) * 3..][..3];
                    if x >= x0 && y >= y0 {
                        let d = &delta[((y - y0) * rw + x - x0) * 3..][..3];
                        for c in 0..3 {
                            p[c] ^= d[c];
                        }
                    }
                    px.extend_from_slice(&[p[2], p[1], p[0]]);
                }
            }
            let until = self.frames.get(i + 1).map(|n| n.time).unwrap_or(end.max(m.time + 200_000));
            batch.push((r, (ms(until) - ms(m.time)).max(1) as usize, px));
            if batch.len() >= cores {
                flush(&mut batch)?;
            }
        }
        flush(&mut batch)?;
        file.flush().map_err(e)?;
        let mut f = file.into_inner().map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(4)).and_then(|_| f.write_all(&((size - 8) as u32).to_le_bytes())).map_err(e)?;
        Ok(self.frames.len() as u64)
    }

    /// Write an animated PNG (APNG): every colour exact, only the changed part of each picture
    /// stored. Instead of `finish`.
    pub fn finish_apng(&mut self, out: &Path, end: i64) -> Result<u64, String> {
        if self.store.is_some() {
            self.seal()?;
        }
        let r = self.write_apng(out, end);
        if r.is_err() {
            let _ = std::fs::remove_file(out);
        }
        r
    }

    fn write_apng(&self, out: &Path, end: i64) -> Result<u64, String> {
        if self.frames.is_empty() {
            return Err("no pictures".into());
        }
        let e = |e: std::io::Error| e.to_string();
        let pe = |e: png::EncodingError| e.to_string();
        let file = BufWriter::with_capacity(1 << 20, std::fs::File::create(out).map_err(e)?);
        let mut enc = png::Encoder::new(file, self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Balanced);
        enc.set_animated(self.frames.len() as u32, 0).map_err(pe)?;
        let mut wr = enc.write_header().map_err(pe)?;
        let mut src = std::fs::File::open(&self.path).map_err(e)?;
        let mut picture = vec![0u8; self.w * self.h * 3];
        let ms = |t: i64| (t + 5_000) / 10_000;
        for (i, m) in self.frames.iter().enumerate() {
            self.goes_on(i)?;
            let mut packed = vec![0u8; m.len as usize];
            src.seek(SeekFrom::Start(m.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(e)?;
            let (rw, rh) = (m.rect.w as usize, m.rect.h as usize);
            let delta = lz4_flex::block::decompress(&packed, rw * rh * 3).map_err(|e| e.to_string())?;
            let (x0, y0) = (m.rect.x as usize, m.rect.y as usize);
            let mut px = Vec::with_capacity(rw * rh * 3);
            for y in 0..rh {
                for x in 0..rw {
                    let p = &mut picture[((y0 + y) * self.w + x0 + x) * 3..][..3];
                    let d = &delta[(y * rw + x) * 3..][..3];
                    for c in 0..3 {
                        p[c] ^= d[c];
                    }
                    px.extend_from_slice(&[p[2], p[1], p[0]]);
                }
            }
            let until = self.frames.get(i + 1).map(|n| n.time).unwrap_or(end.max(m.time + 200_000));
            // (A picture that stands for more than a minute has its time in tenths of a second.)
            let long = (ms(until) - ms(m.time)).max(1);
            let (delay, part) = if long > 65_535 { ((ms(until) + 50) / 100 - (ms(m.time) + 50) / 100, 10) } else { (long, 1000) };
            let delay = delay.min(65_535) as u16;
            wr.reset_frame_position().map_err(pe)?;
            wr.set_frame_dimension(rw as u32, rh as u32).map_err(pe)?;
            wr.set_frame_position(x0 as u32, y0 as u32).map_err(pe)?;
            wr.set_frame_delay(delay, part).map_err(pe)?;
            wr.set_blend_op(png::BlendOp::Source).map_err(pe)?;
            wr.set_dispose_op(png::DisposeOp::None).map_err(pe)?;
            wr.write_image_data(&px).map_err(pe)?;
        }
        wr.finish().map_err(pe)?;
        Ok(self.frames.len() as u64)
    }

    /// Choose the colours and write the GIF; the last picture lasts until `end`.
    pub fn finish(&mut self, out: &Path, end: i64, dither: bool) -> Result<u64, String> {
        if self.frames.is_empty() {
            return Err("nothing was recorded".into());
        }
        self.close_scene();
        self.seal()?;
        let (palettes, of_scene) = choose_palettes(&self.scenes, &self.look)?;
        self.scenes = Vec::new();
        self.bins = Vec::new();
        self.counts = None;
        let r = self.write(out, end, dither, &palettes, &of_scene);
        if r.is_err() {
            let _ = std::fs::remove_file(out);
        }
        r
    }

    fn write(&self, out: &Path, end: i64, dither: bool, palettes: &[Vec<[u8; 3]>], of_scene: &[usize]) -> Result<u64, String> {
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
        let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
        let mut enc = gif::Encoder::new(BufWriter::with_capacity(1 << 20, file), self.w as u16, self.h as u16, &table(first)).map_err(|e| e.to_string())?;
        enc.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
        let mappers: Vec<Mapper> = palettes.iter().map(|p| Mapper::new(p, dither)).collect();
        let mut src = std::fs::File::open(&self.path).map_err(|e| e.to_string())?;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        // The recording's pictures (B,G,R) and what the GIF shows (a colour, 0xFF000000 before the first).
        let mut picture = vec![0u8; self.w * self.h * 3];
        let mut shown = vec![0xFF00_0000u32; self.w * self.h];
        let cs = |t: i64| (t + 50_000) / 100_000;
        let mut batch: Vec<(gif::Frame<'static>, Option<Vec<u8>>)> = Vec::new();
        for (i, m) in self.frames.iter().enumerate() {
            self.goes_on(i)?;
            let mut packed = vec![0u8; m.len as usize];
            src.seek(SeekFrom::Start(m.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(|e| e.to_string())?;
            let (rw, rh) = (m.rect.w as usize, m.rect.h as usize);
            let delta = lz4_flex::block::decompress(&packed, rw * rh * 3).map_err(|e| e.to_string())?;
            let which = of_scene[m.scene];
            let map = &mappers[which];
            let clear = (palettes[which].len().min(COLOURS)) as u8;
            let mut idx = vec![0u8; rw * rh];
            let mut idx_clear = vec![0u8; rw * rh];
            let whole = i == 0;
            // Rows are independent: spread them over the processor's cores when there's much to do.
            let rows_per = if rw * rh < 60_000 { rh } else { rh.div_ceil(cores) }.max(1);
            let (x0, y0, w) = (m.rect.x as usize, m.rect.y as usize, self.w);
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
                let work = |k: usize, pic: &mut [u8], shown: &mut [u32], idx: &mut [u8], idx_clear: &mut [u8]| {
                    let mut cache = map.cache();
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
                            let changed = whole || d != [0, 0, 0];
                            for c in 0..3 {
                                p[c] ^= d[c];
                            }
                            if at_corners && outside(x0 + x, py) {
                                (idx[x], idx_clear[x]) = (clear, clear);
                                continue;
                            }
                            let n = map.pick(&mut cache, [p[2], p[1], p[0]], x0 + x, py);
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
                    work(0, pic_rows, shown_rows, &mut idx, &mut idx_clear);
                } else {
                    std::thread::scope(|s| {
                        let parts = pic_rows
                            .chunks_mut(rows_per * w * 3)
                            .zip(shown_rows.chunks_mut(rows_per * w))
                            .zip(idx.chunks_mut(rows_per * rw).zip(idx_clear.chunks_mut(rows_per * rw)));
                        for (k, ((p, sh), (a, b))) in parts.enumerate() {
                            let work = &work;
                            s.spawn(move || work(k, p, sh, a, b));
                        }
                    });
                }
            }
            let until = self.frames.get(i + 1).map(|n| n.time).unwrap_or(end.max(m.time + 200_000));
            let frame = gif::Frame {
                // GIF delays are in hundredths of a second: both ends are rounded on the
                // recording's own clock, so the GIF keeps its real length.
                delay: (cs(until) - cs(m.time)).clamp(2, 65_535) as u16,
                dispose: gif::DisposalMethod::Keep,
                transparent: Some(clear),
                left: m.rect.x as u16,
                top: m.rect.y as u16,
                width: rw as u16,
                height: rh as u16,
                palette: (which != 0).then(|| table(&palettes[which])),
                buffer: idx_clear.into(),
                ..Default::default()
            };
            // Writing unchanged pixels again (when that gives exactly the same picture) sometimes
            // compresses better than leaving them out: both are tried, the smaller one is kept.
            let other = (!whole && all_same.into_inner()).then_some(idx);
            batch.push((frame, other));
            if batch.len() >= cores {
                write_batch(&mut enc, &mut batch)?;
            }
        }
        write_batch(&mut enc, &mut batch)?;
        let mut file = enc.into_inner().map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        Ok(self.frames.len() as u64)
    }
}

impl Drop for GifRecorder {
    fn drop(&mut self) {
        drop(self.to_store.take());
        if let Some(s) = self.store.take() {
            let _ = s.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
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
                    crate::sys::pc::step_back();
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

// ---------------------------------------------------------------- choosing colours

/// Colours are compared where equal distances look about equally different: a little brighter
/// than the screen's own scale, green counting most, then red, then blue.
fn space(c: [f32; 3]) -> [f32; 3] {
    let v = |x: f32, w: f32| (x / 255.0).powf(1.2) * w;
    [v(c[0], 0.6), v(c[1], 1.0), v(c[2], 0.5)]
}

fn unspace(p: [f32; 3]) -> [u8; 3] {
    let v = |x: f32, w: f32| ((x / w).max(0.0).powf(1.0 / 1.2) * 255.0).round().clamp(0.0, 255.0) as u8;
    [v(p[0], 0.6), v(p[1], 1.0), v(p[2], 0.5)]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// Below 1: big plain areas count less than proportionally, so small details keep their colours.
const COUNT_POWER: f32 = 0.85;

/// A colour's place and how much it counts.
type Point = ([f32; 3], f32);

fn points(s: &Scene) -> Vec<Point> {
    if let Some(e) = &s.exact {
        return e
            .iter()
            .map(|(c, n)| {
                let [b, g, r, _] = c.to_le_bytes();
                (space([r as f32, g as f32, b as f32]), (*n as f32).powf(COUNT_POWER))
            })
            .collect();
    }
    s.bins
        .iter()
        .map(|(_, b)| {
            let n = b.n as f32;
            (space([b.sum[0] as f32 / n, b.sum[1] as f32 / n, b.sum[2] as f32 / n]), n.powf(COUNT_POWER))
        })
        .collect()
}

fn merge(a: &Scene, b: &Scene) -> Scene {
    let mut map: std::collections::HashMap<u32, Bin> = a.bins.iter().copied().collect();
    for (i, n) in &b.bins {
        let m = map.entry(*i).or_default();
        m.n += n.n;
        for c in 0..3 {
            m.sum[c] += n.sum[c];
        }
        if n.votes > m.votes {
            m.cand = n.cand;
            m.votes = n.votes;
        }
    }
    let exact = match (&a.exact, &b.exact) {
        (Some(x), Some(y)) => {
            let mut m: std::collections::BTreeMap<u32, u64> = x.iter().copied().collect();
            for (c, n) in y {
                *m.entry(*c).or_default() += n;
            }
            (m.len() <= MOST).then(|| m.into_iter().collect())
        }
        _ => None,
    };
    let mut bins: Vec<(u32, Bin)> = map.into_iter().collect();
    bins.sort_unstable_by_key(|(i, _)| *i);
    Scene { bins, exact }
}

fn error(pal: &[[u8; 3]], pts: &[Point]) -> f64 {
    let near = Nearest::new(pal);
    let (mut e, mut w) = (0f64, 0f64);
    for (p, n) in pts {
        e += near.find(*p).1 as f64 * *n as f64;
        w += *n as f64;
    }
    e / w.max(1.0)
}

/// One palette for as much of the recording as it serves well, and which palette each scene uses.
fn choose_palettes(scenes: &[Scene], look: &crate::movie::Look) -> Result<(Vec<Vec<[u8; 3]>>, Vec<usize>), String> {
    let mut out: Vec<Vec<[u8; 3]>> = Vec::new();
    let mut of = Vec::new();
    let mut group: Option<(Scene, Vec<[u8; 3]>)> = None;
    for s in scenes {
        look.goes_on()?;
        let own = palette(s);
        group = Some(match group.take() {
            None => (s.clone(), own),
            Some((g, gp)) => {
                let both = merge(&g, s);
                let shared = palette(&both);
                let (pts, gpts) = (points(s), points(&g));
                // Sharing is fine while neither side is visibly worse for it.
                let ok = |shared: f64, alone: f64| shared <= alone * 1.1 + 2e-6;
                if both.exact.as_ref().is_some_and(|e| e.len() <= COLOURS) || (ok(error(&shared, &pts), error(&own, &pts)) && ok(error(&shared, &gpts), error(&gp, &gpts))) {
                    (both, shared)
                } else {
                    out.push(gp);
                    (s.clone(), own)
                }
            }
        });
        of.push(out.len());
    }
    if let Some((_, p)) = group {
        out.push(p);
    }
    Ok((out, of))
}

/// The colours (at most 255) that serve a scene best.
fn palette(s: &Scene) -> Vec<[u8; 3]> {
    let rgb = |c: u32| {
        let [b, g, r, _] = c.to_le_bytes();
        [r, g, b]
    };
    if let Some(e) = s.exact.as_ref().filter(|e| e.len() <= COLOURS) {
        let mut v: Vec<[u8; 3]> = e.iter().map(|(c, _)| rgb(*c)).collect();
        if v.is_empty() {
            v.push([0, 0, 0]);
        }
        return v;
    }
    let pts = points(s);
    // Plain areas (a window's background, a title bar) keep their exact colour.
    let total: u64 = s.bins.iter().map(|(_, b)| b.n).sum();
    let mut plain: Vec<(u64, u32)> = s.bins.iter().filter(|(_, b)| b.votes * 400 > total && b.votes * 2 > b.n).map(|(_, b)| (b.votes, b.cand)).collect();
    plain.sort_unstable_by(|a, b| b.cmp(a));
    plain.truncate(64);
    let fixed: Vec<[f32; 3]> = plain.iter().map(|(_, c)| space(rgb(*c).map(|v| v as f32))).collect();
    let mut centres = split(&pts, COLOURS - fixed.len());
    let rounds = if pts.len() > 80_000 { 5 } else { 12 };
    for _ in 0..rounds {
        let all: Vec<[f32; 3]> = fixed.iter().chain(&centres).copied().collect();
        let near = Nearest::of(&all);
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
        let part = pts.len().div_ceil(cores).max(1);
        let sums: Vec<Vec<[f64; 4]>> = std::thread::scope(|sc| {
            let jobs: Vec<_> = pts
                .chunks(part)
                .map(|c| {
                    let near = &near;
                    let k = all.len();
                    sc.spawn(move || {
                        let mut t = vec![[0f64; 4]; k];
                        for (p, n) in c {
                            let (i, _) = near.find(*p);
                            for a in 0..3 {
                                t[i][a] += p[a] as f64 * *n as f64;
                            }
                            t[i][3] += *n as f64;
                        }
                        t
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        let mut moved = 0f32;
        for (k, c) in centres.iter_mut().enumerate() {
            let i = fixed.len() + k;
            let mut t = [0f64; 4];
            for s in &sums {
                for a in 0..4 {
                    t[a] += s[i][a];
                }
            }
            if t[3] > 0.0 {
                let n = [(t[0] / t[3]) as f32, (t[1] / t[3]) as f32, (t[2] / t[3]) as f32];
                moved = moved.max(dist(n, *c));
                *c = n;
            }
        }
        if moved < 1e-7 {
            break;
        }
    }
    let mut out: Vec<[u8; 3]> = plain.iter().map(|(_, c)| rgb(*c)).collect();
    out.extend(centres.iter().map(|c| unspace(*c)));
    out.sort_unstable();
    out.dedup();
    out
}

/// First guess: keep splitting the group whose colours differ most, along its widest direction.
fn split(pts: &[Point], k: usize) -> Vec<[f32; 3]> {
    struct Group {
        ids: Vec<u32>,
        mean: [f32; 3],
        axis: usize,
        spread: f64,
    }
    let make = |ids: Vec<u32>| -> Group {
        let (mut w, mut m, mut q) = (0f64, [0f64; 3], [0f64; 3]);
        for i in &ids {
            let (p, n) = pts[*i as usize];
            w += n as f64;
            for a in 0..3 {
                m[a] += p[a] as f64 * n as f64;
                q[a] += (p[a] as f64).powi(2) * n as f64;
            }
        }
        let w1 = w.max(1e-12);
        let var = [0, 1, 2].map(|a| (q[a] - m[a] * m[a] / w1).max(0.0));
        let axis = (0..3).max_by(|a, b| var[*a].total_cmp(&var[*b])).unwrap_or(0);
        Group { ids, mean: m.map(|v| (v / w1) as f32), axis, spread: var.iter().sum() }
    };
    let mut groups = vec![make((0..pts.len() as u32).collect())];
    while groups.len() < k {
        let Some(g) = (0..groups.len()).filter(|g| groups[*g].ids.len() > 1).max_by(|a, b| groups[*a].spread.total_cmp(&groups[*b].spread)) else { break };
        if groups[g].spread <= 0.0 {
            break;
        }
        let Group { ids, mean, axis, .. } = groups.swap_remove(g);
        let (a, b): (Vec<u32>, Vec<u32>) = ids.into_iter().partition(|i| pts[*i as usize].0[axis] <= mean[axis]);
        if a.is_empty() || b.is_empty() {
            // All in one place along every direction that matters: not worth more colours.
            let mut g = make(if a.is_empty() { b } else { a });
            g.spread = 0.0;
            groups.push(g);
            continue;
        }
        groups.push(make(a));
        groups.push(make(b));
    }
    groups.into_iter().map(|g| g.mean).collect()
}

/// Finds the closest colour (checked against every one; laid out so the processor does several
/// at once).
struct Nearest {
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
}

impl Nearest {
    fn new(pal: &[[u8; 3]]) -> Nearest {
        Self::of(&pal.iter().map(|c| space(c.map(|v| v as f32))).collect::<Vec<_>>())
    }

    fn of(c: &[[f32; 3]]) -> Nearest {
        Nearest { x: c.iter().map(|c| c[0]).collect(), y: c.iter().map(|c| c[1]).collect(), z: c.iter().map(|c| c[2]).collect() }
    }

    fn find(&self, p: [f32; 3]) -> (usize, f32) {
        let n = self.x.len();
        let mut d = [f32::MAX; 256];
        let (x, y, z) = (&self.x[..n], &self.y[..n], &self.z[..n]);
        for i in 0..n {
            let (a, b, c) = (x[i] - p[0], y[i] - p[1], z[i] - p[2]);
            d[i] = a * a + b * b + c * c;
        }
        let best = d[..n].iter().fold(f32::MAX, |a, b| a.min(*b));
        (d[..n].iter().position(|v| *v == best).unwrap_or(0), best)
    }
}

// ---------------------------------------------------------------- colours to indexes

/// The 8×8 ordered pattern, 0..64.
const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// How strongly mixing two colours counts against how far apart they are (higher = less pattern).
/// Measured: 0.35 looked closest from further away but was further from the recording up close;
/// 0.85 is at least as close as the old per-frame colours either way.
const PATTERN_COST: f32 = 0.85;

struct Mapper {
    near: Nearest,
    rgb: Vec<u32>,
    dither: bool,
    cost: f32,
    exact: std::collections::HashMap<u32, u8>,
}

/// Answers kept for one thread: colour → (index, second index, how many of 64 places get the second).
struct Cache(Vec<(u32, u8, u8, u8)>);

impl Mapper {
    fn new(pal: &[[u8; 3]], dither: bool) -> Mapper {
        let rgb: Vec<u32> = pal.iter().map(|c| u32::from_le_bytes([c[0], c[1], c[2], 0])).collect();
        let exact = rgb.iter().enumerate().map(|(i, c)| (*c, i as u8)).collect();
        Mapper { near: Nearest::new(pal), rgb, dither, cost: PATTERN_COST, exact }
    }

    fn cache(&self) -> Cache {
        Cache(vec![(u32::MAX, 0, 0, 0); 1 << 15])
    }

    #[inline]
    fn pick(&self, cache: &mut Cache, c: [u8; 3], x: usize, y: usize) -> u8 {
        let key = u32::from_le_bytes([c[0], c[1], c[2], 0]);
        let slot = &mut cache.0[(key.wrapping_mul(0x9E37_79B1) >> 17) as usize];
        if slot.0 != key {
            let (a, b, t) = self.mix(c, key);
            *slot = (key, a, b, t);
        }
        let (_, a, b, t) = *slot;
        if BAYER[y & 7][x & 7] < t { b } else { a }
    }

    /// The closest colour, and another to mix in (in `t` of 64 places) when that gets closer.
    fn mix(&self, c: [u8; 3], key: u32) -> (u8, u8, u8) {
        if let Some(i) = self.exact.get(&key) {
            return (*i, *i, 0);
        }
        let p = space(c.map(|v| v as f32));
        let (a, best) = self.near.find(p);
        // Less than about two steps of a channel away: no need.
        if !self.dither || best < 6e-5 {
            return (a as u8, a as u8, 0);
        }
        let n = &self.near;
        let o = [n.x[a], n.y[a], n.z[a]];
        let e = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
        let (mut pick, mut share, mut cost) = (a, 0f32, best);
        for i in 0..n.x.len() {
            let d = [n.x[i] - o[0], n.y[i] - o[1], n.z[i] - o[2]];
            let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if dd <= 0.0 {
                continue;
            }
            let t = ((e[0] * d[0] + e[1] * d[1] + e[2] * d[2]) / dd).clamp(0.0, 0.5);
            if t <= 0.0 {
                continue;
            }
            let left = (e[0] - t * d[0]).powi(2) + (e[1] - t * d[1]).powi(2) + (e[2] - t * d[2]).powi(2);
            let k = left + self.cost * t * (1.0 - t) * dd;
            if k < cost {
                (pick, share, cost) = (i, t, k);
            }
        }
        (a as u8, pick as u8, (share * 64.0).round() as u8)
    }
}

#[cfg(test)]
mod tests {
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

    fn noise(x: u32, y: u32, s: u32) -> u8 {
        ((x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ s.wrapping_mul(2_147_483_647)).wrapping_mul(1_274_126_177) >> 16) as u8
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
}
