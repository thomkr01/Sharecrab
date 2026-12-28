//! Reads picture files, for the window and for others that need the pixels.

use crate::colours::{on_screen, profile, LARGEST, LIMIT};
use crate::imgtools::read;
use gpui::RenderImage;
use image::{AnimationDecoder, Frame};
use moxcms::ColorProfile;
use std::ffi::OsString;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

/// How long the other program may take for a small file. (The largest pictures take some seconds, and a drive
/// that sleeps has to start first.)
const LONGEST: Duration = Duration::from_secs(60);

/// For this one: a large file can come over a slow line, at half a megabyte a second.
fn longest(path: &Path) -> Duration {
    LONGEST + Duration::from_secs(std::fs::metadata(path).map_or(0, |m| m.len() >> 19))
}

/// Another program reads each picture for this one.
static BY_ANOTHER: AtomicBool = AtomicBool::new(false);

pub fn read_by_another() {
    BY_ANOTHER.store(true, Relaxed);
}

/// What is wanted of a picture file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Want {
    /// As the window draws them.
    Drawn,
    /// The same, when it has no more bytes than this unpacked.
    Ahead(u64),
    /// Only the first picture, as it is in the file.
    Still,
    /// The same with no side longer than this. Its place says how large it is in the file.
    Small(u32),
}

impl Want {
    /// For the other program, after the file's name.
    fn args(self) -> Vec<OsString> {
        match self {
            Want::Drawn => vec![],
            Want::Ahead(most) => vec!["--ahead".into(), most.to_string().into()],
            Want::Still => vec!["--still".into()],
            Want::Small(side) => vec!["--small".into(), side.to_string().into()],
        }
    }

    fn from_args(mut args: impl Iterator<Item = OsString>) -> Want {
        let kind = args.next();
        let mut number = || args.next()?.to_str()?.parse::<u64>().ok();
        match kind.as_deref().and_then(|a| a.to_str()) {
            Some("--ahead") => Want::Ahead(number().unwrap_or(0)),
            Some("--still") => Want::Still,
            Some("--small") => number().and_then(|side| side.try_into().ok()).map_or(Want::Still, Want::Small),
            _ => Want::Drawn,
        }
    }

    /// The most bytes that its pictures may have.
    fn most(self) -> u64 {
        if let Want::Ahead(most) = self { most } else { LIMIT * 4 }
    }

    fn read(self, path: &Path) -> Result<Vec<Frame>, String> {
        match self {
            Want::Drawn => frames_to_draw(path, LARGEST * 4),
            Want::Ahead(most) => {
                // (Before it's unpacked. The other readers and animations have the limit themselves.)
                let size = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).ok().and_then(|r| r.into_dimensions().ok());
                let bytes = size.map_or(0, |(w, h)| u64::from(w) * u64::from(h) * 4);
                if bytes.max(std::fs::metadata(path).map_or(0, |m| m.len())) > most {
                    return Err("Too large to be read ahead".into());
                }
                frames_to_draw(path, most)
            }
            Want::Still => decode(path, 1, LARGEST * 4),
            Want::Small(side) => {
                let full = decode(path, 1, LIMIT)?.swap_remove(0).into_buffer();
                let (w, h) = full.dimensions();
                Ok(vec![Frame::from_parts(shrunk(full, side), w, h, image::Delay::from_numer_denom_ms(0, 1))])
            }
        }
    }
}

/// A picture with no side longer than `side`, never larger than it is.
pub fn shrunk(full: image::RgbaImage, side: u32) -> image::RgbaImage {
    if full.width() <= side && full.height() <= side {
        return full;
    }
    // (One core for each: more of them are made at once.)
    crate::shrink::within_on(1, &full, side, image::imageops::FilterType::Lanczos3)
}

