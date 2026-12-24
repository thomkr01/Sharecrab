//! Where the screens are on a Wayland desktop. A program may always ask that.

use std::{io::ErrorKind, os::unix::net::UnixStream, time::Instant};

use anyhow::{Context, Result};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::{ReadEventsGuard, WaylandError},
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_plasma::output_order::v1::client::kde_output_order_v1::{
    self as kde_order, KdeOutputOrderV1,
};

use crate::{Place, Screen};

/// A screen, and what the compositor knows it by.
pub struct Output {
    pub screen: Screen,
    pub output: wl_output::WlOutput,
    pub transform: wl_output::Transform,
}

pub fn screens() -> Result<Vec<Screen>> {
    let outputs = outputs(&Connection::connect_to_env()?)?;
    Ok(outputs.into_iter().map(|output| output.screen).collect())
}

/// The names of the screens on KDE, the main one first. Empty on other desktops.
pub fn order() -> Result<Vec<String>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Order>(&connection)?;
    let mut order = Order::default();
    let asked = globals.bind::<KdeOutputOrderV1, _, _>(&queue.handle(), 1..=1, ());
    if asked.is_ok() {
        queue.roundtrip(&mut order)?;
    }
    Ok(order.0)
}

#[derive(Default)]
struct Order(Vec<String>);

impl Dispatch<KdeOutputOrderV1, ()> for Order {
    fn event(
        order: &mut Self,
        _: &KdeOutputOrderV1,
        event: kde_order::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let kde_order::Event::Output { output_name } = event {
            order.0.push(output_name);
        }
    }
}

/// Whether the compositor has all of these parts, by the names of their interfaces.
pub fn has(parts: &[&str]) -> bool {
    let ask = || -> Result<bool> {
        let (globals, _) = registry_queue_init::<Found>(&Connection::connect_to_env()?)?;
        let known = globals.contents().clone_list();
        let there = |part: &&str| known.iter().any(|global| global.interface == **part);
        Ok(parts.iter().all(there))
    };
    ask().unwrap_or_default()
}

/// Takes in what the compositor says next. `false` when the time is over.
pub fn wait<T: 'static>(queue: &mut EventQueue<T>, state: &mut T, end: Instant) -> Result<bool> {
    let left = Timespec::try_from(end.saturating_duration_since(Instant::now()))?;
    wait_with(queue, state, Some(left), None)
}

/// The same for as long as it takes. `false` when `stopped` has something to say.
pub fn wait_until<T: 'static>(
    queue: &mut EventQueue<T>,
    state: &mut T,
    stopped: &UnixStream,
) -> Result<bool> {
    wait_with(queue, state, None, Some(stopped))
}

fn wait_with<T: 'static>(
    queue: &mut EventQueue<T>,
    state: &mut T,
    left: Option<Timespec>,
    stopped: Option<&UnixStream>,
) -> Result<bool> {
    if queue.dispatch_pending(state)? > 0 {
        return Ok(true);
    }
    queue.flush()?;
    let Some(reading) = queue.prepare_read() else {
        return Ok(true);
    };
    let connection = PollFd::from_borrowed_fd(reading.connection_fd(), PollFlags::IN);
    let stopped = stopped.map(|stopped| PollFd::new(stopped, PollFlags::IN));
    let mut ready: Vec<_> = [connection].into_iter().chain(stopped).collect();
    match poll(&mut ready, left.as_ref()) {
        Ok(0) => return Ok(false),
        Ok(_) if ready.get(1).is_some_and(|fd| !fd.revents().is_empty()) => return Ok(false),
        Ok(_) => take(reading)?,
        Err(Errno::INTR) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(true)
}

/// Reads what has come, if anything has.
pub fn take(reading: ReadEventsGuard) -> Result<()> {
    match reading.read() {
        // Only a part of a message was there.
        Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => {}
        read => {
            read?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Found(Vec<Told>);

struct Told {
    output: wl_output::WlOutput,
    transform: wl_output::Transform,
    name: String,
    position: (i32, i32),
    size: (i32, i32),
    pixels: (i32, i32),
}

pub fn outputs(connection: &Connection) -> Result<Vec<Output>> {
    let (globals, mut queue) = registry_queue_init::<Found>(connection)?;
    let handle = queue.handle();
    let places: zxdg_output_manager_v1::ZxdgOutputManagerV1 = globals
        .bind(&handle, 2..=3, ())
        .context("the desktop does not tell where its screens are")?;
    let mut found = Found::default();
    for global in globals.contents().clone_list() {
        if global.interface == wl_output::WlOutput::interface().name {
            let index = found.0.len();
            let version = global.version.min(4);
            let output: wl_output::WlOutput =
                globals
                    .registry()
                    .bind(global.name, version, &handle, index);
            places.get_xdg_output(&output, &handle, index);
            found.0.push(Told {
                output,
                transform: wl_output::Transform::Normal,
                name: String::new(),
                position: (0, 0),
                size: (0, 0),
                pixels: (0, 0),
            });
        }
    }
    queue.roundtrip(&mut found)?;
    let on = found.0.into_iter().filter(|told| told.pixels.0 > 0);
    let mut outputs: Vec<_> = on.map(Told::output).collect();
    // Screens that show the same are one for the person.
    let mut seen = Vec::new();
    outputs.retain(|output| {
        let new = !seen.contains(&output.screen.place);
        seen.push(output.screen.place);
        new
    });
    Ok(outputs)
}

impl Told {
    fn output(self) -> Output {
        use wl_output::Transform;
        let (mut across, mut down) = self.pixels;
        let on_its_side = matches!(
            self.transform,
            Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
        );
        if on_its_side {
            (across, down) = (down, across);
        }
        Output {
            output: self.output,
            transform: self.transform,
            screen: Screen {
                name: self.name,
                place: Place {
                    x: self.position.0,
                    y: self.position.1,
                    width: self.size.0 as u32,
                    height: self.size.1 as u32,
                },
                pixels: (across as u32, down as u32),
            },
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for Found {
    fn event(
        found: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut found.0[*index];
        match event {
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                output.pixels = (width, height);
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => output.transform = transform,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Found {
    fn event(
        found: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut found.0[*index];
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => output.position = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => output.size = (width, height),
            zxdg_output_v1::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Found {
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

delegate_noop!(Found: zxdg_output_manager_v1::ZxdgOutputManagerV1);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Order {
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
