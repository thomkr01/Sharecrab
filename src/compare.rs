//! "Compare with ShareX": measures ShareX and Sharecrab side by side on this PC — storage,
//! speed, usage (memory, processor, threads), quality and features — and says which did
//! better on each point. Everything is measured live here unless a row says otherwise:
//! - ShareX's numbers come from its install folder, its running process, its own saved files
//!   and settings, and (only when asked) from starting it once and closing it again.
//! - Sharecrab's come from its program file, its running copy, its saved files, and test runs
//!   of its own capture, saving and recording code.
//! The feature list is ShareX 22.4's own list of 84 actions (ShareX.dll, enum HotkeyType), each
//! marked as a Sharecrab shortcut, in Sharecrab's menus, partly, or missing.

use crate::capture::{self, Rect};
use crate::history::{self, Item, Kind};
use crate::settings::{self, Settings};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod measured;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Better {
    ShareX,
    Sharecrab,
    Even,
    /// Only one side could be measured.
    Unmeasured,
}

impl Better {
    pub fn label(self) -> &'static str {
        match self {
            Better::ShareX => "ShareX",
            Better::Sharecrab => "Sharecrab",
            Better::Even => "Even",
            Better::Unmeasured => "—",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub area: &'static str,
    pub aspect: String,
    pub sharex: String,
    pub sharecrab: String,
    pub better: Better,
    /// How it was measured (or why it couldn't be).
    pub how: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Has {
    /// Sharecrab has it and it can be put on a hotkey.
    Hotkey,
    /// In Sharecrab's menus or settings.
    InApp,
    Partly,
    Missing,
}

impl Has {
    pub fn label(self) -> &'static str {
        match self {
            Has::Hotkey => "Yes (hotkey)",
            Has::InApp => "Yes (menu)",
            Has::Partly => "Partly",
            Has::Missing => "Missing",
        }
    }
}

/// Two measured numbers side by side, drawn as bars.
#[derive(Clone, Debug)]
pub struct Chart {
    pub area: &'static str,
    pub title: String,
    pub unit: &'static str,
    pub sharex: f64,
    pub sharecrab: f64,
    /// Smaller is better (sizes, times, memory); otherwise bigger is.
    pub lower_better: bool,
}

impl Chart {
    pub fn value(&self, v: f64) -> String {
        let n = if v >= 100.0 || v == v.trunc() {
            format!("{v:.0}")
        } else if v >= 10.0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        };
        if self.unit.is_empty() { n } else { format!("{n} {}", self.unit) }
    }

    /// Which side's bar is the better one (None when even).
    pub fn better(&self) -> Better {
        if self.lower_better {
            lower(self.sharex.max(1e-9), self.sharecrab.max(1e-9))
        } else {
            lower(self.sharecrab.max(1e-9), self.sharex.max(1e-9))
        }
    }

