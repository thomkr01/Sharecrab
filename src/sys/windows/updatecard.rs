//! The update's card takes the place of the one that Sharecrab shows while it downloads: on the same spot of
//! the screen, with the C and the waves as far as they are there. From there it goes to where Sharecrab's
//! window was. (Up to version 0.5.0, Sharecrab shows its card in the middle of the screen.)

use crate::sys::cardpicture::{began_on, UPDATE_CARD};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How long it goes from one place to the other.
const GOES: Duration = Duration::from_millis(450);
/// How long the update waits at most for the picture of the other card. (A window that hangs never tells it.)
const LOOKS: Duration = Duration::from_millis(700);

/// The card that is on the screen already.
#[derive(Clone, Copy)]
pub struct Shown {
    hwnd: isize,
    at: RECT,
    /// When its C and its waves began to move.
    pub began: Option<[Instant; 2]>,
}

/// Looks for the card of the Sharecrab that runs from `exe`, on a thread of its own.
pub fn look(exe: PathBuf) -> impl FnOnce() -> Option<Shown> {
    let (tell, told) = channel();
    let since = Instant::now();
    crate::faults::spawn(crate::faults::Code::Background, move || find(&exe, &tell));
    move || {
        // (Its place is known at once. The thread ends with the rest.)
        let mut last = None;
        while let Ok(shown) = told.recv_timeout(LOOKS.saturating_sub(since.elapsed())) {
            last = Some(shown);
        }
        last
    }
}

/// The windows of the Sharecrab that runs from `exe` with this title, also hidden ones.
fn windows_of(exe: &Path, title: &str) -> Vec<HWND> {
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let of = crate::install::copies_of(exe);
    let next = |after: HWND| Some(unsafe { FindWindowExW(null_mut(), after, null(), title.as_ptr()) }).filter(|h| !h.is_null());
    std::iter::successors(next(null_mut()), |h| next(*h))
        .filter(|h| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(*h, &mut pid) };
            of.contains(&pid)
        })
        .collect()
}

/// Where the main window is, hidden by now, if Windows put it beside others: up to version 0.5.0, Sharecrab
/// notes the place that it had before.
pub fn main_place(exe: &Path) -> Option<Vec<f32>> {
    let window = windows_of(exe, crate::APP_NAME).into_iter().find(|h| super::place::side_by_side(*h as isize).is_some())?;
    super::place::place_of(window as isize)
}

fn find(exe: &Path, tell: &Sender<Shown>) -> Option<()> {
    let hwnd = windows_of(exe, crate::titlebar::UPDATE_TITLE).into_iter().find(|h| unsafe { IsWindowVisible(*h) } != 0)?;
    let at = place(hwnd)?;
    let (w, h) = size(&at);
    // (The question before it has another shape.)
    if (h as f32 - w as f32 * UPDATE_CARD.1 / UPDATE_CARD.0).abs() > 2.0 {
        return None;
    }
    let shown = Shown { hwnd: hwnd as isize, at, began: None };
    tell.send(shown).ok()?;
    let began = crate::sys::pc::moves().then(|| began(hwnd, (w as u32, h as u32))).flatten();
    tell.send(Shown { began, ..shown }).ok()
}

fn place(hwnd: HWND) -> Option<RECT> {
    let mut at = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { GetWindowRect(hwnd, &mut at) } != 0).then_some(at)
}

