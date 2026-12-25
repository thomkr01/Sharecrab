//! Where the pointer is on a Wayland desktop that lets programs copy the pointer apart from the
//! screen, as Sway does. It tells the place with it.

use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_pointer::WlPointer, wl_registry, wl_seat::WlSeat},
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as Sources,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1::{
            self as session, ExtImageCopyCaptureCursorSessionV1 as Session,
        },
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1 as Copies,
    },
};

use super::wayland;
use crate::Screen;

/// The compositor tells the place at once.
const LONGEST_WAIT: Duration = Duration::from_millis(300);

pub fn can() -> bool {
    wayland::has(&[Sources::interface().name, Copies::interface().name])
}

/// In the desktop's units.
pub fn place() -> Result<(i32, i32)> {
    let mut watching = Watching::new()?;
    let end = Instant::now() + LONGEST_WAIT;
    while watching.at().is_none() {
        if !wayland::wait(&mut watching.queue, &mut watching.told, end)? {
            bail!("the desktop does not tell where the pointer is");
        }
    }
    watching.at().context("no screen has the pointer")
}

/// Tells each new place of the pointer, until `stopped` has something to say or `moved` fails.
pub fn follow(stopped: &UnixStream, mut moved: impl FnMut((i32, i32)) -> Result<()>) -> Result<()> {
    let mut watching = Watching::new()?;
    let mut before = None;
    loop {
        // (Off the screens, the last place stays.)
        let now = watching.at().or(before);
        if now != before {
            before = now;
            now.map(&mut moved).transpose()?;
        }
        if !wayland::wait_until(&mut watching.queue, &mut watching.told, stopped)? {
            return Ok(());
        }
    }
}

struct Watching {
    queue: EventQueue<Told>,
    told: Told,
    screens: Vec<Screen>,
}

/// The screen with the pointer, and the pixel of each screen where it was last. (Sway also tells that
/// of a screen that it left.)
#[derive(Default)]
struct Told {
    on: Option<usize>,
    at: HashMap<usize, (i32, i32)>,
}

impl Told {
    fn hear(&mut self, index: usize, event: session::Event) {
        match event {
            session::Event::Enter => self.on = Some(index),
            session::Event::Leave if self.on == Some(index) => self.on = None,
            session::Event::Position { x, y } => _ = self.at.insert(index, (x, y)),
            _ => {}
        }
    }

    fn at(&self) -> Option<(usize, i32, i32)> {
        let on = self.on?;
        self.at.get(&on).map(|&(x, y)| (on, x, y))
    }
}

impl Watching {
    fn new() -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, queue) = registry_queue_init::<Told>(&connection)?;
        let handle = queue.handle();
        let sources: Sources = globals.bind(&handle, 1..=1, ())?;
        let copies: Copies = globals.bind(&handle, 1..=1, ())?;
        let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
        let pointer = seat.get_pointer(&handle, ());
        let outputs = wayland::outputs(&connection)?;
        for (index, output) in outputs.iter().enumerate() {
            let source = sources.create_source(&output.output, &handle, ());
            copies.create_pointer_cursor_session(&source, &pointer, &handle, index);
        }
        queue.flush()?;
        Ok(Self {
            queue,
            told: Told::default(),
            screens: outputs.into_iter().map(|output| output.screen).collect(),
        })
    }

    fn at(&self) -> Option<(i32, i32)> {
        let (index, x, y) = self.told.at()?;
        let screen = &self.screens[index];
        let units = |pixel: i32| (f64::from(pixel) / screen.scale()).floor() as i32;
        Some((screen.place.x + units(x), screen.place.y + units(y)))
    }
}

impl Dispatch<Session, usize> for Told {
    fn event(
        told: &mut Self,
        _: &Session,
        event: session::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        told.hear(*index, event);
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

delegate_noop!(Told: ignore WlPointer);
delegate_noop!(Told: ignore WlSeat);
delegate_noop!(Told: Sources);
delegate_noop!(Told: Source);
delegate_noop!(Told: Copies);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_on_a_screen_that_it_left_does_not_count() {
        let mut told = Told::default();
        told.hear(0, session::Event::Enter);
        told.hear(0, session::Event::Position { x: 320, y: 310 });
        told.hear(1, session::Event::Position { x: 580, y: 400 });
        assert_eq!(told.at(), Some((0, 320, 310)));
        told.hear(0, session::Event::Leave);
        assert_eq!(told.at(), None);
        told.hear(1, session::Event::Enter);
        assert_eq!(told.at(), Some((1, 580, 400)));
    }
}
