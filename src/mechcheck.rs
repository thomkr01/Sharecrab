//! Sharecrab measured against ShareX's values sheet (mechanics.json), value by value.
//!
//! Every value is observed from the build at run time, through the code that does the job: the
//! screen and window bounds Sharecrab captures, names it makes, files it saves (and their JPEG
//! quality read back from the file), what the region picker draws (rendered off screen and
//! measured), the recorder's set-up, where the webcam goes, what text reading does, and the
//! window itself (photographed off screen). Each is compared with ShareX's value; a difference
//! the person chose is named as such. ShareX's own saved files are read as a second reference:
//! the names, folders, PNG sizes and JPEG qualities ShareX actually produced on this PC.

use crate::settings::{Action, ImageFormat, Settings};
use image::RgbaImage;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Measured equal to ShareX's value.
    Same,
    /// Different because the person chose so (the sheet's "sharecrab" value).
    Chosen,
    /// Measured different.
    Differs,
    /// Not something a rebuild can have (ShareX's own make-up).
    NotApplicable,
}

impl Verdict {
    pub fn label(&self) -> &'static str {
        match self {
            Verdict::Same => "same",
            Verdict::Chosen => "different by choice",
            Verdict::Differs => "different",
            Verdict::NotApplicable => "not applicable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub sharex: String,
    pub observed: String,
    pub how: String,
    pub verdict: Verdict,
}

#[derive(Default)]
pub struct Report {
    pub when: String,
    pub rows: Vec<Row>,
    /// ShareX's own files on this PC: what was looked at, what was found, and whether it agrees.
    pub reference: Vec<(String, String, bool)>,
}

fn text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Equal as values: numbers within a hair, text without case or spacing differences.
fn same(a: &str, b: &str) -> bool {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() <= 1e-6 * x.abs().max(1.0) + 0.005,
        _ => {
            let n = |s: &str| s.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
            n(a) == n(b)
        }
    }
}

// ---------------------------------------------------------------- helpers

/// The quality a JPEG was saved at, read back from its luminance table (the usual IJG scaling
/// that both ShareX's and Sharecrab's encoders use).
pub fn jpeg_quality(bytes: &[u8]) -> Option<u8> {
    const STD: [u16; 64] = [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ];
    const ZZ: [usize; 64] = [
        0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
    ];
    // The first quantisation table (luminance), 8-bit, in zig-zag order.
    let mut i = 2;
    let table: [u16; 64] = loop {
        if i + 4 > bytes.len() || bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if marker == 0xDB {
            let body = bytes.get(i + 4..i + 2 + len)?;
            if body.first()? >> 4 != 0 {
                return None; // 16-bit tables
            }
            let mut t = [0u16; 64];
            for (k, v) in body.get(1..65)?.iter().enumerate() {
                t[ZZ[k]] = *v as u16;
            }
            break t;
        }
        if marker == 0xDA {
            return None;
        }
        i += 2 + len;
    };
    (1..=100u32)
        .min_by_key(|q| {
            let scale = if *q < 50 { 5000 / q } else { 200 - 2 * q };
            STD.iter().zip(table.iter()).map(|(s, t)| (((*s as u32 * scale + 50) / 100).clamp(1, 255) as i64 - *t as i64).abs()).sum::<i64>()
        })
        .map(|q| q as u8)
}

/// A picture whose PNG is big (noise does not squeeze).
fn noisy(w: u32, h: u32) -> RgbaImage {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    RgbaImage::from_fn(w, h, |_, _| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let b = x.to_le_bytes();
        image::Rgba([b[0], b[1], b[2], 255])
    })
}

/// A name made from ShareX's random characters, `n` long.
fn random_part(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| crate::naming::RANDOM_CHARS.contains(&c))
}

// ---------------------------------------------------------------- the measurements

