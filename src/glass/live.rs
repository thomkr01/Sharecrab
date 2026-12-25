//! Keeps a window's glass up to date on a thread of its own. It sleeps until something behind the
//! window changes or the window does. While nobody sees the window, it holds nothing.

use crate::locks::Mutex;
use super::canvas::AROUND;
use super::draw::Drawing;
use super::{film::Film, Look, State};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The least time between two pictures (in ms): in front, and behind another window.
const FRONT: i64 = 33;
const BEHIND: i64 = 100;

enum Order {
    Look(Look),
    Stop,
}

/// The event the glass's thread sleeps on. The last one that has it closes it.
#[derive(Clone)]
pub struct News(Arc<Event>);

struct Event(isize);

impl News {
    fn new() -> Option<News> {
        unsafe { CreateEventW(None, false, true, None) }.ok().map(|e| News(Arc::new(Event(e.0 as isize))))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.0 .0 as _)
    }

    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.handle()) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(HANDLE(self.0 as _)) };
    }
}

pub struct Live {
    orders: mpsc::Sender<Order>,
    news: News,
    state: Arc<Mutex<State>>,
    told: Look,
}

impl Live {
    /// `changed` is called on the glass's own thread after each change of the state.
    pub fn new(window: &gpui::Window, look: Look, changed: impl Fn() + Send + 'static) -> Option<Live> {
        let hwnd = crate::sys::window::hwnd_of(window);
        let news = News::new()?;
        let (orders, inbox) = mpsc::channel();
        let state = Arc::new(Mutex::new(State::Waiting));
        let (told, shared, its) = (look.clone(), state.clone(), news.clone());
        let tell = move |s: State| {
            let mut t = shared.lock().unwrap_or_else(|e| e.into_inner());
            if *t != s {
                *t = s;
                drop(t);
                changed();
            }
        };
        std::thread::Builder::new()
            .name("glass".into())
            .spawn(move || Glass { hwnd: HWND(hwnd as _), news: its, look, drawing: None, film: None, screen: Default::default(), at: RECT::default(), drawn: false }.run(inbox, tell))
            .ok()?;
        Some(Live { orders, news, state, told })
    }

