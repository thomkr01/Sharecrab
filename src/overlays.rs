//! What the small windows over all others have in common on every system: the actions toolbar, the
//! ruler bar and the recording bar. Each system draws them itself.

use crate::settings::Action;

// ------------------------------------------------------------- area picker

/// The parts of its help, each system draws them in its own way. `scrolls`: turning the wheel takes a scrolling
/// capture. `windows`: a click takes one.
pub fn picker_hint(scrolls: bool, windows: bool) -> Vec<&'static str> {
    let drag = if scrolls { "Drag over an area (and turn the wheel to scroll it)" } else { "Drag over an area" };
    let click = windows.then_some("Click a window");
    [Some(drag), click, Some("Arrow keys = move"), Some("F = this screen"), Some("Enter = everything"), Some("Esc = cancel")].into_iter().flatten().collect()
}

/// The same when one pixel's colour is picked.
pub const COLOUR_HINT: [&str; 3] = ["Click or Enter = pick this colour (copied as #RRGGBB)", "Arrow keys = move", "Esc = cancel"];

// ------------------------------------------------------------- preview of a capture

/// The small picture of a capture in the corner of the screen: shown for a few seconds (longer while the
/// pointer is on it), then it fades away. A click opens the picture, a right-click closes it.
pub mod preview {
    use image::RgbaImage;
    use std::path::PathBuf;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    const SHOW: Duration = Duration::from_millis(3000);
    const FADE: Duration = Duration::from_millis(1000);
    /// From the edges of the screen, at 100 %.
    pub const MARGIN: f32 = 8.0;

    /// How much of it shows, from 1 to 0, this long after it came or the pointer left it.
    pub fn opacity(since: Duration) -> f32 {
        (1.0 - since.saturating_sub(SHOW).as_secs_f32() / FADE.as_secs_f32()).max(0.0)
    }