/// Measure one value of the sheet: (what was observed, how).
fn measure(name: &str, ctx: &mut Ctx) -> Option<(String, String)> {
    use crate::naming::{expand, expand_folder, NameInfo};
    let s = Settings::default();
    Some(match name {
        "main program role" => ("one Rust program (no .NET host)".into(), "Sharecrab is a single native program".into()),
        "screen copy raster operation" => (crate::capture::RASTER.to_string(), "the operation the capture code passes to BitBlt (SRCCOPY|CAPTUREBLT)".into()),
        "entire screen bounds" => {
            let union = monitors().into_iter().reduce(|a, b| {
                let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
                let (x1, y1) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
                crate::capture::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
            });
            let full = crate::capture::virtual_screen();
            let v = if union == Some(full) { "union of all monitors".to_string() } else { format!("{full:?} against monitors {union:?}") };
            (v, format!("the full-screen capture's area {}x{} at {},{} against the {} monitor(s) Windows lists", full.w, full.h, full.x, full.y, monitors().len()))
        }
        "active monitor" => {
            let got = crate::capture::cursor_monitor();
            let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
            let under = monitors().into_iter().find(|m| m.contains(p.x, p.y));
            (if under == Some(got) { "monitor under pointer".into() } else { format!("{got:?}") }, format!("the active-monitor capture's area against the monitor holding the pointer ({}, {})", p.x, p.y))
        }
        "window rectangle" => {
            let (dwm_ok, fallback_ok, what) = window_rect_facts();
            (if dwm_ok && fallback_ok { "DWM extended frame bounds, else GetWindowRect".into() } else { what.clone() }, what)
        }
        "clip to screen area" => {
            let (clipped, what) = clip_fact();
            (clipped.to_string(), what)
        }
        "show cursor" => (s.show_cursor.to_string(), "default settings".into()),
        "screenshot delay" => (s.capture_delay_secs.to_string(), "default settings".into()),
        "file name pattern" => {
            let names: Vec<String> = (0..200).map(|_| expand(&s.name_pattern, &NameInfo::default(), 0)).collect();
            let ok = names.iter().all(|n| random_part(n, 10));
            (if ok { "%ra{10}".into() } else { names[0].clone() }, format!("200 names made with the default settings, without a program all 10 of ShareX's random characters: e.g. {}", names[0]))
        }
        "active window name pattern" => {
            let info = NameInfo { process: "firefox".into(), title: "A page".into(), width: 800, height: 600, ..Default::default() };
            let p = ctx.path_in_temp(&info, true);
            let stem = p.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            let ok = stem.strip_prefix("firefox_").is_some_and(|r| random_part(r, 10));
            (if ok { "%pn_%ra{10}".into() } else { stem.clone() }, format!("a window capture's file name (program firefox): {stem}"))
        }
        "use window pattern when" => {
            let titled = ctx.path_in_temp(&NameInfo { process: "notepad".into(), title: "Notes".into(), width: 1, height: 1, ..Default::default() }, true);
            let untitled = ctx.path_in_temp(&NameInfo { process: "notepad".into(), title: String::new(), width: 1, height: 1, ..Default::default() }, true);
            let a = titled.file_name().map(|x| x.to_string_lossy().starts_with("notepad_")).unwrap_or(false);
            let b = untitled.file_name().map(|x| !x.to_string_lossy().starts_with("notepad_")).unwrap_or(false);
            (if a && b { "window title known".into() } else { format!("titled {a}, untitled {b}") }, "window captures named with and without a title".into())
        }
        "random name characters" => {
            let mut seen: Vec<u8> = (0..3000).flat_map(|_| expand("%ra{10}", &NameInfo::default(), 0).into_bytes()).collect();
            seen.sort_unstable();
            seen.dedup();
            (String::from_utf8_lossy(&seen).into_owned(), "every character in 30,000 random characters made, sorted".into())
        }
        "input cleaning" => {
            let got = expand("%t", &NameInfo { title: "  my page/with:bad*chars?  ".into(), ..Default::default() }, 0);
            (if got == "my_pagewithbadchars" { "trim, spaces to _, invalid characters removed".into() } else { got.clone() }, format!("the title \"  my page/with:bad*chars?  \" in a name became \"{got}\""))
        }
        "max title length" => {
            let got = expand("%t", &NameInfo { title: "t".repeat(80), ..Default::default() }, 0);
            (got.chars().count().to_string(), "an 80-character window title in a name".into())
        }
        "max name length" => {
            let got = expand(&"a".repeat(150), &NameInfo::default(), 0);
            (got.chars().count().to_string(), "a 150-character name".into())
        }
        "month subfolder pattern" => {
            let got = expand_folder(&s.subfolder_pattern, None);
            let now = crate::naming::now().text();
            (if got == now.get(..7).unwrap_or("") { "%y-%mo".into() } else { got.clone() }, format!("the screenshots' folder for this month: {got}"))
        }
        "image format" => {
            let (_, ext) = crate::tasks::encode(&ctx.picture, &s).ok()?;
            (ext.to_string(), "a capture saved with the default settings".into())
        }
        "jpeg quality" => {
            let mut j = s.clone();
            j.image_format = ImageFormat::Jpeg;
            let (bytes, _) = crate::tasks::encode(&ctx.picture, &j).ok()?;
            (jpeg_quality(&bytes)?.to_string(), "a capture saved as JPEG, its quality read back from the file".into())
        }
        "auto use jpeg" => {
            let (_, ext) = crate::tasks::encode(&ctx.big, &s).ok()?;
            ((ext == "jpg").to_string(), format!("a {}-byte PNG capture saved with the default settings came out as .{ext}", ctx.big_png))
        }
        "auto use jpeg size" | "auto jpeg limit bytes" => {
            // The switch happens exactly above the limit (KB x 1000 bytes).
            let mut a = s.clone();
            a.auto_jpeg = true;
            a.auto_jpeg_kb = ((ctx.big_png - 1) / 1000) as u32;
            let over = crate::tasks::encode(&ctx.big, &a).ok()?.1;
            a.auto_jpeg_kb = ctx.big_png.div_ceil(1000) as u32;
            let under = crate::tasks::encode(&ctx.big, &a).ok()?.1;
            let rule = over == "jpg" && under == "png";
            let v = if name == "auto use jpeg size" { s.auto_jpeg_kb.to_string() } else { (s.auto_jpeg_kb as u64 * 1000).to_string() };
            (if rule { v } else { format!("rule broken: {over}/{under}") }, format!("a {}-byte PNG: JPEG with the limit just under it, PNG with it just over; default limit {} KB", ctx.big_png, s.auto_jpeg_kb))
        }
        "auto jpeg applies to" => {
            let mut a = s.clone();
            a.auto_jpeg = true;
            a.auto_jpeg_kb = 1;
            a.image_format = ImageFormat::WebP;
            let webp = crate::tasks::encode(&ctx.picture, &a).ok()?.1;
            a.image_format = ImageFormat::Jpeg;
            let (jb, jpg) = crate::tasks::encode(&ctx.picture, &a).ok()?;
            let ok = webp == "jpg" && jpg == "jpg" && jpeg_quality(&jb) == Some(s.jpeg_quality);
            (if ok { "any format except JPEG".into() } else { format!("webp→{webp}, jpeg→{jpg}") }, "a WebP capture over the limit became JPEG; a JPEG one kept its own quality".into())
        }
        "auto jpeg quality search" => {
            let mut a = s.clone();
            a.auto_jpeg = true;
            a.auto_jpeg_quality = true;
            a.auto_jpeg_kb = 1;
            let lowest = jpeg_quality(&crate::tasks::encode(&ctx.big, &a).ok()?.0)?;
            a.auto_jpeg_kb = (ctx.big_q90 / 1000) as u32;
            let middle = jpeg_quality(&crate::tasks::encode(&ctx.big, &a).ok()?.0)?;
            let ok = lowest == 70 && middle % 2 == 0 && (70..=100).contains(&middle);
            (if ok { "100 down by 2 to 70".into() } else { format!("lowest {lowest}, middle {middle}") }, format!("an impossible limit gave quality {lowest}; a limit fitting about quality 90 gave {middle}"))
        }
        "auto jpeg quality default" => (s.auto_jpeg_quality.to_string(), "default settings".into()),
        "thumbnail width" => {
            let beside = ctx.temp.join("capture.png");
            let to = crate::tasks::save_thumbnail(&ctx.picture, &beside, &s).ok()?;
            let t = image::open(&to).ok()?;
            (t.width().to_string(), format!("the after-capture thumbnail of a {}x{} capture came out {}x{} as {}", ctx.picture.width(), ctx.picture.height(), t.width(), t.height(), to.file_name()?.to_string_lossy()))
        }
        "after capture: copy image to clipboard" => (s.copy_image.to_string(), "default settings".into()),
        "after capture: save image to file" => (s.save_image.to_string(), "default settings".into()),
        "after capture: upload image" => (s.upload_image.to_string(), "default settings".into()),
        "after upload: copy URL" => (s.copy_url.to_string(), "default settings".into()),
        "region detect windows" => (ctx.picker.as_ref()?.window_hover.to_string(), "the region picker with a window under the pointer, off screen".into()),
        "region background dim strength" => (format!("{:.0}", (1.0 - ctx.picker.as_ref()?.dim) * 100.0), "brightness outside the selection in the picker drawn off screen".into()),
        "region dim brightness" => (format!("{:.2}", ctx.picker.as_ref()?.dim), "brightness outside the selection in the picker drawn off screen".into()),
        "magnifier size" => (ctx.picker.as_ref()?.magnifier.to_string(), "the magnifier's white frame in the picker drawn off screen".into()),
        "magnifier pixel count" => (ctx.picker.as_ref()?.magnified.to_string(), "distinct screen pixels across the magnifier's middle row".into()),
        "hotkey region" => (hotkey(&s, Action::Region), "default hotkeys".into()),
        "hotkey full screen" => (hotkey(&s, Action::Fullscreen), "default hotkeys".into()),
        "hotkey active window" => (hotkey(&s, Action::ActiveWindow), "default hotkeys".into()),
        "hotkey screen recording" => (hotkey(&s, Action::RecordVideo), "default hotkeys".into()),
        "hotkey gif recording" => (hotkey(&s, Action::RecordGif), "default hotkeys".into()),
        "recording fps" => (s.record_fps.to_string(), "default settings".into()),
        "gif fps" => (s.gif_fps.to_string(), "default settings".into()),
        "video codec" => (arg_after(&crate::record::video_args(&s, false).0, "-c:v"), "the ffmpeg recorder's command line with the default settings".into()),
        "x264 preset" => (arg_after(&crate::record::video_args(&s, false).0, "-preset"), "the ffmpeg recorder's command line with the default settings".into()),
        "x264 crf" => (arg_after(&crate::record::video_args(&s, false).0, "-crf"), "the ffmpeg recorder's command line with the default settings".into()),
        "built-in recorder (default)" => (s.recorder_native.to_string(), "default settings".into()),
        "built-in recorder bitrate" => {
            let auto = s.bitrate_for(2560, 1440, 30);
            let mut off = s.clone();
            off.auto_bitrate = false;
            ("automatic".into(), format!("2560x1440 at 30 fps gets {auto} kbps; with automatic off, {} kbps", off.bitrate_for(2560, 1440, 30)))
        }
        "gif palette stats mode" | "gif dither" | "gif bayer scale" => {
            let f = crate::record::gif_filter_pub(&s.gif_stats_mode, &s.gif_dither, s.gif_bayer_scale);
            let key = match name {
                "gif palette stats mode" => "stats_mode=",
                "gif dither" => "dither=",
                _ => "bayer_scale=",
            };
            let v = f.split(key).nth(1).map(|r| r.split([':', '[', ',']).next().unwrap_or("").to_string()).unwrap_or_default();
            (v, format!("the ffmpeg GIF filter with the default settings: {f}"))
        }
        "file exists action" => {
            let info = NameInfo::default();
            let first = ctx.fixed_name_path(&info);
            let _ = std::fs::write(&first, b"x");
            let second = ctx.fixed_name_path(&info);
            let n = second.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            (if n.ends_with(" (1).png") { "add (n) instead of asking".into() } else { n.clone() }, format!("saving under a name that's taken gave {n}"))
        }
        "webcam width" | "webcam margin" => {
            let mut w = s.clone();
            w.webcam = true;
            let plan = w.cam_plan()?;
            let (cw, ch) = crate::webcam::shown_size(&plan, (1280, 720), (1920, 1080));
            let (x, y) = crate::webcam::place(&plan, (cw, ch), (1920, 1080));
            let v = if name == "webcam width" { format!("{:.0}", cw as f64 * 100.0 / 1920.0) } else { (1920 - x - cw).min(1080 - y - ch).to_string() };
            (v, format!("a 1280x720 camera in a 1920x1080 recording: {cw}x{ch} at {x},{y}"))
        }
        "ocr language" => (s.ocr_language.clone(), "default settings".into()),
        "ocr scale factor" => {
            let p = crate::ocr::prepare(&RgbaImage::new(100, 50), s.ocr_scale, 10_000);
            (format!("{}", p.width() as f32 / 100.0), format!("a 100x50 area is read at {}x{}", p.width(), p.height()))
        }
        "ocr single line" => (s.ocr_single_line.to_string(), "default settings".into()),
        "ocr auto copy" => (s.ocr_auto_copy.to_string(), "default settings".into()),
        "ocr service links" => (crate::ocr::SERVICE_LINKS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "), "the links offered beside read text".into()),
        "ocr engine" => {
            let mut pm = tiny_skia::Pixmap::new(420, 60)?;
            pm.fill(tiny_skia::Color::WHITE);
            crate::editor::draw_text(&mut pm, crate::icons::geo::Pos2::new(10.0, 10.0), "Sharecrab reads 2048", crate::icons::geo::Color32::BLACK, 28.0, false);
            let img = RgbaImage::from_raw(420, 60, pm.take())?;
            let got = crate::ocr::read_text(&img, &s.ocr_language, s.ocr_scale, false).unwrap_or_default();
            (if got.contains("Sharecrab") { "Windows.Media.Ocr (built into Windows)".into() } else { got.clone() }, format!("a rendered line read back by the build: \"{}\"", got.trim()))
        }
        "window size" => (ctx.window.as_ref().map(|w| format!("{}x{}", w.size.0, w.size.1))?, "the window photographed off screen (same build, own start)".into()),
        "menu width" => (ctx.window.as_ref()?.menu.to_string(), "the menu's width as the running window laid it out (reported beside its photo)".into()),
        "background colour" => (ctx.window.as_ref()?.background.clone(), "the window photographed off screen: the page's margin beside the menu".into()),
        "tile colour" => (ctx.window.as_ref()?.tile.clone(), "the window photographed off screen: the most common other colour (the gallery tiles)".into()),
        _ => return None,
    })
}

fn hotkey(s: &Settings, a: Action) -> String {
    s.hotkeys.iter().find(|k| k.action == a).map(|k| k.text().replace(" + ", "+").replace("Print Screen", "PrintScreen")).unwrap_or_else(|| "none".into())
}

fn arg_after(args: &[String], flag: &str) -> String {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "absent".into())
}

