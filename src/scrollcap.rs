//! A scrolling capture from its start to its end: the page under an area is scrolled, by Sharecrab or
//! by the person, and its pictures are joined into one long one (scroll.rs). A small bar tells how far
//! it is, and an outline shows what is taken. All that it needs of the system it asks of a `System`,
//! so that it is the same on each.

use crate::area::Rect;
use crate::locks::Mutex;
use crate::tasks::{Event, Shared};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What a scrolling capture asks of the system. Places are in the pixels of the screens.
pub trait System {
    /// This part of the screens as it is now, without the pointer.
    fn grab(&self, r: Rect) -> Option<RgbaImage>;
    /// The screen that the middle of this area is on.
    fn monitor_of(&self, area: Rect) -> Rect;
    fn pointer(&self) -> (i32, i32);
    fn point_at(&self, x: i32, y: i32);
    /// Turns the wheel over the page, `NOTCH` for each of its steps: up, or `sideways` to the right.
    /// Below 0 the other way. False: it can't.
    fn wheel(&self, turn: i32, sideways: bool) -> bool;
    /// Whether Sharecrab can turn the wheel at all. If not, only the person scrolls.
    fn scrolls(&self) -> bool {
        true
    }
    fn shift_held(&self) -> bool;
    fn esc_held(&self) -> bool;
    /// Whether Esc is heard here while the page has the keyboard. If not, it isn't promised.
    fn hears_esc(&self) -> bool {
        true
    }
    fn main_button_held(&self) -> bool;
    /// The hotkey of the scrolling capture was pressed again. Asked in each round.
    fn asked_again(&self) -> bool;
    /// Shows the bar beside the area, never in its pictures. False: that can't be, and there is none.
    fn show_bar(&self, area: Rect, auto: bool) -> bool;
    fn update_bar(&self, text: &str, auto: bool);
    fn hide_bar(&self);
    /// The button of the bar that was pressed since this was asked last.
    fn pressed(&self) -> Option<Command>;
    /// Draws the outline, on a thread of its own, and moves it to where `goal` is until `stop`.
    /// `sideways`: its left and right edges move instead of the top and bottom.
    fn glide(area: Rect, monitor: Rect, sideways: bool, goal: &Mutex<Rect>, stop: &AtomicBool);
}

/// One step of the wheel.
pub const NOTCH: i32 = 120;

/// What the person asked for with the bar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Switch between Sharecrab scrolling and scrolling yourself.
    Switch,
    Reverse,
    Done,
    Cancel,
}

/// How a scrolling capture starts.
#[derive(Default)]
pub struct Start {
    /// The area as it was before scrolling (from the region picker's picture), for a page that moves already.
    pub first: Option<RgbaImage>,
    /// The person scrolls (else the setting decides).
    pub by_hand: bool,
    /// Started by holding the button and turning the wheel: letting go finishes it.
    pub hold: bool,
    /// The wheel turn that started it, passed on to the page (0 = none).
    pub wheel: i32,
}

/// The bar beside the page goes however the capture ends.
struct Bar<'a, S: System>(&'a S, bool);

impl<S: System> Drop for Bar<'_, S> {
    fn drop(&mut self) {
        if self.1 {
            self.0.hide_bar();
        }
    }
}

