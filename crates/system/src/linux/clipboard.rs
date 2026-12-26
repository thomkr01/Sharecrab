//! Puts things on the clipboard, and tells what is on it.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wl_clipboard_rs::{
    copy,
    paste::{self, ClipboardType, Error, MimeType, Seat},
    utils::is_primary_selection_supported,
};
use x11rb::{
    connection::{Connection as _, RequestConnection as _},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
            PropMode, Property, SELECTION_NOTIFY_EVENT, Screen as Root, SelectionNotifyEvent,
            SelectionRequestEvent, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{portal::address_of, x11};

/// How long the program that copied may take for one format.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// So much of one format is counted.
const MOST: u64 = 1 << 30;

/// The argument that starts the program only to call `keep`. The kind of what is copied follows it.
pub const KEEP: &str = "--keep-copied";
/// What it answers when that is on the clipboard.
const KEPT: &str = "kept";

const TEXT: &str = "text/plain;charset=utf-8";
const FILES: &str = "text/uri-list";
/// What one request can't hold goes to an X11 program in parts of this size.
const PART: usize = 1 << 18;

pub fn copy_text(program: &Path, text: &str) -> Result<()> {
    copy(program, TEXT, text.as_bytes())
}

/// The picture is a PNG file.
pub fn copy_picture(program: &Path, png: &[u8]) -> Result<()> {
    copy(program, "image/png", png)
}

pub fn copy_files(program: &Path, files: &[&Path]) -> Result<()> {
    let address = |file: &&Path| Ok(address_of(&std::path::absolute(file)?));
    let addresses = files.iter().map(address).collect::<Result<Vec<_>>>()?;
    copy(program, FILES, addresses.join("\r\n").as_bytes())
}

/// On Linux the program that copied something hands it out itself. A second process does that, so what
/// is copied stays when Sharecrab ends, however it ends.
fn copy(program: &Path, kind: &str, data: &[u8]) -> Result<()> {
    let mut keeper = Command::new(program)
        .args([KEEP, kind])
        // (It can stay for days: no folder is held, and closing a terminal doesn't end it.)
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut into = keeper.stdin.take().context("no way to the keeper")?;
    let given = into.write_all(data);
    drop(into);
    let mut answer = String::new();
    let from = keeper.stdout.take().context("no way from the keeper")?;
    let heard = BufReader::new(from).read_line(&mut answer);
    // Collect it when it ends, or it stays listed as ended.
    std::thread::spawn(move || keeper.wait());
    heard?;
    match answer.trim_end() {
        KEPT => Ok(given?),
        "" => bail!("the clipboard could not be reached"),
        why => bail!("{why}"),
    }
}

/// What the program does when it is started with `KEEP`: it keeps what comes in on the clipboard, and
/// returns when something else is copied.
pub fn keep() {
    let answer = |answer: &str| {
        // (Nobody listens any more after the first one.)
        let _ = writeln!(std::io::stdout(), "{answer}");
    };
    let kept = || {
        let kind = std::env::args_os().nth(2).and_then(|kind| kind.into_string().ok()).context("the kind is missing")?;
        let mut data = Vec::new();
        std::io::stdin().read_to_end(&mut data)?;
        keep_this(&kind, data, || answer(KEPT))
    };
    if let Err(error) = kept() {
        answer(&format!("{error:#}"));
    }
}

/// The kinds under which it is offered, each with its data.
fn offered(kind: &str, data: Vec<u8>) -> Vec<(&str, Vec<u8>)> {
    // (The file managers of Xfce, Cinnamon and MATE paste a file only from this one.)
    let copied = (kind == FILES).then(|| {
        // (Its lines have no "\r".)
        let files: Vec<u8> = data.iter().copied().filter(|byte| *byte != b'\r').collect();
        let copied = [b"copy\n", &files[..]].concat();
        ("x-special/gnome-copied-files", copied)
    });
    [(kind, data)].into_iter().chain(copied).collect()
}

fn keep_this(kind: &str, data: Vec<u8>, kept: impl FnOnce()) -> Result<()> {
    // On GNOME the X server has the same clipboard.
    if is_primary_selection_supported().is_err() {
        return keep_on_x11(kind, data, kept);
    }
    let mut options = copy::Options::new();
    options.foreground(true);
    let sources = offered(kind, data).into_iter();
    let sources = sources.map(|(kind, data)| copy::MimeSource {
        source: copy::Source::Bytes(data.into()),
        mime_type: copy::MimeType::Specific(kind.into()),
    });
    let copied = options.prepare_copy_multi(sources.collect())?;
    kept();
    Ok(copied.serve()?)
}

/// How far a program has what it gets in parts, and as what.
struct Sending<'a> {
    kind: u32,
    data: &'a [u8],
    sent: usize,
}

