//! Reads the text in a picture, for the search and, where the system has no reader of its own, when the
//! person asks for it. Everything happens on this PC: two small models in
//! the program (assets/textreader), one that finds the lines and one that reads a line.
//!
//! It runs in a process of its own (`--read-text`), started when there is something to read and
//! ended soon after: all its memory goes back to Windows, and a picture that breaks it can't take
//! Sharecrab along. Paths go in and text comes out, one JSON line each.

use rten::{op_registry, Model, ModelOptions, RunOptions};
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;
use crate::history::Item;
use crate::tables;
use crate::textindex::Index;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// What was read, or why nothing was. This is what goes from the one process to the other.
type Answer = Result<String, String>;

/// A picture to read. This is what goes to the other process.
#[derive(serde::Serialize, serde::Deserialize)]
struct Ask {
    path: String,
    /// The person wants to see the text, not only find it: how much larger the picture is made first.
    to_see: Option<f32>,
}

/// The reading process, seen from Sharecrab. It ends when this is dropped.
struct Other {
    process: Child,
    paths: ChildStdin,
    answers: Receiver<Answer>,
}

impl Other {
    fn start() -> std::io::Result<Other> {
        let mut process = Command::new(crate::os::files::own_program()?).arg("--read-text").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (Some(paths), Some(out)) = (process.stdin.take(), process.stdout.take()) else { return Err(std::io::ErrorKind::BrokenPipe.into()) };
        let (send, answers) = std::sync::mpsc::channel();
        // (Its own thread, so that waiting for an answer can be broken off. It ends with the process.)
        std::thread::spawn(move || {
            for answer in BufReader::new(out).lines().map_while(Result::ok).map_while(|l| serde_json::from_str(&l).ok()) {
                let _ = send.send(answer);
            }
        });
        Ok(Other { process, paths, answers })
    }

