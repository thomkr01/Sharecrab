//! Cameras of the kernel (V4L2).

use std::{
    fs,
    io::Error,
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, anyhow};
use linuxvideo::{
    BufType, CapabilityFlags, Device, Fract,
    format::{FrameIntervals, FrameSizes, PixFormat, PixelFormat},
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};

use super::{Colours, LOOK_AGAIN, Mode, Pixels, Shot, USUAL, WANTED_RATE, Watch, tidy};

const DEVICES: &str = "/sys/class/video4linux";

/// What can be read, the best first: JPEG costs time and quality.
const READABLE: [(PixelFormat, Pixels); 9] = [
    (PixelFormat::YUYV, Pixels::Yuyv),
    (PixelFormat::from_fourcc(*b"UYVY"), Pixels::Uyvy),
    (PixelFormat::from_fourcc(*b"NV12"), Pixels::Nv12),
    (PixelFormat::from_fourcc(*b"YU12"), Pixels::I420),
    (PixelFormat::XBGR32, Pixels::Bgrx),
    (PixelFormat::BGR3, Pixels::Bgr),
    (PixelFormat::RGB3, Pixels::Rgb),
    (PixelFormat::MJPG, Pixels::Jpeg),
    (PixelFormat::JPEG, Pixels::Jpeg),
];

pub struct Camera {
    pub name: String,
    /// An error if it cannot be opened.
    pub device: Result<Device, Error>,
    /// Its maker and its kind, as PipeWire writes them.
    pub usb: Option<String>,
}

/// In the order in which the kernel found them.
pub fn cameras() -> impl Iterator<Item = Camera> {
    let number = |path: &PathBuf| -> Option<u32> {
        let name = path.file_name()?.to_str()?;
        name.strip_prefix("video")?.parse().ok()
    };
    let devices = fs::read_dir(DEVICES).into_iter().flatten().flatten();
    let mut devices: Vec<_> = devices
        .map(|entry| entry.path())
        .filter_map(|path| Some((number(&path)?, path)))
        .collect();
    devices.sort();
    devices.into_iter().filter_map(|(_, path)| camera(&path))
}

fn camera(path: &Path) -> Option<Camera> {
    let told = |what| fs::read_to_string(path.join(what)).ok();
    let device = Device::open(Path::new("/dev").join(path.file_name()?));
    let is_camera = match &device {
        Ok(device) => {
            let can = device.capabilities().ok()?.device_capabilities();
            let wanted = CapabilityFlags::VIDEO_CAPTURE | CapabilityFlags::STREAMING;
            // Without a readable format it is the infrared camera for signing in,
            // or the raw data of a sensor.
            can.contains(wanted) && readable(device).next().is_some()
        }
        Err(error) => {
            let errno = Errno::from_io_error(error);
            let is_gone = matches!(errno, Some(Errno::NODEV | Errno::NXIO | Errno::NOENT));
            // A camera has more than one device, and pictures come from the first.
            !is_gone && told("index")?.trim() == "0"
        }
    };
    is_camera.then_some(Camera {
        name: tidy(&told("name")?),
        device,
        usb: told("device/../idVendor")
            .zip(told("device/../idProduct"))
            .map(|(maker, kind)| format!("{}_{}", maker.trim(), kind.trim())),
    })
}

fn readable(device: &Device) -> impl Iterator<Item = (PixelFormat, Pixels)> {
    let offered: Vec<_> = device
        .formats(BufType::VIDEO_CAPTURE)
        .map_while(Result::ok)
        .map(|format| format.pixel_format())
        .collect();
    READABLE
        .into_iter()
        .filter(move |(format, _)| offered.contains(format))
}

/// All modes of a camera, each with what it is set by.
fn modes(device: &Device) -> Vec<(Mode, (PixelFormat, Pixels), Option<Fract>)> {
    let mut modes = Vec::new();
    for format in readable(device) {
        for (width, height) in sizes(device, format.0) {
            let interval = interval(device, format.0, width, height);
            let mode = Mode {
                width,
                height,
                rate: interval.map_or(WANTED_RATE.into(), rate),
            };
            modes.push((mode, format, interval));
        }
    }
    modes
}

fn sizes(device: &Device, format: PixelFormat) -> Vec<(u32, u32)> {
    match device.frame_sizes(format) {
        Ok(FrameSizes::Discrete(sizes)) => sizes.iter().map(|s| (s.width(), s.height())).collect(),
        Ok(FrameSizes::Stepwise(range) | FrameSizes::Continuous(range)) => {
            let largest = (range.max_width(), range.max_height());
            let fits = |&(width, height): &(u32, u32)| {
                let of = |size, least, most, step: u32| {
                    (least..=most).contains(&size) && (size - least) % step.max(1) == 0
                };
                of(width, range.min_width(), largest.0, range.step_width())
                    && of(height, range.min_height(), largest.1, range.step_height())
            };
            USUAL.into_iter().filter(fits).chain([largest]).collect()
        }
        // The camera takes the nearest size that it has.
        Err(_) => USUAL.to_vec(),
    }
}

