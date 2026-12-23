//! What a video looks like in a list: its first picture (a later one when that's black), how long
//! it is and how big. Read through Windows' own video system.

use image::RgbaImage;
use std::path::Path;

/// The kinds of video that can be read.
pub const EXTENSIONS: [&str; 7] = ["mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm"];

pub fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.iter().any(|v| e.eq_ignore_ascii_case(v)))
}

/// "1:24", or "1:02:03" from an hour on: how every time in a video is written.
pub fn clock(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Facts {
    /// 0 when the file doesn't say.
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
}

impl Facts {
    pub fn length(&self) -> String {
        clock(self.seconds.round().max(0.0) as u64)
    }

    /// One line to keep beside the small picture, and back.
    pub fn to_line(self) -> String {
        format!("{} {} {}", self.seconds, self.width, self.height)
    }

    pub fn from_line(line: &str) -> Option<Facts> {
        let mut parts = line.split_whitespace();
        let facts = Facts { seconds: parts.next()?.parse().ok()?, width: parts.next()?.parse().ok()?, height: parts.next()?.parse().ok()? };
        parts.next().is_none().then_some(facts)
    }
}

/// Where to look, in seconds, while the picture before is black.
#[cfg(any(windows, test))]
const LOOKS: [f64; 3] = [0.0, 1.0, 3.0];
/// Video times are counted in 100 ns.
#[cfg(windows)]
const S: f64 = 10_000_000.0;

/// Hardly anything in it: a fade in, or a screen not drawn yet.
#[cfg(any(windows, test))]
fn black(img: &RgbaImage) -> bool {
    img.pixels().step_by(97).all(|p| p[0].max(p[1]).max(p[2]) < 24)
}

/// The picture of a video at `at` seconds, at most `width` wide (0 = as it is).
#[cfg(windows)]
pub fn frame(path: &Path, at: f64, width: u32) -> Option<RgbaImage> {
    use crate::rec_native::mf;
    let _s = mf::Session::start().ok()?;
    let from = (at.max(0.0) * S) as i64;
    let mut picture = None;
    mf::decode_from(path, from, |mut rgba, w, h, t| {
        // (The reader starts at the key picture before.)
        if t + 10_000 < from {
            return true;
        }
        rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        picture = RgbaImage::from_raw(w, h, rgba);
        false
    })
    .ok()?;
    let picture = picture?;
    let (w, h) = picture.dimensions();
    if width == 0 || w <= width {
        return Some(picture);
    }
    let height = (h as u64 * width as u64 / w as u64).max(1) as u32;
    Some(image::imageops::resize(&picture, width, height, image::imageops::FilterType::Lanczos3))
}

/// The picture to show for a video, with the video's facts.
#[cfg(windows)]
pub fn read(path: &Path) -> Option<(RgbaImage, Facts)> {
    use crate::rec_native::mf;
    let _s = mf::Session::start().ok()?;
    let seconds = mf::duration(path).map(|t| t as f64 / S).unwrap_or(0.0).max(0.0);
    let mut found: Option<RgbaImage> = None;
    for at in LOOKS {
        if at > 0.0 && at >= seconds {
            break;
        }
        let Some(picture) = frame(path, at, 0) else { break };
        let dark = black(&picture);
        // All of them black: the first stays.
        if !dark || found.is_none() {
            found = Some(picture);
        }
        if !dark {
            break;
        }
    }
    let picture = found?;
    let facts = Facts { seconds, width: picture.width(), height: picture.height() };
    Some((picture, facts))
}

#[cfg(not(windows))]
pub fn read(_: &Path) -> Option<(RgbaImage, Facts)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_lengths_and_the_kept_line() {
        assert!(is_video(Path::new("a.MP4")) && is_video(Path::new(r"c:\b\c.webm")) && !is_video(Path::new("a.gif")) && !is_video(Path::new("mp4")));
        let f = Facts { seconds: 83.6, width: 1920, height: 1080 };
        assert_eq!(f.length(), "1:24");
        assert_eq!(Facts { seconds: 3723.0, ..f }.length(), "1:02:03");
        assert_eq!(Facts::from_line(&f.to_line()), Some(f));
        assert_eq!(Facts::from_line("1 2"), None);
        assert_eq!(Facts::from_line("1 2 3 4"), None);
    }

    #[test]
    fn black_pictures_are_told_apart() {
        assert!(black(&RgbaImage::from_pixel(64, 64, image::Rgba([5, 5, 5, 255]))));
        assert!(!black(&RgbaImage::from_pixel(64, 64, image::Rgba([5, 90, 5, 255]))));
    }

    /// A video made here: the picture read is the first one with something in it.
    #[cfg(windows)]
    #[test]
    fn a_black_start_is_passed_over() {
        let dir = std::env::temp_dir().join(format!("sharecrab-videothumb-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("a.mp4");
        {
            // Four seconds, black for the first half second, then green.
            let _s = crate::rec_native::mf::Session::start().unwrap();
            let writer = crate::rec_native::mf::Writer::new(&video, 64, 64, 30, 500, 0).unwrap();
            for i in 0..120i64 {
                let bgra: [u8; 4] = if i < 15 { [0, 0, 0, 255] } else { [60, 200, 30, 255] };
                writer.write(&bgra.repeat(64 * 64), i * 333_333, 333_333).unwrap();
            }
            writer.finish().unwrap();
        }
        let (picture, facts) = read(&video).expect("readable");
        assert!(picture.get_pixel(32, 32)[1] > 150, "{:?}", picture.get_pixel(32, 32));
        assert_eq!((facts.width, facts.height), (64, 64));
        assert!((facts.seconds - 4.0).abs() < 0.5, "{}", facts.seconds);
        std::fs::write(dir.join("broken.mp4"), b"not a video").unwrap();
        assert!(read(&dir.join("broken.mp4")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
