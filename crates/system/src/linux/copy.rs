//! Pictures straight from the compositor, on the desktops that hand out copies
//! of their screens: Sway and its relatives. Their portal packs each picture
//! into a PNG file first, which takes seconds, and draws all screens at one scale.
//!
//! There are two protocols for this. The standard one goes first. The older one
//! is for compositors from before it.

use std::{
    fs::File,
    io::ErrorKind,
    os::fd::AsFd,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use image::{RgbaImage, imageops};
use memmap2::Mmap;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, memfd_create},
    io::Errno,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::Transform,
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
            ExtImageCopyCaptureManagerV1 as Copies, Options as Pointer,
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

use super::{
    pixels::{self, Order},
    wayland::{self, Output},
};
use crate::Picture;

/// A screen is copied when the compositor draws it next, which is at once. One
/// that sleeps is not drawn.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

/// Whether the compositor hands out copies.
pub fn can() -> bool {
    matches!(Asked::new(), Ok(Some(_)))
}

/// `None` if the compositor hands out no copies. A screen that sleeps is left out.
pub fn picture() -> Result<Option<Vec<Picture>>> {
    let Some(Asked {
        connection,
        mut queue,
        shm,
        way,
    }) = Asked::new()?
    else {
        return Ok(None);
    };
    let handle = queue.handle();
    let outputs = wayland::outputs(&connection)?;
    let mut taking = Taking {
        shm,
        copies: outputs.iter().map(|_| Copy::default()).collect(),
    };
    // All at once, so that they show the same moment.
    for (index, Output { output, .. }) in outputs.iter().enumerate() {
        match &way {
            Way::Standard(sources, copies) => {
                let source = sources.create_source(output, &handle, ());
                copies.create_session(&source, Pointer::empty(), &handle, index);
            }
            Way::Old(copies) => {
                copies.capture_output(0, output, &handle, index);
            }
        }
    }
    let end = Instant::now() + LONGEST_WAIT;
    while taking.copies.iter().any(|copy| copy.end.is_none()) && wait(&mut queue, &mut taking, end)?
    {
    }
    // The connection takes everything with it that was made on it.
    let mut pictures = Vec::new();
    for (
        Output {
            screen, transform, ..
        },
        copy,
    ) in outputs.into_iter().zip(taking.copies)
    {
        match copy.end {
            Some(End::Ready) => pictures.push(Picture {
                image: copy.image(transform)?,
                screen,
            }),
            Some(End::Broken(error)) => return Err(error),
            Some(End::Refused) | None => {
                log::warn!("the compositor sent no copy of the screen {}", screen.name);
            }
        }
    }
    ensure!(!pictures.is_empty(), "the compositor sent no picture");
    Ok(Some(pictures))
}

enum Way {
    Standard(Sources, Copies),
    Old(OldCopies),
}

struct Asked {
    connection: Connection,
    queue: EventQueue<Taking>,
    shm: WlShm,
    way: Way,
}

impl Asked {
    /// `None` where the compositor has neither protocol.
    fn new() -> Result<Option<Self>> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<Taking>(&connection)?;
        let handle = queue.handle();
        let standard = globals
            .bind(&handle, 1..=1, ())
            .and_then(|sources| Ok(Way::Standard(sources, globals.bind(&handle, 1..=1, ())?)));
        let Ok(way) = standard.or_else(|_| globals.bind(&handle, 1..=1, ()).map(Way::Old)) else {
            return Ok(None);
        };
        Ok(Some(Self {
            way,
            shm: globals.bind(&handle, 1..=1, ())?,
            connection,
            queue,
        }))
    }
}

