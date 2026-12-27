//! X11: the screen and the keys, asked directly.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use image::RgbaImage;
use x11rb::{
    connection::Connection,
    protocol::{
        ErrorKind, Event,
        randr::ConnectionExt as _,
        res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
        shm::ConnectionExt as _,
        xfixes::{ConnectionExt as _, GetCursorImageReply},
        xkb::{self, ConnectionExt as _},
        xproto::{
            AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask,
            GetPropertyReply, GrabMode, ImageFormat, ImageOrder, ModMask, Screen as Root, Window,
            WindowClass,
        },
    },
    rust_connection::{ReplyError, RustConnection},
};

use super::{film, front};
use crate::{
    APP_ID, Bound, Can, Change, FILLS_SCREEN, Front, Heard, Key, Listening, MAXIMISED, ON_TOP, OtherWindow,
    Picture, Place, Screen, Seen,
};

pub fn connect() -> Result<(RustConnection, Root)> {
    let (connection, number) = x11rb::connect(None)?;
    let root = connection.setup().roots[number].clone();
    Ok((connection, root))
}

pub fn screens() -> Result<Vec<Screen>> {
    let (connection, root) = connect()?;
    screens_of(&connection, &root)
}

/// X11 has one scale for the whole desktop, so a unit is a pixel here.
pub fn screens_of(connection: &RustConnection, root: &Root) -> Result<Vec<Screen>> {
    let monitors = connection
        .randr_get_monitors(root.root, true)?
        .reply()?
        .monitors;
    let mut screens = Vec::new();
    for monitor in monitors {
        let name = connection.get_atom_name(monitor.name)?.reply()?.name;
        let (width, height) = (monitor.width.into(), monitor.height.into());
        screens.push(Screen {
            name: String::from_utf8_lossy(&name).into_owned(),
            place: Place {
                x: monitor.x.into(),
                y: monitor.y.into(),
                width,
                height,
            },
            pixels: (width, height),
        });
    }
    Ok(screens)
}

/// Whether there is an X server, for programs that know only X11. Looking doesn't connect: Wayland
/// desktops start theirs with the first program that needs it.
pub fn is_offered() -> bool {
    let Some(name) = std::env::var_os("DISPLAY").and_then(|name| name.into_string().ok()) else {
        return false;
    };
    let number = name.strip_prefix(':').map(|name| name.split('.').next());
    match number.flatten() {
        Some(number) => Path::new(&format!("/tmp/.X11-unix/X{number}")).exists(),
        // It is on another computer.
        None => !name.is_empty(),
    }
}

/// Whether a compositor mixes see-through windows with what is behind them.
pub fn is_composited(connection: &RustConnection) -> Result<bool> {
    // (Nobody has a second X11 screen any more; more monitors are one.)
    let name = "_NET_WM_CM_S0";
    let atom = connection
        .intern_atom(false, name.as_bytes())?
        .reply()?
        .atom;
    Ok(connection.get_selection_owner(atom)?.reply()?.owner != x11rb::NONE)
}

/// The scale of the desktop: X11 has one for all screens, as the dots of an inch.
pub fn scale(connection: &RustConnection) -> f64 {
    let known = x11rb::resource_manager::new_from_default(connection);
    let dots = known.ok().and_then(|known| {
        let dots = known.get_value::<f64>("Xft.dpi", "");
        dots.ok().flatten()
    });
    (dots.unwrap_or(96.) / 96.).clamp(1., 4.)
}

/// The name of the screen that the person chose as the main one.
pub fn main_screen() -> Result<Option<String>> {
    let (connection, root) = connect()?;
    let monitors = connection.randr_get_monitors(root.root, true)?.reply()?;
    let Some(main) = monitors.monitors.iter().find(|monitor| monitor.primary) else {
        return Ok(None);
    };
    let name = connection.get_atom_name(main.name)?.reply()?.name;
    Ok(Some(String::from_utf8_lossy(&name).into_owned()))
}

/// Other depths are rare, and `pixels` reads only these.
pub fn can() -> bool {
    connect().is_ok_and(|(connection, root)| {
        matches!(root.root_depth, 24 | 32) && screens_of(&connection, &root).is_ok()
    })
}

