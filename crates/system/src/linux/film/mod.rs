//! Moving pictures of the screens. A film stays open and says when its screen
//! changed, so a screen that stands still costs nothing. The way is screen sharing, on
//! the desktops that share all their screens together (GNOME and KDE).

use std::{
    sync::{OnceLock, atomic::AtomicBool},
    time::Instant,
};

use anyhow::{Context, Result, ensure};

use super::{
    NO_DESKTOP, Session, cursor,
    pixels::{self, Order},
    session,
};
use crate::{Can, Place, Screen};

pub mod cast;
pub mod copy;
mod mouse;
mod steady;
pub mod window;
pub mod x11;

pub use window::{
    Filmed, can_choose, chosen, chosen_picture, of_window, picture as of_window_once, sees_windows,
};

/// The film of one screen.
pub trait Film: Send {
    /// When the newest picture was on the screen, if there is a new one since the
    /// last call. Does not wait. An error means that the film has ended.
    fn look(&mut self) -> Result<Option<Instant>>;

    /// Holds the newest picture of `part` for as long as `then` takes, so what it
    /// reads of it in pieces is all from one moment. `part` is in the screen's own
    /// pixels and inside the screen.
    fn hold(&mut self, part: Place, then: Reads) -> Result<()>;

    /// Puts a part of the newest picture into `into`, as [`Read`] does.
    fn read(&mut self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
        self.hold(part, &mut |read| read(part, into, stride))
    }

    /// Whether the newest picture can be empty: the window came back just now, and hasn't drawn itself yet.
    fn comes_back(&self) -> bool {
        false
    }

    /// Where the pointer was at the last `look`, in the screen's own pixels, and whether a mouse
    /// button was held. Only X11 tells about the buttons, and also about places outside the screen.
    /// `None` if the pointer is not on this screen, or if the desktop does not tell.
    fn pointer(&self) -> Option<((i32, i32), bool)>;

    /// Since when the desktop sends nothing any more, also if the film ended before for another reason.
    /// It can go on after a moment, and then this is `None` again. That is always so where nobody else
    /// can end a film.
    fn stopped(&self) -> Option<Instant> {
        None
    }

    /// How large the desktop draws in these pictures, for what is laid over them: 2 where all is
    /// twice as large. 1 if the desktop does not tell.
    fn scale(&self) -> f64 {
        1.
    }
}

/// The sharing ended before the first picture came. See [`Film::stopped`].
#[derive(Debug)]
pub struct Stopped(pub Instant);

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the screen is no longer shared")
    }
}

impl std::error::Error for Stopped {}

/// What a film does with the mouse pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pointer {
    /// It is in the pictures.
    pub drawn: bool,
    /// [`Film::pointer`] tells where it is.
    pub told: bool,
}

/// Whether a film can tell where the pointer is. Asked once: a window asks for it in each frame, and
/// the desktop can take long to answer.
pub fn can_point() -> Can {
    static CAN: OnceLock<bool> = OnceLock::new();
    // (Screen sharing brings the pointer beside the pictures.)
    let tells = || session() == Some(Session::X11) || !copy::can() || cursor::can();
    if *CAN.get_or_init(|| can() == Can::Yes && tells()) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Puts a piece of what is held into memory, blue first, four bytes for a pixel and
/// this many bytes for a row. The piece is in the screen's own pixels.
pub type Read<'a> = dyn Fn(Place, &mut [u8], usize) -> Result<()> + 'a;
pub type Reads<'a> = &'a mut dyn FnMut(&Read) -> Result<()>;

pub fn can() -> Can {
    let can = match session() {
        Some(Session::X11) => super::x11::can(),
        Some(Session::Wayland) => copy::can() || super::cast::can(),
        None => false,
    };
    if can { Can::Yes } else { Can::No }
}

/// Whether the desktop asks the person before a film, and shows them that it runs. They can end it there.
pub fn is_asked_for() -> bool {
    // Asked once: it doesn't change while the desktop runs.
    static ASKED_FOR: OnceLock<bool> = OnceLock::new();
    *ASKED_FOR.get_or_init(|| session() == Some(Session::Wayland) && !copy::can())
}

/// Closes the desktop's question about the film with this `called_off`. Set that first.
pub fn take_back(called_off: &AtomicBool) {
    super::cast::take_back(called_off);
}

/// When the desktop's own program for sharing last ended, which ends all films. Known from the first
/// call on.
pub fn sharing_fell_over() -> Option<Instant> {
    super::portal::fell_over()
}

/// Films these screens, in this order. The first picture can take a moment. Once it is `called_off`,
/// the person is not asked any more, and it fails. The error is [`Stopped`] if the sharing ended at once.
pub fn open(
    screens: &[Screen],
    pointer: Pointer,
    called_off: &AtomicBool,
) -> Result<Vec<Box<dyn Film>>> {
    ensure!(!screens.is_empty(), "no screen to film");
    match session().context(NO_DESKTOP)? {
        // (It always tells the place.)
        Session::X11 => x11::open(screens, pointer.drawn),
        Session::Wayland if is_asked_for() => cast::open(screens, pointer, called_off),
        Session::Wayland => copy::open(screens, pointer),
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
        let needs = stride * (part.height as usize).saturating_sub(1) + row;
        ensure!(into.len() >= needs, "too little memory");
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

    /// The same of a picture that is turned. `sent`: where a dot is in the picture that came.
    fn turned(
        &self,
        part: Place,
        into: &mut [u8],
        stride: usize,
        sent: impl Fn(u32, u32) -> (u32, u32),
    ) -> Result<()> {
        let (wide, high) = (part.width as usize, part.height as usize);
        ensure!(wide > 0 && high > 0 && stride >= wide * 4, "a part without a size");
        let needs = stride * (high - 1) + wide * 4;
        let into = into.get_mut(..needs).context("too little memory")?;
        // The first one, and how far from there the next one in the row and the one below are.
        let bytes = self.order.bytes;
        let at = |right: u32, down: u32| {
            let (x, y) = sent(part.x as u32 + right, part.y as u32 + down);
            (y as usize * self.stride + x as usize * bytes) as isize
        };
        let first = at(0, 0);
        let next = if wide > 1 { at(1, 0) - first } else { 0 };
        let below = if high > 1 { at(0, 1) - first } else { 0 };
        // In blocks: one long column after the other would leave the processor's cache each time.
        const BLOCK: usize = 32;
        // (Up to full HD, one core is done before others have started.)
        let cores = ((wide * high) >> 21).min(sharecrab_cores::MOST);
        sharecrab_cores::rows_on(cores, into, stride, |top, some| {
            let mut dots = [0; BLOCK * 4];
            for (n, rows) in some.chunks_mut(stride * BLOCK).enumerate() {
                for left in (0..wide).step_by(BLOCK) {
                    let count = BLOCK.min(wide - left);
                    let dots = &mut dots[..count * bytes];
                    for (y, row) in rows.chunks_mut(stride).enumerate() {
                        let y = top + n * BLOCK + y;
                        let mut from = first + y as isize * below + left as isize * next;
                        for dot in dots.chunks_exact_mut(bytes) {
                            dot.copy_from_slice(&self.bytes[from as usize..][..bytes]);
                            from += next;
                        }
                        pixels::blue_first(dots, self.order, &mut row[left * 4..][..count * 4]);
                    }
                }
            }
        });
        Ok(())
    }
}