    /// Text bars for the saved report.
    fn text(&self) -> String {
        let max = self.sharex.max(self.sharecrab).max(1e-9);
        let bar = |v: f64| "█".repeat(((v / max) * 30.0).round().max(if v > 0.0 { 1.0 } else { 0.0 }) as usize);
        format!(
            "{} ({}){}\nShareX     {} {}\nSharecrab  {} {}\n",
            self.title,
            if self.lower_better { "smaller is better" } else { "bigger is better" },
            match self.better() {
                Better::Sharecrab => " — Sharecrab better",
                Better::ShareX => " — ShareX better",
                _ => " — even",
            },
            bar(self.sharex),
            self.value(self.sharex),
            bar(self.sharecrab),
            self.value(self.sharecrab)
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub when: String,
    pub rows: Vec<Row>,
    pub charts: Vec<Chart>,
    /// Where the report, the chart picture, the test screenshot and the test recordings are kept.
    pub folder: Option<PathBuf>,
    /// The pictures and videos made by the test, with what each is.
    pub media: Vec<(String, PathBuf)>,
    /// The test picture saved in each format Sharecrab offers (and ShareX's automatic JPEG).
    pub formats: Vec<FormatResult>,
    pub features: Vec<(&'static str, Has, &'static str)>,
    pub notes: Vec<String>,
}

/// What hasn't been confirmed by a measurement or a test on this PC (kept honest in the report).
pub const UNVERIFIED: &[(&str, &str)] = &[
    ("ShareX's screenshot speed", "ShareX can't be driven from outside, so only Sharecrab's capture-to-file time is measured."),
    ("ShareX's start time", "timed when ShareX isn't already running and the tick box is on (1 December 2026: 315 ms against Sharecrab's 114 ms); a start at sign-in wasn't timed for either."),
    ("ShareX's clipboard and paste speed", "Sharecrab's clipboard data was measured (smaller, pixel-exact); pasting into other apps wasn't timed for either program."),
    ("Behaviour against ShareX's sheet", "each value in mechanics.json is measured in the running build (sharecrab --check-mechanics: 59 same, 2 different by choice, 1 not applicable) and ShareX's own saved files agree with it; ShareX itself wasn't run on the same inputs, as it can't be driven from outside."),
    ("Menus and taskbar flyouts in screenshots", "tested with a classic menu; Windows 11's own taskbar menus and the hidden-icons panel weren't tried by Sharecrab's tests."),
    ("Region picker over an open menu", "the fix (closing the menu after the picture is taken) wasn't tried on a real taskbar menu."),
    ("Start at sign-in", "tray and hotkeys are ready about 10 ms after Sharecrab starts in a normal start; a real sign-in or wake from sleep wasn't timed."),
    ("Print Screen for Sharecrab", "the Windows setting reads 'off'; Windows sometimes only applies it after signing out once."),
    ("Recording on other PCs", "the graphics-card path (colour conversion, frames read from the card) was measured on this PC's NVIDIA card only; other cards, laptops with two graphics chips and remote desktop fall back to the older way, which isn't tested there."),
    ("Recording when the whole screen keeps moving", "processor use was measured on a mostly still screen (a few frames changed); a game or video filling the screen wasn't measured."),
    ("Recordings with long still moments", "the video lasts the right time when played with Windows' own decoder; other players and video editors weren't tried."),
    ("Video playing inside the recorded area", "changes are taken from the driver's reports; video drawn straight by the graphics card might be reported late, so a fresh picture is taken at least twice a second as a safety net. Not tested with a playing video."),
    ("Recording a fullscreen game", "the game picture through the driver is tested; a recording during an actual game wasn't."),
    ("ShareX's recorder itself", "its encoder set-up was read from its code and reproduced off screen; the program itself wasn't made to record."),
    ("Webcam in recordings", "no camera is connected here: tested with made-up camera pictures on both recording paths; a real camera wasn't tried."),
    ("HDR screens", "this screen isn't in HDR mode: the conversion was tested with made-up HDR pictures (normal colours come back exactly); an actual HDR recording or screenshot wasn't made."),
    ("The recording bar", "its text, place and being left out of captures are tested; it wasn't shown on screen, so nobody was interrupted."),
    ("Pause with sound", "the picture is tested; the sound uses the same clock, but a paused recording with real sound wasn't made (no microphone or desktop sound is recorded in tests)."),
    ("H.265 recordings", "the file is made, marked H.265 and decoded again here (the video converter test checks its size and length); a long H.265 screen recording above 4096 pixels wasn't made, as this screen is smaller."),
    ("Exact copies in players", "decoded and compared pixel by pixel; which programs play them wasn't tried (web browsers show animated WebP; they have no sound)."),
    ("GIF and video picture quality", "both GIFs use 256 colours and both videos are H.264; which looks better wasn't judged. They're kept in the comparison folder to look at side by side."),
    ("Sound in recordings", "desktop sound and the default microphone were recorded together for 1.5 s as two tracks and checked with ffmpeg; long recordings, Bluetooth headsets that switch over mid-recording and players that only play the first track weren't tried."),
    ("Live region picker and ruler bar", "their drawings are checked by tests off screen; they weren't clicked or dragged on the real screen by a test."),
    ("Video converter on real videos", "tested on made-up videos with sound into every format; phone videos, odd frame rates and very long files weren't tried."),
    ("Gallery speed", "the small pictures are kept on disk (checked lossless) and only visible rows are drawn; how much faster the page opens wasn't measured."),
];

/// Points the measurements can't settle, with where Sharecrab stands and why.
pub const STANDING: &[(&str, &str, &str)] = &[
    ("Colour tags in videos", "on par", "both mark their videos BT.709, 16-235 (read in ShareX's CreateVideoType); Sharecrab only since this version."),
    ("Recorder's video encoder", "on par", "the same Windows encoder, the same Main profile; before this version Sharecrab used Baseline and was about 0.5 dB worse at the same bitrate."),
    ("Where recorded pictures travel", "on par", "both keep the picture on the graphics card from the screen to the encoder (ShareX: Windows Graphics Capture, Sharecrab: desktop duplication)."),
    ("Memory, threads and handles while waiting", "better", "measured with both running on this PC on 24 November 2026: 79 against 187 MB in use, 11 against 117 threads, 470 against 1192 handles; both used no processor."),
    ("Separate voice and desktop tracks", "better", "Sharecrab keeps them apart; ShareX's writer has one sound track and mixes them."),
    ("Sound volume per source", "on par", "both have one; Sharecrab holds peaks at full scale instead of cutting them off. ShareX records desktop sound unless switched off, Sharecrab only when switched on."),
    ("Sound conversion", "better", "measured: other sample rates keep tones more than 90 dB clean (straight lines between samples, as before, gave about 45), surround sound is folded down with its voices, and .wav files keep 24 bits. ShareX's conversion wasn't measured, so this is against Sharecrab's earlier one; counted as better for the 24-bit separate files."),
    ("Colours of small videos", "on par", "Sharecrab's videos under about 1280 x 720 had shifted colours (up to 40 of 255) because of Windows' converter; it now converts itself, within 2 of 255 at every size. ShareX also converts itself (read in its code)."),
    ("Exact recordings", "better", "Sharecrab can keep a lossless copy beside every recording: every pixel 0 of 255 off, checked by a test. ShareX's videos and GIFs have no such copy."),
    ("Recording extras", "on par", "Both have pause, webcam, on-screen bar and timer, start delay, fixed length, HDR conversion, H.265 above 4096 pixels, a mouse highlighter (in recordings and as a separate tool on screen), fixed-region and active-window recording."),
    ("GIF colours", "on par", "both choose colours for the whole GIF. Sharecrab: still pixels changed in 0 of every 100 cases (before: up to 99), up to 255 colours kept exactly, as close to the recording as before or closer (36.1-76.3 dB against 36.1-68.6); on busy moving pictures seen from further away 0.5 dB less. ShareX's own writer can't be run from here."),
    ("GIF size against ShareX's own GIF writer", "unknown", "it can't be run from here (the GIF row uses its ffmpeg option); both store only what changed."),
    ("Processor use while recording", "unknown", "Sharecrab used 1-2 % of a core on a mostly still screen; ShareX's own recorder wasn't measured, and a busy screen wasn't for either."),
    ("Screenshot speed", "unknown", "Sharecrab: about 60 ms to a saved file; ShareX's isn't visible from outside."),
    ("Start time", "better", "measured 1 December 2026 with ShareX started quietly in its tray: 315 ms against Sharecrab's 114 ms."),
    ("Paste speed", "unknown", "not timed for either program."),
    ("Tried and tested", "worse", "ShareX has years of use on all kinds of PCs; Sharecrab has run on this one only."),
    ("Online services", "worse", "ShareX has dozens with sign-in; Sharecrab has Dropbox, OneDrive and Google Drive with sign-in (an app key the person registers), a few without sign-in, and custom uploaders."),
    ("Other languages", "worse", "ShareX is translated; Sharecrab is English only."),
];

pub const AREAS: [&str; 8] = ["Test picture", "Colour", "Storage", "Speed", "Usage", "Quality", "Features", "Your setup"];

/// One way of saving the test picture: how big, how fast, how close to the original.
#[derive(Clone, Debug)]
pub struct FormatResult {
    pub name: String,
    pub bytes: u64,
    /// Raw size (3 bytes a pixel) divided by the file size.
    pub ratio: f64,
    pub ms: f64,
    pub exact: f64,
    pub psnr: f64,
    /// Average colour difference (ΔE): under 1 can't be seen.
    pub de: f64,
}

pub fn psnr_text(p: f64) -> String {
    if p.is_infinite() { "identical".into() } else { format!("{p:.1} dB") }
}

impl Report {
    /// Numbers from an earlier run on this PC, for previewing how the page looks.
    pub fn sample() -> Report {
        let c = |area, title: &str, unit, a, b, lower_better| Chart { area, title: title.into(), unit, sharex: a, sharecrab: b, lower_better };
        let row = |area, aspect: &str, a: &str, b: &str, better| Row { area, aspect: aspect.into(), sharex: a.into(), sharecrab: b.into(), better, how: "sample".into() };
        Report {
            when: "(sample)".into(),
            rows: vec![
                row("Storage", "Program on disk", "491 MB in 695 files", "18 MB in 1 file", Better::Sharecrab),
                row("Usage", "Processor while recording", "14 % of one core", "1 % of one core", Better::Sharecrab),
                row("Features", "ShareX actions Sharecrab has", "84 of 84", "33 of 84 + 8 partly", Better::ShareX),
            ],
            charts: vec![
                c("Storage", "Program on disk", "MB", 491.4, 17.9, true),
                c("Storage", "PNG screenshot size per megapixel", "KB", 135.0, 139.0, true),
                c("Speed", "Frames dropped while recording 3 s", "frames", 3.0, 0.0, true),
                c("Usage", "Processor while recording", "% of a core", 14.0, 1.0, true),
                c("Usage", "Memory in use", "MB", 188.0, 79.0, true),
                c("Usage", "Threads", "", 116.0, 11.0, true),
                c("Features", "ShareX actions available", "", 84.0, 33.0, false),
            ],
            features: FEATURES.to_vec(),
            notes: vec![],
            folder: None,
            media: vec![],
            formats: vec![],
        }
    }

    /// (Sharecrab better, ShareX better, even, one side only).
    pub fn tally(&self) -> (usize, usize, usize, usize) {
        let n = |b: Better| self.rows.iter().filter(|r| r.better == b).count();
        (n(Better::Sharecrab), n(Better::ShareX), n(Better::Even), n(Better::Unmeasured))
    }

    pub fn markdown(&self) -> String {
        let (c, x, e, u) = self.tally();
        let mut s = format!(
            "# ShareX and Sharecrab compared\n\nMeasured on this PC, {}.\n\n**Sharecrab better: {c} · ShareX better: {x} · even: {e} · one side only: {u}**\n\n",
            self.when
        );
        if !self.media.is_empty() {
            s += "## Pictures and videos\n\n";
            for (what, p) in &self.media {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let is_picture = name.ends_with(".png");
                s += &format!("{}[{what}](<{name}>)\n\n", if is_picture { "!" } else { "- " });
            }
        }
        if !self.charts.is_empty() {
            s += "## Charts\n\n```text\n";
            for c in &self.charts {
                s += &c.text();
                s += "\n";
            }
            s += "```\n\n";
        }
        if !self.formats.is_empty() {
            s += "## The test picture in each format\n\n| Format | File | Compression | Save time | Exact pixels | Closeness | Colour error (ΔE) |\n|---|---|---|---|---|---|---|\n";
            for f in &self.formats {
                s += &format!("| {} | {} | {:.1} : 1 | {:.0} ms | {:.2} % | {} | {:.2} |\n", f.name, kb(f.bytes), f.ratio, f.ms, f.exact * 100.0, psnr_text(f.psnr), f.de);
            }
            s += "\n";
        }
        for area in AREAS {
            let rows: Vec<&Row> = self.rows.iter().filter(|r| r.area == area).collect();
            if rows.is_empty() {
                continue;
            }
            s += &format!("## {area}\n\n| What | ShareX | Sharecrab | Better | How it was measured |\n|---|---|---|---|---|\n");
            for r in rows {
                s += &format!("| {} | {} | {} | {} | {} |\n", r.aspect, r.sharex, r.sharecrab, r.better.label(), r.how.replace('|', "/"));
            }
            s += "\n";
        }
        s += "## ShareX's actions in Sharecrab\n\n| ShareX action | Sharecrab | |\n|---|---|---|\n";
        for (name, has, note) in &self.features {
            s += &format!("| {name} | {} | {note} |\n", has.label());
        }
        if !self.notes.is_empty() {
            s += "\n## Notes\n\n";
            for n in &self.notes {
                s += &format!("- {n}\n");
            }
        }
        s += "\n## Where Sharecrab stands on everything else\n\n| | What | Why |\n|---|---|---|\n";
        for (what, v, why) in STANDING {
            s += &format!("| {v} | {what} | {why} |\n");
        }
        s += "\n## Not verified yet\n\n";
        for (what, why) in UNVERIFIED {
            s += &format!("- **{what}**: {why}\n");
        }
        s
    }
}

/// Smaller is better (within 5 % counts as even).
fn lower(a: f64, b: f64) -> Better {
    if a <= 0.0 || b <= 0.0 {
        return Better::Unmeasured;
    }
    let (lo, hi) = (a.min(b), a.max(b));
    if hi <= lo * 1.05 {
        Better::Even
    } else if b < a {
        Better::Sharecrab
    } else {
        Better::ShareX
    }
}

pub fn mb(bytes: u64) -> String {
    let m = bytes as f64 / 1_048_576.0;
    if m >= 10.0 {
        format!("{m:.0} MB")
    } else {
        format!("{m:.1} MB")
    }
}

fn ms(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}

// ---------------------------------------------------------------- what's measured

/// Run every measurement. `start_sharex`: if ShareX isn't running, start it once (quietly, in
/// its tray) to time its start and see its memory, then close it again. `say` reports progress.
pub fn run(start_sharex: bool, on_screen: bool, say: &dyn Fn(&str)) -> Report {
    let mut r = Report { when: now_text(), ..Default::default() };
    let settings = Settings::load();
    // Everything the test makes is kept together, replaced by the next run.
    let dir = settings::data_dir().join("ShareX comparison");
    // The previous test's files go first, so the folder only ever holds this run.
    clear_folder(&dir);
    let _ = std::fs::create_dir_all(&dir);
    r.folder = Some(dir.clone());
    let sharex_dir = sharex_install();
    let sharex_exe = sharex_dir.as_ref().map(|d| d.join("ShareX.exe")).filter(|p| p.exists());
    let personal = crate::sharex_import::find_local();
    if sharex_exe.is_none() {
        r.notes.push("ShareX isn't installed on this PC, so only Sharecrab's side could be measured.".into());
    }

    // ---- Storage
    say("Measuring program sizes…");
    let (sx_bytes, sx_files) = sharex_dir.as_deref().map(dir_size).unwrap_or((0, 0));
    let me = std::env::current_exe().ok();
    let sc_exe = me.clone();
    let sc_bytes = sc_exe.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
    r.rows.push(Row {
        area: "Storage",
        aspect: "Program on disk".into(),
        sharex: format!("{} in {sx_files} files", mb(sx_bytes)),
        sharecrab: format!("{} in 1 file", mb(sc_bytes)),
        better: lower(sx_bytes as f64, sc_bytes as f64),
        how: "All files in ShareX's install folder; the Sharecrab program file that's running".into(),
    });
    let mib = |b: u64| b as f64 / 1_048_576.0;
    chart(&mut r, "Storage", "Program on disk", "MB", (sx_bytes > 0).then(|| mib(sx_bytes)), (sc_bytes > 0).then(|| mib(sc_bytes)), true);
    let sx_data = personal.as_deref().map(|d| {
        ["ApplicationConfig.json", "HotkeysConfig.json", "UploadersConfig.json", "History.db", "History.json"]
            .iter()
            .filter_map(|f| std::fs::metadata(d.join(f)).ok())
            .map(|m| m.len())
            .sum::<u64>()
    });
    let sc_data: u64 = [Settings::path(), history::path()].iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
    let items = history::load();
    let sx_items = items.iter().filter(|i| made_by_sharex(i)).count();
    r.rows.push(Row {
        area: "Storage",
        aspect: "Settings and history files".into(),
        sharex: sx_data.map(|b| format!("{} ({} entries)", kb(b), sx_items)).unwrap_or_else(|| "not found".into()),
        sharecrab: format!("{} ({} entries)", kb(sc_data), items.len()),
        better: match sx_data {
            // Per history entry, so a longer history isn't counted against either.
            Some(b) if sx_items > 0 && !items.is_empty() => lower(b as f64 / sx_items as f64, sc_data as f64 / items.len() as f64),
            _ => Better::Unmeasured,
        },
        how: "Settings, hotkeys, destinations and history files; compared per history entry".into(),
    });

    if let Some(b) = sx_data.filter(|_| sx_items > 0 && !items.is_empty()) {
        chart(&mut r, "Storage", "Settings and history per entry", "bytes", Some(b as f64 / sx_items as f64), Some(sc_data as f64 / items.len() as f64), true);
    }

    // Saved screenshots: what each program's PNGs cost per megapixel, from the files on disk.
    say("Reading saved screenshots…");
    let sx_png = png_cost(items.iter().filter(|i| made_by_sharex(i)));
    let sc_png = png_cost(items.iter().filter(|i| !made_by_sharex(i)));
    r.rows.push(Row {
        area: "Storage",
        aspect: "PNG screenshot size".into(),
        sharex: sx_png.map(|(b, n)| format!("{} per megapixel ({n} files)", kb(b as u64))).unwrap_or_else(|| "no PNGs found".into()),
        sharecrab: sc_png.map(|(b, n)| format!("{} per megapixel ({n} files)", kb(b as u64))).unwrap_or_else(|| "no PNGs yet".into()),
        better: Better::Unmeasured,
        how: "Average of the newest 300 PNG files each program saved. They show different things, so nobody is called better".into(),
    });


    // The fair screenshot test: PNGs ShareX saved, and the very same pixels saved by Sharecrab.
    say("Saving ShareX's own pictures again with Sharecrab...");
    let since = sharex_exe.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
    if let Some((n, theirs, ours, squeezed)) = same_pixels(&items, since) {
        r.rows.push(Row {
            area: "Storage",
            aspect: "The same pictures as PNG".into(),
            sharex: format!("{} ({n} pictures)", kb(theirs)),
            sharecrab: format!("{} (at once {})", kb(squeezed), kb(ours)),
            better: lower(theirs as f64, squeezed as f64),
            how: "The newest PNGs your ShareX 22.4 saved: the same pixels saved by Sharecrab at once, and after its squeezing in the background (checked identical)".into(),
        });
        chart(&mut r, "Storage", "The same pictures as PNG", "KB", Some(theirs as f64 / 1024.0), Some(squeezed as f64 / 1024.0), true);
    }

    // ---- Speed: start-up
    say("Timing Sharecrab's start…");
    let sc_start = me.as_deref().map(|p| median((0..3).filter_map(|_| time_start(p, &["--bench-start"])).collect()));
    let sx_running = processes("ShareX.exe");
    let mut sx_start = None;
    let mut started_pid = None;
    if let (true, true, Some(exe)) = (start_sharex, sx_running.is_empty(), sharex_exe.as_ref()) {
        say("Starting ShareX once to time it…");
        if let Some((d, child)) = start_and_wait(exe, &["-silent"]) {
            sx_start = Some(d);
            started_pid = Some(child);
        }
    }
    r.rows.push(Row {
        area: "Speed",
        aspect: "Start until ready".into(),
        sharex: match sx_start {
            Some(d) => ms(d),
            None if !sx_running.is_empty() => "not timed (already running)".into(),
            None => "not timed".into(),
        },
        sharecrab: sc_start.flatten().map(ms).unwrap_or_else(|| "not timed".into()),
        better: match (sx_start, sc_start.flatten()) {
            (Some(a), Some(b)) => lower(a.as_secs_f64(), b.as_secs_f64()),
            _ => Better::Unmeasured,
        },
        how: if sx_start.is_some() {
            "Started each program and waited until it was ready for input (Sharecrab: middle of 3 starts)".into()
        } else if !sx_running.is_empty() {
            "ShareX is already running, so its start can't be timed; close it and run again to include it".into()
        } else {
            "Tick \"Also start ShareX\" to time ShareX's start too".into()
        },
    });

    chart(&mut r, "Speed", "Start until ready", "ms", sx_start.map(|d| d.as_secs_f64() * 1000.0), sc_start.flatten().map(|d| d.as_secs_f64() * 1000.0), true);

    // ---- Speed and quality: a capture through Sharecrab's real code
    say("Timing a screenshot…");
    let screen = capture::cursor_monitor();
    let grabs: Vec<Duration> = (0..5)
        .filter_map(|_| {
            let t = Instant::now();
            capture::grab(screen, false).map(|_| t.elapsed())
        })
        .collect();
    let grab_ms = median(grabs);
    if let Some(img) = capture::grab(screen, false) {
        let mut s = settings.clone();
        s.image_format = settings::ImageFormat::Png;
        let t = Instant::now();
        let encoded = crate::tasks::encode(&img, &s);
        let enc_time = t.elapsed();
        if let Ok((png, _)) = encoded {
            let tmp = dir.join("screenshot (Sharecrab).png");
            let t = Instant::now();
            let _ = std::fs::write(&tmp, &png);
            let write_time = t.elapsed();
            // It shows whatever was on your screen: only measured, never kept.
            let _ = std::fs::remove_file(&tmp);
            let total = grab_ms.unwrap_or_default() + enc_time + write_time;
            r.rows.push(Row {
                area: "Speed",
                aspect: format!("Screenshot to saved file ({}×{})", img.width(), img.height()),
                sharex: "not measurable".into(),
                sharecrab: format!("{} (capture {}, PNG {}, write {})", ms(total), ms(grab_ms.unwrap_or_default()), ms(enc_time), ms(write_time)),
                better: Better::Unmeasured,
                how: "Sharecrab's own capture and save code on your active monitor; ShareX can't be driven from outside".into(),
            });
            let back = image::load_from_memory(&png).map(|b| b.to_rgba8().as_raw() == img.as_raw()).unwrap_or(false);
            r.rows.push(Row {
                area: "Quality",
                aspect: "Saved screenshot matches the screen".into(),
                sharex: "exact for PNGs (a lossy JPEG above 2 MB by default)".into(),
                sharecrab: if back { "every pixel identical (checked)".into() } else { "differs".into() },
                better: if back { Better::Even } else { Better::ShareX },
                how: "Sharecrab's saved PNG decoded and compared pixel by pixel; ShareX's default from its settings (ImageAutoUseJPEG on, 2048 KB)".into(),
            });
        }
    }

    // ---- The test picture: shown on screen, captured by both, checked against the original
    let ff_for_test = crate::convert::find_ffmpeg(&settings.ffmpeg_path);
    test_picture(&mut r, &settings, &dir, sharex_exe.as_deref(), personal.as_deref(), ff_for_test.as_deref(), on_screen, say);

    // Lossy saves among each program's screenshots.
    let (sx_jpg, sx_all) = lossy_share(items.iter().filter(|i| made_by_sharex(i)));
    let (sc_jpg, sc_all) = lossy_share(items.iter().filter(|i| !made_by_sharex(i)));
    r.rows.push(Row {
        area: "Quality",
        aspect: "Screenshots saved lossy (JPEG)".into(),
        sharex: share_text(sx_jpg, sx_all),
        sharecrab: share_text(sc_jpg, sc_all),
        better: if sx_all == 0 || sc_all == 0 {
            Better::Unmeasured
        } else {
            let (a, b) = (sx_jpg as f64 / sx_all as f64, sc_jpg as f64 / sc_all as f64);
            if (a - b).abs() < 0.01 {
                Better::Even
            } else if b < a {
                Better::Sharecrab
            } else {
                Better::ShareX
            }
        },
        how: "Picture files in your history by type (fewer lossy files = more detail kept)".into(),
    });

    if sx_all > 0 && sc_all > 0 {
        chart(&mut r, "Quality", "Screenshots saved lossy (JPEG)", "%", Some(sx_jpg as f64 * 100.0 / sx_all as f64), Some(sc_jpg as f64 * 100.0 / sc_all as f64), true);
    }

    // ---- Recording (Sharecrab's own recorder; ShareX records through ffmpeg)
    say("Recording 3 seconds of the screen…");
    let ff = crate::convert::find_ffmpeg(&settings.ffmpeg_path);
    let sx_rec = ff.as_deref().and_then(|f| {
        say("Recording 3 seconds the way ShareX does (ffmpeg)…");
        ffmpeg_test(f, screen, &dir.join("recording (ShareX's way, ffmpeg).mp4"))
    });
    if let Some(rec) = record_test(screen, &dir.join("recording (Sharecrab).mp4")) {
        // These clips show whatever was on your screen: only timed, never kept.
        let _ = std::fs::remove_file(dir.join("recording (Sharecrab).mp4"));
        let _ = std::fs::remove_file(dir.join("recording (ShareX's way, ffmpeg).mp4"));
        let rec_how = "3 seconds of your active monitor at 30 fps: Sharecrab's built-in recorder, and ShareX's optional ffmpeg mode (x264 ultrafast, CRF 28) run through ShareX's own ffmpeg. ShareX's default is its own hardware recorder at 10,000 kbps, which can't be driven from outside, so nobody is called better";
        r.rows.push(Row {
            area: "Speed",
            aspect: "Screen recording, 30 fps for 3 s".into(),
            sharex: match &sx_rec {
                Some(x) => format!("{} frames, {} dropped", x.frames, x.dropped),
                None => "needs ffmpeg (not on this PC)".into(),
            },
            sharecrab: format!("{} frames encoded + {} unchanged (no work needed), {} dropped ({})", rec.frames, rec.unchanged, rec.dropped, rec.encoder),
            better: Better::Unmeasured,
            how: rec_how.into(),
        });
        r.rows.push(Row {
            area: "Usage",
            aspect: "Processor while recording".into(),
            sharex: sx_rec.as_ref().map(|x| format!("{:.0} % of one core", x.cpu_percent)).unwrap_or_else(|| "not measured".into()),
            sharecrab: format!("{:.0} % of one core", rec.cpu_percent),
            better: Better::Unmeasured,
            how: "Processor time used during the 3-second test recordings (Sharecrab: once its encoder is set up; ShareX: the ffmpeg it runs, start-up included as it can't be separated)".into(),
        });
        r.rows.push(Row {
            area: "Storage",
            aspect: "Recording size per second".into(),
            sharex: sx_rec.as_ref().map(|x| mb(x.bytes / 3)).unwrap_or_else(|| "not measured".into()),
            sharecrab: mb(rec.bytes / 3),
            better: Better::Unmeasured,
            how: "Size of the 3-second test recordings (smaller isn't always better: it can mean less detail)".into(),
        });
        if let Some(x) = &sx_rec {
            chart(&mut r, "Speed", "Frames dropped while recording 3 s (ShareX: its ffmpeg mode)", "frames", Some(x.dropped as f64), Some(rec.dropped as f64), true);
            chart(&mut r, "Usage", "Processor while recording (ShareX: its ffmpeg mode)", "% of a core", Some(x.cpu_percent), Some(rec.cpu_percent), true);
            chart(&mut r, "Storage", "Recording size per second (ShareX: its ffmpeg mode)", "MB", Some(x.bytes as f64 / 3.0 / 1_048_576.0), Some(rec.bytes as f64 / 3.0 / 1_048_576.0), true);
        }
        r.rows.push(Row {
            area: "Quality",
            aspect: "Recording video".into(),
            sharex: "its own hardware H.264 recorder at 10000 kbps (default); ffmpeg as an option".into(),
            sharecrab: format!("H.264 at up to {} kbps on {}", settings.bitrate_for(screen.w, screen.h, 30), rec.encoder),
            better: Better::Unmeasured,
            how: "Recorder settings: ShareX's defaults from its code (FFmpegOptions), Sharecrab's from its settings".into(),
        });
    }
    // ---- The recorders' encoders on the same moving pictures, off screen
    #[cfg(windows)]
    for (game, name) in [(true, "game-like motion"), (false, "scrolling text")] {
        say("Encoding moving pictures both ways (nothing is shown)...");
        let frames = crate::testimage::moving(game, 2560, 1440, 45);
        let kbps = settings.bitrate_for(2560, 1440, 30);
        let (sx, sc) = (measured::encode_and_measure(&frames, 30, 10_000, true), measured::encode_and_measure(&frames, 30, kbps, false));
        if let (Some(a), Some(b)) = (sx, sc) {
            let how = format!("45 made-up frames, 2560x1440 at 30: ShareX's own recorder settings read from its code (Main profile, 10000 kbps) and Sharecrab's (up to {kbps} kbps) through the same Windows encoder; brightness compared with the original frames");
            let better = if (a.1 - b.1).abs() < 0.2 { Better::Even } else if b.1 > a.1 { Better::Sharecrab } else { Better::ShareX };
            r.rows.push(Row { area: "Quality", aspect: format!("Recording, {name}"), sharex: format!("{:.1} dB", a.1), sharecrab: format!("{:.1} dB", b.1), better, how: how.clone() });
            r.rows.push(Row { area: "Storage", aspect: format!("Recording size, {name}"), sharex: kb(a.0), sharecrab: kb(b.0), better: lower(a.0 as f64, b.0 as f64), how });
            chart(&mut r, "Quality", &format!("Recording quality, {name}"), "dB", Some(a.1), Some(b.1), false);
            chart(&mut r, "Storage", &format!("Recording size, {name}"), "KB", Some(a.0 as f64 / 1024.0), Some(b.0 as f64 / 1024.0), true);
        }
    }

    // ---- GIF: Sharecrab's built-in GIF against ShareX's way (record, then convert with ffmpeg)
    say("Making a 3-second GIF both ways (nothing is shown)…");
    // The same made-up frames for both: a still second, then scrolling text.
    let gif_area = Rect { x: 0, y: 0, w: 960, h: 540 };
    let frames = gif_frames(gif_area.w as u32, gif_area.h as u32);
    let sx_gif = ff.as_deref().and_then(|f| ffmpeg_gif_test(f, gif_area, &frames, &dir.join("gif (ShareX's way, ffmpeg).gif")));
    let sc_gif = gif_test(gif_area, &frames, &dir.join("gif (Sharecrab).gif"));
    if sx_gif.is_some() {
        r.media.push(("ShareX's GIF (recorded, then converted with ffmpeg)".into(), dir.join("gif (ShareX's way, ffmpeg).gif")));
    }
    if sc_gif.is_some() {
        r.media.push(("Sharecrab's GIF (made while recording)".into(), dir.join("gif (Sharecrab).gif")));
    }
    if let Some(g) = &sc_gif {
        let area_text = format!("{}×{}, 15 fps, 3 s", gif_area.w, gif_area.h);
        r.rows.push(Row {
            area: "Storage",
            aspect: format!("GIF size ({area_text})"),
            sharex: sx_gif.as_ref().map(|x| kb(x.bytes)).unwrap_or_else(|| "needs ffmpeg".into()),
            sharecrab: kb(g.bytes),
            better: Better::Unmeasured,
            how: "The same 45 made-up frames (a still second, then scrolling text) given to both, off screen: ShareX's optional ffmpeg way, not its own GIF writer (H.264 first, then its palette with sierra2_4a dithering) and Sharecrab's GIF encoder (only changed parts stored)".into(),
        });
        r.rows.push(Row {
            area: "Usage",
            aspect: format!("Processor for a GIF ({area_text})"),
            sharex: sx_gif.as_ref().map(|x| format!("{:.2} s", x.cpu_seconds)).unwrap_or_else(|| "needs ffmpeg".into()),
            sharecrab: format!("{:.2} s", g.cpu_seconds),
            better: Better::Unmeasured,
            how: "Processor time to make the GIF from the same frames, without reading the screen (ShareX's ffmpeg way: both runs)".into(),
        });
        if let Some(x) = &sx_gif {
            chart(&mut r, "Storage", "GIF size (3 s; ShareX: its ffmpeg option)", "KB", Some(x.bytes as f64 / 1024.0), Some(g.bytes as f64 / 1024.0), true);
            chart(&mut r, "Usage", "Processor time for a 3-second GIF (ShareX: its ffmpeg option)", "s", Some(x.cpu_seconds), Some(g.cpu_seconds), true);
        }
    }

    // ---- Video converter: the same made-up video converted to MP4 both ways
    #[cfg(windows)]
    {
        say("Converting a video both ways…");
        if let Some((sc, sx)) = convert_test(ff.as_deref(), &dir) {
            let secs = |c: &ConvTest| format!("{:.2} s (processor {:.2} s)", c.wall, c.cpu);
            let how = "A made-up 2-second 960x540 video at 30 frames (game-like motion) made into MP4 by each: Sharecrab's converter at High (Windows' H.264 encoder on the graphics card when there is one) and ShareX's way, its ffmpeg with x264 at ffmpeg's defaults (CRF 23, medium). Closeness is against the pictures of the source video";
            r.rows.push(Row {
                area: "Speed",
                aspect: "Video converter: time for 2 s of 960×540".into(),
                sharex: sx.as_ref().map(secs).unwrap_or_else(|| "needs ffmpeg".into()),
                sharecrab: secs(&sc),
                better: sx.as_ref().map(|x| lower(x.wall, sc.wall)).unwrap_or(Better::Unmeasured),
                how: how.into(),
            });
            r.rows.push(Row {
                area: "Quality",
                aspect: "Video converter: closeness to the source".into(),
                sharex: sx.as_ref().map(|x| format!("{:.1} dB, {}", x.psnr, kb(x.bytes))).unwrap_or_else(|| "needs ffmpeg".into()),
                sharecrab: format!("{:.1} dB, {}", sc.psnr, kb(sc.bytes)),
                better: match &sx {
                    // Closer and not bigger, or as close and smaller.
                    Some(x) if sc.psnr >= x.psnr + 0.3 && sc.bytes as f64 <= x.bytes as f64 * 1.05 => Better::Sharecrab,
                    Some(x) if x.psnr >= sc.psnr + 0.3 && x.bytes as f64 <= sc.bytes as f64 * 1.05 => Better::ShareX,
                    Some(_) => Better::Unmeasured,
                    None => Better::Unmeasured,
                },
                how: format!("{how}. Bigger dB is closer; a bigger file can buy closeness, so both are shown."),
            });
            if let Some(x) = &sx {
                chart(&mut r, "Speed", "Video converter: 2 s of 960×540 to MP4", "s", Some(x.wall), Some(sc.wall), true);
                chart(&mut r, "Quality", "Video converter: closeness to the source", "dB", Some(x.psnr), Some(sc.psnr), false);
            }
        }
    }

    // ---- Usage: the running programs (ShareX started above counts too)
    say("Watching memory and processor use…");
    let sx_pids: Vec<u32> = if let Some(p) = started_pid { vec![p] } else { processes("ShareX.exe").into_iter().map(|p| p.0).collect() };
    let own = std::process::id();
    let sc_pids: Vec<u32> = processes("sharecrab.exe").into_iter().map(|p| p.0).filter(|p| *p != own).collect();
    // In the app the running copy is this one; from the command line, another copy in the tray.
    let sc_pid = sc_pids.first().copied().or_else(|| (!std::env::args().any(|a| a == "--compare")).then_some(own));
    let sx_use = sx_pids.first().and_then(|p| usage(*p, Duration::from_secs(3)));
    let sc_use = sc_pid.and_then(|p| usage(p, Duration::from_secs(3)));
    let not_running = |name: &str| format!("{name} isn't running");
    let pair = |f: &dyn Fn(&Usage) -> f64, text: &dyn Fn(&Usage) -> String| {
        (
            sx_use.as_ref().map(text).unwrap_or_else(|| not_running("ShareX")),
            sc_use.as_ref().map(text).unwrap_or_else(|| not_running("Sharecrab")),
            match (&sx_use, &sc_use) {
                (Some(a), Some(b)) => lower(f(a).max(0.0001), f(b).max(0.0001)),
                _ => Better::Unmeasured,
            },
        )
    };
    let how_running = "Read from the running program (Windows' process counters)";
    let (a, b, w) = pair(&|u| u.working_set as f64, &|u| mb(u.working_set));
    r.rows.push(Row { area: "Usage", aspect: "Memory in use (working set)".into(), sharex: a, sharecrab: b, better: w, how: how_running.into() });
    let (a, b, w) = pair(&|u| u.private as f64, &|u| mb(u.private));
    r.rows.push(Row { area: "Usage", aspect: "Memory of its own (private)".into(), sharex: a, sharecrab: b, better: w, how: how_running.into() });
    let (a, b, w) = pair(&|u| u.threads as f64, &|u| u.threads.to_string());
    r.rows.push(Row { area: "Usage", aspect: "Threads".into(), sharex: a, sharecrab: b, better: w, how: how_running.into() });
    let (a, b, w) = pair(&|u| u.handles as f64, &|u| u.handles.to_string());
    r.rows.push(Row { area: "Usage", aspect: "Windows handles".into(), sharex: a, sharecrab: b, better: w, how: how_running.into() });
    let (a, b, w) = pair(&|u| u.idle_cpu, &|u| format!("{:.2} %", u.idle_cpu));
    r.rows.push(Row {
        area: "Usage",
        aspect: "Processor while waiting".into(),
        sharex: a,
        sharecrab: b,
        better: w,
        how: "Processor time used over 3 seconds while nothing was being captured".into(),
    });
    if let (Some(a), Some(b)) = (&sx_use, &sc_use) {
        chart(&mut r, "Usage", "Memory in use", "MB", Some(a.working_set as f64 / 1_048_576.0), Some(b.working_set as f64 / 1_048_576.0), true);
        chart(&mut r, "Usage", "Memory of its own", "MB", Some(a.private as f64 / 1_048_576.0), Some(b.private as f64 / 1_048_576.0), true);
        chart(&mut r, "Usage", "Threads", "", Some(a.threads as f64), Some(b.threads as f64), true);
        chart(&mut r, "Usage", "Windows handles", "", Some(a.handles as f64), Some(b.handles as f64), true);
        chart(&mut r, "Usage", "Processor while waiting", "% of a core", Some(a.idle_cpu), Some(b.idle_cpu), true);
    }
    if let Some(pid) = started_pid {
        stop(pid);
        r.notes.push("ShareX was started for the test and closed again afterwards.".into());
    }

    // ---- Features
    say("Comparing features…");
    r.features = FEATURES.to_vec();
    let have = |h: Has| FEATURES.iter().filter(|f| f.1 == h).count();
    let total = FEATURES.len();
    r.rows.push(Row {
        area: "Features",
        aspect: "ShareX actions Sharecrab has".into(),
        sharex: format!("{total} of {total}"),
        sharecrab: format!(
            "{} of {total} ({} as hotkeys, {} in menus){}",
            have(Has::Hotkey) + have(Has::InApp),
            have(Has::Hotkey),
            have(Has::InApp),
            if have(Has::Partly) > 0 { format!(" + {} partly", have(Has::Partly)) } else { String::new() }
        ),
        better: if have(Has::Hotkey) + have(Has::InApp) == total { Better::Even } else { Better::ShareX },
        how: "ShareX 22.4's own action list (HotkeyType), each checked against Sharecrab".into(),
    });
    chart(&mut r, "Features", "ShareX actions available", "", Some(total as f64), Some((have(Has::Hotkey) + have(Has::InApp)) as f64), false);
    r.rows.push(Row {
        area: "Features",
        aspect: "Records the screen without extra downloads".into(),
        sharex: "yes (built-in, uses the graphics card; ffmpeg included)".into(),
        sharecrab: "yes (built-in, uses the graphics card)".into(),
        better: Better::Even,
        how: "ShareX 22.4's settings (ScreenRecordUseNative on) and its folder, which includes ffmpeg.exe".into(),
    });
    r.rows.push(Row {
        area: "Features",
        aspect: "Keeps fullscreen games in fullscreen".into(),
        sharex: "no (its region picker takes focus)".into(),
        sharecrab: "yes".into(),
        better: Better::Sharecrab,
        how: "Behaviour reported by you; Sharecrab captures games through the graphics driver without taking focus".into(),
    });

    // ---- Your setup: what carries over from your ShareX
    if let Some(dir) = personal.as_deref() {
        say("Checking your ShareX setup…");
        if let Ok(found) = crate::sharex_import::read_folder(dir) {
            let (mapped, total, missing) = crate::sharex_import::hotkey_coverage(&found);
            if total > 0 {
                r.rows.push(Row {
                    area: "Your setup",
                    aspect: "Your ShareX hotkeys Sharecrab can do".into(),
                    sharex: format!("{total} set up"),
                    sharecrab: if missing.is_empty() { format!("all {total}") } else { format!("{mapped} of {total} (not: {})", missing.join(", ")) },
                    better: if mapped == total { Better::Even } else { Better::ShareX },
                    how: "HotkeysConfig.json in your ShareX folder".into(),
                });
            }
        }
    }
    let same = |a: bool| if a { Better::Even } else { Better::Unmeasured };
    let d = Settings::default();
    r.rows.push(Row {
        area: "Your setup",
        aspect: "Default hotkeys".into(),
        sharex: "PrtSc, Ctrl/Alt/Shift+PrtSc, Ctrl+Shift+PrtSc".into(),
        sharecrab: d.hotkeys.iter().map(|h| h.text()).collect::<Vec<_>>().join(", "),
        better: same(true),
        how: "ShareX's defaults from its code (HotkeysConfig), Sharecrab's defaults".into(),
    });
    r.rows.push(Row {
        area: "Your setup",
        aspect: "File names".into(),
        sharex: "%ra{10} (10 random letters/digits)".into(),
        sharecrab: d.name_pattern.clone(),
        better: same(d.name_pattern == "%pn_%ra{10}"),
        how: "ShareX's default name pattern from its code, Sharecrab's default (the same with the program in front)".into(),
    });
    if !r.charts.is_empty() {
        let p = dir.join("charts.png");
        if charts_picture(&r.charts).save(&p).is_ok() {
            r.media.insert(0, ("The charts as a picture".into(), p));
        }
    }
    let _ = std::fs::write(dir.join("report.md"), r.markdown());
    say("Done.");
    r
}

/// The charts drawn into one picture (dark, like the app), for the report and for pasting.
pub fn charts_picture(charts: &[Chart]) -> image::RgbaImage {
    use crate::icons::geo::{Color32, Pos2};
    let (w, row_h, top) = (900u32, 84u32, 16u32);
    let h = top + row_h * charts.len() as u32 + 8;
    let Some(mut pm) = tiny_skia::Pixmap::new(w, h) else { return image::RgbaImage::new(1, 1) };
    pm.fill(tiny_skia::Color::from_rgba8(0x20, 0x20, 0x20, 255));
    let rect = |pm: &mut tiny_skia::Pixmap, x: f32, y: f32, rw: f32, rh: f32, c: [u8; 3]| {
        if let Some(r) = tiny_skia::Rect::from_xywh(x, y, rw.max(0.0), rh) {
            let mut p = tiny_skia::Paint::default();
            p.set_color_rgba8(c[0], c[1], c[2], 255);
            pm.fill_rect(r, &p, tiny_skia::Transform::identity(), None);
        }
    };
    let white = Color32::from_rgb(0xEE, 0xEE, 0xEE);
    let weak = Color32::from_rgb(0x9A, 0x9A, 0x9A);
    let green = [0x66, 0xBB, 0x6A];
    for (i, c) in charts.iter().enumerate() {
        let y = (top + row_h * i as u32) as f32;
        let hint = if c.lower_better { "smaller is better" } else { "bigger is better" };
        crate::editor::draw_text(&mut pm, Pos2::new(16.0, y), &format!("{}  ·  {} · {hint}", c.title, c.area), white, 17.0, false);
        let max = c.sharex.max(c.sharecrab).max(1e-9);
        let better = c.better();
        for (k, (name, v, side)) in [("ShareX", c.sharex, Better::ShareX), ("Sharecrab", c.sharecrab, Better::Sharecrab)].into_iter().enumerate() {
            let by = y + 26.0 + k as f32 * 24.0;
            crate::editor::draw_text(&mut pm, Pos2::new(16.0, by), name, weak, 15.0, false);
            let (bx, bw) = (110.0, 620.0);
            rect(&mut pm, bx, by + 2.0, bw, 16.0, [0x33, 0x33, 0x33]);
            let len = ((v / max) as f32 * bw).max(if v > 0.0 { 3.0 } else { 0.0 });
            rect(&mut pm, bx, by + 2.0, len, 16.0, if better == side { green } else { [0x80, 0x80, 0x80] });
            let col = if better == side { Color32::from_rgb(green[0], green[1], green[2]) } else { white };
            crate::editor::draw_text(&mut pm, Pos2::new(bx + bw + 12.0, by), &c.value(v), col, 15.0, false);
        }
    }
    // tiny-skia keeps premultiplied pixels; everything here is opaque, so they're the same.
    image::RgbaImage::from_raw(w, h, pm.data().to_vec()).unwrap_or_else(|| image::RgbaImage::new(1, 1))
}

// ---------------------------------------------------------------- helpers

/// Add a chart when both sides were measured.
fn chart(r: &mut Report, area: &'static str, title: &str, unit: &'static str, sharex: Option<f64>, sharecrab: Option<f64>, lower_better: bool) {
    if let (Some(a), Some(b)) = (sharex, sharecrab) {
        if a.is_finite() && b.is_finite() && a >= 0.0 && b >= 0.0 && (a > 0.0 || b > 0.0) {
            r.charts.push(Chart { area, title: title.into(), unit, sharex: a, sharecrab: b, lower_better });
        }
    }
}

fn kb(b: u64) -> String {
    if b >= 1_048_576 {
        mb(b)
    } else {
        format!("{} KB", (b + 512) / 1024)
    }
}

fn made_by_sharex(i: &Item) -> bool {
    i.source == "ShareX" || i.source == "Imported"
}

fn share_text(n: usize, of: usize) -> String {
    if of == 0 {
        return "no pictures".into();
    }
    format!("{n} of {of} ({:.0} %)", n as f64 * 100.0 / of as f64)
}

fn lossy_share<'a>(it: impl Iterator<Item = &'a Item>) -> (usize, usize) {
    let mut jpg = 0;
    let mut all = 0;
    for i in it.filter(|i| i.kind == Kind::Image) {
        let ext = Path::new(&i.path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        all += 1;
        if ext == "jpg" || ext == "jpeg" {
            jpg += 1;
        }
    }
    (jpg, all)
}

/// The newest PNGs ShareX itself saved (since this version was installed), and the same pixels saved
/// by Sharecrab at once and squeezed: (pictures, ShareX's bytes, at once, squeezed). Read only.
fn same_pixels(items: &[Item], since: Option<std::time::SystemTime>) -> Option<(usize, u64, u64, u64)> {
    let since = since?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let mut list: Vec<&Item> = items.iter().filter(|i| i.source == "ShareX" && i.unix >= since && i.path.to_ascii_lowercase().ends_with(".png")).collect();
    list.sort_by_key(|i| std::cmp::Reverse(i.unix));
    let (mut n, mut theirs, mut ours, mut best) = (0, 0u64, 0u64, 0u64);
    for i in list.into_iter().take(40) {
        let p = Path::new(&i.path);
        let (Ok(data), Ok(img)) = (std::fs::read(p), image::open(p)) else { continue };
        let mut png = Vec::new();
        if crate::tasks::png_bytes(&img.to_rgba8(), false, &mut png).is_err() {
            continue;
        }
        n += 1;
        theirs += data.len() as u64;
        ours += png.len() as u64;
        best += crate::squeeze::smaller(&png).map(|s| s.len()).unwrap_or(png.len()) as u64;
    }
    (n > 0).then_some((n, theirs, ours, best))
}

/// Average bytes per megapixel of the newest 300 PNGs still on disk, and how many were read.
fn png_cost<'a>(it: impl Iterator<Item = &'a Item>) -> Option<(f64, usize)> {
    let mut list: Vec<&Item> = it.filter(|i| i.path.to_ascii_lowercase().ends_with(".png")).collect();
    list.sort_by_key(|i| std::cmp::Reverse(i.unix));
    let (mut bytes, mut pixels, mut n) = (0u64, 0u64, 0usize);
    for i in list.into_iter().take(300) {
        let Some((w, h, len)) = png_dims(Path::new(&i.path)) else { continue };
        bytes += len;
        pixels += w as u64 * h as u64;
        n += 1;
    }
    (pixels > 0).then(|| (bytes as f64 / (pixels as f64 / 1e6), n))
}

/// Width and height from a PNG's header, plus its file size.
fn png_dims(p: &Path) -> Option<(u32, u32, u64)> {
    use std::io::Read;
    let len = std::fs::metadata(p).ok()?.len();
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).ok()?;
    if &head[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(head[20..24].try_into().ok()?);
    Some((w, h, len))
}

fn dir_size(dir: &Path) -> (u64, usize) {
    let (mut bytes, mut files) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => {
                    bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    files += 1;
                }
                _ => {}
            }
        }
    }
    (bytes, files)
}