pub fn picture(pointer: bool) -> Result<Vec<Picture>> {
    let (connection, root) = connect()?;
    // One moment for all screens: nothing else draws while the server is ours.
    // That ends with the connection.
    connection.grab_server()?;
    let screens = screens_of(&connection, &root)?;
    if screens.is_empty() {
        bail!("no screen is on");
    }
    let pointer = pointer.then(|| pointer_now(&connection)).flatten();
    let mut pictures = Vec::new();
    for screen in screens {
        let mut image = pixels(&connection, &root, screen.place)?;
        if let Some(pointer) = &pointer {
            draw(pointer, &mut image, screen.place)?;
        }
        pictures.push(Picture { screen, image });
    }
    Ok(pictures)
}

/// A part of the desktop, without holding the server for it.
pub fn part(place: Place) -> Result<RgbaImage> {
    let (connection, root) = connect()?;
    pixels(&connection, &root, place)
}

/// The pointer as it is now, with red first as our pictures have it. (A server can be without one, such
/// as for touch only.)
fn pointer_now(connection: &RustConnection) -> Option<GetCursorImageReply> {
    let read = || -> Result<GetCursorImageReply> {
        connection.xfixes_query_version(5, 0)?.reply()?;
        let mut image = connection.xfixes_get_cursor_image()?.reply()?;
        for pixel in &mut image.cursor_image {
            let [blue, green, red, alpha] = pixel.to_le_bytes();
            *pixel = u32::from_le_bytes([red, green, blue, alpha]);
        }
        Ok(image)
    };
    read()
        .inspect_err(|error| log::info!("a picture without the pointer: {error:#}"))
        .ok()
}

fn draw(pointer: &GetCursorImageReply, image: &mut RgbaImage, place: Place) -> Result<()> {
    let at = (pointer.x, pointer.y);
    let stride = place.width as usize * 4;
    film::x11::draw_pointer(pointer, at, place, image, stride).context("the pointer")
}

/// Draws the pointer into the picture of this part of the desktop.
pub fn add_pointer(connection: &RustConnection, image: &mut RgbaImage, place: Place) -> Result<()> {
    pointer_now(connection).map_or(Ok(()), |pointer| draw(&pointer, image, place))
}

fn pixels(connection: &RustConnection, root: &Root, place: Place) -> Result<RgbaImage> {
    let (mut picture, clear) = read(connection, root.root, place)?;
    if clear {
        picture.pixels_mut().for_each(|pixel| pixel[3] = 255);
    }
    Ok(picture)
}

/// From so many bytes on, the server writes a picture into memory that it shares with us. For a smaller
/// one, making that memory takes longer than sending the picture.
const LARGE: u32 = 1 << 20;

/// A part of a window or of a kept picture, and whether its fourth byte says how see-through it is.
pub fn read(connection: &RustConnection, from: u32, place: Place) -> Result<(RgbaImage, bool)> {
    let Place {
        x,
        y,
        width,
        height,
    } = place;
    let (x, y, across, down) = (
        x.try_into()?,
        y.try_into()?,
        width.try_into()?,
        height.try_into()?,
    );
    let format = ImageFormat::Z_PIXMAP;
    let row = width.checked_mul(4).context("the X11 picture is too wide")?;
    let size = row.checked_mul(height);
    let size = size.context("the X11 picture is too large")?;
    let through_memory = || -> Result<_> {
        let shared = film::x11::Shared::new(connection, size)?;
        let (mask, to) = (u32::MAX, shared.segment);
        let image = connection
            .shm_get_image(from, x, y, across, down, mask, format.into(), to, 0)?
            .reply()?;
        connection.shm_detach(to)?;
        Ok((image.depth, shared.memory))
    };
    let shared = (size >= LARGE).then(through_memory).and_then(|read| {
        read.inspect_err(|error| log::info!("no memory shared with X11: {error:#}"))
            .ok()
    });
    let sent;
    let (depth, data) = match &shared {
        Some((depth, memory)) => (*depth, &memory[..]),
        None => {
            sent = connection
                .get_image(format, from, x, y, across, down, u32::MAX)?
                .reply()?;
            (sent.depth, &sent.data[..])
        }
    };
    let setup = connection.setup();
    let bits = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth);
    let usual = bits.is_some_and(|format| format.bits_per_pixel == 32)
        && matches!(depth, 24 | 32)
        && setup.image_byte_order == ImageOrder::LSB_FIRST;
    if !usual {
        bail!(
            "this X11 screen has {depth} bits of colour, 24 are needed"
        );
    }
    let data = data.get(..size as usize);
    let data = data.context("the X11 picture is too short")?;
    let clear = depth == 32;
    let mut picture = RgbaImage::new(width, height);
    let row = row as usize;
    sharecrab_cores::rows(&mut picture, row, |first, into| {
        let from = &data[first * row..][..into.len()];
        if clear {
            let into = into.as_chunks_mut().0.iter_mut();
            for (into, &[b, g, r, a]) in into.zip(from.as_chunks().0) {
                *into = [r, g, b, a];
            }
        } else {
            sharecrab_cores::copy_swapped(from, into);
        }
    });
    Ok((picture, clear))
}