fn size(r: &RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

/// When its C and its waves began to move, read from its picture: it's a program that can't be asked.
fn began(hwnd: HWND, card: (u32, u32)) -> Option<[Instant; 2]> {
    let picture = crate::capture::print_window(hwnd, crate::capture::window_rect(hwnd)?, false)?;
    let then = Instant::now();
    if picture.dimensions() != card {
        return None;
    }
    began_on(&picture, then)
}

impl Shown {
    /// Puts the update's card, which isn't seen yet, over this one. Where it goes from there, unless it lies
    /// well in the window that had the place `over`.
    pub fn cover(&self, card: isize, over: Option<&[f32]>) -> Option<RECT> {
        let (hwnd, at) = (card as HWND, place(card as HWND)?);
        // (On another screen its size can be another one.)
        if !crate::sys::pc::moves() || size(&at) != size(&self.at) || !same_screen(&at, &self.at) {
            return None;
        }
        unsafe { SetWindowPos(hwnd, null_mut(), self.at.left, self.at.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        way(&self.at, &over.and_then(super::place::placed)?)
    }

    /// The update's card is shown over it.
    pub fn hide(&self, card: isize) {
        unsafe {
            // (Once it's drawn.)
            DwmFlush();
            DwmFlush();
            if GetForegroundWindow() == self.hwnd as HWND {
                SetForegroundWindow(card as HWND);
            }
            ShowWindowAsync(self.hwnd as HWND, SW_HIDE);
        }
    }
}

fn same_screen(a: &RECT, b: &RECT) -> bool {
    let on = |r: &RECT| unsafe { MonitorFromRect(r, MONITOR_DEFAULTTONEAREST) };
    on(a) == on(b)
}

/// Where a card goes to lie well in a window's place. None: it does already, or the window fills the screen.
fn way(card: &RECT, over: &(RECT, bool)) -> Option<RECT> {
    if over.1 || lies_in(card, &over.0) { None } else { super::place::middle_over(card, over) }
}

/// The setup's card, where the person has it, belongs to the window that has the place `over`. Where it goes
/// from there. (To another screen it goes at once: its size can be another one there.)
pub fn to_window(card: isize, card_size: (f32, f32), over: &[f32]) -> Option<RECT> {
    let (at, over_it) = (place(card as HWND)?, super::place::placed(over)?);
    if !crate::sys::pc::moves() {
        return None;
    }
    if !same_screen(&at, &over_it.0) {
        crate::native::as_card(card, card_size, Some(over));
        return None;
    }
    way(&at, &over_it)
}

/// With room for the window's borders around it.
fn lies_in(card: &RECT, window: &RECT) -> bool {
    let room = size(card).0 / 20;
    card.left - room >= window.left && card.top >= window.top && card.right + room <= window.right && card.bottom + room <= window.bottom
}

/// Moves a card there, unless a pointer moves it.
pub fn go(card: isize, to: &RECT) {
    let hwnd = card as HWND;
    let Some(from) = place(hwnd) else { return };
    let began = Instant::now();
    loop {
        if unsafe { DwmFlush() } != 0 {
            std::thread::sleep(Duration::from_millis(8));
        }
        let mut now = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..unsafe { std::mem::zeroed() } };
        let thread = unsafe { GetWindowThreadProcessId(hwnd, null_mut()) };
        if thread == 0 || unsafe { GetGUIThreadInfo(thread, &mut now) } != 0 && now.flags & GUI_INMOVESIZE != 0 {
            return;
        }
        let part = began.elapsed().as_secs_f32() / GOES.as_secs_f32();
        let k = crate::shutter::ease(part, 0.0, 1.0);
        let at = |from: i32, to: i32| from + ((to - from) as f32 * k).round() as i32;
        unsafe { SetWindowPos(hwnd, null_mut(), at(from.left, to.left), at(from.top, to.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
        if part >= 1.0 {
            return;
        }
    }
}

#[test]
fn the_card_stays_where_it_lies_in_the_window() {
    let rect = |left, top, w, h| RECT { left, top, right: left + w, bottom: top + h };
    let card = rect(700, 395, 520, 250);
    assert!(lies_in(&card, &rect(300, 200, 1200, 800)));
    assert!(!lies_in(&card, &rect(0, 0, 960, 1040)), "a window in the left half");
    assert!(!lies_in(&card, &rect(690, 395, 520, 250)), "no room for the borders");
    let window = rect(40, 60, 700, 560);
    assert!(way(&card, &(window, true)).is_none(), "a window that fills the screen");
    let to = way(&card, &(window, false)).unwrap();
    assert_eq!(size(&to), size(&card));
    assert!(lies_in(&to, &window) && way(&to, &(window, false)).is_none(), "it's there then");
}
