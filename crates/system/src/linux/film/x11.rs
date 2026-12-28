//! X11: the server puts the pixels into memory that we share with it, and tells
//! when something was drawn.

use std::{
    fs::File,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use memmap2::MmapMut;
use rustix::{
    fs::{MemfdFlags, memfd_create},
    net::{AddressFamily, getsockname},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        damage::{ConnectionExt as _, Damage, ReportLevel},
        shm::{ConnectionExt as _, Seg},
        xfixes::{ConnectionExt as _, CursorNotifyMask, GetCursorImageReply},
        xproto::{
            ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat, ImageOrder,
            KeyButMask, Pixmap, Window,
        },
    },
    rust_connection::RustConnection,
};

use super::{Film, Memory, Order, Reads, window::Changing};
use crate::{
    Place, Screen,
    system::{alone, x11},
};

/// How long a window that comes back has to draw itself. Until then only its background can be there.
const COMES_BACK: Duration = Duration::from_millis(100);

pub fn open(screens: &[Screen], pointer: bool) -> Result<Vec<Box<dyn Film>>> {
    let open = |screen: &Screen| -> Result<Box<dyn Film>> {
        Ok(Box::new(Eye::new(screen.place, pointer)?))
    };
    screens.iter().map(open).collect()
}

/// Films one window by itself, and tells where it is on the desktop. `None`: nobody keeps pictures of
/// the windows here.
pub fn of_window(id: &str, pointer: bool) -> Result<Option<(Eye, (i32, i32))>> {
    let Some((connection, frame)) = alone::kept(id)? else {
        return Ok(None);
    };
    let (kept, place) = alone::name(&connection, frame)?;
    let mut eye = Eye::of(connection, place, pointer, Some((frame, kept)))?;
    let changes = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
    eye.connection
        .change_window_attributes(frame, &changes)?
        .check()?;
    // It can have changed before its news came here.
    eye.name_again();
    Ok(Some((eye, (place.x, place.y))))
}

pub struct Eye {
    connection: RustConnection,
    root: Window,
    /// The one window that is filmed, and the picture that is kept of it. Else it is a screen.
    window: Option<(Window, Pixmap)>,
    /// When it came back, for a moment after that.
    back: Option<Instant>,
    hidden: bool,
    /// Where the filmed screen or window is on the desktop.
    place: Place,
    damage: Damage,
    shared: Option<Shared>,
    /// The pointer's picture. `None` when it isn't filmed.
    pointer: Option<Pointer>,
    /// Where it is on the desktop, and whether a mouse button is held.
    at: (i16, i16),
    held: bool,
    scale: f64,
    first: bool,
}

/// Memory that the server shares with us, and writes to.
pub struct Shared {
    pub segment: Seg,
    pub memory: MmapMut,
}

struct Pointer {
    image: GetCursorImageReply,
}

impl Eye {
    fn new(place: Place, pointer: bool) -> Result<Self> {
        Self::of(x11::connect()?.0, place, pointer, None)
    }

    fn of(
        connection: RustConnection,
        place: Place,
        pointer: bool,
        window: Option<(Window, Pixmap)>,
    ) -> Result<Self> {
        let setup = connection.setup();
        // (Nobody has a second X11 screen any more.)
        let screen = &setup.roots[0];
        let (root, depth) = (screen.root, screen.root_depth);
        let bits = setup.pixmap_formats.iter().find(|bits| bits.depth == depth);
        let usual = bits.is_some_and(|bits| bits.bits_per_pixel == 32)
            && matches!(depth, 24 | 32)
            && setup.image_byte_order == ImageOrder::LSB_FIRST;
        ensure!(
            usual,
            "this X11 screen has {depth} bits of colour, 24 are needed"
        );
        connection.damage_query_version(1, 1)?.reply()?;
        connection.xfixes_query_version(5, 0)?.reply()?;
        let damage = connection.generate_id()?;
        connection
            .damage_create(
                damage,
                window.map_or(root, |(window, _)| window),
                ReportLevel::NON_EMPTY,
            )?
            .check()?;
        let shared = Shared::new(&connection, place.width * place.height * 4)
            .inspect_err(|error| log::info!("no memory shared with X11: {error:#}"))
            .ok();
        let pointer = if pointer {
            let changes = CursorNotifyMask::DISPLAY_CURSOR;
            connection.xfixes_select_cursor_input(root, changes)?;
            let image = connection.xfixes_get_cursor_image()?.reply()?;
            Some(Pointer { image })
        } else {
            None
        };
        let at = connection.query_pointer(root)?.reply()?;
        connection.flush()?;
        Ok(Self {
            scale: x11::scale(&connection),
            connection,
            root,
            window,
            back: None,
            hidden: false,
            place,
            damage,
            shared,
            pointer,
            at: (at.root_x, at.root_y),
            held: held(at.mask),
            first: true,
        })
    }
}

