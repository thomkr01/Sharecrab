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
/// made at most `width` wide. Each with its time in 100 ns from the first.
pub(crate) fn frames(from: &Path, start: f64, secs: f64, fps: f64, width: u32, mut each: impl FnMut(RgbaImage, i64) -> Result<(), String>) -> Result<(), String> {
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
        let Some(img) = RgbaImage::from_raw(w, h, rgba) else { return true };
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
pub fn to_gif(from: &Path, to: &Path, start: f64, secs: f64, fps: f64, width: u32) -> Result<String, String> {
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let mut end = 0i64;
    let mut count = 0;
    frames(from, start, secs, fps, width, |img, t| {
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
        frames(from, at, 0.5, 1.0, 480, |img, t| {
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
    let frames = image::codecs::gif::GifDecoder::new(file).map_err(|e| e.to_string())?.into_frames().collect_frames().map_err(|e| e.to_string())?;
    let (start, end) = ((start * S) as i64, if end > start { (end * S) as i64 } else { i64::MAX });
    let mut rec: Option<crate::gifrec::GifRecorder> = None;
    let (mut at, mut kept, mut last) = (0i64, 0, 0i64);
    for f in &frames {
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
    Ok(format!("{kept} of {} pictures kept, {:.2} s.", frames.len(), last as f64 / S))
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
        eprintln!("{}", to_gif(&src, &gif, 0.5, 1.0, 10.0, 160).unwrap());
        let n = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(&gif).unwrap())).unwrap().into_frames().count();
        assert!((8..=11).contains(&n), "{n} pictures");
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
    use rust_h264::{
        decoder::{Frame, OrderedDecoder},
        nal::{parse_avcc, parse_avcc_config},
    };
    use std::{collections::VecDeque, path::Path};
    use symphonia::core::{
        codecs::video::well_known::{extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264},
        formats::{probe::Hint, TrackType},
        io::MediaSourceStream,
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

    // Convert planar limited-range BT.601/709 YUV to GPUI's BGRA pixels.
    fn convert(frame: Frame) -> Result<Output, String> {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || u64::from(w) * u64::from(h) > 33_554_432 {
            return Err("Unsupported video dimensions".into());
        }
        let (rv, gu, gv, bu) = if h >= 720 {
            (459, 55, 136, 541)
        } else {
            (409, 100, 208, 516)
        };
        let shift = frame.bit_depth - 8;
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        let clip = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u8;
        for y in 0..h {
            let chroma_row = y * frame.chroma_height() / h * frame.chroma_width();
            for x in 0..w {
                let i = (chroma_row + x / 2) as usize;
                let l = 298 * ((frame.sample(&frame.y, (y * w + x) as usize) >> shift) as i32 - 16);
                let u = (frame.sample(&frame.u, i) >> shift) as i32 - 128;
                let v = (frame.sample(&frame.v, i) >> shift) as i32 - 128;
                bgra.extend_from_slice(&[clip(l + bu * u), clip(l - gu * u - gv * v), clip(l + rv * v), 255]);
            }
        }
        Ok(Output::Picture {
            width: w,
            height: h,
            bgra,
        })
    }

    /// Stop when the receiver is dropped or replaced. Decode from the start when
    /// jumping, since an arbitrary compressed sample may reference earlier frames.
    pub fn play(path: &Path, start: f64, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let mut reader = symphonia::default::get_probe()
            .probe(&Hint::new(), source, Default::default(), Default::default())
            .map_err(|e| format!("Unsupported container: {e}"))?;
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
        let mut decoder = OrderedDecoder::<f64>::new();
        for nal in config.sps_nals.iter().chain(config.pps_nals.iter()) {
            decoder.decode_nal_with_meta(nal, 0.).map_err(|e| format!("{e:?}"))?;
        }
        let audio_track = reader.default_track(TrackType::Audio);
        let mut audio = audio_track.and_then(|t| {
            let params = t.codec_params.as_ref()?.audio()?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &Default::default())
                .ok()?;
            Some((t.id, t.time_base?, decoder))
        });
        if audio_track.is_some() && audio.is_none() {
            emit(start, Output::SilentTrack);
        }
        let mut sounds = VecDeque::<(f64, Audio)>::new();
        let mut count = 0;
        let mut show = |frame: Frame, pts: f64, sounds: &mut VecDeque<(f64, Audio)>| -> Result<bool, String> {
            if pts < start {
                return Ok(emit(pts, Output::Progress));
            }
            count += 1;
            while sounds.front().is_some_and(|(t, _)| *t <= pts + 0.10) {
                let (time, block) = sounds.pop_front().unwrap();
                if !emit(time, Output::Sound(block)) {
                    return Ok(false);
                }
            }
            Ok(emit(pts, convert(frame)?))
        };
        // The callback for progress also services cancellation while seeking.
        // Some demuxers supply decode-order times even for B frames. OrderedDecoder
        // already emits display order, so pair it with the earliest outstanding PTS.
        let mut stamps = VecDeque::<f64>::new();
        let mut decoded = 0;
        while let Some(packet) = reader.next_packet().map_err(|e| e.to_string())? {
            if packet.track_id == id {
                let pts = clock.calc_time_saturating(packet.pts).as_secs_f64();
                if stamps.len() >= 256 {
                    return Err("Too many packets without a picture".into());
                }
                stamps.insert(stamps.partition_point(|t| *t <= pts), pts);
                for nal in parse_avcc(&packet.data, length) {
                    for (frame, t) in decoder.decode_nal_with_meta(&nal, pts).map_err(|e| format!("{e:?}"))? {
                        decoded += 1;
                        if !show(frame, stamps.pop_front().unwrap_or(t), &mut sounds)? {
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
        for (frame, t) in decoder.flush_with_meta() {
            decoded += 1;
            if !show(frame, stamps.pop_front().unwrap_or(t), &mut sounds)? {
                return Ok(());
            }
        }
        if decoded == 0 {
            return Err("No decodable frames".into());
        }
        if count == 0 {
            return Err("Past the end of the video".into());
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