/// Scroll the page under an area and join its pictures into one long one. Stops at the end of the
/// page, when Esc is pressed, or at 30,000 pixels. The pointer is put over the area to scroll it
/// and put back afterwards.
pub fn capture<S: System>(system: &S, shared: &Arc<Shared>, area: Rect, start: Start) -> Option<RgbaImage> {
    // Shift and the wheel scroll sideways: then everything below is done with rows and columns
    // swapped. Known from the page's first move on.
    let sideways = std::cell::Cell::new(false);
    let turn = |r: Rect| if sideways.get() { turned(r) } else { r };
    let take = |r: Rect| system.grab(r).map(|p| if sideways.get() { crate::scroll::turned(&p) } else { p });
    let grab = || take(area);
    let mut shift = system.shift_held();
    let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
    let mut auto = system.scrolls() && !start.by_hand && !shared.settings().scroll_yourself;
    let mut back = system.pointer();
    let mut moved_pointer = false;
    // The pointer over the page, so the wheel turns reach it (only when Sharecrab scrolls).
    let mut point_at_page = |moved: &mut bool| {
        if !*moved {
            back = system.pointer();
            *moved = true;
        }
        system.point_at(area.x + area.w / 2, area.y + area.h / 2);
        std::thread::sleep(std::time::Duration::from_millis(150));
    };
    if auto {
        point_at_page(&mut moved_pointer);
    }
    let now = if start.wheel == 0 {
        // The picker's picture can be old: a list beside the page can have moved since. (Nobody scrolled yet.)
        if !auto {
            pause(60);
        }
        grab()
    } else {
        None
    };
    let Some(first) = now.or(start.first).or_else(grab) else {
        shared.send(Event::Failed("Nothing could be captured there.".into()));
        return None;
    };
    let mut stitch = crate::scroll::Stitch::new(first);
    stitch.upward = start.wheel > 0;
    let monitor = system.monitor_of(area);
    // How far the page reaches beyond the area, seen as it moves (for the outline). First looked
    // at before anything scrolls, with Shift also from side to side.
    let around = || take(turn(Rect { y: turn(monitor).y, h: turn(monitor).h, ..turn(area) }));
    let mut page = (area.y, area.y + area.h);
    let first = around();
    // The row of those pictures where the area begins. (An area can reach over the edge of its screen.)
    let begins = || u32::try_from(turn(area).y - turn(monitor).y).ok();
    if let Some((page, begins)) = first.clone().zip(begins()) {
        stitch.look_around(page, begins);
    }
    let mut seen = first.map(crate::scroll::Seen::from);
    // What is before and after the area can tell more than the area itself. (Where that can't be seen,
    // a page that looks the same is at the same place.)
    let look_around = |stitch: &mut crate::scroll::Stitch| match around().zip(begins()) {
        Some((page, first)) => stitch.look_around(page, first),
        None => (!stitch.undecided()).then_some(0),
    };
    let mut seen_across = None;
    if shift {
        sideways.set(true);
        seen_across = around();
        sideways.set(false);
    }
    let mut look_at = std::time::Instant::now();
    if start.wheel != 0 {
        // The turn that started it goes on to the page under the pointer.
        system.wheel(start.wheel, false);
    }
    let mut released_at: Option<std::time::Instant> = None;
    // The bar: progress and buttons, left out of the pictures. Without it, Esc and hotkeys still work.
    let has_bar = system.show_bar(area, auto);
    let bar = Bar(system, has_bar);
    if !has_bar && !auto && !system.hears_esc() && system.scrolls() {
        // The person would have no way to end it. Sharecrab ends it where the page ends.
        auto = true;
        point_at_page(&mut moved_pointer);
    }
    // The area outlined while it's captured, so it's clear what is being taken.
    let mut outline = Outline::new(S::glide, area, monitor, false);
    let esc = if system.hears_esc() { " Esc keeps what's joined," } else { "" };
    let how = if system.scrolls() { "scroll for yourself or let Sharecrab scroll" } else { "scroll through the page" };
    shared.send(Event::Status(format!("Scrolling capture: {how}; Done or the same hotkey finishes,{esc} Cancel throws it away.")));
    let (mut notches, mut still) = (1i32, 0);
    let mut gap = false;
    let mut last_wheel = std::time::Instant::now();
    let mut last_move = last_wheel;
    // (Where only a scroll bar shows that the page still glides, this tells it.)
    let mut last_change = last_wheel;
    let mut waiting = false;
    let mut travel = 0u32;
    let mut cancelled = false;
    // Frequent intermediate frames need not shorten the maximum page length.
    while stitch.height() < LONGEST_SCROLL {
        if system.asked_again() {
            break;
        }
        if has_bar {
            let text = if start.hold && !gap && !auto {
                bar::holding(stitch.height())
            } else {
                bar::status(auto, stitch.height(), stitch.shots, gap)
            };
            let direction = match (sideways.get(), stitch.upward) {
                (false, true) => "↑",
                (false, false) => "↓",
                (true, true) => "←",
                (true, false) => "→",
            };
            system.update_bar(&format!("{direction} {text}"), auto);
        }
        if let Some(o) = &outline {
            let (above, below) = stitch.beyond();
            if (above, below) != (0, 0) && std::time::Instant::now() >= look_at {
                let began = std::time::Instant::now();
                let now = around().map(Into::into);
                let screen = turn(monitor);
                if let Some((first, end)) = seen.as_ref().zip(now.as_ref()).and_then(|(a, b)| crate::scroll::page_rows(a, b)) {
                    // (Inside the screen by the frame's own width, so it stays in sight.)
                    page = (page.0.min((screen.y + first).max(screen.y + 3)), page.1.max((screen.y + end).min(screen.y + screen.h - 3)));
                }
                seen = now;
                // A big area takes longer to look at: then less often, so no scrolling is missed.
                look_at = std::time::Instant::now() + (began.elapsed() * 10).max(std::time::Duration::from_millis(100));
            }
            o.go(turn(extent(turn(area), page, above, below)));
        }
        match system.pressed() {
            Some(Command::Done) => break,
            Some(Command::Cancel) => {
                cancelled = true;
                break;
            }
            Some(Command::Reverse) => {
                stitch.upward = !stitch.upward;
                auto = true;
                (still, notches) = (0, 1);
                waiting = false;
                point_at_page(&mut moved_pointer);
                continue;
            }
            Some(Command::Switch) => {
                auto = !auto;
                still = 0;
                waiting = false;
                if auto {
                    point_at_page(&mut moved_pointer);
                }
                continue;
            }
            None => {}
        }
        if system.esc_held() {
            break;
        }
        if start.hold && !auto {
            // Let go (for a moment, not a flicker) and it's done, with what's on screen now.
            if system.main_button_held() {
                released_at = None;
            } else if released_at.get_or_insert_with(std::time::Instant::now).elapsed().as_millis() >= 120 {
                break;
            }
        }
        // Sample throughout each wheel gesture. A single settled frame can be a
        // whole viewport away, even when the intermediate frames overlap.
        if auto && !waiting {
            // (A sideways wheel counts the other way: to the right is more.)
            let turn = if stitch.upward != sideways.get() { NOTCH * notches } else { -NOTCH * notches };
            if !system.wheel(turn, sideways.get()) {
                auto = false;
                if !has_bar { break; }
                continue;
            }
            last_wheel = std::time::Instant::now();
            waiting = true;
            travel = 0;
        }
        pause(22);
        shift |= system.shift_held();
        let Some(now) = grab() else { gap = true; break };
        let rests = &now == stitch.last();
        let undecided = !rests && stitch.rests_undecided(&now);
        if rests {
            gap = false;
        } else {
            last_change = std::time::Instant::now();
        }
        if undecided || rests && stitch.wants_around() {
            match look_around(&mut stitch) {
                Some(dy) => {
                    gap = false;
                    if dy != 0 {
                        last_move = std::time::Instant::now();
                        travel += dy;
                    }
                }
                None => gap = true,
            }
        }
        if !rests && !undecided {
            let joined = stitch.join(now, shift);
            if stitch.sideways && !sideways.replace(true) {
                page = (area.x, area.x + area.w);
                outline = Outline::new(S::glide, area, monitor, true);
                seen = seen_across.take().or_else(around).map(Into::into);
            }
            match joined {
                Some(dy) => {
                    gap = false;
                    if dy != 0 {
                        last_move = std::time::Instant::now();
                        travel += dy;
                    }
                }
                None => gap = true,
            }
        }
        if !auto || last_wheel.elapsed().as_millis() < 220 || last_move.elapsed().as_millis() < 100 {
            continue;
        }
        if gap && (rests || stitch.undecided()) && last_wheel.elapsed().as_millis() < 600 {
            // Its surroundings can still tell, as soon as the page rests and nothing in them blinks.
            continue;
        }
        if !gap && travel == 0 && last_change.elapsed().as_millis() < 100 && last_wheel.elapsed().as_millis() < 600 {
            // In an even part its surroundings are asked once it rests. (Something in it can also move forever.)
            continue;
        }
        waiting = false;
        if gap {
            // Do not issue more wheel events after a missed join. They only widen the gap.
            auto = false;
            if !has_bar { break; }
        } else if travel == 0 {
            still += 1;
            if still >= 2 {
                auto = false;
                still = 0;
                if !has_bar { break; }
            }
        } else {
            still = 0;
            let length = turn(area).h as u32;
            if travel < length / 5 {
                notches = (notches + 1).min(3);
            } else if travel > length / 2 {
                notches = 1;
            }
        }
    }
    // Done, the hotkey and mouse release can all precede the final animation frames.
    if !cancelled && stitch.height() < LONGEST_SCROLL {
        let mut quiet = 0;
        for _ in 0..12 {
            pause(25);
            let Some(frame) = grab() else { gap = true; break };
            let rests = &frame == stitch.last();
            if stitch.rests_undecided(&frame) || rests && stitch.wants_around() {
                gap = look_around(&mut stitch).is_none();
            } else if rests {
                gap = false;
            }
            if rests {
                quiet += 1;
                if quiet >= 4 { break; }
            } else if &frame != stitch.last() {
                quiet = 0;
                gap = stitch.join(frame, shift).is_none();
                sideways.set(stitch.sideways);
            }
            if stitch.height() >= LONGEST_SCROLL { break; }
        }
    }
    drop(outline);
    drop(bar);
    if moved_pointer {
        system.point_at(back.0, back.1);
    }
    if cancelled {
        shared.send(Event::Status("Scrolling capture cancelled.".into()));
        return None;
    }
    if stitch.shots == 1 && !gap {
        // Nothing scrolled (a short page, or stopped right away): the selection is still a capture.
        shared.send(Event::Status("The page didn't scroll, so the selected area was saved.".into()));
        return Some(stitch.finish());
    }
    if stitch.shots == 1 {
        shared.send(Event::Failed("Only the selected area was saved, because the page couldn't be joined. Try a taller area or smaller steps.".into()));
        return Some(stitch.finish());
    }
    if stitch.height() >= LONGEST_SCROLL {
        shared.send(Event::Failed(format!("The scrolling capture stopped at its limit: {LONGEST_SCROLL} pixels.")));
    } else if gap {
        shared.send(Event::Failed("Only the continuous part of the scrolling capture could be joined.".into()));
    }
    Some(stitch.finish())
}