/// `CTRL+SHIFT+4` as modifiers and the name of the key.
fn split(press: &str) -> Result<(ModMask, &str)> {
    let (before, name) = press.rsplit_once('+').unwrap_or(("", press));
    let mut modifiers = ModMask::from(0u16);
    for modifier in before.split('+').filter(|part| !part.is_empty()) {
        modifiers |= match modifier {
            "CTRL" => ModMask::CONTROL,
            "SHIFT" => ModMask::SHIFT,
            "ALT" => ModMask::M1,
            "LOGO" => ModMask::M4,
            _ => bail!("{modifier} is no modifier"),
        };
    }
    Ok((modifiers, name))
}

/// The number X11 has for a key name.
fn symbol(name: &str) -> Option<u32> {
    let mut letters = name.chars();
    if let (Some(letter), None) = (letters.next(), letters.next()) {
        return letter
            .is_ascii_graphic()
            .then(|| letter.to_ascii_lowercase().into());
    }
    if let Some(number) = name
        .strip_prefix('F')
        .and_then(|number| number.parse::<u32>().ok())
    {
        return (1..=24).contains(&number).then(|| 0xffbd + number);
    }
    Some(match name {
        "Print" => 0xff61,
        "Pause" => 0xff13,
        "Scroll_Lock" => 0xff14,
        "Insert" => 0xff63,
        "Delete" => 0xffff,
        "Home" => 0xff50,
        "End" => 0xff57,
        "Prior" => 0xff55,
        "Next" => 0xff56,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "space" => 0x20,
        "Return" => 0xff0d,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "BackSpace" => 0xff08,
        _ => return None,
    })
}

pub fn code_of(connection: &RustConnection, name: &str) -> Result<Option<u8>> {
    let symbol = symbol(name).with_context(|| format!("{name} is no key name"))?;
    let (first, last) = (
        connection.setup().min_keycode,
        connection.setup().max_keycode,
    );
    let map = connection
        .get_keyboard_mapping(first, last - first + 1)?
        .reply()?;
    let codes = (first..=last).zip(map.keysyms.chunks_exact(map.keysyms_per_keycode.into()));
    // Without a modifier first: the key that types a 4, not the one that types it with shift.
    let codes: Vec<_> = codes.collect();
    let on_level = |level: usize| {
        codes
            .iter()
            .find(|(_, symbols)| symbols.get(level) == Some(&symbol))
            .map(|(code, _)| *code)
    };
    Ok((0..map.keysyms_per_keycode.into()).find_map(on_level))
}

/// Whether this key is held now.
pub fn is_down(connection: &RustConnection, key: Option<u8>) -> Result<bool> {
    let down = connection.query_keymap()?.reply()?.keys;
    Ok(key.is_some_and(|key| down[usize::from(key / 8)] & (1 << (key % 8)) != 0))
}

/// All modifiers a hotkey can have.
const ALL: u16 = 0b100_1101;

/// Caps lock and num lock count as modifiers, and hotkeys work with them on.
fn with_locks(modifiers: ModMask) -> [ModMask; 4] {
    let (caps, num) = (ModMask::LOCK, ModMask::M2);
    [
        modifiers,
        modifiers | caps,
        modifiers | num,
        modifiers | caps | num,
    ]
}

struct Grab {
    code: u8,
    modifiers: ModMask,
}

