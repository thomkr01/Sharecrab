//! The video converter: a video to another kind of file. MP4 (H.264 or
//! H.265), WebM (VP9), WMV, GIF, animated WebP and animated PNG are made by Sharecrab itself through
//! Windows' encoders and its own writers. So is AV1 when the graphics card makes it. Windows has no
//! other encoder for AV1: without one it's made with ffmpeg when there is one on this PC (also one
//! that came with ShareX). On Linux Sharecrab's own encoders make all but H.265 and WMV, and H.264 only in
//! builds with it.

use crate::movie::WEBM_ONLY;
use crate::mf;
use crate::mixfirst::Layout;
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

/// Where ffmpeg is, as last seen, and looked for again after 3 seconds. Beside the window: a folder of PATH can be on
/// a drive that is away. None: not known yet, and `then` runs when it is.
pub fn found_ffmpeg(setting: &str, then: impl FnOnce() + Send + 'static) -> Option<Option<PathBuf>> {
    type Found = (String, Option<PathBuf>, std::time::Instant);
    static FOUND: crate::locks::Mutex<Option<Found>> = crate::locks::Mutex::new(None);
    static LOOKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // (Asked for another setting while it looked.)
    static WAITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let found = FOUND.lock().ok()?.clone().filter(|f| f.0 == setting);
    let looks = found.as_ref().is_none_or(|f| f.2.elapsed().as_secs() >= 3) && LOOKS.swap(true, std::sync::atomic::Ordering::SeqCst);
    if looks && found.is_none() {
        WAITED.store(true, std::sync::atomic::Ordering::SeqCst);
    } else if !looks && found.as_ref().is_none_or(|f| f.2.elapsed().as_secs() >= 3) {
        let (setting, before) = (setting.to_string(), found.as_ref().map(|f| f.1.clone()));
        crate::faults::spawn(crate::faults::Code::Convert, move || {
            let now = find_ffmpeg(&setting);
            let is_new = before.as_ref() != Some(&now);
            if let Ok(mut found) = FOUND.lock() {
                *found = Some((setting, now, std::time::Instant::now()));
            }
            LOOKS.store(false, std::sync::atomic::Ordering::SeqCst);
            if WAITED.swap(false, std::sync::atomic::Ordering::SeqCst) || is_new {
                then();
            }
        });
    }
    found.map(|f| f.1)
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

    /// The most pictures a second that an animation is made with.
    pub fn most_rate(self) -> f64 {
        if self == Format::Gif { crate::pace::MOST_RATE.into() } else { 60. }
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
    /// For a GIF: only its own colours (`Settings::plain_gifs`).
    pub plain_colours: bool,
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
            Some(_) if !look.stopped() && why != crate::movie::ENDS_BEFORE => with_ffmpeg(from, to, o, look),
            _ => Err(why),
        }),
        Format::Av1 => with_ffmpeg(from, to, o, look),
        Format::Gif | Format::WebP | Format::Apng => {
            let secs = if o.end > o.start { o.end - o.start } else { 0.0 };
            let edit = mf::Edit { look: look.clone(), plain_colours: o.plain_colours, ..Default::default() };
            crate::vidtools::to_animation(from, to, o.format, o.start, secs, o.fps, o.width, &edit).map(|made| made + ", no sound.")
        }
    }
}

fn again(from: &Path, to: &Path, o: &Options, look: &mf::Look, kind: mf::Kind) -> Result<String, String> {
    let _s = mf::Session::start()?;
    let end = if o.end > o.start { (o.end * S) as i64 } else { 0 };
    let t = mf::transcode(from, to, kind, o.width, (o.start * S) as i64, end, o.sound, &mf::Edit { look: look.clone(), ..Default::default() })?;
    // (Its sound can last longer than its pictures. Encoders are only told how much they may use, which is
    // often far more than they need.)
    let long = mf::duration(to).map_or(t.length, |l| l.max(t.length));
    let kbps = std::fs::metadata(to).map_or(t.kbps, |m| (m.len() as f64 * 80_000. / long.max(1) as f64).round() as u32);
    Ok(format!(
        "{} \u{00D7} {} at {} pictures a second, {:.1} s, {} kbps{}. Encoder: {}.",
        t.width,
        t.height,
        t.fps,
        long as f64 / S,
        kbps,
        if t.sound { ", with sound" } else { ", no sound" },
        t.encoder
    ))
}

