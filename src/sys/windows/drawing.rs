//! Drawing on the frozen screen: a window over the screens that the picked area is on, above the
//! picker, which goes once this one is over. The helper thread asks for it and waits; its own windows
//! and timers go on meanwhile.

use super::pickpaint::dim_value;
use super::window;
use crate::capture::Rect;
use crate::frozen::{self, Answer, Drawn, On, Screen};
use crate::icons::{geo::Color32, Brush, Pic};
use crate::tasks::Shared;
use gpui::{canvas, div, prelude::*, AnyView, App, AsyncApp, Bounds, Context, Window, WindowKind, WindowOptions};
use image::RgbaImage;
use std::sync::mpsc::{channel, Sender, TryRecvError};
use std::sync::Arc;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The drawing is over. An error: the window couldn't be opened.
type Over = Result<(), String>;

/// The frozen screens and the window that lies over them.
pub struct Ground {
    pub picture: RgbaImage,
    /// Where the picture is on the desktop.
    pub place: Rect,
    /// What was picked, on the desktop.
    pub area: Rect,
}

/// The screens that show a part of this area, in one piece.
pub fn screens_of(area: Rect, all: Rect) -> Rect {
    let touched = crate::capture::monitor_list().into_iter().map(|(r, _)| r).filter(|r| r.intersect(&area).is_some());
    let around = touched.reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
    });
    around.and_then(|r| r.intersect(&all)).unwrap_or(all)
}

/// Lets the person draw on the area, over the window `picker` of this thread. The area that comes back
/// is on the desktop, too. None: called off. An error: the window couldn't be opened.
pub fn draw_on(ground: Ground, picker: HWND, shared: &Arc<Shared>) -> Result<Option<Drawn>, String> {
    let place = ground.place;
    // Nothing in it does anything now, and a click there would put it in front of the drawing.
    unsafe { EnableWindow(picker, 0) };
    let (over, shared) = (channel(), shared.clone());
    let tell = Tell { over: over.0, picker: picker as isize };
    window::later(move |cx| {
        cx.spawn(async move |cx| {
            let over = over_screens(ground, shared, cx).await;
            let _ = tell.over.send(over);
        })
        .detach();
    });
    loop {
        match over.1.try_recv() {
            Ok(over) => {
                over?;
                // (Taken only here: until then the way out can still have it.)
                let on_desktop = |d: Drawn| Drawn { area: Rect { x: d.area.x + place.x, y: d.area.y + place.y, ..d.area }, ..d };
                return Ok(frozen::made().map(on_desktop));
            }
            // (The windows' thread is gone.)
            Err(TryRecvError::Disconnected) => return Ok(None),
            Err(TryRecvError::Empty) => {}
        }
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        if unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } <= 0 {
            unsafe { PostQuitMessage(0) };
            return Ok(None);
        }
        // (Hotkeys and what is meant for the thread itself: not while an area is picked.)
        if !msg.hwnd.is_null() && msg.message != WM_HOTKEY {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Wakes the thread that waits, also when nothing was made. (With a message to its window: one to the
/// thread is lost while a menu is open.)
struct Tell {
    over: Sender<Over>,
    picker: isize,
}

impl Drop for Tell {
    fn drop(&mut self) {
        // The other end sees that it's over only after this one is gone.
        self.over = channel().0;
        unsafe { PostMessageW(self.picker as _, WM_NULL, 0, 0) };
    }
}

async fn over_screens(ground: Ground, shared: Arc<Shared>, cx: &mut AsyncApp) -> Over {
    let Ground { picture, place, area } = ground;
    let inside = move |r: Rect| Rect { x: r.x - place.x, y: r.y - place.y, ..r };
    let screens = crate::capture::monitor_list().into_iter().filter_map(|(r, _)| r.intersect(&place)).map(inside).collect();
    let on = On::new((0, 0), 1.0, screens);
    let pic = Pic::exact(&picture);
    let options = WindowOptions { titlebar: None, kind: WindowKind::PopUp, focus: false, show: false, is_resizable: false, is_minimizable: false, ..Default::default() };
    let opened = cx.open_window(window::for_desktop(options), move |window, cx| {
        let (over, answer) = frozen::show(Screen { picture, pic: pic.clone(), area: inside(area) }, on, shared, window, cx);
        cx.new(|_| Shown { pic, over, answer: Some(answer) })
    });
    let opened = opened.await.map_err(|e| e.to_string())?;
    // Placed here, where nothing of the app is in use: the window tells it of its new size.
    let Ok((hwnd, Some(answer))) = opened.update(cx, |over, window, _| (window::hwnd_of(window), over.answer.take())) else { return Ok(()) };
    window::cover(hwnd, place);
    answer.wait().await;
    // At once: until it's gone, it would count as a program that fills the screen.
    window::hide(hwnd);
    let _ = opened.update(cx, |over, window, cx| {
        over.pic.free(cx);
        window.remove_window();
    });
    Ok(())
}

/// The frozen screens as the picker shows them, and what is drawn over them.
struct Shown {
    pic: Pic,
    over: AnyView,
    /// Until it's waited for.
    answer: Option<Answer>,
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pic = self.pic.clone();
        let paint = move |all: Bounds<_>, _: (), window: &mut Window, cx: &mut App| {
            let (mut b, all) = (Brush { window, cx }, all.into());
            b.pic(all, &pic, 0.0);
            // As dark as the picker had it.
            b.fill(all, 0.0, Color32::from_black_alpha(u8::MAX - dim_value(u8::MAX)));
        };
        div().size_full().relative().child(canvas(|_, _, _| (), paint).absolute().inset_0()).child(self.over.clone())
    }
}