struct Stop {
    stopped: Arc<AtomicBool>,
    connection: Arc<RustConnection>,
    window: Window,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        // Wakes the thread, which waits for the next event.
        let wake = ClientMessageEvent::new(32, self.window, AtomEnum::NOTICE, [0u32; 5]);
        let sent = self
            .connection
            .send_event(false, self.window, EventMask::NO_EVENT, wake);
        if sent.is_ok() && self.connection.flush().is_ok() {
            let _ = self.thread.take().map(JoinHandle::join);
        }
    }
}

pub fn listen(keys: &[Key], heard: impl Fn(Heard) + Send + 'static) -> Result<Listening> {
    let (connection, root) = connect()?;
    connection.xkb_use_extension(1, 0)?.reply()?;
    // While a key is held, X11 repeats press and release. With this it repeats
    // only the press, so a held key can be told from a new press.
    let repeat = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
    let keyboard = xkb::ID::USE_CORE_KBD.into();
    let none = xkb::BoolCtrl::default();
    connection
        .xkb_per_client_flags(keyboard, repeat, repeat, none, none, none)?
        .reply()?;
    // Before the keys are looked up, so that no change of the layout is missed. (X11 has an event of
    // its own for it, but doesn't send that to a program that uses this extension.)
    let changes = xkb::EventType::MAP_NOTIFY | xkb::EventType::NEW_KEYBOARD_NOTIFY;
    let (of, all) = (xkb::MapPart::KEY_SYMS, xkb::SelectEventsAux::new());
    connection
        .xkb_select_events(keyboard, xkb::EventType::default(), changes, of, of, &all)?
        .check()?;

    let mut looked_up = Vec::new();
    let mut grabs = Vec::new();
    let mut bound = Vec::new();
    for key in keys {
        let (modifiers, name) = split(&key.press)?;
        let code = code_of(&connection, name)?;
        looked_up.push((name.to_owned(), code));
        let Some(code) = code else {
            bound.push(Bound::NoKey);
            continue;
        };
        let mut taken = false;
        for modifiers in with_locks(modifiers) {
            let mode = GrabMode::ASYNC;
            let asked = connection.grab_key(false, root.root, modifiers, code, mode, mode)?;
            match asked.check() {
                Ok(()) => {}
                Err(ReplyError::X11Error(error)) if error.error_kind == ErrorKind::Access => {
                    taken = true
                }
                Err(error) => return Err(error.into()),
            }
        }
        if taken {
            for modifiers in with_locks(modifiers) {
                connection.ungrab_key(code, root.root, modifiers)?;
            }
        } else {
            grabs.push((Grab { code, modifiers }, key.id.clone()));
        }
        bound.push(if taken {
            Bound::Taken
        } else {
            Bound::Works(key.press.clone())
        });
    }

    // Only to be woken through.
    let window = connection.generate_id()?;
    let aux = CreateWindowAux::new();
    connection.create_window(
        0,
        window,
        root.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &aux,
    )?;
    connection.flush()?;

    let connection = Arc::new(connection);
    let stopped = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new().name("hotkeys".into()).spawn({
        let (connection, stopped) = (connection.clone(), stopped.clone());
        move || {
            // X11 sends the events of all keys here from the press of a hotkey
            // until that same key is up.
            let mut first = None;
            // The last hotkey, which repeats while it is down.
            let mut held = None;
            let (mut changed, mut told) = (false, false);
            loop {
                let event = match connection.poll_for_event() {
                    // One change comes as many events, and most move none of these keys: looked at
                    // after the last of them.
                    Ok(None) if changed => {
                        changed = false;
                        let is_elsewhere = |(name, code): &(String, _)| {
                            code_of(&connection, name).ok() != Some(*code)
                        };
                        if !told && looked_up.iter().any(is_elsewhere) {
                            told = true;
                            heard(Heard::Moved);
                        }
                        continue;
                    }
                    Ok(None) => connection.wait_for_event(),
                    Ok(Some(event)) => Ok(event),
                    Err(error) => Err(error),
                };
                let Ok(event) = event else { break };
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                match event {
                    Event::XkbMapNotify(_) | Event::XkbNewKeyboardNotify(_) => changed = true,
                    Event::KeyPress(press) if held != Some(press.detail) => {
                        first.get_or_insert(press.detail);
                        let state = u16::from(press.state) & ALL;
                        let hit = grabs.iter().find(|(grab, _)| {
                            grab.code == press.detail && u16::from(grab.modifiers) == state
                        });
                        if let Some((_, id)) = hit {
                            held = Some(press.detail);
                            heard(Heard::Pressed(id));
                        }
                    }
                    Event::KeyRelease(release) if first == Some(release.detail) => {
                        (first, held) = (None, None);
                    }
                    Event::KeyRelease(release) if held == Some(release.detail) => held = None,
                    _ => {}
                }
            }
            heard(Heard::Ended);
        }
    })?;
    let stop = Stop {
        stopped,
        connection,
        window,
        thread: Some(thread),
    };
    Ok(Listening {
        keys: bound,
        _until_dropped: Box::new(stop),
    })
}

