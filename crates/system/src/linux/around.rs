//! What is around the person: the windows of all programs with their places, and the pointer. X11
//! tells both. On Wayland each desktop has a way of its own. GNOME has one only with Sharecrab's
//! extension.

use std::{
    os::unix::net::UnixStream,
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

use super::{Session, cast, cursor, front, gnome, kwin, screens, session, sway, windows, x11};
use crate::{Can, Picture, Place, Seen};

/// Who tells where the windows are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    X11,
    Sway,
    Kde,
    /// Only while Sharecrab's extension runs, which the person can switch on and off.
    Gnome,
}

fn way() -> Option<Way> {
    // (Each frame of a window asks, so neither of the two asks the desktop.)
    own_way().or_else(|| gnome::is_on().then_some(Way::Gnome))
}

/// What the desktop has by itself. It is the same as long as it runs, and is asked only once.
fn own_way() -> Option<Way> {
    static WAY: OnceLock<Option<Way>> = OnceLock::new();
    *WAY.get_or_init(|| match session()? {
        Session::X11 => Some(Way::X11),
        Session::Wayland if front::on_kde() => Some(Way::Kde),
        Session::Wayland => sway::is_here().then_some(Way::Sway),
    })
}

const NO_POINTER: &str = "no screen has the pointer";
const NOBODY: &str = "this desktop does not tell where its windows are";

/// Whether the desktop tells where the windows are.
pub fn can() -> Can {
    if way().is_some() { Can::Yes } else { Can::No }
}