/// The time between two pictures that is nearest to the wanted one.
fn interval(device: &Device, format: PixelFormat, width: u32, height: u32) -> Option<Fract> {
    let wanted = Fract::new(1, WANTED_RATE);
    let far = |interval: &Fract| (rate(*interval) - rate(wanted)).abs();
    match device.frame_intervals(format, width, height).ok()? {
        FrameIntervals::Discrete(all) => all
            .iter()
            .map(|interval| *interval.fract())
            .min_by(|a, b| far(a).total_cmp(&far(b))),
        FrameIntervals::Stepwise(range) | FrameIntervals::Continuous(range) => {
            let (fastest, slowest) = (rate(*range.min()), rate(*range.max()));
            Some(if fastest < rate(wanted) {
                *range.min()
            } else if slowest > rate(wanted) {
                *range.max()
            } else {
                wanted
            })
        }
    }
}

fn rate(interval: Fract) -> f64 {
    f64::from(interval.denominator()) / f64::from(interval.numerator().max(1))
}

pub fn read(
    name: &str,
    best: &dyn Fn(&[Mode]) -> usize,
    stop: &AtomicBool,
    each: &mut dyn FnMut(&Shot) -> bool,
) -> Result<()> {
    // Of two with the same name, the one that opens.
    let camera = cameras()
        .filter(|camera| camera.name == name)
        .min_by_key(|camera| camera.device.is_err());
    let device = camera.context("the camera is gone")?.device.map_err(why)?;
    let modes = modes(&device);
    let offered: Vec<_> = modes.iter().map(|(mode, ..)| *mode).collect();
    let chosen = modes.get(best(&offered));
    let &(mode, (format, pixels), interval) =
        chosen.context("Sharecrab can't read the pictures of this camera")?;
    let wanted = PixFormat::new(mode.width, mode.height, format);
    let capture = device.video_capture(wanted).map_err(why)?;
    if let Some(interval) = interval {
        // Without this the camera keeps its own speed.
        let _ = capture.set_frame_interval(interval);
    }
    // The camera has the last word on the size.
    let set = capture.format();
    if set.pixel_format() != format {
        return Err(anyhow!(
            "the camera did not take the wanted kind of picture"
        ));
    }
    let (size, stride) = ((set.width(), set.height()), set.bytes_per_line() as usize);
    let colours = colours(capture.as_fd());
    let mut stream = capture.into_stream().map_err(why)?;
    let mut watch = Watch::new(stop);
    let longest = Timespec::try_from(LOOK_AGAIN)?;
    while watch.goes_on()? {
        let mut ready = [PollFd::new(&stream, PollFlags::IN)];
        match poll(&mut ready, Some(&longest)) {
            Ok(0) | Err(Errno::INTR) => continue,
            Ok(_) => {}
            Err(error) => return Err(why(error.into())),
        }
        let used = stream.dequeue(|bytes| {
            // The camera marks a picture that did not arrive whole.
            let shot = Shot::new(&bytes, stride, size, pixels, colours);
            let shot = shot.filter(|_| !bytes.is_error());
            Ok(shot.is_some_and(|shot| each(&shot)))
        });
        watch.heard(used.map_err(why)?);
    }
    Ok(())
}

/// The colours of the format that is set. The library knows them and does not tell.
fn colours(device: BorrowedFd) -> Colours {
    /// `struct v4l2_format`, with only the parts that are needed by name.
    #[repr(C, align(8))]
    #[derive(Default)]
    struct Format {
        kind: u32,
        _before: [u32; 7],
        space: u32,
        _between: [u32; 2],
        matrix: u32,
        range: u32,
        _after: [u32; 32],
        _rest: [u32; 7],
    }
    const { assert!(size_of::<Format>() == 208) };
    const VIDIOC_G_FMT: u32 = 0xC0D0_5604;
    let mut format = Format {
        kind: 1, // V4L2_BUF_TYPE_VIDEO_CAPTURE
        ..Format::default()
    };
    // SAFETY: the kernel fills in the structure, which has its size and place.
    // If it can't, the numbers stay 0, which means the usual colours.
    unsafe { libc::ioctl(device.as_raw_fd(), VIDIOC_G_FMT as _, &mut format) };
    let is_jpeg = format.space == 7;
    Colours {
        matrix: match (format.matrix, format.space) {
            (2 | 4, _) | (0, 3) => Colours::BT_709,
            (6 | 7, _) | (0, 10) => Colours::BT_2020,
            _ => Colours::BT_601,
        },
        full: format.range == 1 || format.range == 0 && is_jpeg,
    }
}

/// The kernel's error in plain words.
fn why(error: Error) -> anyhow::Error {
    let says = match Errno::from_io_error(&error) {
        Some(Errno::ACCESS | Errno::PERM) => {
            "your user account may not use the camera; it needs to be in the group \"video\""
        }
        Some(Errno::BUSY) => "another program is using the camera",
        Some(Errno::NODEV | Errno::NXIO | Errno::NOENT) => "the camera was unplugged",
        Some(Errno::IO) => "the camera was unplugged or doesn't work any more",
        Some(Errno::NOSPC) => {
            "the USB port has no room for the camera's pictures; try another port"
        }
        _ => return anyhow!("the camera doesn't work ({error})"),
    };
    anyhow!(says)
}
