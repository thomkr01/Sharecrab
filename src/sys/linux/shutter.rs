//! The shutter from a card to the app: a see-through window over all others, which holds the card, grows it to the
//! size of Sharecrab's window and opens the shutter on that. One program draws all of it, so nothing has to fit
//! together on the screen: the new version's setup after an update and an installation over another Sharecrab,
//! and a program of its own beside a Sharecrab that starts for the first time (`beside`).
//!
//! Where a desktop can't show it (`Way::Card`), there is only the card until Sharecrab's window is there.

mod blades;
mod cover;
mod place;

#[cfg(test)]
pub use blades::{device, picture};
pub use cover::{play, What};

use crate::sys::under::Under;
use crate::takeover::Shows;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::{Duration, Instant};

/// The next main window opens with it.
static WANTED: AtomicBool = AtomicBool::new(false);

/// Sharecrab starts: its next window opens through the shutter when Sharecrab is new here, or was installed
/// over another while that didn't run. `opens`: with a window. (After an update, the setup shows it.)
pub fn first_start(opens: bool, under: bool) {
    let new = !crate::settings::data_dir().exists();
    let mut s = crate::settings::Settings::load();
    let installed = std::mem::take(&mut s.shutter_next);
    if installed {
        s.save();
    }
    if !under && comes(opens, new, installed) {
        WANTED.store(crate::sys::pc::moves(), Ordering::Relaxed);
    }
}

/// (Installed while it didn't run, it may start in the tray: the shutter then waits for its first window.)
fn comes(opens: bool, new: bool, installed: bool) -> bool {
    installed || opens && new
}

#[test]
fn a_start_in_the_tray_keeps_the_shutter_for_the_first_window() {
    assert!(comes(true, true, false), "new");
    assert!(comes(true, false, true) && comes(false, false, true), "installed over another");
    assert!(!comes(false, true, false), "new, in the tray");
    assert!(!comes(true, false, false), "any other start");
}

/// The argument of the program that shows the card and the shutter beside a first start. After it comes where
/// the window will be, as `window::main_place` tells it.
const BESIDE: &str = "--shutter";
/// How long a first start waits for that program at most.
const COMES: Duration = Duration::from_secs(3);

/// The main window opens now, at this place. If it's to come through the shutter: under which one.
/// It can take a while: not for a thread that draws.
pub fn beside(at: [f32; 5]) -> Option<Under> {
    if !WANTED.swap(false, Ordering::Relaxed) {
        return None;
    }
    let numbers = at.map(|v| v.to_string()).join(",");
    let mut shows = Command::new(std::env::current_exe().ok()?).args([BESIDE, &numbers]).spawn().ok()?;
    let under = Under { setup: shows.id(), at: [at[0], at[1], at[2], at[3]].map(|v| v.round() as i32), full: at[4] == 1.0 };
    let since = Instant::now();
    let comes = loop {
        if under.goes_on() {
            break true;
        }
        if since.elapsed() > COMES || shows.try_wait().is_ok_and(|ended| ended.is_some()) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !comes {
        let _ = shows.kill();
    }
    crate::faults::spawn(crate::faults::Code::Background, move || drop(shows.wait()));
    comes.then_some(under)
}

/// The program that `beside` starts. None: it isn't this one.
pub fn is_beside(args: &[String]) -> Option<()> {
    let at = args.iter().skip_while(|a| *a != BESIDE).nth(1)?;
    let at: Vec<f32> = at.split(',').filter_map(|v| v.parse().ok()).collect();
    if at.len() == 5 {
        play(What::Start, Some(at), |tell| {
            let mut tell = tell;
            tell.started(std::os::unix::process::parent_id());
            None
        });
    }
    Some(())
}

/// What the card is told about the work that goes on behind it.
enum Told {
    /// The Sharecrab from before is gone.
    Closed,
    /// The new one starts now: the card answers with what else to start it with.
    Starts(SyncSender<Vec<String>>),
    Started(u32),
    Up,
    Failed,
    /// All is done. With why not, if the person has to know.
    Done(Option<String>),
}

/// From the work, on its own thread, to its card.
#[derive(Clone)]
pub struct ToCard {
    tell: async_channel::Sender<Told>,
    shown: std::sync::Arc<crate::locks::Mutex<Option<Receiver<()>>>>,
}

/// How long the work waits at most until the card is on the screen, and for its answer.
const SHOWN: Duration = Duration::from_millis(1500);
const ASKED: Duration = Duration::from_secs(1);

impl ToCard {
    /// The card lies over what is there: that may go now.
    pub fn wait_until_shown(&self) {
        let shown = self.shown.lock().ok().and_then(|mut shown| shown.take());
        if let Some(shown) = shown {
            let _ = shown.recv_timeout(SHOWN);
        }
    }

    pub fn closed(&self) {
        let _ = self.tell.try_send(Told::Closed);
    }
}

impl Shows for ToCard {
    fn starts(&mut self) -> Vec<String> {
        let (answer, answered) = sync_channel(0);
        let _ = self.tell.try_send(Told::Starts(answer));
        answered.recv_timeout(ASKED).unwrap_or_default()
    }

    fn started(&mut self, process: u32) {
        let _ = self.tell.try_send(Told::Started(process));
    }

    fn up(&mut self) {
        let _ = self.tell.try_send(Told::Up);
    }

    fn failed(&mut self) {
        let _ = self.tell.try_send(Told::Failed);
    }
}

/// The shutter that the main window is under.
pub use super::window::under;

/// What the main window shows, while it is under the shutter: a key ends that too. (A click goes to the
/// window with the shutter.)
pub fn over(content: gpui::AnyElement, window: &gpui::Window) -> gpui::AnyElement {
    use gpui::{div, prelude::*};
    let Some(under) = under().filter(|_| super::window::hwnd_of(window) == super::window::MAIN) else { return content };
    let skip = move |key: &gpui::KeyDownEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
        if key.is_held {
            return;
        }
        crate::updates::only_setup(&under.skipped());
        cx.stop_propagation();
    };
    div().size_full().capture_key_down(skip).child(content).into_any_element()
}
