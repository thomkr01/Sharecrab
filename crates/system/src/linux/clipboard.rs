//! Puts a picture on the clipboard, and tells what is on it.

use std::{
    borrow::Cow,
    fs::File,
    io::{ErrorKind, Read},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use image::RgbaImage;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wl_clipboard_rs::paste::{self, ClipboardType, Error, MimeType, Seat};
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Property, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

use super::x11;

/// How long the program that copied may take for one format.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// So much of one format is counted.
const MOST: u64 = 1 << 30;

/// Keeps the picture on the clipboard. On Linux the program that copied
/// something hands it out itself, so this has to live as long as Sharecrab.
pub struct Clipboard(arboard::Clipboard);

impl Clipboard {
    pub fn new() -> Result<Self> {
        Ok(Self(arboard::Clipboard::new()?))
    }

    pub fn copy(&mut self, picture: &RgbaImage) -> Result<()> {
        Ok(self.0.set_image(arboard::ImageData {
            width: picture.width() as usize,
            height: picture.height() as usize,
            bytes: Cow::Borrowed(picture),
        })?)
    }
}

/// One of the ways in which a program offers what it copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub name: String,
    /// In bytes. `None` if the program does not hand it out.
    pub size: Option<u64>,
}

/// The formats on the clipboard, none if it is empty. Each is read, as nothing else tells its size.
pub fn formats() -> Result<Vec<Format>> {
    let (which, seat) = (ClipboardType::Regular, Seat::Unspecified);
    let names = match paste::get_mime_types_ordered(which, seat) {
        Ok(names) => names,
        Err(Error::ClipboardEmpty | Error::NoMimeType) => return Ok(Vec::new()),
        // As on GNOME, where the X server has the same clipboard, and on X11 itself.
        Err(_) => return on_x11(),
    };
    let size = |name: &str| {
        let (pipe, _) = paste::get_contents(which, seat, MimeType::Specific(name)).ok()?;
        length(pipe.into()).ok()
    };
    let formats = names.into_iter().map(|name| Format {
        size: size(&name),
        name,
    });
    Ok(formats.collect())
}

/// How much comes out of a pipe.
fn length(pipe: OwnedFd) -> Result<u64> {
    let mut file = File::from(pipe);
    let mut part = vec![0; 1 << 16];
    let mut length = 0;
    while length < MOST {
        wait(&file, Instant::now() + LONGEST_WAIT)?;
        match file.read(&mut part) {
            Ok(0) => return Ok(length),
            Ok(more) => length += more as u64,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    bail!("there is no end to it")
}

fn wait(on: impl AsFd, end: Instant) -> Result<()> {
    let left = Timespec::try_from(end.saturating_duration_since(Instant::now()))?;
    let mut ready = [PollFd::new(&on, PollFlags::IN)];
    if poll(&mut ready, Some(&left))? == 0 {
        bail!("the program that copied does not answer");
    }
    Ok(())
}

/// What a program answers beside the formats, or does when it is asked.
const NO_FORMATS: [&str; 7] = [
    "TARGETS",
    "TIMESTAMP",
    "MULTIPLE",
    "SAVE_TARGETS",
    "DELETE",
    "INSERT_SELECTION",
    "INSERT_PROPERTY",
];

fn on_x11() -> Result<Vec<Format>> {
    let (connection, root) = x11::connect()?;
    let window = connection.generate_id()?;
    let options = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    let kind = WindowClass::INPUT_ONLY;
    connection
        .create_window(0, window, root.root, 0, 0, 1, 1, 0, kind, 0, &options)?
        .check()?;
    let asking = Asking {
        clipboard: atom(&connection, "CLIPBOARD")?,
        into: atom(&connection, "SHARECRAB_CLIPBOARD")?,
        parts: atom(&connection, "INCR")?,
        connection,
        window,
    };
    let owner = asking.connection.get_selection_owner(asking.clipboard)?;
    if owner.reply()?.owner == x11rb::NONE {
        return Ok(Vec::new());
    }
    asking.ask(atom(&asking.connection, "TARGETS")?)?;
    let targets =
        asking
            .connection
            .get_property(true, window, asking.into, AtomEnum::ANY, 0, 1024)?;
    let targets: Vec<_> = targets
        .reply()?
        .value32()
        .context("the clipboard's formats are not understood")?
        .collect();
    let mut formats = Vec::new();
    for target in targets {
        let name = asking.connection.get_atom_name(target)?.reply()?.name;
        let name = String::from_utf8_lossy(&name).into_owned();
        if !NO_FORMATS.contains(&name.as_str()) {
            let size = asking.size(target).ok();
            formats.push(Format { name, size });
        }
    }
    Ok(formats)
}

fn atom(connection: &RustConnection, name: &str) -> Result<u32> {
    Ok(connection
        .intern_atom(false, name.as_bytes())?
        .reply()?
        .atom)
}

/// Asks the program that copied, through a window that nobody sees.
struct Asking {
    connection: RustConnection,
    window: Window,
    clipboard: u32,
    /// Where the answer goes.
    into: u32,
    /// The kind of an answer that comes in parts.
    parts: u32,
}

impl Asking {
    /// The answer is there after this.
    fn ask(&self, target: u32) -> Result<()> {
        let now = x11rb::CURRENT_TIME;
        self.connection.delete_property(self.window, self.into)?;
        self.connection
            .convert_selection(self.window, self.clipboard, target, self.into, now)?;
        self.connection.flush()?;
        let end = Instant::now() + LONGEST_WAIT;
        loop {
            match self.next(end)? {
                Event::SelectionNotify(told) if told.target == target => {
                    if told.property == x11rb::NONE {
                        bail!("the program does not hand it out");
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    fn next(&self, end: Instant) -> Result<Event> {
        loop {
            if let Some(event) = self.connection.poll_for_event()? {
                return Ok(event);
            }
            wait(self.connection.stream(), end)?;
        }
    }

    fn size(&self, target: u32) -> Result<u64> {
        self.ask(target)?;
        let (size, kind) = self.taken()?;
        if kind != self.parts {
            return Ok(size);
        }
        let mut whole = 0;
        while whole < MOST {
            let end = Instant::now() + LONGEST_WAIT;
            loop {
                match self.next(end)? {
                    Event::PropertyNotify(told)
                        if told.atom == self.into && told.state == Property::NEW_VALUE =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
            match self.taken()?.0 {
                0 => return Ok(whole),
                more => whole += more,
            }
        }
        bail!("there is no end to it")
    }

    /// Takes the answer away, which asks for the next part. Its size and its kind.
    fn taken(&self) -> Result<(u64, u32)> {
        // Only the length is wanted, so none of it is read.
        let any = AtomEnum::ANY;
        let answer = self
            .connection
            .get_property(false, self.window, self.into, any, 0, 0)?
            .reply()?;
        self.connection.delete_property(self.window, self.into)?;
        self.connection.flush()?;
        Ok((answer.bytes_after.into(), answer.type_))
    }
}