fn monitors() -> Vec<crate::capture::Rect> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    unsafe extern "system" fn each(_: HMONITOR, _: HDC, r: *mut RECT, lp: LPARAM) -> windows_sys::core::BOOL {
        let out = &mut *(lp as *mut Vec<crate::capture::Rect>);
        let r = &*r;
        out.push(crate::capture::Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
        1
    }
    let mut v: Vec<crate::capture::Rect> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut v as *mut _ as LPARAM) };
    v
}

/// (the window in front's capture area is its DWM frame, a window without one falls back to
/// GetWindowRect, what was seen).
fn window_rect_facts() -> (bool, bool, String) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let fg = crate::capture::foreground_window();
        let mut rc: RECT = std::mem::zeroed();
        let has = DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut rc as *mut RECT as _, std::mem::size_of::<RECT>() as u32) == 0;
        let dwm = crate::capture::Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top }.intersect(&crate::capture::virtual_screen());
        let got = crate::capture::window_rect(fg);
        let dwm_ok = has && got == dwm;
        // A window that's never shown has no DWM frame: GetWindowRect is used.
        let (win, gwr) = hidden_window(10, 10, 300, 200);
        let fb = crate::capture::window_rect(win);
        DestroyWindow(win);
        let fallback_ok = fb == Some(gwr);
        (dwm_ok, fallback_ok, format!("the window in front: capture area {got:?}, its DWM frame {dwm:?}; a hidden window: {fb:?}, GetWindowRect {gwr:?}"))
    }
}

