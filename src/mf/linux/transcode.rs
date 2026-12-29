//! Makes a video of another one: a part of it, smaller, of another kind.

use super::{Edit, Kind, Setup, Shown, Transcoded, Writer, EDGE, OURS};
use super::reader::{Next, Picture, Reader};
use crate::sound::{Chunk, Mixer, RATE};
use crate::mixfirst::Layout;
use crate::movie::begins;
use crate::mf::has_room;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::rc::Rc;

type Answer<T> = Result<T, String>;

/// Where pictures and sound go (times in 100 ns).
enum Sink {
    Mp4(Writer),
    WebM { movie: rusty_webm::Movie<BufWriter<std::fs::File>>, w: usize, h: usize },
}

impl Sink {
    fn write(&mut self, px: &[u8], time: i64, duration: i64) -> Answer<()> {
        match self {
            Sink::Mp4(to) => to.write(px, time, duration),
            Sink::WebM { movie, w, h } => movie.picture(&crate::gpu::to_nv12(px, *w, *h), time.max(0) as u64 * 100).map_err(|e| e.to_string()),
        }
    }

    fn write_audio(&mut self, track: usize, start: u64, pcm: &[i16]) -> Answer<()> {
        match self {
            Sink::Mp4(to) => to.write_audio(track, start, pcm),
            Sink::WebM { .. } if pcm.is_empty() => Ok(()),
            Sink::WebM { movie, .. } => movie.sound(start, pcm).map_err(|e| e.to_string()),
        }
    }

    fn encoder_name(&self) -> String {
        match self {
            Sink::Mp4(to) => to.encoder_name(),
            Sink::WebM { .. } => "Sharecrab's own (VP9)".into(),
        }
    }

    fn finish(self, end: i64) -> Answer<()> {
        match self {
            Sink::Mp4(to) => to.finish(),
            Sink::WebM { movie, .. } => movie.finish(end.max(0) as u64 * 100).and_then(|mut file| file.flush()).map_err(|e| e.to_string()),
        }
    }
}

/// The sound of the parts that are saved, one after the other.
struct Sounds<'a> {
    edit: &'a Edit,
    parts: &'a [(i64, i64, u32)],
    /// For kinds with one track, when the source has several.
    mix: Option<Mixer>,
}

impl Sounds<'_> {
    /// Samples of the source from `first` on (48 kHz frames from its beginning). `base`: where what's
    /// saved begins in it (100 ns).
    fn put(&mut self, to: &mut Sink, base: i64, track: usize, first: u64, pcm: &[i16]) -> Answer<()> {
        let frame = |t: i64| (t.max(0) as u128 * u128::from(RATE) / 10_000_000) as u64;
        let base = frame(base);
        // Each part's place is counted from the source's times, so nothing drifts over many parts.
        let mut before = 0u64;
        for &(from, end, silent) in self.parts {
            let (lo, hi) = (frame(from).max(base), frame(end).max(base));
            let (a, z) = (lo.max(first), hi.min(first + pcm.len() as u64 / 2));
            if z > a {
                let pcm = &pcm[(a - first) as usize * 2..(z - first) as usize * 2];
                let loud = if silent >> track.min(31) & 1 == 1 { 0. } else { self.edit.volumes.get(track).copied().unwrap_or(1.) };
                let start = before + (a - lo);
                if loud == 1. {
                    self.one(to, track, start, pcm.to_vec())?;
                } else {
                    self.one(to, track, start, pcm.iter().map(|&v| (f32::from(v) * loud).round() as i16).collect())?;
                }
            }
            before = before.saturating_add(hi - lo);
        }
        Ok(())
    }

    fn one(&mut self, to: &mut Sink, track: usize, start: u64, samples: Vec<i16>) -> Answer<()> {
        let Some(mix) = &mut self.mix else { return to.write_audio(track, start, &samples) };
        mix.through(Chunk { track, start, samples }, |start, pcm| to.write_audio(0, start, &pcm))
    }
}

/// Where the next part begins, when `time` is in a long piece that is cut out before it. (A second of that piece is
/// read: sound of the part before can still come.)
fn cut_out(parts: &[(i64, i64, u32)], time: i64) -> Option<i64> {
    const S: i64 = 10_000_000;
    let gap = parts.windows(2).find(|p| time >= p[0].1.saturating_add(S) && time < p[1].0)?;
    (gap[1].0 - time > 3 * S).then_some(gap[1].0)
}

