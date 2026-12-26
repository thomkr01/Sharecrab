//! Reads picture files, for the window and for others that need the pixels.

use crate::colours::{on_screen, profile, LIMIT};
use crate::imgtools::read;
use gpui::RenderImage;
use image::{AnimationDecoder, Frame};
use moxcms::ColorProfile;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

/// Another program reads each picture for this one.
static BY_ANOTHER: AtomicBool = AtomicBool::new(false);

pub fn read_by_another() {
    BY_ANOTHER.store(true, Relaxed);
}

fn frames(input: image::Frames<'_>, colours: Option<ColorProfile>, most: usize) -> Result<Vec<Frame>, String> {
    let mut result = Vec::new();
    let mut left = LIMIT;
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

/// A picture file's frames, `most` at most.
fn decode(path: &Path, most: usize) -> Result<Vec<Frame>, String> {
    let file = || {
        std::fs::File::open(path)
            .map(BufReader::new)
            .map_err(|e| e.to_string())
    };
    if let Some(kind) = crate::ownreaders::kind(path) {
        return kind.frames(path, most);
    }
    match crate::plaintext::extension(path).as_str() {
        "svg" => {
            let mut options = resvg::usvg::Options::default();
            // SVG files opened from Explorer must not read linked local files.
            options.image_href_resolver.resolve_string = Box::new(|_, _| None);
            options.fontdb_mut().load_system_fonts();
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
        "webp" => {
            let mut d = image::codecs::webp::WebPDecoder::new(file()?).map_err(|e| e.to_string())?;
            if d.has_animation() {
                let colours = profile(&mut d);
                return frames(d.into_frames(), colours, most);
            }
        }
        "png" | "apng" => {
            let mut d = image::codecs::png::PngDecoder::new(file()?).map_err(|e| e.to_string())?;
            if d.is_apng().unwrap_or(false) {
                let colours = profile(&mut d);
                return frames(d.apng().map_err(|e| e.to_string())?.into_frames(), colours, most);
            }
        }
        _ => {}
    }
    Ok(vec![Frame::new(read(path)?)])
}

/// A picture file as one picture (an animation's first frame).
pub fn still(path: &Path) -> Result<image::RgbaImage, String> {
    let mut frames = if BY_ANOTHER.load(Relaxed) { decoded_by_other(path, true)? } else { decode(path, 1)? };
    Ok(frames.swap_remove(0).into_buffer())
}

/// As the window draws them: blue, green, red, and no larger than the graphics card can.
fn frames_to_draw(path: &Path) -> Result<Vec<Frame>, String> {
    const MOST: u32 = crate::icons::MOST_DRAWN;
    let mut data = decode(path, usize::MAX)?;
    for frame in &mut data {
        let (w, h) = frame.buffer().dimensions();
        if w.max(h) > MOST {
            let to = |side: u32| (side as u64 * MOST as u64 / w.max(h) as u64).max(1) as u32;
            let small = crate::shrink::resize(frame.buffer(), to(w), to(h), image::imageops::FilterType::Triangle);
            *frame = Frame::from_parts(small, 0, 0, frame.delay());
        }
        for p in frame.buffer_mut().pixels_mut() {
            p.0.swap(0, 2);
        }
    }
    Ok(data)
}

/// In the running Sharecrab (`here`) another program reads the file: a damaged or huge one
/// that stops it doesn't stop the hotkeys or a recording.
pub fn picture(path: &Path, here: bool) -> Result<Arc<RenderImage>, String> {
    let data = if here { decoded_by_other(path, false)? } else { frames_to_draw(path)? };
    Ok(crate::icons::frames_to_show(data))
}

/// `--decode`: the picture goes to the program that asked. For each frame six numbers (width,
/// height, place, how long it shows as a fraction), then its pixels. No width: what went wrong.
/// `still`: only the first frame, not turned into what the window draws.
pub fn decode_for_other(path: &Path, still: bool) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let mut head = |n: [u32; 6], data: &[u8]| {
        out.write_all(&n.map(u32::to_le_bytes).concat())?;
        // (In parts: the standard output looks through each for its last line.)
        data.chunks(1 << 20).try_for_each(|d| out.write_all(d))?;
        out.flush()
    };
    match if still { decode(path, 1) } else { frames_to_draw(path) } {
        Ok(frames) => frames.iter().try_for_each(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            head([f.buffer().width(), f.buffer().height(), f.left(), f.top(), n, d], f.buffer())
        }),
        Err(e) => head([0, e.len() as u32, 0, 0, 0, 0], e.as_bytes()),
    }
}

fn decoded_by_other(path: &Path, still: bool) -> Result<Vec<Frame>, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    const DAMAGED: &str = "This picture is damaged or too large";
    let exe = crate::os::files::own_program().map_err(|e| e.to_string())?;
    let mut other = Command::new(exe).arg("--decode").arg(path).args(still.then_some("--still")).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let mut from = other.stdout.take().ok_or("No output")?;
    let mut read = || -> Result<Vec<Frame>, String> {
        let (mut frames, mut left) = (Vec::new(), LIMIT * 4);
        let mut head = [0u8; 24];
        while from.read_exact(&mut head).is_ok() {
            let n = |i: usize| u32::from_le_bytes([head[i * 4], head[i * 4 + 1], head[i * 4 + 2], head[i * 4 + 3]]);
            let size = if n(0) == 0 { n(1) as u64 } else { n(0) as u64 * n(1) as u64 * 4 };
            left = left.checked_sub(size).ok_or(DAMAGED)?;
            let mut data = Vec::new();
            data.try_reserve_exact(size as usize).map_err(|_| "Not enough memory for this picture")?;
            (&mut from).take(size).read_to_end(&mut data).map_err(|e| e.to_string())?;
            if n(0) == 0 {
                return Err(String::from_utf8_lossy(&data).into_owned());
            }
            let pixels = image::RgbaImage::from_raw(n(0), n(1), data).ok_or(DAMAGED)?;
            frames.push(Frame::from_parts(pixels, n(2), n(3), image::Delay::from_numer_denom_ms(n(4), n(5).max(1))));
        }
        Ok(frames)
    };
    let frames = read();
    drop(from);
    let ended = other.wait().is_ok_and(|s| s.success());
    frames.and_then(|f| if ended && !f.is_empty() { Ok(f) } else { Err(DAMAGED.into()) })
}