/// A scrolling capture ends at this many pixels.
const LONGEST_SCROLL: u32 = 30_000;

/// The small bar beside the area: how much has been joined so far, and buttons to let Sharecrab scroll
/// or scroll yourself, finish, or cancel. How it looks; each system draws it.
pub mod bar {
    /// Sizes at 100 %.
    pub const H: i32 = 38;
    pub const TEXT_W: i32 = 300;
    pub const BUTTONS: [i32; 4] = [126, 70, 76, 86];
    pub const TEXT_SIZE: i32 = 14;
    /// Space before the text, and after it to the first button.
    pub const TEXT_GAP: (i32, i32) = (12, 6);
    /// Space around a button, beside it and above it.
    pub const BUTTON_GAP: (i32, i32) = (3, 5);
    /// Red, green and blue.
    pub const BACK: [u8; 3] = [0x26, 0x26, 0x28];
    pub const TEXT: [u8; 3] = [0xEE, 0xEE, 0xEE];
    pub const BUTTON: [u8; 3] = [0x3A, 0x3A, 0x3E];
    pub const BUTTON_TEXT: [u8; 3] = [0xFF, 0xFF, 0xFF];
    /// The main button, in the theme's colour.
    pub const MAIN: usize = 1;

    /// The buttons' words.
    pub fn labels(auto: bool) -> [&'static str; 4] {
        [if auto { "I'll scroll" } else { "Scroll for me" }, "Done", "Cancel", "Reverse"]
    }

