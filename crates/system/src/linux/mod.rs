//! Linux. Every Wayland desktop through the desktop portals, everything else
//! through X11. The choice is made here, once for each group.

pub mod alone;
pub mod around;
pub mod autostart;
pub mod awake;
pub mod backdrop;
pub mod behind;
pub mod blur;
pub mod camera;
pub mod clipboard;
pub mod drag;
pub mod film;
pub mod folders;
pub mod front;
pub mod gnome;
pub mod install;
pub mod instance;
pub mod keys;
pub mod leave;
pub mod locked;
pub mod motion;
pub mod notices;
pub mod open;
pub mod outline;
pub mod print;
pub mod ring;
pub mod screens;
pub mod secrets;
pub mod sound;
pub mod trash;
pub mod tray;
pub mod viewer;
pub mod wheel;
pub mod windows;

mod cast;
mod copy;
mod cursor;
mod desktop;
mod kwin;
mod pixels;
mod portal;
mod sway;
mod told;
mod wayland;
mod x11;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Session {
    Wayland,
    X11,
}

/// `None` without a desktop, for example in a remote shell.
fn session() -> Option<Session> {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    // Wayland desktops set DISPLAY too, for older programs. Those see neither
    // the keys nor the windows of the desktop, so Wayland goes first.
    if set("WAYLAND_DISPLAY") {
        Some(Session::Wayland)
    } else if set("DISPLAY") {
        Some(Session::X11)
    } else {
        None
    }
}

const NO_DESKTOP: &str = "no desktop is running here";
