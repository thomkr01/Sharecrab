//! The video converter: a video to another kind of file. MP4 (H.264 or
//! H.265), WebM (VP9), WMV, GIF, animated WebP and animated PNG are made by Sharecrab itself through
//! Windows' encoders and its own writers. So is AV1 when the graphics card makes it. Windows has no
//! other encoder for AV1: without one it's made with ffmpeg when there is one on this PC (also one
//! that came with ShareX). On Linux Sharecrab's own encoders make all but H.265 and WMV, and H.264 only in
//! builds with it.

use crate::movie::WEBM_ONLY;
use crate::rec_native::mf;
use std::path::{Path, PathBuf};

const S: f64 = 10_000_000.0;

/// Where ffmpeg is (used for AV1 when the graphics card can't make it): the setting, next to this program, or on PATH.
pub fn find_ffmpeg(setting: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if !setting.trim().is_empty() {
        let p = PathBuf::from(setting.trim());
        return p.is_file().then_some(p);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let p = dir.join(exe);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        if let Some(p) = std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    // An ffmpeg that's already on this PC: ShareX's own copy (no second download needed),
    // or one installed with winget.
    let mut places: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(v) = std::env::var_os(var) {
            places.push(PathBuf::from(v).join("ShareX").join(exe));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        places.push(local.join("Programs").join("ShareX").join(exe));
        places.push(local.join("Microsoft").join("WinGet").join("Links").join(exe));
    }
    places.into_iter().find(|p| p.is_file())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    H264,
    H265,
    #[cfg(windows)]
    Wmv,
    Gif,
    WebP,
    Apng,
    Vp9,
    Av1,
}

impl Format {
    /// (On Linux nothing makes WMV, and H.265 only when it's built in.)
    pub const ALL: &[Format] = &[
        #[cfg(any(windows, feature = "h264"))]
        Format::H264,
        #[cfg(any(windows, feature = "hevc"))]
        Format::H265,
        #[cfg(windows)]
        Format::Wmv,
        Format::Gif,
        Format::WebP,
        Format::Apng,
        Format::Vp9,
        Format::Av1,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::H264 => "MP4 (H.264)",
            Format::H265 => "MP4 (H.265 / HEVC, smaller)",
            #[cfg(windows)]
            Format::Wmv => "WMV (Windows Media)",
            Format::Gif => "GIF",
            Format::WebP => "WebP (animated, every colour exact)",
            Format::Apng => "PNG (animated, every colour exact)",
            Format::Vp9 => "WebM (VP9)",
            Format::Av1 => "MP4 (AV1, smallest)",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::H264 | Format::H265 | Format::Av1 => "mp4",
            #[cfg(windows)]
            Format::Wmv => "wmv",
            Format::Gif => "gif",
            Format::WebP => "webp",
            Format::Apng => "png",
            Format::Vp9 => "webm",
        }
    }

    /// The kinds the video editor saves in.
    pub const EDITED: [Format; 4] = [Format::H264, Format::H265, Format::Vp9, Format::Gif];

    /// What a video is saved as when nothing else is chosen.
    pub const USUAL: Format = if WEBM_ONLY { Format::Vp9 } else { Format::H264 };

    /// The one of `EDITED` kept under this name in the settings; the usual one for one not known.
    pub fn named(name: &str) -> Format {
        Format::EDITED.into_iter().find(|f| format!("{f:?}") == name).unwrap_or(Format::USUAL)
    }

    /// A few words to choose by.
    pub fn note(self) -> &'static str {
        match self {
            Format::H264 => "Plays everywhere",
            Format::H265 => "Smaller file, newer players",
            Format::Vp9 => "For websites",
            Format::Gif => "Short clips, no sound",
            _ => "",
        }
    }

    /// Whether this PC can make it. (While that's being found out, `then` runs when it is.)
    pub fn possible(self, then: impl FnOnce() + Send + 'static) -> bool {
        match self {
            Format::H265 => mf::H265.ask(then) != Some(None),
            Format::H264 => !WEBM_ONLY,
            _ => true,
        }
    }

    /// How Sharecrab's own transcoder makes it, at this quality (of `QUALITY`). None: another way.
    pub fn transcoder(self, quality: usize) -> Option<mf::Kind> {
        let (_, bpp, vp9, _) = QUALITY[quality.min(3)];
        Some(match self {
            Format::H264 => mf::Kind::Windows(mf::Codec::H264, bpp),
            Format::H265 => mf::Kind::Windows(mf::Codec::Hevc, bpp),
            #[cfg(windows)]
            Format::Wmv => mf::Kind::Windows(mf::Codec::Wmv, bpp),
            Format::Av1 => mf::Kind::Windows(mf::Codec::Av1, bpp),
            Format::Vp9 => mf::Kind::WebM(vp9),
            Format::Gif | Format::WebP | Format::Apng => return None,
        })
    }

    /// None: not known yet, and `then` runs when it is.
    pub fn needs_ffmpeg(self, then: impl FnOnce() + Send + 'static) -> Option<bool> {
        match self {
            Format::Av1 => mf::AV1.ask(then).map(|by| by.is_none()),
            _ => Some(false),
        }
    }

    /// Made from pictures taken a number of times a second (no sound).
    pub fn animation(self) -> bool {
        matches!(self, Format::Gif | Format::WebP | Format::Apng)
    }
}