impl Eye {
    /// Takes the window's place and its newest kept picture, which is another one after each change of
    /// its size. A window that is hidden or gone leaves its last one.
    fn name_again(&mut self) {
        let Some((window, before)) = self.window else {
            return;
        };
        if let Ok((kept, place)) = alone::name(&self.connection, window) {
            let _ = self.connection.free_pixmap(before);
            self.window = Some((window, kept));
            self.place = place;
        }
    }
}

impl Changing for Eye {
    fn size(&self) -> (u32, u32) {
        (self.place.width, self.place.height)
    }
}

impl Shared {
    /// Fails for a server on another computer.
    pub fn new(connection: &RustConnection, size: u32) -> Result<Self> {
        // Our own memory is handed over, and not the server's: when a stand-in for the server loses the
        // file on the way, that is an error, while an answer without its file ends the program.
        let family = getsockname(connection.stream())?.address_family();
        ensure!(family == AddressFamily::UNIX, "the server is far away");
        let version = connection.shm_query_version()?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 2),
            "the server is too old"
        );
        let file = File::from(memfd_create("sharecrab-x11", MemfdFlags::CLOEXEC)?);
        file.set_len(size.into())?;
        // SAFETY: only the server writes here, while we wait for its answer.
        let memory = unsafe { MmapMut::map_mut(&file)? };
        let segment = connection.generate_id()?;
        connection.shm_attach_fd(segment, file, false)?.check()?;
        Ok(Self { segment, memory })
    }
}

impl Film for Eye {
    fn look(&mut self) -> Result<Option<Instant>> {
        let mut new = std::mem::take(&mut self.first);
        let (mut other_pointer, mut changed) = (false, false);
        // A question has an answer, so this also takes in what was told before it.
        let at = self.connection.query_pointer(self.root)?.reply()?;
        while let Some(event) = self.connection.poll_for_event()? {
            match event {
                Event::DamageNotify(_) => {
                    self.connection
                        .damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
                    new = true;
                }
                Event::XfixesCursorNotify(_) => other_pointer = true,
                Event::ConfigureNotify(_) => changed = true,
                Event::MapNotify(_) => {
                    (changed, self.hidden) = (true, false);
                    self.back = Some(Instant::now());
                }
                Event::UnmapNotify(_) => self.hidden = true,
                _ => {}
            }
        }
        if changed {
            self.name_again();
            new = true;
        }
        // Its picture is taken again then, also if nothing more is drawn. (Hidden again before that, it draws nothing.)
        let shown = !self.hidden;
        new |= self
            .back
            .take_if(|at| shown && at.elapsed() >= COMES_BACK)
            .is_some();
        let now = (at.root_x, at.root_y);
        let moved = std::mem::replace(&mut self.at, now) != now;
        self.held = held(at.mask);
        if let Some(pointer) = &mut self.pointer {
            new |= moved || other_pointer;
            if other_pointer {
                pointer.image = self.connection.xfixes_get_cursor_image()?.reply()?;
            }
        }
        self.connection.flush()?;
        Ok(new.then(Instant::now))
    }

    fn hold(&mut self, part: Place, then: Reads) -> Result<()> {
        let (from, x, y) = match self.window {
            Some((_, kept)) => (kept, part.x, part.y),
            None => (self.root, self.place.x + part.x, self.place.y + part.y),
        };
        let (x, y) = (i16::try_from(x)?, i16::try_from(y)?);
        let (width, height) = (part.width.try_into()?, part.height.try_into()?);
        let row = part.width as usize * 4;
        let format = ImageFormat::Z_PIXMAP;
        let connection = &self.connection;
        let sent;
        // (A window can have grown since the memory was made.)
        let shared = self.shared.as_ref();
        let shared = shared.filter(|shared| shared.memory.len() >= row * part.height as usize);
        let bytes = if let Some(Shared {
            segment,
            memory: shared,
        }) = shared
        {
            connection
                .shm_get_image(
                    from,
                    x,
                    y,
                    width,
                    height,
                    u32::MAX,
                    format.into(),
                    *segment,
                    0,
                )?
                .reply()?;
            &shared[..]
        } else {
            sent = connection
                .get_image(format, from, x, y, width, height, u32::MAX)?
                .reply()?;
            &sent.data[..]
        };
        let memory = Memory {
            bytes,
            stride: row,
            order: Order::BLUE_FIRST,
        };
        then(&|piece, into, stride| {
            let within = Place {
                x: piece.x - part.x,
                y: piece.y - part.y,
                ..piece
            };
            memory.copy(within, into, stride)?;
            if let Some(Pointer { image }) = &self.pointer {
                let place = Place {
                    x: self.place.x + piece.x,
                    y: self.place.y + piece.y,
                    ..piece
                };
                draw_pointer(image, self.at, place, into, stride).context("the pointer")?;
            }
            Ok(())
        })
    }

