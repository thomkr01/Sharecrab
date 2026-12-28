//! Writes the pictures of a recording as a GIF, while more of them still come: its colours are chosen for one stretch
//! after the other, and a picture is written as soon as those of its stretch are known. Little is left when the
//! recording is stopped. What can't keep up is taken from the temporary file afterwards.

use super::colours::{self, Mapper, Palettes};
use super::{both_changes, near, placed, Kept, Meta, Room, Scene, COLOURS, NOTHING};
use crate::area::Rect;
use crate::cores;
use std::collections::VecDeque;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvError, TryRecvError};
use std::sync::Arc;

/// How a GIF is made of its pictures.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Style {
    /// Mix colours with a fixed pattern where there are more than 255.
    pub dither: bool,
    /// A smaller file, whose colours can be a little off.
    pub near: bool,
    /// Larger pictures are shrunk to this width before they are kept. 0: none are.
    pub width: u32,
}

impl Style {
    /// How large the GIF of such pictures is. None becomes larger.
    pub fn size(&self, w: u32, h: u32) -> (u32, u32) {
        if self.width == 0 || self.width >= w {
            return (w, h);
        }
        let high = (u64::from(h) * u64::from(self.width) + u64::from(w) / 2) / u64::from(w);
        (self.width, (high as u32).max(1))
    }
}

/// The most time that a GIF can give one picture, in hundredths of a second.
const LONGEST: i64 = u16::MAX as i64;

/// What comes to the thread that writes.
pub(super) enum Step {
    /// It's in the temporary file.
    Picture(Meta),
    /// All pictures of this stretch are recorded.
    Scene(Scene),
    /// The last picture lasts until then.
    End(i64),
}

/// What a whole GIF is like: its size, a window's round corners, how often it plays, and the most bytes that it can take.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub size: (usize, usize),
    pub round: f32,
    pub repeat: gif::Repeat,
    pub most: u64,
}

/// Chooses the colours as the stretches come, and writes the GIF meanwhile if it's known where.
pub(super) struct Follower {
    steps: Receiver<Step>,
    kept: PathBuf,
    shape: Shape,
    to: Option<(PathBuf, Style)>,
    /// How large that file is.
    written: Arc<AtomicU64>,
    palettes: Palettes,
    /// Pictures that aren't in the GIF yet.
    waiting: VecDeque<Meta>,
    film: Option<Film>,
    /// Its file is there.
    begun: bool,
    end: Option<i64>,
    state: Result<(), String>,
}

impl Follower {
    pub fn new(steps: Receiver<Step>, kept: &Kept, shape: Shape, to: Option<(PathBuf, Style)>) -> Follower {
        let (kept, written) = (kept.path.clone(), kept.written.clone());
        Follower { steps, kept, shape, to, written, palettes: Palettes::default(), waiting: VecDeque::new(), film: None, begun: false, end: None, state: Ok(()) }
    }

