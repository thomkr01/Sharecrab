//! Sway and its relatives: the compositor copies each new picture of a screen
//! into memory of ours, when it draws one.

use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use memmap2::{Mmap, MmapOptions};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::{Transform, WlOutput},
        wl_registry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as Sources,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1 as Frame},
        ext_image_copy_capture_manager_v1::{
            ExtImageCopyCaptureManagerV1 as Copies, Options as Pointers,
        },
        ext_image_copy_capture_session_v1::{
            self as session, ExtImageCopyCaptureSessionV1 as Session,
        },
    },
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self as old_frame, ZwlrScreencopyFrameV1 as OldFrame},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 as OldCopies,
};

use super::{Film, Memory, Order};
use crate::{
    Place, Screen,
    system::{copy, wayland},
};

/// The first picture comes at once.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

pub fn can() -> bool {
    copy::can()
}

pub fn open(screens: &[Screen], pointer: bool) -> Result<Vec<Box<dyn Film>>> {
    let open = |screen: &Screen| -> Result<Box<dyn Film>> {
        Ok(Box::new(Eye::new(screen, pointer)?))
    };
    screens.iter().map(open).collect()
}

struct Eye {
    queue: EventQueue<Filming>,
    filming: Filming,
}

enum Way {
    /// The session lives as long as the film.
    Standard(Option<Session>),
    Old {
        copies: OldCopies,
        output: WlOutput,
        pointer: bool,
    },
}

/// Where a part of the screen changed: left, top, width and height.
type Area = (i32, i32, i32, i32);

/// One picture is read while the compositor fills the other.
struct Buffer {
    buffer: WlBuffer,
    memory: Mmap,
    /// What changed on the screen since this was filled. `None`: all of it.
    old: Option<Vec<Area>>,
}

struct Filming {
    shm: WlShm,
    way: Way,
    /// How the compositor turns its picture of the screen.
    turned: Transform,
    size: (u32, u32),
    stride: u32,
    format: Option<(Format, Order)>,
    buffers: Vec<Buffer>,
    /// The one that is being filled, and whether that was asked.
    filling: usize,
    newest: Option<usize>,
    changed: Vec<Area>,
    upside_down: bool,
    at: Option<Instant>,
    /// Told once.
    new: Option<Instant>,
    ended: Option<anyhow::Error>,
}

impl Eye {
    fn new(screen: &Screen, pointer: bool) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<Filming>(&connection)?;
        let handle = queue.handle();
        let outputs = wayland::outputs(&connection)?;
        let wayland::Output {
            output, transform, ..
        } = outputs
            .into_iter()
            .find(|output| output.screen.name == screen.name)
            .context("this screen is gone")?;
        let standard = globals.bind::<Sources, _, _>(&handle, 1..=1, ());
        let copies = globals.bind::<Copies, _, _>(&handle, 1..=1, ());
        let way = if let (Ok(sources), Ok(copies)) = (standard, copies) {
            let options = if pointer {
                Pointers::PaintCursors
            } else {
                Pointers::empty()
            };
            let source = sources.create_source(&output, &handle, ());
            Way::Standard(Some(copies.create_session(&source, options, &handle, ())))
        } else {
            // From this version on it waits until something changed.
            let copies: OldCopies = globals.bind(&handle, 2..=3, ())?;
            copies.capture_output(i32::from(pointer), &output, &handle, ());
            Way::Old {
                copies,
                output,
                pointer,
            }
        };
        let filming = Filming {
            shm: globals.bind(&handle, 1..=1, ())?,
            way,
            turned: transform,
            size: (0, 0),
            stride: 0,
            format: None,
            buffers: Vec::new(),
            filling: 0,
            newest: None,
            changed: Vec::new(),
            upside_down: false,
            at: None,
            new: None,
            ended: None,
        };
        let mut eye = Self { queue, filming };
        let end = Instant::now() + LONGEST_WAIT;
        while eye.filming.newest.is_none() {
            ensure!(Instant::now() < end, "the compositor sent no picture");
            eye.take_in(Duration::from_millis(20))?;
        }
        Ok(eye)
    }

    /// Takes in what the compositor said, and waits this long for it.
    fn take_in(&mut self, wait: Duration) -> Result<()> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        loop {
            self.queue.dispatch_pending(&mut self.filming)?;
            self.queue.flush()?;
            if let Some(error) = self.filming.ended.take() {
                return Err(error);
            }
            let Some(reading) = self.queue.prepare_read() else {
                continue;
            };
            let mut ready = [PollFd::from_borrowed_fd(
                reading.connection_fd(),
                PollFlags::IN,
            )];
            match poll(&mut ready, Some(&Timespec::try_from(wait)?)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(()),
                Ok(_) => {}
                Err(error) => return Err(error.into()),
            }
            match reading.read() {
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                read => {
                    read?;
                }
            }
            if !wait.is_zero() {
                self.queue.dispatch_pending(&mut self.filming)?;
                self.queue.flush()?;
                return Ok(());
            }
        }
    }
}

