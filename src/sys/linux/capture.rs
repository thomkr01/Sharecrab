//! Reading the screens. Each screen comes in its own pixels, and scales can differ, so all are laid
//! out on one plane of pixels: a screen's corner is where the desktop has it, at the finest screen's
//! scale. An area on one screen is then exactly its pixels, also when it's used again later.

pub use crate::capture::Rect;
use image::RgbaImage;
use sharecrab_linux::{alone, around, screens, windows, Picture, Place, Screen};
use sharecrab_picker::desk::{self, Area, Desk};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The screens on that plane.
pub struct Plane {
    screens: Vec<Screen>,
    pub(super) rects: Vec<Rect>,
}

impl Plane {
    pub fn new(screens: Vec<Screen>) -> Plane {
        let finest = screens.iter().map(Screen::scale).fold(1.0, f64::max);
        let at = |units: i32| (units as f64 * finest).round() as i32;
        let rects = screens.iter().map(|s| Rect { x: at(s.place.x), y: at(s.place.y), w: s.pixels.0 as i32, h: s.pixels.1 as i32 }).collect();
        Plane { screens, rects }
    }

    pub fn now() -> Option<Plane> {
        match screens::list() {
            Ok(s) if !s.is_empty() => Some(Plane::new(s)),
            Ok(_) => None,
            Err(e) => {
                crate::applog::line(&format!("Error: the screens aren't told: {e:#}"));
                None
            }
        }
    }

    pub fn whole(&self) -> Rect {
        around(self.rects.iter().copied()).unwrap_or(Rect { x: 0, y: 0, w: 0, h: 0 })
    }

    /// The screen that the middle of this area is on, and its place on the plane.
    pub fn screen_of(&self, r: Rect) -> Option<(&Screen, Rect)> {
        self.screens().find(|(_, on)| on.contains(r.x + r.w / 2, r.y + r.h / 2)).or(self.screens().next())
    }

    /// Each screen, and its place on the plane.
    pub fn screens(&self) -> impl Iterator<Item = (&Screen, Rect)> {
        self.screens.iter().zip(self.rects.iter().copied())
    }

    /// An area from the picker.
    pub fn rect_of(&self, area: Area) -> Rect {
        let on = self.rects[area.screen];
        let r = Rect { x: on.x + area.part.x, y: on.y + area.part.y, w: area.part.width, h: area.part.height };
        if within(&r, &on) {
            return r;
        }
        let desk = Desk::new(self.screens.clone());
        let parts = (0..self.screens.len()).filter_map(|i| desk.on_screen(area, i).map(|p| Rect { x: self.rects[i].x + p.x, y: self.rects[i].y + p.y, w: p.width, h: p.height }));
        around(parts).unwrap_or(r)
    }

    /// A place in the desktop's own units.
    pub fn rect_of_place(&self, p: Place) -> Option<Rect> {
        let p = Rect { x: p.x, y: p.y, w: p.width as i32, h: p.height as i32 };
        around(self.screens().filter_map(|(s, on)| {
            let shown = p.intersect(&Rect { x: s.place.x, y: s.place.y, w: s.place.width as i32, h: s.place.height as i32 })?;
            let at = |units: i32| (units as f64 * s.scale()).round() as i32;
            let (x, y) = (at(shown.x - s.place.x), at(shown.y - s.place.y));
            let part = Rect { x: on.x + x, y: on.y + y, w: at(shown.x + shown.w - s.place.x) - x, h: at(shown.y + shown.h - s.place.y) - y };
            part.intersect(&on)
        }))
    }

