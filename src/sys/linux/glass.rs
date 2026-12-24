//! The glass effect on Linux. Where the desktop tells what is behind the window, Sharecrab draws all of
//! the glass, as on Windows (`draw`). Some other desktops blur it themselves: there it lays only the
//! tone over that (`tone`).

mod draw;
mod tone;

use crate::glass::canvas::AROUND;
use crate::glass::{Look, State};
use gpui::{AnyElement, AnyWindowHandle, Window};
use gpui_platform_linux::gpui_renderer_wgpu::{wgpu, WgpuRenderer};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sharecrab_linux::behind::{self, Behind, Ours, Seen, Waker, Watch};
use sharecrab_linux::{blur, Can};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// A window that is seen draws a new picture much sooner.
const UNSEEN: Duration = Duration::from_secs(1);
/// How often it's asked whether a game fills the screen. (On KDE that runs a script in the desktop.)
const GAME: Duration = Duration::from_secs(3);

/// Asked only once: a desktop stays the same while Sharecrab runs.
fn seen_through() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| behind::can() == Can::Yes)
}

/// Why there can be no glass now, when that is so.
pub fn missing() -> Option<&'static str> {
    (!seen_through() && blur::can() != Can::Yes).then_some("This desktop doesn't show or blur what is behind a window.")
}

/// Whether the desktop blurs, and only the tone is Sharecrab's.
pub fn only_tone() -> bool {
    !seen_through() && missing().is_none()
}

/// What the window itself draws of the glass: the tone, where the blur is the desktop's.
pub fn panes(look: &Look, scale: f32, round: f32) -> Option<AnyElement> {
    only_tone().then(|| tone::panes(look, scale, round)).flatten()
}

/// What the thread that watches the desktop and the window's own thread tell each other.
struct Shared {
    news: Mutex<News>,
    waker: Waker,
}

struct News {
    state: State,
    look: Look,
    /// A picture that isn't drawn yet.
    behind: Option<Behind>,
    /// The window hasn't drawn since the last picture.
    unseen: bool,
    /// The next picture has to come, though nothing changed.
    again: bool,
    /// The window drew itself at another size.
    resized: bool,
    /// The graphics device's part is only made anew, and the window goes on.
    renewed: bool,
    stop: bool,
}

impl Shared {
    fn news(&self) -> MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new picture, and the look while there is glass to show.
    fn newest(&self) -> (Option<Behind>, Option<Look>) {
        let mut news = self.news();
        let shown = !news.stop && news.state == State::Shown;
        let behind = news.behind.take();
        if std::mem::take(&mut news.unseen) {
            self.waker.wake();
        }
        (behind.filter(|_| shown), shown.then(|| news.look.clone()))
    }

    /// Waits until the window has drawn itself after the newest picture, or has other news. False: not in this time.
    fn drawn(&self, at_most: Option<Duration>) -> bool {
        let end = at_most.map(|time| Instant::now() + time);
        loop {
            let news = self.news();
            if !news.unseen || news.stop || news.again {
                return true;
            }
            drop(news);
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                return false;
            }
            self.waker.sleep(left);
        }
    }

    fn resized(&self) {
        self.news().resized = true;
        self.waker.wake();
    }

    fn ask_again(&self) {
        self.news().again = true;
        self.waker.wake();
    }

    fn stop(&self) {
        self.news().stop = true;
        self.waker.wake();
    }
}

/// A window's glass, kept up to date by a thread that sleeps until something behind the window
/// changes. Where only the tone is Sharecrab's, the desktop does that.
pub struct Live(Option<(Arc<Shared>, AnyWindowHandle)>);

impl Live {
    /// `changed` is called on the glass's own thread after each change of the state.
    pub fn new(window: &Window, look: Look, changed: impl Fn() + Send + 'static) -> Option<Live> {
        if only_tone() {
            return Some(Live(None));
        }
        let ours = match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Ours::Number(handle.window.get()),
            _ => Ours::Titled(crate::APP_NAME.into()),
        };
        let news = News { state: State::Waiting, look, behind: None, unseen: false, again: false, resized: false, renewed: false, stop: false };
        let shared = Arc::new(Shared { news: Mutex::new(news), waker: Waker::new().ok()? });
        lay_under(window, &shared)?;
        let (its, handle) = (shared.clone(), window.window_handle());
        std::thread::Builder::new().name("glass".into()).spawn(move || watch(&its, ours, handle, changed)).ok()?;
        Some(Live(Some((shared, handle))))
    }

    /// Whether it is the glass of this window. (The main one is another after it was closed.)
    pub fn is_of(&self, window: &Window) -> bool {
        self.0.as_ref().is_none_or(|(shared, handle)| *handle == window.window_handle() && !shared.news().stop)
    }

    pub fn state(&self) -> State {
        self.0.as_ref().map_or(State::Shown, |(shared, _)| shared.news().state.clone())
    }

    pub fn look(&mut self, look: Look) {
        // (This is asked while the window is drawn: the glass is next.)
        if let Some((shared, _)) = &self.0 {
            shared.news().look = look;
        }
    }
}