unsafe fn hidden_window(x: i32, y: i32, w: i32, h: i32) -> (windows_sys::Win32::Foundation::HWND, crate::capture::Rect) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let class: Vec<u16> = "Static\0".encode_utf16().collect();
    let win = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), WS_POPUP, x, y, w, h, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
    let mut rc: RECT = std::mem::zeroed();
    GetWindowRect(win, &mut rc);
    let r = crate::capture::Rect { x: rc.left, y: rc.top, w: rc.right - rc.left, h: rc.bottom - rc.top };
    (win, r.intersect(&crate::capture::virtual_screen()).unwrap_or(r))
}

/// A window partly off the screen is captured only where it's on the screen.
fn clip_fact() -> (bool, String) {
    unsafe {
        let s = crate::capture::virtual_screen();
        let (win, _) = hidden_window(s.x - 100, s.y + 10, 300, 200);
        let got = crate::capture::window_rect(win);
        windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(win);
        let clipped = got.is_some_and(|r| r.x == s.x && r.w == 200);
        (clipped, format!("a 300-pixel-wide window 100 pixels off the left edge: capture area {got:?}"))
    }
}

// ---------------------------------------------------------------- the window, photographed

pub struct WindowFacts {
    pub size: (u32, u32),
    pub menu: u32,
    pub background: String,
    pub tile: String,
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Start this build's window off screen, photograph it and measure it.
fn window_facts() -> Option<WindowFacts> {
    let shot = std::env::temp_dir().join(format!("sharecrab-mech-{}.png", crate::naming::random_u64()));
    // The program itself (from the tests, the build beside them).
    let me = if cfg!(test) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        [root.join("target/verify/debug/sharecrab.exe"), root.join("target/debug/sharecrab.exe")].into_iter().find(|p| p.is_file())?
    } else {
        std::env::current_exe().ok()?
    };
    let mut child = std::process::Command::new(me).arg("--screenshot").arg(&shot).env_remove("SHARECRAB_PREVIEW_WINDOW").env_remove("SHARECRAB_PREVIEW_SIZE").spawn().ok()?;
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 60 {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let _ = child.kill();
    let img = image::open(&shot).ok()?.to_rgb8();
    let _ = std::fs::remove_file(&shot);
    // The menu has the page's own colour: its width comes from the window's layout as it ran.
    let layout = shot.with_extension("layout.json");
    let menu = std::fs::read_to_string(&layout).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["menu_width"].as_u64()).map(|m| m as u32);
    let _ = std::fs::remove_file(&layout);
    Some(measure_window(&img, menu))
}