    fn comes_back(&self) -> bool {
        self.back.is_some()
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let (x, y) = (i32::from(self.at.0), i32::from(self.at.1));
        Some(((x - self.place.x, y - self.place.y), self.held))
    }

    fn scale(&self) -> f64 {
        self.scale
    }
}

/// Whether the left, the middle or the right button is held.
fn held(buttons: KeyButMask) -> bool {
    [
        KeyButMask::BUTTON1,
        KeyButMask::BUTTON2,
        KeyButMask::BUTTON3,
    ]
    .into_iter()
    .any(|button| buttons.contains(button))
}

/// Draws the pointer that is `at` this point of the desktop into the picture of `place`, blue first.
pub fn draw_pointer(
    image: &GetCursorImageReply,
    at: (i16, i16),
    place: Place,
    into: &mut [u8],
    stride: usize,
) -> Option<()> {
    let left = i32::from(at.0) - i32::from(image.xhot) - place.x;
    let top = i32::from(at.1) - i32::from(image.yhot) - place.y;
    let size = (
        usize::from(image.width),
        place.width as i32,
        place.height as i32,
    );
    draw(&image.cursor_image, size, (left, top), into, stride)
}

/// Lays the pointer over the picture. Its colours are already multiplied with its cover.
pub(super) fn draw(
    pointer: &[u32],
    (across, width, height): (usize, i32, i32),
    (left, top): (i32, i32),
    into: &mut [u8],
    stride: usize,
) -> Option<()> {
    if across == 0 {
        return Some(());
    }
    for (y, row) in (top..).zip(pointer.chunks_exact(across)) {
        for (x, dot) in (left..).zip(row) {
            if !(0..width).contains(&x) || !(0..height).contains(&y) || dot >> 24 == 0 {
                continue;
            }
            let at = y as usize * stride + x as usize * 4;
            let under = into.get_mut(at..at + 3)?;
            let seen_through = 255 - (dot >> 24);
            for (under, over) in under.iter_mut().zip(dot.to_le_bytes()) {
                let rest = (u32::from(*under) * seen_through + 127) / 255;
                *under = (u32::from(over) + rest).min(255) as u8;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
    use x11rb::protocol::xproto::{CreateWindowAux, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    /// Run it on a server of its own: `xvfb-run cargo test -p sharecrab-linux -- --ignored comes_back`.
    #[test]
    #[ignore = "needs an X11 server of its own"]
    fn a_window_that_comes_back_keeps_its_picture() -> Result<()> {
        let (server, _) = x11::connect()?;
        let root = server.setup().roots[0].root;
        let (window, keeps) = (server.generate_id()?, server.generate_id()?);
        server.composite_query_version(0, 4)?.reply()?;
        server.composite_redirect_subwindows(root, Redirect::AUTOMATIC)?;
        for id in [window, keeps] {
            let how = CreateWindowAux::new().background_pixel(0);
            let class = WindowClass::INPUT_OUTPUT;
            server.create_window(0, id, root, 0, 0, 50, 50, 0, class, 0, &how)?;
        }
        let name = server.intern_atom(false, b"_NET_WM_CM_S0")?.reply()?.atom;
        server.set_selection_owner(keeps, name, x11rb::CURRENT_TIME)?;
        server.map_window(window)?;
        server.sync()?;
        let (mut film, _) = of_window(&format!("{window:#x}"), false)?.context("nobody keeps it")?;
        film.look()?;
        assert!(!film.comes_back());
        server.unmap_window(window)?;
        server.map_window(window)?;
        server.sync()?;
        assert!(film.look()?.is_some() && film.comes_back());
        server.unmap_window(window)?;
        server.sync()?;
        let later = |film: &mut Eye| film.back = film.back.map(|at| at - COMES_BACK);
        later(&mut film);
        film.look()?;
        assert!(film.comes_back(), "it has not drawn itself");
        server.map_window(window)?;
        server.sync()?;
        film.look()?;
        later(&mut film);
        assert!(film.look()?.is_some() && !film.comes_back());
        assert!(film.look()?.is_none());
        Ok(())
    }

    #[test]
    fn the_pointer_is_cut_off_at_the_edge() {
        let mut picture = [100u8; 2 * 2 * 4];
        // Solid, half see-through white, and nothing. The left column is outside.
        let pointer = [0xffff_ffff, 0xff01_0203, 0, 0x8080_8080];
        draw(&pointer, (2, 2, 2), (-1, 0), &mut picture, 8).unwrap();
        assert_eq!(&picture[..8], &[3, 2, 1, 100, 100, 100, 100, 100]);
        assert_eq!(&picture[8..], &[178, 178, 178, 100, 100, 100, 100, 100]);
    }
}
