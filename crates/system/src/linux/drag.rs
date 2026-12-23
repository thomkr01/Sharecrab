//! Dragging files into another program on X11, by its drag protocol (XDND 5).
//! GPUI has this only for Wayland. The pointer is asked where it is and not
//! taken: it belongs to the window in which the drag began, until the button is up.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use x11rb::{
    CURRENT_TIME,
    connection::Connection,
    protocol::{
        Event,
        shape::{ConnectionExt as _, SK, SO},
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ClipOrdering, ConfigureWindowAux,
            ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ImageFormat, KeyButMask,
            PropMode, SELECTION_NOTIFY_EVENT, Screen as Root, SelectionNotifyEvent,
            SelectionRequestEvent, StackMode, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{
    Session,
    portal::address_of,
    session,
    x11::{code_of, is_down},
};
use crate::Can;

const VERSION: u32 = 5;
/// How often the pointer is looked at.
const PAUSE: Duration = Duration::from_millis(8);
/// How long a program may take to answer, and to fetch the names of the files.
const ANSWER: Duration = Duration::from_secs(1);
const FETCH: Duration = Duration::from_secs(10);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware, XdndSelection, XdndEnter, XdndPosition, XdndStatus,
        XdndLeave, XdndDrop, XdndFinished, XdndActionCopy,
        TARGETS, _NET_WM_PID, _NET_WM_WINDOW_TYPE, _NET_WM_WINDOW_TYPE_DND,
        FILES: b"text/uri-list",
    }
}

/// Whether the drag starts here. On Wayland it starts in GPUI.
pub fn can() -> Can {
    match session() {
        Some(Session::X11) => Can::Yes,
        _ => Can::No,
    }
}

/// Offers `files` to the windows under the pointer, for copying, until the left button is let go or
/// Esc is pressed. Our own windows get no offer. Outside them, `picture` follows the pointer, this far
/// from it. Whether a program took the files.
pub fn offer(files: &[PathBuf], picture: Option<(RgbaImage, i16)>) -> Result<bool> {
    if can() != Can::Yes {
        bail!("GPUI starts the drag on this desktop");
    }
    let (connection, screen) = x11rb::connect(None)?;
    let screen = connection.setup().roots[screen].clone();
    let root = screen.root;
    let escape = code_of(&connection, "Escape")?;
    let source = connection.generate_id()?;
    let (kind, aux) = (WindowClass::INPUT_ONLY, CreateWindowAux::new());
    connection.create_window(0, source, root, 0, 0, 1, 1, 0, kind, 0, &aux)?;
    let atoms = Atoms::new(&connection)?.reply()?;
    connection.set_selection_owner(source, atoms.XdndSelection, CURRENT_TIME)?;
    let names = files.iter().map(|file| address_of(file) + "\r\n").collect();
    // (A drag works without its picture.)
    let picture = picture.and_then(|(picture, away)| {
        let window = window_with(&connection, &screen, &atoms, &picture).ok()?;
        Some(Beside { window, away })
    });
    let drag = Drag {
        connection,
        root,
        source,
        atoms,
        names,
        picture,
    };
    drag.run(escape)
}

/// A window with this picture, not shown yet. The pointer goes through it.
fn window_with(
    connection: &RustConnection,
    screen: &Root,
    atoms: &Atoms,
    picture: &RgbaImage,
) -> Result<Window> {
    let mut visuals = screen
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals);
    let own = visuals.find(|visual| visual.visual_id == screen.root_visual);
    let usual = own.is_some_and(|visual| visual.red_mask == 0xff_0000);
    ensure!(usual && screen.root_depth == 24, "unusual colours");
    let (width, height) = (picture.width() as u16, picture.height() as u16);
    // White under what is clear: not every X11 desktop has windows that can be seen through.
    let over_white = |colour: u8, alpha: u8| {
        ((u32::from(colour) * u32::from(alpha) + 255 * (255 - u32::from(alpha))) / 255) as u8
    };
    let pixels = picture.pixels().flat_map(|pixel| {
        let [r, g, b, a] = pixel.0;
        [over_white(b, a), over_white(g, a), over_white(r, a), 0]
    });
    let pixels: Vec<u8> = pixels.collect();

    let (store, brush, window) = (
        connection.generate_id()?,
        connection.generate_id()?,
        connection.generate_id()?,
    );
    connection.create_pixmap(24, store, screen.root, width, height)?;
    connection.create_gc(brush, store, &CreateGCAux::new())?;
    let format = ImageFormat::Z_PIXMAP;
    connection.put_image(format, store, brush, width, height, 0, 0, 0, 24, &pixels)?;
    let look = CreateWindowAux::new()
        .override_redirect(1)
        .background_pixmap(store);
    let class = WindowClass::INPUT_OUTPUT;
    connection.create_window(
        24,
        window,
        screen.root,
        0,
        0,
        width,
        height,
        0,
        class,
        0,
        &look,
    )?;
    connection.free_gc(brush)?;
    connection.free_pixmap(store)?;
    let (what, kind) = (atoms._NET_WM_WINDOW_TYPE, atoms._NET_WM_WINDOW_TYPE_DND);
    connection.change_property32(PropMode::REPLACE, window, what, AtomEnum::ATOM, &[kind])?;
    let order = ClipOrdering::UNSORTED;
    connection
        .shape_rectangles(SO::SET, SK::INPUT, order, window, 0, 0, &[])?
        .check()?;
    Ok(window)
}