    /// The picture of an area of the plane.
    pub fn cut(&self, pictures: Vec<Picture>, r: Rect) -> Option<RgbaImage> {
        let parts: Vec<(usize, Rect)> = self.rects.iter().enumerate().filter_map(|(i, s)| r.intersect(s).map(|p| (i, p))).collect();
        let inside = |i: usize, p: Rect| Rect { x: p.x - self.rects[i].x, y: p.y - self.rects[i].y, ..p };
        if let [(i, part)] = parts[..] {
            let p = inside(i, part);
            return Some(image::imageops::crop_imm(&pictures.get(i)?.image, p.x as u32, p.y as u32, p.w as u32, p.h as u32).to_image());
        }
        let &(base, _) = parts.iter().max_by(|a, b| self.screens[a.0].scale().total_cmp(&self.screens[b.0].scale()))?;
        let desk = Desk::new(self.screens.clone());
        let area = around(parts.iter().map(|&(i, p)| {
            let p = inside(i, p);
            let on_base = desk.area_from(Area { screen: i, part: desk::Rect { x: p.x, y: p.y, width: p.w, height: p.h } }, base);
            Rect { x: on_base.x, y: on_base.y, w: on_base.width, h: on_base.height }
        }))?;
        Some(self.cut_across(pictures, Area { screen: base, part: desk::Rect { x: area.x, y: area.y, width: area.w, height: area.h } }))
    }

    /// The picture of an area of the picker, exactly: on several screens with other scales, no part of the plane is it.
    fn cut_across(&self, pictures: Vec<Picture>, area: Area) -> RgbaImage {
        // (The picker's pictures have blue first.)
        let frames: Vec<Vec<u8>> = pictures
            .into_iter()
            .map(|p| {
                let mut px = p.image.into_raw();
                px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
                px
            })
            .collect();
        let frames: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        Desk::new(self.screens.clone()).cut(area, &frames)
    }
}

pub fn within(r: &Rect, of: &Rect) -> bool {
    r.intersect(of) == Some(*r)
}

fn around(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
    })
}

/// How often the desktop is being asked for its pictures. Its question to the person can stay open for ever.
pub static ASKING: AtomicUsize = AtomicUsize::new(0);

/// Asks the desktop for something that it may ask the person about.
pub fn asking<T>(what: impl FnOnce() -> T) -> T {
    ASKING.fetch_add(1, Ordering::SeqCst);
    let told = what();
    ASKING.fetch_sub(1, Ordering::SeqCst);
    told
}

/// `cursor`: with the mouse pointer.
pub fn ask(cursor: bool) -> Result<Vec<Picture>, sharecrab_linux::Error> {
    super::toast::make_way();
    asking(|| screens::picture(cursor))
}

/// The screen the pointer is on, as it is now.
pub fn monitor(cursor: bool) -> Option<RgbaImage> {
    super::toast::make_way();
    let told = asking(|| around::picture(cursor));
    told.inspect_err(super::native::unread).ok().map(|p| p.image)
}

/// All screens as they are now. Never on the thread that draws: the desktop can ask the person first.
pub fn pictures(cursor: bool) -> Option<Vec<Picture>> {
    match ask(cursor) {
        Ok(p) if !p.is_empty() => Some(p),
        Ok(_) => None,
        Err(e) => {
            super::native::unread(&e);
            None
        }
    }
}

/// Where each screen is, and its scale as dots per inch (96 at 100 %).
pub fn monitor_list() -> Vec<(Rect, u32)> {
    Plane::now().map(|p| p.rects.iter().zip(&p.screens).map(|(r, s)| (*r, (s.scale() * 96.0).round() as u32)).collect()).unwrap_or_default()
}

pub fn virtual_screen() -> Rect {
    Plane::now().map_or(Rect { x: 0, y: 0, w: 0, h: 0 }, |p| p.whole())
}

/// The screen the pointer is on, where the desktop tells that; else the first one.
pub fn cursor_monitor() -> Rect {
    let all = monitor_list();
    let at = (windows::can() == sharecrab_linux::Can::Yes).then(|| windows::pointer().ok()).flatten();
    let there = at.and_then(|(x, y)| all.iter().find(|(r, _)| r.contains(x, y)));
    there.or(all.first()).map_or(Rect { x: 0, y: 0, w: 0, h: 0 }, |(r, _)| *r)
}