    /// Works until all is done, or until it `stops`: another thread can go on with it. `slowly`: it's still recorded.
    pub fn go_on(&mut self, slowly: bool, stops: impl Fn() -> bool) {
        while !stops() {
            // The next picture can be written once its colours are known, and how long it stays. (The second stretch can
            // still change the colours of the first.)
            let known = self.end.is_some() || self.waiting.len() > 1 && self.palettes.stretches() > 1;
            let ready = known && self.state.is_ok() && self.waiting.front().is_some_and(|m| self.palettes.of(m.scene).is_some());
            let step = if ready { self.steps.try_recv() } else { self.steps.recv().map_err(|RecvError| TryRecvError::Disconnected) };
            match step {
                Ok(Step::Picture(m)) if self.to.is_some() && self.state.is_ok() => self.waiting.push_back(m),
                Ok(Step::Picture(_)) => {}
                Ok(Step::Scene(scene)) => self.palettes.add(&scene),
                Ok(Step::End(time)) => self.end = Some(time),
                Err(_) if ready => {
                    self.state = self.write_next(slowly);
                    if self.state.is_err() {
                        self.remove();
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn write_next(&mut self, slowly: bool) -> Result<(), String> {
        let (Some((to, style)), Some(m)) = (&self.to, self.waiting.pop_front()) else { return Ok(()) };
        let film = match &mut self.film {
            Some(film) => film,
            None => {
                self.begun = true;
                self.film.insert(Film::new(to, &self.kept, self.shape, *style, &self.palettes, slowly)?)
            }
        };
        film.slowly = slowly;
        let next = self.waiting.front().map(|m| m.time);
        film.picture(&m, &self.palettes, next.or(self.end).unwrap_or(m.time), next.is_none())?;
        self.written.store(film.safe.1, Relaxed);
        Ok(())
    }

    /// A file without its end goes again. (Only what was begun here is there.)
    pub fn remove(&mut self) {
        self.film = None;
        if let (true, Some((to, _))) = (std::mem::take(&mut self.begun), &self.to) {
            let _ = std::fs::remove_file(to);
            self.written.store(0, Relaxed);
        }
    }

    /// The colours of the whole recording, and what became of the GIF that was written meanwhile: how many pictures it
    /// has. (None: none was wanted, or it isn't whole.)
    pub fn end(mut self) -> (Palettes, Option<u64>) {
        let whole = self.end.is_some() && self.waiting.is_empty() && self.state.is_ok();
        let made = self.film.take().filter(|_| whole).and_then(|film| film.end().ok());
        if made.is_none() {
            self.remove();
        }
        (self.palettes, made)
    }
}

/// A picture that is ready but for what comes after it.
struct Held {
    frame: gif::Frame<'static>,
    rect: Rect,
    /// Its pixels, with those that stay as they are left out; and all of them, when that shows the same.
    left_out: Vec<u8>,
    all: Option<Vec<u8>>,
    clear: u8,
    lasts: i64,
}

/// A GIF that is written, one picture after the other.
pub(super) struct Film {
    enc: gif::Encoder<BufWriter<Room>>,
    shape: Shape,
    style: Style,
    kept: std::fs::File,
    /// The recording's newest picture (B,G,R) and what the GIF shows (a colour, or NOTHING).
    picture: Vec<u8>,
    shown: Vec<u32>,
    /// Where the pictures so far end, in hundredths of a second.
    at: Option<i64>,
    /// A picture that is left out: what changed in it waits for the next one, and whether the one before goes.
    waiting: Option<(Rect, Vec<u8>, bool)>,
    held: Option<Held>,
    /// The colours that count where a picture has none of its own, and which these are.
    main: Vec<u8>,
    which: usize,
    mappers: Vec<Mapper>,
    /// What each thread found out about the colours of palette `known_of`.
    known: Vec<colours::Cache>,
    known_of: usize,
    batch: Vec<(gif::Frame<'static>, Option<Vec<u8>>)>,
    written: u64,
    /// How many pictures are in the file for certain, and where the last of them ends.
    pub safe: (u64, u64),
    /// It's still recorded: only half of the cores help.
    pub slowly: bool,
}

/// The colours as they stand in the file.
fn table(p: &[[u8; 3]]) -> Vec<u8> {
    // Index 255 is "leave as it is".
    let mut t: Vec<u8> = p.iter().flatten().copied().collect();
    if p.len() < COLOURS {
        // Few colours: the next free index is the transparent one (smaller codes).
        t.extend_from_slice(&[0, 0, 0]);
    } else {
        t.resize(768, 0);
    }
    t
}

impl Film {
    pub fn new(out: &Path, kept: &Path, shape: Shape, style: Style, palettes: &Palettes, slowly: bool) -> Result<Film, String> {
        let (w, h) = shape.size;
        let side = |long: usize| u16::try_from(long).map_err(|_| format!("a GIF holds at most 65535×65535 pixels, this one has {w}×{h}"));
        let (wide, high) = (side(w)?, side(h)?);
        let file = Room { file: std::fs::File::create(out).map_err(|e| e.to_string())?, left: shape.most };
        // (Those of the second stretch: the first is one picture alone.)
        let which = palettes.of(1).or(palettes.of(0)).ok_or("nothing was recorded")?;
        let main = table(&palettes.all[which]);
        let mut enc = gif::Encoder::new(BufWriter::with_capacity(1 << 20, file), wide, high, &main).map_err(|e| e.to_string())?;
        if shape.repeat != gif::Repeat::Finite(0) {
            enc.set_repeat(shape.repeat).map_err(|e| e.to_string())?;
        }
        Ok(Film {
            enc,
            shape,
            style,
            kept: std::fs::File::open(kept).map_err(|e| e.to_string())?,
            picture: vec![0; w * h * 3],
            shown: vec![NOTHING; w * h],
            at: None,
            waiting: None,
            held: None,
            main,
            which,
            mappers: Vec::new(),
            known: Vec::new(),
            known_of: 0,
            batch: Vec::new(),
            written: 0,
            safe: (0, 0),
            slowly,
        })
    }

    /// How many threads help. Together their pictures take no more memory than four in 4K.
    fn cores(&self) -> usize {
        let (w, h) = self.shape.size;
        let all = cores::pictures(cores::MOST, (w * h) as u64);
        if self.slowly { all.min(cores::usable(cores::MOST) / 2).max(1) } else { all }
    }

    /// The recording's next picture, which stays until `until` (100 ns). The `last` one always has its time.
    /// Programs play a time below 2 hundredths far too slowly, so a picture that has less borrows from the next one. One
    /// that nothing is left for is left out: the file keeps the recording's own clock, never more than that behind.
    pub fn picture(&mut self, m: &Meta, palettes: &Palettes, until: i64, last: bool) -> Result<(), String> {
        let delta = m.change(&mut self.kept)?;
        let (rect, delta, goes) = match self.waiting.take() {
            Some((part, before, goes)) => {
                let (rect, delta) = both_changes((part, before), (m.rect, delta));
                (rect, delta, goes || m.cleared)
            }
            None => (m.rect, delta, m.cleared),
        };
        let hundredths = |t: i64| (t + 50_000) / 100_000;
        let at = self.at.unwrap_or(hundredths(m.time));
        let left = hundredths(if last { until.max(m.time + 200_000) } else { until }) - at;
        if left <= 0 && !last {
            (self.at, self.waiting) = (Some(at), Some((rect, delta, goes)));
            return Ok(());
        }
        let lasts = left.max(2);
        self.at = Some(at + lasts);
        self.place_held(goes)?;
        let which = palettes.of(m.scene).ok_or("its colours aren't known")?;
        for p in &palettes.all[self.mappers.len()..] {
            self.mappers.push(Mapper::new(p, self.style.dither));
        }
        let clear = palettes.all[which].len().min(COLOURS) as u8;
        let (left_out, all) = self.pixels(m, rect, &delta, which, clear);
        let frame = gif::Frame { transparent: Some(clear), palette: (which != self.which).then(|| table(&palettes.all[which])), ..Default::default() };
        self.held = Some(Held { frame, rect, left_out, all, clear, lasts });
        self.written += 1;
        Ok(())
    }

    /// The index of each pixel in `rect`, as `Held` keeps them.
    fn pixels(&mut self, m: &Meta, rect: Rect, delta: &[u8], which: usize, clear: u8) -> (Vec<u8>, Option<Vec<u8>>) {
        let (rw, rh) = (rect.w as usize, rect.h as usize);
        let (x0, y0, (w, h)) = (rect.x as usize, rect.y as usize, self.shape.size);
        let (mut idx, mut idx_clear) = (vec![0u8; rw * rh], vec![0u8; rw * rh]);
        let whole = self.written == 0;
        // Rows are independent: spread them over the processor's cores when there's much to do.
        let rows_per = if rw * rh < 60_000 { rh } else { rh.div_ceil(self.cores()) }.max(1);
        let all_same = AtomicBool::new(true);
        let round = self.shape.round;
        // Outside the window's round corners.
        let outside = |x: usize, y: usize| {
            let from_edge = |v: usize, size: usize| round - (v.min(size - 1 - v) as f32 + 0.5);
            let (dx, dy) = (from_edge(x, w), from_edge(y, h));
            dx > 0.0 && dy > 0.0 && dx.hypot(dy) > round
        };
        let hole = |x: usize, y: usize| m.holes.as_ref().is_some_and(|h| h[(y * w + x) / 8] >> ((y * w + x) % 8) & 1 != 0);
        let map = &self.mappers[which];
        if self.known_of != which {
            self.known.clear();
            self.known_of = which;
        }
        self.known.resize_with(rh.div_ceil(rows_per).max(self.known.len()), || map.cache());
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
                all_same.store(false, Relaxed);
            }
        };
        let pic_rows = &mut self.picture[y0 * w * 3..(y0 + rh) * w * 3];
        let shown_rows = &mut self.shown[y0 * w..(y0 + rh) * w];
        if rows_per >= rh {
            work(0, &mut self.known[0], pic_rows, shown_rows, &mut idx, &mut idx_clear);
        } else {
            std::thread::scope(|s| {
                let parts = pic_rows
                    .chunks_mut(rows_per * w * 3)
                    .zip(shown_rows.chunks_mut(rows_per * w))
                    .zip(idx.chunks_mut(rows_per * rw).zip(idx_clear.chunks_mut(rows_per * rw)));
                for ((k, cache), ((p, sh), (a, b))) in self.known.iter_mut().enumerate().zip(parts) {
                    let work = &work;
                    s.spawn(move || {
                        crate::os::pc::step_back();
                        work(k, cache, p, sh, a, b)
                    });
                }
            });
        }
        // Writing unchanged pixels again (when that gives exactly the same picture) sometimes
        // compresses better than leaving them out: both are tried, the smaller one is kept.
        (idx_clear, (!whole && all_same.into_inner()).then_some(idx))
    }

    /// The picture before has its place now. `goes`: the next one has see-through pixels where this one is seen, so all
    /// of it is taken away after its time.
    fn place_held(&mut self, goes: bool) -> Result<(), String> {
        let Some(Held { frame, mut rect, mut left_out, mut all, clear, mut lasts }) = self.held.take() else { return Ok(()) };
        if goes {
            self.shown.fill(NOTHING);
            let (w, h) = self.shape.size;
            let whole = Rect { x: 0, y: 0, w: w as i32, h: h as i32 };
            left_out = placed(&left_out, rect, whole, clear);
            all = all.map(|all| placed(&all, rect, whole, clear));
            rect = whole;
        }
        let frame = gif::Frame { left: rect.x as u16, top: rect.y as u16, width: rect.w as u16, height: rect.h as u16, ..frame };
        let mut pixels = (left_out, all);
        loop {
            // A picture stands for at most 655 s: a longer one goes on with one that changes nothing.
            let part = if lasts > LONGEST { (lasts - 2).min(LONGEST) } else { lasts };
            lasts -= part;
            let dispose = if goes && lasts == 0 { gif::DisposalMethod::Background } else { gif::DisposalMethod::Keep };
            let (left_out, all) = std::mem::take(&mut pixels);
            pixels.0 = if lasts > 0 { vec![clear; left_out.len()] } else { Vec::new() };
            self.batch.push((gif::Frame { delay: part as u16, dispose, buffer: left_out.into(), ..frame.clone() }, all));
            if lasts == 0 {
                break;
            }
        }
        if self.batch.len() >= self.cores() {
            self.write_batch()?;
            let file = self.enc.get_mut();
            file.flush().map_err(|e| e.to_string())?;
            self.safe = (self.written, file.get_mut().file.stream_position().map_err(|e| e.to_string())?);
        }
        Ok(())
    }

    fn write_batch(&mut self) -> Result<(), String> {
        let frames = std::mem::take(&mut self.batch);
        let (near, main) = (self.style.near, &self.main);
        // (None: it would take as many bytes as this other one, or more.)
        let pack = |frame: &gif::Frame<'static>, pixels: &[u8], left_out: &[u8], other: Option<&[u8]>| {
            let most = other.map_or(usize::MAX, <[u8]>::len);
            if near {
                near::packed(pixels, left_out, frame.palette.as_deref().unwrap_or(main), frame.transparent, most)
            } else {
                let mut frame = gif::Frame { buffer: pixels.to_vec().into(), palette: None, ..*frame };
                frame.make_lzw_pre_encoded();
                Some(frame.buffer.into_owned()).filter(|packed| packed.len() < most)
            }
        };
        let ready: Result<Vec<gif::Frame>, _> = std::thread::scope(|s| {
            let jobs: Vec<_> = frames
                .into_iter()
                .map(|(mut frame, all)| {
                    let pack = &pack;
                    s.spawn(move || {
                        crate::os::pc::step_back();
                        let left_out = std::mem::take(&mut frame.buffer).into_owned();
                        let first = pack(&frame, &left_out, &left_out, None).unwrap_or_default();
                        let shorter = all.and_then(|all| pack(&frame, &all, &left_out, Some(&first)));
                        frame.buffer = shorter.unwrap_or(first).into();
                        frame
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join()).collect()
        });
        // (One that is missing would damage all after it.)
        for f in ready.map_err(|_| "a picture of it failed")? {
            self.enc.write_lzw_pre_encoded_frame(&f).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Nothing comes any more. How many pictures it has.
    pub fn end(mut self) -> Result<u64, String> {
        self.place_held(false)?;
        self.write_batch()?;
        self.enc.into_inner().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())?;
        Ok(self.written)
    }
}

impl Meta {
    /// What changed (B,G,R), as the difference to the picture before.
    pub(super) fn change(&self, kept: &mut std::fs::File) -> Result<Vec<u8>, String> {
        let mut packed = vec![0u8; self.len as usize];
        kept.seek(SeekFrom::Start(self.offset)).and_then(|_| kept.read_exact(&mut packed)).map_err(|e| e.to_string())?;
        lz4_flex::block::decompress(&packed, (self.rect.w * self.rect.h) as usize * 3).map_err(|e| e.to_string())
    }
}