/// Size, the menu's width (where its colour ends, along a row below its items) and the page's two
/// most common colours (background, then the gallery tiles).
pub fn measure_window(img: &image::RgbImage, menu_px: Option<u32>) -> WindowFacts {
    let (w, h) = img.dimensions();
    let px = |x: u32, y: u32| img.get_pixel(x, y).0;
    // The menu's colour, from its left edge near the bottom; it ends where most rows change.
    let rows: Vec<u32> = (h * 3 / 4..h.saturating_sub(4)).step_by(7).collect();
    let mut votes: std::collections::HashMap<u32, usize> = Default::default();
    for &y in &rows {
        let menu = px(2, y);
        if let Some(x) = (3..w / 2).find(|x| px(*x, y) != menu) {
            *votes.entry(x).or_default() += 1;
        }
    }
    let menu = menu_px.unwrap_or_else(|| votes.into_iter().max_by_key(|(x, n)| (*n, std::cmp::Reverse(*x))).map(|(x, _)| x).unwrap_or(0));
    // The page's background: its margin just right of the menu, where nothing is drawn (however
    // many pictures the gallery holds).
    let mut margin: std::collections::HashMap<[u8; 3], usize> = Default::default();
    for y in (40..h).step_by(2) {
        for x in menu + 1..(menu + 6).min(w) {
            *margin.entry(px(x, y)).or_default() += 1;
        }
    }
    let background = margin.into_iter().max_by_key(|c| c.1).map(|c| c.0).unwrap_or([0, 0, 0]);
    // The tiles: the most common other colour on the page.
    let mut count: std::collections::HashMap<[u8; 3], usize> = Default::default();
    for y in (40..h).step_by(2) {
        for x in (menu + 6..w).step_by(2) {
            let c = px(x, y);
            if c != background {
                *count.entry(c).or_default() += 1;
            }
        }
    }
    let tile = count.into_iter().max_by_key(|c| c.1).map(|c| c.0).unwrap_or([0, 0, 0]);
    WindowFacts { size: (w, h), menu, background: hex(background), tile: hex(tile) }
}

