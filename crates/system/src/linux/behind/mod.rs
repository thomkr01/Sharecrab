//! What lies behind a window of ours, for a glass over it: a picture of that part of the screen
//! without the window. It is made only when something there changes.

mod kde;
mod sway;
mod x11;

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    os::fd::{AsFd, BorrowedFd},
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, bail};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    fd::OwnedFd,
    io::Errno,
};

use super::{Session, session};
use crate::{Can, Place, Screen};

/// The least time between two pictures: with our window in front, and behind another one.
const FRONT: Duration = Duration::from_millis(33);
const BACK: Duration = Duration::from_millis(100);

/// What lies behind the window and a bit around it.
pub struct Behind {
    /// `None`: the same picture as the last one, only the window is at another place.
    pub half: Option<Half>,
    /// Where the corner of the window is, from the corner of the picture, in the window's own pixels.
    pub window: (i32, i32),
}

/// A picture at half the size.
pub struct Half {
    /// Blue, green, red and how much is known there, row by row. The colours are multiplied by the last.
    pub pixels: Vec<u8>,
    pub size: (u32, u32),
}

impl Half {
    fn sum(&self) -> u64 {
        let mut sum = DefaultHasher::new();
        self.size.hash(&mut sum);
        sum.write(&self.pixels);
        sum.finish()
    }
}

/// A window of ours: its number on X11, its title on Wayland.
#[derive(Clone)]
pub enum Ours {
    Number(u32),
    Titled(String),
}

/// What waiting came to.
pub enum Seen {
    New(Behind),
    /// The window is on no screen now. Nothing is kept until it is back.
    Hidden,
    /// Somebody called `Waker::wake`.
    Woken,
}

/// Whether this desktop tells what is behind a window.
pub fn can() -> Can {
    match session() {
        Some(Session::X11) if x11::can() => Can::Yes,
        Some(Session::Wayland) if kde::can() || sway::can() => Can::Yes,
        _ => Can::No,
    }
}

/// Watches what lies behind one window, on the thread that calls `next`.
pub struct Watch {
    source: Box<dyn Source>,
    waker: Waker,
    /// What was told last: the sum of the picture, and where the window was in it.
    sum: Option<u64>,
    place: Option<(i32, i32)>,
}

/// How one desktop gives the picture.
trait Source {
    /// Waits for the next change, or until `waker` is used.
    fn next(&mut self, waker: &Waker) -> Result<Seen>;

    /// Our window has another size, which not every desktop tells.
    fn look_again(&mut self) {}
}

impl Watch {
    /// `around`: how many of the window's pixels beside it are wanted too.
    /// `waker` ends the waiting from another thread.
    pub fn new(window: Ours, around: u32, waker: Waker) -> Result<Self> {
        let source: Box<dyn Source> = match (session(), window) {
            (Some(Session::X11), Ours::Number(window)) => {
                Box::new(x11::Below::new(window, around)?)
            }
            (Some(Session::Wayland), Ours::Titled(title)) if sway::can() => {
                Box::new(sway::Below::new(title, around)?)
            }
            (Some(Session::Wayland), Ours::Titled(title)) => {
                Box::new(kde::Below::new(title, around)?)
            }
            _ => bail!("this desktop does not tell what is behind a window"),
        };
        Ok(Self {
            source,
            waker,
            sum: None,
            place: None,
        })
    }

    /// Waits until there is something to tell. After an error, start with a new `Watch`.
    pub fn next(&mut self) -> Result<Seen> {
        loop {
            let mut seen = self.source.next(&self.waker)?;
            if let Seen::New(behind) = &mut seen {
                // What changed can lie under another window, and on KDE our own one can be the cause.
                // Drawing it again for that would never end.
                let sum = behind.half.as_ref().map(Half::sum);
                if sum.is_some() && sum == self.sum {
                    behind.half = None;
                }
                self.sum = sum.or(self.sum);
                let place = self.place.replace(behind.window);
                if behind.half.is_none() && place == self.place {
                    continue;
                }
            }
            if matches!(seen, Seen::Hidden) {
                (self.sum, self.place) = (None, None);
            }
            return Ok(seen);
        }
    }

    /// The window has another size.
    pub fn look_again(&mut self) {
        self.source.look_again();
    }
}

#[derive(Clone)]
pub struct Waker(Arc<OwnedFd>);