/// Quality levels: name, bits per pixel for Windows' encoders, and the quality numbers for VP9 and
/// for ffmpeg's AV1 (lower is better).
pub const QUALITY: [(&str, f64, u8, u32); 4] = [
    ("Small", 0.05, 154, 44),
    ("Good", 0.1, 126, 36),
    ("High", 0.2, 102, 29),
    ("Best", 0.4, 72, 22),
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

/// Convert `from` into `to`, a new file; says what was made.
pub fn convert(from: &Path, to: &Path, o: &Options, look: &mf::Look) -> Result<String, String> {
    let transcoded = || again(from, to, o, look, o.format.transcoder(o.quality).ok_or("Sharecrab can't make this kind that way.")?);
    match o.format {
        Format::H264 | Format::Vp9 => transcoded(),
        #[cfg(windows)]
        Format::Wmv => transcoded(),
        Format::H265 => transcoded().map_err(|why| if look.stopped() || mf::H265.name().is_some() { why } else { "This PC can't make H.265. Choose MP4 (H.264).".into() }),
        Format::Av1 if mf::AV1.name().is_some() => transcoded().or_else(|why| match o.ffmpeg {
            Some(_) if !look.stopped() && why != crate::movie::ENDS_BEFORE => with_ffmpeg(from, to, o),
            _ => Err(why),
        }),
        Format::Av1 => with_ffmpeg(from, to, o),
        Format::Gif | Format::WebP | Format::Apng => {
            let secs = if o.end > o.start { o.end - o.start } else { 0.0 };
            let mut rec: Option<crate::gifrec::GifRecorder> = None;
            let mut count = 0u32;
            let fps = o.fps.clamp(1.0, 60.0);
            let end = crate::vidtools::frames(from, o.start, secs, fps, o.width, crate::playback::largest(from, o.start, o.end, look)?, None, &[], |img, t| {
                let r = match rec.as_mut() {
                    Some(r) => r,
                    None if o.format == Format::Gif => rec.insert(crate::gifrec::GifRecorder::new(img.width(), img.height())?),
                    None => rec.insert(crate::gifrec::GifRecorder::for_exact(img.width(), img.height())?),
                };
                let px: Vec<u8> = img.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
                r.push(&px, t)?;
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
    }
}

fn again(from: &Path, to: &Path, o: &Options, look: &mf::Look, kind: mf::Kind) -> Result<String, String> {
    let _s = mf::Session::start()?;
    let end = if o.end > o.start { (o.end * S) as i64 } else { 0 };
    let t = mf::transcode(from, to, kind, o.width, (o.start * S) as i64, end, o.sound, &mf::Edit { look: look.clone(), ..Default::default() })?;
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

fn with_ffmpeg(from: &Path, to: &Path, o: &Options) -> Result<String, String> {
    let ff = o.ffmpeg.as_deref().ok_or("This kind needs ffmpeg, and none was found on this PC. Choose it in Settings \u{203A} Screen recording, or pick MP4 (H.264), WebM, WMV, GIF, WebP or PNG, which Sharecrab makes itself.")?;
    let all = mf::Session::start().ok().and_then(|_s| mf::duration(from)).map_or(0., |all| all as f64 / S);
    let part = if all > 0. { (if o.end > o.start { o.end.min(all) } else { all } - o.start) / all } else { 1. };
    crate::movie::has_room(from, to, part, None)?;
    let (name, _, _, av1) = QUALITY[o.quality.min(3)];
    let av1 = av1.to_string();
    // Many builds of ffmpeg have only the second, slower one.
    let encoders: [&[&str]; 2] = [&["libsvtav1", "-crf", &av1, "-preset", "8"], &["libaom-av1", "-b:v", "0", "-crf", &av1, "-cpu-used", "6", "-row-mt", "1"]];
    let mut why = String::new();
    for encoder in encoders {
        let mut cmd = std::process::Command::new(ff);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error"]);
        if o.start > 0.0 {
            cmd.args(["-ss", &format!("{:.3}", o.start)]);
        }
        cmd.arg("-i").arg(from);
        if o.end > o.start {
            cmd.args(["-t", &format!("{:.3}", o.end - o.start)]);
        }
        if o.width > 0 {
            cmd.args(["-vf", &format!("scale='min({},iw)':-2:flags=lanczos", o.width)]);
        }
        cmd.arg("-c:v").args(encoder).args(["-pix_fmt", "yuv420p"]);
        if o.sound {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        } else {
            cmd.arg("-an");
        }
        cmd.arg(to).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // no console window
        }
        let out = cmd.output().map_err(|e| format!("ffmpeg didn't start: {e}"))?;
        if out.status.success() && to.is_file() {
            return Ok(format!("Made with ffmpeg ({}), quality {name}.", ff.display()));
        }
        let said = String::from_utf8_lossy(&out.stderr);
        why = said.lines().last().unwrap_or("no reason given").to_string();
        if !said.contains("Unknown encoder") {
            break;
        }
    }
    Err(format!("ffmpeg couldn't make it: {why}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up 2-second video with sound, off screen, into every kind Sharecrab makes itself
    /// (and AV1 with ffmpeg when that is here): each file opens again with the right size.
    #[test]
    fn a_saved_type_is_found_again() {
        for f in Format::EDITED {
            assert_eq!(Format::named(&format!("{f:?}")), f);
        }
        assert_eq!((Format::named(""), Format::named("Wmv")), (Format::USUAL, Format::USUAL));
        assert_eq!(crate::settings::Settings::parse("{}").unwrap().editor_format, "");
    }

    #[test]
    fn converts_to_every_kind() {
        let dir = std::env::temp_dir().join(format!("sharecrab-convert-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source").with_extension(crate::movie::RECORDED);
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
        let ff = crate::convert::find_ffmpeg("");
        for &f in Format::ALL {
            if ff.is_none() && f == Format::Av1 && mf::AV1.name().is_none() {
                continue;
            }
            let to = dir.join(format!("out {:?}.{}", f, f.ext()));
            let o = Options { format: f, quality: 1, width: 160, start: 0.5, end: 1.5, fps: 10.0, sound: true, ffmpeg: ff.clone() };
            let said = convert(&src, &to, &o, &Default::default()).unwrap_or_else(|e| panic!("{f:?}: {e}"));
            eprintln!("{f:?}: {said} ({} bytes)", std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0));
            assert!(std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0) > 500, "{f:?}");
            match f {
                _ if f.transcoder(1).is_some() && (f != Format::Av1 || cfg!(target_os = "linux")) => {
                    let _s = mf::Session::start().unwrap();
                    let mut first = None;
                    let mut n = 0;
                    mf::decode(&to, |px, w, h, _| {
                        if first.is_none() {
                            // Column 80 of picture 15: blue 60, green 80, red 128.
                            let at = (w * h / 2 + w / 2) as usize * 4;
                            assert!(px[at..at + 3].iter().zip([128, 80, 60]).all(|(is, was)| is.abs_diff(was) < 12), "{f:?}: {:?}", &px[at..at + 3]);
                        }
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
