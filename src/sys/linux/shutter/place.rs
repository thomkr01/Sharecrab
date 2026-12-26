//! Where the card is, and where Sharecrab's window comes. All places are in the units of the windows that lie over
//! all others (`over`).

use crate::capture::Rect;
use crate::icons::render_image;
use crate::sys::cardpicture::{began_on, UPDATE_CARD};
use crate::sys::linux::over;
use crate::sys::linux::window::{own_bar, within};
use gpui::{px, size, RenderImage};
use sharecrab_linux::{around, gnome, windows, Can, Place, Seen, MAXIMISED};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How far the card's shadow goes, at 100 %.
pub const SHADOW: f32 = 48.0;

/// The card that a Sharecrab shows already.
pub struct Old {
    /// Without its frame.
    pub at: Rect,
    /// Whether it has a card's shape. A desktop that places all windows can make it as large as the screen.
    pub shaped: bool,
    /// A picture of it and what is around it: its frame and its shadow give way to the new card's.
    pub around: Option<(Arc<RenderImage>, Rect)>,
}

/// Sharecrab's window, or where it will be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Goal {
    /// With its frame.
    pub outer: Rect,
    /// Its inside at 100 %, or what that goes back to from a full screen.
    pub at: [i32; 4],
    pub full: bool,
}

/// What is on the screen before the card comes.
#[derive(Default)]
pub struct Found {
    pub old: Option<Old>,
    /// When the C and the waves of that card began to move.
    pub began: Option<[Instant; 2]>,
    /// The main window: with its frame, and its inside.
    main: Option<(Rect, Option<Rect>)>,
    main_full: bool,
    /// Of a new window: left, right, top and bottom.
    frame: [i32; 4],
}

fn rect(p: Place) -> Rect {
    Rect { x: p.x, y: p.y, w: p.width as i32, h: p.height as i32 }
}

/// The windows of the Sharecrab that runs from `exe`.
fn windows_of(exe: &Path) -> Vec<Seen> {
    let of = crate::install::copies_of(exe);
    let mine = |w: &Seen| w.process.is_some_and(|p| of.contains(&p));
    around::windows().unwrap_or_default().into_iter().filter(mine).collect()
}

/// How long the card of the Sharecrab that runs takes at most until it's there and drawn, and how often to look.
const COMES: Duration = Duration::from_secs(1);
const AGAIN: Duration = Duration::from_millis(15);

/// Looks for the windows of the Sharecrab that runs. `card`: also for its card. That one can still be on its way:
/// the setup can be faster.
pub fn look(exe: &Path, card: bool) -> Found {
    let since = Instant::now();
    loop {
        let (found, drawn) = look_once(exe, card);
        if drawn || !card || around::can() != Can::Yes || since.elapsed() > COMES {
            return found;
        }
        std::thread::sleep(AGAIN);
    }
}

/// And whether its card is there with all that is on it.
fn look_once(exe: &Path, card: bool) -> (Found, bool) {
    let all = if around::can() == Can::Yes { windows_of(exe) } else { Vec::new() };
    let titled = |title: &str| all.iter().find(|w| w.title == title);
    let main = titled(crate::APP_NAME);
    let mut found = Found {
        main: main.map(|w| (rect(over::in_our_units(w.place)), around::inner(w).ok().map(rect))),
        main_full: main.is_some_and(|w| w.states.contains(&MAXIMISED)),
        // (Where nobody tells it, windows have no frame, or the desktop chooses their place anyway.)
        frame: windows::frame().unwrap_or_default(),
        ..Found::default()
    };
    // (Any other desktop could ask the person for the picture, or has other units.)
    if let Some(w) = titled(crate::titlebar::UPDATE_TITLE).filter(|_| card) {
        let seen = match around::inner(w) {
            Ok(at) => look_at(rect(at), rect(w.place)),
            Err(_) => below_title(rect(over::in_our_units(w.place))).map(|at| (Old { at, shaped: true, around: None }, None)),
        };
        if let Some((old, began)) = seen {
            (found.old, found.began) = (Some(old), began);
        }
    }
    let told = crate::sys::linux::install::card_began();
    // (Without a picture of it, there is nothing more to wait for.)
    let drawn = found.began.is_some() || found.old.as_ref().is_some_and(|old| told.is_some() || old.around.is_none());
    found.began = told.or(found.began).filter(|_| crate::sys::pc::moves());
    (found, drawn)
}