/// Reads what windows say about themselves.
pub struct Asking {
    connection: RustConnection,
    root: Window,
}

impl Asking {
    pub fn new() -> Result<Self> {
        let (connection, root) = connect()?;
        Ok(Self {
            connection,
            root: root.root,
        })
    }

    fn atom(&self, name: &str) -> Result<u32> {
        let atom = self.connection.intern_atom(false, name.as_bytes())?;
        Ok(atom.reply()?.atom)
    }

    fn property(&self, window: Window, name: u32) -> Result<GetPropertyReply> {
        let any = AtomEnum::ANY;
        let value = self
            .connection
            .get_property(false, window, name, any, 0, 1024)?;
        Ok(value.reply()?)
    }

    fn numbers(&self, window: Window, name: &str) -> Result<Vec<u32>> {
        let value = self.property(window, self.atom(name)?)?;
        Ok(value.value32().map(Iterator::collect).unwrap_or_default())
    }

    fn number(&self, window: Window, name: &str) -> Result<Option<u32>> {
        Ok(self.numbers(window, name)?.first().copied())
    }

    fn text(&self, window: Window, name: u32) -> Result<String> {
        let value = self.property(window, name)?.value;
        Ok(String::from_utf8_lossy(&value)
            .trim_end_matches('\0')
            .into())
    }

    pub fn front(&self) -> Result<Option<Window>> {
        let front = self.number(self.root, "_NET_ACTIVE_WINDOW")?;
        Ok(front.filter(|window| *window != x11rb::NONE))
    }