    /// The text while the button is held.
    pub fn holding(height: u32) -> String {
        format!("Keep holding and scroll \u{00B7} {height} px \u{00B7} let go to finish")
    }

    /// The longest texts there can be, for as much room as the widest one needs. (The arrow to the side is the widest.)
    pub fn longest() -> [String; 4] {
        [status(true, 30_000, 999, false), status(false, 30_000, 999, false), status(true, 30_000, 999, true), holding(30_000)].map(|text| format!("\u{2192} {text}"))
    }

    /// The text on the bar.
    pub fn status(auto: bool, height: u32, shots: usize, gap: bool) -> String {
        let many = crate::plaintext::s_of(shots);
        if gap {
            "Lost the join: scroll back to where it was".into()
        } else if auto {
            format!("Scrolling for you \u{00B7} {height} px, {shots} picture{many}")
        } else {
            format!("Scroll the page yourself \u{00B7} {height} px, {shots} picture{many}")
        }
    }
}

/// The outline around the area being captured, as a picked window is outlined: a blue frame just
/// outside the area, never in the pictures of it, and letting clicks and the mouse wheel through to
/// the page. It has its own thread, so it glides at the screen's own pace however long joining a picture
/// takes. Dropped: gone.
pub struct Outline {
    goal: Arc<Mutex<Rect>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How thick the frame is.
pub const EDGE: i32 = 3;
/// Its outermost pixel is dark, so it's seen on light pages; the rest has the theme's colour.
pub const EDGE_LINE: [u8; 3] = [0x20, 0x20, 0x20];
/// How long the frame takes to cover about two thirds of the way to where it's going.
const GLIDE: f32 = 0.07;

/// Rows and columns swapped: what's said here about up and down then holds for left and right.
pub fn turned(r: Rect) -> Rect {
    Rect { x: r.y, y: r.x, w: r.h, h: r.w }
}

type Glide = fn(Rect, Rect, bool, &Mutex<Rect>, &AtomicBool);

impl Outline {
    fn new(glide: Glide, area: Rect, monitor: Rect, sideways: bool) -> Option<Outline> {
        if area.w <= 0 || area.h <= 0 {
            return None;
        }
        let goal = Arc::new(Mutex::new(area));
        let stop = Arc::new(AtomicBool::new(false));
        let (g, s) = (goal.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("scroll outline".into()).spawn(move || glide(area, monitor, sideways, &g, &s)).ok()?;
        Some(Outline { goal, stop, thread: Some(thread) })
    }

    /// Glide to this area (only the edges it was made for move).
    pub fn go(&self, to: Rect) {
        *self.goal.lock().unwrap_or_else(|e| e.into_inner()) = to;
    }
}

impl Drop for Outline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One edge a moment later: part of the way there, and exactly there once it's close.
pub fn step(now: f32, goal: f32, dt: f32) -> f32 {
    let next = now + (goal - now) * (1.0 - (-dt / GLIDE).exp());
    if (goal - next).abs() < 0.5 { goal } else { next }
}

/// Where the captured part of the page is on the screen: it moves with the page, as far as the
/// page shows (`page`, its first row and the one after its last). `above` and `below` are the
/// captured rows now beyond the area's top and bottom.
pub fn extent(area: Rect, page: (i32, i32), above: i32, below: i32) -> Rect {
    let end = area.y + area.h;
    let top = (area.y - above).max(page.0.min(area.y));
    let bottom = (end + below).min(page.1.max(end));
    Rect { y: top, h: bottom - top, ..area }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::cell::{Cell, RefCell};

    #[test]
    fn moving_edge_tracks_scroll() {
        let area = Rect { x: 40, y: 300, w: 400, h: 300 };
        let page = (100, 900);
        let edges = |above, below| { let r = extent(area, page, above, below); (r.y, r.y + r.h) };
        assert_eq!(edges(0, 0), (300, 600));
        assert_eq!(edges(120, 0), (180, 600), "scrolled down: the start goes up with the page");
        assert_eq!(edges(5000, 0), (100, 600), "and stays where the page ends");
        assert_eq!(edges(0, 120), (300, 720), "scrolled up: the end goes down");
        assert_eq!(edges(0, 5000), (300, 900));
        assert_eq!(extent(area, (300, 600), 50, 50), area, "nothing known beyond the area");
    }

    /// The frame nears its goal in small, ever shorter steps, never past it, and arrives.
    #[test]
    fn glides_to_its_goal() {
        let (mut at, mut last_step) = (0.0f32, f32::MAX);
        for _ in 0..60 {
            let next = step(at, 100.0, 1.0 / 60.0);
            assert!(next >= at && next <= 100.0);
            if next < 100.0 {
                assert!(next - at < last_step);
                last_step = next - at;
            }
            at = next;
        }
        assert_eq!(at, 100.0);
        assert!(step(0.0, 100.0, 1.0 / 60.0) < 25.0, "no jump");
    }

    #[test]
    fn words_of_the_bar() {
        assert_eq!(bar::labels(true)[0], "I'll scroll");
        assert_eq!(bar::labels(false)[0], "Scroll for me");
        assert_eq!(bar::labels(true)[bar::MAIN], "Done");
        assert!(bar::status(false, 2400, 3, false).contains("2400 px, 3 pictures"));
        assert!([true, false].iter().all(|auto| bar::status(*auto, 800, 1, false).ends_with("1 picture")));
        assert!(bar::status(true, 0, 1, true).contains("scroll back"));
    }

    const SCREEN: Rect = Rect { x: 0, y: 0, w: 260, h: 460 };
    /// Where the page shows on the screen, and the area that is captured of it.
    const VIEW: (i32, i32) = (40, 420);
    const AREA: Rect = Rect { x: 10, y: 100, w: 240, h: 260 };
    const PAGE: i32 = 1100;

    /// A screen with a page that scrolls, and a person in front of it.
    #[derive(Default)]
    struct Pretend {
        /// Where the page has an even area, and how long that is.
        even: (i32, i32),
        at: Cell<i32>,
        /// How far the page glides in a second, and since when and to where it does. It has a scroll bar in the
        /// area then.
        glides: Option<i32>,
        gliding: Cell<Option<(std::time::Instant, i32, i32)>>,
        pointer: Cell<(i32, i32)>,
        has_bar: bool,
        no_esc: bool,
        /// How far the person scrolls in each round, and after how many rounds they press the hotkey.
        by_hand: i32,
        rounds: Cell<i32>,
        /// The round, counted from the last one, in which the page goes further than two pictures can tell.
        jumps: Option<i32>,
        presses: RefCell<Vec<Command>>,
        /// The wheel can't be turned (any more), and what the bar said.
        stuck: bool,
        said: RefCell<Vec<String>>,
    }

    fn dot(x: i32, y: i32) -> image::Rgba<u8> {
        let v = ((x as u32).wrapping_mul(2_654_435_761) ^ (y as u32).wrapping_mul(40_503)).wrapping_mul(97) >> 9;
        image::Rgba([v as u8, (v >> 8) as u8, 90, 255])
    }

    impl Pretend {
        fn scroll(&self, by: i32) {
            self.at.set((self.at.get() + by).clamp(0, PAGE - (VIEW.1 - VIEW.0)));
        }

        fn dot(&self, x: i32, row: i32) -> image::Rgba<u8> {
            let (from, long) = self.even;
            dot(x, 5000 + if (from..from + long).contains(&row) { from } else { row })
        }

        fn page(&self, rows: (i32, i32)) -> RgbaImage {
            RgbaImage::from_fn(AREA.w as u32, (rows.1 - rows.0) as u32, |x, y| self.dot(AREA.x + x as i32, rows.0 + y as i32))
        }

        /// The rows of the page that are in the area.
        fn rows(&self) -> (i32, i32) {
            let first = self.at.get() + AREA.y - VIEW.0;
            (first, first + AREA.h)
        }
    }

    impl System for Pretend {
        fn grab(&self, r: Rect) -> Option<RgbaImage> {
            if let (Some(fast), Some((since, from, to))) = (self.glides, self.gliding.get()) {
                self.at.set((from + since.elapsed().as_millis() as i32 * fast / 1000).min(to));
            }
            let at = self.at.get();
            Some(RgbaImage::from_fn(r.w as u32, r.h as u32, |x, y| {
                let (x, y) = (r.x + x as i32, r.y + y as i32);
                let in_page = (VIEW.0..VIEW.1).contains(&y);
                if in_page && self.glides.is_some() && x >= AREA.x + AREA.w - 10 {
                    image::Rgba([at as u8, 90, 90, 255])
                } else if in_page { self.dot(x, at + y - VIEW.0) } else { dot(x, y) }
            }))
        }
        fn monitor_of(&self, _: Rect) -> Rect {
            SCREEN
        }
        fn pointer(&self) -> (i32, i32) {
            self.pointer.get()
        }
        fn point_at(&self, x: i32, y: i32) {
            self.pointer.set((x, y));
        }
        fn wheel(&self, turn: i32, sideways: bool) -> bool {
            assert!(AREA.contains(self.pointer.get().0, self.pointer.get().1), "the wheel reaches the page");
            if self.stuck {
                return false;
            }
            if !sideways {
                let from = self.at.get();
                if self.glides.is_some() {
                    self.at.set(self.gliding.get().map_or(from, |(_, _, to)| to));
                }
                self.scroll(-turn / NOTCH * 60);
                if self.glides.is_some() {
                    self.gliding.set(Some((std::time::Instant::now(), from, self.at.replace(from))));
                }
            }
            true
        }
        fn shift_held(&self) -> bool {
            false
        }
        fn esc_held(&self) -> bool {
            false
        }
        fn hears_esc(&self) -> bool {
            !self.no_esc
        }
        fn main_button_held(&self) -> bool {
            false
        }
        fn asked_again(&self) -> bool {
            self.scroll(if self.jumps == Some(self.rounds.get()) { 370 } else { self.by_hand });
            self.rounds.set(self.rounds.get() - 1);
            self.rounds.get() == 0
        }
        fn show_bar(&self, _: Rect, _: bool) -> bool {
            self.has_bar
        }
        fn update_bar(&self, text: &str, _: bool) {
            self.said.borrow_mut().push(text.into());
        }
        fn hide_bar(&self) {}
        fn pressed(&self) -> Option<Command> {
            self.presses.borrow_mut().pop()
        }
        fn glide(_: Rect, _: Rect, _: bool, _: &Mutex<Rect>, _: &AtomicBool) {}
    }

    fn run(system: &Pretend, by_hand: bool) -> Option<RgbaImage> {
        told(system, by_hand).0
    }

    /// The same, with what the person is told that didn't work.
    fn told(system: &Pretend, by_hand: bool) -> (Option<RgbaImage>, Vec<String>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared { settings: Mutex::new(Settings::default()), tx: Mutex::new(tx), wake: Default::default() });
        let img = capture(system, &shared, AREA, Start { by_hand, ..Default::default() });
        (img, rx.try_iter().filter_map(|e| if let Event::Failed(says) = e { Some(says) } else { None }).collect())
    }