impl Film for Eye {
    fn look(&mut self) -> Result<Option<Instant>> {
        self.take_in(Duration::ZERO)?;
        Ok(self.filming.new.take())
    }

    fn read(&mut self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
        let filming = &self.filming;
        let newest = filming.newest.context("there is no picture yet")?;
        let (_, order) = filming.format.context("there is no picture yet")?;
        let memory = Memory {
            bytes: &filming.buffers[newest].memory,
            stride: filming.stride as usize,
            order,
        };
        if filming.turned == Transform::Normal && !filming.upside_down {
            return memory.copy(part, into, stride);
        }
        // A turned screen: dot by dot.
        let (width, height) = filming.size;
        let right = u32::try_from(part.x)? + part.width;
        let bottom = u32::try_from(part.y)? + part.height;
        let (across, down) = shown_size(filming.turned, filming.size);
        ensure!(right <= across && bottom <= down, "the part is outside the screen");
        for (y, row) in (part.y as u32..bottom).zip(into.chunks_mut(stride)) {
            for (x, dot) in (part.x as u32..right).zip(row.chunks_exact_mut(4)) {
                let (x, mut y) = sent(filming.turned, (width, height), (x, y));
                if filming.upside_down {
                    y = height - 1 - y;
                }
                let place = Place {
                    x: x as i32,
                    y: y as i32,
                    width: 1,
                    height: 1,
                };
                memory.copy(place, dot, 4)?;
            }
        }
        Ok(())
    }
}

fn on_its_side(turned: Transform) -> bool {
    matches!(
        turned,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    )
}

fn shown_size(turned: Transform, (width, height): (u32, u32)) -> (u32, u32) {
    if on_its_side(turned) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Where a dot of the screen is in the picture that the compositor sent, which has this size.
fn sent(turned: Transform, (width, height): (u32, u32), (x, y): (u32, u32)) -> (u32, u32) {
    let (right, bottom) = (width - 1, height - 1);
    match turned {
        Transform::_90 => (y, bottom - x),
        Transform::_180 => (right - x, bottom - y),
        Transform::_270 => (right - y, x),
        Transform::Flipped => (right - x, y),
        Transform::Flipped90 => (y, x),
        Transform::Flipped180 => (x, bottom - y),
        Transform::Flipped270 => (right - y, bottom - x),
        _ => (x, y),
    }
}

impl Filming {
    fn make_buffers(&mut self, handle: &QueueHandle<Self>) -> Result<()> {
        let (width, height) = self.size;
        let (format, _) = self.format.context("no known order of colours")?;
        let size = i32::try_from(u64::from(self.stride) * u64::from(height))?;
        ensure!(size > 0, "the screen has no size");
        for _ in 0..2 {
            let file = std::fs::File::from(memfd_create("sharecrab-film", MemfdFlags::CLOEXEC)?);
            file.set_len(size as u64)?;
            let pool = self.shm.create_pool(file.as_fd(), size, handle, ());
            let (across, down, stride) = (width as i32, height as i32, self.stride as i32);
            let buffer = pool.create_buffer(0, across, down, stride, format, handle, ());
            pool.destroy();
            // SAFETY: the file has no name, and it is read only while the
            // compositor does not write to it.
            let memory = unsafe { MmapOptions::new().map(&file)? };
            self.buffers.push(Buffer {
                buffer,
                memory,
                old: None,
            });
        }
        Ok(())
    }

    /// Asks for the next picture.
    fn ask(&mut self, handle: &QueueHandle<Self>) {
        self.filling = self.newest.map_or(0, |newest| 1 - newest);
        self.changed.clear();
        match &self.way {
            Way::Standard(None) => {}
            Way::Standard(Some(session)) => {
                let frame = session.create_frame(handle, ());
                let buffer = &mut self.buffers[self.filling];
                frame.attach_buffer(&buffer.buffer);
                let whole = vec![(0, 0, self.size.0 as i32, self.size.1 as i32)];
                for (x, y, width, height) in buffer.old.take().unwrap_or(whole) {
                    frame.damage_buffer(x, y, width, height);
                }
                frame.capture();
            }
            Way::Old {
                copies,
                output,
                pointer,
            } => {
                copies.capture_output(i32::from(*pointer), output, handle, ());
            }
        }
    }

    fn filled(&mut self, handle: &QueueHandle<Self>) {
        let done = self.filling;
        self.buffers[done].old = Some(Vec::new());
        // The other one lacks what changed now.
        if let Some(old) = &mut self.buffers[1 - done].old {
            old.append(&mut self.changed);
            if old.len() > 64 {
                self.buffers[1 - done].old = None;
            }
        }
        self.newest = Some(done);
        self.new = Some(self.at.take().unwrap_or_else(Instant::now));
        self.ask(handle);
    }

    fn shape(&mut self, size: (u32, u32), stride: Option<u32>, handle: &QueueHandle<Self>) {
        let made = (|| {
            let (_, order) = self.format.context("no known order of colours")?;
            let packed = size.0.checked_mul(order.bytes as u32);
            let stride = stride.or(packed).context("the screen is too large")?;
            if self.buffers.is_empty() {
                (self.size, self.stride) = (size, stride);
                return self.make_buffers(handle);
            }
            if (self.size, self.stride) != (size, stride) {
                bail!("the screen has another size now");
            }
            Ok(())
        })();
        if let Err(error) = made {
            self.ended = Some(error);
        }
    }
}

/// The time of the system's clock that never goes back, which `Instant` counts too.
fn moment(high: u32, low: u32, nanos: u32) -> Option<Instant> {
    let told = Duration::new(u64::from(high) << 32 | u64::from(low), nanos);
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let now = Duration::new(now.tv_sec.try_into().ok()?, now.tv_nsec.try_into().ok()?);
    let age = now.saturating_sub(told);
    // A time from another clock is of no use.
    (age < Duration::from_secs(1)).then(|| Instant::now() - age)
}

impl Dispatch<Session, ()> for Filming {
    fn event(
        filming: &mut Self,
        _: &Session,
        event: session::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            session::Event::BufferSize { width, height } => {
                if filming.buffers.is_empty() {
                    filming.size = (width, height);
                } else if filming.size != (width, height) {
                    filming.ended = Some(anyhow::anyhow!("the screen has another size now"));
                }
            }
            session::Event::ShmFormat { format } if filming.buffers.is_empty() => {
                filming.format = filming.format.or(copy::order(format));
            }
            session::Event::Done if filming.buffers.is_empty() => {
                filming.shape(filming.size, None, handle);
                if filming.ended.is_none() {
                    filming.ask(handle);
                }
            }
            session::Event::Stopped => {
                filming.ended = Some(anyhow::anyhow!("the screen is off or gone"));
            }
            _ => {}
        }
    }
}