    /// The number of the program's process, as the X server knows it: not every program tells it. The one that the
    /// window tells means something only for a program on this computer, and not for one in a box of its own
    /// (Flatpak), which counts its processes by itself. For a window from another computer the server knows only
    /// what brings it here (ssh). But this computer can have another name for a program than for the others (a box
    /// of its own, a new name since it started): one that tells the server's number itself runs here.
    fn process(&self, window: Window) -> Result<Option<u32>> {
        let whose = ClientIdSpec {
            client: window,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        // (An X server without this extension answers with an error.)
        let known = self.connection.res_query_client_ids(&[whose]);
        let known = known.ok().and_then(|known| known.reply().ok());
        let known = known.and_then(|known| known.ids.first()?.value.first().copied());
        let known = known.filter(|process| *process > 0);
        let told = self.number(window, "_NET_WM_PID")?;
        let machine = self.text(window, AtomEnum::WM_CLIENT_MACHINE.into())?;
        let here = std::fs::read_to_string("/proc/sys/kernel/hostname")?;
        if machine == here.trim() {
            return Ok(known.or(told));
        }
        Ok(known.filter(|_| machine.is_empty() || told == known))
    }

    /// Whether it is this window, or a dialog of it.
    fn is_part_of(&self, mut window: Option<Window>, whole: Window) -> Result<bool> {
        // (Two windows can name each other.)
        for _ in 0..8 {
            match window {
                Some(window) if window == whole => return Ok(true),
                Some(part) => window = self.number(part, "WM_TRANSIENT_FOR")?,
                None => break,
            }
        }
        Ok(false)
    }

    /// Asks the window manager for something about this window.
    fn wish(&self, id: &str, what: &str, with: [u32; 5]) -> Result<Window> {
        let window = id.parse().context("no window has this number")?;
        let shown = self.connection.get_window_attributes(window)?.reply();
        shown.context("that window is gone")?;
        let message = ClientMessageEvent::new(32, window, self.atom(what)?, with);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.connection
            .send_event(false, self.root, mask, message)?
            .check()?;
        Ok(window)
    }

    fn name(&self, window: Window) -> Result<Front> {
        let mut title = self.text(window, self.atom("_NET_WM_NAME")?)?;
        if title.is_empty() {
            title = self.text(window, AtomEnum::WM_NAME.into())?;
        }
        let program = match self.process(window)?.and_then(front::program_of) {
            Some(program) => program,
            // The first of the two names a window carries for its kind.
            None => self
                .text(window, AtomEnum::WM_CLASS.into())?
                .split('\0')
                .next()
                .unwrap_or_default()
                .into(),
        };
        Ok(Front { program, title })
    }

    /// Everything that is known about a window, for the person to read.
    pub fn seen(&self, window: Window, place: Place, front: bool) -> Result<Seen> {
        let Front { program, title } = self.name(window)?;
        // Two names: the one of this window, and the one of its kind.
        let kind = self.text(window, AtomEnum::WM_CLASS.into())?;
        let size = self.connection.get_geometry(window)?.reply()?;
        let parts = self.connection.query_tree(window)?.reply()?.children.len();
        let owner = self.number(window, "WM_TRANSIENT_FOR")?;
        let owner = owner.filter(|owner| ![x11rb::NONE, self.root].contains(owner));
        let owner = owner.and_then(|owner| Some((shown_id(owner), self.name(owner).ok()?.title)));
        let states = self.numbers(window, "_NET_WM_STATE")?;
        let is = |name: &str| Ok::<_, anyhow::Error>(states.contains(&self.atom(name)?));
        let everywhere = self.number(window, "_NET_WM_DESKTOP")? == Some(u32::MAX);
        Ok(Seen {
            id: shown_id(window),
            program,
            title,
            kind: kind.replace('\0', ", "),
            process: self.process(window)?,
            place,
            inside: Some((size.width.into(), size.height.into())),
            front,
            states: Seen::those(&[
                (
                    is("_NET_WM_STATE_MAXIMIZED_VERT")? && is("_NET_WM_STATE_MAXIMIZED_HORZ")?,
                    MAXIMISED,
                ),
                (is(state_of(Change::Borderless))?, FILLS_SCREEN),
                (is(state_of(Change::OnTop))?, ON_TOP),
                (is("_NET_WM_STATE_BELOW")?, "always below"),
                (is("_NET_WM_STATE_SKIP_TASKBAR")?, "not on the taskbar"),
                (is("_NET_WM_STATE_MODAL")?, "keeps its owner waiting"),
                (everywhere, "on every workspace"),
            ]),
            owner,
            parts: Some(parts),
        })
    }

    /// Whether it is a panel or the desktop itself.
    fn is_of_the_desktop(&self, window: Window) -> Result<bool> {
        let kinds = self.numbers(window, "_NET_WM_WINDOW_TYPE")?;
        Ok(kinds.contains(&self.atom("_NET_WM_WINDOW_TYPE_DESKTOP")?) || kinds.contains(&self.atom("_NET_WM_WINDOW_TYPE_DOCK")?))
    }

    /// A window of another program that the person works with, not a panel or the desktop.
    fn other(&self, window: Window, front: Option<Window>) -> Result<Option<OtherWindow>> {
        if self.is_of_the_desktop(window)? {
            return Ok(None);
        }
        // Its process is told only for windows that also name their computer.
        let names = self.text(window, AtomEnum::WM_CLASS.into())?;
        let own = self.process(window)? == Some(std::process::id());
        if own || names.split('\0').any(|name| name == APP_ID) {
            return Ok(None);
        }
        let states = self.numbers(window, "_NET_WM_STATE")?;
        let is = |change| Ok::<_, anyhow::Error>(states.contains(&self.atom(state_of(change))?));
        let Front { program, title } = self.name(window)?;
        Ok(Some(OtherWindow {
            id: window.to_string(),
            program,
            title,
            front: front == Some(window),
            on_top: is(Change::OnTop)?,
            borderless: is(Change::Borderless)?,
        }))
    }
}

/// As the programs of X11 write it.
fn shown_id(window: Window) -> String {
    format!("0x{window:X}")
}

/// The window in front, as the window manager names it. The desktop and its panels are none.
pub fn front() -> Result<Front> {
    let asking = Asking::new()?;
    match asking.front()? {
        Some(window) if !asking.is_of_the_desktop(window)? => asking.name(window),
        _ => Ok(Front::default()),
    }
}

/// The windows of other programs, the front one first.
pub fn others() -> Result<Vec<OtherWindow>> {
    let asking = Asking::new()?;
    let front = asking.front()?;
    let mut windows = asking.numbers(asking.root, "_NET_CLIENT_LIST_STACKING")?;
    if windows.is_empty() {
        // Not each window manager tells the order.
        windows = asking.numbers(asking.root, "_NET_CLIENT_LIST")?;
    }
    // A window can close at any moment, and then only it is missing.
    let others = windows.into_iter().rev().filter_map(|window| {
        let other = asking.other(window, front);
        other.ok().flatten()
    });
    Ok(others.collect())
}

/// What the window manager calls it.
fn state_of(change: Change) -> &'static str {
    match change {
        Change::OnTop => "_NET_WM_STATE_ABOVE",
        Change::Borderless => "_NET_WM_STATE_FULLSCREEN",
    }
}