fn frames(input: image::Frames<'_>, colours: Option<ColorProfile>, most: usize, limit: u64) -> Result<Vec<Frame>, String> {
    let mut result = Vec::new();
    let mut left = limit;
    for frame in input.take(most) {
        let frame = frame.map_err(|e| e.to_string())?;
        left = left
            .checked_sub(frame.buffer().as_raw().len() as u64)
            .ok_or("Animation exceeds the 512 MiB decoded frame limit")?;
        let (delay, left, top) = (frame.delay(), frame.left(), frame.top());
        result.push(Frame::from_parts(on_screen(frame.into_buffer().into(), colours.as_ref()), left, top, delay));
    }
    if result.is_empty() {
        return Err("Empty animation".into());
    }
    Ok(result)
}

/// What a picture file is by its first bytes. None: nothing known. (Text such as SVG has no sign.)
pub fn inside(path: &Path) -> Option<image::ImageFormat> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(64).read_to_end(&mut start)).ok()?;
    image::guess_format(&start).ok()
}

/// A picture file's frames, `most` at most. More bytes than `limit` in one picture are an error, and more than
/// `LIMIT` in the frames of an animation.
fn decode(path: &Path, most: usize, limit: u64) -> Result<Vec<Frame>, String> {
    let whole = limit;
    let limit = limit.min(LIMIT);
    let file = || {
        std::fs::File::open(path)
            .map(BufReader::new)
            .map_err(|e| e.to_string())
    };
    if let Some(kind) = crate::ownreaders::kind(path) {
        return kind.frames(path, most, limit);
    }
    match inside(path) {
        None if crate::plaintext::extension(path) == "svg" => {
            let mut options = resvg::usvg::Options::default();
            // SVG files opened from Explorer must not read linked local files.
            options.image_href_resolver.resolve_string = Box::new(|_, _| None);
            // (All fonts are read only for a drawing that has text: that can be more than 100 MB.)
            let usual = resvg::usvg::FontResolver::default_font_selector();
            options.font_resolver.select_font = Box::new(move |font, all| {
                if all.is_empty() {
                    std::sync::Arc::make_mut(all).load_system_fonts();
                }
                usual(font, all)
            });
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let tree = resvg::usvg::Tree::from_data(&bytes, &options).map_err(|e| e.to_string())?;
            let size = tree.size().to_int_size();
            let (w, h) = (size.width(), size.height());
            if u64::from(w) * u64::from(h) > LIMIT / 4 {
                return Err("SVG is too large".into());
            }
            let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or("Invalid SVG dimensions")?;
            resvg::render(&tree, Default::default(), &mut pixmap.as_mut());
            return Ok(vec![Frame::new(crate::icons::straight(pixmap))]);
        }
        // (Only for their animations.)
        Some(image::ImageFormat::WebP) => {
            if let Some(mut d) = image::codecs::webp::WebPDecoder::new(file()?).ok().filter(|d| d.has_animation()) {
                let colours = profile(&mut d);
                return frames(d.into_frames(), colours, most, limit);
            }
        }
        Some(image::ImageFormat::Png) => {
            // (The library reads no moving one with 16 bits for each colour: its still picture is shown.)
            use image::ImageDecoder;
            if let Some(mut d) = image::codecs::png::PngDecoder::new(file()?).ok().filter(|d| d.is_apng().unwrap_or(false) && d.color_type().bytes_per_pixel() == d.color_type().channel_count()) {
                let colours = profile(&mut d);
                return frames(d.apng().map_err(|e| e.to_string())?.into_frames(), colours, most, limit);
            }
        }
        // (One with the name of another kind. One that is too large, or cut off, is still seen as one picture.)
        Some(image::ImageFormat::Gif) if most > 1 => {
            if let Ok(all) = crate::imgtools::gif(path).and_then(|d| frames(d.into_frames(), None, most, limit)) {
                return Ok(all);
            }
        }
        _ => {}
    }
    Ok(vec![Frame::new(read(path, whole)?)])
}