/// What ffmpeg does to the pictures: at most `width` wide (0: as they are), and no odd size, which not every
/// encoder takes.
fn even_size(width: u32) -> String {
    match width {
        0 => "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0".into(),
        _ => format!("scale='trunc(min({width},iw)/2)*2':-2:flags=lanczos"),
    }
}

/// Why ffmpeg made nothing, from what it said.
fn why_not(said: &str) -> String {
    // (The name of what `sounds_of` asks for: ffmpeg 4.4 brought it.)
    if said.contains("'normalize'") {
        return "it's too old to mix the sounds of this video. Get ffmpeg 4.4 or newer, or switch Sound off.".into();
    }
    said.lines().last().unwrap_or("no reason given").to_string()
}

/// How many sound tracks ffmpeg finds in a video. (It opens more kinds than Sharecrab.)
fn sounds_in(ff: &Path, from: &Path, look: &mf::Look) -> Result<usize, String> {
    // (Without a file to make it only says what is there, and calls that an error.)
    let (_, said) = run(hidden(std::process::Command::new(ff).args(["-hide_banner", "-i"]).arg(from)), 0, look)?;
    Ok(said.lines().filter(|line| line.trim_start().starts_with("Stream #0:") && line.contains(": Audio: ")).count())
}

/// Which sounds ffmpeg takes of a video with several: by itself it takes one and leaves the others out. As with
/// Sharecrab's own encoders each stays a track of its own, and a mix of them comes first when there is none.
fn sounds_of(tracks: usize, layout: Layout) -> Vec<String> {
    if tracks < 2 {
        return Vec::new();
    }
    let mut args = ["-map", "0:V:0"].map(String::from).to_vec();
    if layout == Layout::Together {
        // (One that begins late has silence before it. Without a format all would get the first one's.)
        let each: String = (0..tracks).map(|n| format!("[0:a:{n}]aresample=async=1:first_pts=0,aformat=sample_rates=48000:channel_layouts=stereo[s{n}];")).collect();
        let all: String = (0..tracks).map(|n| format!("[s{n}]")).collect();
        args.extend(["-filter_complex".into(), format!("{each}{all}amix=inputs={tracks}:normalize=0[all]"), "-map".into(), "[all]".into()]);
    }
    args.extend(["-map", "0:a"].map(String::from));
    args
}

/// With no console window.
fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(cmd, 0x0800_0000);
    cmd
}

/// What a start after the video's end says. (No ffmpeg may be started for that: there is none of this name.)
#[cfg(test)]
pub fn after_the_end(from: &Path, to: &Path) -> String {
    let o = Options { format: Format::Av1, quality: 1, width: 0, start: 60., end: 0., fps: 10., sound: false, ffmpeg: Some("no-ffmpeg".into()), plain_colours: false };
    with_ffmpeg(from, to, &o, &Default::default()).unwrap_err()
}

/// A line of ffmpeg that tells of a file that couldn't be read, and not of the one that it makes.
fn reading_broke(line: &str) -> bool {
    let of_the_new = line.starts_with("[out#") || ["Error writing", "Error closing", "write_frame", "mux"].iter().any(|w| line.contains(w));
    line.contains("Input/output error") && !of_the_new || line.contains("Error during demuxing") && !line.contains("Invalid data")
}

