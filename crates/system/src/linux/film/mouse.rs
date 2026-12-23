//! The mouse pointer on Sway and its relatives, apart from the pictures. The compositor stops telling
//! its place once a film has the pointer in its pictures, so this brings the pointer's picture as well.

use std::{os::fd::AsFd, time::Instant};

use anyhow::{Context, Result, ensure};
use memmap2::{Mmap, MmapOptions};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::Transform,
        wl_pointer::WlPointer,
        wl_registry,
        wl_seat::WlSeat,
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
        ext_image_copy_capture_cursor_session_v1::{
            self as cursor, ExtImageCopyCaptureCursorSessionV1 as Cursor,
        },
        ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1 as Frame},
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1 as Copies,
        ext_image_copy_capture_session_v1::{
            self as session, ExtImageCopyCaptureSessionV1 as Session,
        },
    },
};

use super::{
    copy::{sent, shown_size},
    x11,
};
use crate::{Place, Screen, system::wayland};

pub struct Mouse {
    queue: EventQueue<Told>,
    told: Told,
}

struct Told {
    shm: WlShm,
    session: Session,
    /// Whether it is on this screen, and where it was last.
    here: bool,
    at: Option<(i32, i32)>,
    /// The dot of the next picture that points.
    tip: (i32, i32),
    /// How the compositor turns its picture, on a screen that is turned.
    turned: Transform,
    size: (u32, u32),
    buffer: Option<Buffer>,
    /// The compositor fills the buffer when the pointer looks different.
    asked: bool,
    look: Option<Look>,
    /// Something changed since the last time that this was asked.
    new: bool,
}

struct Buffer {
    buffer: WlBuffer,
    memory: Mmap,
    size: (u32, u32),
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// Blue first, and already multiplied with the cover.
struct Look {
    dots: Vec<u32>,
    across: usize,
    tip: (i32, i32),
}

impl Mouse {
    pub fn new(screen: &Screen) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<Told>(&connection)?;
        let handle = queue.handle();
        let output = wayland::outputs(&connection)?
            .into_iter()
            .find(|output| output.screen.name == screen.name)
            .context("this screen is gone")?;
        let sources: Sources = globals.bind(&handle, 1..=1, ())?;
        let copies: Copies = globals.bind(&handle, 1..=1, ())?;
        let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
        let source = sources.create_source(&output.output, &handle, ());
        let pointer = seat.get_pointer(&handle, ());
        let cursor = copies.create_pointer_cursor_session(&source, &pointer, &handle, ());
        let told = Told {
            shm: globals.bind(&handle, 1..=1, ())?,
            session: cursor.get_capture_session(&handle, ()),
            here: false,
            at: None,
            tip: (0, 0),
            turned: Transform::Normal,
            size: (0, 0),
            buffer: None,
            asked: false,
            look: None,
            new: false,
        };
        Ok(Self { queue, told })
    }

    /// Takes in what the compositor said. Whether the pointer moved or looks different now.
    pub fn look(&mut self) -> Result<bool> {
        while wayland::wait(&mut self.queue, &mut self.told, Instant::now())? {}
        Ok(std::mem::take(&mut self.told.new))
    }

    /// In the screen's own pixels. `None` if it is not on this screen.
    pub fn at(&self) -> Option<(i32, i32)> {
        self.told.at.filter(|_| self.told.here)
    }

    /// Draws the pointer into the picture of this `part` of the screen, blue first.
    pub fn draw(&self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
        let (Some(at), Some(look)) = (self.at(), &self.told.look) else {
            return Ok(());
        };
        let size = (look.across, part.width as i32, part.height as i32);
        let corner = (at.0 - look.tip.0 - part.x, at.1 - look.tip.1 - part.y);
        x11::draw(&look.dots, size, corner, into, stride).context("the pointer")
    }
}

impl Look {
    /// The picture is turned like the screen, but its `tip` is told for the upright one.
    fn upright(bytes: &[u8], size: (u32, u32), turned: Transform, tip: (i32, i32)) -> Self {
        let sent_dots = bytes.as_chunks::<4>().0;
        let (across, down) = shown_size(turned, size);
        let mut dots = Vec::with_capacity(sent_dots.len());
        for y in 0..down {
            for x in 0..across {
                let from = sent(turned, size, (x, y));
                let dot = sent_dots[(from.1 * size.0 + from.0) as usize];
                dots.push(u32::from_le_bytes(dot));
            }
        }
        Self {
            dots,
            across: across as usize,
            tip,
        }
    }
}