    /// Without a bar to press, it ends by itself at the end of the page.
    #[test]
    fn scrolls_a_page_to_its_end() {
        let system = Pretend { pointer: Cell::new((3, 4)), ..Default::default() };
        let first = system.rows().0;
        let img = run(&system, false).unwrap();
        let last = system.rows().1;
        assert_eq!(last, PAGE - (VIEW.1 - AREA.y - AREA.h), "all of the page went by");
        assert!(img == system.page((first, last)));
        assert_eq!(system.pointer(), (3, 4), "the pointer is back");
    }

    /// The picker's picture is only the first one where the page moves already.
    #[test]
    fn begins_with_what_the_page_shows_now() {
        for wheel in [0, -NOTCH] {
            let system = Pretend { rounds: Cell::new(3), has_bar: true, pointer: Cell::new((AREA.x, AREA.y)), ..Default::default() };
            let (tx, _rx) = std::sync::mpsc::channel();
            let shared = Arc::new(Shared { settings: Mutex::new(Settings::default()), tx: Mutex::new(tx), wake: Default::default() });
            let old = RgbaImage::from_fn(AREA.w as u32, AREA.h as u32, |x, y| dot(x as i32, 9000 + y as i32));
            let img = capture(&system, &shared, AREA, Start { first: Some(old.clone()), by_hand: true, wheel, ..Default::default() }).unwrap();
            assert!(img == if wheel == 0 { system.page(system.rows()) } else { old }, "{wheel}");
        }
    }