/// The window with the picture, and how far it is from the pointer.
struct Beside {
    window: Window,
    away: i16,
}

struct Drag {
    connection: RustConnection,
    root: Window,
    source: Window,
    atoms: Atoms,
    names: String,
    picture: Option<Beside>,
}

/// What is under the pointer.
enum Under {
    /// GPUI draws the picture there.
    Ours,
    Takes(Window, u32),
    Nothing,
}

/// The window that has the offer now.
struct Target {
    window: Window,
    version: u32,
    /// It takes the files at the place it was told last.
    takes: bool,
    /// The place it was told last, and since when it owes an answer to that.
    told: (i16, i16),
    asked: Option<Instant>,
    /// It has fetched the names of the files.
    fetched: bool,
}

impl Drag {
    fn run(&self, escape: Option<u8>) -> Result<bool> {
        let mut target: Option<Target> = None;
        loop {
            while let Some(event) = self.connection.poll_for_event()? {
                self.hear(event, &mut target)?;
            }
            let pointer = self.connection.query_pointer(self.root)?.reply()?;
            let held = pointer.mask.contains(KeyButMask::BUTTON1);
            if held && is_down(&self.connection, escape)? {
                self.leave(target.as_ref())?;
                return Ok(false);
            }
            let at = (pointer.root_x, pointer.root_y);
            if !held {
                return self.drop_on(target, at);
            }
            self.follow(&mut target, at)?;
            std::thread::sleep(PAUSE);
        }
    }

    /// The pointer is here now: the window under it is told, once it has answered the time before.
    fn follow(&self, target: &mut Option<Target>, at: (i16, i16)) -> Result<()> {
        let under = match self.under(at)? {
            Under::Takes(window, version) => Some((window, version)),
            Under::Ours => {
                self.leave(target.as_ref())?;
                *target = None;
                return self.show(None);
            }
            Under::Nothing => None,
        };
        self.show(Some(at))?;
        if under.map(|(window, _)| window) != target.as_ref().map(|target| target.window) {
            self.leave(target.as_ref())?;
            *target = under
                .map(|(window, version)| self.enter(window, version, at))
                .transpose()?;
        } else if let Some(target) = target
            && target.asked.is_none()
            && target.told != at
        {
            self.move_to(target, at)?;
        }
        Ok(())
    }

    /// The picture beside this place, or nowhere.
    fn show(&self, at: Option<(i16, i16)>) -> Result<()> {
        let Some(Beside { window, away }) = self.picture else {
            return Ok(());
        };
        if let Some((x, y)) = at {
            let place = ConfigureWindowAux::new()
                .x(i32::from(x + away))
                .y(i32::from(y + away))
                .stack_mode(StackMode::ABOVE);
            self.connection.configure_window(window, &place)?;
            self.connection.map_window(window)?;
        } else {
            self.connection.unmap_window(window)?;
        }
        Ok(self.connection.flush()?)
    }

    /// The button is up here. A program that has not answered yet gets a moment to do so, before
    /// it is told the last place and after that.
    fn drop_on(&self, mut target: Option<Target>, at: (i16, i16)) -> Result<bool> {
        self.answered(&mut target)?;
        self.follow(&mut target, at)?;
        self.show(None)?;
        self.answered(&mut target)?;
        // Some programs say no until they have looked at the files, and yes when asked again.
        let since = Instant::now();
        while let Some(asked) = target.as_mut().filter(|target| !target.takes)
            && since.elapsed() < ANSWER
        {
            self.move_to(asked, at)?;
            self.answered(&mut target)?;
            std::thread::sleep(5 * PAUSE);
        }
        let Some(taker) = target
            .as_ref()
            .filter(|target| target.takes && target.told == at)
        else {
            self.leave(target.as_ref())?;
            return Ok(false);
        };
        self.tell(taker.window, self.atoms.XdndDrop, [0, CURRENT_TIME, 0, 0])?;
        let since = Instant::now();
        while since.elapsed() < FETCH {
            if let Some(taken) = self.wait(&mut target)? {
                return Ok(taken);
            }
        }
        if target.is_some_and(|target| target.fetched) {
            // It can still be asking the person something, so nothing is said about it.
            return Ok(false);
        }
        bail!("the other program did not take the file")
    }

    fn answered(&self, target: &mut Option<Target>) -> Result<()> {
        while let Some(since) = target.as_ref().and_then(|target| target.asked)
            && since.elapsed() < ANSWER
        {
            self.wait(target)?;
        }
        Ok(())
    }

