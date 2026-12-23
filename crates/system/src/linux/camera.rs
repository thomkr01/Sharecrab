//! Cameras. Those of USB and most built-in ones are read from the kernel, which
//! works on every desktop and says why a camera cannot be opened. Some laptops
//! have a camera of which the kernel gives only the raw data of the sensor.
//! PipeWire makes pictures of that, so its cameras come after the others.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

use super::pixels::Order;

mod kernel;
mod service;

/// How long a camera can be silent. One that has just started needs a second or two.
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// How soon a camera is let go of after it was stopped, at the latest.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The pictures a second that a mode should have. More cost time and show little.
const WANTED_RATE: u32 = 30;
/// Sizes to choose from when a camera can make any size, or does not say.
const USUAL: [(u32, u32); 5] = [
    (640, 360),
    (640, 480),
    (1280, 720),
    (1920, 1080),
    (3840, 2160),
];

/// One way in which a camera can make its pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// Pictures a second.
    pub rate: f64,
}

/// How the pixels of a camera lie in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// Brightness and colour in turns, two pixels in four bytes.
    Yuyv,
    Uyvy,
    /// All of the brightness, then the colours in pairs, one for four pixels.
    Nv12,
    /// All of the brightness, then one colour, then the other.
    I420,
    /// Blue, green, red and a byte without meaning, or red first.
    Bgrx,
    Rgbx,
    Bgr,
    Rgb,
    /// A whole JPEG file.
    Jpeg,
}

impl Pixels {
    /// Bytes from one row to the next, when the camera does not say.
    fn row(self, width: u32) -> usize {
        width as usize
            * match self {
                Self::Yuyv | Self::Uyvy => 2,
                Self::Nv12 | Self::I420 | Self::Jpeg => 1,
                Self::Bgrx | Self::Rgbx => 4,
                Self::Bgr | Self::Rgb => 3,
            }
    }

    /// Bytes of a whole picture.
    fn whole(self, stride: usize, height: u32) -> usize {
        let height = height as usize;
        match self {
            Self::Nv12 | Self::I420 => stride * height + stride * height.div_ceil(2),
            Self::Jpeg => 1,
            _ => stride * height,
        }
    }

    fn order(self) -> Option<Order> {
        Some(match self {
            Self::Bgrx => Order::BLUE_FIRST,
            Self::Rgbx => Order::RED_FIRST,
            Self::Bgr => Order::BLUE_FIRST_NARROW,
            Self::Rgb => Order::RED_FIRST_NARROW,
            _ => return None,
        })
    }
}

/// What brightness and colour mean, where a picture has them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colours {
    /// The standard, by its number in H.264.
    pub matrix: u8,
    /// Uses all numbers from 0 to 255.
    pub full: bool,
}

impl Colours {
    pub const BT_601: u8 = 6;
    const BT_709: u8 = 1;
    const BT_2020: u8 = 9;
}

/// A picture in the memory of the camera.
pub struct Shot<'a> {
    pub bytes: &'a [u8],
    /// Bytes from one row to the next. No meaning for JPEG.
    pub stride: usize,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub colours: Colours,
}

impl<'a> Shot<'a> {
    /// `None` if there are fewer bytes than the picture needs.
    fn new(
        bytes: &'a [u8],
        stride: usize,
        (width, height): (u32, u32),
        pixels: Pixels,
        colours: Colours,
    ) -> Option<Self> {
        let stride = match stride {
            0 => pixels.row(width),
            stride => stride,
        };
        let enough = stride >= pixels.row(width) && bytes.len() >= pixels.whole(stride, height);
        (enough && width > 0 && height > 0).then_some(Self {
            bytes,
            stride,
            width,
            height,
            pixels,
            colours,
        })
    }

    /// Puts one row into `into`, blue first and four bytes for a pixel, if the
    /// pixels are whole colours. False for the others.
    pub fn blue_first(&self, row: usize, into: &mut [u8]) -> bool {
        let Some(order) = self.pixels.order() else {
            return false;
        };
        let line = &self.bytes[row * self.stride..][..self.pixels.row(self.width)];
        super::pixels::blue_first(line, order, into);
        true
    }
}