pub fn can_change(change: Change) -> Can {
    let known = Asking::new().and_then(|asking| {
        let known = asking.numbers(asking.root, "_NET_SUPPORTED")?;
        Ok(known.contains(&asking.atom(state_of(change))?))
    });
    if known.unwrap_or(false) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Asks the window manager to change a window.
pub fn change(id: &str, change: Change, on: bool) -> Result<()> {
    let asking = Asking::new()?;
    // The last number says that the person asks, not a program by itself.
    let what = [on.into(), asking.atom(state_of(change))?, 0, 2, 0];
    asking.wish(id, "_NET_WM_STATE", what).map(|_| ())
}

/// The window manager also brings it back if it is minimised. A dialog of the window can come to the
/// front instead of it, and some windows never do: so this waits only so long. Gives back its number
/// as [`Asking::seen`] writes it.
pub fn raise(id: &str, longest: Duration) -> Result<String> {
    let asking = Asking::new()?;
    let window = asking.wish(id, "_NET_ACTIVE_WINDOW", [2, x11rb::CURRENT_TIME, 0, 0, 0])?;
    let end = Instant::now() + longest;
    while Instant::now() < end && !asking.is_part_of(asking.front()?, window)? {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(shown_id(window))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use x11rb::{
        protocol::{
            xproto::{KEY_PRESS_EVENT, KEY_RELEASE_EVENT, PropMode},
            xtest::ConnectionExt as _,
        },
        wrapper::ConnectionExt as _,
    };

    use super::*;

    #[test]
    fn a_hotkey_is_read_as_it_is_written() {
        let (modifiers, name) = split("CTRL+SHIFT+4").unwrap();
        assert_eq!((modifiers, name), (ModMask::CONTROL | ModMask::SHIFT, "4"));
        assert_eq!(split("Print").unwrap(), (ModMask::from(0u16), "Print"));
        assert!(split("HYPER+a").is_err());
        assert_eq!(symbol("F12"), Some(0xffc9));
        assert_eq!(symbol("S"), Some(u32::from('s')));
        assert_eq!(symbol("F0"), None);
        assert_eq!(symbol("Nonsense"), None);
    }

    /// One unknown name would stop every hotkey, so these are all the names that the app gives.
    #[test]
    fn every_key_of_the_app_is_known() {
        for name in [
            "Print",
            "Pause",
            "Scroll_Lock",
            "Insert",
            "Home",
            "End",
            "Prior",
            "Next",
            "F24",
            "0",
            "z",
        ] {
            assert!(symbol(name).is_some(), "{name}");
        }
    }

    /// A picture in shared memory is the one that the server sends.
    /// Run it on a server of its own: `xvfb-run cargo test -p sharecrab-linux -- --ignored shared`.
    #[test]
    #[ignore = "it draws on the X11 desktop"]
    fn a_shared_picture_is_the_one_that_is_sent() {
        let (connection, root) = connect().unwrap();
        let (width, height) = (640, 480);
        assert!(width * height * 4 >= LARGE);
        let kept = connection.generate_id().unwrap();
        let (across, down) = (width as u16, height as u16);
        connection
            .create_pixmap(root.root_depth, kept, root.root, across, down)
            .unwrap();
        let pen = connection.generate_id().unwrap();
        connection.create_gc(pen, kept, &Default::default()).unwrap();
        let drawn: Vec<u8> = (0..width * 4 * 40).map(|i| (i * 31 % 251) as u8).collect();
        for y in (0..height as i16).step_by(40) {
            let from = y as usize;
            let part = [&drawn[from..], &drawn[..from]].concat();
            let format = ImageFormat::Z_PIXMAP;
            connection
                .put_image(format, kept, pen, across, 40, 0, y, 0, root.root_depth, &part)
                .unwrap()
                .check()
                .unwrap();
        }
        let part = |y, height| {
            let place = Place { x: 0, y, width, height };
            read(&connection, kept, place).unwrap().0.into_raw()
        };
        film::x11::Shared::new(&connection, LARGE).unwrap();
        let sent: Vec<u8> = (0..4).flat_map(|n| part(n * 120, 120)).collect();
        assert!(part(0, height) == sent);
    }

    /// Run it on a server of its own: `xvfb-run cargo test -p sharecrab-linux -- --ignored layout`.
    #[test]
    #[ignore = "it changes the keyboard of the X11 desktop, and needs setxkbmap"]
    fn a_hotkey_follows_the_layout_of_the_keyboard() {
        let layout = |name: &str| {
            let done = std::process::Command::new("setxkbmap").arg(name).status();
            assert!(done.unwrap().success());
        };
        let (presser, root) = connect().unwrap();
        // Presses the key that types an A now, and gives back which it is.
        let press_a = || {
            let code = code_of(&presser, "a").unwrap().unwrap();
            for up_or_down in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
                presser
                    .xtest_fake_input(up_or_down, code, 0, root.root, 0, 0, 0)
                    .unwrap();
            }
            presser.flush().unwrap();
            code
        };
        let keys = ["a", "Print"].map(|press| Key {
            id: press.into(),
            about: String::new(),
            press: press.into(),
        });
        let (tell, told) = channel();
        let ask = || {
            let tell = tell.clone();
            let heard = move |heard: Heard| {
                let _ = tell.send(match heard {
                    Heard::Pressed(id) => format!("pressed {id}"),
                    other => format!("{other:?}"),
                });
            };
            listen(&keys, heard).unwrap()
        };
        let next = || told.recv_timeout(Duration::from_secs(20)).ok();
        let nothing = || told.recv_timeout(Duration::from_secs(1)).is_err();

        layout("us");
        let mut listening = ask();
        let mut last = press_a();
        assert_eq!(next().as_deref(), Some("pressed a"));
        for name in ["fr", "us", "fr"] {
            layout(name);
            assert_eq!(next().as_deref(), Some("Moved"), "{name}");
            assert!(nothing(), "a layout tells once");
            drop(listening);
            listening = ask();
            assert!(
                listening
                    .keys
                    .iter()
                    .all(|key| matches!(key, Bound::Works(_)))
            );
            let code = press_a();
            assert_ne!(code, last);
            last = code;
            assert_eq!(next().as_deref(), Some("pressed a"), "{name}");
        }
        // The keys stay where they are in these.
        layout("be");
        layout("fr");
        assert!(nothing());
        // It ends also right after a change.
        layout("us");
        drop(listening);
    }

    /// Run it on a server of its own: `xvfb-run cargo test -p sharecrab-linux -- --ignored elsewhere`.
    #[test]
    #[ignore = "it opens windows on the X11 desktop"]
    fn a_window_from_elsewhere_has_no_process_here() {
        let asking = Asking::new().unwrap();
        let here = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        let own = std::process::id();
        for (machine, told, process) in [
            ("another.computer", None, None),
            ("another.computer", Some(own + 1), None),
            ("another.computer", Some(own), Some(own)),
            (here.trim(), None, Some(own)),
            ("", None, Some(own)),
        ] {
            let window = asking.connection.generate_id().unwrap();
            asking.connection.create_window(0, window, asking.root, 0, 0, 9, 9, 0, WindowClass::INPUT_ONLY, 0, &Default::default()).unwrap();
            asking.connection.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLIENT_MACHINE, AtomEnum::STRING, machine.as_bytes()).unwrap();
            if let Some(told) = told {
                let name = asking.connection.intern_atom(false, b"_NET_WM_PID").unwrap().reply().unwrap().atom;
                asking.connection.change_property32(PropMode::REPLACE, window, name, AtomEnum::CARDINAL, &[told]).unwrap();
            }
            assert_eq!(asking.process(window).unwrap(), process, "{machine}");
        }
    }
}