/// Encode the part of a video from `start` to `end` (100 ns; end <= start = to the end) again as `kind`,
/// at most `width` wide (0 = as it is), with its sound tracks when `sound`: each on its own in an MP4,
/// mixed to one in a WebM. Pictures are cut exactly at `start`, not at the key picture before it.
#[allow(clippy::too_many_arguments)]
pub fn transcode(from: &Path, to: &Path, kind: Kind, width: u32, start: i64, end: i64, sound: bool, edit: &Edit) -> Answer<Transcoded> {
    let mut reader = Reader::open(from, true, sound)?;
    let facts = super::reader::facts(from);
    if facts.as_ref().is_some_and(|f| f.ends_before(start)) {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    let stays = facts.as_ref().map_or(0, |f| f.stays);
    let fps = if stays > 0 { ((1e7 / stays as f64).round() as u32).clamp(1, 240) } else { 30 };
    let first = reader.picture()?.ok_or("There is no picture in this file.")?;
    // (Smaller ones of a video that changes their size are made as large as the largest.)
    let all = crate::playback::largest(from, start as f64 / 1e7, end as f64 / 1e7, &edit.look)?.unwrap_or(first.whole_size());
    let part = crate::videoedit::crop_pixels(edit.crop, all.0, all.1).unwrap_or((0, 0, all.0, all.1));
    let (.., w, h) = part;
    let parts = edit.saved(start, end);
    // Even sizes (the encoders need them), never wider than asked.
    let (ow, oh) = if width > 0 && width < w { (width, (u64::from(h) * u64::from(width) / u64::from(w)) as u32) } else { (w, h) };
    let (ow, oh) = ((ow & !1).max(2), (oh & !1).max(2));
    let layout = reader.layout;
    let only_first = layout.only_first(&edit.volumes);
    // (A kind with one track gets only what is heard.)
    let count = if only_first && matches!(kind, Kind::WebM(_)) { reader.sounds().min(1) } else { reader.sounds() };
    let sounds = if only_first { layout } else { Layout::Mix };
    let mut kbps = 0;
    let whole = facts.map_or(0, |f| f.length);
    let until = if end > start { end.min(whole) } else { whole };
    let long = if edit.parts.is_empty() { until - start } else { parts.iter().map(|p| p.1 - p.0).sum() }.max(0);
    let (mut writer, tracks) = match kind {
        Kind::Windows(codec, bpp) => {
            kbps = ((f64::from(ow) * f64::from(oh) * f64::from(fps) * bpp / 1000.0).round() as u32).clamp(300, 200_000);
            // (With 192 kbps of sound.)
            has_room(from, to, long as f64 / whole.max(1) as f64, Some((f64::from(kbps + 192 * sounds.tracks(count) as u32) * long as f64 / 80_000.) as u64))?;
            (Sink::Mp4(Writer::set_up(to, ow, oh, fps, kbps, count, Setup { codec, sounds, ..OURS })?), count)
        }
        Kind::WebM(quality) => {
            let file = BufWriter::new(std::fs::File::create(to).map_err(|e| e.to_string())?);
            let movie = rusty_webm::Movie::new(file, ow as usize, oh as usize, quality, count > 0).map_err(|e| e.to_string())?;
            (Sink::WebM { movie, w: ow as usize, h: oh as usize }, count.min(1))
        }
    };
    let mut sounds = Sounds { edit, parts: &parts, mix: (count > tracks).then(|| Mixer::new(count).waiting(Mixer::APART)) };
    // (The first picture was read only for its size.)
    drop(first);
    (count..reader.sounds()).for_each(|track| reader.leave_sound(track));
    reader.jump(start)?;
    let frame = 10_000_000 / i64::from(fps);
    // Where what's saved begins, in the source and in its parts, once there is a picture. (Where sound comes before
    // it, it is shown from there on.)
    let mut base: Option<(i64, i64)> = None;
    let mut last = 0i64;
    let mut held: Option<(Vec<u8>, i64)> = None;
    let mut shown: Shown<Rc<Picture>> = Shown::new(&parts);
    // Sound that is read before the first picture is.
    let mut early = Vec::new();
    let (mut pictures, mut heard) = (true, vec![true; count]);
    let mut passed = 0;
    loop {
        edit.look.goes_on()?;
        let read = if pictures || heard.contains(&true) { reader.read()? } else { None };
        let (when, picture) = match read {
            Some(Next::Sound { track, start: at, samples }) => {
                if end > start && at as i128 * 10_000_000 / i128::from(RATE) >= i128::from(end) {
                    reader.leave_sound(track);
                    heard[track] = false;
                } else if let Some((b, _)) = base {
                    sounds.put(&mut writer, b, track, at, &samples)?;
                } else {
                    early.push((track, at, samples));
                }
                continue;
            }
            Some(Next::Picture(p)) if end > start && p.time >= end => {
                reader.leave_pictures();
                pictures = false;
                (p.time, None)
            }
            Some(Next::Picture(p)) => (p.time, Some(Rc::new(p))),
            None => (i64::MAX, None),
        };
        // (Where the first part begins with a picture from before it, its sound begins there too.)
        if !edit.parts.is_empty() && picture.is_some() && base.is_none() && when + EDGE < parts[0].0 {
            base = Some((parts[0].0, 0));
        }
        for (p, source, new) in shown.at(when, picture) {
            let heard = early.iter().map(|s| (s.1 as i128 * 10_000_000 / i128::from(RATE)) as i64).min();
            let b = base.get_or_insert_with(|| begins(&parts, (source, new), heard)).1;
            edit.look.saved(new - b, long - b);
            let (w, h, px) = p.pixels()?;
            let px = crate::gpu::cut(crate::gpu::fit(px, (w, h), all)?, all.0, part);
            let px = crate::gpu::stretched(px, (part.2, part.3), (ow, oh))?;
            // Each picture lasts until the next one. (Never back: some joined files start over.)
            let mut t = 0;
            if let Some((before, at)) = held.take() {
                t = (new - b).max(at + 1);
                writer.write(&before, at, t - at)?;
            }
            held = Some((px, t));
            last = last.max(t.max(new - b) + if p.stays > 0 { p.stays } else { frame });
        }
        if let Some((b, _)) = base {
            for (track, at, samples) in early.drain(..) {
                sounds.put(&mut writer, b, track, at, &samples)?;
            }
        }
        if when == i64::MAX {
            break;
        }
        if let Some(from) = cut_out(&parts, when).filter(|from| *from > passed) {
            passed = from;
            reader.pass_to(from)?;
        }
    }
    last = edit.over(&parts, base.map_or(0, |b| b.1), last);
    if let Some((before, at)) = held.take() {
        writer.write(&before, at, (last - at).max(EDGE))?;
    }
    if let Some(mix) = &mut sounds.mix {
        let from = mix.at();
        writer.write_audio(0, from, &mix.rest())?;
    }
    if base.is_none() {
        drop(writer);
        let _ = std::fs::remove_file(to);
        return Err("no pictures in that part of the video".into());
    }
    let encoder = writer.encoder_name();
    writer.finish(last)?;
    // (VP9 goes by quality: its rate is known only now.)
    if let Kind::WebM(_) = kind {
        kbps = (std::fs::metadata(to).map_or(0, |m| m.len()) as f64 * 80_000.0 / last.max(1) as f64).round() as u32;
    }
    Ok(Transcoded { width: ow, height: oh, fps, kbps, length: last, sound: tracks > 0, encoder })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::Format;
    use crate::movie::Codec;
    use crate::mf::{decode, every_sound, facts};
    use crate::vidtools::{export, trim};

    const S: f64 = 1e7;

    /// An MKV can leave out how many pictures a second it has: they are counted.
    #[test]
    fn a_rate_that_is_not_said_is_found() {
        use crate::testvideos::{exact_pictures, mkv, stored, temp, HD, PLAIN};
        let (file, kind) = (temp("no-rate"), if crate::movie::WEBM_ONLY { Kind::WebM(30) } else { Kind::Windows(Codec::H264, 0.1) });
        exact_pictures(&file, 320, 240, PLAIN, &[HD; 60]);
        let mut tracks = stored(&file, &[]);
        (0..).zip(&mut tracks[0].packets).for_each(|(i, p)| p.0 = (i * 1000 + 30) / 60);
        mkv(&file, &tracks);
        let mut data = std::fs::read(&file).unwrap();
        // (As an element that nobody knows.)
        let said = data.windows(3).position(|d| d == [0x23, 0xE3, 0x83]).unwrap();
        data[said + 2] = 0x84;
        std::fs::write(&file, data).unwrap();
        let to = file.with_extension("made");
        let made = transcode(&file, &to, kind, 0, 0, 0, false, &Edit::default()).unwrap();
        [file, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        assert!(made.fps == 60 && (0.95..1.05).contains(&(made.length as f64 / S)), "{} a second, {} long", made.fps, made.length);
    }

    /// A video of these pictures (when each begins, and how light it is), of which the last one ends at `ends`. Its
    /// sound lasts `long` seconds, with a tone from `tone` on.
    fn film(name: &str, codec: Codec, pictures: &[(f64, u8)], ends: f64, long: u32, tone: u32) -> std::path::PathBuf {
        let file = crate::testvideos::temp(name).with_extension(if codec == Codec::Vp9 { "webm" } else { "mp4" });
        let to = Writer::set_up(&file, 320, 180, 10, 2000, 1, Setup { codec, ..OURS }).unwrap();
        // (As a recording has them: the sound of a moment comes before its next picture.)
        let mut second = 0;
        for (n, &(t, light)) in pictures.iter().enumerate() {
            while f64::from(second) < t.min(long.into()) {
                sound(&to, second, tone);
                second += 1;
            }
            let end = pictures.get(n + 1).map_or(ends, |p| p.0);
            to.write(&[light, light, light, 255].repeat(320 * 180), (t * S) as i64, ((end - t) * S) as i64).unwrap();
        }
        (second..long).for_each(|second| sound(&to, second, tone));
        to.finish().unwrap();
        file
    }

    fn sound(to: &Writer, second: u32, tone: u32) {
        let loud = if second < tone { 0. } else { 9000. };
        let pcm: Vec<i16> = (0..RATE).flat_map(|n| [((n as f32 * 0.06).sin() * loud) as i16; 2]).collect();
        to.write_audio(0, u64::from(second * RATE), &pcm).unwrap();
    }

    /// Its pictures (when, how light), where its tone begins, where its sound ends, and how long it says it is.
    fn seen(file: &Path) -> (Vec<(f64, u8)>, f64, f64, f64) {
        let mut pictures = Vec::new();
        decode(file, |px, _, _, t| pictures.push((t as f64 / S, px[0]))).unwrap();
        let (mut tone, mut ends) = (None, 0f64);
        every_sound(file, &Default::default(), |n| assert_eq!(n, 1), |_, start, pcm| {
            let at = |n: usize| (start + n as u64) as f64 / f64::from(RATE);
            tone = tone.or(pcm.chunks(2).position(|v| v[0].abs() > 3000).map(at));
            ends = ends.max(at(pcm.len() / 2));
        })
        .unwrap();
        (pictures, tone.unwrap_or(-1.), ends, facts(file).unwrap().0)
    }

    /// Pictures that end long before the sound, and one that stays for 14 seconds: nothing waits for the next
    /// picture, and pictures and sound stay as long as they were.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn sound_goes_on_without_new_pictures() {
        let moving = |from: usize, many: usize| (from..from + many).map(|n| (n as f64 / 10., 40 + (n % 20) as u8 * 6));
        let short: Vec<_> = moving(0, 20).collect();
        let still: Vec<_> = moving(0, 10).chain([(1., 200)]).chain(moving(150, 10)).collect();
        let mut files = Vec::new();
        for codec in [Codec::H264, Codec::Vp9] {
            files.push((film("ends", codec, &short, 2., 6, 4), film("stays", codec, &still, 16., 16, 15)));
        }
        files.push((crate::testvideos::as_mkv(&files[0].0, &[]), crate::testvideos::as_mkv(&files[0].1, &[])));
        for (ends, stays) in &files {
            for (from, start, end) in [(ends, 0., 0.), (ends, 1., 5.), (stays, 0., 0.), (stays, 0.5, 15.5), (stays, 3., 15.8)] {
                let (over, all, tone, still): (f64, f64, f64, f64) = if from == ends { (2., 6., 4., 1.9) } else { (16., 16., 15., 1.) };
                let stop = if end > start { end } else { all };
                let mut made = Vec::new();
                for format in [Format::H264, Format::Vp9] {
                    let to = crate::testvideos::temp("made").with_extension(format.ext());
                    transcode(from, &to, format.transcoder(1).unwrap(), 0, (start * S) as i64, (end * S) as i64, true, &Default::default()).unwrap();
                    made.push((start, false, to));
                    let edit = Edit { parts: vec![((start * S) as i64, (stop * S) as i64, 0)], ..Default::default() };
                    made.push((start, true, export(from, format, true, &edit).unwrap()));
                }
                // (A copy begins with a key picture: the first one, or the one that is much lighter.)
                let to = crate::testvideos::temp("trimmed").with_extension(crate::vidtools::part_ext(from));
                trim(from, &to, start, end).unwrap();
                made.push((if from == stays && start > 1. { 1. } else { 0. }, false, to));
                for (start, edited, to) in made {
                    let (pictures, begins, sound, long) = seen(&to);
                    let what = format!("{from:?} {start}..{stop}, {to:?}: tone {begins}, sound to {sound}, {long} s, {pictures:?}");
                    assert!((begins - (tone - start)).abs() < 0.01 && (sound - (stop - start)).abs() < 0.04 && (long - (stop - start)).abs() < 0.11, "{what}");
                    let on_screen = |t: f64| pictures.iter().rev().find(|p| p.0 <= t - start + 0.02).unwrap().1;
                    let light = if from == ends { 154 } else { 200 };
                    assert!(pictures[0].0 < 0.01 && [still.max(start), 5f64.min(stop)].iter().all(|t| on_screen(*t).abs_diff(light) <= 8), "{what}");
                    let last = over.min(stop) - start - 0.1;
                    assert!((pictures.last().unwrap().0 - last).abs() < 0.11, "{what}");
                    // How long the pictures stay: an edit's last one until its end.
                    if let Some((_, tracks)) = crate::mp4read::open(&to) {
                        let pictures = tracks.iter().find(|t| !t.sound).unwrap().length() as f64 / S;
                        let want = if edited { stop } else { over.min(stop) } - start;
                        assert!((pictures - want).abs() < 0.11, "{pictures}: {what}");
                    }
                    std::fs::remove_file(&to).unwrap();
                }
            }
            std::fs::remove_file(ends).unwrap();
            std::fs::remove_file(stays).unwrap();
        }
    }

    /// A long piece that is cut out isn't read, and the parts beside it are as they were.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn a_long_piece_between_two_parts_is_passed() {
        let parts = [(0, 15_000_000, 0), (202_500_000, 220_000_000, 0)];
        assert_eq!([0, 20_000_000, 25_000_000, 180_000_000, 210_000_000].map(|t| cut_out(&parts, t)), [None, None, Some(202_500_000), None, None]);
        let light = |t: f64| 40 + ((t * 10.).round() as usize % 20) as u8 * 6;
        let all: Vec<_> = (0..300).map(|n| f64::from(n) / 10.).map(|t| (t, light(t))).collect();
        let from = film("gap", Codec::H264, &all, 30., 30, 20);
        let to = export(&from, Format::H264, true, &Edit { parts: parts.to_vec(), ..Default::default() }).unwrap();
        let (pictures, tone, sound, long) = seen(&to);
        let what = format!("tone {tone}, sound to {sound}, {long} s, {pictures:?}");
        assert!((tone - 1.5).abs() < 0.01 && (sound - 3.25).abs() < 0.04 && (long - 3.25).abs() < 0.02, "{what}");
        assert_eq!(pictures.len(), 15 + 18, "{what}");
        assert!(pictures.iter().all(|p| p.1.abs_diff(light(if p.0 < 1.45 { p.0 } else { ((p.0 + 18.75) * 10. + 0.01).floor() / 10. })) <= 8), "{what}");
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    /// A copy that ends while a picture stands ends there, and not when that picture does.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn a_standing_picture_ends_with_the_copy() {
        let mp4 = film("stands", Codec::H264, &[(0., 40), (0.5, 90), (1., 200), (8., 60), (8.5, 90)], 9., 9, 0);
        for from in [crate::testvideos::as_mkv(&mp4, &[]), mp4] {
            let to = crate::testvideos::temp("stood");
            // (At 1 s the next picture begins.)
            for end in [3., 1.] {
                trim(&from, &to, 0., end).unwrap();
                let tracks = crate::mp4read::open(&to).unwrap().1;
                let long: Vec<_> = tracks.iter().map(|t| t.length() as f64 / S).collect();
                assert!(long.len() == 2 && long.iter().all(|l| (l - end).abs() < 0.06), "{from:?}: {long:?}");
            }
            [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }
    }

    /// Sound that begins 14 seconds before the first picture: all of it is heard, and a copy, a part and a converted
    /// video have all of it from their start on.
    #[test]
    #[cfg_attr(not(feature = "h264"), ignore = "It makes a video with H.264.")]
    fn sound_before_a_late_first_picture_is_kept() {
        use crate::playback::{play_for, Output, View};
        let pictures: Vec<_> = (0..60).map(|n| (n as f64 / 10., 40 + n as u8 * 3)).collect();
        let film = film("late", Codec::H264, &pictures, 6., 20, 0);
        let mut tracks = crate::testvideos::stored(&film, &[]);
        tracks[0].packets.iter_mut().for_each(|p| p.0 += 14_000);
        let mkv = film.with_extension("mkv");
        crate::testvideos::mkv(&mkv, &tracks);
        let mp4 = crate::testvideos::temp("late");
        trim(&mkv, &mp4, 0., 0.).unwrap();
        let mut wrong = Vec::new();
        // (When their first picture and their last sound come. A converted video shows the first one from its start on.)
        let mut files = vec![("mkv", mkv.clone(), 14., 20.), ("its copy", mp4.clone(), 14., 20.)];
        let part = crate::testvideos::temp("late");
        trim(&mkv, &part, 2., 0.).unwrap();
        files.push(("a copy from 2 s", part, 12., 18.));
        for (name, format) in [("as MP4", Format::H264), ("as WebM", Format::Vp9)] {
            let to = crate::testvideos::temp("late").with_extension(format.ext());
            transcode(&mp4, &to, format.transcoder(1).unwrap(), 0, 0, 0, true, &Default::default()).unwrap();
            files.push((name, to, 0., 20.));
        }
        let edit = Edit { parts: vec![(20_000_000, 200_000_000, 0)], ..Default::default() };
        files.push(("edited from 2 s", export(&mp4, Format::H264, true, &edit).unwrap(), 0., 18.));
        for (name, file, late, over) in &files {
            let (shown, begins, ends, long) = seen(file);
            let line = format!("{name}: pictures {:?} to {:?}, sound {begins:.2} to {ends:.2}, {long:.2} s", shown.first(), shown.last());
            eprintln!("{line}");
            if (shown[0].0 - late).abs() > 0.1 || begins > 0.1 || (ends - over).abs() > 0.1 || (shown[1].0 - over + 5.9).abs() > 0.1 {
                wrong.push(line);
            }
            for (way, other) in [("here", false), ("the other reader", true)] {
                let mut heard: Vec<(f64, f64)> = Vec::new();
                let mut first = None;
                let emit = |t: f64, out| {
                    match out {
                        Output::Picture { .. } => drop(first.get_or_insert(t)),
                        Output::Sound(a) => {
                            let end = t + a.samples.len() as f64 / f64::from(a.channels) / f64::from(a.rate);
                            match heard.last_mut().filter(|h| (h.1 - t).abs() < 0.05) {
                                Some(before) => before.1 = end,
                                None => heard.push((t, end)),
                            }
                        }
                        _ => {}
                    }
                    true
                };
                let view = View::default();
                if other { crate::mf::play_for(&view, file, 0., emit) } else { play_for(&view, file, 0., emit) }.unwrap();
                let line = format!("{name} played by {way}: first picture {first:?}, sound {heard:.2?}");
                eprintln!("{line}");
                if first.is_none_or(|t: f64| (t - late).abs() > 0.1) || heard.len() != 1 || heard[0].0 > 0.05 || heard[0].1 < long - 0.1 {
                    wrong.push(line);
                }
            }
        }
        files.iter().for_each(|f| std::fs::remove_file(&f.1).unwrap());
        std::fs::remove_file(film).unwrap();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