/// The card in its window, where the desktop doesn't tell the window's inside: a title bar can be above it.
fn below_title(outer: Rect) -> Option<Rect> {
    let h = (outer.w as f32 * UPDATE_CARD.1 / UPDATE_CARD.0).round() as i32;
    let bar = outer.h - h;
    (-2..=outer.w / 8).contains(&bar).then(|| Rect { y: outer.y + bar.max(0), h, ..outer })
}

fn look_at(at: Rect, outer: Rect) -> Option<(Old, Option<[Instant; 2]>)> {
    let (w, h) = (UPDATE_CARD.0 as i32, UPDATE_CARD.1 as i32);
    let shaped = (at.h as f32 - at.w as f32 * UPDATE_CARD.1 / UPDATE_CARD.0).abs() <= 2.0;
    let far = if shaped { (SHADOW * at.w as f32 / UPDATE_CARD.0).round() as i32 } else { 0 };
    let all = Rect { x: outer.x - far, y: outer.y - far, w: outer.w + 2 * far, h: outer.h + 2 * far };
    let on = windows::screens().or_else(|_| sharecrab_linux::screens::list()).ok()?.into_iter().map(|s| rect(s.place)).find(|s| s.contains(at.x + at.w / 2, at.y + at.h / 2))?;
    let all = all.intersect(&on)?;
    let picture = crate::capture::grab(all, false);
    let then = Instant::now();
    // (A Wayland screen with a scale has more pixels than units.)
    let picture = picture.filter(|p| p.dimensions() == (all.w as u32, all.h as u32));
    let began = |at: &Rect| {
        let card = image::imageops::crop_imm(picture.as_ref()?, (at.x - all.x).max(0) as u32, (at.y - all.y).max(0) as u32, at.w as u32, at.h as u32).to_image();
        began_on(&card, then)
    };
    // (In a window that the desktop made larger, it can still have its own size, in the corner.)
    let corner = Rect { w, h, ..at };
    let (at, shaped, began) = if let Some(began) = began(&at) {
        (at, shaped, Some(began))
    } else if let Some(began) = Some(corner).filter(|c| at.w > c.w && at.h > c.h).and_then(|c| began(&c)) {
        (corner, true, Some(began))
    } else {
        (at, shaped, None)
    };
    // (The question before it has another shape too.)
    if !shaped && began.is_none() {
        return None;
    }
    Some((Old { at, shaped, around: picture.map(|p| (render_image(p), all)) }, began))
}

/// Whether the place of Sharecrab's next window is known, or the desktop tells it once it's there.
pub fn is_told() -> bool {
    around::can() == Can::Yes || gnome::centres()
}

/// Whether that window surely comes where the goal is.
pub fn is_sure() -> bool {
    over::knows_pointer() || gnome::centres()
}

/// What a new window can have of this screen, and `true` where the desktop gives it all of that.
pub fn free(screen: Rect) -> (Rect, bool) {
    if let Some(free) = around::free() {
        return (rect(free), true);
    }
    let place = Place { x: screen.x, y: screen.y, width: screen.w as u32, height: screen.h as u32 };
    (if over::on_x11() { rect(windows::free(&place)) } else { screen }, false)
}

impl Found {
    pub fn is_open(&self) -> bool {
        self.main.is_some()
    }

    /// The middle of what is there: the card comes on that screen.
    pub fn near(&self) -> Option<(i32, i32)> {
        let at = self.old.as_ref().map(|old| old.at).or(self.main.map(|main| main.0))?;
        Some((at.x + at.w / 2, at.y + at.h / 2))
    }

    /// `was`: where the window was, as `native::place_of` tells it. `free`: see there. `k`: how many units one of
    /// a window at 100 % is.
    pub fn goal(&self, was: Option<&[f32]>, free: (Rect, bool), k: f32) -> Goal {
        self.goal_with(was, free, room().unwrap_or(free.0), k, own_bar(&crate::settings::Settings::load()), over::knows_pointer(), gnome::centres())
    }