impl Told {
    fn ask(&mut self, handle: &QueueHandle<Self>) {
        if self.asked || self.size.0 == 0 || self.size.1 == 0 {
            return;
        }
        if self.buffer.as_ref().is_none_or(|buffer| buffer.size != self.size) {
            self.buffer = Buffer::new(&self.shm, self.size, handle)
                .inspect_err(|error| log::info!("no picture of the pointer: {error:#}"))
                .ok();
        }
        let Some(buffer) = &self.buffer else { return };
        let frame = self.session.create_frame(handle, ());
        frame.attach_buffer(&buffer.buffer);
        frame.damage_buffer(0, 0, self.size.0 as i32, self.size.1 as i32);
        frame.capture();
        self.asked = true;
    }
}

impl Buffer {
    fn new(shm: &WlShm, size: (u32, u32), handle: &QueueHandle<Told>) -> Result<Self> {
        ensure!(size.0 <= 1024 && size.1 <= 1024, "a pointer of {size:?}");
        let (across, down) = (size.0 as i32, size.1 as i32);
        let length = across * 4 * down;
        let file = std::fs::File::from(memfd_create("sharecrab-pointer", MemfdFlags::CLOEXEC)?);
        file.set_len(length as u64)?;
        let pool = shm.create_pool(file.as_fd(), length, handle, ());
        // (Each compositor knows this format.)
        let buffer = pool.create_buffer(0, across, down, across * 4, Format::Argb8888, handle, ());
        pool.destroy();
        // SAFETY: the file has no name, and it is read only while the compositor does not write to it.
        let memory = unsafe { MmapOptions::new().map(&file)? };
        Ok(Self { buffer, memory, size })
    }
}

impl Dispatch<Cursor, ()> for Told {
    fn event(
        told: &mut Self,
        _: &Cursor,
        event: cursor::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            cursor::Event::Enter => told.here = true,
            cursor::Event::Leave => told.here = false,
            cursor::Event::Position { x, y } => told.at = Some((x, y)),
            // It counts from the next picture on, and goes on for as long as there is none.
            cursor::Event::Hotspot { x, y } => {
                told.tip = (x, y);
                return;
            }
            _ => return,
        }
        told.new = true;
    }
}

impl Dispatch<Session, ()> for Told {
    fn event(
        told: &mut Self,
        _: &Session,
        event: session::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            session::Event::BufferSize { width, height } => told.size = (width, height),
            session::Event::Done => told.ask(handle),
            _ => {}
        }
    }
}

impl Dispatch<Frame, ()> for Told {
    fn event(
        told: &mut Self,
        frame: &Frame,
        event: frame::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Transform {
                transform: WEnum::Value(turned),
            } => told.turned = turned,
            frame::Event::Ready => {
                frame.destroy();
                told.asked = false;
                if let Some(Buffer { memory, size, .. }) = &told.buffer {
                    told.look = Some(Look::upright(memory, *size, told.turned, told.tip));
                    told.new = true;
                }
                told.ask(handle);
            }
            frame::Event::Failed { reason } => {
                frame.destroy();
                told.asked = false;
                // It has another size now, which was or will be told.
                let size = told.buffer.as_ref().map(|buffer| buffer.size);
                if matches!(reason, WEnum::Value(frame::FailureReason::BufferConstraints))
                    && size != Some(told.size)
                {
                    told.ask(handle);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Told {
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

delegate_noop!(Told: ignore WlShm);
delegate_noop!(Told: ignore WlBuffer);
delegate_noop!(Told: ignore WlPointer);
delegate_noop!(Told: ignore WlSeat);
delegate_noop!(Told: WlShmPool);
delegate_noop!(Told: Source);
delegate_noop!(Told: Sources);
delegate_noop!(Told: Copies);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_pointer_is_made_upright() {
        // It shows 1 2 over 3 4 over 5 6.
        let cases = [
            (Transform::Normal, 2, [1, 2, 3, 4, 5, 6]),
            (Transform::_90, 3, [2, 4, 6, 1, 3, 5]),
            (Transform::_270, 3, [5, 3, 1, 6, 4, 2]),
        ];
        for (turned, width, dots) in cases {
            let bytes: Vec<u8> = dots.into_iter().flat_map(u32::to_le_bytes).collect();
            let look = Look::upright(&bytes, (width, 6 / width), turned, (1, 0));
            assert_eq!((look.dots, look.across, look.tip), (vec![1, 2, 3, 4, 5, 6], 2, (1, 0)));
        }
    }
}