    fn wait(&self, target: &mut Option<Target>) -> Result<Option<bool>> {
        if let Some(event) = self.connection.poll_for_event()? {
            return self.hear(event, target);
        }
        std::thread::sleep(PAUSE);
        Ok(None)
    }

    /// `Some` once the program under the pointer is done: whether it took the files.
    fn hear(&self, event: Event, target: &mut Option<Target>) -> Result<Option<bool>> {
        match event {
            Event::SelectionRequest(request) => {
                let fetched = self.hand_over(&request)?;
                if let Some(target) = target {
                    target.fetched |= fetched;
                }
            }
            Event::ClientMessage(message) => {
                let data = message.data.as_data32();
                let Some(target) = target.as_mut().filter(|target| target.window == data[0]) else {
                    return Ok(None);
                };
                if message.type_ == self.atoms.XdndStatus {
                    (target.takes, target.asked) = (data[1] & 1 == 1, None);
                } else if message.type_ == self.atoms.XdndFinished {
                    // Before version 5 it does not say how it went.
                    return Ok(Some(target.version < 5 || data[1] & 1 == 1));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    /// The window at this place that takes drags, and its version of the protocol.
    fn under(&self, (x, y): (i16, i16)) -> Result<Under> {
        let mut window = self.root;
        loop {
            // A window can close at any moment.
            let inside = self
                .connection
                .translate_coordinates(self.root, window, x, y)?;
            window = match inside.reply() {
                Ok(inside) if inside.child != x11rb::NONE => inside.child,
                _ => return Ok(Under::Nothing),
            };
            if let Some(version) = self.number(window, self.atoms.XdndAware)? {
                let owner = self.number(window, self.atoms._NET_WM_PID)?;
                return Ok(if owner == Some(std::process::id()) {
                    Under::Ours
                } else {
                    Under::Takes(window, version.min(VERSION))
                });
            }
        }
    }

    fn number(&self, window: Window, name: Atom) -> Result<Option<u32>> {
        let asked = self
            .connection
            .get_property(false, window, name, AtomEnum::ANY, 0, 1)?;
        Ok(asked.reply().ok().and_then(|reply| reply.value32()?.next()))
    }

    fn enter(&self, window: Window, version: u32, at: (i16, i16)) -> Result<Target> {
        let offer = [version << 24, self.atoms.FILES, 0, 0];
        self.tell(window, self.atoms.XdndEnter, offer)?;
        let mut target = Target {
            window,
            version,
            takes: false,
            told: at,
            asked: None,
            fetched: false,
        };
        self.move_to(&mut target, at)?;
        Ok(target)
    }

    fn move_to(&self, target: &mut Target, at: (i16, i16)) -> Result<()> {
        let place = u32::from(at.0 as u16) << 16 | u32::from(at.1 as u16);
        let data = [0, place, CURRENT_TIME, self.atoms.XdndActionCopy];
        (target.told, target.asked) = (at, Some(Instant::now()));
        self.tell(target.window, self.atoms.XdndPosition, data)
    }

    fn leave(&self, target: Option<&Target>) -> Result<()> {
        target.map_or(Ok(()), |target| {
            self.tell(target.window, self.atoms.XdndLeave, [0; 4])
        })
    }

    /// (A window that is gone by now gets nothing, and that is no fault.)
    fn tell(&self, window: Window, what: Atom, [a, b, c, d]: [u32; 4]) -> Result<()> {
        let message = ClientMessageEvent::new(32, window, what, [self.source, a, b, c, d]);
        self.connection
            .send_event(false, window, EventMask::NO_EVENT, message)?
            .ignore_error();
        Ok(self.connection.flush()?)
    }

    /// Answers a program that asks what is dragged. Whether it got the names of the files.
    fn hand_over(&self, request: &SelectionRequestEvent) -> Result<bool> {
        let (window, atoms) = (request.requestor, &self.atoms);
        // An old program names no property and means this one.
        let property = match request.property {
            x11rb::NONE => request.target,
            property => property,
        };
        let connection = &self.connection;
        let replace = PropMode::REPLACE;
        let given = if request.target == atoms.FILES {
            let names = self.names.as_bytes();
            Some(connection.change_property8(replace, window, property, atoms.FILES, names)?)
        } else if request.target == atoms.TARGETS {
            let kinds = [atoms.TARGETS, atoms.FILES];
            Some(connection.change_property32(replace, window, property, AtomEnum::ATOM, &kinds)?)
        } else {
            None
        };
        let given = given.is_some_and(|given| given.check().is_ok());
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: window,
            selection: request.selection,
            target: request.target,
            property: if given { property } else { x11rb::NONE },
        };
        connection
            .send_event(false, window, EventMask::NO_EVENT, answer)?
            .ignore_error();
        connection.flush().context("the drag ended")?;
        Ok(given && request.target == atoms.FILES)
    }
}