/// Has the file more than one picture, to be shown one after the other?
pub fn moves(path: &Path) -> bool {
    if let Some(kind) = crate::ownreaders::kind(path) {
        return kind.moves(path).unwrap_or(false);
    }
    let file = || std::fs::File::open(path).map(BufReader::new).ok();
    match inside(path) {
        Some(image::ImageFormat::WebP) => file().and_then(|f| image::codecs::webp::WebPDecoder::new(f).ok()).is_some_and(|d| d.has_animation()) && file().is_some_and(|f| pictures_in_webp(f, 2) > 1),
        Some(image::ImageFormat::Png) => file().and_then(|f| ::png::Decoder::new(f).read_info().ok()).is_some_and(|d| d.info().animation_control.is_some_and(|a| a.num_frames > 1)),
        // (None is unpacked for that, however large they are.)
        Some(image::ImageFormat::Gif) => file().and_then(|f| ::gif::Decoder::new(f).ok()).is_some_and(|mut all| (0..2).all(|_| matches!(all.next_frame_info(), Ok(Some(_))))),
        _ => false,
    }
}

/// How many pictures an animated WebP has, `most` at the most. (A row of parts: a name, a length, the bytes. An exact
/// copy of a recording in which nothing changed has one.)
fn pictures_in_webp(mut file: impl Read + Seek, most: usize) -> usize {
    let (mut n, mut head) = (0, [0; 8]);
    let mut there = file.seek(SeekFrom::Start(12)).is_ok();
    while there && n < most && file.read_exact(&mut head).is_ok() {
        n += usize::from(&head[..4] == b"ANMF");
        let long = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        there = file.seek_relative(i64::from(long) + i64::from(long % 2)).is_ok();
    }
    n
}

/// A picture file as one picture (an animation's first frame).
pub fn still(path: &Path) -> Result<image::RgbaImage, String> {
    Ok(first(path, Want::Still)?.into_buffer())
}

/// The same with no side longer than `side`, and how large it is in the file.
pub fn small(path: &Path, side: u32) -> Result<(image::RgbaImage, (u32, u32)), String> {
    let frame = first(path, Want::Small(side))?;
    let size = (frame.left(), frame.top());
    Ok((frame.into_buffer(), size))
}

fn first(path: &Path, want: Want) -> Result<Frame, String> {
    // (To the end: nobody stops this one.)
    let (_stop, reading) = reading();
    let mut frames = if BY_ANOTHER.load(Relaxed) { reading.by_other(path, want)? } else { want.read(path)? };
    Ok(frames.swap_remove(0))
}

/// As the window draws them: blue, green, red. An animation is no larger than the graphics card can draw; a still
/// picture keeps its size, for a nearer look (`Fitted` makes the copy that is drawn).
fn frames_to_draw(path: &Path, limit: u64) -> Result<Vec<Frame>, String> {
    const MOST: u32 = crate::icons::MOST_DRAWN;
    let mut data = decode(path, usize::MAX, limit)?;
    let moves = data.len() > 1;
    for frame in &mut data {
        let (w, h) = frame.buffer().dimensions();
        if moves && w.max(h) > MOST {
            let to = |side: u32| (side as u64 * MOST as u64 / w.max(h) as u64).max(1) as u32;
            let small = crate::shrink::resize(frame.buffer(), to(w), to(h), image::imageops::FilterType::Triangle);
            *frame = Frame::from_parts(small, 0, 0, frame.delay());
        }
        crate::cores::swap_red_blue(frame.buffer_mut());
    }
    Ok(data)
}

/// Ends a reading in another program when it's dropped: nobody waits for that picture any more.
pub struct Stop(Sender<Said>);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.send(Said::Stop);
    }
}

enum Said {
    Read(Result<Vec<Frame>, String>),
    Stop,
}

/// A picture for a window. It's read on the thread that calls one of these.
pub struct Reading {
    tell: Sender<Said>,
    told: Receiver<Said>,
}

