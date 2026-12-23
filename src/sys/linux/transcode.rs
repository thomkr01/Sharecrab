//! Makes a video of another one: a part of it, smaller, of another kind.

use super::mf::{Codec, Edit, Kind, Setup, Shown, Transcoded, Writer, EDGE, OURS};
use crate::movie::has_room;
use super::reader::{Next, Picture, Reader};
use crate::audio::{Chunk, Mixer, RATE};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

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
    /// Samples of the source from `first` on (48 kHz frames from its beginning). `base`: where the first
    /// saved picture is in it (100 ns).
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
        while mix.far_from(start) {
            let from = mix.at();
            to.write_audio(0, from, &mix.take(from + u64::from(RATE) + Mixer::WAIT))?;
        }
        let now = start + samples.len() as u64 / 2;
        mix.add(Chunk { track, start, samples });
        let from = mix.at();
        to.write_audio(0, from, &mix.take(now))
    }
}

/// Encode the part of a video from `start` to `end` (100 ns; end <= start = to the end) again as `kind`,
/// at most `width` wide (0 = as it is), with its sound tracks when `sound`: each on its own in an MP4,
/// mixed to one in a WebM. Pictures are cut exactly at `start`, not at the key picture before it.
#[allow(clippy::too_many_arguments)]
pub fn transcode(from: &Path, to: &Path, kind: Kind, width: u32, start: i64, end: i64, sound: bool, edit: &Edit) -> Answer<Transcoded> {
    let mut reader = Reader::open(from, true, sound)?;
    let facts = super::reader::facts(from);
    let stays = facts.as_ref().map_or(0, |f| f.stays);
    let fps = if stays > 0 { ((1e7 / stays as f64).round() as u32).clamp(1, 240) } else { 30 };
    let first = reader.picture()?.ok_or("There is no picture in this file.")?;
    // (Smaller ones of a video that changes their size are made as large as the largest.)
    let all = crate::playback::largest(from, start as f64 / 1e7, end as f64 / 1e7).unwrap_or(first.whole_size());
    let part = crate::videoedit::crop_pixels(edit.crop, all.0, all.1).unwrap_or((0, 0, all.0, all.1));
    let (.., w, h) = part;
    let parts = if edit.parts.is_empty() { vec![(start, i64::MAX, 0)] } else { edit.parts.clone() };
    // Even sizes (the encoders need them), never wider than asked.
    let (ow, oh) = if width > 0 && width < w { (width, (u64::from(h) * u64::from(width) / u64::from(w)) as u32) } else { (w, h) };
    let (ow, oh) = ((ow & !1).max(2), (oh & !1).max(2));
    let count = reader.sounds();
    let mut kbps = 0;
    let (mut writer, tracks) = match kind {
        Kind::Windows(Codec::Wmv, _) => return Err("WMV files can only be made on Windows. Choose MP4 or WebM.".into()),
        Kind::Windows(codec, bpp) => {
            kbps = ((f64::from(ow) * f64::from(oh) * f64::from(fps) * bpp / 1000.0).round() as u32).clamp(300, 200_000);
            let whole = facts.map_or(0, |f| f.length);
            let until = if end > start { end.min(whole) } else { whole };
            let long = if edit.parts.is_empty() { until - start } else { parts.iter().map(|p| p.1 - p.0).sum() }.max(0) as f64;
            // (With 192 kbps of sound.)
            has_room(from, to, long / whole.max(1) as f64, Some((f64::from(kbps + 192 * count as u32) * long / 80_000.) as u64))?;
            (Sink::Mp4(Writer::set_up(to, ow, oh, fps, kbps, count, Setup { codec, ..OURS })?), count)
        }
        Kind::WebM(quality) => {
            let file = BufWriter::new(std::fs::File::create(to).map_err(|e| e.to_string())?);
            let movie = rusty_webm::Movie::new(file, ow as usize, oh as usize, quality, count > 0).map_err(|e| e.to_string())?;
            (Sink::WebM { movie, w: ow as usize, h: oh as usize }, count.min(1))
        }
    };
    let mut sounds = Sounds { edit, parts: &parts, mix: (count > tracks).then(|| Mixer::new(count)) };
    // (The first picture was read only for its size.)
    drop(first);
    reader.jump(start)?;
    let frame = 10_000_000 / i64::from(fps);
    // Where the first picture is in the source, and in what's saved.
    let mut base: Option<(i64, i64)> = None;
    let mut last = 0i64;
    let mut held: Option<(Vec<u8>, i64)> = None;
    let mut shown: Shown<Rc<Picture>> = Shown::new(&parts);
    // Sound that is read before the first picture is.
    let mut early = Vec::new();
    let (mut pictures, mut heard) = (true, vec![true; count]);
    loop {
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
            edit.at.store(new.max(0), Relaxed);
            let b = base.get_or_insert((source, new)).1;
            let (w, h, px) = p.pixels()?;
            let px = crate::gpu::cut(crate::gpu::fit(px, (w, h), all)?, all.0, part);
            let px = crate::gpu::stretched(px, (part.2, part.3), (ow, oh))?;
            // Each picture lasts until the next one. (Never back: some joined files start over.)
            let mut t = (new - b).max(0);
            if let Some((before, at)) = held.take() {
                t = t.max(at + 1);
                writer.write(&before, at, t - at)?;
            }
            held = Some((px, t));
            last = last.max(t + if p.stays > 0 { p.stays } else { frame });
        }
        if let Some((b, _)) = base {
            for (track, at, samples) in early.drain(..) {
                sounds.put(&mut writer, b, track, at, &samples)?;
            }
        }
        if when == i64::MAX {
            break;
        }
    }
    // (An edit's last picture stays to the end of its part, however long it was to stay.)
    if !edit.parts.is_empty() {
        // (Times in what's saved are counted from its first picture.)
        last = parts.iter().map(|p| p.1 - p.0).sum::<i64>() - base.map_or(0, |b| b.1);
    }
    if let Some((before, at)) = held.take() {
        writer.write(&before, at, (last - at).max(frame))?;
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