    /// Within a long even area, only what is above and below the area shows how far the page goes.
    #[test]
    fn even_areas_are_scrolled_through() {
        for even in [(400, 180), (430, 260), (460, 300)] {
            let system = Pretend { even, ..Default::default() };
            let first = system.rows().0;
            let img = run(&system, false).unwrap();
            assert_eq!(system.rows().1, PAGE - (VIEW.1 - AREA.y - AREA.h), "to the end: {even:?}");
            assert!(img == system.page((first, system.rows().1)), "{even:?}");
        }
    }

    /// The same where the page glides longer than is waited for it, and only its scroll bar shows that it does.
    #[test]
    fn a_page_that_still_glides_is_waited_for() {
        let system = Pretend { even: (430, 340), glides: Some(120), ..Default::default() };
        let first = system.rows().0;
        let img = run(&system, false).unwrap();
        assert_eq!(system.rows().1, PAGE - (VIEW.1 - AREA.y - AREA.h), "to the end");
        assert_eq!(img.height() as i32, system.rows().1 - first);
    }

    #[test]
    fn joins_what_the_person_scrolls() {
        let system = Pretend { has_bar: true, by_hand: 35, rounds: Cell::new(12), pointer: Cell::new((3, 4)), ..Default::default() };
        let first = system.rows().0;
        let img = run(&system, true).unwrap();
        assert!(system.rows().0 > first);
        assert!(img == system.page((first, system.rows().1)));
        assert_eq!(system.pointer(), (3, 4), "nobody touched it");
    }