    /// The text in a picture, or an error when the process has ended or takes far too long. None:
    /// `may` said no meanwhile. After both, another process has to be started.
    fn read(&mut self, ask: &Ask, may: impl Fn() -> bool) -> Option<Result<Answer, ()>> {
        const TOO_LONG: Duration = Duration::from_secs(600);
        let since = Instant::now();
        let Ok(line) = serde_json::to_string(ask) else { return Some(Err(())) };
        if writeln!(self.paths, "{line}").is_err() {
            return Some(Err(()));
        }
        loop {
            match self.answers.recv_timeout(Duration::from_secs(1)) {
                Ok(answer) => return Some(Ok(answer)),
                Err(RecvTimeoutError::Timeout) if since.elapsed() < TOO_LONG => {
                    if !may() {
                        return None;
                    }
                }
                Err(_) => return Some(Err(())),
            }
        }
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The text in a picture that the person asks for. The other process gets the picture as a file without a
/// name, which is gone with this process. It's in memory where the system has a folder for that.
#[cfg(not(windows))]
pub fn once(img: &image::RgbaImage, larger: f32) -> Answer {
    use std::os::fd::AsRawFd;
    let folder = crate::os::files::set_folder(std::env::var_os("XDG_RUNTIME_DIR")).unwrap_or_else(std::env::temp_dir);
    let path = folder.join(format!("sharecrab-text-{:016x}.bmp", crate::naming::random_u64()));
    let file = crate::os::files::create_private(&path).and_then(|file| std::fs::remove_file(&path).map(|()| file)).map_err(|e| e.to_string())?;
    img.write_to(&mut std::io::BufWriter::new(&file), image::ImageFormat::Bmp).map_err(|e| e.to_string())?;
    let ask = Ask { path: format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd()), to_see: Some(larger) };
    let answer = Other::start().map_err(|e| e.to_string())?.read(&ask, || true);
    answer.and_then(Result::ok).unwrap_or_else(|| Err("the text reader stopped".into()))
}

/// The same in this process, and as the search reads it too.
#[cfg(test)]
pub fn read_here(img: &image::RgbaImage) -> String {
    let reader = Reader::new(1).unwrap();
    let larger = crate::ocr::prepare(img, 2.0, 10_000);
    [(img, false), (&larger, true)].map(|(img, to_see)| reader.text(&Picture::from(img.clone().into()), to_see).unwrap()).join("\n")
}

/// Reads the pictures that weren't read yet, the newest first, one at a time. For a thread of its
/// own; it ends when nobody can wake it any more. `wake`: something is new, or the switch was used.
/// `may`: is now a good moment for this picture? `told`: how many are read, of how many.
pub fn work(index: &Index, wake: &Receiver<()>, may: impl Fn(&Item) -> bool, told: impl Fn(usize, usize)) {
    const AFTER_CAPTURE: Duration = Duration::from_secs(3);
    const ASK_AGAIN: Duration = Duration::from_secs(60);
    const UNUSED: Duration = Duration::from_secs(20);
    const LOOK_AGAIN: Duration = Duration::from_secs(600);
    // Another copy of Sharecrab may be doing this.
    let _only = loop {
        match index.only_reader() {
            Some(l) => break l,
            None if wake.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Disconnected) => return,
            None => {}
        }
    };
    let mut other: Option<Other> = None;
    // Those that couldn't be read: when, and how often. Tried again after an hour, then two, four...
    let mut failed: HashMap<(String, u64), (Instant, u32)> = HashMap::new();
    let fail = |failed: &mut HashMap<(String, u64), (Instant, u32)>, this| {
        let (when, times) = failed.entry(this).or_insert((Instant::now(), 0));
        (*when, *times) = (Instant::now(), *times + 1);
    };
    loop {
        let (left, all) = index.unread().unwrap_or_default();
        let mut woken = false;
        // Nothing (more) can be read until something changes.
        let mut stuck = true;
        let mut ended = 0;
        for (n, item) in left.iter().enumerate() {
            told(all - left.len() + n, all);
            // (None: deleted just now, or the index is busy.)
            let Some(before) = index.before(&item.path) else { continue };
            let this = (item.path.clone(), before.time);
            // (Before the wait for a good moment: there is nothing to wait for.)
            if failed.get(&this).is_some_and(|(when, times)| when.elapsed() < Duration::from_secs(3600 << (times - 1).min(10))) {
                continue;
            }
            while !may(item) && !woken {
                other = None;
                match wake.recv_timeout(ASK_AGAIN) {
                    Ok(()) => woken = true,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if woken || !matches!(wake.try_recv(), Err(TryRecvError::Empty)) {
                woken = true;
                break;
            }
            // (As it is after the wait.)
            let Some(before) = index.before(&item.path) else { continue };
            let this = (item.path.clone(), before.time);
            if other.is_none() {
                other = Other::start().ok();
            }
            // (Can't be started: that isn't about this picture.)
            let Some(process) = &mut other else {
                stuck = true;
                break;
            };
            match process.read(&Ask { path: item.path.clone(), to_see: None }, || may(item)) {
                Some(Ok(Ok(text))) => {
                    ended = 0;
                    // The drive may be full: not now.
                    if index.add(&item.path, before, &text).is_err() {
                        stuck = true;
                        break;
                    }
                    stuck = false;
                }
                Some(Ok(Err(_))) => {
                    fail(&mut failed, this);
                }
                // If it ends each time, this isn't going to work.
                Some(Err(())) => {
                    other = None;
                    fail(&mut failed, this);
                    ended += 1;
                    if ended == 3 {
                        stuck = true;
                        break;
                    }
                }
                // A game started: the process may not keep its memory. Again later.
                None => {
                    other = None;
                    stuck = false;
                }
            }
        }
        // Once more through the list before waiting: a picture may have changed while it was read.
        if stuck && !woken {
            told(all, all);
            if wake.recv_timeout(UNUSED) == Err(RecvTimeoutError::Timeout) {
                other = None;
                // (Now and then also unasked, for what couldn't be read just then.)
                let next = if left.is_empty() { wake.recv().map_err(|_| RecvTimeoutError::Disconnected) } else { wake.recv_timeout(LOOK_AGAIN) };
                match next {
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                    Ok(()) => {}
                }
            }
            woken = true;
        }
        if woken {
            // Pasting and uploading a new capture go first. (Also ends when nobody is left to wake it.)
            std::thread::sleep(AFTER_CAPTURE);
            while wake.try_recv().is_ok() {}
            if wake.try_recv() == Err(TryRecvError::Disconnected) {
                return;
            }
        }
    }
}

/// For the check of a finished program: does it read its test picture?
#[cfg(windows)]
pub fn check() -> bool {
    Reader::new(1).and_then(|r| r.read(Path::new("assets/textreader/test.png"))).is_ok_and(|t| t.contains("Invoice 2026-1187"))
}

/// `--read-text`: a picture's path in each line of the input, an answer in each line of the output. Ends with
/// the input, so also when Sharecrab ends.
pub fn serve() {
    // What goes wrong is told to nobody but the other process: a message or a crash report from
    // Windows could hold some of the text.
    std::panic::set_hook(Box::new(|_| std::process::exit(1)));
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};
        use windows_sys::Win32::System::ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP};
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        // (Without memory left it ends in a way that is reported all the same: without the text.)
        let _ = WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
    }
    let (send, asks) = std::sync::mpsc::channel::<Ask>();
    std::thread::spawn(move || {
        let mut reader = None;
        for ask in asks {
            // The search takes what others leave of the processor. For a person who waits it works like any program. (One
            // process reads only for the one or the other.)
            let reader = reader.get_or_insert_with(|| {
                if ask.to_see.is_none() {
                    crate::os::pc::step_back_whole();
                }
                Reader::new(if ask.to_see.is_some() { crate::cores::usable(AT_ONCE) } else { 1 })
            });
            let answer: Answer = reader.as_ref().map_err(String::clone).and_then(|r| match ask.to_see {
                None => r.read(Path::new(&ask.path)),
                Some(larger) => r.read_to_see(Path::new(&ask.path), larger),
            });
            let line = serde_json::to_string(&answer).unwrap_or_default();
            if writeln!(std::io::stdout(), "{line}").is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    // The end of the input counts at once, also in the middle of a picture.
    for ask in std::io::stdin().lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok()) {
        let _ = send.send(ask);
    }
    std::process::exit(0);
}

/// Both models see a picture in parts of at most this many pixels, so a large one needs little more
/// memory than a small one. Parts lie over each other: a letter on an edge is whole in one of them,
/// up to the size of the overlap. Larger text is found where the picture is smaller (`lines`).
const PART: usize = 640;
const OVERLAP: usize = 64;
/// The first model needs no more than this of a picture's shorter side; a larger one (4K) is shrunk
/// for it. The second model always gets the picture's own pixels.
const SHORT: f32 = 1440.0;
/// How sure the first model is that a pixel is text, from 0 to 255: the least for a pixel, and the
/// least on average for a line.
const PIXEL: u8 = 51;
const LINE: f32 = 102.0;
/// The first model marks the middle of a line. This much of its size is added around it.
const GROW: f32 = 1.4;
/// The height the second model reads a line at, and the longest line it gets in one go.
const HEIGHT: usize = 48;
const LONGEST: usize = 960;
/// How sure the second model has to be of a line, on average.
const SURE: f32 = 0.5;
/// The same for a line that can be several that ran together. In tests those came to 0.91 at the
/// most, and a whole one to 0.97 or more.
const WELL: f32 = 0.95;

/// Two take two thirds of the time of one, and no more memory. With more it grows.
const THREADS: usize = 2;
/// While a person waits, more cores work, on so many parts or lines at once. Each takes about 40 MB for that time.
const AT_ONCE: usize = 4;

struct Picture {
    pixels: Vec<u8>,
    /// Bytes for each pixel: 3, or 4 with transparency (which isn't looked at).
    step: usize,
    w: usize,
    h: usize,
}

impl Picture {
    fn open(path: &Path) -> Result<Picture, String> {
        if crate::ownreaders::kind(path).is_some() {
            return crate::imgtools::open(path).map(|i| Picture::from(i.into()));
        }
        Ok(Picture::from(decoded(path)?))
    }

    fn from(img: image::DynamicImage) -> Picture {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let (pixels, step) = match img {
            image::DynamicImage::ImageRgba8(i) => (if crate::pngfile::opaque(&i) { i } else { crate::ocr::grounded(&i).into_owned() }.into_raw(), 4),
            i if i.color().has_alpha() => (crate::ocr::grounded(&i.into_rgba8()).into_owned().into_raw(), 4),
            i => (i.into_rgb8().into_raw(), 3),
        };
        Picture { pixels, step, w, h }
    }

    /// A part of the picture as a model wants it: `w` by `h` pixels from `at`, a step to the right
    /// being `right` in the picture and a step down `down` (so it can be shrunk or turned). Each
    /// value v becomes v * scale + add, for blue, green and red.
    fn part(&self, at: [f32; 2], right: [f32; 2], down: [f32; 2], w: usize, h: usize, scale: [f32; 3], add: [f32; 3]) -> NdTensor<f32, 4> {
        let mut out = vec![0f32; 3 * w * h];
        // When shrinking, every pixel of the picture counts, not only the nearest ones.
        // (One look between four pixels has them all in it, so half as many looks are enough from there on.)
        let looks = |step: [f32; 2]| match step[0].hypot(step[1]) {
            step if step < 2.0 => step.ceil().max(1.0),
            step => (step / 2.0).ceil(),
        };
        let (n, m) = (looks(right), looks(down));
        let (blue, rest) = out.split_at_mut(w * h);
        let (green, red) = rest.split_at_mut(w * h);
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0f32; 3];
                for j in 0..m as usize {
                    for i in 0..n as usize {
                        let (u, v) = (x as f32 + (i as f32 + 0.5) / n, y as f32 + (j as f32 + 0.5) / m);
                        let p = self.pixel(at[0] + right[0] * u + down[0] * v - 0.5, at[1] + right[1] * u + down[1] * v - 0.5);
                        sum = [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]];
                    }
                }
                let i = y * w + x;
                blue[i] = sum[2] / (n * m) * scale[0] + add[0];
                green[i] = sum[1] / (n * m) * scale[1] + add[1];
                red[i] = sum[0] / (n * m) * scale[2] + add[2];
            }
        }
        NdTensor::from_data([1, 3, h, w], out)
    }

    /// Is there nothing in this part, only one colour?
    fn empty(&self, at: [f32; 2], w: f32, h: f32) -> bool {
        let (left, top) = (at[0] as usize, at[1] as usize);
        let (right, bottom) = (((at[0] + w).ceil() as usize).min(self.w), ((at[1] + h).ceil() as usize).min(self.h));
        let first = &self.pixels[(top * self.w + left) * self.step..][..3];
        (top..bottom).all(|y| self.pixels[(y * self.w + left) * self.step..(y * self.w + right) * self.step].chunks_exact(self.step).all(|p| p[..3] == *first))
    }

    /// Red, green and blue between the pixels around a place.
    fn pixel(&self, x: f32, y: f32) -> [f32; 3] {
        let (x, y) = (x.clamp(0.0, (self.w - 1) as f32), y.clamp(0.0, (self.h - 1) as f32));
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| &self.pixels[(y.min(self.h - 1) * self.w + x.min(self.w - 1)) * self.step..][..3];
        if fx == 0.0 && fy == 0.0 {
            let p = at(x0, y0);
            return [p[0] as f32, p[1] as f32, p[2] as f32];
        }
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        std::array::from_fn(|i| (a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx) * (1.0 - fy) + (c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx) * fy)
    }
}