fn keep_on_x11(kind: &str, data: Vec<u8>, kept: impl FnOnce()) -> Result<()> {
    let (connection, root) = x11::connect()?;
    let window = unseen_window(&connection, &root)?;
    let offered = offered(kind, data);
    let mut kinds = Vec::new();
    for (kind, data) in &offered {
        let names = match *kind {
            TEXT => &["UTF8_STRING", TEXT, "text/plain;charset=UTF-8"][..],
            _ => &[*kind],
        };
        for name in names {
            kinds.push((atom(&connection, name)?, &data[..]));
        }
    }
    let clipboard = atom(&connection, "CLIPBOARD")?;
    let targets = atom(&connection, "TARGETS")?;
    let parts = atom(&connection, "INCR")?;
    // (With room for the rest of the request.)
    let most = connection.maximum_request_bytes() - 64;

    connection.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME)?;
    let owner = connection.get_selection_owner(clipboard)?.reply()?.owner;
    if owner != window {
        bail!("another program keeps the clipboard");
    }
    kept();

    let answer = |ask: &SelectionRequestEvent, property: u32| -> Result<()> {
        let told = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: ask.time,
            requestor: ask.requestor,
            selection: ask.selection,
            target: ask.target,
            property,
        };
        connection.send_event(false, ask.requestor, EventMask::NO_EVENT, told)?;
        Ok(())
    };
    let listen = |to: Window, mask: EventMask| -> Result<()> {
        let mask = ChangeWindowAttributesAux::new().event_mask(mask);
        connection.change_window_attributes(to, &mask)?;
        Ok(())
    };
    let mut sending: HashMap<(Window, u32), Sending> = HashMap::new();
    let mut taken = false;
    // What a program is still getting goes on when something else is copied.
    while !taken || !sending.is_empty() {
        connection.flush()?;
        let event = if taken {
            next(&connection, Instant::now() + LONGEST_WAIT)?
        } else {
            connection.wait_for_event()?
        };
        match event {
            Event::SelectionClear(_) => taken = true,
            Event::SelectionRequest(ask) => {
                let (to, replace) = (ask.requestor, PropMode::REPLACE);
                // (Old programs name none.)
                let into = if ask.property == x11rb::NONE {
                    ask.target
                } else {
                    ask.property
                };
                if ask.target == targets {
                    let all = kinds.iter().map(|(kind, _)| *kind);
                    let all: Vec<_> = all.chain([targets]).collect();
                    connection.change_property32(replace, to, into, AtomEnum::ATOM, &all)?;
                    answer(&ask, into)?;
                    continue;
                }
                let Some(&(kind, data)) = kinds.iter().find(|(kind, _)| *kind == ask.target) else {
                    answer(&ask, x11rb::NONE)?;
                    continue;
                };
                if data.len() <= most {
                    connection.change_property8(replace, to, into, ask.target, data)?;
                    answer(&ask, into)?;
                } else {
                    // The program takes this away when it is ready for the first part.
                    listen(to, EventMask::PROPERTY_CHANGE)?;
                    let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
                    connection.change_property32(replace, to, into, parts, &[length])?;
                    let sent = 0;
                    sending.insert((to, into), Sending { kind, data, sent });
                    answer(&ask, into)?;
                }
            }
            Event::PropertyNotify(told) if told.state == Property::DELETE => {
                let (to, into) = (told.window, told.atom);
                let Some(one) = sending.get_mut(&(to, into)) else {
                    continue;
                };
                // The last part is empty.
                let part = &one.data[one.sent..one.data.len().min(one.sent + PART)];
                connection.change_property8(PropMode::REPLACE, to, into, one.kind, part)?;
                one.sent += part.len();
                if part.is_empty() {
                    sending.remove(&(to, into));
                    if !sending.keys().any(|(window, _)| *window == to) {
                        listen(to, EventMask::NO_EVENT)?;
                    }
                }
            }
            // (Also when a window is gone before it has everything.)
            _ => {}
        }
    }
    Ok(connection.flush()?)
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
    let window = unseen_window(&connection, &root)?;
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

fn unseen_window(connection: &RustConnection, root: &Root) -> Result<Window> {
    let window = connection.generate_id()?;
    let options = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    let kind = WindowClass::INPUT_ONLY;
    connection
        .create_window(0, window, root.root, 0, 0, 1, 1, 0, kind, 0, &options)?
        .check()?;
    Ok(window)
}

fn next(connection: &RustConnection, end: Instant) -> Result<Event> {
    loop {
        if let Some(event) = connection.poll_for_event()? {
            return Ok(event);
        }
        wait(connection.stream(), end)?;
    }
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
            match next(&self.connection, end)? {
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
                match next(&self.connection, end)? {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// More than one request holds arrives whole, and what keeps it ends when something else is copied.
    #[test]
    #[ignore = "needs an X server, and takes its clipboard"]
    fn keeps_a_large_picture_until_the_next_copy() {
        let keeper = |kind: &'static str, length: usize| {
            let (kept, wait) = mpsc::channel();
            let keeper = std::thread::spawn(move || {
                keep_on_x11(kind, vec![7; length], || kept.send(()).unwrap())
            });
            wait.recv().unwrap();
            keeper
        };
        let on_it = || on_x11().unwrap();
        let picture = |size| Format {
            name: "image/png".into(),
            size: Some(size),
        };
        let first = keeper("image/png", 40_000_001);
        assert_eq!(on_it(), [picture(40_000_001)]);
        let second = keeper("image/png", 1000);
        first.join().unwrap().unwrap();
        assert_eq!(on_it(), [picture(1000)]);
        let third = keeper(TEXT, 5);
        second.join().unwrap().unwrap();
        assert_eq!(on_it().len(), 3);
        assert!(!third.is_finished());
    }

    /// The file managers of Xfce, Cinnamon and MATE look for a name of their own.
    #[test]
    #[ignore = "needs an X server, and takes its clipboard"]
    fn a_file_can_be_pasted_in_every_file_manager() {
        let (kept, wait) = mpsc::channel();
        std::thread::spawn(move || {
            keep_on_x11(FILES, b"file:///a".to_vec(), || kept.send(()).unwrap())
        });
        wait.recv().unwrap();
        let formats = on_x11().unwrap().into_iter();
        let formats: Vec<_> = formats.map(|format| (format.name, format.size)).collect();
        let wanted = [(FILES, 9), ("x-special/gnome-copied-files", 14)];
        assert_eq!(formats, wanted.map(|(name, size)| (name.into(), Some(size))));
    }
}
