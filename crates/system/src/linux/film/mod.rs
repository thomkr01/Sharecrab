//! Moving pictures of the screens. A film stays open and says when its screen
//! changed, so a screen that stands still costs nothing. The ways are those of
//! `screens`: the compositor's copies, else screen sharing, and X11 directly.

use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};

use super::{
    NO_DESKTOP, Session,
    pixels::{self, Order},
    session,
};
use crate::{Can, Place, Screen};

pub mod cast;

/// The film of one screen.
pub trait Film: Send {
    /// When the newest picture was on the screen, if there is a new one since the
    /// last call. Does not wait. An error means that the film has ended.
    fn look(&mut self) -> Result<Option<Instant>>;

    /// Puts a part of the newest picture into `into`, blue first, four bytes for
    /// a pixel and `stride` bytes for a row. `part` is in the screen's own pixels
    /// and inside the screen.
    fn read(&mut self, part: Place, into: &mut [u8], stride: usize) -> Result<()>;
}

pub fn can() -> Can {
    let can = match session() {
        Some(Session::Wayland) => super::cast::can(),
        _ => false,
    };
    if can { Can::Yes } else { Can::No }
}

/// Films these screens, in this order. The first picture can take a moment.
pub fn open(screens: &[Screen], pointer: bool) -> Result<Vec<Box<dyn Film>>> {
    ensure!(!screens.is_empty(), "no screen to film");
    match session().context(NO_DESKTOP)? {
        Session::X11 => bail!("X11 has no screen sharing"),
        Session::Wayland => cast::open(screens, pointer),
    }
}

/// A picture in memory, as a desktop gave it.
struct Memory<'a> {
    bytes: &'a [u8],
    stride: usize,
    order: Order,
}

impl Memory<'_> {
    fn copy(&self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
        let row = part.width as usize * 4;
        let (left, top) = (usize::try_from(part.x)?, usize::try_from(part.y)?);
        ensure!(row > 0 && stride >= row, "a part without a size");
        let rows = into.chunks_mut(stride).take(part.height as usize);
        for (down, into) in rows.enumerate() {
            let from = (top + down) * self.stride + left * self.order.bytes;
            let from = self
                .bytes
                .get(from..from + part.width as usize * self.order.bytes)
                .context("the part is outside the screen")?;
            let into = into.get_mut(..row).context("too little memory")?;
            pixels::blue_first(from, self.order, into);
        }
        Ok(())
    }
}