impl Dispatch<Frame, ()> for Filming {
    fn event(
        filming: &mut Self,
        frame: &Frame,
        event: frame::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Transform {
                transform: WEnum::Value(turned),
            } => filming.turned = turned,
            frame::Event::Damage {
                x,
                y,
                width,
                height,
            } => filming.changed.push((x, y, width, height)),
            frame::Event::PresentationTime {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => filming.at = moment(tv_sec_hi, tv_sec_lo, tv_nsec),
            frame::Event::Ready => {
                frame.destroy();
                filming.filled(handle);
            }
            frame::Event::Failed { reason } => {
                frame.destroy();
                filming.ended = Some(anyhow::anyhow!("no picture of the screen: {reason:?}"));
            }
            _ => {}
        }
    }
}

impl Dispatch<OldFrame, ()> for Filming {
    fn event(
        filming: &mut Self,
        frame: &OldFrame,
        event: old_frame::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            old_frame::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                filming.format = filming.format.or(copy::order(format));
                filming.shape((width, height), Some(stride), handle);
                if filming.ended.is_none() {
                    let buffer = &filming.buffers[filming.filling].buffer;
                    if filming.newest.is_none() {
                        frame.copy(buffer);
                    } else {
                        frame.copy_with_damage(buffer);
                    }
                }
            }
            old_frame::Event::Flags {
                flags: WEnum::Value(flags),
            } => filming.upside_down = flags.contains(old_frame::Flags::YInvert),
            old_frame::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                frame.destroy();
                filming.at = moment(tv_sec_hi, tv_sec_lo, tv_nsec);
                filming.filled(handle);
            }
            old_frame::Event::Failed => {
                frame.destroy();
                filming.ended = Some(anyhow::anyhow!("the screen is off or gone"));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Filming {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Filming: ignore WlShm);
delegate_noop!(Filming: ignore WlBuffer);
delegate_noop!(Filming: WlShmPool);
delegate_noop!(Filming: Source);
delegate_noop!(Filming: Sources);
delegate_noop!(Filming: Copies);
delegate_noop!(Filming: OldCopies);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_screen_is_read_upright() {
        // The same cases as in `copy`: a screen that shows 1 2 over 3 4 over 5 6.
        let cases = [
            (Transform::Normal, 2, [1, 2, 3, 4, 5, 6]),
            (Transform::_90, 3, [2, 4, 6, 1, 3, 5]),
            (Transform::_180, 2, [6, 5, 4, 3, 2, 1]),
            (Transform::_270, 3, [5, 3, 1, 6, 4, 2]),
            (Transform::Flipped, 2, [2, 1, 4, 3, 6, 5]),
            (Transform::Flipped90, 3, [1, 3, 5, 2, 4, 6]),
            (Transform::Flipped180, 2, [5, 6, 3, 4, 1, 2]),
            (Transform::Flipped270, 3, [6, 4, 2, 5, 3, 1]),
        ];
        for (turned, width, dots) in cases {
            let size = (width, 6 / width);
            assert_eq!(shown_size(turned, size), (2, 3));
            let seen: Vec<_> = (0..6)
                .map(|n| sent(turned, size, (n % 2, n / 2)))
                .map(|(x, y)| dots[(y * width + x) as usize])
                .collect();
            assert_eq!(seen, [1, 2, 3, 4, 5, 6], "{turned:?}");
        }
    }
}