/// A part of the screens.
pub fn grab(r: Rect, with_cursor: bool) -> Option<RgbaImage> {
    let pictures = pictures(with_cursor)?;
    let plane = Plane::new(pictures.iter().map(|p| p.screen.clone()).collect());
    plane.cut(pictures, r)
}

/// An area that was picked, `part` in the pixels of the screen with this name. It can reach over other screens.
pub fn grab_picked(name: &str, part: desk::Rect, with_cursor: bool) -> Option<RgbaImage> {
    let pictures = pictures(with_cursor)?;
    let screen = pictures.iter().position(|p| p.screen.name == name)?;
    let plane = Plane::new(pictures.iter().map(|p| p.screen.clone()).collect());
    Some(plane.cut_across(pictures, Area { screen, part }))
}

/// A window to capture.
#[derive(Clone, Copy)]
pub enum Window {
    Front,
    /// It came to the front, and is here. (A dialog of it can be before it.)
    Raised(Place),
}

pub fn foreground_window() -> Window {
    Window::Front
}

pub fn window_rect(w: Window) -> Option<Rect> {
    let place = match w {
        Window::Front => around::front().inspect_err(|e| crate::applog::line(&format!("Error: the active window isn't told: {e:#}"))).ok().flatten()?.place,
        Window::Raised(place) => place,
    };
    let plane = Plane::now()?;
    plane.rect_of_place(place)
}

fn shows_alone() -> bool {
    alone::can()
}

/// The window that is at this place, by itself.
pub fn window_at(r: Rect, cursor: bool) -> Option<RgbaImage> {
    let plane = shows_alone().then(Plane::now)??;
    let window = around::windows().ok()?.into_iter().find(|w| plane.rect_of_place(w.place) == Some(r))?;
    window_alone(window, r, cursor)?()
}

/// A window that the person chooses in the desktop's own list, by itself.
pub fn chosen_window(cursor: bool) -> Result<RgbaImage, sharecrab_linux::Error> {
    super::toast::make_way();
    asking(|| sharecrab_linux::film::chosen_picture(cursor))
}

/// The window by itself, where the desktop can show it so.
pub fn window_alone(window: sharecrab_linux::Seen, area: Rect, cursor: bool) -> Option<Box<dyn FnOnce() -> Option<RgbaImage> + Send>> {
    shows_alone().then(|| {
        let place = Place { x: area.x, y: area.y, width: area.w as u32, height: area.h as u32 };
        let picture = move || alone::picture(&window.id, place, cursor).inspect_err(|e| crate::applog::line(&format!("Error: no picture of a window by itself: {e:#}"))).ok().flatten();
        Box::new(picture) as _
    })
}

/// The screen that the window in front fills, without title bar and edges, as a game does. None also where
/// the desktop doesn't tell. This is asked often: an answer counts for a second.
pub fn filled_screen() -> Option<Rect> {
    static TOLD: Mutex<Option<(Instant, Option<Rect>)>> = Mutex::new(None);
    if around::can() != sharecrab_linux::Can::Yes {
        return None;
    }
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    match *told {
        Some((at, screen)) if at.elapsed() < Duration::from_secs(1) => screen,
        _ => {
            let front = around::front().ok().flatten().filter(|w| w.fills_screen());
            let screen = front.and_then(|w| {
                let plane = Plane::now()?;
                let r = plane.rect_of_place(w.place)?;
                let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
                plane.rects.iter().find(|r| r.contains(x, y)).copied()
            });
            *told = Some((Instant::now(), screen));
            screen
        }
    }
}

/// The windows of the last list, each with what the desktop knows it by.
static LISTED: Mutex<Option<(Instant, Vec<(String, String)>)>> = Mutex::new(None);

