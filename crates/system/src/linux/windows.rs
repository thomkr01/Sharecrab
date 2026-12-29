//! The windows of other programs: their places, for a click that takes one,
//! and the keyboard for a window of ours that no window manager looks after.
//! Only X11 tells and allows that. Wayland desktops keep both to themselves.

use std::{
    cell::RefCell,
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use wayland_client::Proxy;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use x11rb::{
    NONE,
    connection::Connection,
    protocol::{
        Event,
        xinput::{self, ConnectionExt as _},
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux,
            ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, KeyButMask,
            MapState, StackMode, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

use super::{Session, session, wayland, x11};
use crate::{Above, Can, Place, Screen};

/// Smaller ones are helpers that nobody sees.
const SMALLEST: u32 = 5;

pub fn can() -> Can {
    match session() {
        Some(Session::X11) => Can::Yes,
        _ => Can::No,
    }
}

/// How a window of ours can lie above all others, at a place that we choose. `None` where it can't.
/// It is the same as long as the desktop runs, and is asked only once.
pub fn above() -> Option<Above> {
    static ABOVE: OnceLock<Option<Above>> = OnceLock::new();
    *ABOVE.get_or_init(|| match session()? {
        Session::X11 => Some(Above::X11),
        Session::Wayland if wayland::has(&[ZwlrLayerShellV1::interface().name]) => {
            Some(Above::Layer)
        }
        Session::Wayland => x11::is_offered().then_some(Above::X11),
    })
}

fn only_x11() -> Result<()> {
    if session() != Some(Session::X11) {
        bail!("only X11 tells where the windows are");
    }
    Ok(())
}

/// Some Wayland desktops have an X server that knows our own windows on it, and the pointer while it
/// is over them.
fn only_ours_on_x11() -> Result<()> {
    if above() != Some(Above::X11) {
        bail!("our windows are not on X11");
    }
    Ok(())
}

/// The screens as the X server with our windows has them. On Wayland, it counts in units of its own.
pub fn screens() -> Result<Vec<Screen>> {
    only_ours_on_x11()?;
    x11::screens()
}

/// The windows that the person sees, the front one first, with their frames.
pub fn places() -> Result<Vec<Place>> {
    only_x11()?;
    let windows = Desktop::new()?.windows()?;
    Ok(windows.into_iter().map(|(_, place)| place).collect())
}

/// The place of the window in front. `None` if there is none.
pub fn front() -> Result<Option<Place>> {
    only_x11()?;
    Ok(Desktop::new()?.front()?.map(|(_, place, _)| place))
}

/// The place of a window without its frame. `id`: as [`crate::Seen`] has it.
pub(super) fn inner(id: &str) -> Result<Place> {
    let window = id.strip_prefix("0x").context("not the number of a window")?;
    let window = Window::from_str_radix(window, 16)?;
    let desk = Desktop::new()?;
    let size = desk.connection.get_geometry(window)?.reply()?;
    let corner = desk
        .connection
        .translate_coordinates(window, desk.root, 0, 0)?
        .reply()?;
    Ok(Place {
        x: corner.dst_x.into(),
        y: corner.dst_y.into(),
        width: size.width.into(),
        height: size.height.into(),
    })
}

/// The part of a window that its kept picture has. `None`: all of it. KWin draws the title bar and the edges
/// only on the screen, while it mixes the windows.
pub(super) fn kept_part(id: &str) -> Result<Option<Place>> {
    let desk = Desktop::new()?;
    let Some(&told) = desk.numbers(desk.root, "_NET_SUPPORTING_WM_CHECK")?.first() else {
        return Ok(None);
    };
    let name = desk.connection.get_property(false, told, desk.atom("_NET_WM_NAME")?, AtomEnum::ANY, 0, 64)?;
    // (One that ended without a word can still be named there.)
    let by_kwin = name.reply().is_ok_and(|name| name.value == b"KWin");
    by_kwin.then(|| inner(id)).transpose()
}

/// How long the window manager may take to tell the frame.
const FRAME_TOLD: Duration = Duration::from_millis(200);

/// How wide the frame of a new window will be: left, right, top and bottom. Only an X11 session tells it
/// before the window is there.
pub fn frame() -> Result<[i32; 4]> {
    const NAME: &str = "_NET_FRAME_EXTENTS";
    only_x11()?;
    let desk = Desktop::new()?;
    let window = desk.connection.generate_id()?;
    // It is never shown.
    desk.connection.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        desk.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )?;
    let kind = desk.atom("_NET_REQUEST_FRAME_EXTENTS")?;
    let ask = ClientMessageEvent::new(32, window, kind, [0; 5]);
    let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    desk.connection.send_event(false, desk.root, to, ask)?;
    desk.connection.flush()?;
    let end = Instant::now() + FRAME_TOLD;
    loop {
        let told = desk.numbers(window, NAME)?;
        if told.len() == 4 {
            return Ok(sides(&told));
        }
        if Instant::now() > end {
            bail!("the window manager does not tell the frame of a window");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What panels leave free of this screen of an X server.
pub fn free(screen: &Place) -> Place {
    // One area for all screens together: a panel between two screens is not told.
    let free = Desktop::new().and_then(|desk| desk.numbers(desk.root, "_NET_WORKAREA"));
    match free.as_deref() {
        Ok(&[x, y, width, height, ..]) => {
            let left = screen.x.max(x as i32);
            let top = screen.y.max(y as i32);
            let right = (screen.x + screen.width as i32).min((x + width) as i32);
            let bottom = (screen.y + screen.height as i32).min((y + height) as i32);
            if right > left && bottom > top {
                Place {
                    x: left,
                    y: top,
                    width: (right - left) as u32,
                    height: (bottom - top) as u32,
                }
            } else {
                *screen
            }
        }
        _ => *screen,
    }
}

/// Where the pointer is. On Wayland, where it was over a window of ours the last time.
/// On X11 the connection stays open for the thread that asks, as it can ask often. Elsewhere it would
/// keep an X server running that nothing else needs.
pub fn pointer() -> Result<(i32, i32)> {
    thread_local! {
        static SERVER: RefCell<Option<(RustConnection, usize)>> = const { RefCell::new(None) };
    }
    only_ours_on_x11()?;
    SERVER.with_borrow_mut(|server| {
        let (connection, screen) = match server.take() {
            Some(server) => server,
            None => x11rb::connect(None)?,
        };
        let root = connection.setup().roots[screen].root;
        let at = connection.query_pointer(root)?.reply()?;
        *server = (session() == Some(Session::X11)).then_some((connection, screen));
        Ok((at.root_x.into(), at.root_y.into()))
    })
}

/// Sees each press of a mouse button, or of one key, wherever it is.
pub struct Presses {
    connection: RustConnection,
    root: Window,
    /// The number of the key.
    key: Option<u8>,
    /// Never seen. It goes when the waiting has to end.
    own: Window,
}

impl Presses {
    pub fn watch() -> Result<Self> {
        Self::of(None)
    }

    /// Of the key with this name. It still goes to the program in front too.
    pub fn of_key(name: &str) -> Result<Self> {
        Self::of(Some(name))
    }

    fn of(key: Option<&str>) -> Result<Self> {
        only_ours_on_x11()?;
        let (connection, screen) = x11rb::connect(None)?;
        let key = match key {
            Some(name) => Some(x11::code_of(&connection, name)?.context("there is no such key")?),
            None => None,
        };
        let root = connection.setup().roots[screen].root;
        connection.xinput_xi_query_version(2, 2)?.reply()?;
        let presses = xinput::EventMask {
            deviceid: xinput::Device::ALL_MASTER.into(),
            mask: vec![if key.is_some() {
                xinput::XIEventMask::RAW_KEY_PRESS
            } else {
                xinput::XIEventMask::RAW_BUTTON_PRESS
            }],
        };
        connection
            .xinput_xi_select_events(root, &[presses])?
            .check()?;
        let own = connection.generate_id()?;
        let told = CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        connection
            .create_window(
                0,
                own,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &told,
            )?
            .check()?;
        Ok(Self {
            connection,
            root,
            key,
            own,
        })
    }

    /// Waits for the next one and tells where the pointer is. `None` after `end`.
    pub fn next(&self) -> Result<Option<(i32, i32)>> {
        loop {
            match self.connection.wait_for_event()? {
                Event::XinputRawButtonPress(_) => break,
                Event::XinputRawKeyPress(press)
                    if self.key.map(u32::from) == Some(press.detail) =>
                {
                    break;
                }
                Event::DestroyNotify(_) => return Ok(None),
                _ => {}
            }
        }
        let at = self.connection.query_pointer(self.root)?.reply()?;
        Ok(Some((at.root_x.into(), at.root_y.into())))
    }

    /// From another thread: nobody waits any more.
    pub fn end(&self) {
        // (Without a connection, the waiting ends by itself.)
        let _ = self.connection.destroy_window(self.own);
        let _ = self.connection.flush();
    }
}

/// Tells each new place of the pointer, wherever it is, until `moved` returns false.
pub fn pointer_moves(mut moved: impl FnMut(i32, i32) -> bool) -> Result<()> {
    only_ours_on_x11()?;
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    connection.xinput_xi_query_version(2, 2)?.reply()?;
    let moves = xinput::EventMask {
        deviceid: xinput::Device::ALL_MASTER.into(),
        mask: vec![xinput::XIEventMask::RAW_MOTION],
    };
    connection
        .xinput_xi_select_events(root, &[moves])?
        .check()?;
    loop {
        let at = connection.query_pointer(root)?.reply()?;
        if !moved(at.root_x.into(), at.root_y.into()) {
            return Ok(());
        }
        connection.wait_for_event()?;
        // A fast mouse tells more often than a screen can show.
        std::thread::sleep(Duration::from_millis(8));
        while connection.poll_for_event()?.is_some() {}
    }
}

/// Tells how far the pointer has moved, for as long as the left button is held.
pub fn dragged(from: (i32, i32), mut moved: impl FnMut(i32, i32)) -> Result<()> {
    only_ours_on_x11()?;
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let mut before = from;
    loop {
        let now = connection.query_pointer(root)?.reply()?;
        let at = (i32::from(now.root_x), i32::from(now.root_y));
        if at != before {
            before = at;
            moved(at.0 - from.0, at.1 - from.1);
        }
        if !now.mask.contains(KeyButMask::BUTTON1) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

pub(super) struct Desktop {
    connection: RustConnection,
    root: Window,
}

impl Desktop {
    pub fn new() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        Ok(Self {
            root: connection.setup().roots[screen].root,
            connection,
        })
    }

    /// The windows that the person sees, the front one first, with their frames.
    pub fn windows(&self) -> Result<Vec<(Window, Place)>> {
        let current = self.numbers(self.root, "_NET_CURRENT_DESKTOP")?;
        // From the back to the front. A window manager can also tell the order,
        // but not each one does that at all times.
        let layers = self.connection.query_tree(self.root)?.reply()?.children;
        let mut places = Vec::new();
        for window in self.numbers(self.root, "_NET_CLIENT_LIST")? {
            // A window can close at any moment, and then only it is missing.
            let place = self.place(window, current.first().copied());
            if let (Ok(Some(place)), Ok(frame)) = (place, self.outermost(window)) {
                let layer = layers.iter().position(|layer| *layer == frame);
                places.push((layer, window, place));
            }
        }
        places.sort_by_key(|(layer, ..)| std::cmp::Reverse(*layer));
        let places = places.into_iter();
        Ok(places.map(|(_, window, place)| (window, place)).collect())
    }

    /// The window in front, its place, and how far its own shadow goes: left, right, top and bottom.
    pub fn front(&self) -> Result<Option<(Window, Place, [i32; 4])>> {
        let front = self.numbers(self.root, "_NET_ACTIVE_WINDOW")?;
        let Some(&window) = front.first().filter(|window| **window != NONE) else {
            return Ok(None);
        };
        let shadow = sides(&self.numbers(window, "_GTK_FRAME_EXTENTS")?);
        let place = self.place(window, None)?;
        Ok(place.map(|place| (window, place, shadow)))
    }

    fn atom(&self, name: &str) -> Result<Atom> {
        Ok(self
            .connection
            .intern_atom(false, name.as_bytes())?
            .reply()?
            .atom)
    }

    /// A property that is a list of numbers, empty if the window has none.
    fn numbers(&self, window: Window, name: &str) -> Result<Vec<u32>> {
        let reply = self
            .connection
            .get_property(false, window, self.atom(name)?, AtomEnum::ANY, 0, 4096)?
            .reply()?;
        Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
    }

    /// The window that the window manager put around this one.
    pub fn outermost(&self, mut window: Window) -> Result<Window> {
        loop {
            let parent = self.connection.query_tree(window)?.reply()?.parent;
            if parent == self.root || parent == NONE {
                return Ok(window);
            }
            window = parent;
        }
    }

    fn place(&self, window: Window, current: Option<u32>) -> Result<Option<Place>> {
        const EVERY_WORKSPACE: u32 = u32::MAX;
        let on = self.numbers(window, "_NET_WM_DESKTOP")?;
        let elsewhere = on
            .first()
            .is_some_and(|on| *on != EVERY_WORKSPACE && current.is_some_and(|here| here != *on));
        let state = self.numbers(window, "_NET_WM_STATE")?;
        let kind = self.numbers(window, "_NET_WM_WINDOW_TYPE")?;
        let shown = self.connection.get_window_attributes(window)?.reply()?;
        if elsewhere
            || shown.map_state != MapState::VIEWABLE
            || state.contains(&self.atom("_NET_WM_STATE_HIDDEN")?)
            || kind.contains(&self.atom("_NET_WM_WINDOW_TYPE_DESKTOP")?)
        {
            return Ok(None);
        }
        let size = self.connection.get_geometry(window)?.reply()?;
        let corner = self
            .connection
            .translate_coordinates(window, self.root, 0, 0)?
            .reply()?;
        // The title bar and the borders lie outside the window. A shadow that a
        // program draws itself lies inside it.
        let frame = sides(&self.numbers(window, "_NET_FRAME_EXTENTS")?);
        let shadow = sides(&self.numbers(window, "_GTK_FRAME_EXTENTS")?);
        let [left, right, top, bottom] = std::array::from_fn(|side| frame[side] - shadow[side]);
        let width = i32::from(size.width) + left + right;
        let height = i32::from(size.height) + top + bottom;
        if width < SMALLEST as i32 || height < SMALLEST as i32 {
            return Ok(None);
        }
        Ok(Some(Place {
            x: i32::from(corner.dst_x) - left,
            y: i32::from(corner.dst_y) - top,
            width: width as u32,
            height: height as u32,
        }))
    }
}

/// Left, right, top and bottom.
fn sides(numbers: &[u32]) -> [i32; 4] {
    std::array::from_fn(|side| {
        numbers
            .get(side)
            .and_then(|number| i32::try_from(*number).ok())
            .unwrap_or(0)
    })
}

/// GNOME measures the part of an X11 window that takes clicks while the window opens. If the window gets
/// its real size at that moment, only the size that it had at first takes them, for as long as it is
/// open. This takes the window away and shows it again, so that GNOME measures it at its size of now.
/// `window` is the X11 number of a window of ours. An X11 session doesn't need it, and nothing happens.
pub fn measure_again(window: u32) -> Result<()> {
    if session() == Some(Session::X11) {
        return Ok(());
    }
    only_ours_on_x11()?;
    let (connection, _) = x11::connect()?;
    connection.unmap_window(window)?.check()?;
    connection.map_window(window)?.check()?;
    Ok(())
}

/// Keeps a window of ours over all others until it is closed. A window that the window manager does not
/// look after comes to lie under a new window. `window` is its X11 number. Only an X11 session needs it.
pub fn keep_above(window: u32) -> Result<()> {
    if session() != Some(Session::X11) {
        return Ok(());
    }
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let hears = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    connection.change_window_attributes(root, &hears)?.check()?;
    let raise = move || {
        let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        connection.configure_window(window, &above)?;
        connection.flush()?;
        loop {
            match connection.wait_for_event()? {
                Event::DestroyNotify(gone) if gone.window == window => return Ok(()),
                Event::ConfigureNotify(moved) if moved.window == window => {}
                Event::MapNotify(_) | Event::ConfigureNotify(_) | Event::CirculateNotify(_) => {
                    connection.configure_window(window, &above)?;
                    connection.flush()?;
                }
                _ => {}
            }
        }
    };
    std::thread::spawn(move || {
        let done: Result<()> = raise();
        done.unwrap_or_else(|error| log::warn!("the window may not stay on top: {error:#}"));
    });
    Ok(())
}

/// The keyboard belongs to our window, which gets no keys without this if the window manager does not
/// look after it. When this is dropped, the window that had them before gets them back, unless the
/// person went to another one meanwhile.
pub struct Keyboard {
    connection: RustConnection,
    window: Window,
    before: Window,
    revert: InputFocus,
}

impl Keyboard {
    /// `window` is the X11 number of a window of ours.
    pub fn give_to(window: u32) -> Result<Self> {
        only_ours_on_x11()?;
        let (connection, _) = x11rb::connect(None)?;
        let before = connection.get_input_focus()?.reply()?;
        connection
            .set_input_focus(InputFocus::POINTER_ROOT, window, x11rb::CURRENT_TIME)?
            .check()
            .context("X11 does not give the keyboard to the window")?;
        Ok(Self {
            connection,
            window,
            before: before.focus,
            revert: before.revert_to,
        })
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        let now = self.connection.get_input_focus().map(|now| now.reply());
        let now = now.map_or(NONE, |now| now.map_or(NONE, |now| now.focus));
        // Nobody has the keyboard when our window is gone already.
        let nobody = [NONE, InputFocus::POINTER_ROOT.into()];
        if now != self.window && !nobody.contains(&now) {
            return;
        }
        // If the one before is gone too, X11 refuses, and nobody has it.
        let back = self
            .connection
            .set_input_focus(self.revert, self.before, x11rb::CURRENT_TIME);
        let _ = back.map(|back| back.check());
    }
}