/// The picture as it is seen: a camera can store it turned, and says so.
fn decoded(path: &Path) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder;
    let read = || {
        let mut from = image::ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
        let turn = from.orientation();
        // (`from_decoder` doesn't look at the size, and a small file can say that it has gigabytes.)
        image::Limits::default().reserve(from.total_bytes())?;
        let mut img = image::DynamicImage::from_decoder(from)?;
        turn.into_iter().for_each(|turn| img.apply_orientation(turn));
        Ok(img)
    };
    read().map_err(|e: image::ImageError| e.to_string())
}

/// A line of text in the picture: its middle, the way it runs, and half its length and height.
#[derive(Clone, Copy, Debug)]
struct Line {
    middle: [f32; 2],
    along: [f32; 2],
    half: [f32; 2],
}

impl Line {
    /// How far the middle of another line is from this one's: along this one, and across.
    fn apart(&self, other: &Line) -> [f32; 2] {
        let [x, y] = [other.middle[0] - self.middle[0], other.middle[1] - self.middle[1]];
        let [ax, ay] = self.along;
        [(x * ax + y * ay).abs(), (y * ax - x * ay).abs()]
    }

    /// Is the middle of the other line in this one?
    fn holds(&self, other: &Line) -> bool {
        let [along, across] = self.apart(other);
        along < self.half[0] && across < self.half[1]
    }

    /// Does the other line run into this one?
    fn meets(&self, other: &Line) -> bool {
        let [along, across] = self.apart(other);
        along < self.half[0] + other.half[0] && across < self.half[1]
    }

    /// A short word can seem to run a little up or down when it is level: the marks of its letters differ.
    fn level(&self) -> bool {
        self.along == [1.0, 0.0] || self.along[0] > 0.98 && self.half[0] < self.half[1] * 6.0
    }

