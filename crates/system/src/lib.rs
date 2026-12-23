//! What Sharecrab asks of the system, such as pictures of the screen, hotkeys
//! and the clipboard. See README.md for the rules that keep systems apart.

pub use anyhow::Error;
pub use image::RgbaImage;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod system;
#[cfg(not(target_os = "linux"))]
compile_error!("this system has no folder yet");

pub use system::{
    autostart, clipboard, drag, folders, front, install, instance, keys, notices, open, screens,
    secrets, trash, tray, windows,
};

/// The name the desktop knows Sharecrab by, on Linux the name of its `.desktop` file.
pub const APP_ID: &str = "io.github.thomkr01.Sharecrab";

/// Whether something can be done on this computer, asked before it is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Can {
    Yes,
    /// The desktop has no way for it.
    No,
    /// The desktop has a way, but only for a program that is installed.
    WhenInstalled,
}

/// A place on the desktop, in the desktop's own units. On a screen with a
/// scale of 2, one unit is two pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub place: Place,
    /// The real pixels of the screen.
    pub pixels: (u32, u32),
}

/// One screen, frozen, in its own pixels.
pub struct Picture {
    pub screen: Screen,
    pub image: RgbaImage,
}

/// Why there is no picture.
#[derive(Debug, PartialEq, Eq)]
pub enum NoPicture {
    /// The person said no, now or earlier, or closed the question.
    Refused,
    /// The desktop has to ask first and does that only for the window in front.
    /// Ask again from an open window.
    NeedsWindow,
    /// The person shared some screens and not all.
    SomeScreens,
}

impl std::fmt::Display for NoPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Refused => "the desktop does not let Sharecrab take pictures",
            Self::NeedsWindow => "the desktop has to ask first, and needs a window for that",
            Self::SomeScreens => "not all screens were shared with Sharecrab",
        })
    }
}

impl std::error::Error for NoPicture {}

/// A hotkey as Sharecrab wants it.
#[derive(Clone, Debug)]
pub struct Key {
    /// The action, for example `capture-area`.
    pub id: String,
    /// What the person reads in the desktop's settings.
    pub about: String,
    /// Such as `CTRL+SHIFT+4` or `Print`: modifiers CTRL, ALT, SHIFT and LOGO,
    /// then the name of a key as in xkb.
    pub press: String,
}

/// What became of a hotkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bound {
    /// Works, with these keys as the desktop writes them. The person can have
    /// chosen others than the wanted ones.
    Works(String),
    /// Another program or the desktop has these keys, or the person took them away.
    Taken,
    /// The keyboard has no such key.
    NoKey,
}

/// What the hotkeys tell while they are listened to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard<'a> {
    /// The action of the pressed hotkey.
    Pressed(&'a str),
    /// The desktop ended the hotkeys, for example because a part of it started
    /// anew. None works from now on, until they are asked for again.
    Ended,
}

/// Hotkeys that work until this is dropped.
pub struct Listening {
    /// In the order of the wanted keys.
    pub keys: Vec<Bound>,
    _until_dropped: Box<dyn std::any::Any + Send>,
}

/// Where Sharecrab's files go.
#[derive(Clone, Debug)]
pub struct Folders {
    pub settings: std::path::PathBuf,
    pub data: std::path::PathBuf,
    pub cache: std::path::PathBuf,
    /// What may be lost without harm, but should stay between starts.
    pub state: std::path::PathBuf,
    /// Sharecrab's folder for pictures.
    pub pictures: std::path::PathBuf,
    /// The person's documents, where Sharecrab keeps its folder on Windows.
    pub documents: std::path::PathBuf,
}

/// The window in front. Both are empty where the desktop does not tell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Front {
    /// The name of the program's file, such as `firefox`.
    pub program: String,
    pub title: String,
}

/// How a file was shown in the file manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Marked,
    FolderOnly,
}

/// The desktop has no password store, so a sign-in is not kept.
#[derive(Debug)]
pub struct NoStore;

impl std::fmt::Display for NoStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this desktop has no password store, so the sign-in is not kept")
    }
}

impl std::error::Error for NoStore {}