    /// `room`: what all screens leave free. `own_bar`: the window draws its own title bar. `chooses`: a window can choose its place.
    /// `centres`: the desktop puts each new one in the middle.
    fn goal_with(&self, was: Option<&[f32]>, (free, fills): (Rect, bool), room: Rect, k: f32, own_bar: bool, chooses: bool, centres: bool) -> Goal {
        let [left, right, top, bottom] = if own_bar { [0; 4] } else { self.frame };
        let inside = |o: &Rect| Rect { x: o.x + left, y: o.y + top, w: o.w - left - right, h: o.h - top - bottom };
        let outside = |i: &Rect| Rect { x: i.x - left, y: i.y - top, w: i.w + left + right, h: i.h + top + bottom };
        let at_100 = |r: &Rect| [r.x, r.y, r.w, r.h].map(|v| (v as f32 / k).round() as i32);
        // (Many X11 desktops move a new window that is partly out of sight. In its new place, it isn't seen beside the shutter.)
        let seen = |r: Rect| if chooses { moved_into(r, &room) } else { r };
        let was = was.filter(|p| p.len() >= 5);
        let (w, h) = was.map_or_else(|| crate::titlebar::with_bar(crate::titlebar::ROOM, own_bar), |p| (p[2], p[3]));
        let wanted = within(size(px(w), px(h)), (free.w as f32 / k, free.h as f32 / k), if fills { 2.0 } else { 1.0 });
        let (w, h) = ((f32::from(wanted.width) * k).round() as i32, (f32::from(wanted.height) * k).round() as i32);
        // In the middle of what is free, with its frame.
        let middle = outside(&Rect { x: 0, y: 0, w, h });
        let middle = inside(&Rect { x: free.x + (free.w - middle.w) / 2, y: free.y + (free.h - middle.h) / 2, ..middle });
        let placed = was.filter(|_| chooses).map(|p| Rect { x: (p[0] * k).round() as i32, y: (p[1] * k).round() as i32, w, h });
        // (Not on a screen that is gone.)
        let placed = placed.filter(|p| free.contains(p.x + p.w / 2, p.y + p.h / 2)).map_or(middle, |p| inside(&seen(outside(&p))));
        if let Some((outer, inner)) = self.main {
            let was_at = (outer.x, outer.y);
            let outer = if self.main_full { outer } else { seen(outer) };
            let inner = inner.map(|i| if self.main_full { i } else { Rect { x: i.x + outer.x - was_at.0, y: i.y + outer.y - was_at.1, ..i } });
            let at = if self.main_full { middle } else { inner.unwrap_or_else(|| inside(&outer)) };
            let again = Rect { x: free.x + (free.w - outer.w) / 2, y: free.y + (free.h - outer.h) / 2, ..outer };
            return Goal { outer: if centres && !self.main_full { again } else { outer }, at: at_100(&at), full: self.main_full };
        }
        let full = was.is_some_and(|p| p[4] == 1.0);
        // (Told by the desktop, before the window closed.)
        let told = was.and_then(|p| p.get(5..9)).map(|p| Rect { x: p[0] as i32, y: p[1] as i32, w: p[2] as i32, h: p[3] as i32 });
        let outer = if full { free } else { told.filter(|r| r.w > 0 && !centres).unwrap_or(if fills { free } else { outside(&placed) }) };
        Goal { outer, at: at_100(&placed), full }
    }
}

/// What all screens leave free, on X11.
fn room() -> Option<Rect> {
    let all: Vec<_> = windows::screens().ok()?.iter().map(|s| rect(windows::free(&s.place))).collect();
    (!all.is_empty()).then(|| around_all(&all))
}

/// The same window, moved as little as it takes to see all of it. (One that is too large begins at the top left.)
fn moved_into(r: Rect, room: &Rect) -> Rect {
    Rect { x: r.x.min(room.x + room.w - r.w).max(room.x), y: r.y.min(room.y + room.h - r.h).max(room.y), ..r }
}

/// The card in the middle of the window.
pub fn card_in(goal: &Rect, k: f32) -> Rect {
    let (w, h) = ((UPDATE_CARD.0 * k).round() as i32, (UPDATE_CARD.1 * k).round() as i32);
    Rect { x: goal.x + (goal.w - w) / 2, y: goal.y + (goal.h - h) / 2, w, h }
}

/// With room for the window's borders around it.
pub fn lies_in(card: &Rect, window: &Rect) -> bool {
    let room = card.w / 20;
    card.x - room >= window.x && card.y >= window.y && card.x + card.w + room <= window.x + window.w && card.y + card.h + room <= window.y + window.h
}

/// The area that holds all of these.
pub fn around_all(all: &[Rect]) -> Rect {
    let edge = |of: fn(&Rect) -> i32| all.iter().map(of);
    let (x, y) = (edge(|r| r.x).min().unwrap_or(0), edge(|r| r.y).min().unwrap_or(0));
    Rect { x, y, w: edge(|r| r.x + r.w).max().unwrap_or(0) - x, h: edge(|r| r.y + r.h).max().unwrap_or(0) - y }
}

/// How long to look for Sharecrab's window at most, and how long its place has to be the same.
const LOOKS: Duration = Duration::from_millis(600);
const STANDS: Duration = Duration::from_millis(16);