    /// The person couldn't end it, so it goes by itself although they wanted to scroll.
    #[test]
    fn without_bar_and_esc_it_still_ends() {
        let system = Pretend { no_esc: true, ..Default::default() };
        let first = system.rows().0;
        assert!(run(&system, true).unwrap() == system.page((first, system.rows().1)));
        assert_eq!(system.rows().1, PAGE - (VIEW.1 - AREA.y - AREA.h));
    }

    /// Nothing is lost then: the person goes on by hand.
    #[test]
    fn a_wheel_that_cannot_be_turned_is_no_lost_join() {
        let system = Pretend { has_bar: true, stuck: true, by_hand: 35, rounds: Cell::new(8), ..Default::default() };
        run(&system, false).unwrap();
        let said = system.said.borrow();
        assert!(said.iter().any(|s| s.contains("Scroll the page yourself")) && !said.iter().any(|s| s.contains("Lost the join")), "{said:?}");
    }

    #[test]
    fn a_page_that_cannot_be_joined_leaves_the_selected_area() {
        let system = Pretend { has_bar: true, rounds: Cell::new(3), jumps: Some(3), ..Default::default() };
        let first = system.rows();
        let (img, says) = told(&system, true);
        assert!(system.rows() != first && img.unwrap() == system.page(first));
        assert!(says.len() == 1 && says[0].starts_with("Only the selected area was saved"), "{says:?}");
    }

    #[test]
    fn a_join_lost_later_keeps_the_part_before_it() {
        let system = Pretend { has_bar: true, by_hand: 35, rounds: Cell::new(6), jumps: Some(2), ..Default::default() };
        let (from, to) = system.rows();
        let (img, says) = told(&system, true);
        assert!(img.unwrap() == system.page((from, to + 4 * 35)));
        assert!(says.len() == 1 && says[0].starts_with("Only the continuous part"), "{says:?}");
    }

    #[test]
    fn cancel_throws_it_away() {
        let system = Pretend { has_bar: true, by_hand: 35, presses: RefCell::new(vec![Command::Cancel]), ..Default::default() };
        assert!(run(&system, true).is_none());
    }
}