    /// Is it higher than what two parts have in common, with the picture this much smaller?
    fn large(&self, shrink: f32) -> bool {
        self.half[1] * 2.0 > OVERLAP as f32 * shrink
    }
}

/// The text of a line, and how sure the model is of it.
struct Read {
    text: String,
    sure: f32,
    /// Where each letter starts in the text, and where its middle is along the line.
    places: Vec<(usize, f32)>,
}

impl Read {
    /// With the place of each word in the picture. A line that isn't level has none.
    fn placed(&self, line: &Line, askew: bool) -> tables::Line {
        /// The middles of two letters of one word are never this far apart. (In heights of the line.)
        const APART: f32 = 1.0;
        /// How far a letter reaches to both sides of its middle.
        fn reach(letter: &str) -> f32 {
            match letter.chars().next() {
                Some('i' | 'j' | 'l' | 't' | 'f' | 'r' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' | '\'') => 0.1,
                Some('m' | 'w' | 'M' | 'W' | '@' | '%') => 0.32,
                _ => 0.21,
            }
        }
        let [long, high] = line.half.map(|v| v * 2.0);
        let left = line.middle[0] - line.half[0];
        let mut words: Vec<tables::Word> = Vec::new();
        let mut before = None;
        let places = if !askew && line.level() { &self.places[..] } else { &[] };
        for (n, &(start, at)) in places.iter().enumerate() {
            let letter = &self.text[start..places.get(n + 1).map_or(self.text.len(), |p| p.0)];
            let reach = reach(letter) * high;
            let right = left + (at + reach).min(long);
            if letter.trim().is_empty() {
                before = None;
                continue;
            }
            match words.last_mut() {
                Some(word) if before.is_some_and(|before| at - before < APART * high) => {
                    word.text += letter.trim_end();
                    word.right = right;
                }
                _ => words.push(tables::Word { text: letter.trim_end().into(), left: left + (at - reach).max(0.0), right }),
            }
            // (A space that was put in where the line was cut comes with the letter before it.)
            before = (!letter.ends_with(' ')).then_some(at);
        }
        tables::Line { text: self.text.trim().into(), words, top: line.middle[1] - line.half[1], bottom: line.middle[1] + line.half[1] }
    }
}

struct Reader {
    find: Model,
    read: Model,
    letters: Vec<&'static str>,
    threads: std::sync::Arc<rten::ThreadPool>,
    /// How many parts or lines are read side by side.
    at_once: usize,
}

impl Reader {
    fn new(at_once: usize) -> Result<Reader, String> {
        // Only what the two models use goes into the program. Their weights are used where they lie in
        // it: a copy would take as much memory again.
        let load = |model: &'static [u8], name: &str, weights: &'static [u8]| {
            let ops = op_registry!(
                Add, AveragePool, BatchNormalization, Concat, Conv, ConvTranspose, Div, Erf, GlobalAveragePool, HardSigmoid, Identity, MatMul, MaxPool, Mul, Pow,
                ReduceMean, Relu, Reshape, Resize, Shape, Sigmoid, Slice, Softmax, Sqrt, Squeeze, Sub, Transpose, Unsqueeze
            );
            ModelOptions::with_ops(ops).external_data_static(name, weights).load_static_slice(model).map_err(|e| e.to_string())
        };
        Ok(Reader {
            find: load(include_bytes!("../assets/textreader/find-lines.onnx"), "find-lines.data", rten::include_external_data!("../assets/textreader/find-lines.data"))?,
            read: load(include_bytes!("../assets/textreader/read-line.onnx"), "read-line.data", rten::include_external_data!("../assets/textreader/read-line.data"))?,
            letters: include_str!("../assets/textreader/letters.txt").lines().collect(),
            threads: std::sync::Arc::new(rten::ThreadPool::with_num_threads(if at_once > 1 { crate::cores::usable(crate::cores::MOST) } else { THREADS })),
            at_once,
        })
    }

    fn read(&self, path: &Path) -> Result<String, String> {
        self.text(&Picture::open(path)?, false)
    }

    /// The same for a person, from a picture that is made larger first.
    fn read_to_see(&self, path: &Path, larger: f32) -> Result<String, String> {
        const LARGEST: u32 = 10_000;
        let img = decoded(path)?.into_rgba8();
        // (One that is larger already stays as it is: small letters can't be read when they're made smaller.)
        let img = crate::ocr::prepare(&crate::ocr::grounded(&img), larger, LARGEST.max(img.width()).max(img.height()));
        self.text(&Picture::from(img.into()), true)
    }

    fn run(&self, model: &Model, input: NdTensor<f32, 4>) -> Result<rten::Value, String> {
        let mut options = RunOptions::default();
        options.thread_pool = Some(self.threads.clone());
        model.run_one(input.into(), Some(options)).map_err(|e| e.to_string())
    }

    /// All text in a picture, a line for each line of text, from top to bottom. `to_see`: what stands side
    /// by side goes from left to right, a table keeps its rows, and a line that was cut between two words gets
    /// its space there.
    fn text(&self, picture: &Picture, to_see: bool) -> Result<String, String> {
        let mut lines = self.lines(picture)?;
        if to_see {
            by_row(&mut lines);
        }
        let askew = askew(&lines);
        let read = crate::cores::each(self.at_once, &lines, |line| self.either_way(picture, line, to_see));
        let read: Vec<(Line, Read)> = lines.into_iter().zip(read.into_iter().collect::<Result<Vec<_>, _>>()?).filter(|(_, read)| read.sure >= SURE && !read.text.trim().is_empty()).collect();
        let text = if to_see { tables::rows(read.iter().map(|(line, read)| read.placed(line, askew)).collect()) } else { read.iter().map(|(_, read)| read.text.trim().into()).collect() };
        Ok(text.into_iter().map(|line: String| line + "\n").collect())
    }