/// The windows of other programs, each with its number in this list. An open menu asks at each frame,
/// so the desktop is asked again only after a while.
pub fn window_list() -> Vec<(isize, String)> {
    if around::can() != sharecrab_linux::Can::Yes {
        return Vec::new();
    }
    let mut listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    if listed.as_ref().is_none_or(|l| l.0.elapsed() > Duration::from_secs(2)) {
        let now = around::list().unwrap_or_else(|e| {
            crate::applog::line(&format!("Error: the windows couldn't be listed: {e:#}"));
            Vec::new()
        });
        *listed = Some((Instant::now(), now));
    }
    (0..).zip(listed.iter().flat_map(|l| &l.1)).map(|(n, w)| (n, w.1.clone())).collect()
}

/// What the desktop knows a window from the last list by.
pub fn listed(number: isize) -> Option<String> {
    let listed = LISTED.lock().unwrap_or_else(PoisonError::into_inner);
    Some(listed.as_ref()?.1.get(number as usize)?.0.clone())
}

/// Brings a window to the front. None: it doesn't come.
pub fn raise(id: &str) -> Option<Window> {
    let place = around::raise(id).inspect_err(|e| crate::applog::line(&format!("Error: a window doesn't come to the front: {e:#}")));
    place.ok().map(Window::Raised)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn screen(x: i32, width: u32, pixels: (u32, u32)) -> Screen {
        Screen { name: x.to_string(), place: Place { x, y: 0, width, height: 4 }, pixels }
    }

    fn shown(s: &Screen, from: u8) -> Picture {
        Picture { image: RgbaImage::from_fn(s.pixels.0, s.pixels.1, |x, y| Rgba([from + x as u8, y as u8, 7, 255])), screen: s.clone() }
    }

    #[test]
    fn an_area_on_one_screen_is_exactly_its_pixels() {
        let screens = vec![screen(0, 4, (4, 4)), screen(4, 4, (8, 8))];
        let plane = Plane::new(screens.clone());
        assert_eq!(plane.whole(), Rect { x: 0, y: 0, w: 16, h: 8 });
        let r = plane.rect_of(Area { screen: 1, part: desk::Rect { x: 3, y: 1, width: 5, height: 3 } });
        assert_eq!(r, Rect { x: 11, y: 1, w: 5, h: 3 });
        let img = plane.cut(screens.iter().map(|s| shown(s, 100)).collect(), r).unwrap();
        assert_eq!((img.dimensions(), img.get_pixel(0, 0).0, img.get_pixel(4, 2).0), ((5, 3), [103, 1, 7, 255], [107, 3, 7, 255]));
    }

    #[test]
    fn an_area_over_two_screens_is_joined() {
        let screens = vec![screen(-4, 4, (4, 4)), screen(0, 4, (4, 4))];
        let plane = Plane::new(screens.clone());
        let r = plane.rect_of(Area { screen: 0, part: desk::Rect { x: 2, y: 0, width: 4, height: 4 } });
        assert_eq!(r, Rect { x: -2, y: 0, w: 4, h: 4 });
        let img = plane.cut(vec![shown(&screens[0], 10), shown(&screens[1], 20)], r).unwrap();
        assert_eq!((0..4).map(|x| img.get_pixel(x, 1).0[0]).collect::<Vec<_>>(), [12, 13, 20, 21]);
    }

    #[test]
    fn a_window_has_the_scale_of_its_screen() {
        let plane = Plane::new(vec![screen(0, 4, (4, 4)), screen(4, 4, (8, 8))]);
        let place = |x, width| plane.rect_of_place(Place { x, y: 1, width, height: 2 });
        assert_eq!(place(1, 2), Some(Rect { x: 1, y: 1, w: 2, h: 2 }));
        assert_eq!(place(5, 2), Some(Rect { x: 10, y: 2, w: 4, h: 4 }));
        assert_eq!(place(9, 2), None);
    }
}
