//! Video and GIF tools: trim a video (copied as it is, nothing encoded again), a video to a GIF,
//! a sheet of pictures from a video, and trim a GIF. Everything through Windows' own video
//! system and Sharecrab's own GIF writer; no ffmpeg.

use crate::rec_native::mf;
use crate::convert::Format;
use image::{AnimationDecoder, RgbaImage};
use std::path::Path;

const S: f64 = 10_000_000.0;

/// The kind of file a part of this one is saved as without encoding again: an MP4, or an MKV or WebM as
/// it is when it holds what the system doesn't copy into an MP4.
pub fn part_ext(path: &Path) -> &'static str {
    use crate::marks::{elements, first, inside, uint, HEADER, TRACKS};
    let Some(tracks) = first(path, &[], |id, _| id == TRACKS, 64 << 20) else { return "mp4" };
    let in_mp4 = |t: &[u8]| {
        let codec = inside(t, 0x86).unwrap_or_default();
        match uint(t, 0x83) {
            Some(1 | 2) => mf::copies(codec),
            _ => true,
        }
    };
    if elements(&tracks).filter(|e| e.0 == 0xAE).all(|e| in_mp4(e.1)) {
        return "mp4";
    }
    let webm = first(path, &[], |id, _| id == HEADER, 4096).is_some_and(|h| inside(&h, 0x4282).is_some_and(|kind| kind.starts_with(b"webm")));
    if webm { "webm" } else { "mkv" }
}

/// Says it before the work begins when a video made of `from` has no room: where it's made (`to`), or
/// beside `from`, where it goes then. `part` is how much of `from` it's made of (1 = all), and `most` how many
/// bytes it can take when that's known.
pub fn has_room(from: &Path, to: &Path, part: f64, most: Option<u64>) -> Result<(), String> {
    // (An encoder needs its whole rate only where a lot moves, and then `from` is large as well. One that
    // needs more after all still says it when the drive is full: better than to refuse what would fit.)
    let own = (std::fs::metadata(from).map_or(0, |m| m.len()) as f64 * part.clamp(0., 1.)) as u64;
    let bytes = most.map_or(own, |most| most.min(own));
    [to, from].iter().filter_map(|f| f.parent()).try_for_each(|folder| crate::savefile::has_room(folder, bytes))
}

/// Keep `start`..`end` seconds of a video (0 = to the end).
/// (The new file is of the kind that `part_ext` says.)
pub fn trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let said = |length: f64| format!("Copied without encoding again: no quality lost, sound kept. It's {length:.1} s long and starts at the key picture at or just before {start:.1} s.");
    if part_ext(from) != "mp4" {
        let all = crate::matroska::length(from).unwrap_or(0.).max(0.001);
        has_room(from, to, (if end > start { end.min(all) } else { all } - start) / all, None)?;
        return crate::matroska::copy(from, to, start, end).map(said);
    }
    let _s = mf::Session::start()?;
    let end = if end > start { (end * S) as i64 } else { i64::MAX };
    let all = mf::duration(from).unwrap_or(0).max(1);
    has_room(from, to, (end.min(all) as f64 - start * S) / all as f64, None)?;
    Ok(said(mf::remux(from, to, (start * S) as i64, end)? as f64 / S))
}

/// The pictures of a video, from `start` seconds for `secs` (or to the end), at most `fps` a second,
/// cut to `crop` and made at most `width` wide. Each with its time in 100 ns from the first. Where the
/// video changes their size, they're all made as large as the largest one. What's on screen at `start`
/// comes first, also when it's older. Tells how long they all take: the last one can stand still.
#[allow(clippy::too_many_arguments)]
pub(crate) fn frames(from: &Path, start: f64, secs: f64, fps: f64, width: u32, look: &crate::movie::Look, crop: Option<[f32; 4]>, parts: &[(i64, i64, u32)], mut each: impl FnMut(RgbaImage, i64) -> Result<(), String>) -> Result<i64, String> {
    let _s = mf::Session::start()?;
    let mut all = playback::largest(from, start, start + secs, look)?;
    let (begin, until) = ((start * S) as i64, if secs > 0.0 { ((start + secs) * S) as i64 } else { i64::MAX });
    let step = (S / fps.max(0.1)) as i64;
    // The times are those of what's saved.
    let whole = [(begin, until, 0)];
    let parts = if parts.is_empty() { &whole } else { parts };
    let mut shown = mf::Shown::new(parts);
    let whole = self::length(from).map_or(0, |t| (t * S) as i64);
    let long: i64 = parts.iter().map(|&(from, to, _)| (to.min(whole) - from).max(0)).sum();
    let mut next = 0;
    let mut first: Option<i64> = None;
    let mut last = 0;
    let mut err = None;
    // The picture that came last, when it was too early for the next due time.
    let mut early = None;
    // (No picture: it's the end.)
    let mut take = |picture: Option<std::rc::Rc<(Vec<u8>, u32, u32)>>, t: i64| {
        // The first picture at or after each due time, on a fixed grid so nothing drifts. One that comes later
        // has the early one before it: that is what's on screen at the due time.
        let on_screen = early.take().filter(|_| next + 10_000 < t).map(|p| (p, next));
        for (picture, t) in on_screen.into_iter().chain(picture.map(|p| (p, t))) {
            if t + 10_000 < next {
                early = Some(picture);
                continue;
            }
            next = due_after(next, t.saturating_add(10_000), step);
            let (rgba, w, h) = std::rc::Rc::unwrap_or_clone(picture);
            let (width_all, height_all) = *all.get_or_insert((w, h));
            let img = crate::gpu::fit(rgba, (w, h), (width_all, height_all)).ok().and_then(|px| RgbaImage::from_raw(width_all, height_all, px));
            let Some(mut img) = img else { continue };
            if let Some((x, y, cw, ch)) = crate::videoedit::crop_pixels(crop, width_all, height_all) {
                img = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
            }
            let (w, h) = img.dimensions();
            let img = if width > 0 && w > width {
                image::imageops::resize(&img, width, ((h as u64 * width as u64) / w as u64).max(1) as u32, image::imageops::FilterType::Lanczos3)
            } else {
                img
            };
            let f = *first.get_or_insert(t);
            last = t - f;
            // (Writing them is the other half.)
            look.saved(last, 2 * (long - f).max(1));
            if let Err(e) = each(img, last) {
                err = Some(e);
                return false;
            }
        }
        true
    };
    let (mut on, mut read) = (true, 0);
    mf::decode_from(from, begin, |rgba, w, h, t| {
        read = t;
        // Times are rounded to 100 ns: a picture within 1 ms of an edge counts as on it.
        if look.stopped() || t > until || (secs > 0.0 && t + 10_000 >= until) {
            return false;
        }
        for (picture, _, new) in shown.at(t, Some(std::rc::Rc::new((rgba, w, h)))) {
            on = on && take(Some(picture), new);
        }
        on
    })?;
    look.goes_on()?;
    // (Between the last picture and the end, that one stands still.)
    if read < begin && whole > 0 && whole <= begin {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    if on {
        for (picture, _, new) in shown.at(i64::MAX, None) {
            on = on && take(Some(picture), new);
        }
        if on {
            take(None, long);
        }
    }
    if let Some(e) = err {
        return Err(e);
    }
    let length = long - first.unwrap_or(0);
    // (Its length can be missing, or wrong.)
    Ok(if length > last { length } else { last + step })
}

fn bgrx(img: &RgbaImage) -> Vec<u8> {
    img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect()
}

/// A part of a video as a GIF (colours for the whole GIF, as recordings get).
pub fn to_gif(from: &Path, to: &Path, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    to_animation(from, to, Format::Gif, start, secs, fps, width, edit).map(|made| made + ".")
}

/// The same as a GIF, WebP or PNG.
#[allow(clippy::too_many_arguments)]
pub fn to_animation(from: &Path, to: &Path, format: Format, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let mut count = 0;
    let end = frames(from, start, secs, fps, width, &edit.look, edit.crop, &edit.parts, |img, t| {
        let r = match rec.as_mut() {
            Some(r) => r,
            None if format != Format::Gif => rec.insert(crate::gifrec::GifRecorder::for_exact(img.width(), img.height())?),
            None => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
        };
        r.push(&bgrx(&img), t)?;
        count += 1;
        Ok(())
    })?;
    let mut rec = rec.ok_or("no pictures in that part of the video")?;
    rec.look = edit.look.clone();
    match format {
        Format::Gif => rec.finish(to, end, true)?,
        Format::WebP => rec.finish_exact(to, end, &Default::default())?,
        _ => rec.finish_apng(to, end)?,
    };
    Ok(format!("{count} picture{}, {:.1} s", crate::plaintext::s_of(count), end as f64 / S))
}

/// Save the parts `edit` names as a new file beside the video, an "mp4" or a "gif" (15 pictures
/// a second, at most 1280 wide). No other file is changed, and it's there only when it's whole.
pub fn export(from: &Path, format: Format, sound: bool, edit: &mf::Edit) -> Result<std::path::PathBuf, String> {
    let (Some(&(start, ..)), Some(&(_, end, _))) = (edit.parts.first(), edit.parts.last()) else { return Err("nothing is left to save".into()) };
    crate::imgtools::make_beside(from, "edited", format.ext(), &edit.look, |made| {
        // (At the converter's "High" quality.)
        match format.transcoder(2) {
            None => to_gif(from, made, start as f64 / S, (end - start) as f64 / S, 15.0, 1280, edit).map(|_| ()),
            Some(kind) => mf::Session::start().and_then(|_s| mf::transcode(from, made, kind, 0, start, end, sound, edit).map(|_| ())),
        }
    })
    .map(|(to, ())| to)
}

/// How long a video is in seconds. (One that doesn't say it is read to its end.)
pub fn length(path: &Path) -> Option<f64> {
    let said = mf::Session::start().ok().and_then(|_s| mf::duration(path)).filter(|t| *t > 0);
    said.map(|t| t as f64 / S).or_else(|| crate::matroska::length(path))
}

/// A sheet of pictures from across a video, with their times.
pub fn sheet(from: &Path, to: &Path, cols: u32, rows: u32) -> Result<String, String> {
    let n = (cols * rows).clamp(1, 100);
    let length = length(from).ok_or("the video's length isn't known")?;
    let mut shots: Vec<(RgbaImage, f64)> = Vec::new();
    // One picture at the middle of each equal part. (The video stays open: one without an index is read
    // only once.)
    let mut size = None;
    let mut video = crate::frames::Frames::open(from, &crate::icons::Room::default())?;
    // (A piece of a longer video can begin an hour after 0.)
    let first = Some(video.at(0.)?.time).filter(|first| *first < length).unwrap_or(0.);
    for k in 0..n {
        let at = first + (length - first) * (k as f64 + 0.5) / n as f64;
        let mut p = video.at(at)?;
        p.bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        // (All as large as the first.)
        let (w, h) = *size.get_or_insert((p.width, p.height));
        let img = RgbaImage::from_raw(w, h, crate::gpu::fit(p.bgra, (p.width, p.height), (w, h))?).ok_or("no pictures could be read")?;
        let wide = w.min(480);
        let high = ((h as u64 * wide as u64) / w as u64).max(1) as u32;
        shots.push((image::imageops::resize(&img, wide, high, image::imageops::FilterType::Lanczos3), at));
    }
    let (w, h) = shots.first().map(|s| s.0.dimensions()).ok_or("no pictures could be read")?;
    let gap = 6;
    let mut out = RgbaImage::from_pixel(cols * w + (cols + 1) * gap, rows * (h + 20) + (rows + 1) * gap, image::Rgba([24, 24, 24, 255]));
    for (i, (img, t)) in shots.iter().enumerate() {
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let (x, y) = (gap + c * (w + gap), gap + r * (h + 20 + gap));
        image::imageops::replace(&mut out, img, x as i64, (y + 20) as i64);
        let label = format!("{}:{:04.1}", (t / 60.0) as u32, t % 60.0);
        let mut pm = tiny_skia::Pixmap::new(out.width(), out.height()).ok_or("too big")?;
        pm.data_mut().copy_from_slice(out.as_raw());
        crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(x as f32 + 2.0, y as f32 + 1.0), &label, crate::icons::geo::Color32::from_rgb(230, 230, 230), 14.0, false);
        out = RgbaImage::from_raw(out.width(), out.height(), pm.data().to_vec()).ok_or("too big")?;
    }
    crate::imgtools::save(&out, to, 100)?;
    Ok(format!("{} picture{} from a {:.1} s video.", shots.len(), crate::plaintext::s_of(shots.len()), length))
}

/// The first time after `t` on the grid that `next` is on. (Not one step at a time: a file's times can be years apart.)
fn due_after(next: i64, t: i64, step: i64) -> i64 {
    if next > t { next } else { next.saturating_add((t.saturating_sub(next) / step + 1).saturating_mul(step)) }
}