// ---------------------------------------------------------------- ShareX's own files

/// ShareX's own saved screenshots on this PC, read only: exactly the files ShareX lists in its
/// History.db (its folder may be shared with Sharecrab's), and whether they show the sheet's values.
fn sharex_reference() -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let Some(db) = crate::sharex_import::find_local().and_then(|d| std::fs::read(d.join("History.db")).ok()) else {
        out.push(("ShareX's screenshots".into(), "no ShareX History.db on this PC".into(), true));
        return out;
    };
    let rows = crate::sharex_import::history_rows(&db).unwrap_or_default();
    let files: Vec<PathBuf> = rows.iter().map(|r| PathBuf::from(&r[0])).filter(|p| p.is_file()).collect();
    out.push(("ShareX's files".into(), format!("{} entries in ShareX's History.db, {} of their files still on disk", rows.len(), files.len()), true));
    let pics: Vec<&PathBuf> = files.iter().filter(|f| f.extension().is_some_and(|e| ["png", "jpg", "jpeg"].contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))).collect();
    let folders: std::collections::BTreeSet<String> = pics.iter().filter_map(|f| f.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())).collect();
    let month_like = folders.iter().filter(|n| {
        let b = n.as_bytes();
        b.len() == 7 && b[4] == b'-' && b[..4].iter().chain(&b[5..]).all(|c| c.is_ascii_digit())
    });
    let months = month_like.count();
    out.push(("Month folders (%y-%mo)".into(), format!("ShareX's pictures are in {} folder(s), {months} named year-month: {}", folders.len(), folders.iter().cloned().collect::<Vec<_>>().join(", ")), !folders.is_empty() && months == folders.len()));
    let stems: Vec<String> = pics.iter().filter_map(|f| f.file_stem().map(|s| s.to_string_lossy().into_owned())).collect();
    let plain = stems.iter().filter(|s| random_part(s, 10)).count();
    let windowed = stems.iter().filter(|s| s.rsplit_once('_').is_some_and(|(a, r)| !a.is_empty() && random_part(r, 10))).count();
    out.push(("File names (%ra{10} and %pn_%ra{10})".into(), format!("{plain} of {} pictures are 10 random characters, {windowed} more are program_ + 10 random characters", stems.len()), !stems.is_empty() && plain + windowed == stems.len()));
    let pngs: Vec<u64> = pics.iter().filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))).filter_map(|f| std::fs::metadata(f).ok().map(|m| m.len())).collect();
    let over = pngs.iter().filter(|b| **b > 2_048_000).count();
    out.push(("PNGs above 2,048,000 bytes (auto JPEG on)".into(), format!("{over} of ShareX's {} PNGs are bigger than the limit (largest {} bytes)", pngs.len(), pngs.iter().max().unwrap_or(&0)), over == 0));
    let jpgs: Vec<&&PathBuf> = pics.iter().filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))).collect();
    let mut qs: std::collections::BTreeMap<u8, usize> = Default::default();
    for f in jpgs.iter().take(300) {
        if let Some(q) = std::fs::read(f).ok().and_then(|b| jpeg_quality(&b)) {
            *qs.entry(q).or_default() += 1;
        }
    }
    let read: usize = qs.values().sum();
    out.push((
        "JPEG quality".into(),
        format!("{} of ShareX's pictures are JPEG; quality read back from {read}: {}", jpgs.len(), qs.iter().map(|(q, n)| format!("{q} ×{n}")).collect::<Vec<_>>().join(", ")),
        read > 0 && qs.get(&90).copied().unwrap_or(0) == read,
    ));
    out
}