    /// The window's picture: the capture fitted into 400 x 225 (keeping its shape), on a dark card with a
    /// thin border. `scale`: of the screen. Returns the size and premultiplied BGRA pixels.
    pub fn card(img: &RgbaImage, scale: f32) -> ((u32, u32), Vec<u8>) {
        let (max, border) = ((400.0 * scale, 225.0 * scale), (2.0 * scale).round().max(1.0) as u32);
        let (iw, ih) = (img.width().max(1), img.height().max(1));
        let k = (max.0 / iw as f32).min(max.1 / ih as f32).min(1.0);
        let (tw, th) = (((iw as f32 * k).round() as u32).max(1), ((ih as f32 * k).round() as u32).max(1));
        let thumb = image::imageops::resize(img, tw, th, image::imageops::FilterType::Triangle);
        let (w, h) = (tw + 2 * border, th + 2 * border);
        let accent = crate::icons::screen_accent();
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                let (r, g, b) = if edge { (accent.r(), accent.g(), accent.b()) } else { (0x22, 0x22, 0x22) };
                let (mut r, mut g, mut b) = (r as f32, g as f32, b as f32);
                if x >= border && y >= border && x < border + tw && y < border + th {
                    let p = thumb.get_pixel(x - border, y - border);
                    let a = p[3] as f32 / 255.0;
                    r = p[0] as f32 * a + r * (1.0 - a);
                    g = p[1] as f32 * a + g * (1.0 - a);
                    b = p[2] as f32 * a + b * (1.0 - a);
                }
                out[i] = b as u8;
                out[i + 1] = g as u8;
                out[i + 2] = r as u8;
                out[i + 3] = 255;
            }
        }
        ((w, h), out)
    }

    /// The picture that comes in place of a preview's own while it's on the screen.
    pub type Next = Arc<Mutex<Option<RgbaImage>>>;

    /// Give each recording its own receiver so a slow GIF cannot open another capture.
    pub fn recording(gif: bool, show: impl FnOnce(RgbaImage, Next, Box<dyn Fn() + Send>)) -> mpsc::Sender<PathBuf> {
        let (tx, rx) = mpsc::channel();
        let Some(img) = says(if gif { "Saving GIF" } else { "Saving video" }, "Click to open when ready") else { return tx };
        let (saved, ready) = mpsc::channel::<PathBuf>();
        let next = Next::default();
        let there = next.clone();
        std::thread::spawn(move || {
            if let Ok(path) = rx.recv() {
                *there.lock().unwrap_or_else(|e| e.into_inner()) = says(if gif { "GIF saved" } else { "Video saved" }, "Click to open");
                let _ = saved.send(path);
            }
        });
        let ready = Mutex::new(Some(ready));
        show(img, next, Box::new(move || {
            if let Some(ready) = ready.lock().ok().and_then(|mut slot| slot.take()) {
                std::thread::spawn(move || {
                    if let Ok(path) = ready.recv() {
                        crate::tasks::open_path(&path);
                    }
                });
            }
        }));
        tx
    }

    /// Two lines of words as a preview's picture.
    fn says(title: &str, under: &str) -> Option<RgbaImage> {
        use crate::icons::geo::{pos2, Color32};
        let mut pm = tiny_skia::Pixmap::new(300, 76)?;
        let back = crate::icons::screen_palette().bg;
        pm.fill(tiny_skia::Color::from_rgba8(back.r(), back.g(), back.b(), 255));
        crate::editor::draw_text(&mut pm, pos2(18.0, 10.0), title, Color32::WHITE, 22.0, false);
        crate::editor::draw_text(&mut pm, pos2(18.0, 40.0), under, crate::icons::screen_accent(), 18.0, false);
        RgbaImage::from_raw(300, 76, pm.take())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn fades_after_a_while() {
            assert_eq!((opacity(Duration::ZERO), opacity(SHOW), opacity(SHOW + FADE * 2)), (1.0, 1.0, 0.0));
            assert!((opacity(SHOW + FADE / 2) - 0.5).abs() < 0.01);
        }

        /// Its words change once the file is there.
        #[test]
        fn a_saved_recording_says_so() {
            let mut shown = None;
            let done = recording(false, |img, next, _| shown = Some((img, next)));
            let (saving, next) = shown.unwrap();
            assert!(next.lock().unwrap().is_none());
            done.send("a.mp4".into()).unwrap();
            let since = std::time::Instant::now();
            let saved = loop {
                if let Some(img) = next.lock().unwrap().take() {
                    break img;
                }
                assert!(since.elapsed().as_secs() < 10, "nothing came");
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(saved.dimensions() == saving.dimensions() && saved != saving);
        }

        /// The card keeps the picture's shape, fits the box, and has its border.
        #[test]
        fn card_fits_and_frames() {
            let img = RgbaImage::from_pixel(1600, 900, image::Rgba([255, 0, 0, 255]));
            let ((w, h), px) = card(&img, 1.0);
            assert_eq!((w, h), (404, 229));
            assert_eq!(px.len(), (w * h * 4) as usize);
            let accent = crate::icons::screen_accent();
            // Border (BGRA) is the accent colour; the middle is the red picture.
            assert_eq!(&px[0..4], &[accent.b(), accent.g(), accent.r(), 0xFF]);
            let mid = (((h / 2) * w + w / 2) * 4) as usize;
            assert_eq!(&px[mid..mid + 4], &[0, 0, 255, 255]);
            // A small picture isn't enlarged.
            let small = RgbaImage::new(100, 50);
            assert_eq!(card(&small, 1.0).0, (104, 54));
        }
    }
}

// ------------------------------------------------------------- actions toolbar

/// A button's side, and the width of the grip before the first one.
pub const BUTTON: i32 = 40;
pub const GRIP: i32 = 14;