/// Keep `start`..`end` seconds of a GIF (0 = to the end). Pictures are taken as the GIF shows them.
pub fn gif_trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let frames = crate::imgtools::gif(from)?.into_frames();
    let (start, end) = ((start * S) as i64, if end > start { (end * S) as i64 } else { i64::MAX });
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let (mut at, mut all, mut kept, mut last) = (0i64, 0, 0, 0i64);
    // One picture at a time: all of a long GIF take gigabytes.
    for f in frames {
        let f = f.map_err(|e| e.to_string())?;
        all += 1;
        let (n, d) = f.delay().numer_denom_ms();
        // (As the viewer plays it: none is over at once.)
        let len = ((n as i64 * 10_000) / d.max(1) as i64).max(100_000);
        let (from_t, to_t) = (at, at + len);
        at = to_t;
        if to_t <= start || from_t >= end {
            continue;
        }
        let img = f.buffer();
        let r = match rec.as_mut() {
            Some(r) => r,
            None => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
        };
        let t = from_t.max(start) - start;
        r.push_see_through(img, t)?;
        last = to_t.min(end) - start;
        kept += 1;
    }
    let mut rec = rec.ok_or("nothing of the GIF is in that time")?;
    rec.finish(to, last, false)?;
    Ok(format!("{kept} of {all} pictures kept, {:.2} s.", last as f64 / S))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GIF whose pictures say no time plays, and so it can be trimmed.
    #[test]
    fn a_gif_without_times_is_trimmed() {
        let from = std::env::temp_dir().join(format!("sharecrab-no-times-{}.gif", crate::naming::random_u64()));
        let to = from.with_extension("trimmed.gif");
        let mut made = gif::Encoder::new(std::fs::File::create(&from).unwrap(), 8, 8, &[0, 0, 0, 255, 255, 255, 255, 0, 0]).unwrap();
        for colour in 0..3 {
            made.write_frame(&gif::Frame { width: 8, height: 8, delay: 0, buffer: vec![colour; 64].into(), ..Default::default() }).unwrap();
        }
        drop(made);
        assert!(gif_trim(&from, &to, 0., 0.).unwrap().starts_with("3 of 3"));
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// What is see-through in a GIF is so in a part of it: from its first picture on, where a picture takes one away,
    /// and where one fills a hole again. Few colours stay exactly the same.
    #[test]
    fn a_trimmed_gif_stays_see_through() {
        let from = std::env::temp_dir().join(format!("sharecrab-clear-{}.gif", crate::naming::random_u64()));
        let to = from.with_extension("trimmed.gif");
        let mut made = gif::Encoder::new(std::fs::File::create(&from).unwrap(), 9, 7, &[0, 0, 0, 200, 30, 10, 0, 90, 250, 9, 9, 9]).unwrap();
        // Its own colours, black too, and 3 for "see-through".
        let pictures: [fn(usize, usize) -> u8; 6] =
            [|x, _| if x < 4 { 1 } else { 3 }, |x, _| if x < 4 { 3 } else { 0 }, |_, y| if y < 3 { 2 } else { 3 }, |_, _| 3, |x, y| if x == y { 0 } else { 3 }, |_, _| 1];
        for (n, of) in pictures.iter().enumerate() {
            // (The third is drawn over the second, the others on nothing.)
            let dispose = if n == 1 { gif::DisposalMethod::Keep } else { gif::DisposalMethod::Background };
            let buffer: Vec<u8> = (0..63).map(|i| of(i % 9, i / 9)).collect();
            made.write_frame(&gif::Frame { width: 9, height: 7, delay: 50, transparent: Some(3), dispose, buffer: buffer.into(), ..Default::default() }).unwrap();
        }
        drop(made);
        let shown = |file: &Path| {
            let all = crate::imgtools::gif(file).unwrap().into_frames().collect_frames().unwrap();
            all.into_iter().map(|f| f.into_buffer().pixels().map(|p| if p[3] == 0 { [0; 4] } else { p.0 }).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let whole = shown(&from);
        assert!(whole[2].contains(&[0, 0, 0, 255]) && whole[3].iter().all(|p| p[3] == 0));
        for first in 0..pictures.len() {
            gif_trim(&from, &to, first as f64 * 0.5, 0.).unwrap();
            assert!(shown(&to) == whole[first..], "from picture {first}");
        }
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// How strong a tone is in 48 kHz stereo sound (its left channel), 1.0 = full scale.
    fn tone(samples: &[i16], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, s) in samples.iter().step_by(2).enumerate() {
            let a = std::f64::consts::TAU * hz * n as f64 / 48_000.0;
            (re, im) = (re + *s as f64 * a.cos(), im + *s as f64 * a.sin());
        }
        2.0 * re.hypot(im) / (samples.len() / 2).max(1) as f64 / 32768.0
    }

    #[test]
    fn the_next_picture_is_due_on_the_grid() {
        for (next, t) in [(0, -1), (0, 0), (0, 9), (0, 10), (20, 5), (30, 95), (-20, 7)] {
            let slow = (0..).map(|n| next + n * 10).find(|due| *due > t).unwrap();
            assert_eq!(due_after(next, t, 10), slow, "{next} {t}");
        }
        assert_eq!(due_after(0, 1 << 60, 1), (1 << 60) + 1);
        assert_eq!(due_after(0, i64::MAX, 333_333), i64::MAX);
    }

    /// A tiny GIF that asks for 17 GB is refused.
    #[test]
    fn a_gif_with_a_huge_picture_is_refused() {
        let dir = std::env::temp_dir().join(format!("sharecrab-gif-huge-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (from, to) = (dir.join("huge.gif"), dir.join("out.gif"));
        std::fs::write(&from, b"\x47\x49\x46\x38\x39\x61\x08\x00\x08\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xf9\x04\x00\x0a\x00\x00\x00\x2c\x00\x00\x00\x00\xff\xff\xff\xff\x00\x02\x02\x44\x01\x00\x3b").unwrap();
        assert!(gif_trim(&from, &to, 0.0, 0.0).is_err());
        // One that is 0 pixels wide, too.
        std::fs::write(&from, b"\x47\x49\x46\x38\x39\x61\x00\x00\x10\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xf9\x04\x00\x0a\x00\x00\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b").unwrap();
        assert!(gif_trim(&from, &to, 0.0, 0.0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A screen that stood still has a picture only now and then: after a cut, the one that was on
    /// screen there is shown, in an MP4 and in a GIF.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn a_cut_between_pictures_shows_what_was_on_screen() {
        let dir = std::env::temp_dir().join(format!("sharecrab-still-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("still.mp4");
        let shade = |n: i64| 20 + (n * 20) as u8;
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 640, 360, 2, 2000, 0).unwrap();
            for n in 0..10i64 {
                wr.write(&[shade(n), shade(n), shade(n), 255].repeat(640 * 360), n * 5_000_000, 5_000_000).unwrap();
            }
            wr.finish().unwrap();
        }
        // Kept: up to 1.2 s and from 2.7 s. At 2.7 s the picture from 2.5 s was on screen.
        let edit = mf::Edit { parts: vec![(0, 12_000_000, 0), (27_000_000, 50_000_000, 0)], ..Default::default() };
        for ext in ["mp4", "gif"] {
            let to = export(&src, if ext == "gif" { Format::Gif } else { Format::H264 }, false, &edit).unwrap();
            let mut seen: Vec<(u8, f64)> = Vec::new();
            if ext == "mp4" {
                let _s = mf::Session::start().unwrap();
                mf::decode_from(&to, 0, |bgra, _, _, t| {
                    seen.push((bgra[0], t as f64 / S));
                    true
                })
                .unwrap();
                let length = mf::duration(&to).unwrap() as f64 / S;
                assert!((length - 3.5).abs() < 0.2, "{length} {seen:?}");
            } else {
                let t;
                (seen, t) = shades(&to);
                assert!((t - 3.5).abs() < 0.02, "{t} {seen:?}");
            }
            // Before the cut, what was on screen after it, and the picture after that one.
            let at = |when: f64| seen.iter().rev().find(|p| p.1 <= when).unwrap().0;
            let want = [(0.75, 1), (1.1, 2), (1.35, 5), (1.75, 6)];
            assert!(want.iter().all(|&(when, n)| at(when).abs_diff(shade(n)) <= 8), "{ext}: {seen:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How light each picture of a GIF is and when it begins (seconds), and when the last one ends.
    fn shades(file: &Path) -> (Vec<(u8, f64)>, f64) {
        let (mut seen, mut t) = (Vec::new(), 0.);
        for f in image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap())).unwrap().into_frames() {
            let f = f.unwrap();
            let (ms, per) = f.delay().numer_denom_ms();
            seen.push((f.buffer().get_pixel(0, 0)[0], t));
            t += ms as f64 / per as f64 / 1000.;
        }
        (seen, t)
    }

    /// Pictures that come between two of a GIF's own times: the one that is on screen at each of them is shown,
    /// also after a cut and where the screen comes to rest.
    #[test]
    fn a_gif_shows_what_is_on_screen_at_its_times() {
        let dir = std::env::temp_dir().join(format!("sharecrab-rest-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("rest").with_extension(crate::movie::RECORDED);
        let film = |pictures: &[(i64, u8)], end: i64| {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 320, 240, 30, 2000, 0).unwrap();
            for (n, &(t, shade)) in pictures.iter().enumerate() {
                let to = pictures.get(n + 1).map_or(end, |p| p.0);
                wr.write(&[shade, shade, shade, 255].repeat(320 * 240), t, to - t).unwrap();
            }
            wr.finish().unwrap();
        };
        let to = dir.join("made.gif");
        let is = |want: &[(f64, u8)], long: f64| {
            let (seen, all) = shades(&to);
            assert!((all - long).abs() < 0.03, "{all} {seen:?}");
            for &(when, shade) in want {
                assert!(seen.iter().rev().find(|p| p.1 <= when).unwrap().0.abs_diff(shade) <= 8, "at {when}: {seen:?}");
            }
        };
        // It moves for a second, then stands still with a picture each half a second. Kept: up to 0.55 s and from 1.7 s.
        let moving = (0..30).map(|n| (n * 333_333, 40 + n as u8 * 3));
        let pictures: Vec<_> = moving.chain((2..6).map(|n| (n * 5_000_000, 220))).collect();
        film(&pictures, 30_000_000);
        let edit = mf::Edit { parts: vec![(0, 5_500_000, 0), (17_000_000, 30_000_000, 0)], ..Default::default() };
        to_gif(&src, &to, 0., 3., 15., 0, &edit).unwrap();
        is(&[(0.02, 40), (0.45, 76), (0.7, 220), (1.7, 220)], 1.85);
        // It comes to rest, and no other picture follows, or one much later.
        film(&[(0, 40), (1_000_000, 90), (1_500_000, 200)], 30_000_000);
        to_gif(&src, &to, 0., 0., 10., 0, &Default::default()).unwrap();
        is(&[(0.05, 40), (0.15, 90), (1., 200)], 3.);
        film(&[(0, 40), (1_000_000, 90), (1_500_000, 200), (20_000_000, 60)], 30_000_000);
        to_gif(&src, &to, 0., 0., 10., 0, &Default::default()).unwrap();
        is(&[(0.15, 90), (1., 200), (1.9, 200), (2.1, 60)], 3.);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Moving pictures of a video that stands still at its beginning and its end are as long as what
    /// was asked for, and begin with what was on screen there.
    #[test]
    fn a_still_beginning_and_end_are_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-still-end-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("still").with_extension(crate::movie::RECORDED);
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 320, 240, 2, 2000, 0).unwrap();
            for (n, shade) in [40, 120, 200].into_iter().enumerate() {
                wr.write(&[shade, shade, shade, 255].repeat(320 * 240), n as i64 * 10_000_000, 10_000_000).unwrap();
            }
            wr.finish().unwrap();
        }
        // From 0.4 s to the end at 3 s, and to 2.6 s.
        for (end, length) in [(0., 2.6), (2.6, 2.2)] {
            for format in [Format::Gif, Format::WebP, Format::Apng] {
                let to = dir.join(format!("made.{}", format.ext()));
                crate::convert::convert(&src, &to, &crate::convert::Options { format, quality: 2, width: 0, start: 0.4, end, fps: 10., sound: false, ffmpeg: None }, &Default::default()).unwrap();
                let file = std::io::BufReader::new(std::fs::File::open(&to).unwrap());
                let frames = match format {
                    Format::Gif => image::codecs::gif::GifDecoder::new(file).unwrap().into_frames(),
                    Format::WebP => image::codecs::webp::WebPDecoder::new(file).unwrap().into_frames(),
                    _ => image::codecs::png::PngDecoder::new(file).unwrap().apng().unwrap().into_frames(),
                };
                let seen: Vec<(u8, f64)> = frames
                    .map(|f| {
                        let f = f.unwrap();
                        let (ms, per) = f.delay().numer_denom_ms();
                        (f.buffer().get_pixel(0, 0)[0], ms as f64 / per as f64 / 1000.)
                    })
                    .collect();
                let all: f64 = seen.iter().map(|p| p.1).sum();
                assert!((all - length).abs() < 0.02 && seen[0].0.abs_diff(40) <= 8 && (seen[0].1 - 0.6).abs() < 0.02, "{end} {}: {all} {seen:?}", format.ext());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Which of the two tones each sound track of `file` has, in the file's order.
    fn in_order(file: &Path) -> Vec<(bool, bool)> {
        use symphonia::core::{formats::probe::Hint, io::MediaSourceStream};
        let source = MediaSourceStream::new(Box::new(std::fs::File::open(file).unwrap()), Default::default());
        let mut reader = symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).unwrap();
        let mut tracks: Vec<_> = reader
            .tracks()
            .iter()
            .filter_map(|t| {
                let decoder = symphonia::default::get_codecs().make_audio_decoder(t.codec_params.as_ref()?.audio()?, &Default::default()).unwrap();
                Some((t.id, decoder, Vec::<i16>::new()))
            })
            .collect();
        while let Ok(Some(packet)) = reader.next_packet() {
            let Some((_, decoder, sound)) = tracks.iter_mut().find(|t| t.0 == packet.track_id) else { continue };
            if let Ok(buf) = decoder.decode(&packet) {
                let mut samples = vec![0i16; buf.samples_interleaved()];
                buf.copy_to_slice_interleaved(&mut samples);
                sound.extend(samples);
            }
        }
        tracks.iter().map(|t| (tone(&t.2, 500.0) > 0.1, tone(&t.2, 2000.0) > 0.1)).collect()
    }

    /// A video with a tone on each of two sound tracks, as a recording with a microphone has:
    /// played, saved and trimmed, both are still there.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn both_sound_tracks_are_played_and_kept() {
        let dir = std::env::temp_dir().join(format!("sharecrab-tracks-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("two.mp4");
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 320, 240, 30, 4000, 2).unwrap();
            for i in 0..90u64 {
                let px = vec![128u8; 320 * 240 * 4];
                wr.write(&px, i as i64 * 333_333, 333_333).unwrap();
                for (track, hz) in [(0, 500.0), (1, 2000.0)] {
                    let tone: Vec<i16> = (i * 1600..(i + 1) * 1600).flat_map(|k| { let v = ((std::f64::consts::TAU * hz * k as f64 / 48_000.0).sin() * 8000.0) as i16; [v, v] }).collect();
                    wr.write_audio(track, i * 1600, &tone).unwrap();
                }
            }
            wr.finish().unwrap();
        }
        let heard = |file: &Path, from: f64| {
            let mut sound = Vec::new();
            playback::play(file, from, |_, out| {
                if let playback::Output::Sound(a) = out {
                    sound.extend(a.samples);
                }
                true
            })
            .unwrap();
            let secs = sound.len() as f64 / 96_000.0;
            (tone(&sound, 500.0) > 0.1, tone(&sound, 2000.0) > 0.1, secs)
        };
        let both = |file: &Path, secs: f64| {
            let tracks = std::fs::read(file).unwrap().windows(4).filter(|b| *b == b"soun").count();
            let got = heard(file, 0.0);
            assert_eq!(in_order(file), [(true, false), (false, true)], "{}", file.display());
            assert!(tracks == 2 && got.0 && got.1 && (got.2 - secs).abs() < 0.2, "{}: {tracks} tracks, heard {got:?}", file.display());
        };
        both(&src, 3.0);
        let got = heard(&src, 2.0);
        assert!(got.0 && got.1 && (got.2 - 1.0).abs() < 0.2, "after a jump: {got:?}");
        let parts = vec![(5_000_000, 10_000_000, 0), (15_000_000, 25_000_000, 0)];
        let edit = mf::Edit { parts, ..Default::default() };
        both(&export(&src, Format::H264, true, &edit).unwrap(), 1.5);
        // One track silent in one part, and then one turned all the way down.
        let parts = vec![(0, 10_000_000, 0), (10_000_000, 20_000_000, 2)];
        let to = export(&src, Format::H264, true, &mf::Edit { parts: parts.clone(), ..Default::default() }).unwrap();
        let (first, second) = (heard(&to, 0.0), heard(&to, 1.2));
        assert!(first.0 && first.1 && second.0 && !second.1, "{first:?} {second:?}");
        let got = heard(&export(&src, Format::H264, true, &mf::Edit { parts, volumes: vec![0.0], ..Default::default() }).unwrap(), 0.0);
        assert!(!got.0 && got.1, "{got:?}");
        // The other kinds the editor saves in keep the cut and the silenced part too.
        for format in Format::EDITED {
            // (Waits for the answer whether this PC makes H.265.)
            if format == Format::Gif || format == Format::H265 && mf::H265.name().is_none() {
                continue;
            }
            let parts = vec![(0, 10_000_000, 0), (15_000_000, 25_000_000, 2)];
            let to = export(&src, format, true, &mf::Edit { parts, ..Default::default() }).unwrap();
            assert_eq!(to.extension().unwrap(), format.ext());
            let (first, second) = (heard(&to, 0.0), heard(&to, 1.2));
            assert!(first.0 && first.1 && second.0 && !second.1 && (first.2 - 2.0).abs() < 0.3, "{format:?}: {first:?} {second:?}");
        }
        let trimmed = dir.join("trimmed.mp4");
        trim(&src, &trimmed, 0.0, 3.0).unwrap();
        both(&trimmed, 3.0);
        // Kinds that players take one track of get both, mixed.
        for (name, kind) in [
            ("mixed.webm", mf::Kind::WebM(120)),
            #[cfg(windows)]
            ("mixed.wmv", mf::Kind::Windows(mf::Codec::Wmv, 0.4)),
        ] {
            let to = dir.join(name);
            let _s = mf::Session::start().unwrap();
            mf::transcode(&src, &to, kind, 0, 0, 0, true, &Default::default()).unwrap();
            let got = heard(&to, 0.0);
            assert!(got.0 && got.1 && (got.2 - 3.0).abs() < 0.3, "{name}: {got:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A made-up 3-second video with sound: trimmed without encoding again, made into a GIF and a
    /// sheet. Everything off screen in the temp folder.
    #[test]
    #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
    fn video_tools() {
        let dir = std::env::temp_dir().join(format!("sharecrab-vt-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.mp4");
        let (w, h) = (320u32, 240u32);
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, w, h, 30, 4000, 1).unwrap();
            for i in 0..90i64 {
                let px: Vec<u8> = (0..w * h).flat_map(|p| [(i * 2) as u8, ((p % w) / 2) as u8, 128, 255]).collect();
                wr.write(&px, i * 333_333, 333_333).unwrap();
                let tone: Vec<i16> = (0..1600).flat_map(|k| { let v = ((k as f32 * 0.05).sin() * 8000.0) as i16; [v, v] }).collect();
                wr.write_audio(0, i as u64 * 1600, &tone).unwrap();
            }
            wr.finish().unwrap();
        }
        let cut = dir.join("cut.mp4");
        let note = trim(&src, &cut, 1.0, 2.0).unwrap();
        eprintln!("{note}");
        let bytes = std::fs::read(&cut).unwrap();
        assert!(bytes.windows(4).any(|b| b == b"soun"), "sound kept");
        let length = { let _s = mf::Session::start().unwrap(); mf::duration(&cut).unwrap() } as f64 / S;
        assert!((0.9..=2.1).contains(&length), "{length} s");
        let gif = dir.join("out.gif");
        eprintln!("{}", to_gif(&src, &gif, 0.5, 1.0, 10.0, 160, &Default::default()).unwrap());
        let n = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(&gif).unwrap())).unwrap().into_frames().count();
        assert!((8..=11).contains(&n), "{n} pictures");
        // A jump shows the picture at that time.
        let mut shown = None;
        playback::play(&src, 2.6, |t, out| match out {
            playback::Output::Picture { .. } => { shown = Some(t); false }
            _ => true,
        })
        .unwrap();
        assert!(shown.is_some_and(|t| (2.59..2.64).contains(&t)), "{shown:?}");
        // What the decoder here can't read is played by Windows, from any time, and can be edited.
        #[cfg(windows)]
        let (name, kind) = ("other.wmv", mf::Kind::Windows(mf::Codec::Wmv, 0.4));
        #[cfg(target_os = "linux")]
        let (name, kind) = ("other.webm", mf::Kind::WebM(120));
        let wmv = dir.join(name);
        {
            let _s = mf::Session::start().unwrap();
            mf::transcode(&src, &wmv, kind, 0, 0, 0, true, &Default::default()).unwrap();
        }
        let (mut times, mut samples) = (Vec::new(), 0);
        playback::play(&wmv, 1.0, |t, out| {
            match out {
                playback::Output::Picture { width, height, bgra, .. } => {
                    assert_eq!((width, height, bgra.len()), (320, 240, 320 * 240 * 4));
                    times.push(t);
                }
                playback::Output::Sound(a) => samples += a.samples.len(),
                _ => {}
            }
            true
        })
        .unwrap();
        assert!((55..=62).contains(&times.len()) && times[0] > 0.95 && times.windows(2).all(|t| t[1] > t[0]), "{times:?}");
        assert!((150_000..=200_000).contains(&samples), "{samples}");
        // (Graphics cards' encoders refuse pictures this small.)
        export(&wmv, Format::H264, true, &mf::Edit { crop: Some([0., 0., 0.15, 0.2]), parts: vec![(10_000_000, 20_000_000, 0)], ..Default::default() }).unwrap();
        // 0.5 to 2.5 s without 1 to 1.5 s, the left half of the picture: the pictures and the
        // sound after the cut come right after those before it.
        let parts = vec![(5_000_000, 10_000_000, 0), (15_000_000, 25_000_000, 0)];
        let edit = mf::Edit { crop: Some([0., 20. / 240., 0.5, 0.5]), parts, ..Default::default() };
        for (name, sound) in [("in (edited).mp4", true), ("in (edited 2).mp4", false), ("in (edited).gif", true)] {
            let to = export(&src, if name.ends_with("gif") { Format::Gif } else { Format::H264 }, sound, &edit).unwrap();
            assert_eq!(to, dir.join(name));
            if name.ends_with("gif") {
                let all = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(&to).unwrap())).unwrap().into_frames().collect_frames().unwrap();
                assert_eq!(all[0].buffer().dimensions(), (160, 100));
                let ms: u32 = all.iter().map(|f| f.delay().numer_denom_ms()).map(|(n, d)| n / d).sum();
                assert!((1400..=1600).contains(&ms), "{ms} ms");
                continue;
            }
            assert_eq!(std::fs::read(&to).unwrap().windows(4).any(|b| b == b"soun"), sound, "{name}");
            let _s = mf::Session::start().unwrap();
            let mut seen: Vec<(i64, u8)> = Vec::new();
            mf::decode(&to, |px, w, h, t| {
                assert_eq!((w, h), (160, 100));
                seen.push((t, px[2]));
            })
            .unwrap();
            // (Blue tells which picture it was: two steps each.)
            assert!((44..=46).contains(&seen.len()), "{} pictures", seen.len());
            assert!(seen.windows(2).all(|p| (300_000..=370_000).contains(&(p[1].0 - p[0].0))), "{seen:?}");
            assert!(seen[0].1.abs_diff(30) < 8 && seen[14].1.abs_diff(58) < 8 && seen[15].1.abs_diff(90) < 8, "{seen:?}");
            let long = mf::duration(&to).unwrap() as f64 / S;
            assert!((1.4..=1.6).contains(&long), "{name}: {long} s");
        }
        let short = dir.join("short.gif");
        eprintln!("{}", gif_trim(&gif, &short, 0.3, 0.6).unwrap());
        let sheet_file = dir.join("sheet.png");
        eprintln!("{}", sheet(&src, &sheet_file, 3, 2).unwrap());
        assert!(image::open(&sheet_file).unwrap().width() > 3 * 320);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub(crate) mod playback {
    //! Content probing, track selection and decoding. The output sink supplies the
    //! clock and device, keeping the codecs independent of the window and OS.
    use crate::gpu::Yuv;
    pub use crate::os::card::Card;
    #[cfg(windows)]
    pub use crate::os::card::Surface;
    use rusty_h264_decoder::{Decoder16, StreamDecoder, StreamInfo, YuvFrame, YuvFrame16};
    use std::{collections::VecDeque, path::Path};
    use symphonia::core::{
        codecs::video::well_known::{extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264, CODEC_ID_VP9},
        formats::{probe::Hint, FormatReader, SeekMode, SeekTo, TrackType},
        io::MediaSourceStream,
        packet::Packet,
        units::{TimeBase, Timestamp},
    };

    pub struct Audio {
        pub samples: Vec<i16>,
        pub channels: u16,
        pub rate: u32,
    }

    impl Audio {
        /// Seconds.
        pub fn long(&self) -> f64 {
            self.samples.len() as f64 / f64::from(self.channels.max(1)) / f64::from(self.rate.max(1))
        }
    }

    /// After so many seconds of sound without a picture between them, the next one isn't near.
    const ALONE: f64 = 5.;

    /// When all pictures of a file are shown. It's looked up once, when sound goes on without them.
    pub(crate) struct Times(std::path::PathBuf, std::cell::OnceCell<Option<(Vec<f64>, bool)>>);

    impl Times {
        pub fn of(path: &Path) -> Times {
            Times(path.into(), Default::default())
        }

        fn known(&self) -> Option<&(Vec<f64>, bool)> {
            // (The readers put an MP4 in order themselves.)
            let look = || crate::mp4meta::picture_times(&self.0).map(|t| (t, true)).or_else(|| crate::matroska::picture_times(&self.0, ALONE));
            self.1.get_or_init(look).as_ref()
        }

        /// No picture comes much later in the file than its sound. (Some files have a minute of sound first.)
        fn in_step(&self) -> bool {
            self.known().is_some_and(|k| k.1)
        }

        /// After the picture at `last` none is shown up to `t`.
        fn none_until(&self, last: f64, t: f64) -> bool {
            self.known().is_some_and(|(times, _)| times.get(times.partition_point(|t| *t <= last + 0.01)).is_none_or(|next| *next > t))
        }
    }

    /// Sound that was read before the pictures it is heard with.
    #[derive(Default)]
    pub(crate) struct Waiting {
        sounds: VecDeque<(f64, Audio)>,
        /// How many seconds it is.
        long: f64,
        /// The time of the last picture that was read.
        last: Option<f64>,
        /// The time of the next one, when that was read before its sound.
        pub ahead: Option<f64>,
    }

    impl Waiting {
        /// More isn't kept.
        const MOST: f64 = 11.;

        pub fn add(&mut self, at: f64, sound: Audio) {
            let long = sound.long();
            if self.long < Self::MOST && long > 0. {
                self.long += long;
                self.sounds.push_back((at, sound));
            }
        }

        /// The picture at `t` was read.
        pub fn picture(&mut self, t: f64) {
            self.last = Some(t);
        }

        /// The next one that is heard with a picture at `t`.
        pub fn with(&mut self, t: f64) -> Option<(f64, Audio)> {
            self.sounds.front().filter(|s| s.0 <= t + 0.10)?;
            self.next()
        }

        /// There is no room for more, and the next one is heard before the next picture is shown: the picture that
        /// was read last stays meanwhile, or none was shown yet.
        pub fn is_alone(&self, times: &Times) -> bool {
            let next = self.sounds.front().filter(|_| self.long >= Self::MOST);
            next.is_some_and(|(at, _)| self.ahead.map_or_else(|| times.none_until(self.last.unwrap_or(f64::MIN), *at), |t| *at < t))
        }

        /// The next one that is heard then.
        pub fn alone(&mut self, times: &Times) -> Option<(f64, Audio)> {
            if self.is_alone(times) { self.next() } else { None }
        }
    }

    impl Iterator for Waiting {
        type Item = (f64, Audio);

        fn next(&mut self) -> Option<(f64, Audio)> {
            let next = self.sounds.pop_front()?;
            self.long -= next.1.long();
            Some(next)
        }
    }

    /// What whoever shows a video says about it to the threads that make its pictures.
    #[derive(Clone, Default)]
    pub struct View {
        /// The graphics card that draws the window: the pictures of large video stay on it.
        pub card: Option<Card>,
        /// How large the pictures are shown.
        pub room: crate::icons::Room,
        /// While a video is edited: how loud each sound track is heard. Windows then plays it, which
        /// keeps the tracks apart.
        pub levels: Option<crate::cutlist::Levels>,
        /// The time of the video now, in seconds (`f64` bits).
        clock: std::sync::Arc<std::sync::atomic::AtomicU64>,
        /// No other pictures are wanted soon.
        rests: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl View {
        pub fn new(card: Option<Card>, room: crate::icons::Room) -> View {
            View { card, room, ..Default::default() }
        }

        /// The driver's spare memory goes too, once the decoder has ended. (Between two jumps it stays:
        /// the next decoder is ready sooner with it.)
        pub fn rest(&self) {
            self.rests.store(true, std::sync::atomic::Ordering::Relaxed);
            // (At the end of the video it ended by itself. The driver can take a third of a second.)
            #[cfg(windows)]
            if let Some(card) = self.card.clone() {
                std::thread::spawn(move || drop(crate::rec_native::mf::Trim(card)));
            }
        }

        #[cfg(windows)]
        pub fn rests(&self) -> bool {
            self.rests.load(std::sync::atomic::Ordering::Relaxed)
        }

        pub fn is_at(&self, now: f64) {
            self.clock.store(now.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }

        /// Whether the time for a picture has gone.
        pub fn is_late(&self, t: f64) -> bool {
            t + 0.05 < f64::from_bits(self.clock.load(std::sync::atomic::Ordering::Relaxed))
        }
    }

    pub enum Output {
        /// `whole` is its size in the file, when it was made smaller.
        Picture { width: u32, height: u32, bgra: Vec<u8>, whole: (u32, u32) },
        /// A picture that stays on the graphics card.
        #[cfg(windows)]
        Card(std::sync::Arc<Surface>),
        Sound(Audio),
        SilentTrack,
        Progress,
    }

    /// Planar YUV to GPUI's BGRA pixels, in the colours the video means, upright and with square pixels.
    fn convert(frame: &YuvFrame, colours: Yuv, turn: u8, shape: (u32, u32)) -> Result<Output, String> {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || w * h > 33_554_432 {
            return Err("Unsupported video dimensions".into());
        }
        let mut bgra = vec![0; w * h * 4];
        for (n, (y, out)) in frame.y.chunks_exact(w).zip(bgra.chunks_exact_mut(w * 4)).enumerate() {
            let c = n / 2 * (w / 2);
            colours.row(y, &frame.u[c..c + w / 2], &frame.v[c..c + w / 2], out);
        }
        let stored = (w as u32, h as u32);
        let size = crate::marks::squared(stored, shape);
        let bgra = crate::gpu::turned(crate::gpu::stretched(bgra, stored, size)?, size.0 as usize, turn);
        let (width, height) = crate::gpu::turned_size(size, turn);
        Ok(Output::Picture { width, height, bgra, whole: (width, height) })
    }

    /// Pictures of 8 bits a colour are decoded on several threads. The few files with more bits are
    /// decoded on one, and put in the order they're shown in here.
    enum Decoder {
        Eight(StreamDecoder),
        More { from: Decoder16, reorder: usize, part: u32, waiting: Vec<((u32, i32), YuvFrame16)> },
    }

    impl Decoder {
        fn new(says: &StreamInfo) -> Decoder {
            // Pictures wait for earlier ones only as long as the file says they must (it may not say:
            // 16, the most there is).
            let reorder = says.max_reorder_frames.map_or(16, |n| n as usize);
            if says.bit_depth > 8 {
                return Decoder::More { from: Decoder16::new(), reorder, part: 0, waiting: Vec::new() };
            }
            // More than four at a time cost more work and memory for little speed.
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
            Decoder::Eight(StreamDecoder::new(threads, reorder))
        }

        /// Takes one unit of the file, and gives the pictures that are ready, in the order they're shown.
        fn decode(&mut self, unit: &[u8]) -> Result<Vec<YuvFrame>, String> {
            match self {
                Decoder::Eight(from) => from.decode_nal(unit).map_err(|e| format!("{e:?}")),
                Decoder::More { from, reorder, part, waiting } => {
                    // The first piece of a picture that needs no earlier one.
                    *part += u32::from(unit.len() > 1 && unit[0] & 0x1F == 5 && unit[1] & 0x80 != 0);
                    let made = from.decode(&[&[0, 0, 1], unit].concat()).map_err(|e| format!("{e:?}"))?;
                    waiting.extend(made.map(|f| ((*part, from.last_poc()), f)));
                    waiting.sort_by_key(|(at, _)| *at);
                    // Nothing of the part before comes any more.
                    let old = waiting.iter().filter(|((p, _), _)| p != part).count();
                    let ready = old.max(waiting.len().saturating_sub(*reorder));
                    Ok(waiting.drain(..ready).map(|(_, f)| eight(&f)).collect())
                }
            }
        }

        /// How many pictures are still to come from what it took.
        fn pending(&self) -> usize {
            match self {
                Decoder::Eight(from) => from.pending(),
                Decoder::More { from, waiting, .. } => from.pending() + waiting.len(),
            }
        }

        /// The pictures that are left at the end.
        fn flush(&mut self) -> Vec<YuvFrame> {
            match self {
                Decoder::Eight(from) => from.flush(),
                Decoder::More { from, part, waiting, .. } => {
                    while let Some(f) = from.flush() {
                        waiting.push(((*part, from.last_poc()), f));
                    }
                    waiting.sort_by_key(|(at, _)| *at);
                    waiting.drain(..).map(|(_, f)| eight(&f)).collect()
                }
            }
        }

        /// What went wrong in a picture since the last call: it was filled from the one before.
        fn error(&mut self) -> Option<String> {
            match self {
                Decoder::Eight(from) => from.take_error().map(|e| format!("{e:?}")),
                Decoder::More { .. } => None,
            }
        }

        /// A picture that was shown: the next one is made in its memory.
        fn recycle(&mut self, frame: YuvFrame) {
            if let Decoder::Eight(from) = self {
                from.recycle_frame(frame);
            }
        }
    }

    /// Decoded pictures in the order they're shown, each with its time. Some files give times in the
    /// order of decoding, also when that's another one: a picture gets the earliest time that is left.
    pub(crate) struct Timed {
        decoder: Decoder,
        stamps: VecDeque<f64>,
        last: f64,
        decoded: usize,
        /// The time of the first sound after the last packet.
        quiet: Option<f64>,
    }

    impl Timed {
        pub(crate) fn new(says: &StreamInfo) -> Timed {
            Timed { decoder: Decoder::new(says), stamps: VecDeque::new(), last: 0., decoded: 0, quiet: None }
        }

        /// The units that come before all pictures.
        pub(crate) fn head<'a>(&mut self, units: impl Iterator<Item = &'a [u8]>) -> Result<(), String> {
            units.into_iter().try_for_each(|unit| self.decoder.decode(unit).map(|_| ()))
        }

        /// Takes the units of the picture at `pts`, and gives those that are ready.
        pub(crate) fn take<'a>(&mut self, units: impl Iterator<Item = &'a [u8]>, pts: f64) -> Result<Vec<(f64, YuvFrame)>, String> {
            if self.stamps.len() >= 256 {
                return Err("Too many packets without a picture".into());
            }
            self.quiet = None;
            self.stamps.insert(self.stamps.partition_point(|t| *t <= pts), pts);
            let prior = std::mem::replace(&mut self.last, pts);
            let mut ready = Vec::new();
            for unit in units {
                let made = self.decoder.decode(unit);
                // Windows may be able to play what can't be decoded here from the beginning on.
                // Later on, damaged pictures are left out.
                if let Some(e) = made.as_ref().err().cloned().or_else(|| self.decoder.error()).filter(|_| self.decoded == 0) {
                    return Err(e);
                }
                for frame in made.unwrap_or_default() {
                    self.decoded += 1;
                    ready.push((self.stamps.pop_front().unwrap_or(pts), frame));
                }
            }
            // Nothing comes of this packet, or of the one before: its time isn't for another picture.
            while self.stamps.len() > self.decoder.pending() {
                let lost = [pts, prior].iter().find_map(|lost| self.stamps.iter().position(|t| t == lost));
                self.stamps.remove(lost.unwrap_or(self.stamps.len() - 1));
            }
            Ok(ready)
        }

        /// Sound for `at` was read. After much of it without a packet, this gives the pictures that are left: what
        /// comes later is shown later, too. (The decoder keeps at least one until it gets the next.)
        pub(crate) fn alone(&mut self, at: f64, times: &Times) -> Result<Vec<(f64, YuvFrame)>, String> {
            let since = *self.quiet.get_or_insert(at);
            if at - since < ALONE || self.stamps.back().is_none_or(|last| *last > at - ALONE) || !times.in_step() {
                return Ok(Vec::new());
            }
            let left = self.end();
            self.stamps.clear();
            left
        }

        /// The pictures that are left at the end.
        pub(crate) fn end(&mut self) -> Result<Vec<(f64, YuvFrame)>, String> {
            let made = self.decoder.flush();
            if let Some(e) = self.decoder.error().filter(|_| self.decoded == 0) {
                return Err(e);
            }
            self.decoded += made.len();
            Ok(made.into_iter().map(|frame| (self.stamps.pop_front().unwrap_or(self.last), frame)).collect())
        }

        pub(crate) fn recycle(&mut self, frame: YuvFrame) {
            self.decoder.recycle(frame);
        }
    }

    pub(crate) fn eight(f: &YuvFrame16) -> YuvFrame {
        let plane = |values: &[u16], bits: u8| {
            let less = bits.saturating_sub(8);
            values.iter().map(|v| ((u32::from(*v) + (1 << less >> 1)) >> less).min(255) as u8).collect()
        };
        YuvFrame { width: f.width, height: f.height, y: plane(&f.y, f.bit_depth), u: plane(&f.u, f.bit_depth_chroma), v: plane(&f.v, f.bit_depth_chroma) }
    }

    /// The units in a piece of an MP4 or MKV file, which each come after their length.
    pub(crate) fn units(mut data: &[u8], length: usize) -> impl Iterator<Item = &[u8]> {
        std::iter::from_fn(move || {
            let (head, rest) = data.split_at_checked(length)?;
            let size = head.iter().fold(0usize, |n, b| n << 8 | *b as usize);
            let (unit, rest) = rest.split_at_checked(size)?;
            data = rest;
            Some(unit)
        })
    }

    /// What such a file says about all its pictures: the length of a length, and the units that come first.
    pub(crate) fn config(data: &[u8]) -> Option<(usize, Vec<&[u8]>)> {
        let length = (data.get(4)? & 3) as usize + 1;
        let mut rest = data.get(5..).filter(|_| data[0] == 1)?;
        let mut first = Vec::new();
        for most in [0x1F, 0xFF] {
            let (count, left) = rest.split_first()?;
            rest = left;
            for _ in 0..count & most {
                let unit = units(rest, 2).next()?;
                rest = &rest[2 + unit.len()..];
                first.push(unit);
            }
        }
        Some((length, first))
    }

    /// A picture that needs no earlier one (an IDR).
    pub(crate) fn is_key(data: &[u8], length: usize) -> bool {
        units(data, length).any(|unit| unit.first().is_some_and(|b| b & 0x1F == 5))
    }

    pub(crate) fn reader(path: &Path) -> Result<Box<dyn FormatReader>, String> {
        let file = crate::mkvcues::Source::open(path).map_err(|e| e.to_string())?;
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).map_err(|e| format!("Unsupported container: {e}"))
    }

    /// The largest size that the pictures from `start` to `end` seconds have (`end` <= `start`: to the end),
    /// upright and with square pixels. None: all have that of the first in the file, or their kind isn't
    /// known here. (An MKV or WebM file is read up to `end` to find out, an MP4 only says it for all of it.)
    /// An error only when `look` is to stop.
    pub fn largest(path: &Path, start: f64, end: f64, look: &crate::movie::Look) -> Result<Option<(u32, u32)>, String> {
        /// More pixels than any picture has: that's damage.
        const MOST: u64 = 1 << 26;
        let marks = crate::marks::of(path);
        let mut sizes: Vec<(u32, u32)> = Vec::new();
        let mut first = None;
        let mut found = |t: f64, size: (u32, u32), shape: Option<(u32, u32)>| {
            if u64::from(size.0) * u64::from(size.1) > MOST || (end > start && t >= end) {
                return;
            }
            let size = crate::gpu::turned_size(crate::marks::squared(size, marks.shape.or(shape).unwrap_or((1, 1))), marks.turn);
            first.get_or_insert(size);
            if t <= start {
                sizes.clear();
            }
            if !sizes.contains(&size) {
                sizes.push(size);
            }
        };
        if crate::mp4meta::is_mp4(path) {
            crate::mp4meta::sizes(path).into_iter().for_each(|(size, shape)| found(start + 1e-9, size, shape));
        } else {
            let Ok(mut reader) = reader(path) else { return Ok(None) };
            let Some((id, clock, video)) = reader.tracks().iter().find_map(|t| Some((t.id, t.time_base, t.codec_params.as_ref()?.video()?))) else { return Ok(None) };
            let h264 = |unit: &[u8]| {
                let says = StreamInfo::parse(unit).ok()?;
                Some(((says.width as u32, says.height as u32), crate::marks::h264_shape(unit)))
            };
            let length = match video.codec {
                CODEC_ID_VP9 => None,
                CODEC_ID_H264 => {
                    let head = video.extra_data.iter().find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG);
                    let Some((length, first)) = head.and_then(|e| config(&e.data)) else { return Ok(None) };
                    first.into_iter().filter_map(h264).for_each(|(size, shape)| found(0., size, shape));
                    Some(length)
                }
                _ => return Ok(None),
            };
            let all = std::fs::metadata(path).map_or(0, |m| m.len()).max(1) as f64;
            let mut read = 0;
            while let Ok(Some(packet)) = reader.next_packet() {
                read += packet.data.len();
                if packet.track_id != id {
                    continue;
                }
                let t = clock.map_or(0., |c| c.calc_time_saturating(packet.pts).as_secs_f64());
                // (Pictures aren't always stored in the order they're shown.)
                if end > start && t > end + 1. {
                    break;
                }
                look.go(Some(if end > start { t / end } else { read as f64 / all }))?;
                match length {
                    Some(length) => units(&packet.data, length).filter_map(h264).for_each(|(size, shape)| found(t, size, shape)),
                    None => crate::marks::vp9_size(&packet.data).into_iter().for_each(|size| found(t, size, None)),
                }
            }
        }
        look.go(None)?;
        // (The first of those that are as large.)
        Ok(sizes.iter().rev().copied().max_by_key(|s| u64::from(s.0) * u64::from(s.1)).filter(|s| sizes.len() > 1 || first != Some(*s)))
    }

    /// A reader at the last key picture at or before `start` seconds, if one is found. It's a new
    /// one: an MP4 reader that came to the end of the file once fails when it gets there again.
    pub(crate) fn jump(path: &Path, mut reader: Box<dyn FormatReader>, id: u32, clock: TimeBase, is_key: &dyn Fn(&[u8]) -> bool, start: f64) -> Result<(Box<dyn FormatReader>, bool), String> {
        let secs = |t: Timestamp| clock.calc_time_saturating(t).as_secs_f64();
        let unit = secs(Timestamp::new(1_000_000)) / 1e6;
        for back in [1., 4., 16., 64.] {
            if unit <= 0. || start <= back / 4. {
                break;
            }
            let ts = Timestamp::new(((start - back).max(0.) / unit) as i64);
            if reader.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: id }).is_err() {
                break;
            }
            let mut key = None;
            while let Ok(Some(packet)) = reader.next_packet() {
                if packet.track_id != id {
                    continue;
                }
                if secs(packet.pts) > start {
                    break;
                }
                if is_key(&packet.data) {
                    key = Some(packet.pts);
                }
            }
            if let Some(ts) = key {
                let mut fresh = self::reader(path)?;
                // (An index can be wrong.)
                if fresh.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: id }).is_ok_and(|to| to.actual_ts <= ts) {
                    return Ok((fresh, true));
                }
                break;
            }
        }
        Ok((self::reader(path)?, false))
    }

    /// H.264 with more pixels than this takes three times the processor's work here, so Windows plays it.
    /// (u32::MAX: the decoder here plays every size.)
    pub const LARGE: u32 = 1280 * 720;
    const TOO_LARGE: &str = "Too large for the decoder here";
    const OTHER_SOUND: &str = "Sound for the other reader";

    /// Play with the decoder here, or with Windows' own for what it can't read and for large
    /// video. Stops when the receiver is dropped or replaced.
    #[cfg(any(windows, test))]
    pub fn play(path: &Path, start: f64, emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        play_for(&View::default(), path, start, emit)
    }

    /// `play`, with the pictures of large video as `view` wants them.
    pub fn play_for(view: &View, path: &Path, start: f64, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let shown = std::cell::Cell::new(false);
        // Where the sound ends that was given before the first picture. (Another way may start over then, and give
        // it again.)
        let mut heard = f64::MIN;
        let mut emit = |t, out| {
            match &out {
                Output::Sound(_) if !shown.get() && t < heard - 0.01 => return true,
                Output::Sound(a) if !shown.get() => heard = t + a.long(),
                Output::Sound(_) | Output::SilentTrack | Output::Progress => {}
                _ => shown.set(true),
            }
            emit(t, out)
        };
        if view.levels.is_some() {
            let windows = crate::rec_native::mf::play_for(view, path, start, &mut emit);
            if windows.is_ok() || shown.get() {
                return windows;
            }
        }
        let here = play_here(path, start, LARGE, &mut emit);
        let left = matches!(&here, Err(e) if [TOO_LARGE, OTHER_SOUND].contains(&&e[..]));
        if here.is_ok() || shown.get() {
            return here;
        }
        let windows = crate::rec_native::mf::play_for(view, path, start, &mut emit);
        if windows.is_err() && left && !shown.get() {
            // (Unless nobody waits for it any more.)
            return if emit(start, Output::Progress) { play_here(path, start, u32::MAX, emit) } else { Ok(()) };
        }
        windows
    }

    /// H.264. A jump decodes from the key picture before it, since other pictures are built on
    /// earlier ones.
    fn play_here(path: &Path, start: f64, largest: u32, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let mut reader = reader(path)?;
        let track = reader
            .tracks()
            .iter()
            .find(|t| {
                t.codec_params
                    .as_ref()
                    .and_then(|c| c.video())
                    .is_some_and(|v| v.codec == CODEC_ID_H264)
            })
            .ok_or("This viewer needs an H.264 video track.")?;
        let video = track.codec_params.as_ref().and_then(|c| c.video());
        if video.is_some_and(|v| v.width.unwrap_or(0) as u32 * v.height.unwrap_or(0) as u32 > largest) {
            return Err(TOO_LARGE.into());
        }
        let id = track.id;
        let clock = track.time_base.ok_or("Missing video time base")?;
        let extra = track
            .codec_params
            .as_ref()
            .and_then(|c| c.video())
            .and_then(|v| {
                v.extra_data
                    .iter()
                    .find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            })
            .ok_or("Missing AVC configuration")?;
        let (length, first) = config(&extra.data).ok_or("Missing AVC configuration")?;
        let head = *first.first().ok_or("Missing AVC configuration")?;
        let says = StreamInfo::parse(head).map_err(|e| format!("{e:?}"))?;
        let mut pictures = Timed::new(&says);
        pictures.head(first.into_iter())?;
        let marks = crate::marks::of(path);
        let matrix = Some(says.matrix).filter(|m| *m != 2).or(marks.matrix).unwrap_or(2);
        let full = says.full_range;
        let shape = marks.shape.or_else(|| crate::marks::h264_shape(head)).unwrap_or((1, 1));
        let audio_track = reader.default_track(TrackType::Audio);
        let mut audio = audio_track.and_then(|t| {
            let params = t.codec_params.as_ref()?.audio()?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &Default::default())
                .ok()?;
            Some((t.id, t.time_base?, decoder))
        });
        // Only the other reader mixes several sound tracks, or more than two channels, and it knows more kinds of
        // sound. (If it fails: one track is better than none, and pictures without sound are, too.)
        let several = reader.tracks().iter().filter(|t| t.codec_params.as_ref().is_some_and(|c| c.audio().is_some())).count() > 1;
        let plays = audio.as_ref().is_some_and(|a| a.2.codec_params().channels.as_ref().is_none_or(|c| c.count() <= 2));
        if largest != u32::MAX && (several || audio_track.is_some() && !plays) {
            return Err(OTHER_SOUND.into());
        }
        if audio_track.is_some() && audio.is_none() && !emit(start, Output::SilentTrack) {
            return Ok(());
        }
        // The reader gives an MP4's tracks as if they all began at once.
        let waits = crate::mp4meta::waits(path);
        let wait = |id: u32| waits.iter().find(|w| w.0 == id).map_or(0., |w| w.1);
        let sound = audio.as_ref().map(|a| a.0);
        let sound_clock = audio.as_ref().map(|a| a.1);
        let (late, late_sound) = (wait(id), sound.map_or(0., wait));
        let inside = start - late.max(late_sound);
        // After a jump, pictures before the key picture can't be decoded.
        let mut keyed = true;
        if inside > 0. {
            let (there, at_key) = jump(path, reader, id, clock, &|data| is_key(data, length), inside)?;
            (reader, keyed) = (there, !at_key);
        }
        let (mut sounds, times) = (Waiting::default(), Times::of(path));
        let mut count = 0;
        // The last picture before `start`: the one to show when no other comes after it.
        let mut before = None;
        // (None: no other comes for now, and the sound goes on.)
        let mut show = |pictures: &mut Timed, frame: Option<YuvFrame>, pts: f64, sounds: &mut Waiting| -> Result<bool, String> {
            if frame.is_some() {
                sounds.picture(pts);
            }
            if frame.is_some() && pts < start {
                if let Some(old) = frame.and_then(|frame| before.replace(frame)) {
                    pictures.recycle(old);
                }
                return Ok(emit(pts, Output::Progress));
            }
            // (The picture that is on the screen at the start comes first, before all sound.)
            if let Some(stays) = before.take_if(|_| count == 0 && (frame.is_none() || pts > start + 0.001)) {
                count += 1;
                let picture = convert(&stays, Yuv::new(matrix, full, stays.height as u32), marks.turn, shape)?;
                pictures.recycle(stays);
                if !emit(start, picture) {
                    return Ok(false);
                }
            }
            if let Some(frame) = frame {
                count += 1;
                // Before its sound is given: when it can't be shown, Windows starts over.
                let picture = convert(&frame, Yuv::new(matrix, full, frame.height as u32), marks.turn, shape)?;
                pictures.recycle(frame);
                while let Some((time, block)) = sounds.with(pts) {
                    if !emit(time, Output::Sound(block)) {
                        return Ok(false);
                    }
                }
                if !emit(pts, picture) {
                    return Ok(false);
                }
            }
            while let Some((time, block)) = sounds.alone(&times) {
                if !emit(time, Output::Sound(block)) {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        // The callback for progress also services cancellation while seeking.
        let mut read = || match reader.next_packet() {
            // (A file that was cut off ends there.)
            Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            read => read.map_err(|e| e.to_string()),
        };
        // What a track gives that begins later than the other waits until that one is as far.
        let (later, gap) = if late > late_sound { (Some(id), late - late_sound) } else { (sound, late_sound - late) };
        let mut held = VecDeque::new();
        let mut far = inside.max(0.) + late.min(late_sound);
        let mut next = || -> Result<Option<(f64, Packet)>, String> {
            loop {
                if let Some(due) = held.pop_front_if(|p: &mut (f64, Packet)| p.0 <= far) {
                    return Ok(Some(due));
                }
                let Some(packet) = read()? else {
                    far = f64::MAX;
                    return Ok(held.pop_front());
                };
                let (base, wait) = if packet.track_id == id { (Some(clock), late) } else { (sound_clock, late_sound) };
                let t = base.map_or(0., |b| b.calc_time_saturating(packet.pts).as_secs_f64()) + wait;
                if gap > 0. && later == Some(packet.track_id) {
                    // (The other one has ended.)
                    if t - gap > far + 2. {
                        far = f64::MAX;
                    }
                    held.push_back((t, packet));
                    continue;
                }
                if sound.is_none_or(|s| [id, s].contains(&packet.track_id)) {
                    far = far.max(t);
                }
                return Ok(Some((t, packet)));
            }
        };
        while let Some((t, packet)) = next()? {
            if packet.track_id == id {
                keyed = keyed || is_key(&packet.data, length);
                if !keyed {
                    continue;
                }
                for (t, frame) in pictures.take(units(&packet.data, length), t)? {
                    if !show(&mut pictures, Some(frame), t, &mut sounds)? {
                        return Ok(());
                    }
                }
            } else if let Some((aid, _, dec)) = audio.as_mut() {
                if packet.track_id != *aid {
                    continue;
                }
                for (t, frame) in pictures.alone(t, &times)? {
                    if !show(&mut pictures, Some(frame), t, &mut sounds)? {
                        return Ok(());
                    }
                }
                if sounds.is_alone(&times) && !show(&mut pictures, None, start, &mut sounds)? {
                    return Ok(());
                }
                if t < start {
                    continue;
                }
                if let Ok(buf) = dec.decode(&packet) {
                    let mut samples = vec![0i16; buf.samples_interleaved()];
                    buf.copy_to_slice_interleaved(&mut samples);
                    sounds.add(
                        t,
                        Audio {
                            samples,
                            rate: buf.spec().rate(),
                            channels: buf.spec().channels().count() as u16,
                        },
                    );
                }
            }
        }
        for (t, frame) in pictures.end()? {
            if !show(&mut pictures, Some(frame), t, &mut sounds)? {
                return Ok(());
            }
        }
        if pictures.decoded == 0 {
            return Err("No decodable frames".into());
        }
        if count == 0 {
            let last = before.ok_or("Past the end of the video")?;
            if !emit(start, convert(&last, Yuv::new(matrix, full, last.height as u32), marks.turn, shape)?) {
                return Ok(());
            }
        }
        for (t, block) in sounds {
            if !emit(t, Output::Sound(block)) {
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) mod tests {
        use super::*;
        use crate::testvideos::*;

        /// A still screen gets a picture every half second. Close to the end, the last one is shown.
        #[test]
        fn last_picture_lasts_to_the_end() {
            let file = std::env::temp_dir().join(format!("sharecrab-last-{}.mp4", crate::naming::random_u64()));
            crate::rec_native::encode_still(&image::RgbaImage::from_pixel(640, 360, image::Rgba([30, 200, 20, 255])), &file, 3.0, 30, 4000).unwrap();
            // (With all of the graphics card's encoders busy, Windows' own writes a kind of MP4 that only
            // Windows' decoder reads here.)
            let ours = std::fs::read(&file).unwrap().windows(4).any(|b| b == b"avc1");
            for windows in [false, true].into_iter().filter(|w| *w || ours) {
                let mut times = Vec::new();
                let emit = |t, out| {
                    if matches!(out, Output::Picture { .. }) {
                        times.push(t);
                    }
                    true
                };
                let done = if windows { crate::rec_native::mf::play_for(&View::default(), &file, 2.9, emit) } else { play_here(&file, 2.9, u32::MAX, emit) };
                assert_eq!((done, times), (Ok(()), vec![2.9]), "with Windows' decoder: {windows}");
            }
            let _ = std::fs::remove_file(&file);
        }

        /// Windows plays large H.264: the same pictures at the same times as the decoder here.
        #[test]
        #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
        fn large_video_looks_the_same() {
            use crate::rec_native::mf;
            let file = std::env::temp_dir().join(format!("sharecrab-large-{}.mp4", crate::naming::random_u64()));
            let (w, h) = (1920u32, 1080u32);
            {
                let _s = mf::Session::start().unwrap();
                let wr = mf::Writer::new(&file, w, h, 30, 20_000, 0).unwrap();
                for i in 0..30i64 {
                    let px: Vec<u8> = (0..w * h).flat_map(|p| [(i * 8) as u8, (p % w / 8) as u8, 60, 255]).collect();
                    wr.write(&px, i * 333_333, 333_333).unwrap();
                }
                wr.finish().unwrap();
            }
            assert_eq!(play_here(&file, 0., LARGE, |_, _| true), Err(TOO_LARGE.into()));
            for start in [0., 0.5] {
                let (mut here, mut windows) = (Vec::new(), Vec::new());
                let keep = |all: &mut Vec<_>, t, out| {
                    if let Output::Picture { width, height, bgra, .. } = out {
                        assert_eq!((width, height), (w, h));
                        all.push((t, bgra.chunks_exact(4).step_by(9973).map(|p| [p[0], p[1], p[2]]).collect::<Vec<_>>()));
                    }
                    true
                };
                play_here(&file, start, u32::MAX, |t, out| keep(&mut here, t, out)).unwrap();
                play(&file, start, |t, out| keep(&mut windows, t, out)).unwrap();
                assert!(here.len() >= 14 && here.len() == windows.len(), "{} {}", here.len(), windows.len());
                for ((t, a), (u, b)) in here.iter().zip(&windows) {
                    assert!((t - u).abs() < 0.002, "{t} {u}");
                    let off = a.iter().zip(b).flat_map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c]))).max();
                    assert!(off < Some(8), "{off:?} at {t}");
                }
            }
            let _ = std::fs::remove_file(&file);
        }

        /// A picture on the graphics card as B,G,R,X, with the colours its shader is told to use.
        #[cfg(windows)]
        pub(crate) fn from_card(p: &gpui::D3D11Surface) -> (u32, Vec<u8>) {
            use windows::Win32::Graphics::Direct3D11::*;
            unsafe {
                let tex = p.texture().unwrap();
                let device = tex.GetDevice().unwrap();
                let mut d = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut d);
                let desc = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..d };
                let mut copy = None;
                device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
                let (copy, ctx) = (copy.unwrap(), device.GetImmediateContext().unwrap());
                ctx.CopyResource(&copy, &tex);
                let mut at = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut at)).unwrap();
                let (pitch, rows) = (at.RowPitch as usize, d.Height as usize);
                let data = std::slice::from_raw_parts(at.pData as *const u8, pitch * rows * 3 / 2);
                let area = p.visible();
                let [x0, y0, w, h] = [area.origin.x.0, area.origin.y.0, area.size.width.0, area.size.height.0].map(|v| v as usize);
                let mut out = Vec::new();
                for (y, x) in (y0..y0 + h).flat_map(|y| (x0..x0 + w).map(move |x| (y, x))) {
                    let c = pitch * (rows + y / 2) + x / 2 * 2;
                    let yuv = [data[y * pitch + x], data[c], data[c + 1]].map(|v| v as f32 / 255.);
                    let [r, g, b] = p.color_matrix().map(|m| ((m[0] * yuv[0] + m[1] * yuv[1] + m[2] * yuv[2] + m[3]) * 255.).round() as u8);
                    out.extend([b, g, r, 255]);
                }
                ctx.Unmap(&copy, 0);
                (w as u32, out)
            }
        }

        /// Every way a video is read shows the colours the file means: small and large pictures,
        /// each colour standard, limited and full range.
        #[test]
        fn colours_the_file_means() {
            use crate::rec_native::mf;
            let _s = mf::Session::start().unwrap();
            let colours = [[255u8, 0, 0], [0, 255, 0], [0, 120, 212], [200, 80, 60], [128, 128, 128], [255, 255, 255], [0, 0, 0], [240, 220, 30]];
            let (hd, sd) = ((0.2126, 0.0722), (0.299, 0.114));
            let file = std::env::temp_dir().join(format!("sharecrab-tags-{}.mp4", crate::naming::random_u64()));
            let mut wrong = Vec::new();
            let view = View { card: mf::shared_device(), ..Default::default() };
            for (w, h) in [(320u32, 240u32), (1024, 576), (1024, 592), (1280, 720)] {
                // (A file that doesn't say: the old standard up to 576 rows, as players take it.)
                for (matrix, k) in [(1, hd), (6, sd), (2, if h <= 576 { sd } else { hd })] {
                    for full in [false, true] {
                        exact_video(&file, w, h, &colours, matrix, k, full);
                        let mut check = |how: &str, width: u32, px: &[u8], bgr: bool| {
                            let off = |i: usize| {
                                let at = ((h / 2 * width + width * i as u32 / 8 + width / 16) * 4) as usize;
                                let p = &px[at..at + 3];
                                (0..3).map(|c| p[if bgr { 2 - c } else { c }].abs_diff(colours[i][c])).max().unwrap()
                            };
                            let worst = (0..8).map(off).max().unwrap();
                            println!("{w}x{h} matrix {matrix} full {full}: {how} is off by {worst}");
                            if worst > 3 {
                                wrong.push(format!("{w}x{h} matrix {matrix} full {full}: {how} {worst}"));
                            }
                        };
                        let mut one = |how: &str, out| {
                            let (width, bgra) = match out {
                                Output::Picture { width, bgra, .. } => (width, bgra),
                                #[cfg(windows)]
                                Output::Card(p) => from_card(&p),
                                _ => return true,
                            };
                            check(how, width, &bgra, true);
                            false
                        };
                        play_here(&file, 0., u32::MAX, |_, out| one("the decoder here", out)).unwrap();
                        mf::play_for(&View::default(), &file, 0., |_, out| one("Windows", out)).unwrap();
                        mf::play_for(&view, &file, 0., |_, out| {
                            assert!(cfg!(target_os = "linux") || !matches!(out, Output::Picture { .. }), "not kept on the graphics card");
                            one("Windows on the window's graphics card", out)
                        })
                        .unwrap();
                        mf::play_soft(&file, |_, out| one("Windows without the graphics card", out)).unwrap();
                        mf::decode_from(&file, 0, |px, width, _, _| {
                            check("Windows for tools", width, &px, false);
                            false
                        })
                        .unwrap();
                    }
                }
            }
            let _ = std::fs::remove_file(&file);
            assert!(wrong.is_empty(), "{wrong:#?}");
        }

        /// The size and the largest difference to a colour.
        fn off(out: &Output, colour: [u8; 3]) -> Option<((u32, u32), u8)> {
            let (w, px) = match out {
                Output::Picture { width, bgra, .. } => (*width, bgra.clone()),
                #[cfg(windows)]
                Output::Card(p) => from_card(p),
                _ => return None,
            };
            let worst = px.chunks_exact(4).flat_map(|p| (0..3).map(|c| p[2 - c].abs_diff(colour[c]))).max()?;
            Some(((w, px.len() as u32 / 4 / w), worst))
        }

        /// Videos that phones store turned are upright wherever they're shown and in all that is
        /// made of them, once.
        #[test]
        #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
        fn turned_videos_are_upright() {
            use crate::{convert, icons::Room, rec_native::mf, vidtools};
            let _s = mf::Session::start().unwrap();
            let colours = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];
            // Played here, and by Windows.
            // (The larger one has rows that aren't shown.)
            for (w, h, hidden) in [(480, 272, 0), (1280, 728, 4)] {
                for turn in 0..4u8 {
                    let file = temp("turned");
                    exact_pictures(&file, w, h + 2 * hidden, Kind { hidden, ..PLAIN }, &[Look { colours: &colours, ..HD }; 12]);
                    mark(&file, turn);
                    let size = crate::gpu::turned_size((w, h), turn);
                    // Red, green and blue, from the side that was stored on the left, up to the edges.
                    let check = |what: &str, bgra: &[u8], (pw, ph): (u32, u32), of: (u32, u32)| {
                        assert!((pw as f64 / ph as f64 - of.0 as f64 / of.1 as f64).abs() < 0.02, "{what} {turn}: {pw} x {ph}");
                        for n in 0..3 {
                            let along = |side: u32, back: bool| side * if back { 5 - 2 * n } else { 1 + 2 * n } / 6;
                            for part in [0, 1, 2] {
                                let across = |side: u32| 1 + (side - 3) * part / 2;
                                let (x, y) = if turn % 2 == 0 { (along(pw, turn == 2), across(ph)) } else { (across(pw), along(ph, turn == 3)) };
                                let p = &bgra[((y * pw + x) * 4) as usize..][..3];
                                assert!((0..3).all(|c| p[2 - c].abs_diff(colours[n as usize][c]) < 25), "{what} {turn}: {p:?} at {x}, {y}");
                            }
                        }
                    };
                    let shown = |what: &str, file: &Path, view: &View, of: (u32, u32), windows: bool| {
                        let mut seen = 0;
                        let each = |_, out| {
                            match out {
                                Output::Picture { width, height, bgra, whole } => {
                                    assert_eq!(whole, of, "{what} {turn}");
                                    check(what, &bgra, (width, height), of);
                                    seen += 1;
                                }
                                #[cfg(windows)]
                                Output::Card(p) => {
                                    assert!(turn == 0, "{what} {turn}: left on the card");
                                    let (w, px) = from_card(&p);
                                    check(what, &px, (w, px.len() as u32 / 4 / w), of);
                                    seen += 1;
                                }
                                _ => {}
                            }
                            true
                        };
                        if windows { mf::play_for(view, file, 0., each) } else { play_for(view, file, 0., each) }.unwrap();
                        assert!(seen >= 10, "{what} {turn}: {seen} pictures");
                    };
                    shown("played", &file, &View::default(), size, false);
                    shown("played by Windows", &file, &View::default(), size, true);
                    shown("made smaller", &file, &View::new(None, Room::of(200., 200.)), size, true);
                    shown("on the card", &file, &View::new(mf::shared_device().and_then(crate::os::card::shared), Room::default()), size, true);
                    mf::play_soft(&file, |_, out| {
                        if let Output::Picture { width, height, bgra, .. } = out {
                            assert_eq!((width, height), size);
                            check("without a card", &bgra, size, size);
                        }
                        true
                    })
                    .unwrap();

                    // All that is made of it, with no mark but where it's copied as it is.
                    let made = |ext: &str| file.with_extension(format!("made.{ext}"));
                    let to = made("mp4");
                    vidtools::trim(&file, &to, 0., 0.).unwrap();
                    shown("trimmed", &to, &View::default(), size, false);
                    assert_eq!(crate::marks::of(&to).turn, turn, "other players need the mark");
                    let narrow = size.0 / 4 * 2;
                    for (format, ext) in [(convert::Format::H264, "mp4"), (convert::Format::Vp9, "webm"), (convert::Format::Gif, "gif")] {
                        let to = made(ext);
                        convert::convert(&file, &to, &convert::Options { format, quality: 3, width: narrow, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None }, &Default::default()).unwrap();
                        if ext == "gif" {
                            let mut img = image::open(&to).unwrap().into_rgba8();
                            img.pixels_mut().for_each(|p| p.0.swap(0, 2));
                            assert_eq!(img.width(), narrow);
                            check("gif", &img, img.dimensions(), size);
                        } else {
                            assert_eq!(crate::marks::of(&to).turn, 0);
                            shown(ext, &to, &View::default(), (narrow, (narrow * size.1 / size.0) & !1), false);
                        }
                        let _ = std::fs::remove_file(&to);
                    }
                    // H.265 has rows that aren't shown, which Windows doesn't say at first.
                    if mf::H265.name().is_some() {
                        let (from, to) = (temp("stored"), made("mp4"));
                        std::fs::copy(&file, &from).unwrap();
                        mark(&from, 0);
                        convert::convert(&from, &to, &convert::Options { format: convert::Format::H265, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None }, &Default::default()).unwrap();
                        std::fs::remove_file(&from).unwrap();
                        mark(&to, turn);
                        shown("H.265", &to, &View::default(), size, true);
                        shown("H.265 made smaller", &to, &View::new(None, Room::of(200., 200.)), size, true);
                    }
                    // The third that is red, and a part of its other side.
                    let third = size.0.max(size.1) / 3 & !1;
                    let crop = match turn { 0 => (0, 16, third, 200), 1 => (16, 0, 200, third), 2 => (size.0 - third, 16, third, 200), _ => (16, size.1 - third, 200, third) };
                    let of = |v: u32, all: u32| v as f32 / all as f32;
                    let part = [of(crop.0, size.0), of(crop.1, size.1), of(crop.0 + crop.2, size.0), of(crop.1 + crop.3, size.1)];
                    for ext in ["mp4", "gif"] {
                        let to = vidtools::export(&file, if ext == "gif" { crate::convert::Format::Gif } else { crate::convert::Format::H264 }, false, &mf::Edit { crop: Some(part), parts: vec![(0, 3_000_000, 0)], ..Default::default() }).unwrap();
                        let px = if ext == "gif" { Some(image::open(&to).unwrap().into_rgba8()) } else { crate::rec_native::last_frame(&to) }.unwrap();
                        assert_eq!((px.dimensions(), crate::marks::of(&to).turn), ((crop.2, crop.3), 0));
                        assert!([(10, 10), (crop.2 - 10, crop.3 - 10)].iter().all(|&(x, y)| (0..3).all(|c| px.get_pixel(x, y)[c].abs_diff(colours[0][c]) < 25)), "crop {ext} {turn}");
                        std::fs::remove_file(&to).unwrap();
                    }
                    let _ = std::fs::remove_file(made("mp4"));
                    std::fs::remove_file(&file).unwrap();
                }
            }
        }

        /// Columns on the left and rows at the top can be stored and not shown. They stay out of the
        /// player without a card and out of what is made of the video.
        #[test]
        #[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
        fn hidden_columns_and_rows_are_left_out() {
            use crate::{convert, rec_native::mf};
            let _s = mf::Session::start().unwrap();
            let colours = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];
            let file = temp("shifted");
            exact_pictures(&file, 640, 368, Kind { before: 4, ..PLAIN }, &[Look { colours: &colours, ..HD }; 12]);
            // The first colour up to the left edge, the last one up to the right edge, top and bottom.
            let check = |what: &str, bgra: &[u8], size: (u32, u32)| {
                assert_eq!(size, (632, 360), "{what}");
                for (x, n) in [(1, 0), (size.0 - 2, 2)] {
                    for y in [1, size.1 - 2] {
                        let p = &bgra[((y * size.0 + x) * 4) as usize..][..3];
                        assert!((0..3).all(|c| p[2 - c].abs_diff(colours[n][c]) < 25), "{what}: {p:?} at {x}, {y}");
                    }
                }
            };
            let without_a_card = |what: &str, file: &Path| {
                let mut seen = 0;
                mf::play_soft(file, |_, out| {
                    if let Output::Picture { width, height, bgra, .. } = out {
                        check(what, &bgra, (width, height));
                        seen += 1;
                    }
                    true
                })
                .unwrap();
                assert!(seen > 0, "{what}: no picture");
            };
            without_a_card("played", &file);
            for (format, ext) in [(convert::Format::H264, "mp4"), (convert::Format::Vp9, "webm"), (convert::Format::Gif, "gif")] {
                let to = file.with_extension(format!("made.{ext}"));
                convert::convert(&file, &to, &convert::Options { format, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None }, &Default::default()).unwrap();
                if ext == "gif" {
                    let mut img = image::open(&to).unwrap().into_rgba8();
                    img.pixels_mut().for_each(|p| p.0.swap(0, 2));
                    check(ext, &img, img.dimensions());
                } else {
                    without_a_card(ext, &to);
                }
                std::fs::remove_file(&to).unwrap();
            }
            std::fs::remove_file(&file).unwrap();
        }

        /// A graphics card that can't decode: the pictures come through memory.
        #[test]
        #[cfg(windows)]
        fn a_card_that_cannot_decode_is_left_out() {
            use crate::rec_native::mf;
            use windows::Win32::{Foundation::HMODULE, Graphics::Direct3D::D3D_DRIVER_TYPE_WARP, Graphics::Direct3D11::*};
            let _s = mf::Session::start().unwrap();
            let file = temp("warp");
            exact_pictures(&file, 1280, 720, PLAIN, &[HD; 3]);
            let mut view = View::default();
            unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut view.card), None, None) }.unwrap();
            let mut pictures = 0;
            let played = mf::play_for(&view, &file, 0., |_, out| {
                assert!(!matches!(out, Output::Card(_)));
                pictures += u32::from(matches!(out, Output::Picture { .. }));
                true
            });
            let _ = std::fs::remove_file(&file);
            assert_eq!((played, pictures), (Ok(()), 3));
        }

        /// The decoder alone doesn't deinterlace, so such a video goes through Windows' converter. That's
        /// only known at its first picture, and no sound is given before it: it would play twice.
        #[test]
        fn an_interlaced_video_starts_once() {
            use crate::rec_native::mf;
            let _s = mf::Session::start().unwrap();
            let file = temp("fields");
            exact_pictures(&file, 1280, 736, Kind { fields: true, sound: true, ..PLAIN }, &[HD; 12]);
            let view = View { card: mf::shared_device(), ..Default::default() };
            let (mut pictures, mut sounds) = (Vec::new(), Vec::new());
            let played = mf::play_for(&view, &file, 0., |t, out| {
                match &out {
                    #[cfg(windows)]
                    Output::Card(_) => panic!("not deinterlaced"),
                    Output::Sound(_) => sounds.push(t),
                    Output::Picture { .. } => pictures.push((t, off(&out, RED[0]).unwrap())),
                    _ => {}
                }
                true
            });
            let mut here = 0;
            let ours = play_here(&file, 0., u32::MAX, |_, out| {
                here += u32::from(off(&out, RED[0]).is_some_and(|o| o.1 <= 3));
                true
            });
            let _ = std::fs::remove_file(&file);
            assert_eq!((played, ours, here), (Ok(()), Ok(()), 12));
            assert!(pictures.len() >= 11 && pictures.iter().all(|(_, o)| o.1 <= 3), "{pictures:?}");
            assert!(pictures.windows(2).all(|p| p[1].0 > p[0].0), "{pictures:?}");
            assert!(sounds.len() > 5 && sounds.windows(2).all(|s| s[1] > s[0]), "{sounds:?}");
        }

        /// Without the graphics card's help much larger pictures are made half as large, or a quarter.
        #[cfg(target_os = "linux")]
        #[test]
        fn pictures_are_halved_for_a_small_window() {
            use crate::icons::Room;
            let file = temp("halves");
            exact_pictures(&file, 1280, 736, Kind { hidden: 4, ..PLAIN }, &[HD; 2]);
            for (room, size) in [((801., 700.), (1280, 728)), ((640., 700.), (640, 364)), ((200., 200.), (320, 182))] {
                let mut seen = 0;
                play_for(&View::new(None, Room::of(room.0, room.1)), &file, 0., |_, out| {
                    if let Output::Picture { whole, .. } = &out {
                        assert_eq!((*whole, off(&out, RED[0]).map(|o| (o.0, o.1 <= 3))), ((1280, 728), Some((size, true))));
                        seen += 1;
                    }
                    true
                })
                .unwrap();
                assert_eq!(seen, 2);
            }
            let _ = std::fs::remove_file(&file);
        }

        /// The graphics card makes pictures the size they're shown, also when that changes, and with
        /// rows that aren't shown. No edge gets another colour.
        #[test]
        #[cfg(windows)]
        fn pictures_come_as_large_as_the_window() {
            use crate::{icons::Room, rec_native::mf};
            let _s = mf::Session::start().unwrap();
            let file = temp("room");
            for hidden in [0, 4] {
                exact_pictures(&file, 1280, 736, Kind { hidden, ..PLAIN }, &[HD; 34]);
                let whole = (1280, 736 - 2 * hidden);
                let view = View::new(None, Room::of(801., 700.));
                let mut sizes = Vec::new();
                let (mut asked, mut short) = (std::time::Instant::now(), true);
                mf::play_for(&view, &file, 0., |_, out| {
                    if let Output::Picture { whole: says, .. } = &out {
                        let (size, worst) = off(&out, RED[0]).unwrap();
                        assert!(*says == whole && worst <= 3, "{says:?} {size:?} is off by {worst}");
                        sizes.push(size);
                        match sizes.len() {
                            8 => view.room.set(1111., 1000.),
                            // (Not for long enough.)
                            18 => {
                                asked = std::time::Instant::now();
                                view.room.set(500., 500.)
                            }
                            20 => {
                                // (On a busy computer it can be long enough.)
                                short = asked.elapsed().as_millis() < 200;
                                view.room.set(3000., 3000.)
                            }
                            _ => false,
                        };
                        std::thread::sleep(std::time::Duration::from_millis(40));
                    }
                    true
                })
                .unwrap();
                let fit = |w, h| Room::of(w, h).smaller(whole).unwrap();
                // (Two changes, which can cost two pictures each. One more on a busy computer.)
                assert!(sizes.len() >= if short { 30 } else { 28 }, "{sizes:?}");
                if !short {
                    sizes.retain(|s| *s != fit(500., 500.));
                }
                sizes.dedup();
                assert_eq!(sizes, [fit(801., 700.), fit(1111., 1000.), whole]);
            }
            let _ = std::fs::remove_file(&file);
        }

        /// A picture that was kept for the end of the video is read as it was made, also when the window
        /// has another size by then.
        #[test]
        #[cfg(windows)]
        fn a_kept_picture_keeps_its_size() {
            use crate::{icons::Room, rec_native::mf};
            let _s = mf::Session::start().unwrap();
            let file = temp("kept");
            exact_pictures(&file, 1280, 736, PLAIN, &[HD; 60]);
            let view = View::new(None, Room::of(400., 400.));
            let mut seen = Vec::new();
            mf::play_for(&view, &file, 1.99, |t, out| {
                seen.extend(off(&out, RED[0]));
                if t > 1.95 {
                    view.room.set(3000., 3000.);
                }
                true
            })
            .unwrap();
            assert_eq!(seen.len(), 1);
            assert!(seen[0].0 .0 <= 400 && seen[0].1 <= 3, "{seen:?}");
            let _ = std::fs::remove_file(&file);
        }

        /// What can't be decoded here goes to Windows, not grey pictures on the screen. One damaged
        /// picture later on is left out, and the others keep their times.
        #[test]
        fn damaged_pictures_are_not_shown() {
            let file = temp("damaged");
            let damage = |which: &dyn Fn(usize) -> bool, at: usize| {
                exact_pictures(&file, 320, 240, PLAIN, &[HD; 11]);
                let mut data = std::fs::read(&file).unwrap();
                let size = 300 * 384;
                let slices: Vec<usize> = (4..data.len() - 1).filter(|&i| data[i] == 0x65 && data[i + 1] == 0x88 && (size..size + 2000).contains(&(u32::from_be_bytes(data[i - 4..i].try_into().unwrap()) as usize))).collect();
                assert_eq!(slices.len(), 11);
                for (_, i) in slices.iter().enumerate().filter(|(n, _)| which(*n)) {
                    data[i + at..i + at + 9].fill(if at == 1 { 0 } else { 0xFF });
                }
                std::fs::write(&file, data).unwrap();
                let mut shown = Vec::new();
                let done = play_here(&file, 0., u32::MAX, |t, out| {
                    shown.extend(off(&out, RED[0]).map(|o| ((t * 30.).round() as u32, o.1 <= 3)));
                    true
                });
                (done, shown)
            };
            let (done, shown) = damage(&|_| true, 4);
            assert!(done.is_err() && shown.is_empty(), "{done:?} {shown:?}");
            let (done, shown) = damage(&|n| n == 8, 1);
            assert_eq!(done, Ok(()));
            assert_eq!(shown, (0..11).filter(|n| *n != 8).map(|n| (n, true)).collect::<Vec<_>>());
            let _ = std::fs::remove_file(&file);
        }

        /// Pictures that are lost in a damaged file take their times with them.
        #[test]
        fn lost_pictures_keep_no_time() {
            let file = temp("lost");
            // Each picture has a brightness of its own. The first ones come out after 16 others, and
            // damage before that would be for Windows.
            let greys: Vec<[[u8; 3]; 1]> = (0..24).map(|i| [[20 + i * 9; 3]]).collect();
            let looks: Vec<Look> = greys.iter().map(|g| Look { colours: g, ..HD }).collect();
            for (kind, h) in [(PLAIN, 240), (Kind { bits: 10, ..PLAIN }, 240), (Kind { fields: true, ..PLAIN }, 256)] {
                let parts = 1 + kind.fields as usize;
                for zeros in [true, false] {
                    exact_pictures(&file, 320, h, kind, &looks);
                    let mut data = std::fs::read(&file).unwrap();
                    let least = 320 * h as usize * 3 / 2 / parts;
                    let slices: Vec<(usize, usize)> = (4..data.len() - 1)
                        .map(|i| (i, u32::from_be_bytes(data[i - 4..i].try_into().unwrap()) as usize))
                        .filter(|&(i, n)| matches!(data[i], 0x61 | 0x65) && (least..least * 14 / 10).contains(&n))
                        .collect();
                    assert_eq!(slices.len(), 24 * parts);
                    // Whole packets are empty, or the last part of a picture can't be read.
                    for (i, n) in [20, 21].iter().flat_map(|p| &slices[if zeros { p * parts } else { p * parts + parts - 1 }..(p + 1) * parts]) {
                        let from = if zeros { i - 4 } else { i + 1 };
                        data[from..if zeros { i + n } else { i + 10 }].fill(0);
                    }
                    std::fs::write(&file, data).unwrap();
                    let mut shown = Vec::new();
                    play_here(&file, 0., u32::MAX, |t, out| {
                        if let Output::Picture { bgra, .. } = &out {
                            // Both of the first two rows are right.
                            let which = |row: usize| (f32::from(bgra[row * 320 * 4]) - 20.) / 9.;
                            assert!((which(0) - which(1)).abs() < 0.3, "{} {}", which(0), which(1));
                            shown.push(((t * 30.).round() as i32, which(0).round() as i32));
                        }
                        true
                    })
                    .unwrap_or_else(|e| panic!("{} {} {zeros}: {e}", kind.bits, kind.fields));
                    assert!(shown.len() >= 22, "{shown:?}");
                    assert!(shown.iter().all(|(time, picture)| time == picture || matches!(time, 20 | 21) && *picture < 22), "{} {} {zeros}: {shown:?}", kind.bits, kind.fields);
                }
            }
            let _ = std::fs::remove_file(&file);
        }

        /// Of pictures that are late three in four are left out, but never the last one.
        #[test]
        fn late_pictures_are_skipped() {
            use crate::rec_native::mf;
            let _s = mf::Session::start().unwrap();
            let file = temp("late");
            exact_pictures(&file, 320, 240, PLAIN, &[HD; 11]);
            for card in [None, mf::shared_device()] {
                let view = View { card, ..Default::default() };
                let shown = |now: f64| {
                    view.is_at(now);
                    let mut shown = Vec::new();
                    mf::play_for(&view, &file, 0., |t, out| {
                        shown.extend(off(&out, RED[0]).map(|_| (t * 30.).round() as u32));
                        true
                    })
                    .unwrap();
                    shown
                };
                assert_eq!(shown(0.), Vec::from_iter(0..11));
                assert_eq!(shown(99.), [3, 7, 10]);
            }
            let _ = std::fs::remove_file(&file);
        }

        /// Files with 10 bits a colour, which Windows can't read.
        #[test]
        fn ten_bit_video_plays() {
            let file = temp("deep");
            exact_pictures(&file, 320, 240, Kind { bits: 10, ..PLAIN }, &[HD; 5]);
            let mut seen = Vec::new();
            let played = play_for(&View::default(), &file, 0., |_, out| {
                seen.extend(off(&out, RED[0]));
                true
            });
            let _ = std::fs::remove_file(&file);
            assert_eq!(played, Ok(()));
            assert!(seen.len() == 5 && seen.iter().all(|s| s.0 == (320, 240) && s.1 <= 3), "{seen:?}");
        }

        #[test]
        fn what_a_file_says_first() {
            let whole = [1, 66, 0, 30, 0xFF, 0xE1, 0, 2, 0x67, 9, 1, 0, 1, 0x68];
            assert_eq!(config(&whole), Some((4, vec![&[0x67, 9][..], &[0x68]])));
            assert!((0..whole.len()).all(|n| config(&whole[..n]).is_none()));
            assert_eq!(config(&[0; 20]), None);
        }

        /// How many pictures and pieces of sound are given of a file, and how often it's said that nobody can
        /// decode its sound.
        fn given(file: &Path) -> [usize; 3] {
            let mut all = [0; 3];
            let done = play(file, 0., |_, out| {
                match out {
                    Output::Sound(_) => all[1] += 1,
                    Output::SilentTrack => all[2] += 1,
                    Output::Progress => {}
                    _ => all[0] += 1,
                }
                true
            });
            assert_eq!(done, Ok(()), "{}", file.display());
            all
        }

        /// Sound that the decoder here isn't for goes to the other reader. When that one fails, too, the video
        /// still plays, with one of its sound tracks if there is one.
        #[test]
        fn a_video_plays_whatever_its_sound_is() {
            let file = temp("sounds");
            exact_pictures(&file, 64, 64, Kind { sound: true, ..PLAIN }, &[HD; 30]);
            let unknown = |kind: u64, codec: &[u8], more: Vec<u8>| Track { head: [num(0x83, kind), el(0x86, codec), more].concat(), first: Vec::new(), packets: vec![(0, vec![7; 64])], keys: 1 };
            let mkv = file.with_extension("mkv");
            // (Other pictures come first in some files: only the decoder here looks for the ones it knows.)
            for other in [false, true] {
                for known in [2, 0] {
                    let mut tracks = stored(&file, &[]);
                    let sound = tracks.pop().unwrap();
                    if known == 0 {
                        tracks.push(unknown(2, b"A_TRUEHD", el(0xE1, &[real(0xB5, 48_000.), num(0x9F, 6)].concat())));
                    } else {
                        tracks.extend((0..known).map(|_| Track { head: sound.head.clone(), first: Vec::new(), packets: sound.packets.clone(), keys: 1 }));
                    }
                    if other {
                        tracks.insert(0, unknown(1, b"V_REAL/RV40", el(0xE0, &[num(0xB0, 64), num(0xBA, 64)].concat())));
                    }
                    mkv_with(&mkv, &tracks, 1000., true);
                    let [pictures, sounds, silent] = given(&mkv);
                    assert_eq!((pictures, sounds > 0, silent), (30, known > 0, usize::from(known == 0)), "{other} {known}");
                }
            }
            [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }

        /// Sound goes on after the last picture, and while one stays for long, also from the middle on.
        #[test]
        fn sound_goes_on_without_new_pictures() {
            let _s = crate::rec_native::mf::Session::start().unwrap();
            let file = temp("alone");
            let mkv = file.with_extension("mkv");
            // (Which pictures come later, and how much: ms.)
            for (late, after) in [(30, None), (30, Some(5_000)), (30, Some(14_000)), (0, Some(14_000))] {
                exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
                let mut tracks = stored(&file, &[]);
                tracks[0].packets.truncate(if after.is_some() { 60 } else { 30 });
                tracks[0].packets.iter_mut().skip(late).for_each(|p| p.0 += after.unwrap_or(0));
                tracks[0].keys = 60;
                mkv_with(&mkv, &tracks, 20_000., true);
                crate::rec_native::mf::remux(&mkv, &file, 0, 0).unwrap();
                for (path, here, start) in [&mkv, &file].into_iter().flat_map(|f| [(f, true, 0.), (f, true, 3.), (f, false, 0.), (f, false, 3.)]) {
                    // (Windows' decoder keeps the last pictures of an MKV until the file ends, and in a copy made there
                    // the first picture is shown from the beginning.)
                    if cfg!(windows) && if late > 0 { !here && path == &mkv } else { path == &file } {
                        continue;
                    }
                    let what = format!("{} {late} {after:?} {here} {start}", path.display());
                    let (mut pictures, mut end, mut early) = (Vec::new(), None::<f64>, None);
                    let each = |t: f64, out: Output| {
                        match out {
                            Output::Sound(a) => {
                                assert!(end.is_none_or(|end| (t - end).abs() < 0.05), "{what}: {end:?} {t}");
                                // A paused player shows the picture that is on the screen, and only then plays.
                                assert!(start == 0. || late == 0 || !pictures.is_empty(), "{what}: sound first, at {t}");
                                end = Some(t + a.samples.len() as f64 / f64::from(a.channels) / f64::from(a.rate));
                                if t > start + 1.5 {
                                    early.get_or_insert(pictures.len());
                                }
                            }
                            Output::SilentTrack | Output::Progress => {}
                            _ => pictures.push(t),
                        }
                        true
                    };
                    if here { play_here(path, start, LARGE, each) } else { crate::rec_native::mf::play_for(&View::default(), path, start, each) }.unwrap();
                    assert!((end.unwrap() - 20.).abs() < 0.1, "{what}: {end:?}");
                    let first = if start > 0. { late.min(1) } else { late };
                    assert_eq!(pictures.len(), first + if late == 0 { 60 } else if after.is_some() { 30 } else { 0 }, "{what}: {pictures:?}");
                    let begins = if late == 0 { 14. } else { start };
                    assert!((pictures[0] - begins).abs() < 0.05, "{what}: {pictures:?}");
                    // None of them waits until the sound is over.
                    assert_eq!(early, Some(first), "{what}");
                }
            }
            [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }

        /// The pictures or the sound of an MP4 can begin later than its start: both readers play them at the same
        /// times, wherever playing begins.
        #[cfg(target_os = "linux")]
        #[test]
        fn a_track_that_waits_plays_in_step() {
            let file = temp("waits");
            let mkv = file.with_extension("mkv");
            for (later, by, starts) in [(0, 14_000, [0., 3., 15.]), (1, 5_000, [0., 3., 8.])] {
                exact_pictures(&file, 64, 64, Kind { sound: true, starts: 30, ..PLAIN }, &[HD; 300]);
                let mut tracks = stored(&file, &[]);
                tracks[0].keys = 30;
                tracks[later].packets.iter_mut().for_each(|p| p.0 += by);
                mkv_with(&mkv, &tracks, 24_000., true);
                crate::rec_native::mf::remux(&mkv, &file, 0, 0).unwrap();
                for start in starts {
                    // (When the first and the last picture come, and where the sound begins and ends.)
                    let [here, other] = [true, false].map(|here| {
                        let (mut pictures, mut heard) = (Vec::new(), Vec::new());
                        let each = |t: f64, out: Output| {
                            match out {
                                Output::Sound(a) => heard.extend([t, t + a.long()]),
                                Output::SilentTrack | Output::Progress => {}
                                _ => {
                                    // (None comes long before its sound, which ends at 10 s then.)
                                    assert!(later == 1 || start > 10. || *heard.last().unwrap() > t.min(9.9) - 1.5, "{start} {t}: {:?}", heard.last());
                                    pictures.push(t);
                                }
                            }
                            true
                        };
                        if here { play_here(&file, start, u32::MAX, each) } else { crate::rec_native::mf::play_for(&View::default(), &file, start, each) }.unwrap();
                        [pictures.first(), pictures.last(), heard.first(), heard.last()].map(|t| t.copied().unwrap_or(-1.))
                    });
                    assert!(here.iter().zip(other).all(|(a, b)| (a - b).abs() < 0.06), "{later} {start}: {here:?} {other:?}");
                }
            }
            [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }

        /// The sound before a late first picture is given once, also when another way must make the pictures.
        #[cfg(windows)]
        #[test]
        fn sound_is_given_once_when_another_way_starts_over() {
            let file = temp("over");
            exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
            let mut tracks = stored(&file, &[]);
            tracks[0].packets.truncate(60);
            tracks[0].packets.iter_mut().for_each(|p| p.0 += 14_000);
            tracks[0].keys = 60;
            // (Its first picture is damaged: only Windows' decoder goes on after that.)
            tracks[0].packets[0].1 = [&9u32.to_be_bytes()[..], &[0x65; 9]].concat();
            let mkv = file.with_extension("mkv");
            mkv_with(&mkv, &tracks, 20_000., true);
            let (mut end, mut pictures) = (0., 0);
            play_for(&View::default(), &mkv, 0., |t, out| {
                if let Output::Sound(a) = out {
                    assert!((t - end).abs() < 0.05, "{end} {t}");
                    end = t + a.long();
                } else {
                    pictures += usize::from(!matches!(out, Output::Progress));
                }
                true
            })
            .unwrap();
            assert!((end - 20.).abs() < 0.1 && pictures > 50, "{end} {pictures}");
            [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }

        /// A trim and a conversion end, though Windows' writer waits for the track that is behind: here none comes
        /// any more, or not for long.
        #[test]
        #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
        fn a_track_that_ends_early_stops_nothing() {
            let _s = crate::rec_native::mf::Session::start().unwrap();
            let file = temp("behind");
            exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
            // (How many pictures, how much later the ones after the first second are, and how long the sound is: ms.
            // And by how many bytes each picture is larger: more than what is kept for a track that is behind.)
            for (n, (many, later, sound, more)) in [(30, 0, 20_000, 0), (60, 14_000, 20_000, 0), (600, 0, 1000, 0), (600, 0, 1000, 250_000)].into_iter().enumerate() {
                let mkv = file.with_extension(format!("{n}.mkv"));
                let mut tracks = stored(&file, &[]);
                tracks[0].packets.truncate(many);
                tracks[0].packets.iter_mut().skip(30).for_each(|p| p.0 += later);
                tracks[0].keys = 60;
                tracks[1].packets.retain(|p| p.0 < sound);
                if more > 0 {
                    // (Filler data, which decoders pass over.)
                    let filler = [&u32::to_be_bytes(more + 2)[..], &[12], &vec![0xFF; more as usize], &[0x80]].concat();
                    tracks[0].packets.iter_mut().for_each(|p| p.1.extend(&filler));
                }
                let ends: Vec<i64> = tracks.iter().map(|t| t.packets.last().unwrap().0).collect();
                mkv_with(&mkv, &tracks, 20_000., true);
                for copied in [true, false] {
                    let (from, to, (tell, told)) = (mkv.clone(), temp("behind-made"), std::sync::mpsc::channel());
                    let made = to.clone();
                    std::thread::spawn(move || {
                        let o = crate::convert::Options { format: crate::convert::Format::USUAL, quality: 1, width: 0, start: 0., end: 0., fps: 30., sound: true, ffmpeg: None };
                        let _ = tell.send(if copied { crate::vidtools::trim(&from, &to, 0., 0.) } else { crate::convert::convert(&from, &to, &o, &Default::default()) });
                    });
                    let what = format!("{many} {later} {sound} {more} copied {copied}");
                    told.recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_else(|_| panic!("{what}: it stands still")).unwrap();
                    for (track, end) in stored(&made, &[]).iter().zip(&ends) {
                        let last = track.packets.last().unwrap().0;
                        assert!((last - end).abs() < 100, "{what}: {last} for {end}");
                    }
                    assert_eq!(stored(&made, &[])[0].packets.len(), many, "{what}");
                    std::fs::remove_file(made).unwrap();
                }
                std::fs::remove_file(mkv).unwrap();
            }
            std::fs::remove_file(file).unwrap();
        }

        /// The first picture can come long after the first sound: all of that is kept. Where both come late, as in a
        /// piece of a longer video, what is made begins with them.
        #[test]
        #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
        fn what_is_made_begins_with_the_first_sound() {
            let _s = crate::rec_native::mf::Session::start().unwrap();
            let file = temp("begins");
            exact_pictures(&file, 64, 64, Kind { sound: true, starts: 60, ..PLAIN }, &[HD; 600]);
            for later in [0, 14_000] {
                let mkv = file.with_extension(format!("{later}.mkv"));
                let mut tracks = stored(&file, &[]);
                tracks[0].packets.truncate(60);
                tracks[0].packets.iter_mut().for_each(|p| p.0 += 14_000);
                tracks[1].packets.iter_mut().for_each(|p| p.0 += later);
                let ends = tracks[1].packets.last().unwrap().0;
                mkv_with(&mkv, &tracks, 20_000. + later as f64, true);
                for copied in [true, false] {
                    let made = temp("begins-made");
                    let start = if copied { 2. } else { 0. };
                    let o = crate::convert::Options { format: crate::convert::Format::USUAL, quality: 1, width: 0, start: 0., end: 0., fps: 30., sound: true, ffmpeg: None };
                    if copied { crate::vidtools::trim(&mkv, &made, start, 0.) } else { crate::convert::convert(&mkv, &made, &o, &Default::default()) }.unwrap();
                    let (all, begin) = (stored(&made, &[]), later.max((start * 1000.) as i64));
                    let sound = &all[1].packets;
                    let (first, last) = (sound[0].0, sound.last().unwrap().0);
                    assert!(first < 100 && (last - (ends - begin)).abs() < 150, "{later} copied {copied}: {first} to {last}, {ends} in the source");
                    assert_eq!(all[0].packets.len(), 60);
                    std::fs::remove_file(made).unwrap();
                }
                std::fs::remove_file(mkv).unwrap();
            }
            std::fs::remove_file(file).unwrap();
        }

        #[test]
        fn key_pictures_are_found() {
            assert!(is_key(&[0, 0, 0, 2, 9, 16, 0, 0, 0, 2, 101, 184], 4));
            assert!(!is_key(&[0, 0, 0, 2, 9, 48, 0, 0, 0, 2, 97, 224], 4));
            // Cut short.
            assert!(!is_key(&[255, 255, 255, 255, 9], 4) && !is_key(&[0, 0], 4));
        }

        #[test]
        #[ignore = "requires local test clips as documented in README.md"]
        fn avc_b_frames_and_audio_in_display_order() {
            for ext in ["mp4", "mkv"] {
                let path = format!("tests/media/b-frames.{ext}");
                let mut pts = Vec::new();
                let mut samples = 0;
                play_for(&View::default(), Path::new(&path), 0., |time, output| {
                    match output {
                        Output::Picture { width, height, bgra, .. } => {
                            assert_eq!((width, height), (160, 96));
                            assert_eq!(bgra.len(), 160 * 96 * 4);
                            assert!(bgra.chunks_exact(4).all(|p| p[3] == 255));
                            pts.push(time);
                        }
                        Output::Sound(block) => {
                            assert_eq!(block.rate, 48000);
                            assert_eq!(block.channels, 1);
                            samples += block.samples.len();
                        }
                        _ => {}
                    }
                    true
                })
                .unwrap();
                assert_eq!(pts.len(), 24);
                assert!(pts.windows(2).all(|p| p[1] > p[0]));
                assert!(samples >= 46000);
            }
        }

        #[test]
        #[ignore = "requires local test clips as documented in README.md"]
        fn cancel_during_seek() {
            let mut calls = 0;
            play_for(&View::default(), Path::new("tests/media/b-frames.mp4"), 0.7, |_, out| {
                if matches!(out, Output::Progress) {
                    calls += 1;
                    return false;
                }
                true
            })
            .unwrap();
            assert_eq!(calls, 1);
        }
    }
}