fn sharex_install() -> Option<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|b| {
            let b = PathBuf::from(b);
            [b.join("ShareX"), b.join("Programs").join("ShareX")]
        })
        .find(|d| d.join("ShareX.exe").exists())
}

fn median(mut v: Vec<Duration>) -> Option<Duration> {
    if v.is_empty() {
        return None;
    }
    v.sort();
    Some(v[v.len() / 2])
}

fn now_text() -> String {
    history::local_time_text(std::time::SystemTime::now())
}

/// ShareX's default screen recording (ScreenRecordFPS 30, x264 ultrafast CRF 28, yuv420p)
/// through ffmpeg, as ShareX runs it, for 3 seconds.
fn ffmpeg_test(ffmpeg: &Path, screen: Rect, out: &Path) -> Option<RecTest> {
    let out = out.to_path_buf();
    let (w, h) = (screen.w / 2 * 2, screen.h / 2 * 2);
    let mut cmd = std::process::Command::new(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-benchmark", "-f", "gdigrab", "-framerate", "30", "-offset_x", &screen.x.to_string(), "-offset_y", &screen.y.to_string()])
        .args(["-video_size", &format!("{w}x{h}"), "-draw_mouse", "1", "-i", "desktop", "-t", "3"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "28", "-pix_fmt", "yuv420p"])
        .arg(&out)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let t = Instant::now();
    let child = cmd.spawn().ok()?;
    let output = child.wait_with_output().ok()?;
    let wall = t.elapsed();
    let log = String::from_utf8_lossy(&output.stderr).to_string();
    let last = |key: &str| log.rmatch_indices(key).next().and_then(|(i, _)| log[i + key.len()..].trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok());
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    if bytes == 0 {
        return None;
    }
    Some(RecTest {
        frames: last("frame=").unwrap_or(0),
        dropped: last("drop=").unwrap_or(0),
        unchanged: 0,
        encoder: "x264 (processor)".into(),
        bytes,
        cpu_percent: child_cpu(&log, wall),
    })
}

/// ffmpeg's own report of the processor time it used (`-benchmark` style `utime=`), or 0.
fn child_cpu(log: &str, wall: Duration) -> f64 {
    let get = |k: &str| log.rmatch_indices(k).next().and_then(|(i, _)| log[i + k.len()..].trim_start().trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.').split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?.parse::<f64>().ok());
    match (get("utime="), get("stime=")) {
        (Some(u), Some(s)) => (u + s) * 100.0 / wall.as_secs_f64(),
        _ => 0.0,
    }
}

/// Show the test picture, capture it with Sharecrab (a region exactly over it, and the whole
/// screen saved as Sharecrab saves it) and with ShareX (its full-screen capture, when it's running
/// and won't upload), then compare every saved result with the original.
fn test_picture(r: &mut Report, settings: &Settings, dir: &Path, sharex_exe: Option<&Path>, personal: Option<&Path>, ff: Option<&Path>, on_screen: bool, say: &dyn Fn(&str)) {
    use crate::testimage::{closeness, difference_picture};
    say("Showing the test picture and capturing it…");
    // Drawn at the screen's own size: it fills the screen with no scaling.
    let (tw, th) = crate::testimage::screen_size();
    let original = crate::testimage::make_sized(tw, th);
    let orig_path = dir.join("test picture (original).png");
    if original.save(&orig_path).is_ok() {
        r.media.push(("The test picture (original)".into(), orig_path));
    }
    // Every format on the original itself: size, speed, and what comes back.
    let raw = (original.width() * original.height() * 3) as f64;
    let mut fmt = |name: &str, enc: &dyn Fn(&image::RgbaImage) -> Option<Vec<u8>>| {
        let t = Instant::now();
        let Some(bytes) = enc(&original) else { return };
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let back = image::load_from_memory(&bytes).ok().map(|i| i.to_rgba8());
        let c = back.as_ref().and_then(|b| closeness(&original, b));
        if let Some(c) = c {
            let de = back.as_ref().and_then(|b| crate::testimage::colour_check(&original, b)).map(|k| k.mean_de).unwrap_or(0.0);
            r.formats.push(FormatResult { name: name.into(), bytes: bytes.len() as u64, ratio: raw / bytes.len() as f64, ms, exact: c.exact, psnr: c.psnr, de });
        }
    };
    let with = |f: settings::ImageFormat, fast: bool, auto_jpeg: bool| {
        let mut s = settings.clone();
        s.image_format = f;
        s.fast_png = fast;
        s.auto_jpeg = auto_jpeg;
        s
    };
    fmt("PNG (Sharecrab's default)", &|i| crate::tasks::encode(i, &with(settings::ImageFormat::Png, false, false)).ok().map(|x| x.0));
    fmt("PNG, faster saving", &|i| crate::tasks::encode(i, &with(settings::ImageFormat::Png, true, false)).ok().map(|x| x.0));
    fmt("WebP lossless", &|i| crate::tasks::encode(i, &with(settings::ImageFormat::WebP, false, false)).ok().map(|x| x.0));
    fmt("JPEG 90 (ShareX's automatic JPEG)", &|i| {
        let mut s = with(settings::ImageFormat::Jpeg, false, false);
        s.jpeg_quality = 90;
        crate::tasks::encode(i, &s).ok().map(|x| x.0)
    });

    // Recording the test picture, off screen: both encoders get exactly the same still frames,
    // as each program records a still screen (ShareX: 30 frames a second through x264 CRF 28;
    // Sharecrab: a fresh frame every half second through Windows' encoder).
    say("Recording the test picture both ways (nothing is shown)…");
    let png = dir.join("test picture (original).png");
    let sx_vid = ff.filter(|_| png.exists()).and_then(|f| {
        let out = dir.join("test recording (ShareX's way, ffmpeg).mp4");
        let mut cmd = std::process::Command::new(f);
        cmd.args(["-y", "-loglevel", "error", "-loop", "1", "-framerate", "30", "-i"])
            .arg(&png)
            .args(["-t", "3", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "28", "-pix_fmt", "yuv420p"])
            .arg(&out)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.status().ok()?.success().then_some(out)
    });
    #[cfg(windows)]
    let sc_vid = {
        let out = dir.join("test recording (Sharecrab).mp4");
        crate::rec_native::encode_still(&original, &out, 3.0, 30, settings.bitrate_for(original.width() as i32, original.height() as i32, 30)).ok().map(|_| out)
    };
    #[cfg(not(windows))]
    let sc_vid: Option<PathBuf> = None;
    video_rows(r, &original, sx_vid.as_deref(), sc_vid.as_deref(), settings.bitrate_for(original.width() as i32, original.height() as i32, 30));

    if !on_screen {
        r.notes.push("The test picture wasn't shown on screen, so the two programs' own screenshots of it weren't taken (tick the box on the page to include them; it fills the screen for a few seconds).".into());
        return;
    }
    let Some(shown) = crate::testimage::show(&original) else {
        r.notes.push("The test picture couldn't be shown on this screen (too small), so it wasn't captured.".into());
        return;
    };
    let at = shown.at;
    // The monitor the test fills: both programs capture just that monitor.
    let vs = shown.monitor;
    // Sharecrab: a region right over the picture, and the whole screen as it saves it.
    let sc_region = capture::grab(at, false);
    let t = Instant::now();
    // Sharecrab's window capture of the test window (the pointer is hidden over it anyway).
    #[cfg(windows)]
    let win = capture::window_rect(shown.window() as _).unwrap_or(vs);
    #[cfg(not(windows))]
    let win = vs;
    let sc_full = capture::grab(win, false).and_then(|img| crate::tasks::encode(&img, settings).ok().map(|(b, ext)| (img, b, ext)));
    let sc_full_ms = t.elapsed().as_secs_f64() * 1000.0;
    // ShareX: its full-screen capture, the same moment, while the picture is still showing.
    let sx = match (sharex_exe, personal) {
        (Some(_), Some(_)) if crate::testimage::STOPPED.load(std::sync::atomic::Ordering::SeqCst) => Err("the test picture was closed first".into()),
        (Some(exe), Some(p)) if !processes("ShareX.exe").is_empty() => {
            say("Asking ShareX to take a screenshot…");
            sharex_print_screen(exe, p)
        }
        (Some(_), _) if processes("ShareX.exe").is_empty() => Err("ShareX isn't running (start it, or tick the box above, to include it)".into()),
        _ => Err("ShareX isn't installed".into()),
    };
    drop(shown);
    if crate::testimage::STOPPED.load(std::sync::atomic::Ordering::SeqCst) {
        r.notes.push("The on-screen test picture was closed before both screenshots were taken, so they weren't compared.".into());
        return;
    }

    let crop = |img: &image::RgbaImage| -> Option<image::RgbaImage> {
        let (x, y) = ((at.x - vs.x) as u32, (at.y - vs.y) as u32);
        (img.width() >= x + at.w as u32 && img.height() >= y + at.h as u32).then(|| image::imageops::crop_imm(img, x, y, at.w as u32, at.h as u32).to_image())
    };
    // Sharecrab's saved full screenshot, read back from its file.
    let mut sc_saved = None;
    let mut sc_colour = None;
    let mut sx_colour = None;
    if let Some((img, bytes, ext)) = &sc_full {
        let p = dir.join(format!("test screenshot (Sharecrab).{ext}"));
        let _ = std::fs::write(&p, bytes);
        r.media.push(("Sharecrab's screenshot of the test window".into(), p));
        let back = image::load_from_memory(bytes).ok().map(|i| i.to_rgba8());
        let cropped = back.as_ref().and_then(|b| crop(b));
        let c = cropped.as_ref().and_then(|c| closeness(&original, c));
        sc_colour = cropped.as_ref().and_then(|c| crate::testimage::colour_check(&original, c)).map(|k| (k, crate::testimage::colour_tag(bytes)));
        sc_saved = Some((bytes.len() as u64, (img.width() * img.height() * 3) as f64 / bytes.len() as f64, ext.to_ascii_uppercase(), c));
    }
    let mut sx_saved = None;
    match &sx {
        Ok(file) => {
            let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
            let copy = dir.join(format!("test screenshot (ShareX).{}", ext.to_ascii_lowercase()));
            let _ = std::fs::copy(file, &copy);
            r.notes.push(format!("ShareX saved its test screenshot in its own folder as usual ({}) and copied it to the clipboard; Sharecrab left both as they are.", file.display()));
            r.media.push(("ShareX's screenshot of the test window".into(), copy));
            let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
            let img = image::open(file).ok().map(|i| i.to_rgba8());
            let c = img.as_ref().and_then(|i| crop(i)).and_then(|c| closeness(&original, &c));
            let file_bytes = std::fs::read(file).unwrap_or_default();
            sx_colour = img.as_ref().and_then(|i| crop(i)).and_then(|c| crate::testimage::colour_check(&original, &c)).map(|k| (k, crate::testimage::colour_tag(&file_bytes)));
            if let (Some(i), Some(_)) = (&img, c) {
                let d = dir.join("differences (ShareX).png");
                if let Some(cr) = crop(i) {
                    if difference_picture(&original, &cr).save(&d).is_ok() {
                        r.media.push(("Where ShareX's copy differs (brighter = further off)".into(), d));
                    }
                }
            }
            let ratio = img.as_ref().map(|i| (i.width() * i.height() * 3) as f64 / bytes.max(1) as f64).unwrap_or(0.0);
            sx_saved = Some((bytes, ratio, ext, c));
            if c.is_none() {
                r.notes.push("ShareX's screenshot of the test window wasn't the window's size, so its picture quality wasn't measured.".into());
            }
        }
        Err(e) => r.notes.push(format!("ShareX didn't take the test screenshot: {e}.")),
    }
    if let (Some(reg), true) = (&sc_region, true) {
        if let Some(c) = closeness(&original, reg) {
            r.rows.push(Row {
                area: "Test picture",
                aspect: "Region capture over the picture".into(),
                sharex: "not measurable".into(),
                sharecrab: format!("{:.2} % exact, {}", c.exact * 100.0, psnr_text(c.psnr)),
                better: Better::Unmeasured,
                how: "Sharecrab captured exactly the picture's area and compared it with the original".into(),
            });
        }
    }
    let pct = |c: &Option<crate::testimage::Closeness>| c.map(|c| format!("{:.2} %", c.exact * 100.0)).unwrap_or_else(|| "—".into());
    let side = |s: &Option<(u64, f64, String, Option<crate::testimage::Closeness>)>| s.as_ref().and_then(|x| x.3);
    let (sxc, scc) = (side(&sx_saved), side(&sc_saved));
    let higher = |a: f64, b: f64| lower(1.0 / a.max(1e-9), 1.0 / b.max(1e-9));
    r.rows.push(Row {
        area: "Test picture",
        aspect: "Saved screenshot: pixels exactly right".into(),
        sharex: pct(&sxc),
        sharecrab: pct(&scc),
        better: match (sxc, scc) {
            (Some(a), Some(b)) => higher(a.exact, b.exact),
            _ => Better::Unmeasured,
        },
        how: "Each program's window screenshot file of the test, read back, the test picture's area compared with the original pixel by pixel".into(),
    });
    r.rows.push(Row {
        area: "Test picture",
        aspect: "Saved screenshot: closeness (PSNR)".into(),
        sharex: sxc.map(|c| psnr_text(c.psnr)).unwrap_or_else(|| "—".into()),
        sharecrab: scc.map(|c| psnr_text(c.psnr)).unwrap_or_else(|| "—".into()),
        better: match (sxc, scc) {
            (Some(a), Some(b)) => higher(a.psnr.min(200.0), b.psnr.min(200.0)),
            _ => Better::Unmeasured,
        },
        how: "Peak signal-to-noise ratio against the original: higher is closer, 'identical' means no difference at all; above about 45 dB differences are hard to see".into(),
    });
    r.rows.push(Row {
        area: "Test picture",
        aspect: "Saved screenshot: largest colour error".into(),
        sharex: sxc.map(|c| format!("{} of 255", c.max_error)).unwrap_or_else(|| "—".into()),
        sharecrab: scc.map(|c| format!("{} of 255", c.max_error)).unwrap_or_else(|| "—".into()),
        better: match (sxc, scc) {
            (Some(a), Some(b)) => lower(a.max_error as f64 + 1.0, b.max_error as f64 + 1.0),
            _ => Better::Unmeasured,
        },
        how: "The biggest difference of any colour in any pixel of the picture's area".into(),
    });
    let file = |s: &Option<(u64, f64, String, Option<crate::testimage::Closeness>)>| s.as_ref().map(|x| format!("{} {} ({:.1} : 1)", kb(x.0), x.2, x.1)).unwrap_or_else(|| "—".into());
    r.rows.push(Row {
        area: "Test picture",
        aspect: "Screenshot file of the test window (compression)".into(),
        sharex: file(&sx_saved),
        sharecrab: file(&sc_saved),
        better: match (&sx_saved, &sc_saved) {
            (Some(a), Some(b)) => lower(a.0 as f64, b.0 as f64),
            _ => Better::Unmeasured,
        },
        how: "Size of each program's saved screenshot of the test window, which fills the screen (the same content for both), and how many times smaller than the raw picture it is; a lossy JPEG is smaller because it throws detail away".into(),
    });
    r.rows.push(Row {
        area: "Test picture",
        aspect: "Sharecrab: capture and save the test window".into(),
        sharex: "not measurable".into(),
        sharecrab: format!("{sc_full_ms:.0} ms"),
        better: Better::Unmeasured,
        how: "Sharecrab's full-screen capture and its save format with your settings".into(),
    });
    colour_rows(r, sx_colour.as_ref(), sc_colour.as_ref());
    if let (Some(a), Some(b)) = (sxc, scc) {
        chart(r, "Test picture", "Saved screenshot: pixels exactly right", "%", Some(a.exact * 100.0), Some(b.exact * 100.0), false);
        chart(r, "Test picture", "Saved screenshot: closeness (PSNR, 100 = identical)", "dB", Some(a.psnr.min(100.0)), Some(b.psnr.min(100.0)), false);
    }
    if let (Some(a), Some(b)) = (&sx_saved, &sc_saved) {
        chart(r, "Test picture", "Full-screen screenshot file size", "KB", Some(a.0 as f64 / 1024.0), Some(b.0 as f64 / 1024.0), true);
        chart(r, "Test picture", "Compression rate (times smaller than raw)", "x", Some(a.1), Some(b.1), false);
    }
}

/// Each recording of the test picture: its size, and its last picture against the original.
fn video_rows(r: &mut Report, original: &image::RgbaImage, sx: Option<&Path>, sc: Option<&Path>, kbps: u32) {
    let measure = |p: Option<&Path>| -> Option<(u64, crate::testimage::Closeness, crate::testimage::ColourCheck)> {
        let p = p?;
        let size = std::fs::metadata(p).ok()?.len();
        #[cfg(windows)]
        let frame = crate::rec_native::last_frame(p)?;
        #[cfg(not(windows))]
        let frame: image::RgbaImage = None?;
        let frame = if frame.dimensions() == original.dimensions() { frame } else { image::imageops::crop_imm(&frame, 0, 0, original.width().min(frame.width()), original.height().min(frame.height())).to_image() };
        let orig = image::imageops::crop_imm(original, 0, 0, frame.width(), frame.height()).to_image();
        Some((size, crate::testimage::closeness(&orig, &frame)?, crate::testimage::colour_check_any(&orig, &frame)?))
    };
    let (a, b) = (measure(sx), measure(sc));
    if let Some(p) = sx {
        r.media.push(("ShareX's way: 3 s recording of the test picture".into(), p.to_path_buf()));
    }
    if let Some(p) = sc {
        r.media.push(("Sharecrab: 3 s recording of the test picture".into(), p.to_path_buf()));
    }
    let how = format!("3 seconds of the still test picture, made off screen into a video by each: ShareX's optional ffmpeg mode (x264 ultrafast, CRF 28; not its default) and Sharecrab's encoder at up to {kbps} kbps");
    let show = |x: &Option<(u64, crate::testimage::Closeness, crate::testimage::ColourCheck)>, f: &dyn Fn(&(u64, crate::testimage::Closeness, crate::testimage::ColourCheck)) -> String| x.as_ref().map(f).unwrap_or_else(|| "—".into());
    r.rows.push(Row { area: "Test picture", aspect: "Recording: file size (3 s)".into(), sharex: show(&a, &|x| kb(x.0)), sharecrab: show(&b, &|x| kb(x.0)), better: Better::Unmeasured, how });
    if let (Some(x), Some(y)) = (&a, &b) {
        chart(r, "Test picture", "Recording: file size (3 s)", "KB", Some(x.0 as f64 / 1024.0), Some(y.0 as f64 / 1024.0), true);
    }
}

/// The colour grading rows: each program's saved screenshot of the test picture.
fn colour_rows(r: &mut Report, sx: Option<&(crate::testimage::ColourCheck, String)>, sc: Option<&(crate::testimage::ColourCheck, String)>) {
    use crate::testimage::ColourCheck;
    let text = |s: Option<&(ColourCheck, String)>, f: &dyn Fn(&ColourCheck) -> String| s.map(|x| f(&x.0)).unwrap_or_else(|| "—".into());
    let cmp = |f: &dyn Fn(&ColourCheck) -> f64| match (sx, sc) {
        (Some(a), Some(b)) => {
            let (x, y) = (f(&a.0), f(&b.0));
            if (x - y).abs() < 1e-6 { Better::Even } else { lower(x + 1e-6, y + 1e-6) }
        }
        _ => Better::Unmeasured,
    };
    let how = "Each program's saved screenshot of the test picture, against the original";
    let rows: Vec<(&str, Box<dyn Fn(&ColourCheck) -> String>, Box<dyn Fn(&ColourCheck) -> f64>, &str)> = vec![
        ("Colour accuracy (average ΔE)", Box::new(|c| format!("{:.2}", c.mean_de)), Box::new(|c| c.mean_de), "Colour difference over the whole picture (CIE ΔE): under 1 can't be seen, 1–2 only side by side, above 5 is obvious"),
        ("Worst colour (largest ΔE)", Box::new(|c| format!("{:.1}", c.max_de)), Box::new(|c| c.max_de), "The single pixel whose colour changed most"),
        ("Grey tones (tone curve)", Box::new(|c| if c.tone_error == 0.0 { "exact".into() } else { format!("off by up to {:.0} of 255", c.tone_error) }), Box::new(|c| c.tone_error), "Along the grey ramp from black to white: any brightening, darkening or gamma change"),
        ("Black and white levels", Box::new(|c| format!("{} – {}", c.black, c.white)), Box::new(|c| c.black as f64 + (255 - c.white) as f64), "Darkest and brightest grey kept (0 – 255 means none crushed or clipped)"),
        ("Colour cast on greys", Box::new(|c| if c.cast < 0.5 { "neutral".into() } else { format!("{:.1}", c.cast) }), Box::new(|c| c.cast), "How far the greys lean towards a colour (Lab units, under 1 is neutral)"),
        ("Saturation", Box::new(|c| format!("{:.1} %", c.saturation)), Box::new(|c| (c.saturation - 100.0).abs()), "Colourfulness of the colour bars and the photo-like area against the original (100 % = unchanged)"),
        ("Gradient steps (banding)", Box::new(|c| format!("{} / {} / {} / {} of 256", c.levels[0], c.levels[1], c.levels[2], c.levels[3])), Box::new(|c| (1024 - c.levels.iter().sum::<usize>()) as f64), "Distinct steps left in the red, green, blue and grey ramps; fewer means visible bands"),
    ];
    for (aspect, show, value, why) in rows {
        r.rows.push(Row { area: "Colour", aspect: aspect.into(), sharex: text(sx, &*show), sharecrab: text(sc, &*show), better: cmp(&*value), how: format!("{why}. {how}.") });
    }
    r.rows.push(Row {
        area: "Colour",
        aspect: "Colour profile in the file".into(),
        sharex: sx.map(|x| x.1.clone()).unwrap_or_else(|| "—".into()),
        sharecrab: sc.map(|x| x.1.clone()).unwrap_or_else(|| "—".into()),
        better: match (sx, sc) {
            (Some(a), Some(b)) if a.1 == b.1 => Better::Even,
            _ => Better::Unmeasured,
        },
        how: "Whether the saved file says which colours it means; without one, apps show it as sRGB, as the screen did".into(),
    });
    if let (Some(a), Some(b)) = (sx, sc) {
        chart(r, "Colour", "Colour accuracy (average ΔE)", "ΔE", Some(a.0.mean_de), Some(b.0.mean_de), true);
        chart(r, "Colour", "Gradient steps kept (of 1024)", "", Some(a.0.levels.iter().sum::<usize>() as f64), Some(b.0.levels.iter().sum::<usize>() as f64), false);
    }
}

/// Ask the running ShareX for a full-screen capture (its own command line, like its Print Screen
/// hotkey) and return the file it saved. Refused when ShareX's after-capture tasks would upload.
fn sharex_print_screen(exe: &Path, personal: &Path) -> Result<PathBuf, String> {
    let cfg: serde_json::Value = std::fs::read_to_string(personal.join("ApplicationConfig.json"))
        .ok()
        .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        .ok_or("its settings couldn't be read")?;
    let after = cfg.pointer("/DefaultTaskSettings/AfterCaptureJob").and_then(|v| v.as_str()).unwrap_or("");
    if after.contains("Upload") {
        return Err("its after-capture tasks would upload the picture, so it wasn't asked".into());
    }
    let custom = cfg.get("CustomScreenshotsPath").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty());
    let use_custom = cfg.get("UseCustomScreenshotsPath").and_then(|v| v.as_bool()).unwrap_or(false);
    let folder = match (use_custom, custom) {
        (true, Some(c)) => PathBuf::from(c),
        _ => personal.join("Screenshots"),
    };
    let since = std::time::SystemTime::now() - Duration::from_secs(1);
    // Its "active window" capture: the test window, which is in front and fills the screen.
    std::process::Command::new(exe).arg("-ActiveWindow").spawn().map_err(|e| e.to_string())?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(p) = newest_picture(&folder, since) {
            // Let ShareX finish writing it.
            let mut size = 0;
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(150));
                let now = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                if now > 0 && now == size {
                    return Ok(p);
                }
                size = now;
            }
            return Ok(p);
        }
    }
    Err(format!("no new screenshot appeared in {} within 15 seconds", folder.display()))
}

