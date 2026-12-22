//! Video and GIF tools: trim a video (copied as it is, nothing encoded again), a video to a GIF,
//! a sheet of pictures from a video, and trim a GIF. Everything through Windows' own video
//! system and Sharecrab's own GIF writer; no ffmpeg.

use crate::rec_native::mf;
use image::{AnimationDecoder, RgbaImage};
use std::path::Path;

const S: f64 = 10_000_000.0;

/// Keep `start`..`end` seconds of a video (0 = to the end).
pub fn trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let _s = mf::Session::start()?;
    let end = if end > start { (end * S) as i64 } else { i64::MAX };
    let length = mf::remux(from, to, (start * S) as i64, end)?;
    Ok(format!("Copied without encoding again: no quality lost, sound kept. It's {:.1} s long and starts at the key picture at or just before {start:.1} s.", length as f64 / S))
}

/// The pictures of a video, from `start` seconds for `secs` (or to the end), at most `fps` a second,
/// cut to `crop` and made at most `width` wide. Each with its time in 100 ns from the first.
pub(crate) fn frames(from: &Path, start: f64, secs: f64, fps: f64, width: u32, crop: Option<(u32, u32, u32, u32)>, mut each: impl FnMut(RgbaImage, i64) -> Result<(), String>) -> Result<(), String> {
    let _s = mf::Session::start()?;
    let (begin, until) = ((start * S) as i64, if secs > 0.0 { ((start + secs) * S) as i64 } else { i64::MAX });
    let step = (S / fps.max(0.1)) as i64;
    let mut next = begin;
    let mut first: Option<i64> = None;
    let mut err = None;
    mf::decode_from(from, begin, |rgba, w, h, t| {
        // Times are rounded to 100 ns: a picture within 1 ms of an edge counts as on it.
        if t > until || (secs > 0.0 && t + 10_000 >= until) {
            return false;
        }
        // The first picture at or after each due time, on a fixed grid so nothing drifts.
        if t + 10_000 < next || t + 10_000 < begin {
            return true;
        }
        while next <= t + 10_000 {
            next += step;
        }
        let Some(mut img) = RgbaImage::from_raw(w, h, rgba) else { return true };
        if let Some((x, y, cw, ch)) = crop {
            img = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
        }
        let (w, h) = img.dimensions();
        let img = if width > 0 && w > width {
            image::imageops::resize(&img, width, ((h as u64 * width as u64) / w as u64).max(1) as u32, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let f = *first.get_or_insert(t);
        if let Err(e) = each(img, t - f) {
            err = Some(e);
            return false;
        }
        true
    })?;
    err.map_or(Ok(()), Err)
}

fn bgrx(img: &RgbaImage) -> Vec<u8> {
    img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect()
}

/// A part of a video as a GIF (colours for the whole GIF, as recordings get).
pub fn to_gif(from: &Path, to: &Path, start: f64, secs: f64, fps: f64, width: u32, edit: &mf::Edit) -> Result<String, String> {
    let begin = (start * S) as i64;
    let (skip_from, skip_to) = edit.skip.unwrap_or((i64::MAX, i64::MAX));
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let mut end = 0i64;
    let mut count = 0;
    frames(from, start, secs, fps, width, edit.crop, |img, t| {
        edit.at.store(begin + t, std::sync::atomic::Ordering::Relaxed);
        if (skip_from..skip_to).contains(&(begin + t)) {
            return Ok(());
        }
        let t = if begin + t >= skip_to { t - (skip_to - skip_from) } else { t };
        let r = match rec.as_mut() {
            Some(r) => r,
            None => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
        };
        r.push(&bgrx(&img), t)?;
        end = t + (S / fps) as i64;
        count += 1;
        Ok(())
    })?;
    let mut rec = rec.ok_or("no pictures in that part of the video")?;
    rec.finish(to, end, true)?;
    Ok(format!("{count} pictures, {:.1} s.", end as f64 / S))
}

/// Save `start`..`end` seconds of a video as a new file beside it, an "mp4" or a "gif" (15 pictures
/// a second, at most 1280 wide). No other file is changed, and it's there only when it's whole.
pub fn export(from: &Path, ext: &str, start: f64, end: f64, sound: bool, edit: &mf::Edit) -> Result<std::path::PathBuf, String> {
    let made = std::env::temp_dir().join(format!("sharecrab-{:x}.{ext}", crate::naming::random_u64()));
    let done = if ext == "gif" {
        to_gif(from, &made, start, end - start, 15.0, 1280, edit).map(|_| ())
    } else {
        mf::Session::start().and_then(|_s| mf::transcode(from, &made, mf::Codec::H264, crate::convert::QUALITY[2].1, 0, (start * S) as i64, (end * S) as i64, sound, edit).map(|_| ()))
    };
    let done = done.and_then(|()| {
        let to = crate::imgtools::beside(from, "edited", ext);
        match std::fs::rename(&made, &to).or_else(|_| std::fs::copy(&made, &to).map(|_| ())) {
            Ok(()) => Ok(to),
            Err(e) => {
                let _ = std::fs::remove_file(&to);
                Err(format!("Couldn't save it: {e}"))
            }
        }
    });
    let _ = std::fs::remove_file(&made);
    done
}

/// A sheet of pictures from across a video, with their times.
pub fn sheet(from: &Path, to: &Path, cols: u32, rows: u32) -> Result<String, String> {
    let n = (cols * rows).clamp(1, 100);
    let length = {
        let _s = mf::Session::start()?;
        mf::duration(from).unwrap_or(0)
    };
    if length <= 0 {
        return Err("the video's length isn't known".into());
    }
    let mut shots: Vec<(RgbaImage, i64)> = Vec::new();
    // One picture at the middle of each equal part.
    for k in 0..n {
        let at = length as f64 / S * (k as f64 + 0.5) / n as f64;
        frames(from, at, 0.5, 1.0, 480, None, |img, t| {
            shots.push((img, (at * S) as i64 + t));
            Err(String::new()) // one is enough
        })
        .or_else(|e| if e.is_empty() { Ok(()) } else { Err(e) })?;
    }
    let (w, h) = shots.first().map(|s| s.0.dimensions()).ok_or("no pictures could be read")?;
    let gap = 6;
    let mut out = RgbaImage::from_pixel(cols * w + (cols + 1) * gap, rows * (h + 20) + (rows + 1) * gap, image::Rgba([24, 24, 24, 255]));
    for (i, (img, t)) in shots.iter().enumerate() {
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let (x, y) = (gap + c * (w + gap), gap + r * (h + 20 + gap));
        image::imageops::replace(&mut out, img, x as i64, (y + 20) as i64);
        let secs = *t as f64 / S;
        let label = format!("{}:{:04.1}", (secs / 60.0) as u32, secs % 60.0);
        let mut pm = tiny_skia::Pixmap::new(out.width(), out.height()).ok_or("too big")?;
        pm.data_mut().copy_from_slice(out.as_raw());
        crate::editor::draw_text(&mut pm, crate::icons::geo::Pos2::new(x as f32 + 2.0, y as f32 + 1.0), &label, crate::icons::geo::Color32::from_rgb(230, 230, 230), 14.0, false);
        out = RgbaImage::from_raw(out.width(), out.height(), pm.data().to_vec()).ok_or("too big")?;
    }
    crate::imgtools::save(&out, to, 100)?;
    Ok(format!("{} pictures from a {:.1} s video.", shots.len(), length as f64 / S))
}

/// Keep `start`..`end` seconds of a GIF (0 = to the end). Pictures are taken as the GIF shows them.
pub fn gif_trim(from: &Path, to: &Path, start: f64, end: f64) -> Result<String, String> {
    let file = std::io::BufReader::new(std::fs::File::open(from).map_err(|e| e.to_string())?);
    let frames = image::codecs::gif::GifDecoder::new(file).map_err(|e| e.to_string())?.into_frames();
    let (start, end) = ((start * S) as i64, if end > start { (end * S) as i64 } else { i64::MAX });
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let (mut at, mut all, mut kept, mut last) = (0i64, 0, 0, 0i64);
    // One picture at a time: all of a long GIF take gigabytes.
    for f in frames {
        let f = f.map_err(|e| e.to_string())?;
        all += 1;
        let (n, d) = f.delay().numer_denom_ms();
        let len = (n as i64 * 10_000) / d.max(1) as i64;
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
        r.push(&bgrx(img), t)?;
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

    /// A made-up 3-second video with sound: trimmed without encoding again, made into a GIF and a
    /// sheet. Everything off screen in the temp folder.
    #[test]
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
        let wmv = dir.join("other.wmv");
        {
            let _s = mf::Session::start().unwrap();
            mf::transcode(&src, &wmv, mf::Codec::Wmv, 0.4, 0, 0, 0, true, &Default::default()).unwrap();
        }
        let (mut times, mut samples) = (Vec::new(), 0);
        playback::play(&wmv, 1.0, |t, out| {
            match out {
                playback::Output::Picture { width, height, bgra } => {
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
        export(&wmv, "mp4", 1.0, 2.0, true, &mf::Edit { crop: Some((0, 0, 48, 48)), ..Default::default() }).unwrap();
        // 0.5 to 2.5 s without 1 to 1.5 s, the left half of the picture: the pictures and the
        // sound after the cut come right after those before it.
        let edit = mf::Edit { crop: Some((0, 20, 160, 100)), skip: Some((10_000_000, 15_000_000)), ..Default::default() };
        for (name, sound) in [("in (edited).mp4", true), ("in (edited 2).mp4", false), ("in (edited).gif", true)] {
            let to = export(&src, &name[name.len() - 3..], 0.5, 2.5, sound, &edit).unwrap();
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

#[cfg(windows)]
pub(crate) mod playback {
    //! Content probing, track selection and decoding. The output sink supplies the
    //! clock and device, keeping the codecs independent of the window and OS.
    use crate::gpu::Yuv;
    use rust_h264::{
        decoder::Frame,
        nal::{parse_avcc, parse_avcc_config, parse_sps_info},
        threading::ThreadedDecoder,
    };
    use std::{collections::VecDeque, path::Path};
    use symphonia::core::{
        codecs::video::well_known::{extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264},
        formats::{probe::Hint, FormatReader, SeekMode, SeekTo, TrackType},
        io::MediaSourceStream,
        units::{TimeBase, Timestamp},
    };

    pub struct Audio {
        pub samples: Vec<i16>,
        pub channels: u16,
        pub rate: u32,
    }

    pub enum Output {
        Picture { width: u32, height: u32, bgra: Vec<u8> },
        Sound(Audio),
        SilentTrack,
        Progress,
    }

    /// Planar YUV to GPUI's BGRA pixels, in the colours the video means.
    fn convert(frame: Frame, colours: Yuv) -> Result<Output, String> {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || u64::from(w) * u64::from(h) > 33_554_432 {
            return Err("Unsupported video dimensions".into());
        }
        let eight = |plane: Vec<u8>| if frame.bit_depth == 8 { plane } else { plane.chunks_exact(2).map(|p| (u16::from_le_bytes([p[0], p[1]]) + 2 >> 2).min(255) as u8).collect() };
        let (cw, half) = (frame.chroma_width() as usize, frame.chroma_height() < h);
        let (ys, us, vs) = (eight(frame.y), eight(frame.u), eight(frame.v));
        let mut bgra = vec![0; (w * h * 4) as usize];
        for (n, (y, out)) in ys.chunks_exact(w as usize).zip(bgra.chunks_exact_mut(w as usize * 4)).enumerate() {
            let c = if half { n / 2 } else { n } * cw;
            colours.row(y, &us[c..c + cw], &vs[c..c + cw], out);
        }
        Ok(Output::Picture {
            width: w,
            height: h,
            bgra,
        })
    }

    /// A picture that needs no earlier one (an IDR).
    fn is_key(data: &[u8], length: usize) -> bool {
        let mut at = 0;
        while let Some(head) = data.get(at..at + length) {
            let size = head.iter().fold(0usize, |n, b| n << 8 | *b as usize);
            if data.get(at + length).is_some_and(|b| b & 0x1F == 5) {
                return true;
            }
            at = at.saturating_add(length).saturating_add(size);
        }
        false
    }

    fn reader(path: &Path) -> Result<Box<dyn FormatReader>, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).map_err(|e| format!("Unsupported container: {e}"))
    }

    /// A reader at the last key picture at or before `start` seconds, if one is found. It's a new
    /// one: an MP4 reader that came to the end of the file once fails when it gets there again.
    fn jump(path: &Path, mut reader: Box<dyn FormatReader>, id: u32, clock: TimeBase, length: usize, start: f64) -> Result<(Box<dyn FormatReader>, bool), String> {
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
                if is_key(&packet.data, length) {
                    key = Some(packet.pts);
                }
            }
            if let Some(ts) = key {
                let mut fresh = self::reader(path)?;
                if fresh.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: id }).is_ok() {
                    return Ok((fresh, true));
                }
                break;
            }
        }
        Ok((self::reader(path)?, false))
    }

    /// H.264 with more pixels than this takes three times the processor's work here, so Windows plays it.
    /// (u32::MAX: the decoder here plays every size.)
    const LARGE: u32 = 1280 * 720;
    const TOO_LARGE: &str = "Too large for the decoder here";

    /// Play with the decoder here, or with Windows' own for what it can't read and for large
    /// video. Stops when the receiver is dropped or replaced.
    pub fn play(path: &Path, start: f64, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let shown = std::cell::Cell::new(false);
        let mut emit = |t, out| {
            shown.set(shown.get() || matches!(out, Output::Picture { .. }));
            emit(t, out)
        };
        let here = play_here(path, start, LARGE, &mut emit);
        let large = matches!(&here, Err(e) if e == TOO_LARGE);
        if here.is_ok() || shown.get() {
            return here;
        }
        let windows = crate::rec_native::mf::play(path, start, &mut emit);
        if windows.is_err() && large && !shown.get() {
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
        let config = parse_avcc_config(&extra.data)?;
        let length = config.length_size;
        let says = config.sps_nals.first().and_then(|n| parse_sps_info(n).ok()).ok_or("Missing AVC configuration")?;
        // More than four at a time cost more work and memory for little speed. Pictures wait for
        // earlier ones only as long as the file says they must (it may not say: 16, the most there is).
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let mut decoder = ThreadedDecoder::with_max_depth(threads, says.max_reorder_frames.map_or(16, |n| n as usize));
        for nal in config.sps_nals.iter().chain(config.pps_nals.iter()) {
            decoder.decode_nal(nal).map_err(|e| format!("{e:?}"))?;
        }
        let colours = Yuv::new(says.matrix, says.full_range, says.height);
        let audio_track = reader.default_track(TrackType::Audio);
        let mut audio = audio_track.and_then(|t| {
            let params = t.codec_params.as_ref()?.audio()?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &Default::default())
                .ok()?;
            Some((t.id, t.time_base?, decoder))
        });
        if audio_track.is_some() && audio.is_none() && !emit(start, Output::SilentTrack) {
            return Ok(());
        }
        // After a jump, pictures before the key picture can't be decoded.
        let mut keyed = true;
        if start > 0. {
            let (there, at_key) = jump(path, reader, id, clock, length, start)?;
            (reader, keyed) = (there, !at_key);
        }
        let mut sounds = VecDeque::<(f64, Audio)>::new();
        let mut count = 0;
        // The last picture before `start`: the one to show when no other comes after it.
        let mut before = None;
        let mut show = |frame: Frame, pts: f64, sounds: &mut VecDeque<(f64, Audio)>| -> Result<bool, String> {
            if pts < start {
                before = Some(frame);
                return Ok(emit(pts, Output::Progress));
            }
            count += 1;
            while sounds.front().is_some_and(|(t, _)| *t <= pts + 0.10) {
                let (time, block) = sounds.pop_front().unwrap();
                if !emit(time, Output::Sound(block)) {
                    return Ok(false);
                }
            }
            Ok(emit(pts, convert(frame, colours)?))
        };
        // The callback for progress also services cancellation while seeking.
        // Some demuxers supply decode-order times even for B frames. The decoder
        // already emits display order, so pair it with the earliest outstanding PTS.
        let mut stamps = VecDeque::<f64>::new();
        let mut last = 0.;
        let mut decoded = 0;
        while let Some(packet) = reader.next_packet().map_err(|e| e.to_string())? {
            if packet.track_id == id {
                keyed = keyed || is_key(&packet.data, length);
                if !keyed {
                    continue;
                }
                let pts = clock.calc_time_saturating(packet.pts).as_secs_f64();
                if stamps.len() >= 256 {
                    return Err("Too many packets without a picture".into());
                }
                stamps.insert(stamps.partition_point(|t| *t <= pts), pts);
                last = pts;
                for nal in parse_avcc(&packet.data, length) {
                    for frame in decoder.decode_nal(&nal).map_err(|e| format!("{e:?}"))? {
                        decoded += 1;
                        if !show(frame, stamps.pop_front().unwrap_or(pts), &mut sounds)? {
                            return Ok(());
                        }
                    }
                }
            } else if let Some((aid, base, dec)) = audio.as_mut() {
                if packet.track_id != *aid {
                    continue;
                }
                let t = base.calc_time_saturating(packet.pts).as_secs_f64();
                if t < start || sounds.len() >= 512 {
                    continue;
                }
                if let Ok(buf) = dec.decode(&packet) {
                    let mut samples = vec![0i16; buf.samples_interleaved()];
                    buf.copy_to_slice_interleaved(&mut samples);
                    sounds.push_back((
                        t,
                        Audio {
                            samples,
                            rate: buf.spec().rate(),
                            channels: buf.spec().channels().count() as u16,
                        },
                    ));
                }
            }
        }
        for frame in decoder.flush() {
            decoded += 1;
            if !show(frame, stamps.pop_front().unwrap_or(last), &mut sounds)? {
                return Ok(());
            }
        }
        if decoded == 0 {
            return Err("No decodable frames".into());
        }
        if count == 0 {
            let last = before.ok_or("Past the end of the video")?;
            if !emit(start, convert(last, colours)?) {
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
    mod tests {
        use super::*;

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
                let done = if windows { crate::rec_native::mf::play(&file, 2.9, emit) } else { play_here(&file, 2.9, u32::MAX, emit) };
                assert_eq!((done, times), (Ok(()), vec![2.9]), "with Windows' decoder: {windows}");
            }
            let _ = std::fs::remove_file(&file);
        }

        /// Windows plays large H.264: the same pictures at the same times as the decoder here.
        #[test]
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
                    if let Output::Picture { width, height, bgra } = out {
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

        /// A one-picture H.264 file with exactly these colours in it (unpacked blocks, nothing lost),
        /// that says it uses `matrix` (1: BT.709, 6: BT.601, 2: it doesn't say) and maybe full range.
        fn exact_video(file: &Path, w: u32, h: u32, colours: &[[u8; 3]], matrix: u32, k: (f64, f64), full: bool) {
            use windows::Win32::Media::MediaFoundation::*;
            struct Bits(Vec<u8>, u32);
            impl Bits {
                fn put(&mut self, v: u32, n: u32) {
                    for i in (0..n).rev() {
                        if self.1 % 8 == 0 {
                            self.0.push(0);
                        }
                        *self.0.last_mut().unwrap() |= ((v >> i & 1) as u8) << (7 - self.1 % 8);
                        self.1 += 1;
                    }
                }
                fn ue(&mut self, v: u32) {
                    let n = 32 - (v + 1).leading_zeros();
                    self.put(0, n - 1);
                    self.put(v + 1, n);
                }
                /// With a start code, and what looks like one inside broken up.
                fn nal(mut self, head: u8) -> Vec<u8> {
                    self.put(1, 1);
                    let mut out = vec![0, 0, 0, 1, head];
                    let mut zeros = 0;
                    for b in self.0 {
                        if zeros == 2 && b <= 3 {
                            out.push(3);
                            zeros = 0;
                        }
                        zeros = if b == 0 { zeros + 1 } else { 0 };
                        out.push(b);
                    }
                    out
                }
            }
            let new = || Bits(Vec::new(), 0);
            let mut sps = new();
            [66, 0xC0, 51].iter().for_each(|&v| sps.put(v, 8));
            [0, 0, 2, 1].iter().for_each(|&v| sps.ue(v));
            sps.put(0, 1);
            [w / 16 - 1, h / 16 - 1].iter().for_each(|&v| sps.ue(v));
            // Whole pictures, no crop, then what it says about its colours.
            sps.put(0b110_1_00_1, 7);
            sps.put(5, 3);
            sps.put(full as u32, 1);
            sps.put(1, 1);
            [matrix, matrix, matrix].iter().for_each(|&v| sps.put(v, 8));
            sps.put(0, 6);
            let mut pps = new();
            [0, 0].iter().for_each(|&v| pps.ue(v));
            pps.put(0, 2);
            [0, 0, 0].iter().for_each(|&v| pps.ue(v));
            pps.put(0, 3);
            [0, 0, 0].iter().for_each(|&v| pps.ue(v));
            pps.put(0, 3);
            let mut slice = new();
            [0, 7, 0].iter().for_each(|&v| slice.ue(v));
            slice.put(0, 4);
            slice.ue(0);
            slice.put(0, 2);
            slice.ue(0);
            let (kr, kb) = k;
            let yuv: Vec<[u8; 3]> = colours
                .iter()
                .map(|c| {
                    let [r, g, b] = c.map(|v| v as f64 / 255.);
                    let y = kr * r + (1. - kr - kb) * g + kb * b;
                    let (u, v) = ((b - y) / (2. - 2. * kb), (r - y) / (2. - 2. * kr));
                    let (low, ys, cs) = if full { (0., 255., 255.) } else { (16., 219., 224.) };
                    [low + ys * y, 128. + cs * u, 128. + cs * v].map(|v| v.round() as u8)
                })
                .collect();
            for mb in 0..w / 16 * (h / 16) {
                let c = yuv[((mb % (w / 16)) as usize * colours.len()) / (w / 16) as usize];
                slice.ue(25);
                while slice.1 % 8 != 0 {
                    slice.put(0, 1);
                }
                for (v, n) in c.into_iter().zip([256, 64, 64]) {
                    slice.0.extend(std::iter::repeat_n(v, n));
                    slice.1 += n as u32 * 8;
                }
            }
            let head = [sps.nal(0x67), pps.nal(0x68)].concat();
            let data = [&head[..], &slice.nal(0x65)].concat();
            unsafe {
                let t = MFCreateMediaType().unwrap();
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
                t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).unwrap();
                t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64).unwrap();
                t.SetUINT64(&MF_MT_FRAME_RATE, 30 << 32 | 1).unwrap();
                t.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &head).unwrap();
                let out = MFCreateSinkWriterFromURL(&windows::core::HSTRING::from(file.as_os_str()), None, None).unwrap();
                let stream = out.AddStream(&t).unwrap();
                out.SetInputMediaType(stream, &t, None).unwrap();
                out.BeginWriting().unwrap();
                for i in 0..3 {
                    let buf = MFCreateMemoryBuffer(data.len() as u32).unwrap();
                    let mut p = std::ptr::null_mut();
                    buf.Lock(&mut p, None, None).unwrap();
                    std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                    buf.Unlock().unwrap();
                    buf.SetCurrentLength(data.len() as u32).unwrap();
                    let s = MFCreateSample().unwrap();
                    s.AddBuffer(&buf).unwrap();
                    s.SetSampleTime(i * 333_333).unwrap();
                    s.SetSampleDuration(333_333).unwrap();
                    s.SetUINT32(&MFSampleExtension_CleanPoint, 1).unwrap();
                    out.WriteSample(stream, &s).unwrap();
                }
                out.Finalize().unwrap();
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
                            if let Output::Picture { width, bgra, .. } = out {
                                check(how, width, &bgra, true);
                                return false;
                            }
                            true
                        };
                        play_here(&file, 0., u32::MAX, |_, out| one("the decoder here", out)).unwrap();
                        mf::play(&file, 0., |_, out| one("Windows", out)).unwrap();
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
                play(Path::new(&path), 0., |time, output| {
                    match output {
                        Output::Picture { width, height, bgra } => {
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
            play(Path::new("tests/media/b-frames.mp4"), 0.7, |_, out| {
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