    /// Where the lines of text are. A letter that is larger than the overlap of two parts can be whole in
    /// none of them, and its line would be split there. So a picture with large text is looked at again
    /// at half the size, and again, until it is one part and nothing in it is large.
    fn lines(&self, picture: &Picture) -> Result<Vec<Line>, String> {
        let first = (picture.w.min(picture.h) as f32 / SHORT).max(1.0);
        let mut lines = self.lines_at(picture, first)?;
        let mut one_part = first;
        while picture.w.max(picture.h) as f32 / one_part > PART as f32 {
            one_part *= 2.0;
        }
        // Very large text can be missed altogether at first. One look at the whole picture finds it.
        let mut whole = if one_part > first { Some(self.lines_at(picture, one_part)?) } else { None };
        if lines.iter().chain(whole.iter().flatten()).any(|l| l.large(first)) {
            let mut shrink = first;
            while shrink < one_part || lines.iter().any(|l| l.large(shrink)) {
                let half = shrink * 2.0;
                let again = match whole.take_if(|_| half == one_part) {
                    Some(found) => found,
                    None => self.lines_at(picture, half)?,
                };
                let large = again.into_iter().filter(|l| l.large(shrink)).collect();
                take(&mut lines, large, |line| Ok(self.either_way(picture, line, false)?.sure >= WELL))?;
                shrink = half;
            }
        }
        lines.sort_by(|a, b| (a.middle[1] - a.half[1]).total_cmp(&(b.middle[1] - b.half[1])));
        Ok(lines)
    }

    /// The lines of text that are found with the picture `shrink` times smaller.
    fn lines_at(&self, picture: &Picture, shrink: f32) -> Result<Vec<Line>, String> {
        let (w, h) = ((picture.w as f32 / shrink).ceil() as usize, (picture.h as f32 / shrink).ceil() as usize);
        // How sure the model is of each pixel, for the whole picture: a line that runs through
        // several parts is one line.
        let mut sure = vec![0u8; w * h];
        let at = |left: usize, top: usize| [left as f32 * shrink, top as f32 * shrink];
        let parts = parts(h).into_iter().flat_map(|(top, high)| parts(w).into_iter().map(move |(left, wide)| (left, top, wide, high)));
        let parts: Vec<_> = parts.filter(|&(left, top, wide, high)| !picture.empty(at(left, top), wide as f32 * shrink, high as f32 * shrink)).collect();
        // (As many as are read side by side, and then the next: their answers are large.)
        for some in parts.chunks(self.at_once) {
            let answers = crate::cores::each(self.at_once, some, |&(left, top, wide, high)| {
                let input = picture.part(at(left, top), [shrink, 0.0], [0.0, shrink], wide, high, [1.0 / 255.0 / 0.229, 1.0 / 255.0 / 0.224, 1.0 / 255.0 / 0.225], [-0.485 / 0.229, -0.456 / 0.224, -0.406 / 0.225]);
                NdTensor::<f32, 4>::try_from(self.run(&self.find, input)?).map_err(|_| "unexpected answer".to_string())
            });
            for (&(left, top, wide, high), out) in some.iter().zip(answers) {
                let out = out?;
                let out = out.data().ok_or("unexpected answer")?;
                let (x0, y0) = (if left == 0 { 0 } else { OVERLAP / 2 }, if top == 0 { 0 } else { OVERLAP / 2 });
                for y in y0..high.min(h - top) {
                    for x in x0..wide.min(w - left) {
                        sure[(top + y) * w + left + x] = (out[y * wide + x] * 255.0) as u8;
                    }
                }
            }
        }
        let mut lines = marked(&mut sure, w);
        for l in &mut lines {
            l.middle = l.middle.map(|v| v * shrink);
            l.half = l.half.map(|v| v * shrink);
        }
        Ok(lines)
    }

    /// The text of one line. On its side it can run up or down.
    fn either_way(&self, picture: &Picture, line: &Line, to_see: bool) -> Result<Read, String> {
        let down = self.line(picture, line, to_see)?;
        if line.along[1].abs() <= 0.7 {
            return Ok(down);
        }
        let up = self.line(picture, &Line { along: line.along.map(|v| -v), ..*line }, to_see)?;
        Ok(if down.sure >= up.sure { down } else { up })
    }

    /// The text of a line that runs the way it says.
    fn line(&self, picture: &Picture, line: &Line, to_see: bool) -> Result<Read, String> {
        let ([ax, ay], [length, height]) = (line.along, line.half.map(|v| v * 2.0));
        let size = height / HEIGHT as f32;
        let w = ((length / size).round() as usize).max(8);
        let corner = [line.middle[0] - ax * line.half[0] + ay * line.half[1], line.middle[1] - ay * line.half[0] - ax * line.half[1]];
        let (mut text, mut sure, mut places) = (String::new(), 0.0, Vec::new());
        let mut from = 0;
        while from < w {
            let piece = |w: usize| {
                let from = from as f32 * size;
                picture.part([corner[0] + ax * from, corner[1] + ay * from], [ax * size, ay * size], [-ay * size, ax * size], w, HEIGHT, [1.0 / 127.5; 3], [-1.0; 3])
            };
            let mut input = piece((w - from).clamp(8, LONGEST));
            let mut between_words = false;
            if w - from > LONGEST {
                let (at, wide) = gap(&input);
                (input, between_words) = (piece(at), wide);
            }
            let (start, wide) = (from, input.size(3));
            from += wide;
            let out: NdTensor<f32, 3> = self.run(&self.read, input)?.try_into().map_err(|_| "unexpected answer")?;
            let (steps, kinds) = (out.size(1), out.size(2));
            let mut before = 0;
            for (n, step) in out.data().ok_or("unexpected answer")?.chunks_exact(kinds).enumerate() {
                let (best, p) = step.iter().copied().enumerate().fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
                // 0: no letter here. The same again: still the same letter. After the list: a space.
                if best != 0 && best != before {
                    places.push((text.len(), (start as f32 + (n as f32 + 0.5) * wide as f32 / steps as f32) * size));
                    text += self.letters.get(best - 1).copied().unwrap_or(" ");
                    sure += p;
                }
                before = best;
            }
            if between_words && to_see && !text.ends_with(' ') {
                text.push(' ');
            }
        }
        Ok(Read { sure: sure / places.len().max(1) as f32, text, places })
    }
}

