//! Scrolling a page of another program: the pointer goes over it and its wheel turns, as if the person
//! did it. X11 has a test extension for that. Sway and its relatives let a program bring a pointer of
//! its own. The other Wayland desktops ask the person first, so it is left out there.

use std::time::Instant;

use anyhow::{Context, Result};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_pointer::Axis, wl_pointer::AxisSource, wl_registry},
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Pointers,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
};
use x11rb::{
    CURRENT_TIME,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KeyButMask,
            MOTION_NOTIFY_EVENT, Window,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{NO_DESKTOP, Session, session, wayland, x11};
use crate::{Can, Place, Screen};

/// How far one step of a real wheel scrolls, as Wayland counts it.
const STEP: f64 = 15.;

pub fn can() -> Can {
    let can = match session() {
        Some(Session::X11) => x11::connect()
            .and_then(|(connection, _)| asked(&connection))
            .is_ok(),
        Some(Session::Wayland) => wayland::has(&[Pointers::interface().name]),
        None => false,
    };
    if can { Can::Yes } else { Can::No }
}

fn asked(connection: &RustConnection) -> Result<()> {
    connection.xtest_get_version(2, 2)?.reply()?;
    Ok(())
}

/// What the person holds down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub shift: bool,
    pub escape: bool,
    pub left_button: bool,
}

pub struct Wheel {
    screen: Screen,
    way: Way,
}

enum Way {
    X11 {
        connection: Box<RustConnection>,
        root: Window,
        escape: Option<u8>,
    },
    Wayland {
        queue: EventQueue<Quiet>,
        pointer: Pointer,
        start: Instant,
    },
}

impl Wheel {
    /// For a page on this screen.
    pub fn new(screen: Screen) -> Result<Self> {
        let way = match session().context(NO_DESKTOP)? {
            Session::X11 => {
                let (connection, root) = x11::connect()?;
                asked(&connection)?;
                Way::X11 {
                    escape: x11::code_of(&connection, "Escape")?,
                    root: root.root,
                    connection: Box::new(connection),
                }
            }
            Session::Wayland => {
                let connection = Connection::connect_to_env()?;
                let (globals, queue) = registry_queue_init::<Quiet>(&connection)?;
                let handle = queue.handle();
                let pointers: Pointers = globals
                    .bind(&handle, 2..=2, ())
                    .context("this desktop lets no program turn the wheel")?;
                let output = wayland::outputs(&connection)?
                    .into_iter()
                    .find(|output| output.screen.name == screen.name)
                    .context("this screen is gone")?
                    .output;
                let pointer =
                    pointers.create_virtual_pointer_with_output(None, Some(&output), &handle, ());
                connection.flush()?;
                Way::Wayland {
                    queue,
                    pointer,
                    start: Instant::now(),
                }
            }
        };
        Ok(Self { screen, way })
    }

    /// Where the pointer is, in the pixels of the screen. Wayland does not tell that.
    pub fn pointer(&self) -> Option<(i32, i32)> {
        let Way::X11 {
            connection, root, ..
        } = &self.way
        else {
            return None;
        };
        let at = connection.query_pointer(*root).ok()?.reply().ok()?;
        let corner = self.screen.place;
        Some((
            i32::from(at.root_x) - corner.x,
            i32::from(at.root_y) - corner.y,
        ))
    }

    /// Puts the pointer here, in the pixels of the screen.
    pub fn point_at(&self, x: i32, y: i32) -> Result<()> {
        match &self.way {
            Way::X11 {
                connection, root, ..
            } => {
                let at = Place {
                    x,
                    y,
                    width: 1,
                    height: 1,
                }
                .beside(&self.screen);
                let (x, y) = (at.x.try_into()?, at.y.try_into()?);
                connection
                    .xtest_fake_input(MOTION_NOTIFY_EVENT, 0, CURRENT_TIME, *root, x, y, 0)?
                    .check()?;
            }
            Way::Wayland {
                queue,
                pointer,
                start,
            } => {
                let (across, down) = self.screen.pixels;
                pointer.motion_absolute(now(start), x.try_into()?, y.try_into()?, across, down);
                pointer.frame();
                queue.flush()?;
            }
        }
        Ok(())
    }

    /// Turns the wheel by some steps: down, or `sideways` to the right. Below 0 the other way.
    pub fn turn(&self, steps: i32, sideways: bool) -> Result<()> {
        match &self.way {
            Way::X11 {
                connection, root, ..
            } => {
                // Up, down, left and right are buttons.
                let button = 4 + u8::from(steps > 0) + 2 * u8::from(sideways);
                for _ in 0..steps.unsigned_abs() {
                    for kind in [BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT] {
                        connection
                            .xtest_fake_input(kind, button, CURRENT_TIME, *root, 0, 0, 0)?
                            .check()?;
                    }
                }
            }
            Way::Wayland {
                queue,
                pointer,
                start,
            } => {
                let axis = match sideways {
                    true => Axis::HorizontalScroll,
                    false => Axis::VerticalScroll,
                };
                pointer.axis_source(AxisSource::Wheel);
                pointer.axis_discrete(now(start), axis, f64::from(steps) * STEP, steps);
                pointer.frame();
                queue.flush()?;
            }
        }
        Ok(())
    }

    /// `None` where the desktop does not tell it: on Wayland a program hears only its own keys.
    pub fn held(&self) -> Option<Held> {
        let Way::X11 {
            connection,
            root,
            escape,
        } = &self.way
        else {
            return None;
        };
        let mask = connection.query_pointer(*root).ok()?.reply().ok()?.mask;
        Some(Held {
            shift: mask.contains(KeyButMask::SHIFT),
            escape: x11::is_down(connection, *escape).ok()?,
            left_button: mask.contains(KeyButMask::BUTTON1),
        })
    }
}

fn now(start: &Instant) -> u32 {
    start.elapsed().as_millis() as u32
}

/// The pointer has nothing to tell.
struct Quiet;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Quiet {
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

delegate_noop!(Quiet: Pointers);
delegate_noop!(Quiet: Pointer);
