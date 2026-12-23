//! The window in front: its program and title, for file names and search.
//! GNOME on Wayland tells neither, so both stay empty there.

use std::collections::HashMap;

use anyhow::Result;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols_plasma::plasma_window_management::client::{
    org_kde_plasma_window::{self as kde_window, OrgKdePlasmaWindow},
    org_kde_plasma_window_management::{self as kde_windows, OrgKdePlasmaWindowManagement},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as wlr_window, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self as wlr_windows, ZwlrForeignToplevelManagerV1},
};

use super::{Session, portal, session, x11};
use crate::{Can, Front};

/// The bit that says a window is the one in front, in KDE's list.
const KDE_ACTIVE: u32 = 0x1;
/// The same in the list of wlroots, where it is a number in a row of numbers.
const WLR_ACTIVE: u32 = 2;

pub fn can() -> Can {
    match session() {
        Some(Session::X11) => Can::Yes,
        Some(Session::Wayland) if ask().is_ok_and(|found| found.is_some()) => Can::Yes,
        Some(Session::Wayland) if on_kde() && !portal::installed() => Can::WhenInstalled,
        _ => Can::No,
    }
}

fn on_kde() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    desktop.split(':').any(|name| name == "KDE")
}

/// Both are empty where the desktop does not tell, and on an empty desktop.
pub fn window() -> Front {
    let front = match session() {
        Some(Session::X11) => x11::front().map(Some),
        Some(Session::Wayland) => ask(),
        None => return Front::default(),
    };
    front
        .unwrap_or_else(|error| {
            log::warn!("the window in front is unknown: {error:#}");
            None
        })
        .unwrap_or_default()
}

/// The name of a running program, as it stands in file names.
pub fn program_of(pid: u32) -> Option<String> {
    // Only a program whose file can be named. Low numbers out of a box of
    // its own name parts of the system here, which have none for us.
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = path.file_name()?.to_str()?;
    // A program that was updated while it runs.
    Some(name.trim_end_matches(" (deleted)").to_owned())
}

#[derive(Default)]
struct Window {
    title: String,
    app: String,
    pid: Option<u32>,
    active: bool,
}

#[derive(Default)]
struct Found(HashMap<ObjectId, Window>);

impl Found {
    fn window(&mut self, id: ObjectId) -> &mut Window {
        self.0.entry(id).or_default()
    }
}

/// `None` when the desktop has no list of its windows.
fn ask() -> Result<Option<Front>> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Found>(&connection)?;
    let handle = queue.handle();
    let wlr = globals.bind::<ZwlrForeignToplevelManagerV1, _, _>(&handle, 1..=3, ());
    // KDE has a list of its own, and gives it only to a program whose
    // installed `.desktop` file asks for it.
    let kde = globals.bind::<OrgKdePlasmaWindowManagement, _, _>(&handle, 13..=16, ());
    if wlr.is_err() && kde.is_err() {
        return Ok(None);
    }
    let mut found = Found::default();
    // Once for the windows, once for what they say about themselves.
    queue.roundtrip(&mut found)?;
    queue.roundtrip(&mut found)?;
    let front = found.0.into_values().find(|window| window.active);
    Ok(Some(front.map(named).unwrap_or_default()))
}

fn named(window: Window) -> Front {
    Front {
        program: window
            .pid
            .and_then(program_of)
            .unwrap_or_else(|| short(&window.app).to_owned()),
        title: window.title,
    }
}

/// `org.gnome.Nautilus` is `Nautilus` to the person, but `gimp-2.10` stays.
fn short(app: &str) -> &str {
    let parts: Vec<_> = app.split('.').collect();
    let number = |part: &&str| part.bytes().all(|byte| byte.is_ascii_digit());
    match parts.last() {
        Some(last) if parts.len() > 2 && !parts.iter().any(number) => last,
        _ => app,
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Found {
    fn event(
        _: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        _: wlr_windows::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Found, ZwlrForeignToplevelManagerV1, [
        wlr_windows::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for Found {
    fn event(
        found: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: wlr_window::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let window = found.window(handle.id());
        match event {
            wlr_window::Event::Title { title } => window.title = title,
            wlr_window::Event::AppId { app_id } => window.app = app_id,
            wlr_window::Event::State { state } => {
                window.active = state
                    .chunks_exact(4)
                    .any(|four| four == WLR_ACTIVE.to_ne_bytes());
            }
            _ => {}
        }
    }
}

impl Dispatch<OrgKdePlasmaWindowManagement, ()> for Found {
    fn event(
        _: &mut Self,
        windows: &OrgKdePlasmaWindowManagement,
        event: kde_windows::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let kde_windows::Event::WindowWithUuid { uuid, .. } = event {
            windows.get_window_by_uuid(uuid, handle, ());
        }
    }
}

impl Dispatch<OrgKdePlasmaWindow, ()> for Found {
    fn event(
        found: &mut Self,
        handle: &OrgKdePlasmaWindow,
        event: kde_window::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let window = found.window(handle.id());
        match event {
            kde_window::Event::TitleChanged { title } => window.title = title,
            kde_window::Event::AppIdChanged { app_id } => window.app = app_id,
            kde_window::Event::PidChanged { pid } => window.pid = Some(pid),
            kde_window::Event::StateChanged { flags } => window.active = flags & KDE_ACTIVE != 0,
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_window_id_keeps_its_version_and_loses_its_address() {
        assert_eq!(super::short("org.gnome.Nautilus"), "Nautilus");
        assert_eq!(super::short("gimp-2.10"), "gimp-2.10");
        assert_eq!(super::short("foot"), "foot");
    }
}
