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
    alone, around, autostart, awake, backdrop, behind, blur, camera, clipboard, drag, film, folders,
    front, gnome, install, instance, keys, leave, locked, motion, notices, open, outline, print,
    ring, screens, secrets, sound, trash, tray, viewer, wheel, windows,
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

impl Place {
    /// This place, counted from the corner of a screen, on an X11 desktop, where a unit is a pixel.
    fn beside(self, screen: &Screen) -> Self {
        Self {
            x: self.x + screen.place.x,
            y: self.y + screen.place.y,
            ..self
        }
    }

    pub fn holds(&self, (x, y): (i32, i32)) -> bool {
        let within = |at: i32, from: i32, length: u32| {
            at >= from && i64::from(at) < i64::from(from) + i64::from(length)
        };
        within(x, self.x, self.width) && within(y, self.y, self.height)
    }

    /// The part that is in both.
    fn common(self, other: Self) -> Option<Self> {
        let along = |from: i32, length: u32, others: i32, long: u32| {
            let end =
                (i64::from(from) + i64::from(length)).min(i64::from(others) + i64::from(long));
            let start = from.max(others);
            let length = u32::try_from(end - i64::from(start)).ok()?;
            (length > 0).then_some((start, length))
        };
        let (x, width) = along(self.x, self.width, other.x, other.width)?;
        let (y, height) = along(self.y, self.height, other.y, other.height)?;
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn is_in(&self, other: &Self) -> bool {
        let end = |from: i32, length: u32| i64::from(from) + i64::from(length);
        self.x >= other.x
            && self.y >= other.y
            && end(self.x, self.width) <= end(other.x, other.width)
            && end(self.y, self.height) <= end(other.y, other.height)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub place: Place,
    /// The real pixels of the screen.
    pub pixels: (u32, u32),
}

impl Screen {
    /// Pixels in one unit of the desktop. Desktops count scales in steps of
    /// 1/120. The size in units is rounded, so the plain ratio is a little off.
    pub fn scale(&self) -> f64 {
        let ratio = f64::from(self.pixels.0) / f64::from(self.place.width.max(1));
        (ratio * 120.).round() / 120.
    }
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
    /// The keyboard has another layout, and one of the keys is elsewhere now. Until they are asked for
    /// again, the hotkeys stay where they were.
    Moved,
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

/// A window of another program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherWindow {
    /// What the system knows it by, as long as it is open.
    pub id: String,
    pub program: String,
    pub title: String,
    /// It is the one in front.
    pub front: bool,
    pub on_top: bool,
    pub borderless: bool,
}

/// A window that the person sees, with all that the desktop tells about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    /// What the system knows it by.
    pub id: String,
    pub program: String,
    pub title: String,
    /// The name of its kind, which the program gives to its windows.
    pub kind: String,
    pub process: Option<u32>,
    /// With its title bar and edges, and without its shadow.
    pub place: Place,
    /// The size of what the program draws.
    pub inside: Option<(u32, u32)>,
    /// It is the one in front.
    pub front: bool,
    /// How it is now, in words for the person.
    pub states: Vec<&'static str>,
    /// The number and the title of the window it belongs to.
    pub owner: Option<(String, String)>,
    /// How many windows it has inside.
    pub parts: Option<usize>,
}

/// Some of a window's states.
pub const FILLS_SCREEN: &str = "fills its screen";
pub const ON_TOP: &str = "always on top";
/// Only X11 tells it.
pub const MAXIMISED: &str = "maximised";

impl Seen {
    /// Without title bar and edges, as a game.
    pub fn fills_screen(&self) -> bool {
        self.states.contains(&FILLS_SCREEN)
    }
}

impl Seen {
    /// The words for what is so.
    pub(crate) fn those(states: &[(bool, &'static str)]) -> Vec<&'static str> {
        let so = states.iter().filter(|state| state.0);
        so.map(|state| state.1).collect()
    }
}

/// How a window of ours can lie above all others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Above {
    /// As a layer of a Wayland desktop.
    Layer,
    /// As a window of an X server. A Wayland desktop without layers can have one too.
    X11,
}

/// What can be changed about a window of another program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// It stays on top of the others.
    OnTop,
    /// It fills its screen, without title bar and edges. The system puts it back as it was.
    Borderless,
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

/// What to listen to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listen {
    /// What the computer plays.
    Played,
    /// The microphone with this name, or the one that is chosen in the desktop's settings.
    Microphone(Option<String>),
}

/// Listens until it is dropped.
pub struct Ear(system::sound::Hearing);

impl Ear {
    /// How many samples of a channel come in one second.
    pub fn rate(&self) -> u32 {
        self.0.rate()
    }

    /// Waits this long at most. An error means that nothing more comes.
    pub fn next(&mut self, wait: std::time::Duration) -> Result<Sensed<'_>, Error> {
        self.0.next(wait)
    }
}

/// What an `Ear` hears.
pub enum Sensed<'a> {
    /// Left and right in turn. The last sample was heard `age` ago.
    Sound {
        samples: &'a [f32],
        age: std::time::Duration,
    },
    Nothing,
    /// The person chose another device. Listen again to hear that one.
    AnotherIsChosen,
}