pub fn reading() -> (Stop, Reading) {
    let (tell, told) = channel();
    (Stop(tell.clone()), Reading { tell, told })
}

impl Reading {
    /// In the running Sharecrab (`here`) another program reads the file: a damaged or huge one
    /// that stops it doesn't stop the hotkeys or a recording.
    pub fn picture(self, path: &Path, here: bool) -> Result<Arc<RenderImage>, String> {
        let data = if here { self.by_other(path, Want::Drawn)? } else { Want::Drawn.read(path)? };
        Ok(crate::icons::frames_to_show(data))
    }

    /// One that nobody asked for yet: always by another program, and none that has more than `most` bytes
    /// unpacked.
    pub fn ahead(self, path: &Path, most: u64) -> Result<Arc<RenderImage>, String> {
        self.by_other(path, Want::Ahead(most)).map(crate::icons::frames_to_show)
    }

    fn by_other(self, path: &Path, want: Want) -> Result<Vec<Frame>, String> {
        let exe = crate::os::files::own_program().map_err(|e| e.to_string())?;
        self.by(std::process::Command::new(exe).arg("--decode").arg(path).args(want.args()), want.most(), longest(path))
    }

    /// The pictures that this program sends, when it's done in time and nobody stops it.
    fn by(self, other: &mut std::process::Command, most: u64, longest: Duration) -> Result<Vec<Frame>, String> {
        use std::process::Stdio;
        const STOPPED: &str = "Nobody waits for this picture any more";
        if let Ok(Said::Stop) = self.told.try_recv() {
            return Err(STOPPED.into());
        }
        let mut other = other.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        let (from, tell) = (other.stdout.take(), self.tell);
        std::thread::spawn(move || {
            let _ = tell.send(Said::Read(from.ok_or("No output".into()).and_then(|from| received(from, most))));
        });
        let read = match self.told.recv_timeout(longest) {
            Ok(Said::Read(read)) => read,
            Ok(Said::Stop) => Err(STOPPED.into()),
            Err(RecvTimeoutError::Timeout) => Err("This picture takes too long to read".into()),
            Err(RecvTimeoutError::Disconnected) => Err(DAMAGED.into()),
        };
        if read.is_err() {
            let _ = other.kill();
            // (One that waits for a drive that is gone ends only when the drive answers.)
            std::thread::spawn(move || other.wait());
            return read;
        }
        // (All was sent: it's at its end.)
        let ended = other.wait().is_ok_and(|s| s.success());
        read.and_then(|f| if ended && !f.is_empty() { Ok(f) } else { Err(DAMAGED.into()) })
    }
}

pub const DAMAGED: &str = "This picture is damaged or too large";

/// What `decode_for_other` sends.
fn received(mut from: impl std::io::Read, most: u64) -> Result<Vec<Frame>, String> {
    use std::io::Read;
    let (mut frames, mut left) = (Vec::new(), most);
    let mut head = [0u8; 24];
    while from.read_exact(&mut head).is_ok() {
        let n = |i: usize| u32::from_le_bytes([head[i * 4], head[i * 4 + 1], head[i * 4 + 2], head[i * 4 + 3]]);
        let size = if n(0) == 0 { n(1) as u64 } else { (n(0) as u64 * n(1) as u64).saturating_mul(4) };
        left = left.checked_sub(size).ok_or(DAMAGED)?;
        let mut data = Vec::new();
        data.try_reserve_exact(size as usize).map_err(|_| crate::imgtools::NO_MEMORY)?;
        (&mut from).take(size).read_to_end(&mut data).map_err(|e| e.to_string())?;
        if n(0) == 0 {
            return Err(String::from_utf8_lossy(&data).into_owned());
        }
        let pixels = image::RgbaImage::from_raw(n(0), n(1), data).ok_or(DAMAGED)?;
        frames.push(Frame::from_parts(pixels, n(2), n(3), image::Delay::from_numer_denom_ms(n(4), n(5).max(1))));
    }
    Ok(frames)
}

