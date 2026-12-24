//! The windows of other programs: their programs and titles, which one is in front, and what a
//! desktop lets Sharecrab change about them. GNOME on Wayland tells them only with
//! Sharecrab's extension, and allows no changes.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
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

use super::{Session, gnome, portal, session, x11};
use crate::{APP_ID, Can, Change, Front, ON_TOP, OtherWindow};

/// What a window is, as bits in KDE's list.
const KDE_ACTIVE: u32 = 0x1;
const KDE_FULLSCREEN: u32 = 0x8;
const KDE_ABOVE: u32 = 0x10;
/// The same in the list of wlroots, where each is a number in a row of numbers.
const WLR_ACTIVE: u32 = 2;
const WLR_FULLSCREEN: u32 = 3;

pub fn can() -> Can {
    match session() {
        Some(Session::X11) => Can::Yes,
        Some(Session::Wayland) if ask().is_ok_and(|asked| asked.is_some()) => Can::Yes,
        Some(Session::Wayland) if on_kde() && !portal::installed() => Can::WhenInstalled,
        _ => Can::No,
    }
}

pub fn on_kde() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    desktop.split(':').any(|name| name == "KDE")
}

/// Both are empty where the desktop does not tell, and on an empty desktop.
pub fn window() -> Front {
    let front = match session() {
        Some(Session::X11) => x11::front().map(Some),
        Some(Session::Wayland) => list().map(|windows| {
            let front = windows.into_iter().find(|window| window.front)?;
            Some(Front {
                program: front.program,
                title: front.title,
            })
        }),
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

/// Whether the desktop lets a program change this about the windows of others.
pub fn can_change(change: Change) -> Can {
    match session() {
        Some(Session::X11) => x11::can_change(change),
        Some(Session::Wayland) => match (can(), on_kde(), change) {
            // Sway has no order that a window could stay on top of.
            (Can::Yes, false, Change::OnTop) => Can::No,
            (can, ..) => can,
        },
        None => Can::No,
    }
}

/// The windows of other programs. Empty where the desktop tells none.
pub fn list() -> Result<Vec<OtherWindow>> {
    if session() == Some(Session::X11) {
        return x11::others();
    }
    if gnome::is_on() {
        let windows = gnome::all()?.into_iter();
        let others = windows.filter(|window| window.process != Some(std::process::id()));
        let told = others.map(|window| OtherWindow {
            on_top: window.states.contains(&ON_TOP),
            borderless: window.fills_screen(),
            front: window.front,
            id: window.id,
            program: window.program,
            title: window.title,
        });
        return Ok(told.collect());
    }
    let Some(asked) = ask()? else {
        return Ok(Vec::new());
    };
    let own = std::process::id();
    let windows = asked.windows().into_iter();
    let others = windows.filter(|(_, window)| window.pid != Some(own) && window.app != APP_ID);
    Ok(others.map(|(id, window)| told(id, window)).collect())
}

/// Changes a window from the list. The desktop does it a moment later, or not at all if the
/// window can't.
pub fn change(id: &str, change: Change, on: bool) -> Result<()> {
    if session() == Some(Session::X11) {
        return x11::change(id, change, on);
    }
    let asked = ask()?.context("the desktop does not let programs change windows")?;
    let windows = asked.windows();
    let found = windows.iter().find(|(known, _)| known == id);
    let (_, window) = found.context("that window is gone")?;
    match (&window.handle, change) {
        (Some(Handle::Kde(handle)), change) => {
            let bit = match change {
                Change::OnTop => KDE_ABOVE,
                Change::Borderless => KDE_FULLSCREEN,
            };
            handle.set_state(bit, if on { bit } else { 0 });
        }
        (Some(Handle::Wlr(handle)), Change::Borderless) if on => handle.set_fullscreen(None),
        (Some(Handle::Wlr(handle)), Change::Borderless) => handle.unset_fullscreen(),
        _ => bail!("the desktop has no way for that"),
    }
    asked.connection.roundtrip()?;
    Ok(())
}

/// What the compositor knows a window by.
#[derive(Clone)]
enum Handle {
    Kde(OrgKdePlasmaWindow),
    Wlr(ZwlrForeignToplevelHandleV1),
}

#[derive(Clone, Default)]
struct Window {
    handle: Option<Handle>,
    /// On KDE, the same each time it is asked.
    uuid: Option<String>,
    title: String,
    app: String,
    pid: Option<u32>,
    active: bool,
    above: bool,
    fullscreen: bool,
}

#[derive(Default)]
struct Found(HashMap<ObjectId, Window>);

impl Found {
    fn window(&mut self, id: ObjectId) -> &mut Window {
        self.0.entry(id).or_default()
    }
}

struct Asked {
    connection: Connection,
    found: Found,
}

impl Asked {
    /// The windows, each with a name that is the same the next time.
    fn windows(&self) -> Vec<(String, Window)> {
        let mut windows: Vec<_> = self.found.0.values().cloned().collect();
        windows.sort_by(|a, b| (&a.app, &a.title).cmp(&(&b.app, &b.title)));
        let mut named: Vec<(String, Window)> = Vec::new();
        for window in windows {
            // Sway gives no name. Windows that are alike can't be told apart then.
            let id = window
                .uuid
                .clone()
                .unwrap_or_else(|| format!("{}\n{}", window.app, window.title));
            named.push((id, window));
        }
        named
    }
}

/// `None` when the desktop has no list of its windows.
fn ask() -> Result<Option<Asked>> {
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
    Ok(Some(Asked { connection, found }))
}

fn told(id: String, window: Window) -> OtherWindow {
    OtherWindow {
        id,
        program: window
            .pid
            .and_then(program_of)
            .unwrap_or_else(|| short(&window.app).to_owned()),
        title: window.title,
        front: window.active,
        on_top: window.above,
        borderless: window.fullscreen,
    }
}

/// `org.gnome.Nautilus` is `Nautilus` to the person, but `gimp-2.10` stays.
pub fn short(app: &str) -> &str {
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
        window.handle = Some(Handle::Wlr(handle.clone()));
        match event {
            wlr_window::Event::Title { title } => window.title = title,
            wlr_window::Event::AppId { app_id } => window.app = app_id,
            wlr_window::Event::State { state } => {
                let is = |what: u32| state.chunks_exact(4).any(|four| four == what.to_ne_bytes());
                window.active = is(WLR_ACTIVE);
                window.fullscreen = is(WLR_FULLSCREEN);
            }
            _ => {}
        }
    }
}

impl Dispatch<OrgKdePlasmaWindowManagement, ()> for Found {
    fn event(
        found: &mut Self,
        windows: &OrgKdePlasmaWindowManagement,
        event: kde_windows::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let kde_windows::Event::WindowWithUuid { uuid, .. } = event {
            let window = windows.get_window_by_uuid(uuid.clone(), handle, ());
            found.window(window.id()).uuid = Some(uuid);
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
        window.handle = Some(Handle::Kde(handle.clone()));
        match event {
            kde_window::Event::TitleChanged { title } => window.title = title,
            kde_window::Event::AppIdChanged { app_id } => window.app = app_id,
            kde_window::Event::PidChanged { pid } => window.pid = Some(pid),
            kde_window::Event::StateChanged { flags } => {
                window.active = flags & KDE_ACTIVE != 0;
                window.above = flags & KDE_ABOVE != 0;
                window.fullscreen = flags & KDE_FULLSCREEN != 0;
            }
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