/// Has the window draw this glass under all else in it. `None`: it can't.
fn lay_under(window: &Window, shared: &Arc<Shared>) -> Option<()> {
    let under = draw::Under::new(shared.clone());
    window.with_renderer(|r| r.downcast_mut::<WgpuRenderer>().map(|r| r.set_underlay(Some(Box::new(under)))))?
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some((shared, _)) = &self.0 {
            shared.stop();
        }
    }
}

/// Gives the window each new picture, until the glass is let go.
fn watch(shared: &Arc<Shared>, ours: Ours, window: AnyWindowHandle, changed: impl Fn()) {
    let tell = |state: State, behind: Option<Behind>, unseen: bool| {
        let mut news = shared.news();
        let new = behind.is_some();
        (news.behind, news.unseen) = (behind, unseen);
        let other = news.state != state;
        news.state = state;
        drop(news);
        if other {
            changed();
        }
        if new {
            super::window::later(move |cx| _ = window.update(cx, |_, window, _| window.request_presentation()));
        }
    };
    // Nobody sees the window: the graphics card keeps nothing for it either.
    let let_go = |unseen: bool| {
        tell(State::Waiting, None, unseen);
        let shared = shared.clone();
        super::window::later(move |cx| {
            _ = window.update(cx, |_, window, _| {
                let mut news = shared.news();
                if news.state == State::Waiting && !news.stop {
                    news.renewed = true;
                    drop(news);
                    lay_under(window, &shared);
                    shared.news().renewed = false;
                    // What was let go is only given back with the device's next work, and none comes now.
                    window.with_renderer(|r| {
                        let device = r.downcast_ref::<WgpuRenderer>().and_then(|r| r.device());
                        _ = device.map(|(device, _)| device.poll(wgpu::PollType::Poll));
                    });
                }
            })
        });
    };
    let (mut tries, mut asked) = (0, None::<Instant>);
    while !shared.news().stop {
        shared.news().again = false;
        let result = Watch::new(ours.clone(), AROUND as u32, shared.waker.clone()).and_then(|mut watch| {
            loop {
                let mut news = shared.news();
                if news.stop || news.again {
                    return Ok(());
                }
                if std::mem::take(&mut news.resized) {
                    watch.look_again();
                }
                drop(news);
                match watch.next()? {
                    Seen::New(behind) => {
                        tries = 0;
                        // While a game is played the glass keeps its last picture.
                        if asked.is_none_or(|at| at.elapsed() >= GAME) {
                            while crate::gamecap::filled_monitor().is_some() && !shared.news().stop {
                                shared.waker.sleep(Some(GAME));
                            }
                            asked = Some(Instant::now());
                        }
                        tell(State::Shown, Some(behind), true);
                        // The desktop draws no window that nobody sees.
                        if !shared.drawn(Some(UNSEEN)) {
                            return Ok(());
                        }
                    }
                    Seen::Hidden => let_go(false),
                    Seen::Woken => {}
                }
            }
        });
        let Err(e) = result else {
            // Nothing watches the desktop until the window draws itself again.
            if !shared.drawn(Some(Duration::ZERO)) {
                let_go(true);
                shared.drawn(None);
            }
            continue;
        };
        // The window can have closed this moment.
        if shared.news().stop {
            return;
        }
        tries += 1;
        if tries == 4 {
            crate::applog::line(&format!("The glass effect stopped: {e:#}"));
        }
        tell(if tries > 3 { State::Failed(e.to_string()) } else { State::Waiting }, None, false);
        shared.waker.sleep(Some(Duration::from_millis(if tries > 3 { 10_000 } else { 500 })));
    }
}

/// Draws small pictures of glass, to choose from.
pub enum Sample {
    Whole(draw::Sample),
    Tone(image::RgbaImage),
}

/// The same without a window.
#[cfg(test)]
pub fn sample_over(behind: &image::RgbaImage) -> Result<Sample, String> {
    draw::Sample::alone(behind).map(Sample::Whole)
}

/// Small pictures of glass over this one.
pub fn sample(window: &Window, behind: &image::RgbaImage) -> Result<Sample, String> {
    if only_tone() { Ok(Sample::Tone(behind.clone())) } else { draw::Sample::new(window, behind).map(Sample::Whole) }
}

impl Sample {
    pub fn picture(&mut self, look: &Look, size: (u32, u32)) -> Result<image::RgbaImage, String> {
        match self {
            Sample::Whole(sample) => sample.picture(look, size),
            Sample::Tone(behind) => Ok(tone::blurred(behind, look, size)),
        }
    }
}
