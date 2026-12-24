//! X11: the server puts the pixels into memory that we share with it, and tells
//! when something was drawn.

use std::{
    fs::File,
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use memmap2::MmapMut;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        damage::{ConnectionExt as _, Damage, ReportLevel},
        shm::{ConnectionExt as _, Seg},
        xfixes::{ConnectionExt as _, CursorNotifyMask, GetCursorImageReply},
        xproto::{ConnectionExt as _, ImageFormat, ImageOrder, KeyButMask, Window},
    },
    rust_connection::RustConnection,
};

use super::{Film, Memory, Order, Reads};
use crate::{Place, Screen};

pub fn open(screens: &[Screen], pointer: bool) -> Result<Vec<Box<dyn Film>>> {
    let open = |screen: &Screen| -> Result<Box<dyn Film>> {
        Ok(Box::new(Eye::new(screen.place, pointer)?))
    };
    screens.iter().map(open).collect()
}

struct Eye {
    connection: RustConnection,
    root: Window,
    place: Place,
    damage: Damage,
    shared: Option<Shared>,
    /// The pointer's picture. `None` when it isn't filmed.
    pointer: Option<Pointer>,
    /// Where it is on the desktop, and whether a mouse button is held.
    at: (i16, i16),
    held: bool,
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
        let (connection, number) = x11rb::connect(None)?;
        let setup = connection.setup();
        let screen = &setup.roots[number];
        let (root, depth) = (screen.root, screen.root_depth);
        let bits = setup.pixmap_formats.iter().find(|bits| bits.depth == depth);
        let usual = bits.is_some_and(|bits| bits.bits_per_pixel == 32)
            && matches!(depth, 24 | 32)
            && setup.image_byte_order == ImageOrder::LSB_FIRST;
        ensure!(usual, "this X11 screen has {depth} bits of colour, 24 are needed");
        connection.damage_query_version(1, 1)?.reply()?;
        connection.xfixes_query_version(5, 0)?.reply()?;
        let damage = connection.generate_id()?;
        connection
            .damage_create(damage, root, ReportLevel::NON_EMPTY)?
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
            connection,
            root,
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

impl Shared {
    /// Fails for a server on another computer.
    pub fn new(connection: &RustConnection, size: u32) -> Result<Self> {
        let version = connection.shm_query_version()?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 2),
            "the server is too old"
        );
        let segment = connection.generate_id()?;
        let file = connection
            .shm_create_segment(segment, size, false)?
            .reply()?
            .shm_fd;
        // SAFETY: only the server writes here, while we wait for its answer.
        let memory = unsafe { MmapMut::map_mut(&File::from(file))? };
        ensure!(memory.len() >= size as usize, "the server shares too little");
        Ok(Self { segment, memory })
    }
}

impl Film for Eye {
    fn look(&mut self) -> Result<Option<Instant>> {
        let mut new = std::mem::take(&mut self.first);
        let mut other_pointer = false;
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
                _ => {}
            }
        }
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
        let Place { x, y, .. } = self.place;
        let (x, y) = (i16::try_from(x + part.x)?, i16::try_from(y + part.y)?);
        let (width, height) = (part.width.try_into()?, part.height.try_into()?);
        let row = part.width as usize * 4;
        let format = ImageFormat::Z_PIXMAP;
        let (connection, root) = (&self.connection, self.root);
        let sent;
        let bytes = if let Some(Shared { segment, memory: shared }) = &self.shared {
            ensure!(shared.len() >= row * part.height as usize, "too large a part");
            connection
                .shm_get_image(root, x, y, width, height, u32::MAX, format.into(), *segment, 0)?
                .reply()?;
            &shared[..]
        } else {
            sent = connection
                .get_image(format, root, x, y, width, height, u32::MAX)?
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

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let (x, y) = (i32::from(self.at.0), i32::from(self.at.1));
        Some(((x - self.place.x, y - self.place.y), self.held))
    }
}

/// Whether the left, the middle or the right button is held.
fn held(buttons: KeyButMask) -> bool {
    [KeyButMask::BUTTON1, KeyButMask::BUTTON2, KeyButMask::BUTTON3]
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
    use super::draw;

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