    /// Whether it is the glass of this window. (Windows' main window stays the same.)
    pub fn is_of(&self, _: &gpui::Window) -> bool {
        true
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn look(&mut self, look: Look) {
        if self.told != look {
            self.told = look.clone();
            self.order(Order::Look(look));
        }
    }

    fn order(&self, o: Order) {
        if self.orders.send(o).is_ok() {
            self.news.set();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.order(Order::Stop);
    }
}

/// Nothing to do: each event wakes the thread, and that is all it's for.
unsafe extern "system" fn heard(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {}

struct Glass {
    hwnd: HWND,
    look: Look,
    drawing: Option<Drawing>,
    film: Option<Film>,
    /// (After the two above: they set it as long as they live.)
    news: News,
    /// The screen that the drawing has a picture of, and where it is.
    screen: (HMONITOR, RECT),
    /// The inside of the window on the screen, as last drawn.
    at: RECT,
    /// Whether the layer shows the newest screen: a new one is drawn whatever changed.
    drawn: bool,
}

/// What a turn came to.
enum Turn {
    Shown,
    /// Not filmed because of a game, to be looked at again soon; whether there is an older picture.
    Paused(bool),
    Waiting,
}

impl Glass {
    fn run(mut self, inbox: mpsc::Receiver<Order>, tell: impl Fn(State)) {
        crate::rec_native::keep_com();
        let hooks = unsafe {
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(self.hwnd, Some(&mut pid));
            let hook = |from, to, pid, thread| SetWinEventHook(from, to, None, Some(heard), pid, thread, WINEVENT_OUTOFCONTEXT);
            [
                hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0, 0),
                hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, pid, thread),
                hook(EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, pid, thread),
                hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, pid, thread),
                hook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, pid, thread),
            ]
        };
        let mut tries = 0;
        // After trouble: no new try before this.
        let mut rest = Instant::now();
        let mut again = false;
        'on: loop {
            loop {
                match inbox.try_recv() {
                    Ok(Order::Look(l)) => (self.look, again) = (l, true),
                    Ok(Order::Stop) | Err(mpsc::TryRecvError::Disconnected) => break 'on,
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let left = rest.saturating_duration_since(Instant::now()).as_millis() as u32;
            let wait = if left > 0 {
                left
            } else {
                match self.turn(std::mem::take(&mut again)) {
                    Ok(turn) => {
                        // Fine for a while: later trouble (a new graphics driver) gets its own tries.
                        if rest.elapsed().as_secs() > 30 {
                            tries = 0;
                        }
                        let (state, wait) = match turn {
                            Turn::Shown => (State::Shown, u32::MAX),
                            Turn::Paused(true) => (State::Shown, 1500),
                            Turn::Paused(false) => (State::Waiting, 1500),
                            Turn::Waiting => (State::Waiting, u32::MAX),
                        };
                        tell(state);
                        wait
                    }
                    Err(e) => {
                        self.let_go();
                        tries += 1;
                        let slow = tries > 3;
                        if tries == 4 {
                            crate::applog::line(&format!("The glass effect stopped: {e}"));
                        }
                        tell(if slow { State::Failed(e.message()) } else { State::Waiting });
                        let ms = if slow { 10_000 } else { 500 };
                        rest = Instant::now() + Duration::from_millis(ms);
                        ms as u32
                    }
                }
            };
            unsafe {
                MsgWaitForMultipleObjects(Some(&[self.news.handle()]), false, wait, QS_ALLINPUT);
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
        }
        for h in hooks {
            let _ = unsafe { UnhookWinEvent(h) };
        }
    }

    fn let_go(&mut self) {
        self.film = None;
        self.drawing = None;
        self.drawn = false;
    }

    /// Whether the window is on a screen. It can still lie behind others.
    fn seen(&self) -> bool {
        let mut cloaked = 0u32;
        unsafe {
            let _ = DwmGetWindowAttribute(self.hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as _, 4);
            IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() && cloaked == 0
        }
    }

    /// Do what is due. `again`: the look has changed.
    fn turn(&mut self, mut again: bool) -> windows::core::Result<Turn> {
        let (mut r, mut p) = (RECT::default(), POINT::default());
        if !self.seen() {
            self.let_go();
            return Ok(Turn::Waiting);
        }
        let monitor = unsafe {
            GetClientRect(self.hwnd, &mut r)?;
            let _ = ClientToScreen(self.hwnd, &mut p);
            MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST)
        };
        if r.right < 1 || r.bottom < 1 {
            return Ok(Turn::Waiting);
        }
        if let Some(d) = &self.drawing {
            d.lost()?;
        }
        let at = RECT { left: p.x, top: p.y, right: p.x + r.right, bottom: p.y + r.bottom };
        again |= at != self.at;
        // Whether a corner is on another screen.
        let goes_on = [(at.left, at.top), (at.right - 1, at.top), (at.left, at.bottom - 1), (at.right - 1, at.bottom - 1)].into_iter().any(|(x, y)| {
            let there = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
            !there.is_invalid() && there != monitor
        });
        self.at = at;
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
        let screen = (monitor, info.rcMonitor);
        if self.drawing.is_none() {
            let new = Drawing::new(self.hwnd, (r.right as u32, r.bottom as u32))?;
            // (Without it, a lost driver is only seen at the next turn.)
            let _ = new.watch(self.news.handle());
            self.drawing = Some(new);
        }
        let Some(drawing) = &mut self.drawing else { return Ok(Turn::Waiting) };
        if screen != self.screen {
            self.screen = screen;
            self.film = None;
            self.drawn = false;
            drawing.forget_screen();
        }
        let front = unsafe { GetForegroundWindow() } == self.hwnd;
        // While a game is played nothing is filmed: the glass keeps its last picture.
        let paused = !front && crate::gamecap::filled_monitor().is_some();
        let pace = if front { FRONT } else { BEHIND };
        match &mut self.film {
            _ if paused => self.film = None,
            Some(film) => film.pace(pace),
            None => self.film = Some(Film::start(drawing.device(), monitor, self.hwnd, self.news.clone(), pace)?),
        }
        let area = screen.1;
        let at = RECT { left: at.left - area.left, top: at.top - area.top, right: at.right - area.left, bottom: at.bottom - area.top };
        let mut kept = Ok(());
        if let Some(film) = &mut self.film {
            let edge = AROUND as i32;
            film.newest(|picture, parts| {
                kept = drawing.keep(picture);
                // What changed elsewhere on the screen is only kept.
                again |= parts.is_none_or(|p| p.iter().any(|r| r.left < at.right + edge && r.right > at.left - edge && r.top < at.bottom + edge && r.bottom > at.top - edge));
            })?;
        }
        kept?;
        if !drawing.has_screen() {
            return Ok(if paused { Turn::Paused(false) } else { Turn::Waiting });
        }
        if again || !self.drawn {
            drawing.draw(at, goes_on, &self.look)?;
            self.drawn = true;
        }
        Ok(if paused { Turn::Paused(true) } else { Turn::Shown })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Pane;
    use super::*;

    /// All of it but showing it: a window that nobody sees, and the film of the screen without it.
    #[test]
    fn a_window_gets_a_layer_and_a_film_without_itself() {
        if let Some(why) = super::super::missing() {
            return println!("Not here: {why}");
        }
        crate::rec_native::keep_com();
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, windows::core::w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 0, 0, 300, 200, None, None, None, None).unwrap();
            let news = News::new().unwrap();
            let mut drawing = Drawing::new(hwnd, (300, 200)).expect("a layer");
            let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            drawing.watch(news.handle()).expect("told when the driver goes");
            let mut film = Film::start(drawing.device(), screen, hwnd, news.clone(), FRONT).expect("a film");
            // The first picture comes at once, and the glass is drawn from it.
            let until = Instant::now() + Duration::from_secs(5);
            while !drawing.has_screen() && Instant::now() < until {
                MsgWaitForMultipleObjects(Some(&[news.handle()]), false, 100, QS_ALLINPUT);
                film.newest(|picture, parts| {
                    assert!(drawing.has_screen() || parts.is_none(), "all of the first picture is new");
                    drawing.keep(picture).expect("kept")
                }).expect("a picture");
            }
            assert!(drawing.has_screen());
            for size in [300, 700, 1500, 200] {
                drawing.draw(RECT { left: -20, top: 10, right: size - 20, bottom: 210 }, size == 700, &Look { blur: 3.0, clearer: 1.0, panes: vec![Pane::default(); 2] }).expect("drawn");
            }
            drop((film, drawing));
            let _ = DestroyWindow(hwnd);
        }
    }
}