/// A camera that is there.
struct Found {
    name: String,
    way: Way,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Kernel,
    /// The kernel has it, but it cannot be opened now.
    Closed,
    Service,
}

/// Those that work come first, so the first camera is one of them if there is any.
fn all() -> Vec<Found> {
    let (mut open, closed): (Vec<_>, Vec<_>) =
        kernel::cameras().partition(|camera| camera.device.is_ok());
    let served = service::cameras().unwrap_or_default();
    // A camera of USB can be in both lists, there with its numbers in its name.
    let is_known = |name: &str, node: &str| {
        open.iter().any(|open| {
            let usb = open.usb.as_deref();
            open.name == name || usb.is_some_and(|usb| node.contains(usb))
        })
    };
    let served: Vec<_> = served
        .into_iter()
        .filter(|(name, node)| !is_known(name, node))
        .collect();
    let found = |way| move |name| Found { name, way };
    let mut all: Vec<_> = open
        .drain(..)
        .map(|c| c.name)
        .map(found(Way::Kernel))
        .collect();
    all.extend(served.into_iter().map(|c| c.0).map(found(Way::Service)));
    all.extend(closed.into_iter().map(|c| c.name).map(found(Way::Closed)));
    all
}

/// The cameras by their names. None is switched on for this.
pub fn names() -> Vec<String> {
    all().into_iter().map(|found| found.name).collect()
}

/// Reads the camera with this name, else the first one, until `stop`. `best`
/// chooses one of its modes. `each` gets every picture and says if it could be
/// used. The camera is on only while this runs.
pub fn read(
    name: &str,
    best: &dyn Fn(&[Mode]) -> usize,
    stop: &AtomicBool,
    each: &mut dyn FnMut(&Shot) -> bool,
) -> Result<()> {
    let all = all();
    let named = all.iter().find(|found| found.name == name);
    let found = named.or(all.first()).context("no camera is connected")?;
    match found.way {
        Way::Service => service::read(&found.name, best, stop, each),
        Way::Kernel | Way::Closed => kernel::read(&found.name, best, stop, each),
    }
}

/// Ends a camera that is silent for too long.
struct Watch<'a> {
    stop: &'a AtomicBool,
    heard: Instant,
}

impl<'a> Watch<'a> {
    fn new(stop: &'a AtomicBool) -> Self {
        Self {
            stop,
            heard: Instant::now(),
        }
    }

    fn goes_on(&self) -> Result<bool> {
        if self.stop.load(Ordering::SeqCst) {
            return Ok(false);
        }
        if self.heard.elapsed() > LONGEST_WAIT {
            bail!("the camera sends no pictures");
        }
        Ok(true)
    }

    fn heard(&mut self, used: bool) {
        if used {
            self.heard = Instant::now();
        }
    }
}

/// The kernel cuts names at 31 letters, and many cameras say theirs twice:
/// "Integrated Camera: Integrated C".
fn tidy(name: &str) -> String {
    let name = name.trim();
    match name.split_once(": ") {
        Some((first, again)) if first.starts_with(again) => first.to_owned(),
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_said_once() {
        assert_eq!(tidy("Integrated Camera: Integrated C"), "Integrated Camera");
        // The camera for signing in with the face, beside the other one.
        let infrared = "Integrated Camera: Integrated I";
        assert_eq!(tidy(infrared), infrared);
        assert_eq!(tidy(" HD Pro Webcam C920 "), "HD Pro Webcam C920");
    }

    #[test]
    fn a_picture_with_too_few_bytes_is_none() {
        let colours = Colours {
            matrix: Colours::BT_601,
            full: false,
        };
        let shot =
            |length, stride, pixels| Shot::new(&[0; 64][..length], stride, (4, 4), pixels, colours);
        assert_eq!(shot(32, 0, Pixels::Yuyv).unwrap().stride, 8);
        assert!(shot(31, 0, Pixels::Yuyv).is_none());
        assert!(shot(64, 7, Pixels::Yuyv).is_none());
        assert!(shot(24, 4, Pixels::Nv12).is_some());
        assert!(shot(23, 4, Pixels::I420).is_none());
        assert!(shot(0, 0, Pixels::Jpeg).is_none());
    }
}