/// Puts large lines, found with the picture smaller, in the place of their pieces. Not one that is
/// itself a piece of a line that was found before. `sure`: can it be read well? That is asked when
/// something much lower is in it: small text that ran together there, or bits of its own letters.
/// The box around a line is higher than its letters: what is much lower and near the box's top or
/// bottom is small text close above or below, and stays.
fn take(lines: &mut Vec<Line>, mut found: Vec<Line>, sure: impl Fn(&Line) -> Result<bool, String>) -> Result<(), String> {
    const MUCH_LOWER: f32 = 0.6;
    /// (From the middle. In tests small text started at 0.82, and bits further out than this had
    /// nothing to read in them.)
    const NEAR_EDGE: f32 = 0.75;
    let piece = |lines: &[Line], large: &Line| lines.iter().any(|l| l.holds(large) && !large.holds(l));
    // (The pieces last: the line that one is a piece of may be gone by then, and the rest of it with it.)
    found.sort_by_key(|large| piece(lines, large));
    for large in found {
        let much_lower = |l: &Line| l.half[1] < large.half[1] * MUCH_LOWER;
        if piece(lines, &large) || lines.iter().any(|l| large.meets(l) && much_lower(l)) && !sure(&large)? {
            continue;
        }
        lines.retain(|l| !large.holds(l) || much_lower(l) && large.apart(l)[1] > large.half[1] * NEAR_EDGE);
        lines.push(large);
    }
    Ok(())
}

/// Where to cut a line that is too long: in its second half, where the least changes from top to
/// bottom. That's between two words (true), or in a long link between two letters. For the search no space
/// is added there: it finds two words that are joined, but not one that is split.
fn gap(line: &NdTensor<f32, 4>) -> (usize, bool) {
    let w = line.size(3);
    let columns: Vec<f32> = (0..w).map(|x| (1..HEIGHT).map(|y| (line[[0, 1, y, x]] - line[[0, 1, y - 1, x]]).abs()).sum()).collect();
    let least = |wide: usize| {
        let sums = columns.windows(wide).enumerate().skip(w / 2).map(|(x, c)| (x + wide / 2, c.iter().sum::<f32>() / wide as f32));
        sums.fold((w, f32::MAX), |a, b| if b.1 <= a.1 { b } else { a })
    };
    let usual = columns.iter().sum::<f32>() / w as f32;
    let (at, rest) = least(8);
    if rest < usual * 0.15 { (at, true) } else { (least(2).0, false) }
}

/// Lines that stand side by side go from left to right. They come sorted by their top.
fn by_row(lines: &mut [Line]) {
    let mut from = 0;
    while let Some(first) = lines.get(from).copied() {
        let beside = |l: &Line| (l.middle[1] - first.middle[1]).abs() < l.half[1].min(first.half[1]) / 2.0;
        let row = lines[from..].iter().take_while(|l| beside(l)).count().max(1);
        lines[from..from + row].sort_by(|a, b| a.middle[0].total_cmp(&b.middle[0]));
        from += row;
    }
}

/// Does the picture as a whole run up or down a little? What stands beside each other isn't at one height then.
fn askew(lines: &[Line]) -> bool {
    let mut tilts: Vec<f32> = lines.iter().map(|l| l.along[1]).filter(|t| t.abs() < 0.7).collect();
    tilts.sort_by(f32::total_cmp);
    tilts.get(tilts.len() / 2).is_some_and(|t| *t != 0.0)
}

/// The parts of a side: where each starts and how long it is (what the model takes: 32, 64, ...).
fn parts(side: usize) -> Vec<(usize, usize)> {
    if side <= PART {
        return vec![(0, side.next_multiple_of(32))];
    }
    let last = side - PART;
    (0..last).step_by(PART - OVERLAP).chain([last]).map(|at| (at, PART)).collect()
}

/// The lines in what the first model marked: each group of touching pixels it is sure enough of.
fn marked(sure: &mut [u8], w: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut group: Vec<usize> = Vec::new();
    for start in 0..sure.len() {
        if sure[start] < PIXEL {
            continue;
        }
        group.clear();
        group.push(start);
        let mut total = sure[start] as f32;
        sure[start] = 0;
        let mut next = 0;
        while let Some(&i) = group.get(next) {
            next += 1;
            let (x, y) = (i % w, i / w);
            for y in y.saturating_sub(1)..(y + 2).min(sure.len() / w) {
                for x in x.saturating_sub(1)..(x + 2).min(w) {
                    let i = y * w + x;
                    if sure[i] >= PIXEL {
                        total += sure[i] as f32;
                        sure[i] = 0;
                        group.push(i);
                    }
                }
            }
        }
        if group.len() >= 6 && total / group.len() as f32 >= LINE {
            lines.push(around(&group, w));
        }
    }
    lines
}