/// The newest picture file under `dir` (two folders deep) written after `since`.
fn newest_picture(dir: &Path, since: std::time::SystemTime) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if depth < 2 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if !["png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff"].contains(&ext.as_str()) {
                continue;
            }
            if let Ok(t) = m.modified() {
                if t >= since && best.as_ref().is_none_or(|b| t > b.0) {
                    best = Some((t, p));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// Remove what an earlier comparison left in its folder (only that folder, only files).
fn clear_folder(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// 45 frames (3 s at 15): the test picture still for a second, then text scrolling.
fn gif_frames(w: u32, h: u32) -> Vec<Vec<u8>> {
    let Some(mut pm) = tiny_skia::Pixmap::new(w, h * 2) else { return Vec::new() };
    pm.fill(tiny_skia::Color::from_rgba8(30, 30, 34, 255));
    for i in 0..(h * 2 / 22) {
        let text = format!("{i:03}  The quick brown fox jumps over the lazy dog, line {}", i * 7919);
        crate::editor::draw_text(&mut pm, crate::icons::geo::Pos2::new(16.0, (i * 22) as f32), &text, crate::icons::geo::Color32::from_rgb(225, 225, 225), 16.0, false);
    }
    (0..45u32)
        .map(|n| {
            let at = (n.saturating_sub(15) * 4) as usize * w as usize * 4;
            let mut px = pm.data()[at..at + (w * h * 4) as usize].to_vec();
            px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            px
        })
        .collect()
}

struct GifTest {
    bytes: u64,
    cpu_seconds: f64,
}

/// Sharecrab's built-in GIF of `area` for 3 seconds at 15 fps.
fn gif_test(area: Rect, frames: &[Vec<u8>], out: &Path) -> Option<GifTest> {
    let cpu0 = own_cpu();
    crate::rec_native::encode_gif_frames(frames, area.w as u32, area.h as u32, 15, out).ok()?;
    let cpu = own_cpu().saturating_sub(cpu0);
    let bytes = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    (bytes > 0).then_some(GifTest { bytes, cpu_seconds: cpu.as_secs_f64() })
}

/// ShareX's GIF filter with its defaults.
pub const SHAREX_GIF: &str = "palettegen=stats_mode=full[palette],[0:v][palette]paletteuse=dither=sierra2_4a:bayer_scale=2:new=1";

/// ShareX's GIF way with its defaults: record H.264 at the GIF frame rate (15), then convert
/// with palettegen (stats full) and paletteuse (sierra2_4a, bayer 2, new palette per frame).
fn ffmpeg_gif_test(ffmpeg: &Path, area: Rect, frames: &[Vec<u8>], out: &Path) -> Option<GifTest> {
    let raw = out.with_extension("frames.raw");
    std::fs::write(&raw, frames.concat()).ok()?;
    let tmp = out.with_extension("source.mp4");
    let run = |args: Vec<String>| -> Option<f64> {
        let mut cmd = std::process::Command::new(ffmpeg);
        cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let o = cmd.output().ok()?;
        let log = String::from_utf8_lossy(&o.stderr).to_string();
        Some(cpu_seconds(&log))
    };
    let a = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let mut rec = a(&["-y", "-hide_banner", "-benchmark", "-f", "rawvideo", "-pix_fmt", "bgra", "-framerate", "15"]);
    rec.extend(a(&["-video_size", &format!("{}x{}", area.w, area.h), "-i", &raw.to_string_lossy()]));
    rec.extend(a(&["-c:v", "libx264", "-preset", "ultrafast", "-crf", "28", "-pix_fmt", "yuv420p"]));
    rec.push(tmp.to_string_lossy().to_string());
    let c1 = run(rec);
    let _ = std::fs::remove_file(&raw);
    let c1 = c1?;
    let mut conv = a(&["-y", "-hide_banner", "-benchmark", "-i"]);
    conv.push(tmp.to_string_lossy().to_string());
    conv.extend(a(&["-lavfi", SHAREX_GIF]));
    conv.push(out.to_string_lossy().to_string());
    let c2 = run(conv)?;
    let _ = std::fs::remove_file(&tmp);
    let bytes = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    (bytes > 0).then_some(GifTest { bytes, cpu_seconds: c1 + c2 })
}

struct ConvTest {
    wall: f64,
    cpu: f64,
    bytes: u64,
    psnr: f64,
}

/// Prints the converter test's numbers (for tuning: SHARECRAB_ENC, SHARECRAB_QUALITY).
#[cfg(all(test, windows))]
#[test]
#[ignore]
fn converter_probe() {
    let dir = std::env::temp_dir().join(format!("sharecrab-probe-{}", crate::naming::random_u64()));
    std::fs::create_dir_all(&dir).unwrap();
    let ff = crate::convert::find_ffmpeg("");
    let (sc, sx) = convert_test(ff.as_deref(), &dir).unwrap();
    eprintln!("PROBE sharecrab {:.2} s {:.2} dB {} KB | sharex {:?}", sc.wall, sc.psnr, sc.bytes / 1024, sx.map(|x| (x.wall, x.psnr, x.bytes / 1024)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Average closeness (dB, capped at 99) of a video's pictures to the reference pictures.
#[cfg(windows)]
fn video_psnr(path: &Path, reference: &[image::RgbaImage]) -> Option<f64> {
    let _s = crate::rec_native::mf::Session::start().ok()?;
    let mut sum = 0.0;
    let mut n = 0usize;
    crate::rec_native::mf::decode(path, |rgba, w, h, _| {
        if let (Some(r), Some(img)) = (reference.get(n), image::RgbaImage::from_raw(w, h, rgba)) {
            if let Some(c) = crate::testimage::closeness(r, &img) {
                sum += c.psnr.min(99.0);
                n += 1;
            }
        }
    })
    .ok()?;
    (n > 0).then(|| sum / n as f64)
}

/// The converter test: Sharecrab's MP4, and ShareX's ffmpeg way when there is an ffmpeg.
#[cfg(windows)]
fn convert_test(ffmpeg: Option<&Path>, dir: &Path) -> Option<(ConvTest, Option<ConvTest>)> {
    use crate::rec_native::mf;
    let (w, h, n) = (960u32, 540u32, 60u32);
    let src = dir.join("converter source.mp4");
    {
        // A high-bitrate source, then its own decoded pictures as the reference.
        let _s = mf::Session::start().ok()?;
        let wr = mf::Writer::new(&src, w, h, 30, 40_000, 0).ok()?;
        for (i, f) in crate::testimage::moving(true, w, h, n).iter().enumerate() {
            let px: Vec<u8> = f.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            wr.write(&px, i as i64 * 333_333, 333_333).ok()?;
        }
        wr.finish().ok()?;
    }
    let mut reference = Vec::new();
    {
        let _s = mf::Session::start().ok()?;
        mf::decode(&src, |rgba, w, h, _| {
            if let Some(i) = image::RgbaImage::from_raw(w, h, rgba) {
                reference.push(i);
            }
        })
        .ok()?;
    }
    let ours = dir.join("converted (Sharecrab).mp4");
    let cpu0 = own_cpu();
    let t = Instant::now();
    let o = crate::convert::Options { format: crate::convert::Format::H264, quality: std::env::var("SHARECRAB_QUALITY").ok().and_then(|q| q.parse().ok()).unwrap_or(2), width: 0, start: 0.0, end: 0.0, fps: 15.0, sound: true, ffmpeg: None };
    crate::convert::convert(&src, &ours, &o, &Default::default()).ok()?;
    let sc = ConvTest {
        wall: t.elapsed().as_secs_f64(),
        cpu: own_cpu().saturating_sub(cpu0).as_secs_f64(),
        bytes: std::fs::metadata(&ours).map(|m| m.len()).unwrap_or(0),
        psnr: video_psnr(&ours, &reference)?,
    };
    let sx = ffmpeg.and_then(|ff| {
        let theirs = dir.join("converted (ShareX's way, ffmpeg).mp4");
        let mut cmd = std::process::Command::new(ff);
        cmd.args(["-y", "-hide_banner", "-benchmark", "-i"]).arg(&src).args(["-c:v", "libx264", "-crf", "23", "-preset", "medium", "-pix_fmt", "yuv420p"]).arg(&theirs);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let t = Instant::now();
        let out = cmd.output().ok()?;
        let wall = t.elapsed().as_secs_f64();
        let bytes = std::fs::metadata(&theirs).map(|m| m.len()).unwrap_or(0);
        (out.status.success() && bytes > 0).then_some(())?;
        Some(ConvTest { wall, cpu: cpu_seconds(&String::from_utf8_lossy(&out.stderr)), bytes, psnr: video_psnr(&theirs, &reference)? })
    });
    Some((sc, sx))
}

/// Processor seconds ffmpeg reports with -benchmark (utime + stime of its last report).

fn cpu_seconds(log: &str) -> f64 {
    let get = |k: &str| log.rmatch_indices(k).next().and_then(|(i, _)| log[i + k.len()..].trim_start().split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?.parse::<f64>().ok());
    get("utime=").unwrap_or(0.0) + get("stime=").unwrap_or(0.0)
}

struct RecTest {
    frames: u64,
    dropped: u64,
    /// Moments nothing changed (Sharecrab encodes nothing then).
    unchanged: u64,
    encoder: String,
    bytes: u64,
    cpu_percent: f64,
}

fn record_test(screen: Rect, out: &Path) -> Option<RecTest> {
    let out = out.to_path_buf();
    let rec = crate::rec_native::start(screen, 30, true, false, out.clone(), 10_000, false).ok()?;
    let encoder = rec.encoder_name.clone();
    // The recording itself, without setting the encoder up (a one-off at the start).
    let cpu0 = own_cpu();
    let t = Instant::now();
    std::thread::sleep(Duration::from_secs(3));
    let cpu = own_cpu().saturating_sub(cpu0);
    let wall = t.elapsed();
    let done = rec.finish().ok()?;
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    Some(RecTest {
        frames: done.frames,
        dropped: done.dropped,
        unchanged: done.unchanged,
        encoder,
        bytes,
        cpu_percent: cpu.as_secs_f64() * 100.0 / wall.as_secs_f64(),
    })
}

// ---------------------------------------------------------------- Windows process facts

pub struct Usage {
    pub working_set: u64,
    pub private: u64,
    pub threads: u32,
    pub handles: u32,
    /// Percent of one processor core used while watching.
    pub idle_cpu: f64,
}

#[cfg(windows)]
mod win {
    use super::Usage;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessHandleCount, GetProcessTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        PROCESS_VM_READ,
    };

    /// (pid, threads) of every process with this program name.
    pub fn processes(name: &str) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case(name) {
                    out.push((e.th32ProcessID, e.cntThreads));
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    fn threads_of(pid: u32) -> u32 {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return 0;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            let mut n = 0;
            while ok {
                if e.th32ProcessID == pid {
                    n = e.cntThreads;
                    break;
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            n
        }
    }

    fn cpu_of(h: HANDLE) -> Duration {
        unsafe {
            let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut c, mut x, mut k, mut u) = (z, z, z, z);
            if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) == 0 {
                return Duration::ZERO;
            }
            let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
            Duration::from_nanos(t(k) + t(u))
        }
    }

    pub fn own_cpu() -> Duration {
        unsafe { cpu_of(GetCurrentProcess()) }
    }

    pub fn usage(pid: u32, watch: Duration) -> Option<Usage> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if h.is_null() {
                return None;
            }
            let c0 = cpu_of(h);
            let t0 = Instant::now();
            std::thread::sleep(watch);
            let idle_cpu = (cpu_of(h).saturating_sub(c0)).as_secs_f64() * 100.0 / t0.elapsed().as_secs_f64();
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let got = GetProcessMemoryInfo(h, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb) != 0;
            let mut handles = 0u32;
            GetProcessHandleCount(h, &mut handles);
            CloseHandle(h);
            got.then(|| Usage {
                working_set: m.WorkingSetSize as u64,
                private: m.PrivateUsage as u64,
                threads: threads_of(pid),
                handles,
                idle_cpu,
            })
        }
    }

    /// Start a program and time it until it waits for input. Returns the time and its pid.
    pub fn start_and_wait(exe: &std::path::Path, args: &[&str]) -> Option<(Duration, u32)> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::WaitForInputIdle;
        let t = Instant::now();
        let child = std::process::Command::new(exe).args(args).spawn().ok()?;
        let r = unsafe { WaitForInputIdle(child.as_raw_handle() as HANDLE, 60_000) };
        let d = t.elapsed();
        (r == 0).then_some((d, child.id()))
    }

    pub fn stop(pid: u32) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 0);
                CloseHandle(h);
            }
        }
    }
}

