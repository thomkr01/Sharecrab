//! The video converter (ShareX's Video converter): a video to another kind of file. MP4 (H.264 or
//! H.265), WMV, GIF, animated WebP and animated PNG are made by Sharecrab itself through Windows'
//! encoders and its own writers. WebM (VP9 or VP8), AV1 and Xvid have no encoder in Windows; they
//! are made with ffmpeg when there is one on this PC (ShareX's own copy is found), as ShareX's
//! converter does for every format.

use crate::rec_native::mf;
use std::path::{Path, PathBuf};

const S: f64 = 10_000_000.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    H264,
    X264,
    H265,
    Wmv,
    Gif,
    WebP,
    Apng,
    Vp9,
    Vp8,
    Av1,
    Xvid,
}

impl Format {
    pub const ALL: [Format; 11] = [Format::H264, Format::X264, Format::H265, Format::Wmv, Format::Gif, Format::WebP, Format::Apng, Format::Vp9, Format::Vp8, Format::Av1, Format::Xvid];

    pub fn label(self) -> &'static str {
        match self {
            Format::H264 => "MP4 (H.264)",
            Format::X264 => "MP4 (H.264, x264) \u{2014} with ffmpeg, smallest files, as ShareX",
            Format::H265 => "MP4 (H.265 / HEVC, smaller)",
            Format::Wmv => "WMV (Windows Media)",
            Format::Gif => "GIF",
            Format::WebP => "WebP (animated, every colour exact)",
            Format::Apng => "PNG (animated, every colour exact)",
            Format::Vp9 => "WebM (VP9) \u{2014} with ffmpeg",
            Format::Vp8 => "WebM (VP8) \u{2014} with ffmpeg",
            Format::Av1 => "MP4 (AV1) \u{2014} with ffmpeg",
            Format::Xvid => "AVI (Xvid) \u{2014} with ffmpeg",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::H264 | Format::X264 | Format::H265 | Format::Av1 => "mp4",
            Format::Wmv => "wmv",
            Format::Gif => "gif",
            Format::WebP => "webp",
            Format::Apng => "png",
            Format::Vp9 | Format::Vp8 => "webm",
            Format::Xvid => "avi",
        }
    }

    pub fn needs_ffmpeg(self) -> bool {
        matches!(self, Format::X264 | Format::Vp9 | Format::Vp8 | Format::Av1 | Format::Xvid)
    }

    /// Made from pictures taken a number of times a second (no sound).
    pub fn animation(self) -> bool {
        matches!(self, Format::Gif | Format::WebP | Format::Apng)
    }
}

/// Quality levels: name, bits per pixel for Windows' encoders, and ffmpeg's quality numbers for
/// VP9, VP8, AV1 (lower is better), Xvid (-q:v) and x264 (CRF; ShareX's default is 23).
pub const QUALITY: [(&str, f64, [u32; 5]); 4] = [
    ("Small", 0.05, [40, 30, 44, 8, 28]),
    ("Good", 0.1, [33, 18, 36, 5, 23]),
    ("High", 0.2, [27, 10, 29, 3, 20]),
    ("Best", 0.4, [20, 4, 22, 2, 17]),
];

pub struct Options {
    pub format: Format,
    pub quality: usize,
    /// 0 = as it is.
    pub width: u32,
    /// Seconds; `end` <= `start` = to the end.
    pub start: f64,
    pub end: f64,
    /// Pictures a second for GIF, WebP and PNG.
    pub fps: f64,
    pub sound: bool,
    pub ffmpeg: Option<PathBuf>,
}

