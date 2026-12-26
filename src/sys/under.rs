//! Sharecrab opens under a shutter that is drawn over it, often by another program (the setup): where it opens, and how
//! the two tell each other how far they are. They do it by names that a program holds (`once::held`).

use crate::os::once::held;
use std::time::{Duration, Instant};

/// How long Sharecrab keeps its window back at most: a graphics driver can hang.
const KEPT_BACK: Duration = Duration::from_secs(5);

/// The argument that has Sharecrab open in this place, mostly under a shutter.
const UNDER: &str = "--under-setup";

/// Where the window opens under the shutter of this program (its process, or 0: no shutter): left, top, width, height, and
/// whether it fills its screen (the place is then the one it goes back to).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    pub setup: u32,
    pub at: [i32; 4],
    pub full: bool,
}

impl Under {
    pub fn from_arguments(args: &[String]) -> Option<Under> {
        let given = args.iter().skip_while(|a| *a != UNDER).nth(1)?;
        let mut numbers = given.split(',').map(str::parse::<i64>);
        let mut next = || numbers.next()?.ok();
        Some(Under { setup: next()?.try_into().ok()?, at: [next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?], full: next()? == 1 })
    }

    /// What Sharecrab is started with, to open there.
    pub fn arguments(&self) -> [String; 2] {
        let [x, y, w, h] = self.at;
        [UNDER.into(), format!("{},{x},{y},{w},{h},{}", self.setup, i32::from(self.full))]
    }

    /// Held by Sharecrab once its window is drawn.
    pub fn name(&self) -> String {
        format!("SharecrabUnder{}", self.setup)
    }

    /// Held by the program with the shutter until that is gone; and from when it's closed.
    pub fn plays(&self) -> String {
        format!("SharecrabShutter{}", self.setup)
    }

    pub fn closed(&self) -> String {
        format!("SharecrabShut{}", self.setup)
    }

    /// Held by Sharecrab when a key was pressed there: no more waiting for the end of the shutter.
    #[cfg(target_os = "linux")] // (On Windows, the window with the shutter gets the keys.)
    pub fn skipped(&self) -> String {
        format!("SharecrabSkipped{}", self.setup)
    }

    /// Nobody asks for these names any more.
    #[cfg(target_os = "linux")] // (Windows keeps no files for them.)
    pub fn forget(&self) {
        [self.name(), self.plays(), self.closed(), self.skipped()].iter().for_each(|name| crate::os::once::forget(name));
    }

    /// The window is larger than the card, so it would be seen before the shutter is closed.
    /// (A shutter that is gone hides nothing any more.) `since`: when it was asked first.
    pub fn may_show(&self, since: Instant) -> bool {
        held(&self.closed()) || !self.goes_on() || since.elapsed() > KEPT_BACK
    }

    pub fn goes_on(&self) -> bool {
        held(&self.plays())
    }
}

/// Whether this Sharecrab is still behind the shutter that it was started under.
pub fn behind() -> bool {
    crate::sys::shutter::under().is_some_and(|under| under.goes_on())
}

/// Whether that still closes: nothing of the window is seen yet.
pub fn covers() -> bool {
    crate::sys::shutter::under().is_some_and(|under| under.goes_on() && !held(&under.closed()))
}

#[test]
fn where_it_opens_comes_through_the_arguments() {
    let under = Under { setup: 4_000_000_000, at: [-1200, 30, 1196, 799], full: true };
    let args = |last: &str| ["sharecrab", UNDER, last].map(String::from);
    assert_eq!(Under::from_arguments(&under.arguments()), Some(under));
    assert_eq!(Under::from_arguments(&args("7,1,2,3,4")), None);
    assert_eq!(Under::from_arguments(&args("")[..2]), None);
}

#[test]
fn sharecrab_shows_its_window_once_the_shutter_is_closed_or_gone() {
    use crate::os::once::{only_setup, Held};
    let under = Under { setup: std::process::id(), at: [0; 4], full: false };
    let now = Instant::now();
    assert!(under.may_show(now) && !under.goes_on(), "no setup hides it");
    let plays = Held::new(&under.plays());
    assert!(!under.may_show(now), "it would be seen around the card");
    assert!(now.checked_sub(KEPT_BACK * 2).is_none_or(|long_ago| under.may_show(long_ago)), "the shutter hangs");
    drop(plays);
    assert!(under.may_show(now), "the shutter was given up");
    let _plays = Held::new(&under.plays());
    only_setup(&under.closed());
    assert!(under.may_show(now) && under.goes_on(), "it opens now");
}