#[cfg(windows)]
use win::{own_cpu, processes, start_and_wait, stop, usage};

/// Process ids of running ShareX copies.
pub fn sharex_running() -> Vec<u32> {
    processes("ShareX.exe").into_iter().map(|p| p.0).collect()
}

#[cfg(not(windows))]
fn processes(_n: &str) -> Vec<(u32, u32)> {
    Vec::new()
}
#[cfg(not(windows))]
fn usage(_p: u32, _w: Duration) -> Option<Usage> {
    None
}
#[cfg(not(windows))]
fn own_cpu() -> Duration {
    Duration::ZERO
}
#[cfg(not(windows))]
fn start_and_wait(_e: &Path, _a: &[&str]) -> Option<(Duration, u32)> {
    None
}
#[cfg(not(windows))]
fn stop(_p: u32) {}

/// Start Sharecrab in its test mode (window hidden, no tray, no hotkeys) and time it until it's
/// ready for input, then close it.
fn time_start(exe: &Path, args: &[&str]) -> Option<Duration> {
    let (d, pid) = start_and_wait(exe, args)?;
    stop(pid);
    Some(d)
}

// ---------------------------------------------------------------- ShareX's actions

/// ShareX 22.4's HotkeyType values (ShareX.dll), in its order, minus None.
pub const FEATURES: &[(&str, Has, &str)] = &[
    ("FileUpload", Has::InApp, "Upload → Upload file"),
    ("FolderUpload", Has::InApp, "Upload → Upload folder (zip)"),
    ("ClipboardUpload", Has::Hotkey, ""),
    ("ClipboardUploadWithContentViewer", Has::Hotkey, "shows the picture, text or files first, then Upload"),
    ("UploadText", Has::InApp, "Upload → Upload text"),
    ("UploadURL", Has::Hotkey, "the copied link, or Upload › Upload from a link"),
    ("DragDropUpload", Has::InApp, "drop files on the window"),
    ("ShortenURL", Has::InApp, "Tools › Shorten a link, and the after-upload setting"),
    ("StopUploads", Has::Hotkey, ""),
    ("PrintScreen", Has::Hotkey, ""),
    ("ActiveWindow", Has::Hotkey, ""),
    ("CustomWindow", Has::InApp, "Capture → window list"),
    ("ActiveMonitor", Has::Hotkey, ""),
    ("RectangleRegion", Has::Hotkey, ""),
    ("RectangleTransparent", Has::Hotkey, "picked on the live screen under a see-through layer"),
    ("CustomRegion", Has::Hotkey, ""),
    ("LastRegion", Has::Hotkey, ""),
    ("ScrollingCapture", Has::Hotkey, ""),
    ("AutoCapture", Has::Hotkey, ""),
    ("StartAutoCapture", Has::Hotkey, "same start/stop hotkey"),
    ("StopAutoCapture", Has::Hotkey, "same start/stop hotkey"),
    ("ScreenRecorder", Has::Hotkey, ""),
    ("ScreenRecorderActiveWindow", Has::Hotkey, ""),
    ("ScreenRecorderCustomRegion", Has::Hotkey, ""),
    ("StartScreenRecorder", Has::Hotkey, ""),
    ("ScreenRecorderGIF", Has::Hotkey, ""),
    ("ScreenRecorderGIFActiveWindow", Has::Hotkey, ""),
    ("ScreenRecorderGIFCustomRegion", Has::Hotkey, ""),
    ("StartScreenRecorderGIF", Has::Hotkey, ""),
    ("StopScreenRecording", Has::Hotkey, ""),
    ("PauseScreenRecording", Has::Hotkey, ""),
    ("AbortScreenRecording", Has::Hotkey, ""),
    ("ColorPicker", Has::InApp, "Tools › Colour picker, with picking from the screen"),
    ("ScreenColorPicker", Has::Hotkey, ""),
    ("Ruler", Has::Hotkey, "measures with the region picker and copies the size"),
    ("ClassicRuler", Has::Hotkey, "a ruler bar that stays on top, with the pointer's distance"),
    ("MouseHighlighter", Has::Hotkey, "on screen, and in recordings"),
    ("PinToScreen", Has::InApp, "Tools → Pin a picture"),
    ("PinToScreenFromScreen", Has::Hotkey, ""),
    ("PinToScreenFromClipboard", Has::Hotkey, ""),
    ("PinToScreenFromFile", Has::InApp, "Tools → Pin a picture"),
    ("PinToScreenCloseAll", Has::Hotkey, ""),
    ("ImageEditor", Has::Hotkey, ""),
    ("PhotoEditor", Has::InApp, "the image editor's Adjust: light, contrast, colour, warmth, sharpness, turning"),
    ("ImageBeautifier", Has::InApp, "Tools → Image and file tools"),
    ("ImageEffects", Has::InApp, "Tools → Image and file tools"),
    ("ImageViewer", Has::InApp, "history preview"),
    ("BackgroundRemover", Has::InApp, "Tools and the image editor; a model the person picks (as in ShareX), run by Windows ML"),
    ("ImageComparer", Has::InApp, "Tools → Image and file tools"),
    ("IconConverter", Has::InApp, "Tools → Image and file tools"),
    ("ImageCombiner", Has::InApp, "Tools → Image and file tools"),
    ("ImageSplitter", Has::InApp, "Tools → Image and file tools"),
    ("ImageResizer", Has::Hotkey, "opens Image and file tools"),
    ("ImageConverter", Has::InApp, "Tools → Image and file tools"),
    ("ImageWatermark", Has::InApp, "Tools → Image and file tools"),
    ("ImageThumbnailer", Has::InApp, "Tools → Image and file tools"),
    ("VideoConverter", Has::Hotkey, "MP4 (H.264, H.265), WebM, WMV, GIF, WebP and PNG built in; AV1 on graphics cards that can, else with ffmpeg"),
    ("VideoTrimmer", Has::InApp, "Tools › Trim a video, without encoding again"),
    ("VideoThumbnailer", Has::InApp, "Tools › Pictures from across a video"),
    ("AnalyzeImage", Has::Hotkey, "any OpenAI-style service, also a local one; the person's own key"),
    ("OCR", Has::Hotkey, ""),
    ("QRCode", Has::InApp, "Tools → Make a QR code"),
    ("QRCodeDecodeFromScreen", Has::Hotkey, ""),
    ("QRCodeScanRegion", Has::Hotkey, ""),
    ("HashCheck", Has::InApp, "Tools → Image and file tools"),
    ("Metadata", Has::InApp, "Tools → Image and file tools"),
    ("StripMetadata", Has::InApp, "Tools → Image and file tools"),
    ("IndexFolder", Has::InApp, "Tools → Image and file tools"),
    ("ClipboardViewer", Has::InApp, "Tools › Clipboard viewer"),
    ("BorderlessWindow", Has::Hotkey, "Tools › Borderless windows: any window, with Keep on top"),
    ("ActiveWindowBorderless", Has::Hotkey, ""),
    ("ActiveWindowTopMost", Has::Hotkey, ""),
    ("InspectWindow", Has::InApp, "Tools › Window inspector"),
    ("NetworkMonitor", Has::InApp, "Tools › Network monitor"),
    ("MonitorTest", Has::Hotkey, ""),
    ("DisableHotkeys", Has::Hotkey, ""),
    ("OpenMainWindow", Has::Hotkey, ""),
    ("OpenScreenshotsFolder", Has::Hotkey, ""),
    ("OpenHistory", Has::Hotkey, ""),
    ("OpenImageHistory", Has::Hotkey, "the Gallery page"),
    ("ToggleActionsToolbar", Has::Hotkey, ""),
    ("ToggleTrayMenu", Has::Hotkey, ""),
    ("ExitShareX", Has::Hotkey, ""),
    ("AnimatedGifTrimmer", Has::InApp, "Tools › Trim a GIF"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Action;

    #[test]
    fn feature_list_is_sharexs_whole_list() {
        // ShareX 22.4's HotkeyType has 85 values: None plus these 84.
        assert_eq!(FEATURES.len(), 84);
        // Every action Sharecrab can put on a hotkey is mapped from ShareX's, but for its own.
        const OWN: [Action; 2] = [Action::SaveReplay, Action::DrawRegion];
        for a in Action::ALL.into_iter().filter(|a| !OWN.contains(a)) {
            let mapped = FEATURES
                .iter()
                .filter(|f| f.1 == Has::Hotkey)
                .any(|f| crate::sharex_import::map_job_pub(f.0) == Some(a));
            assert!(mapped, "{a:?} has no ShareX action marked as a hotkey");
        }
    }

    #[test]
    fn better_needs_a_real_difference() {
        assert_eq!(lower(100.0, 50.0), Better::Sharecrab);
        assert_eq!(lower(50.0, 100.0), Better::ShareX);
        assert_eq!(lower(100.0, 97.0), Better::Even);
        assert_eq!(lower(0.0, 5.0), Better::Unmeasured);
    }

    #[test]
    fn report_reads_as_a_table() {
        let r = Report {
            when: "now".into(),
            rows: vec![Row {
                area: "Storage",
                aspect: "Program on disk".into(),
                sharex: "491 MB".into(),
                sharecrab: "11 MB".into(),
                better: lower(491.0, 11.0),
                how: "folder | file".into(),
            }],
            charts: vec![Chart { area: "Storage", title: "Program on disk".into(), unit: "MB", sharex: 491.0, sharecrab: 11.0, lower_better: true }],
            features: FEATURES.to_vec(),
            notes: vec![],
            formats: vec![],
            folder: None,
            media: vec![("The charts as a picture".into(), PathBuf::from("charts.png")), ("Sharecrab's GIF".into(), PathBuf::from("gif (Sharecrab).gif"))],
        };
        let md = r.markdown();
        assert!(md.contains("![The charts as a picture](<charts.png>)"));
        assert!(md.contains("- [Sharecrab's GIF](<gif (Sharecrab).gif>)"));
        assert!(md.contains("| Program on disk | 491 MB | 11 MB | Sharecrab | folder / file |"));
        assert!(md.contains("| OCR | Yes (hotkey) |"));
        assert!(md.contains("Program on disk (smaller is better) — Sharecrab better"));
        assert!(md.contains("ShareX     ██████████████████████████████ 491 MB"));
        assert!(md.contains("Sharecrab  █ 11 MB"));
        assert_eq!(r.tally(), (1, 0, 0, 0));
    }}

#[cfg(test)]
mod parity_doc {
    /// PARITY.md (the documentation, kept beside the program in the project's docs folder, not
    /// uploaded with it) names every ShareX action in its table.
    #[test]
    fn parity_lists_every_action() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/PARITY.md");
        let Ok(doc) = std::fs::read_to_string(&path) else {
            eprintln!("no {} here: nothing to check", path.display());
            return;
        };
        for (name, _, _) in super::FEATURES {
            assert!(doc.contains(&format!("| {name} |")), "PARITY.md doesn't list {name}");
        }
    }
}