/// Convert `from` into `to`; says what was made.
pub fn convert(from: &Path, to: &Path, o: &Options) -> Result<String, String> {
    let (bpp, ff_q) = {
        let q = QUALITY[o.quality.min(3)];
        (q.1, q.2)
    };
    match o.format {
        Format::H264 | Format::H265 | Format::Wmv => {
            let codec = match o.format {
                Format::H265 => mf::Codec::Hevc,
                Format::Wmv => mf::Codec::Wmv,
                _ => mf::Codec::H264,
            };
            let _s = mf::Session::start()?;
            let end = if o.end > o.start { (o.end * S) as i64 } else { 0 };
            let t = mf::transcode(from, to, codec, bpp, o.width, (o.start * S) as i64, end, o.sound, &mf::Edit::default())?;
            Ok(format!(
                "{} \u{00D7} {} at {} pictures a second, {:.1} s, {} kbps{}. Encoder: {}.",
                t.width,
                t.height,
                t.fps,
                t.length as f64 / S,
                t.kbps,
                if t.sound { ", with sound" } else { ", no sound" },
                t.encoder
            ))
        }
        Format::Gif | Format::WebP | Format::Apng => {
            let secs = if o.end > o.start { o.end - o.start } else { 0.0 };
            let mut rec: Option<crate::gifrec::GifRecorder> = None;
            let (mut end, mut count) = (0i64, 0u32);
            let fps = o.fps.clamp(1.0, 60.0);
            crate::vidtools::frames(from, o.start, secs, fps, o.width, None, |img, t| {
                let r = match rec.as_mut() {
                    Some(r) => r,
                    None if o.format == Format::Gif => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
                    None => rec.insert(crate::gifrec::GifRecorder::for_exact(img.width(), img.height())?),
                };
                let px: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
                r.push(&px, t)?;
                end = t + (S / fps) as i64;
                count += 1;
                Ok(())
            })?;
            let mut rec = rec.ok_or("no pictures in that part of the video")?;
            match o.format {
                Format::Gif => rec.finish(to, end, true)?,
                Format::WebP => rec.finish_exact(to, end, &std::sync::atomic::AtomicBool::new(false))?,
                _ => rec.finish_apng(to, end)?,
            };
            Ok(format!("{count} pictures, {:.1} s, no sound.", end as f64 / S))
        }
        Format::X264 | Format::Vp9 | Format::Vp8 | Format::Av1 | Format::Xvid => {
            let ff = o.ffmpeg.as_deref().ok_or("This kind needs ffmpeg, and none was found on this PC. Choose it in Settings \u{203A} Screen recording, or pick MP4, WMV, GIF, WebP or PNG, which Sharecrab makes itself.")?;
            let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into()];
            if o.start > 0.0 {
                args.extend(["-ss".into(), format!("{:.3}", o.start)]);
            }
            args.extend(["-i".into(), from.display().to_string()]);
            if o.end > o.start {
                args.extend(["-t".into(), format!("{:.3}", o.end - o.start)]);
            }
            if o.width > 0 {
                args.extend(["-vf".into(), format!("scale='min({},iw)':-2:flags=lanczos", o.width)]);
            }
            let v: Vec<String> = match o.format {
                Format::X264 => vec!["-c:v", "libx264", "-crf", &ff_q[4].to_string(), "-preset", "medium", "-pix_fmt", "yuv420p", "-movflags", "+faststart"].into_iter().map(String::from).collect(),
                Format::Vp9 => vec!["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", &ff_q[0].to_string(), "-row-mt", "1", "-pix_fmt", "yuv420p"].into_iter().map(String::from).collect(),
                Format::Vp8 => vec!["-c:v", "libvpx", "-b:v", "50M", "-crf", &ff_q[1].to_string(), "-qmin", "0", "-pix_fmt", "yuv420p"].into_iter().map(String::from).collect(),
                Format::Av1 => vec!["-c:v", "libsvtav1", "-crf", &ff_q[2].to_string(), "-preset", "8", "-pix_fmt", "yuv420p"].into_iter().map(String::from).collect(),
                _ => vec!["-c:v", "libxvid", "-q:v", &ff_q[3].to_string(), "-pix_fmt", "yuv420p"].into_iter().map(String::from).collect(),
            };
            args.extend(v);
            if o.sound {
                let a: &[&str] = match o.format {
                    Format::Vp9 | Format::Vp8 => &["-c:a", "libopus", "-b:a", "160k"],
                    Format::Av1 | Format::X264 => &["-c:a", "aac", "-b:a", "192k"],
                    _ => &["-c:a", "libmp3lame", "-b:a", "192k"],
                };
                args.extend(a.iter().map(|s| s.to_string()));
            } else {
                args.push("-an".into());
            }
            args.push(to.display().to_string());
            let mut cmd = std::process::Command::new(ff);
            cmd.args(&args).stdin(std::process::Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // no console window
            }
            let out = cmd.output().map_err(|e| format!("ffmpeg didn't start: {e}"))?;
            if !out.status.success() || !to.is_file() {
                let msg = String::from_utf8_lossy(&out.stderr);
                return Err(format!("ffmpeg couldn't make it: {}", msg.lines().last().unwrap_or("no reason given")));
            }
            Ok(format!("Made with ffmpeg ({}), quality {}.", ff.display(), QUALITY[o.quality.min(3)].0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up 2-second video with sound, off screen, into every kind Sharecrab makes itself
    /// (and the ffmpeg kinds when ffmpeg is here): each file opens again with the right size.
    #[test]
    fn converts_to_every_kind() {
        let dir = std::env::temp_dir().join(format!("sharecrab-convert-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.mp4");
        let (w, h) = (320u32, 180u32);
        {
            // Moving colours and a tone, 2 s at 30 pictures a second.
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, w, h, 30, 3000, 1).unwrap();
            for i in 0..60i64 {
                let px: Vec<u8> = (0..w * h).flat_map(|p| [(i * 4) as u8, ((p % w) / 2) as u8, 128, 255]).collect();
                wr.write(&px, i * 333_333, 333_333).unwrap();
                let tone: Vec<i16> = (0..1600).flat_map(|k| {
                    let v = ((k as f32 * 0.05).sin() * 8000.0) as i16;
                    [v, v]
                })
                .collect();
                wr.write_audio(0, i as u64 * 1600, &tone).unwrap();
            }
            wr.finish().unwrap();
        }
        let ff = crate::record::find_ffmpeg("");
        for f in Format::ALL {
            if f.needs_ffmpeg() && ff.is_none() {
                continue;
            }
            let to = dir.join(format!("out {:?}.{}", f, f.ext()));
            let o = Options { format: f, quality: 1, width: 160, start: 0.5, end: 1.5, fps: 10.0, sound: true, ffmpeg: ff.clone() };
            let said = convert(&src, &to, &o).unwrap_or_else(|e| panic!("{f:?}: {e}"));
            eprintln!("{f:?}: {said} ({} bytes)", std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0));
            assert!(std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0) > 500, "{f:?}");
            match f {
                Format::H264 | Format::X264 | Format::H265 | Format::Wmv => {
                    let _s = mf::Session::start().unwrap();
                    let mut first = None;
                    let mut n = 0;
                    mf::decode(&to, |_, w, h, _| {
                        first.get_or_insert((w, h));
                        n += 1;
                    })
                    .unwrap();
                    assert_eq!(first, Some((160, 90)), "{f:?}");
                    // One second at 30 a second.
                    assert!((27..=33).contains(&n), "{f:?}: {n} pictures");
                    let len = mf::duration(&to).unwrap_or(0) as f64 / S;
                    assert!((0.9..1.15).contains(&len), "{f:?}: {len} s");
                }
                Format::Apng => {
                    let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&to).unwrap()));
                    let r = d.read_info().unwrap();
                    let info = r.info();
                    assert_eq!((info.width, info.height), (160, 90));
                    assert_eq!(info.animation_control().map(|a| a.num_frames), Some(10));
                }
                Format::Gif | Format::WebP => {
                    let img = image::open(&to).unwrap();
                    assert_eq!((img.width(), img.height()), (160, 90), "{f:?}");
                }
                _ => {}
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