/// The box around a group of pixels, along the way it runs.
fn around(group: &[usize], w: usize) -> Line {
    let n = group.len() as f32;
    let at = |i: &usize| [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5];
    let sum = group.iter().map(at).fold([0f32; 2], |s, p| [s[0] + p[0], s[1] + p[1]]);
    let mean = [sum[0] / n, sum[1] / n];
    let (mut xx, mut yy, mut xy) = (0f32, 0f32, 0f32);
    for p in group.iter().map(at) {
        let (x, y) = (p[0] - mean[0], p[1] - mean[1]);
        (xx, yy, xy) = (xx + x * x, yy + y * y, xy + x * y);
    }
    let turn = 0.5 * (2.0 * xy).atan2(xx - yy);
    // How much longer than high. A short word, or one a hair off level, is level.
    let spread = ((xx - yy) / 2.0).hypot(xy);
    let longer = (((xx + yy) / 2.0 + spread) / ((xx + yy) / 2.0 - spread).max(0.01)).sqrt();
    let level = |t: f32| t.abs() < 0.035;
    let along = if longer < 2.5 || level(turn) {
        [1.0, 0.0]
    } else if level(turn.abs() - std::f32::consts::FRAC_PI_2) {
        [0.0, 1.0]
    } else {
        [turn.cos(), turn.sin()]
    };
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in group.iter().map(at) {
        let (x, y) = (p[0] - mean[0], p[1] - mean[1]);
        let q = [x * along[0] + y * along[1], y * along[0] - x * along[1]];
        for i in 0..2 {
            low[i] = low[i].min(q[i] - 0.5);
            high[i] = high[i].max(q[i] + 0.5);
        }
    }
    let [a, b] = std::array::from_fn(|i| (low[i] + high[i]) / 2.0);
    let size: [f32; 2] = std::array::from_fn(|i| high[i] - low[i]);
    let more = size[0] * size[1] * GROW / (2.0 * (size[0] + size[1]));
    Line { middle: [mean[0] + a * along[0] - b * along[1], mean[1] + a * along[1] + b * along[0]], along, half: size.map(|v| v / 2.0 + more) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines on an edge between two parts, one that runs down, and two that are cut: one between words,
    /// and a path without a space, which stays whole.
    #[test]
    fn reads_a_picture() {
        let text = Reader::new(1).unwrap().read(Path::new("assets/textreader/test.png")).unwrap();
        let whole = [
            "Blåbær og rødgrøt til søndag",
            "Turned to the side",
            r"C:\Users\someone\AppData\Local\Programs\Sharecrab\illustration\little_llama\final_version.docx",
            "Invoice 2026-1187 was paid on Thursday, the rest follows in January",
        ];
        // (Where a line was cut there's no space.)
        assert_eq!(text.replace(' ', ""), whole.map(|l| l.replace(' ', "") + "\n").concat());
    }

    #[test]
    fn text_on_nothing_is_read() {
        let mut pm = tiny_skia::Pixmap::new(400, 80).unwrap();
        crate::letters::draw_text(&mut pm, crate::icons::geo::pos2(20.0, 15.0), "Invoice 2048", crate::icons::geo::Color32::BLACK, 40.0, false);
        // (With black stored under what is clear.)
        for letters in [0, 255] {
            let img = image::RgbaImage::from_fn(400, 80, |x, y| {
                let a = pm.pixel(x, y).unwrap().alpha();
                let of = if a == 0 { 0 } else { letters };
                image::Rgba([of, of, of, a])
            });
            assert!(super::read_here(&img).lines().filter(|l| l.contains("Invoice")).count() == 2, "{letters}");
        }
    }

    #[test]
    fn nothing_to_read() {
        let reader = Reader::new(1).unwrap();
        for (w, h) in [(1, 1), (3, 700), (900, 40)] {
            assert_eq!(reader.text(&Picture::from(image::RgbaImage::new(w, h).into()), false), Ok(String::new()));
        }
        assert!(reader.read(Path::new("Cargo.toml")).is_err());
    }

    /// A long scrolling capture isn't made smaller than it is.
    #[test]
    fn reads_a_long_picture_to_see() {
        let text = image::open("assets/textreader/test.png").unwrap().into_rgba8();
        let mut page = image::RgbaImage::from_pixel(text.width(), 30_000, image::Rgba([255; 4]));
        image::imageops::replace(&mut page, &text, 0, 0);
        let file = std::env::temp_dir().join(format!("sharecrab-long-{:x}.png", crate::naming::random_u64()));
        page.save(&file).unwrap();
        let read = Reader::new(1).unwrap().read_to_see(&file, 2.0).unwrap();
        std::fs::remove_file(file).unwrap();
        assert!(["Blåbær og rødgrøt til søndag", "final_version.docx", "Invoice 2026-1187"].iter().all(|t| read.contains(t)), "{read}");
    }

    /// Letters larger than the overlap of two parts, with small text and columns below them: as on a
    /// screen at 100 to 300 %, light and dark, and enlarged first as for the person.
    #[test]
    fn reads_large_text() {
        let whole = "Night sky\nEarth from above\nThe Bahamas\nKnowledge of the edge\nHarbour\nMountains\nTwo boats left at 17:45\nSnow until 12 June\n";
        let reader = Reader::new(1).unwrap();
        let light = image::open("assets/textreader/large.png").unwrap().into_rgba8();
        let mut dark = light.clone();
        image::imageops::invert(&mut dark);
        for (picture, screen) in [(&light, 100), (&light, 150), (&light, 200), (&light, 250), (&light, 300), (&dark, 150), (&dark, 300)] {
            let [w, h] = [picture.width(), picture.height()].map(|side| side * screen / 300);
            let seen = image::imageops::resize(picture, w, h, image::imageops::FilterType::Triangle);
            let enlarged = crate::ocr::prepare(&seen, 2.0, 10_000);
            assert_eq!(reader.text(&Picture::from(enlarged.into()), true).unwrap(), whole, "{screen} %, dark: {}", std::ptr::eq(picture, &dark));
        }
    }

    /// For the person a table keeps its rows, light and dark, also with an empty cell and one of two lines. The
    /// search reads the same words without that.
    #[test]
    fn reads_a_table() {
        let whole = "In the storehouse\nItem\tKept\tAdded\tWhat it is for\nLamp oil\t12\t2026-11-18\tLight for the harbour, enough until the days are longer again\n\
                     Rope\t\t2026-07-02\tBoats\nPaper\t1,204\t2026-12-21\tLetters and maps that are drawn by hand in the winter\nNails\t88\t\tRepairs\n\
                     The count was made on the last day of the month, and the next one\nfollows when the boats are back in the harbour.\n";
        let (reader, search) = (Reader::new(4).unwrap(), Reader::new(1).unwrap());
        let light = image::open("assets/textreader/table.png").unwrap().into_rgba8();
        let mut dark = light.clone();
        image::imageops::invert(&mut dark);
        for picture in [&light, &dark] {
            let enlarged = crate::ocr::prepare(picture, 2.0, 10_000);
            assert_eq!(reader.text(&Picture::from(enlarged.into()), true).unwrap(), whole, "dark: {}", std::ptr::eq(picture, &dark));
        }
        let found = search.text(&Picture::from(light.into()), false).unwrap();
        assert!(!found.contains('\t') && ["Lamp oil", "1,204", "Repairs"].iter().all(|t| found.contains(t)), "{found}");
    }

    /// A large line takes the place of its pieces only.
    #[test]
    fn large_lines_replace_their_pieces() {
        let line = |x: f32, y: f32, long: f32, high: f32| Line { middle: [x, y], along: [1.0, 0.0], half: [long / 2.0, high / 2.0] };
        let large = line(200.0, 50.0, 300.0, 100.0);
        // `sure`: None where nobody should ask.
        let after = |mut lines: Vec<Line>, sure: Option<bool>| {
            take(&mut lines, vec![large], |_| Ok(sure.expect("read without a reason"))).unwrap();
            lines.iter().map(|l| l.middle[0]).collect::<Vec<_>>()
        };
        assert_eq!(after(vec![line(120.0, 50.0, 140.0, 90.0), line(280.0, 55.0, 160.0, 80.0), line(210.0, 130.0, 300.0, 20.0)], None), [210.0, 200.0]);
        assert_eq!(after(vec![], None), [200.0]);
        // A piece of a line that is there already.
        assert_eq!(after(vec![line(400.0, 50.0, 800.0, 90.0)], None), [400.0]);
        // A price with two small lines beside it that ran together, and bits of large letters.
        let price = vec![line(90.0, 50.0, 80.0, 90.0), line(260.0, 30.0, 170.0, 30.0), line(261.0, 70.0, 170.0, 30.0)];
        assert_eq!(after(price.clone(), Some(false)), [90.0, 260.0, 261.0]);
        assert_eq!(after(price, Some(true)), [200.0]);
        // A small line close below it stays, also when the large one reads well.
        assert_eq!(after(vec![line(190.0, 50.0, 280.0, 90.0), line(180.0, 92.0, 200.0, 14.0)], Some(true)), [180.0, 200.0]);
        // Three numbers side by side, first joined as "1 2" and "3", then found as "1" and "2 3".
        let mut numbers = vec![line(150.0, 50.0, 300.0, 90.0), line(450.0, 50.0, 80.0, 90.0)];
        take(&mut numbers, vec![line(50.0, 50.0, 80.0, 90.0), line(310.0, 50.0, 370.0, 90.0)], |_| Ok(true)).unwrap();
        assert_eq!(numbers.iter().map(|l| l.middle[0]).collect::<Vec<_>>(), [310.0, 50.0]);
        // One small line that goes on far beyond it.
        assert_eq!(after(vec![line(600.0, 50.0, 1100.0, 24.0)], Some(false)), [600.0]);
    }

    #[test]
    fn parts_cover_the_side() {
        for side in [1, 32, 640, 641, 1216, 1217, 3840] {
            let mut to = 0;
            for (at, long) in parts(side) {
                assert!(long % 32 == 0 && long <= PART && (at == 0 || at + OVERLAP <= to), "{side}: {at}");
                to = at + long;
            }
            assert!(to >= side && to < side + 32, "{side}");
        }
    }

    /// For the person: a space where a line was cut between words, and what stands side by side in order.
    #[test]
    fn reads_to_see() {
        let text = Reader::new(1).unwrap().read_to_see(Path::new("assets/textreader/test.png"), 2.0).unwrap();
        assert!(text.contains("Invoice 2026-1187 was paid on Thursday, the rest follows in January\n"), "{text}");
        let line = |x: f32, y: f32| Line { middle: [x, y], along: [1.0, 0.0], half: [20.0, 10.0] };
        let mut lines = [line(200.0, 28.0), line(100.0, 30.0), line(50.0, 60.0), line(20.0, 62.0)];
        by_row(&mut lines);
        assert_eq!(lines.map(|l| l.middle[0]), [100.0, 200.0, 20.0, 50.0]);
    }

    #[test]
    fn a_photo_that_is_stored_upside_down_is_read() {
        let mut pm = tiny_skia::Pixmap::new(400, 80).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        crate::letters::draw_text(&mut pm, crate::icons::geo::pos2(20.0, 15.0), "Invoice 2048", crate::icons::geo::Color32::BLACK, 40.0, false);
        let img = crate::imgtools::turned(&image::RgbaImage::from_raw(400, 80, pm.take()).unwrap(), 2);
        let jpeg = crate::encode::jpeg_bytes(&img, 95).unwrap();
        let turn = b"\xff\xe1\0\x22Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x03\0\0\0\0\0\0";
        let file = std::env::temp_dir().join(format!("sharecrab-turned-{:x}.jpg", crate::naming::random_u64()));
        std::fs::write(&file, [&jpeg[..2], turn, &jpeg[2..]].concat()).unwrap();
        let text = Reader::new(1).unwrap().read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(text.contains("Invoice"), "{text}");
    }
}