/// Takes in what the compositor says next. `false` when the time is over.
fn wait(queue: &mut EventQueue<Taking>, taking: &mut Taking, end: Instant) -> Result<bool> {
    if queue.dispatch_pending(taking)? > 0 {
        return Ok(true);
    }
    queue.flush()?;
    let Some(reading) = queue.prepare_read() else {
        return Ok(true);
    };
    let left = end.saturating_duration_since(Instant::now());
    let left = Timespec::try_from(left)?;
    let mut ready = [PollFd::from_borrowed_fd(
        reading.connection_fd(),
        PollFlags::IN,
    )];
    match poll(&mut ready, Some(&left)) {
        Ok(0) => return Ok(false),
        Ok(_) => match reading.read() {
            // Only a part of a message was there.
            Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => {}
            read => {
                read?;
            }
        },
        Err(Errno::INTR) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(true)
}

struct Taking {
    shm: WlShm,
    copies: Vec<Copy>,
}

/// The copy of one screen while it is made.
#[derive(Default)]
struct Copy {
    size: (u32, u32),
    format: Option<(Format, Order)>,
    memory: Option<Memory>,
    /// How the compositor says that the picture is turned. Only the standard
    /// protocol says it, the older one follows the screen.
    turned: Option<Transform>,
    upside_down: bool,
    end: Option<End>,
}

enum End {
    Ready,
    /// The compositor does not copy this screen, for example because it is off.
    Refused,
    /// We cannot use what the compositor offers.
    Broken(anyhow::Error),
}

struct Memory {
    file: File,
    stride: u32,
}

impl Copy {
    /// Memory that the compositor writes to. `None` ends this copy.
    fn buffer(
        &mut self,
        shm: &WlShm,
        stride: Option<u32>,
        handle: &QueueHandle<Taking>,
    ) -> Option<WlBuffer> {
        let made = (|| -> Result<_> {
            let (width, height) = self.size;
            let (format, order) = self.format.context("no known order of colours")?;
            let packed = width.checked_mul(order.bytes as u32);
            let stride = stride.or(packed).context("the screen is too large")?;
            let size = i32::try_from(u64::from(stride) * u64::from(height))?;
            ensure!(size > 0, "the screen has no size");
            let file = File::from(memfd_create("sharecrab-picture", MemfdFlags::CLOEXEC)?);
            file.set_len(size as u64)?;
            let pool = shm.create_pool(file.as_fd(), size, handle, ());
            let (across, down) = (width as i32, height as i32);
            let buffer = pool.create_buffer(0, across, down, stride as i32, format, handle, ());
            pool.destroy();
            self.memory = Some(Memory { file, stride });
            Ok(buffer)
        })();
        made.map_err(|error| self.end = Some(End::Broken(error)))
            .ok()
    }

    fn image(self, screen: Transform) -> Result<RgbaImage> {
        let (_, order) = self.format.context("no copy of a screen")?;
        let Memory { file, stride } = self.memory.context("no copy of a screen")?;
        // SAFETY: the file has no name and the compositor has finished with it.
        let memory = unsafe { Mmap::map(&file)? };
        let mut image = pixels::picture(&memory, stride as usize, self.size, order)
            .context("the copy of a screen is damaged")?;
        if self.upside_down {
            imageops::flip_vertical_in_place(&mut image);
        }
        Ok(upright(image, self.turned.unwrap_or(screen)))
    }
}

/// Undoes the turn that a compositor makes for a turned screen.
fn upright(mut image: RgbaImage, turned: Transform) -> RgbaImage {
    if matches!(
        turned,
        Transform::Flipped | Transform::Flipped90 | Transform::Flipped180 | Transform::Flipped270
    ) {
        imageops::flip_horizontal_in_place(&mut image);
    }
    match turned {
        Transform::_90 | Transform::Flipped270 => imageops::rotate90(&image),
        Transform::_180 | Transform::Flipped180 => imageops::rotate180(&image),
        Transform::_270 | Transform::Flipped90 => imageops::rotate270(&image),
        _ => image,
    }
}

/// The order of colours in a format of Wayland.
fn order(format: WEnum<Format>) -> Option<(Format, Order)> {
    let format = format.into_result().ok()?;
    let order = match format {
        Format::Xrgb8888 | Format::Argb8888 => Order::BLUE_FIRST,
        Format::Xbgr8888 | Format::Abgr8888 => Order::RED_FIRST,
        Format::Xrgb2101010 | Format::Argb2101010 => Order::BLUE_FIRST_10_BITS,
        Format::Xbgr2101010 | Format::Abgr2101010 => Order::RED_FIRST_10_BITS,
        Format::Rgb888 => Order::BLUE_FIRST_NARROW,
        Format::Bgr888 => Order::RED_FIRST_NARROW,
        _ => return None,
    };
    Some((format, order))
}

impl Dispatch<Session, usize> for Taking {
    fn event(
        taking: &mut Self,
        session: &Session,
        event: session::Event,
        index: &usize,
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let copy = &mut taking.copies[*index];
        match event {
            // These come again when the screen changes, and one picture is enough.
            _ if copy.memory.is_some() || copy.end.is_some() => {
                if matches!(event, session::Event::Stopped) && copy.end.is_none() {
                    copy.end = Some(End::Refused);
                }
            }
            session::Event::BufferSize { width, height } => copy.size = (width, height),
            // The first one that we know. They come in the compositor's order.
            session::Event::ShmFormat { format } => copy.format = copy.format.or(order(format)),
            session::Event::Done => {
                if let Some(buffer) = copy.buffer(&taking.shm, None, handle) {
                    let frame = session.create_frame(handle, *index);
                    frame.attach_buffer(&buffer);
                    frame.damage_buffer(0, 0, copy.size.0 as i32, copy.size.1 as i32);
                    frame.capture();
                }
            }
            session::Event::Stopped => copy.end = Some(End::Refused),
            _ => {}
        }
    }
}

impl Dispatch<Frame, usize> for Taking {
    fn event(
        taking: &mut Self,
        _: &Frame,
        event: frame::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let copy = &mut taking.copies[*index];
        match event {
            frame::Event::Transform { transform } => copy.turned = transform.into_result().ok(),
            frame::Event::Ready => copy.end = Some(End::Ready),
            frame::Event::Failed { .. } => copy.end = Some(End::Refused),
            _ => {}
        }
    }
}

impl Dispatch<OldFrame, usize> for Taking {
    fn event(
        taking: &mut Self,
        frame: &OldFrame,
        event: old_frame::Event,
        index: &usize,
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        let copy = &mut taking.copies[*index];
        match event {
            old_frame::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                (copy.size, copy.format) = ((width, height), order(format));
                if let Some(buffer) = copy.buffer(&taking.shm, Some(stride), handle) {
                    frame.copy(&buffer);
                }
            }
            old_frame::Event::Flags {
                flags: WEnum::Value(flags),
            } => copy.upside_down = flags.contains(old_frame::Flags::YInvert),
            old_frame::Event::Ready { .. } => copy.end = Some(End::Ready),
            old_frame::Event::Failed => copy.end = Some(End::Refused),
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Taking {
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

delegate_noop!(Taking: ignore WlShm);
delegate_noop!(Taking: ignore WlBuffer);
delegate_noop!(Taking: WlShmPool);
delegate_noop!(Taking: Source);
delegate_noop!(Taking: Sources);
delegate_noop!(Taking: Copies);
delegate_noop!(Taking: OldCopies);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_screen_comes_out_upright() {
        // The compositor's picture of a screen that shows 1 2 over 3 4 over 5 6.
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
            let sent = RgbaImage::from_fn(width, 6 / width, |x, y| {
                image::Rgba([dots[(y * width + x) as usize]; 4])
            });
            let seen = upright(sent, turned);
            let seen: Vec<_> = seen.pixels().map(|dot| dot.0[0]).collect();
            assert_eq!(seen, [1, 2, 3, 4, 5, 6], "{turned:?}");
        }
    }
}