/// The icon each action shows on the toolbar.
pub fn icon(a: Action) -> &'static str {
    match a {
        Action::Region => "\u{F407}",
        Action::Fullscreen => "\u{E7F4}",
        Action::ActiveWindow => "\u{E737}",
        Action::ActiveMonitor => "\u{E7F8}",
        Action::LastRegion => "\u{E72C}",
        Action::RecordVideo => "\u{E714}",
        Action::RecordGif => "\u{E786}",
        Action::Ocr => "\u{E8D2}",
        Action::ColorPicker => "\u{E790}",
        Action::QrScan => "\u{ED14}",
        Action::UploadClipboard => "\u{E898}",
        Action::OpenMainWindow => "\u{E80F}",
        Action::OpenScreenshotsFolder => "\u{E8B7}",
        Action::ScrollingCapture => "\u{E8CB}",
        Action::Ruler | Action::RulerBar => "\u{ECC6}",
        Action::RegionLive => "\u{F407}",
        Action::ClipboardPreview => "\u{E77F}",
        Action::VideoConverter => "\u{E8AB}",
        Action::SaveReplay => "\u{E81C}",
        Action::PinRegion => "\u{E718}",
        Action::AnalyzeImage => "\u{E9D9}",
        _ => "\u{E700}",
    }
}

// ------------------------------------------------------------- ruler bar

/// The bar's thickness at 100 %.
pub const THICK: f32 = 64.0;
/// How long it can be at least, and is at first, in screen pixels.
pub const SHORTEST: i32 = 100;
pub const LENGTH: i32 = 600;

/// How long the mark at this pixel is, for a bar that is `THICK`: longer every 10, 50 and 100.
pub fn mark(at: i32) -> f32 {
    match at {
        a if a % 100 == 0 => 22.0,
        a if a % 50 == 0 => 16.0,
        a if a % 10 == 0 => 10.0,
        _ => 5.0,
    }
}

/// Its menu, each line with the keys that do the same after a tab.
pub const RULER_MENU: [&str; 5] = ["Turn\tR", "Longer\tWheel up", "Shorter\tWheel down", "Copy the distance\tCtrl+C", "Close\tEsc"];

// ------------------------------------------------------------- recording bar

/// The time, pause, stop and throw away.
pub mod recording {
    /// What the bar shows.
    #[derive(Clone, Copy, Debug, PartialEq, Default)]
    pub struct State {
        /// Seconds recorded, or until it starts.
        pub secs: u64,
        pub paused: bool,
        pub counting_down: bool,
        /// Recording stops by itself after this many seconds (0 = not).
        pub limit: u64,
        /// A microphone is open.
        pub mic: bool,
    }

    /// Sizes at 100 %.
    pub const H: i32 = 36;
    /// The dot, and the time from `TEXT_X`.
    pub const TEXT_W: i32 = 118;
    pub const TEXT_X: i32 = 28;
    pub const TEXT_SIZE: i32 = 13;
    /// The microphone, right after the time.
    pub const MIC_W: i32 = 18;
    pub const BUTTON: i32 = 36;

    pub const BACK: [u8; 3] = [0x26, 0x26, 0x28];
    pub const TEXT: [u8; 3] = [0xEE, 0xEE, 0xEE];
    /// A button that does nothing now.
    pub const OFF: [u8; 3] = [0x60, 0x60, 0x60];
    pub const RED: [u8; 3] = [0xE5, 0x40, 0x40];
    pub const AMBER: [u8; 3] = [0xF0, 0xB0, 0x30];

    /// The bin asks again. After this many seconds it has forgotten that.
    pub const SURE_FOR: u64 = 4;

    pub fn text(s: &State, sure: bool) -> String {
        let t = |n: u64| if n >= 3600 { format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60) } else { format!("{:02}:{:02}", n / 60, n % 60) };
        if sure {
            "Throw away?".into()
        } else if s.counting_down {
            format!("Starts in {}", s.secs.max(1))
        } else if s.limit > 0 {
            format!("{} / {}", t(s.secs), t(s.limit))
        } else {
            t(s.secs)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn bar_texts() {
            let s = State { secs: 75, ..Default::default() };
            assert_eq!(text(&s, false), "01:15");
            assert_eq!(text(&State { secs: 3725, ..s }, false), "1:02:05");
            assert_eq!(text(&State { limit: 90, ..s }, false), "01:15 / 01:30");
            assert_eq!(text(&State { secs: 3, counting_down: true, ..s }, false), "Starts in 3");
            assert_eq!(text(&s, true), "Throw away?");
        }
    }
}