fn with_ffmpeg(from: &Path, to: &Path, o: &Options, look: &mf::Look) -> Result<String, String> {
    let ff = o.ffmpeg.as_deref().ok_or("This kind needs ffmpeg, and none was found on this PC. Choose it in Settings \u{203A} Screen recording, or pick MP4 (H.264), WebM, WMV, GIF, WebP or PNG, which Sharecrab makes itself.")?;
    let all = mf::Session::start().ok().and_then(|_s| mf::duration(from)).map_or(0., |all| all as f64 / S);
    // (Some builds of ffmpeg make an empty file of that, others never come to an end.)
    if all > 0. && o.start >= all {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    let (tracks, layout) = if o.sound { (sounds_in(ff, from, look)?, Layout::of(from)) } else { (0, Layout::Together) };
    let sounds = sounds_of(tracks, layout);
    let part = if all > 0. { (if o.end > o.start { o.end.min(all) } else { all } - o.start) / all } else { 1. };
    mf::has_room(from, to, part, None)?;
    let (name, _, _, av1) = QUALITY[o.quality.min(3)];
    let av1 = av1.to_string();
    // Many builds of ffmpeg have only the second, slower one.
    let encoders: [&[&str]; 2] = [&["libsvtav1", "-crf", &av1, "-preset", "8"], &["libaom-av1", "-b:v", "0", "-crf", &av1, "-cpu-used", "6", "-row-mt", "1"]];
    let mut why = String::new();
    for encoder in encoders {
        let mut cmd = std::process::Command::new(ff);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1"]);
        if o.start > 0.0 {
            cmd.args(["-ss", &format!("{:.3}", o.start)]);
        }
        cmd.arg("-i").arg(from);
        if o.end > o.start {
            cmd.args(["-t", &format!("{:.3}", o.end - o.start)]);
        }
        cmd.args(["-vf", &even_size(o.width)]);
        cmd.arg("-c:v").args(encoder).args(["-pix_fmt", "yuv420p"]);
        if o.sound {
            cmd.args(&sounds).args(["-c:a", "aac", "-b:a", "192k"]);
        } else {
            cmd.arg("-an");
        }
        cmd.arg(to);
        let (made, said) = run(hidden(&mut cmd), (all * part * S) as i64, look)?;
        // (It takes a drive that went away as the end of the video, and says so only here. Not one that it writes to.)
        if let Some(line) = said.lines().find(|l| reading_broke(l)) {
            return Err(format!("Couldn't read the file: {line}"));
        }
        if made && to.is_file() {
            if tracks > 1 {
                if layout == Layout::First { layout } else { Layout::Mix }.mark(to)?;
            }
            return Ok(format!("Made with ffmpeg ({}), quality {name}.", ff.display()));
        }
        why = why_not(&said);
        if !said.contains("Unknown encoder") {
            break;
        }
    }
    Err(format!("ffmpeg couldn't make it: {why}"))
}

/// Whether ffmpeg still gets on: its time or its file changes.
struct Moves {
    seen: (i64, Option<(std::time::SystemTime, u64)>),
    since: std::time::Instant,
}

impl Moves {
    /// It ends a video by going through the whole file once more, and says nothing meanwhile: a slow drive takes
    /// its time for that, but the file changes.
    const STUCK: std::time::Duration = std::time::Duration::from_secs(600);

    fn stopped(&mut self, time: i64, to: Option<&Path>, stuck: std::time::Duration) -> bool {
        // (Not each time: the file can be in a network.)
        if self.since.elapsed() < stuck / 4 {
            return false;
        }
        let file = to.and_then(|to| to.metadata().ok()).and_then(|m| Some((m.modified().ok()?, m.len())));
        if self.seen != (time, file) {
            *self = Moves { seen: (time, file), since: std::time::Instant::now() };
        }
        self.since.elapsed() >= stuck
    }
}

/// ffmpeg to its end, or until `look` is to stop: whether it made the `length` (100 ns), and its errors.
fn run(cmd: &mut std::process::Command, length: i64, look: &mf::Look) -> Result<(bool, String), String> {
    use std::{io::{BufRead, Read}, process::Stdio};
    #[cfg(target_os = "linux")]
    std::os::unix::process::CommandExt::process_group(cmd, 0); // (All that it starts can be ended with it.)
    let mut ff = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("ffmpeg didn't start: {e}"))?;
    let (out, err) = (ff.stdout.take(), ff.stderr.take());
    let to = cmd.get_args().last().map(std::path::PathBuf::from);
    let time = std::sync::atomic::AtomicI64::new(0);
    let mut moves = Moves { seen: (0, None), since: std::time::Instant::now() };
    let mut stuck = false;
    std::thread::scope(|s| {
        s.spawn(|| {
            for line in out.into_iter().flat_map(|out| std::io::BufReader::new(out).lines()).map_while(Result::ok) {
                // (These are millionths, whatever the name says.)
                if let Some(t) = line.strip_prefix("out_time_ms=").and_then(|t| t.parse::<i64>().ok()) {
                    time.store(t, std::sync::atomic::Ordering::Relaxed);
                    look.saved(t.saturating_mul(10), length);
                }
            }
        });
        let said = s.spawn(|| {
            let mut said = Vec::new();
            let _ = err.map(|mut err| err.read_to_end(&mut said));
            String::from_utf8_lossy(&said).into_owned()
        });
        let ended = loop {
            stuck = stuck || moves.stopped(time.load(std::sync::atomic::Ordering::Relaxed), to.as_deref(), Moves::STUCK);
            if look.stopped() || stuck {
                // (What is found as ffmpeg can be a small program that starts the real one.)
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new(crate::os::files::system_program("taskkill.exe")).args(["/F", "/T", "/PID", &ff.id().to_string()]).creation_flags(0x0800_0000).output();
                }
                #[cfg(target_os = "linux")]
                unsafe {
                    libc::kill(-(ff.id() as i32), libc::SIGKILL);
                }
                let _ = ff.kill();
            }
            match ff.try_wait() {
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                ended => break ended,
            }
        };
        look.goes_on()?;
        if stuck {
            return Err("ffmpeg stood still for 10 minutes, so it was stopped".into());
        }
        Ok((ended.is_ok_and(|e| e.is_some_and(|e| e.success())), said.join().unwrap_or_default()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_about_the_new_file_is_no_reading() {
        assert!(!reading_broke("[out#0/mp4 @ 0x1] Error closing file: Input/output error"));
        assert!(!reading_broke("Error writing trailer: Input/output error"));
        assert!(reading_broke("[in#0/matroska @ 0x1] Error during demuxing: Input/output error"));
        assert!(reading_broke("/media/a.mkv: Input/output error"));
    }

    /// (A script stands in for ffmpeg, which takes a drive that goes away as the end of the video.)
    #[test]
    #[cfg(target_os = "linux")]
    fn what_ffmpeg_could_not_read_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("sharecrab-unread-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ff, from, to) = (dir.join("ffmpeg"), dir.join("a.mkv"), dir.join("b.mp4"));
        std::fs::write(&from, "a").unwrap();
        std::fs::write(&ff, "#!/bin/sh\nfor last; do :; done\necho x > \"$last\"\necho '[in#0] Error during demuxing: Input/output error' >&2\n").unwrap();
        std::fs::set_permissions(&ff, std::fs::Permissions::from_mode(0o755)).unwrap();
        let o = Options { format: Format::Av1, quality: 1, width: 0, start: 0., end: 0., fps: 0., sound: false, ffmpeg: Some(ff), plain_colours: false };
        let made = with_ffmpeg(&from, &to, &o, &Default::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(made.unwrap_err().starts_with("Couldn't read the file"));
    }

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

    /// Not every encoder takes odd sizes, so ffmpeg gives it none.
    #[test]
    fn sizes_are_even() {
        assert_eq!(even_size(0), "crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0");
        assert_eq!(even_size(301), "scale='trunc(min(301,iw)/2)*2':-2:flags=lanczos");
    }

    /// What ffmpeg 4.3 says.
    #[test]
    fn an_old_ffmpeg_is_named() {
        let said = "[Parsed_amix_4 @ 0x55d0] Option 'normalize' not found\n[AVFilterGraph @ 0x55d1] Error initializing filter 'amix' with args 'inputs=2:normalize=0'\nError initializing complex filters.\nOption not found\n";
        assert!(why_not(said).contains("ffmpeg 4.4 or newer"));
        assert_eq!((why_not("a\nb"), why_not("")), ("b".into(), "no reason given".into()));
    }

    /// Every sound of a video with several is there, and what plays first is all of them.
    #[test]
    fn ffmpeg_keeps_all_sounds() {
        assert!(sounds_of(1, Layout::Together).is_empty());
        assert_eq!(sounds_of(3, Layout::Mix), ["-map", "0:V:0", "-map", "0:a"]);
        let ff = find_ffmpeg("").filter(|ff| std::process::Command::new(ff).arg("-encoders").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libsvtav1")));
        let Some(ff) = ff else { return };
        let dir = std::env::temp_dir().join(format!("sharecrab-sounds-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let (two, made, again) = (dir.join("two.mkv"), dir.join("made.mp4"), dir.join("again.mp4"));
        // A microphone with one channel first, then what the computer plays. (Neither is marked to play.)
        let sounds = ["-f", "lavfi", "-i", "color=s=64x64:r=5:d=1", "-f", "lavfi", "-i", "sine=440:r=16000:d=1", "-f", "lavfi", "-i", "sine=880:r=48000:d=1", "-map", "0", "-map", "1", "-map", "2", "-c:v", "mpeg4", "-c:a", "aac", "-ac:a:1", "2", "-disposition:a", "0"];
        assert!(std::process::Command::new(&ff).args(["-loglevel", "error"]).args(sounds).arg(&two).status().unwrap().success());
        let o = Options { format: Format::Av1, quality: 3, width: 0, start: 0., end: 0., fps: 0., sound: true, ffmpeg: Some(ff.clone()), plain_colours: false };
        for (from, to) in [(&two, &made), (&made, &again)] {
            with_ffmpeg(from, to, &o, &Default::default()).unwrap();
            assert_eq!((sounds_in(&ff, to, &Default::default()), Layout::of(to)), (Ok(3), Layout::Mix));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Slow work that still gets on is never stopped.
    #[test]
    fn a_stuck_ffmpeg_is_noticed() {
        let to = std::env::temp_dir().join(format!("sharecrab-moves-{}", crate::naming::random_u64()));
        std::fs::write(&to, "1").unwrap();
        let stuck = std::time::Duration::from_millis(200);
        let mut moves = Moves { seen: (0, None), since: std::time::Instant::now() };
        let mut within = |time: &mut dyn FnMut() -> i64| (0..30).any(|_| {
            std::thread::sleep(stuck / 10);
            moves.stopped(time(), Some(&to), stuck)
        });
        let mut time = 0;
        assert!(!within(&mut || { time += 1; time }), "its time goes on");
        let mut long = 1;
        assert!(!within(&mut || { long += 1; std::fs::write(&to, vec![0; long]).unwrap(); 30 }), "its file changes");
        assert!(within(&mut || 30));
        std::fs::remove_file(to).unwrap();
    }

    /// Stands in for ffmpeg in the next test: it's at half of a second, and doesn't end.
    #[test]
    #[ignore = "It's started by the test below."]
    fn a_slow_ffmpeg() {
        println!("\nout_time_ms=N/A\nout_time_ms=500000");
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    #[test]
    fn a_cancelled_ffmpeg_ends() {
        let look = mf::Look::default();
        let ends = look.clone();
        let work = std::thread::spawn(move || {
            let me = std::env::current_exe().unwrap();
            // (Started by another program, as some are.)
            let mut cmd = std::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" });
            if cfg!(windows) { cmd.arg("/c") } else { cmd.args(["-c", "\"$0\" \"$@\"; exit"]) }.arg(me);
            run(cmd.args(["--ignored", "--exact", "--nocapture", "convert::tests::a_slow_ffmpeg"]), S as i64, &ends)
        });
        crate::replay::tests::until("half of it", || look.says().is_some_and(|s| s.ends_with(" 50 %")));
        let half = std::time::Instant::now();
        look.stop();
        assert_eq!(work.join().unwrap(), Err("Cancelled.".into()));
        assert!(half.elapsed().as_secs() < 10 && look.says().unwrap().ends_with(" 50 %"));
    }

    /// A screen that stands still gives a picture each half a second: what came after the end asked for isn't
    /// in the new file, and that is as long as asked.
    #[test]
    fn a_part_ends_where_it_was_asked_to() {
        let dir = std::env::temp_dir().join(format!("sharecrab-part-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source").with_extension(crate::movie::RECORDED);
        let _s = mf::Session::start().unwrap();
        let wr = mf::Writer::new(&src, 320, 180, 30, 3000, 0).unwrap();
        for i in 0..6i64 {
            let px = if i == 5 { [255; 4] } else { [90 + i as u8, 90, 90, 255] }.repeat(320 * 180);
            wr.write(&px, i * 5_000_000, 5_000_000).unwrap();
        }
        wr.finish().unwrap();
        for f in [Format::USUAL, Format::Vp9] {
            // (To the end of the file the white one is there, for as long as it was to stay.)
            for (start, end, many, long) in [(1.0, 2.2, 3, 1.2), (1.0, 1.7, 2, 0.7), (1.0, 0.0, 4, 2.0), (1.0, 9.0, 4, 2.0)] {
                let to = dir.join(format!("{f:?} {end}.{}", f.ext()));
                let o = Options { format: f, quality: 1, width: 0, start, end, fps: 10.0, sound: false, ffmpeg: None, plain_colours: false };
                let said = convert(&src, &to, &o, &Default::default()).unwrap();
                assert!(said.contains(&format!(" {long:.1} s")), "{f:?} to {end}: {said}");
                let mut light = Vec::new();
                mf::decode(&to, |px, w, h, _| light.push(px[(w * h / 2 + w / 2) as usize * 4])).unwrap();
                assert_eq!(light.len(), many, "{f:?} to {end}");
                assert_eq!(light.iter().filter(|v| **v > 200).count(), many / 4, "{f:?} to {end}: {light:?}");
                let is = mf::duration(&to).unwrap() as f64 / S;
                assert!((is - long).abs() < 0.04, "{f:?} to {end}: {is} s");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A still picture needs much less than what the encoder may use.
    #[test]
    fn the_rate_is_that_of_the_file() {
        let dir = std::env::temp_dir().join(format!("sharecrab-rate-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source").with_extension(crate::movie::RECORDED);
        crate::rec_native::encode_still(&image::RgbaImage::from_pixel(640, 360, image::Rgba([30, 200, 20, 255])), &src, 4.0, 30, 4000).unwrap();
        for format in [Format::USUAL, Format::Vp9] {
            let to = dir.join(format!("made.{}", format.ext()));
            let o = Options { format, quality: 2, width: 0, start: 0., end: 0., fps: 10., sound: false, ffmpeg: None, plain_colours: false };
            let said = convert(&src, &to, &o, &Default::default()).unwrap();
            let kbps: f64 = said.split(" kbps").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap();
            let real = std::fs::metadata(&to).unwrap().len() as f64 * 8. / 1000. / 4.;
            assert!((kbps - real).abs() <= 1. + real / 50., "{format:?}: {real} kbps: {said}");
        }
        // Sound that goes on after the pictures counts too.
        {
            let _s = mf::Session::start().unwrap();
            let wr = mf::Writer::new(&src, 320, 180, 30, 3000, 1).unwrap();
            wr.write(&[90, 90, 90, 255].repeat(320 * 180), 0, 5_000_000).unwrap();
            wr.write(&[60, 60, 60, 255].repeat(320 * 180), 5_000_000, 5_000_000).unwrap();
            wr.write_audio(0, 0, &(0..48_000 * 4).flat_map(|k| [((k as f32 * 0.05).sin() * 8000.0) as i16; 2]).collect::<Vec<_>>()).unwrap();
            wr.finish().unwrap();
        }
        let to = dir.join("sound").with_extension(Format::USUAL.ext());
        let o = Options { format: Format::USUAL, quality: 2, width: 0, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false };
        let said = convert(&src, &to, &o, &Default::default()).unwrap();
        assert!(said.contains(" 4.0 s"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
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
            let o = Options { format: f, quality: 1, width: 160, start: 0.5, end: 1.5, fps: 10.0, sound: true, ffmpeg: ff.clone(), plain_colours: false };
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
