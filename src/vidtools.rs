//! Video and GIF tools: trim a video (copied as it is, nothing encoded again), a video to a GIF,
//! a sheet of pictures from a video, and trim a GIF. Everything through Windows' own video
//! system and Sharecrab's own GIF writer; no ffmpeg.

use crate::mf::{self, has_room};
use crate::playback;
use crate::convert::Format;
use crate::movie::{twice, Fault};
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

/// Keep `start`..`end` seconds of a video (0 = to the end).
/// (The new file is of the kind that `part_ext` says.)
pub fn trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let said = |length: f64| format!("Copied without encoding again: no quality lost, sound kept. It's {length:.1} s long and starts at the key picture at or just before {start:.1} s.");
    if part_ext(from) != "mp4" {
        let all = crate::matroska::length(from).unwrap_or(0.).max(0.001);
        has_room(from, to, (if end > start { end.min(all) } else { all } - start) / all, None)?;
        return crate::matroska::copy(from, to, start, end).map(|(length, all)| {
            let rest = if all { "" } else { " The file breaks off or is damaged there: what comes after isn't in the new one." };
            said(length) + rest
        });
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
/// comes first, also when it's older. Their pixels are solid, with blue first. Tells how long they all
/// take: the last one can stand still.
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
    let mut take = |video: &mf::Stills, picture: Option<std::rc::Rc<mf::Still>>, t: i64| {
        // The first picture at or after each due time, on a fixed grid so nothing drifts. One that comes later
        // has the early one before it: that is what's on screen at the due time.
        let on_screen = early.take().filter(|_| next + 10_000 < t).map(|p| (p, next));
        for (picture, t) in on_screen.into_iter().chain(picture.map(|p| (p, t))) {
            if t + 10_000 < next {
                early = Some(picture);
                continue;
            }
            next = due_after(next, t.saturating_add(10_000), step);
            // (Only a picture that is used gets its colours.)
            let (w, h, px) = match video.picture(&picture) {
                Ok(made) => made,
                Err(e) => {
                    err = Some(e);
                    return false;
                }
            };
            let (width_all, height_all) = *all.get_or_insert((w, h));
            let img = crate::gpu::fit(px, (w, h), (width_all, height_all)).ok().and_then(|px| RgbaImage::from_raw(width_all, height_all, px));
            let Some(mut img) = img else { continue };
            if let Some((x, y, cw, ch)) = crate::videoedit::crop_pixels(crop, width_all, height_all) {
                img = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
            }
            let (w, h) = img.dimensions();
            let img = if width > 0 && w > width {
                crate::shrink::resize(&img, width, ((h as u64 * width as u64) / w as u64).max(1) as u32, image::imageops::FilterType::Lanczos3)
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
    let mut video = mf::Stills::open(from, false, &Default::default())?;
    if begin > 0 {
        video.jump(begin)?;
    }
    while on {
        let Some((picture, t)) = video.read()? else { break };
        read = t;
        // Times are rounded to 100 ns: a picture within 1 ms of an edge counts as on it.
        if look.stopped() || t > until || (secs > 0.0 && t + 10_000 >= until) {
            break;
        }
        for (picture, _, new) in shown.at(t, Some(std::rc::Rc::new(picture))) {
            on = on && take(&video, Some(picture), new);
        }
    }
    look.goes_on()?;
    // (Between the last picture and the end, that one stands still.)
    if read < begin && whole > 0 && whole <= begin {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    if on {
        for (picture, _, new) in shown.at(i64::MAX, None) {
            on = on && take(&video, Some(picture), new);
        }
        if on {
            take(&video, None, long);
        }
    }
    if let Some(e) = err {
        return Err(e);
    }
    let length = long - first.unwrap_or(0);
    // (Its length can be missing, or wrong.)
    Ok(if length > last { length } else { last + step })
}

/// A part of a video as a GIF (colours for the whole GIF, as recordings get).
pub fn to_gif(from: &Path, to: &Path, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    to_animation(from, to, Format::Gif, start, secs, fps, width, edit).map(|made| made + ".")
}

/// The same as a GIF, WebP or PNG.
#[allow(clippy::too_many_arguments)]
pub fn to_animation(from: &Path, to: &Path, format: Format, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    twice(&edit.look, |_| animation_once(from, to, format, start, secs, fps, width, edit).map_err(|why| Fault::at("making the pictures", why)))
}

#[allow(clippy::too_many_arguments)]
fn animation_once(from: &Path, to: &Path, format: Format, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let end = frames(from, start, secs, fps.clamp(1.0, format.most_rate()), width, &edit.look, edit.crop, &edit.parts, |img, t| {
        let r = match rec.as_mut() {
            Some(r) => r,
            None if format != Format::Gif => rec.insert(crate::gifrec::GifRecorder::for_exact(img.width(), img.height())?),
            None => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
        };
        r.push(&img, t)
    })?;
    let mut rec = rec.ok_or("no pictures in that part of the video")?;
    rec.look = edit.look.clone();
    let count = match format {
        Format::Gif => rec.finish(to, end, crate::gifrec::Style { dither: !edit.plain_colours, ..Default::default() })?,
        Format::WebP => rec.finish_exact(to, end, &Default::default())?,
        _ => rec.finish_apng(to, end)?,
    };
    Ok(format!("{count} picture{}, {:.1} s", crate::plaintext::s_of(count as usize), end as f64 / S))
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

/// Minutes, seconds and tenths.
fn clock(t: f64) -> String {
    let tenths = (t * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

#[test]
fn a_minute_has_sixty_seconds() {
    assert_eq!([0.0, 9.94, 59.96, 61.25, 600.0].map(clock), ["0:00.0", "0:09.9", "1:00.0", "1:01.3", "10:00.0"]);
}

/// A sheet of pictures from across a video, with their times.
pub fn sheet(from: &Path, to: &Path, cols: u32, rows: u32) -> Result<String, String> {
    let (cols, rows) = (cols.clamp(1, 10), rows.clamp(1, 10));
    let n = cols * rows;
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
        crate::cores::swap_red_blue(&mut p.bgra);
        // (All as large as the first.)
        let (w, h) = *size.get_or_insert((p.width, p.height));
        let img = RgbaImage::from_raw(w, h, crate::gpu::fit(p.bgra, (p.width, p.height), (w, h))?).ok_or("no pictures could be read")?;
        let wide = w.min(480);
        let high = ((h as u64 * wide as u64) / w as u64).max(1) as u32;
        shots.push((crate::shrink::resize(&img, wide, high, image::imageops::FilterType::Lanczos3), at));
    }
    let (w, h) = shots.first().map(|s| s.0.dimensions()).ok_or("no pictures could be read")?;
    let gap = 6;
    let mut out = RgbaImage::from_pixel(cols * w + (cols + 1) * gap, rows * (h + 20) + (rows + 1) * gap, image::Rgba([24, 24, 24, 255]));
    let place = |i: usize| (gap + i as u32 % cols * (w + gap), gap + i as u32 / cols * (h + 20 + gap));
    for (i, (img, _)) in shots.iter().enumerate() {
        let (x, y) = place(i);
        image::imageops::replace(&mut out, img, x as i64, (y + 20) as i64);
    }
    let size = out.dimensions();
    let mut pm = tiny_skia::IntSize::from_wh(size.0, size.1).and_then(|size| tiny_skia::Pixmap::from_vec(out.into_raw(), size)).ok_or("too big")?;
    for (i, (_, t)) in shots.iter().enumerate() {
        let (x, y) = place(i);
        let label = clock(*t);
        crate::letters::draw_text(&mut pm, crate::icons::geo::Pos2::new(x as f32 + 2.0, y as f32 + 1.0), &label, crate::icons::geo::Color32::from_rgb(230, 230, 230), 14.0, false);
    }
    let out = RgbaImage::from_raw(size.0, size.1, pm.take()).ok_or("too big")?;
    crate::imgtools::save(&out, to, 100)?;
    Ok(format!("{} picture{} from a {:.1} s video.", shots.len(), crate::plaintext::s_of(shots.len()), length))
}

/// The first time after `t` on the grid that `next` is on. (Not one step at a time: a file's times can be years apart.)
fn due_after(next: i64, t: i64, step: i64) -> i64 {
    if next > t { next } else { next.saturating_add((t.saturating_sub(next) / step + 1).saturating_mul(step)) }
}

/// Keep `start`..`end` seconds of a GIF (0 = to the end). Pictures are taken as the GIF shows them.
pub fn gif_trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let mut frames = crate::imgtools::gif(from)?.into_frames();
    let read = std::fs::File::open(from).map_err(|e| e.to_string())?;
    let mut said = gif::DecodeOptions::new().read_info(std::io::BufReader::new(read)).map_err(|e| e.to_string())?;
    let (start, end) = ((start * S) as i64, if end > start { (end * S) as i64 } else { i64::MAX });
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let (mut at, mut kept, mut last) = (0i64, 0, 0i64);
    // One picture at a time: all of a long GIF take gigabytes. (Those after the end are only counted.)
    while let Some(f) = Some(()).filter(|()| at < end).and_then(|()| frames.next()) {
        let f = f.map_err(|e| e.to_string())?;
        // (As the viewer plays it.)
        let len = (crate::pace::stays(&f).as_micros() * 10) as i64;
        let (from_t, to_t) = (at, at + len);
        at = to_t;
        if to_t <= start {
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
    rec.repeat = said.repeat();
    let all = std::iter::from_fn(|| said.next_frame_info().ok().flatten().map(drop)).count();
    rec.finish(to, last, Default::default())?;
    Ok(format!("{kept} of {all} pictures kept, {:.2} s.", last as f64 / S))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_has_no_more_places_than_pictures() {
        use crate::testvideos::*;
        let from = temp("sheet");
        let to = from.with_extension("png");
        exact_video(&from, 64, 64, &RED, 1, HD.k, false);
        sheet(&from, &to, 12, 1).unwrap();
        // Ten of 64 with a gap of 6 around each; 20 for the time.
        assert_eq!(image::image_dimensions(&to).unwrap(), (10 * 64 + 11 * 6, 64 + 20 + 2 * 6));
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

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
        assert!(gif_trim(&from, &to, 0., 0.).unwrap().starts_with("3 of 3 pictures kept, 0.30 s"));
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// It plays as often as before.
    #[test]
    fn a_trimmed_gif_plays_as_often() {
        for repeat in [gif::Repeat::Finite(0), gif::Repeat::Finite(3), gif::Repeat::Infinite] {
            let from = std::env::temp_dir().join(format!("sharecrab-often-{}.gif", crate::naming::random_u64()));
            let to = from.with_extension("trimmed.gif");
            let mut made = gif::Encoder::new(std::fs::File::create(&from).unwrap(), 8, 8, &[0, 0, 0, 255, 255, 255]).unwrap();
            if repeat != gif::Repeat::Finite(0) {
                made.set_repeat(repeat).unwrap();
            }
            for colour in 0..2 {
                made.write_frame(&gif::Frame { width: 8, height: 8, delay: 10, buffer: vec![colour; 64].into(), ..Default::default() }).unwrap();
            }
            drop(made);
            gif_trim(&from, &to, 0., 0.).unwrap();
            let is = gif::DecodeOptions::new().read_info(std::fs::File::open(&to).unwrap()).unwrap().repeat();
            assert_eq!(is, repeat);
            [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }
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
                crate::convert::convert(&src, &to, &crate::convert::Options { format, quality: 2, width: 0, start: 0.4, end, fps: 10., sound: false, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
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

    /// A GIF of a video has the fine pattern that mixes colours only when it's wanted, however it's made.
    #[test]
    fn a_gif_keeps_to_the_setting() {
        let dir = std::env::temp_dir().join(format!("sharecrab-plain-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("soft").with_extension(crate::movie::RECORDED);
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 640, 240, 2, 8000, 0).unwrap();
            // Many soft colours, the same in all rows of a stripe.
            let picture: Vec<u8> = (0..640 * 240).flat_map(|p| [(p % 640 * 2 / 5) as u8, (p / 640 / 20 * 20) as u8, 255 - (p % 640 / 3) as u8, 255]).collect();
            for n in 0..3 {
                wr.write(&picture, n * 10_000_000, 10_000_000).unwrap();
            }
            wr.finish().unwrap();
        }
        // Pixels unlike the one above.
        let pattern = |file: &Path| {
            let img = image::open(file).unwrap().to_rgb8();
            img.enumerate_pixels().filter(|(x, y, p)| (5..15).contains(&(y % 20)) && img.get_pixel(*x, y - 1) != *p).count()
        };
        let made = |plain_colours: bool| {
            let to = dir.join("made.gif");
            let ways: [&dyn Fn() -> Result<String, String>; 2] = [
                &|| to_gif(&src, &to, 0., 1., 10., 0, &mf::Edit { plain_colours, ..Default::default() }),
                &|| crate::convert::convert(&src, &to, &crate::convert::Options { format: Format::Gif, quality: 2, width: 0, start: 0., end: 1., fps: 10., sound: false, ffmpeg: None, plain_colours }, &Default::default()),
            ];
            ways.map(|way| way().map(|_| pattern(&to)).unwrap())
        };
        let (mixed, plain) = (made(false), made(true));
        assert!(mixed.iter().zip(&plain).all(|(mixed, plain)| *mixed > 50 && *mixed > 4 * plain), "{mixed:?} {plain:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When Windows' video system ends under a save, it is made once more, whatever is saved. When that ends
    /// too, it says so, and only the video is there, as it was.
    #[test]
    #[cfg(windows)]
    fn a_save_goes_on_after_a_passing_fault() {
        use crate::reading::ENDED;
        let dir = std::env::temp_dir().join(format!("sharecrab-ended-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("film.mp4");
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 320, 240, 30, 1000, 0).unwrap();
            for i in 0..60i64 {
                wr.write(&[i as u8 * 3; 320 * 240 * 4], i * 333_333, 333_333).unwrap();
            }
            wr.finish().unwrap();
        }
        let whole = std::fs::read(&src).unwrap();
        for format in Format::EDITED {
            if format == Format::H265 && mf::H265.name().is_none() {
                continue;
            }
            let save = |faults: u32, after: u32, end: i64| {
                ENDED.set((faults, after));
                let made = export(&src, format, true, &mf::Edit { parts: vec![(0, end, 0)], ..Default::default() });
                (made, ENDED.replace((0, 1)).0)
            };
            // (Three pictures before the end, too. A GIF doesn't get every picture.)
            if format != Format::Gif {
                let (made, left) = save(1, 57, 20_000_000);
                let made = made.unwrap();
                // (Not every Windows can decode what it makes. An encoder may leave out one picture.)
                let pictures = crate::testvideos::stored(&made, &[])[0].packets.len();
                assert!(left == 0 && pictures >= 59, "{format:?}: {left} left, {pictures} pictures");
                std::fs::remove_file(made).unwrap();
            }
            let (made, left) = save(1, 1, 10_000_000);
            assert_eq!(left, 0, "{format:?}: the fault didn't come");
            assert!(std::fs::metadata(made.as_ref().unwrap()).unwrap().len() > 200, "{format:?}");
            std::fs::remove_file(made.unwrap()).unwrap();
            let (made, left) = save(3, 1, 10_000_000);
            assert!(left == 1 && made.as_ref().is_err_and(|why| why.contains("(0xC00D3E85)")), "{format:?}, {left} left: {made:?}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "{format:?}: something is left");
        }
        assert!(std::fs::read(&src).unwrap() == whole);
        std::fs::remove_dir_all(&dir).unwrap();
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
    /// played, saved and trimmed, both are still there, behind their mix.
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
            assert_eq!(in_order(file), [(true, true), (true, false), (false, true)], "{}", file.display());
            assert!(tracks == 3 && got.0 && got.1 && (got.2 - secs).abs() < 0.2, "{}: {tracks} tracks, heard {got:?}", file.display());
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