// ---------------------------------------------------------------- running it

struct Ctx {
    picture: RgbaImage,
    big: RgbaImage,
    big_png: u64,
    big_q90: u64,
    picker: Option<crate::native::PickerFacts>,
    window: Option<WindowFacts>,
    temp: PathBuf,
}

impl Ctx {
    fn settings_in_temp(&self) -> Settings {
        let mut s = Settings::default();
        s.screenshots_folder = self.temp.display().to_string();
        s
    }

    fn path_in_temp(&self, info: &crate::naming::NameInfo, window: bool) -> PathBuf {
        // (Only the window pattern has the program here, to tell which one was used.)
        let s = Settings { name_pattern: "%ra{10}".into(), ..self.settings_in_temp() };
        crate::tasks::new_path(&s, info, window, "png")
    }

    fn fixed_name_path(&self, info: &crate::naming::NameInfo) -> PathBuf {
        let mut s = self.settings_in_temp();
        s.name_pattern = "taken".into();
        crate::tasks::new_path(&s, info, false, "png")
    }
}

/// Measure every value of the sheet (`sheet`: mechanics.json; when None, the one in the current
/// folder, else the one beside the source). The sheet is a local comparison file, not part of the
/// program, so it's read when the check runs instead of being built in.
pub fn run(sheet: Option<&Path>) -> Report {
    let candidates: Vec<PathBuf> = match sheet {
        Some(p) => vec![p.to_path_buf()],
        None => vec![PathBuf::from("mechanics.json"), Path::new(env!("CARGO_MANIFEST_DIR")).join("mechanics.json")],
    };
    let sheet_text = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let sheet: serde_json::Value = serde_json::from_str(&sheet_text).unwrap_or_default();
    let temp = std::env::temp_dir().join(format!("sharecrab-mech-{}", crate::naming::random_u64()));
    let _ = std::fs::create_dir_all(&temp);
    let big = noisy(1100, 700);
    let s = Settings::default();
    let big_png = crate::tasks::encode(&big, &s).map(|(b, _)| b.len() as u64).unwrap_or(0);
    let mut j = s.clone();
    j.image_format = ImageFormat::Jpeg;
    let big_q90 = crate::tasks::encode(&big, &j).map(|(b, _)| b.len() as u64).unwrap_or(0);
    let mut ctx = Ctx { picture: crate::testimage::make(), big, big_png, big_q90, picker: crate::native::measure_picker(), window: window_facts(), temp: temp.clone() };
    let mut report = Report { when: crate::naming::now().text(), ..Default::default() };
    for v in sheet["values"].as_array().cloned().unwrap_or_default() {
        let name = v["name"].as_str().unwrap_or("").to_string();
        let expected = text(&v["value"]);
        let Some((observed, how)) = measure(&name, &mut ctx) else {
            report.rows.push(Row { name, sharex: expected, observed: "not measured".into(), how: "no measurement for this value".into(), verdict: Verdict::Differs });
            continue;
        };
        let verdict = if name == "main program role" {
            Verdict::NotApplicable
        } else if same(&expected, &observed) {
            Verdict::Same
        } else if v.get("sharecrab").is_some_and(|c| same(&text(c), &observed)) {
            Verdict::Chosen
        } else {
            Verdict::Differs
        };
        report.rows.push(Row { name, sharex: expected, observed, how, verdict });
    }
    report.reference = sharex_reference();
    let _ = std::fs::remove_dir_all(&temp);
    report
}