/// `--decode`: the picture goes to the program that asked. For each frame six numbers (width,
/// height, place, how long it shows as a fraction), then its pixels. No width: what went wrong.
/// `args`: what is wanted (`Want::args`).
pub fn decode_for_other(path: &Path, args: impl Iterator<Item = OsString>) -> std::io::Result<()> {
    use std::io::Write;
    // (Also when Sharecrab ended meanwhile.)
    let longest = longest(path);
    std::thread::spawn(move || {
        std::thread::sleep(longest);
        std::process::exit(1);
    });
    let mut out = std::io::stdout().lock();
    let mut head = |n: [u32; 6], data: &[u8]| {
        out.write_all(&n.map(u32::to_le_bytes).concat())?;
        // (In parts: the standard output looks through each for its last line.)
        data.chunks(1 << 20).try_for_each(|d| out.write_all(d))?;
        out.flush()
    };
    match Want::from_args(args).read(path) {
        Ok(frames) => frames.iter().try_for_each(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            head([f.buffer().width(), f.buffer().height(), f.left(), f.top(), n, d], f.buffer())
        }),
        Err(e) => head([0, e.len() as u32, 0, 0, 0, 0], e.as_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// (Its two pictures would take more than a gigabyte unpacked.)
    #[test]
    fn a_large_gif_moves_too() {
        let file = std::env::temp_dir().join(format!("sharecrab-large-{:x}.gif", crate::naming::random_u64()));
        let mut made = ::gif::Encoder::new(std::fs::File::create(&file).unwrap(), 12000, 12000, &[0, 0, 0, 255, 255, 255]).unwrap();
        for n in 0..2u8 {
            made.write_frame(&::gif::Frame { width: 1, height: 1, delay: 10, buffer: vec![n].into(), ..Default::default() }).unwrap();
        }
        drop(made);
        let seen = moves(&file);
        std::fs::remove_file(&file).unwrap();
        assert!(seen);
    }

    /// A picture with the name of another kind opens like any other.
    #[test]
    fn a_name_that_is_wrong_does_no_harm() {
        for name in ["png", "webp", "jpg", "gif", "svg"] {
            for kind in [image::ImageFormat::Jpeg, image::ImageFormat::Png, image::ImageFormat::WebP] {
                let file = std::env::temp_dir().join(format!("sharecrab-named-{:x}.{name}", crate::naming::random_u64()));
                image::RgbImage::new(8, 4).save_with_format(&file, kind).unwrap();
                let read = still(&file).map(|picture| picture.dimensions());
                std::fs::remove_file(&file).unwrap();
                assert_eq!(read, Ok((8, 4)), "{kind:?} as {name}");
            }
        }
    }

    #[test]
    fn what_is_wanted_arrives() {
        for want in [Want::Drawn, Want::Ahead(1 << 40), Want::Still, Want::Small(840)] {
            assert_eq!(Want::from_args(want.args().into_iter()), want);
        }
    }

    /// The very picture that is made of the whole one here, and how large that is.
    #[test]
    fn a_small_one_is_as_it_was() {
        let file = std::env::temp_dir().join(format!("sharecrab-small-{}.png", crate::naming::random_u64()));
        let full = image::RgbaImage::from_fn(1300, 700, |x, y| image::Rgba([(x * 7 ^ y) as u8, (y * 3) as u8, (x / 5) as u8, 255 - (x % 90) as u8]));
        full.save(&file).unwrap();
        let (small, size) = small(&file, 420).unwrap();
        assert!(small == crate::shrink::within(&full, 420, image::imageops::FilterType::Lanczos3) && size == (1300, 700));
        assert!(super::small(&file, 1920).unwrap() == (full, (1300, 700)));
        std::fs::remove_file(&file).unwrap();
    }

    /// Before its pixels are unpacked.
    #[test]
    fn a_large_one_is_not_read_ahead() {
        let file = std::env::temp_dir().join(format!("sharecrab-ahead-{}.png", crate::naming::random_u64()));
        image::RgbaImage::new(4096, 4096).save(&file).unwrap();
        assert_eq!(Want::Ahead(64 << 20).read(&file).unwrap().len(), 1);
        image::RgbaImage::new(4096, 4097).save(&file).unwrap();
        assert!(Want::Ahead(64 << 20).read(&file).is_err_and(|e| e.contains("ahead")) && Want::Drawn.read(&file).is_ok());
        std::fs::remove_file(&file).unwrap();
    }

    /// Two numbers that name more than was allowed, and one picture that breaks off.
    #[test]
    fn no_more_is_taken_than_allowed() {
        let sent = |w: u32, h: u32, bytes: usize| [[w, h, 0, 0, 0, 1].map(u32::to_le_bytes).concat(), vec![9; bytes]].concat();
        assert_eq!(received(&sent(4, 4, 64)[..], 64).unwrap().len(), 1);
        assert_eq!(received(&sent(4, 4, 64)[..], 63).err().unwrap(), DAMAGED);
        assert_eq!(received(&sent(u32::MAX, u32::MAX, 64)[..], LIMIT).err().unwrap(), DAMAGED);
        assert_eq!(received(&sent(4, 4, 63)[..], 64).err().unwrap(), DAMAGED);
    }

    /// A program that never answers. (This one, at a test that isn't run otherwise.)
    fn silent() -> std::process::Command {
        let mut other = std::process::Command::new(std::env::current_exe().unwrap());
        other.args(["--exact", "picturefiles::tests::says_nothing", "--ignored", "--nocapture"]);
        other
    }

    #[test]
    #[ignore = "the program that the test below starts"]
    fn says_nothing() {
        let (_tell, told) = channel::<()>();
        let _ = told.recv_timeout(LONGEST);
    }

    /// It's given up on when its time is over, and at once when nobody waits for it any more.
    #[test]
    fn a_reader_that_hangs_is_ended() {
        let started = Instant::now();
        let (_stop, waits) = reading();
        let said = waits.by(&mut silent(), u64::MAX, Duration::from_millis(300)).err().unwrap();
        assert!(said.contains("too long"), "{said}");
        let (stop, waits) = reading();
        let waiting = std::thread::spawn(move || waits.by(&mut silent(), u64::MAX, LONGEST));
        drop(stop);
        assert!(waiting.join().unwrap().err().unwrap().contains("Nobody waits"));
        assert!(started.elapsed() < LONGEST / 2);
    }

    #[test]
    fn a_gif_with_another_name_moves() {
        let file = std::env::temp_dir().join(format!("sharecrab-named-{:x}.png", crate::naming::random_u64()));
        let mut made = ::gif::Encoder::new(std::fs::File::create(&file).unwrap(), 8, 8, &[0, 0, 0, 255, 255, 255]).unwrap();
        for n in 0..2u8 {
            made.write_frame(&::gif::Frame { width: 8, height: 8, delay: 10, buffer: vec![n; 64].into(), ..Default::default() }).unwrap();
        }
        drop(made);
        let read = Want::Drawn.read(&file).map(|all| all.len());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(read, Ok(2));
    }

    #[test]
    fn one_picture_does_not_move() {
        let file = std::env::temp_dir().join(format!("sharecrab-one-{:x}.webp", crate::naming::random_u64()));
        let mut rec = crate::gifrec::GifRecorder::new(64, 64).unwrap();
        rec.push(&[90; 64 * 64 * 4], 0).unwrap();
        rec.push(&[90; 64 * 64 * 4], 5_000_000).unwrap();
        rec.finish_exact(&file, 10_000_000, &Default::default()).unwrap();
        let seen = moves(&file);
        std::fs::remove_file(&file).unwrap();
        assert!(!seen);
    }
}
