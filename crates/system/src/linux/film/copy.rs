//! Sway and its relatives: the compositor copies each new picture of a screen
//! into memory of ours, when it draws one.

use std::{
    collections::HashMap,
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use memmap2::{Mmap, MmapOptions};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop, event_created_child,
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
    foreign_toplevel_list::v1::client::{
        ext_foreign_toplevel_handle_v1::{self as window, ExtForeignToplevelHandleV1 as Window},
        ext_foreign_toplevel_list_v1::{
            self as window_list, ExtForeignToplevelListV1 as WindowList,
        },
    },
    image_capture_source::v1::client::{
        ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1 as WindowSources,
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

use super::{Film, Memory, Order, Pointer, Reads, mouse::Mouse, window::Changing};
use crate::{
    Place, Screen,
    system::{copy, cursor, wayland},
};

/// The first picture comes at once.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

pub fn can() -> bool {
    copy::can()
}

pub fn open(screens: &[Screen], pointer: Pointer) -> Result<Vec<Box<dyn Film>>> {
    // Some do not tell, such as those whose graphics driver can't show the pointer by itself.
    let told = pointer.told && {
        let place = cursor::place();
        place
            .inspect_err(|error| log::info!("no place of the pointer: {error:#}"))
            .is_ok()
    };
    let pointer = Pointer { told, ..pointer };
    let open =
        |screen: &Screen| -> Result<Box<dyn Film>> { Ok(Box::new(Eye::new(screen, pointer)?)) };
    screens.iter().map(open).collect()
}

fn painted(pointer: bool) -> Pointers {
    if pointer {
        Pointers::PaintCursors
    } else {
        Pointers::empty()
    }
}

pub struct Eye {
    queue: EventQueue<Filming>,
    filming: Filming,
    /// The pointer, if its place is wanted. Whether it is drawn into the pictures here.
    mouse: Option<Mouse>,
    draws: bool,
    scale: f64,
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
    fn new(screen: &Screen, pointer: Pointer) -> Result<Self> {
        let mouse = pointer.told.then(|| Mouse::new(screen)).transpose()?;
        let draws = pointer.drawn && mouse.is_some();
        let pointer = pointer.drawn && !draws;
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
            let source = sources.create_source(&output, &handle, ());
            Way::Standard(Some(copies.create_session(
                &source,
                painted(pointer),
                &handle,
                (),
            )))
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
        let shm = globals.bind(&handle, 1..=1, ())?;
        Ok(Self {
            mouse,
            draws,
            scale: screen.scale(),
            ..Self::open(queue, shm, way, transform)?
        })
    }

    /// The film of one window, whatever lies over it. `id` is the name that the compositor gives it.
    pub fn of_window(id: &str, pointer: bool) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Windows>(&connection)?;
        let list: WindowList = globals.bind(&queue.handle(), 1..=1, ())?;
        let mut windows = Windows::default();
        // Once for the windows, once for their names.
        queue.roundtrip(&mut windows)?;
        queue.roundtrip(&mut windows)?;
        // No news of other windows after this: nobody would read them.
        list.stop();
        queue.roundtrip(&mut windows)?;
        list.destroy();
        let window = windows.0.remove(id);
        windows.0.values().for_each(Window::destroy);
        let window = window.context("this window is gone")?;
        let queue = connection.new_event_queue::<Filming>();
        let handle = queue.handle();
        let sources: WindowSources = globals.bind(&handle, 1..=1, ())?;
        let copies: Copies = globals.bind(&handle, 1..=1, ())?;
        let source = sources.create_source(&window, &handle, ());
        window.destroy();
        let session = copies.create_session(&source, painted(pointer), &handle, ());
        let shm = globals.bind(&handle, 1..=1, ())?;
        Self::open(queue, shm, Way::Standard(Some(session)), Transform::Normal)
    }

    /// Whether the compositor gives films of single windows.
    pub fn sees_windows() -> bool {
        wayland::has(&[
            WindowList::interface().name,
            WindowSources::interface().name,
            Copies::interface().name,
        ])
    }

    fn open(queue: EventQueue<Filming>, shm: WlShm, way: Way, turned: Transform) -> Result<Self> {
        let filming = Filming {
            shm,
            way,
            turned,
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
        let mut eye = Self {
            queue,
            filming,
            mouse: None,
            draws: false,
            scale: 1.,
        };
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

impl Changing for Eye {
    fn size(&self) -> (u32, u32) {
        self.filming.size
    }
}

impl AsFd for Eye {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.queue.as_fd()
    }
}

/// The windows by the names that the compositor gives them.
#[derive(Default)]
struct Windows(HashMap<String, Window>);

impl Dispatch<WindowList, ()> for Windows {
    fn event(
        _: &mut Self,
        _: &WindowList,
        _: window_list::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Windows, WindowList, [
        window_list::EVT_TOPLEVEL_OPCODE => (Window, ()),
    ]);
}

impl Dispatch<Window, ()> for Windows {
    fn event(
        windows: &mut Self,
        window: &Window,
        event: window::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let window::Event::Identifier { identifier } = event {
            windows.0.insert(identifier, window.clone());
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Windows {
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

impl Film for Eye {
    fn look(&mut self) -> Result<Option<Instant>> {
        self.take_in(Duration::ZERO)?;
        let new = self.filming.new.take();
        let moved = self.mouse.as_mut().map(Mouse::look).transpose()?;
        Ok(new.or((self.draws && moved == Some(true)).then(Instant::now)))
    }

    fn hold(&mut self, _: Place, then: Reads) -> Result<()> {
        // The compositor fills the other buffer meanwhile.
        then(&|part, into, stride| {
            self.filming.read(part, into, stride)?;
            match &self.mouse {
                Some(mouse) if self.draws => mouse.draw(part, into, stride),
                _ => Ok(()),
            }
        })
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        // (Its picture can be on this screen while its tip is not.)
        let (across, down) = shown_size(self.filming.turned, self.filming.size);
        let on = |at: &(i32, i32)| {
            (0..across as i32).contains(&at.0) && (0..down as i32).contains(&at.1)
        };
        Some((self.mouse.as_ref()?.at().filter(on)?, false))
    }

    fn scale(&self) -> f64 {
        self.scale
    }
}

impl Filming {
    fn read(&self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
        let filming = self;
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
        let (width, height) = filming.size;
        let right = u32::try_from(part.x)? + part.width;
        let bottom = u32::try_from(part.y)? + part.height;
        let (across, down) = shown_size(filming.turned, filming.size);
        ensure!(
            right <= across && bottom <= down,
            "the part is outside the screen"
        );
        // Where a dot of the screen lies in the memory.
        memory.turned(part, into, stride, |x, y| {
            let (x, y) = sent(filming.turned, (width, height), (x, y));
            (x, if filming.upside_down { height - 1 - y } else { y })
        })
    }
}

fn on_its_side(turned: Transform) -> bool {
    matches!(
        turned,
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
    )
}

pub(super) fn shown_size(turned: Transform, (width, height): (u32, u32)) -> (u32, u32) {
    if on_its_side(turned) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Where a dot of the screen is in the picture that the compositor sent, which has this size.
pub(super) fn sent(
    turned: Transform,
    (width, height): (u32, u32),
    (x, y): (u32, u32),
) -> (u32, u32) {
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
delegate_noop!(Filming: WindowSources);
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

    /// Each part of a turned picture is what is there dot by dot, whatever the colours look like in memory.
    #[test]
    fn a_turned_picture_is_read_in_blocks() {
        let (size, turns) = ((70u32, 45u32), [
            Transform::_90,
            Transform::_180,
            Transform::_270,
            Transform::Flipped,
            Transform::Flipped90,
            Transform::Flipped180,
            Transform::Flipped270,
        ]);
        for order in [Order::BLUE_FIRST, Order::RED_FIRST, Order::RED_FIRST_10_BITS, Order::BLUE_FIRST_NARROW] {
            let stride = size.0 as usize * order.bytes + 12;
            let bytes: Vec<u8> = (0..stride * size.1 as usize).map(|n| (n * 7919 >> 3) as u8).collect();
            let memory = Memory { bytes: &bytes, stride, order };
            for turned in turns {
                let (wide, high) = shown_size(turned, size);
                for (x, y, width, height) in [(0, 0, wide, high), (3, 5, 33, 37), (wide - 1, high - 1, 1, 1), (2, 0, 1, high)] {
                    let part = Place { x: x as i32, y: y as i32, width, height };
                    let row = width as usize * 4 + 8;
                    let mut into = vec![9; row * height as usize - 8];
                    memory.turned(part, &mut into, row, |x, y| sent(turned, size, (x, y))).unwrap();
                    for (n, line) in into.chunks(row).enumerate() {
                        for (m, dot) in line[..width as usize * 4].chunks(4).enumerate() {
                            let (x, y) = sent(turned, size, (x + m as u32, y + n as u32));
                            let mut one = [0; 4];
                            memory.copy(Place { x: x as i32, y: y as i32, width: 1, height: 1 }, &mut one, 4).unwrap();
                            assert_eq!(dot, one, "{turned:?} {order:?} {m} {n}");
                        }
                        assert!(line[width as usize * 4..].iter().all(|b| *b == 9));
                    }
                    let short = into.len() - 1;
                    assert!(memory.turned(part, &mut into[..short], row, |x, y| sent(turned, size, (x, y))).is_err());
                }
            }
        }
    }
}