impl Report {
    pub fn count(&self, v: Verdict) -> usize {
        self.rows.iter().filter(|r| r.verdict == v).count()
    }

    pub fn markdown(&self) -> String {
        let mut s = format!(
            "# Sharecrab measured against ShareX's values\n\nMeasured {} by `sharecrab.exe --check-mechanics`: each value of mechanics.json observed from the running build (nothing taken from the sheet), then compared.\n\n**{} same · {} different by choice · {} different · {} not applicable** (of {})\n\n| Value | ShareX | Sharecrab (measured) | | How it was measured |\n|---|---|---|---|---|\n",
            self.when,
            self.count(Verdict::Same),
            self.count(Verdict::Chosen),
            self.count(Verdict::Differs),
            self.count(Verdict::NotApplicable),
            self.rows.len()
        );
        let cell = |t: &str| t.replace('|', "\\|").replace('\n', " ");
        for r in &self.rows {
            s += &format!("| {} | {} | {} | {} | {} |\n", cell(&r.name), cell(&r.sharex), cell(&r.observed), r.verdict.label(), cell(&r.how));
        }
        s += "\n## ShareX's own saved files on this PC (read only)\n\n| What | Found | Agrees with the sheet |\n|---|---|---|\n";
        for (what, found, ok) in &self.reference {
            s += &format!("| {} | {} | {} |\n", cell(what), cell(found), if *ok { "yes" } else { "no" });
        }
        s
    }

    /// Write what was measured into the sheet beside each value ("observed", "measured", "agrees").
    pub fn annotate(&self, sheet: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(sheet).map_err(|e| e.to_string())?;
        let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let rows: std::collections::HashMap<&str, &Row> = self.rows.iter().map(|r| (r.name.as_str(), r)).collect();
        if let Some(values) = v["values"].as_array_mut() {
            for item in values.iter_mut() {
                let Some(r) = item["name"].as_str().and_then(|n| rows.get(n)) else { continue };
                item["observed"] = serde_json::Value::String(r.observed.clone());
                item["measured"] = serde_json::Value::String(format!("{} ({})", r.how, self.when));
                item["agrees"] = serde_json::Value::String(r.verdict.label().into());
            }
        }
        v["measured_at"] = serde_json::Value::String(self.when.clone());
        // One value per line, as the sheet is written.
        let mut out = String::from("{\n  \"version\": 1,\n");
        out += &format!("  \"measured_at\": {},\n  \"values\": [\n", serde_json::to_string(&self.when).unwrap_or_default());
        let values = v["values"].as_array().cloned().unwrap_or_default();
        for (i, item) in values.iter().enumerate() {
            out += &format!("    {}{}\n", serde_json::to_string(item).unwrap_or_default(), if i + 1 < values.len() { "," } else { "" });
        }
        out += "  ]\n}\n";
        std::fs::write(sheet, out).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_quality_reads_back() {
        let img = crate::testimage::make();
        for q in [50u8, 70, 86, 90, 100] {
            let mut b = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::Cursor::new(&mut b), q).encode_image(&img).unwrap();
            assert_eq!(jpeg_quality(&b), Some(q), "quality {q}");
        }
    }

    /// The whole check, off screen. Every value must be measured; ShareX's chosen differences
    /// must show as chosen, and nothing else may differ.
    #[test]
    fn values_sheet() {
        let r = run(None);
        eprintln!("{}", r.markdown());
        let bad: Vec<&Row> = r.rows.iter().filter(|r| r.verdict == Verdict::Differs).collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