impl Waker {
    pub fn new() -> Result<Self> {
        let number = eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?;
        Ok(Self(Arc::new(number)))
    }

    pub fn wake(&self) {
        let _ = rustix::io::write(&*self.0, &1u64.to_ne_bytes());
    }

    /// Waits so long, or until somebody wakes it. `None`: only until then.
    pub fn sleep(&self, at_most: Option<Duration>) {
        let _ = self.wait_for(&[], at_most);
    }

    /// Waits for news on `connection`, for `at_most` so long. True: somebody woke it.
    fn wait(&self, connection: &impl AsFd, at_most: Option<Duration>) -> Result<bool> {
        self.wait_for(&[connection.as_fd()], at_most)
    }

    fn wait_for(&self, others: &[BorrowedFd], at_most: Option<Duration>) -> Result<bool> {
        let all = std::iter::once(self.0.as_fd()).chain(others.iter().copied());
        let mut all: Vec<_> = all
            .map(|one| PollFd::from_borrowed_fd(one, PollFlags::IN))
            .collect();
        let at_most = at_most.map(Timespec::try_from).transpose()?;
        match poll(&mut all, at_most.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        if !all[0].revents().contains(PollFlags::IN) {
            return Ok(false);
        }
        self.quiet();
        Ok(true)
    }

    /// Forgets that it was woken.
    fn quiet(&self) {
        let _ = rustix::io::read(&*self.0, &mut [0; 8]);
    }
}

/// The window and a bit around it, but not beyond its screen: a neighbour's picture doesn't belong
/// into it, unless the window lies on both. Also gives the whole room that this can take.
fn area(window: Place, around: u32, screens: &[Screen]) -> (Place, Place) {
    let own = screens.iter().find(|screen| window.is_in(&screen.place));
    let all = |all: Option<Place>, screen: &Screen| {
        Some(all.map_or(screen.place, |all| joined(all, screen.place)))
    };
    let room = own
        .map(|screen| screen.place)
        .or_else(|| screens.iter().fold(None, all))
        .unwrap_or(window);
    let wide = Place {
        x: window.x - around as i32,
        y: window.y - around as i32,
        width: window.width + 2 * around,
        height: window.height + 2 * around,
    };
    (common(wide, room).unwrap_or(window), room)
}

fn ends(place: Place) -> (i32, i32) {
    (place.x + place.width as i32, place.y + place.height as i32)
}

fn between((x, y): (i32, i32), (right, bottom): (i32, i32)) -> Option<Place> {
    let place = Place {
        x,
        y,
        width: (right - x) as u32,
        height: (bottom - y) as u32,
    };
    (right > x && bottom > y).then_some(place)
}

/// The part that is in both.
fn common(a: Place, b: Place) -> Option<Place> {
    let (one, two) = (ends(a), ends(b));
    between(
        (a.x.max(b.x), a.y.max(b.y)),
        (one.0.min(two.0), one.1.min(two.1)),
    )
}

/// The smallest place with both in it.
fn joined(a: Place, b: Place) -> Place {
    let (one, two) = (ends(a), ends(b));
    between(
        (a.x.min(b.x), a.y.min(b.y)),
        (one.0.max(two.0), one.1.max(two.1)),
    )
    .unwrap_or(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_that_meet() {
        let at = |x, y, width, height| Place {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            common(at(0, 0, 10, 10), at(5, -5, 10, 10)),
            Some(at(5, 0, 5, 5))
        );
        assert_eq!(common(at(0, 0, 10, 10), at(10, 0, 10, 10)), None);
        assert_eq!(
            joined(at(0, 0, 10, 10), at(20, -5, 10, 10)),
            at(0, -5, 30, 15)
        );
    }

    #[test]
    fn a_picture_ends_with_the_screen_of_the_window() {
        let at = |x, y, width, height| Place {
            x,
            y,
            width,
            height,
        };
        let screen = |place: Place| Screen {
            name: String::new(),
            place,
            pixels: (place.width, place.height),
        };
        let screens = [screen(at(0, 0, 100, 100)), screen(at(100, 0, 100, 100))];
        let on_one = area(at(60, 40, 30, 20), 20, &screens);
        assert_eq!(on_one, (at(40, 20, 60, 60), screens[0].place));
        let on_both = area(at(90, 40, 30, 20), 20, &screens);
        assert_eq!(on_both, (at(70, 20, 70, 60), at(0, 0, 200, 100)));
    }
}