/// Where the main window of this process is, once it stands still there. None: nobody tells it.
pub fn stands(process: u32) -> Option<Rect> {
    if around::can() != Can::Yes {
        return None;
    }
    let since = Instant::now();
    let mut last = None;
    loop {
        let now = around::windows().ok()?.into_iter().find(|w| w.process == Some(process) && w.title == crate::APP_NAME).map(|w| over::in_our_units(w.place));
        if now.is_some() && now == last || since.elapsed() > LOOKS {
            return now.or(last).map(rect);
        }
        last = now;
        std::thread::sleep(STANDS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: Rect = Rect { x: 0, y: 32, w: 1920, h: 1048 };

    #[test]
    fn the_card_grows_to_where_the_window_comes() {
        let found = Found { frame: [5, 5, 29, 5], ..Found::default() };
        let goal = |was: Option<&[f32]>, own_bar, chooses| found.goal_with(was, (FREE, false), FREE, 1.0, own_bar, chooses, false);
        let was = [100.0, 200.0, 1000.0, 700.0, 0.0];
        assert_eq!(goal(Some(&was), false, true), Goal { outer: Rect { x: 95, y: 171, w: 1010, h: 734 }, at: [100, 200, 1000, 700], full: false });
        assert_eq!(goal(Some(&was), true, true).outer, Rect { x: 100, y: 200, w: 1000, h: 700 }, "it draws its own bar");
        assert_eq!(goal(Some(&was), true, false).outer, Rect { x: 460, y: 206, w: 1000, h: 700 }, "the desktop chooses: the middle");
        let gone = [5000.0, 200.0, 1000.0, 700.0, 0.0];
        assert_eq!(goal(Some(&gone), true, true).outer, Rect { x: 460, y: 206, w: 1000, h: 700 }, "that screen is gone");
        let full = [100.0, 200.0, 1000.0, 700.0, 1.0];
        assert_eq!(goal(Some(&full), true, true), Goal { outer: FREE, at: [100, 200, 1000, 700], full: true });
        assert_eq!(goal(None, false, true).outer.w, 1190, "a first start");
    }

    #[test]
    fn a_desktop_that_fills_the_screen_with_windows_is_believed() {
        let found = Found::default();
        let was = [0.0, 0.0, 900.0, 600.0, 0.0, 960.0, 32.0, 960.0, 1048.0];
        assert_eq!(found.goal_with(Some(&was), (FREE, true), FREE, 1.0, false, false, false).outer, Rect { x: 960, y: 32, w: 960, h: 1048 }, "beside another window");
        assert_eq!(found.goal_with(Some(&was[..5]), (FREE, true), FREE, 1.0, false, false, false).outer, FREE, "not told, as before 0.5.1");
    }

    #[test]
    fn a_window_that_is_there_keeps_its_place() {
        let (outer, inner) = (Rect { x: 95, y: 171, w: 1010, h: 734 }, Rect { x: 100, y: 200, w: 1000, h: 700 });
        let found = Found { main: Some((outer, Some(inner))), ..Found::default() };
        let goal = |chooses, centres| found.goal_with(None, (FREE, false), FREE, 1.0, false, chooses, centres);
        assert_eq!(goal(true, false), Goal { outer, at: [100, 200, 1000, 700], full: false });
        assert_eq!(goal(false, true).outer, Rect { x: 455, y: 189, w: 1010, h: 734 }, "each new window comes in the middle");
        let beyond = Found { main: Some((Rect { x: 1095, ..outer }, Some(Rect { x: 1100, ..inner }))), ..Found::default() };
        assert_eq!(beyond.goal_with(None, (FREE, false), FREE, 1.0, false, true, false), Goal { outer: Rect { x: 910, ..outer }, at: [915, 200, 1000, 700], full: false }, "it was partly out of sight");
    }

    #[test]
    fn a_card_is_found_below_its_title_bar() {
        let card = Rect { x: 700, y: 395, w: UPDATE_CARD.0 as i32, h: UPDATE_CARD.1 as i32 };
        assert_eq!(below_title(card), Some(card));
        assert_eq!(below_title(Rect { y: card.y - 30, h: card.h + 30, ..card }), Some(card));
        assert_eq!(below_title(Rect { h: 700, ..card }), None, "the question before it");
    }

    #[test]
    fn the_card_lies_in_the_window_or_goes_there() {
        let window = Rect { x: 300, y: 200, w: 1200, h: 800 };
        assert!(lies_in(&card_in(&window, 1.0), &window));
        assert!(!lies_in(&Rect { x: 700, y: 395, w: 520, h: 250 }, &Rect { x: 0, y: 0, w: 960, h: 1040 }));
    }
}