/// Whether the desktop tells which screen the pointer is on.
pub fn can_point() -> Can {
    static CAN: OnceLock<bool> = OnceLock::new();
    if way().is_some() || *CAN.get_or_init(|| cursor::can() || cast::can()) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Whether a Wayland desktop tells each new place of the pointer, without a question.
pub(super) fn can_follow() -> bool {
    way() == Some(Way::Kde) || cursor::can()
}

/// What panels leave free of the screen where a new window opens. Only for Sway: other Wayland
/// desktops keep the title bar of a large window on the screen themselves.
pub fn free() -> Option<Place> {
    (way() == Some(Way::Sway)).then(sway::free)?.ok()
}

/// The windows that the person sees, the front one first.
pub fn windows() -> Result<Vec<Seen>> {
    match way().context(NOBODY)? {
        Way::X11 => x11_windows(),
        Way::Sway => sway::windows(),
        Way::Kde => Ok(kwin::look()?.windows),
        Way::Gnome => gnome::windows(),
    }
}

/// Only the places of the same windows.
pub fn places() -> Result<Vec<Place>> {
    if way() == Some(Way::X11) {
        return windows::places();
    }
    Ok(windows()?.into_iter().map(|window| window.place).collect())
}

/// The place of a window without what the desktop draws around it. Not every desktop tells it.
pub fn inner(window: &Seen) -> Result<Place> {
    match way().context(NOBODY)? {
        Way::X11 => windows::inner(&window.id),
        Way::Sway => sway::inner(&window.id),
        Way::Kde | Way::Gnome => anyhow::bail!("this desktop tells only the outer place"),
    }
}

/// The window that the person works in. `None` if there is none.
pub fn front() -> Result<Option<Seen>> {
    if way() == Some(Way::X11) {
        return x11_front();
    }
    Ok(windows()?.into_iter().find(|window| window.front))
}

/// The picture of the screen that the pointer is on, with it if `pointer`. Without a pointer, Sway
/// takes the screen that the person works on. It can ask the person, as [`screens::picture`] does.
pub fn picture(pointer: bool) -> Result<Picture> {
    let Some(name) = screen()? else {
        // Screen sharing tells it only together with the pictures.
        return cast::pointed(&screens::list()?, pointer)?.context(NO_POINTER);
    };
    let mut pictures = screens::picture(pointer)?.into_iter();
    let there = pictures.find(|picture| picture.screen.name == name);
    there.context("the screen with the pointer is gone")
}

/// The name of the screen that the pointer is on. `None` if only screen sharing can tell it.
fn screen() -> Result<Option<String>> {
    let at = match way() {
        Some(Way::X11) => windows::pointer()?,
        Some(Way::Kde) => return Ok(kwin::look()?.screen),
        Some(Way::Gnome) => gnome::pointer()?,
        Some(Way::Sway) | None => match cursor::place() {
            Ok(at) => at,
            Err(_) if way() == Some(Way::Sway) => return sway::screen().map(Some),
            Err(_) => return Ok(None),
        },
    };
    let mut screens = screens::list()?.into_iter();
    let there = screens.find(|screen| screen.place.holds(at));
    Ok(Some(there.context(NO_POINTER)?.name))
}

/// The windows of other programs, also those that are put away: what each is known by, and its title.
pub fn list() -> Result<Vec<(String, String)>> {
    let named = |windows: Vec<Seen>| {
        let others = windows.into_iter();
        let others = others.filter(|window| window.process != Some(std::process::id()));
        others.map(|window| (window.id, window.title)).collect()
    };
    let all: Vec<_> = match way().context(NOBODY)? {
        Way::X11 => {
            let others = x11::others()?.into_iter();
            others.map(|window| (window.id, window.title)).collect()
        }
        Way::Sway => named(sway::all()?),
        Way::Kde => named(kwin::all()?),
        Way::Gnome => named(gnome::all()?),
    };
    Ok(all
        .into_iter()
        .filter(|(_, title)| !title.is_empty())
        .collect())
}

/// Until a window that comes to the front is shown.
const LONGEST_RAISE: Duration = Duration::from_secs(1);

/// Brings a window from the list to the front, and tells where it is then.
pub fn raise(id: &str) -> Result<Place> {
    let id = match way().context(NOBODY)? {
        Way::X11 => &x11::raise(id, LONGEST_RAISE)?,
        Way::Sway => sway::raise(id).map(|()| id)?,
        Way::Kde => kwin::raise(id).map(|()| id)?,
        Way::Gnome => gnome::raise(id).map(|()| id)?,
    };
    let end = Instant::now() + LONGEST_RAISE;
    loop {
        if let Some(window) = windows()?.into_iter().find(|window| window.id == id) {
            return Ok(window.place);
        }
        ensure!(Instant::now() < end, "the window did not come to the front");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Lets a window that has just come up under the pointer know of it. Sway tells it only once the pointer
/// moves, and until then a click goes to the program below.
pub fn touch() -> Result<()> {
    if way() == Some(Way::Sway) {
        sway::nudge()?;
    }
    Ok(())
}

/// Tells each new place of the pointer on a Wayland desktop, in the desktop's units, until `stopped`
/// has something to say or `moved` fails.
pub(super) fn follow(
    stopped: &UnixStream,
    moved: impl FnMut((i32, i32)) -> Result<()>,
) -> Result<()> {
    if way() == Some(Way::Kde) {
        kwin::follow(stopped, moved)
    } else {
        cursor::follow(stopped, moved)
    }
}

fn x11_front() -> Result<Option<Seen>> {
    let asking = x11::Asking::new()?;
    let (Some(window), Some(place)) = (asking.front()?, windows::front()?) else {
        return Ok(None);
    };
    asking.seen(window, place, true).map(Some)
}

/// Everything is asked of the window itself, so this takes some time for each.
fn x11_windows() -> Result<Vec<Seen>> {
    let asking = x11::Asking::new()?;
    let front = asking.front()?;
    let desk = windows::Desktop::new()?;
    let seen = desk.windows()?.into_iter().filter_map(|(window, place)| {
        // A window can close at any moment, and then only it is missing.
        asking.seen(window, place, front == Some(window)).ok()
    });
    Ok(seen.collect())
}
