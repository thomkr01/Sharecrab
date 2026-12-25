//! Sway from version 1.12 on: it gives a picture of each window by itself, and tells where they are.
//! The wallpaper is no window. Sway's own program shows it, and what that was started with tells which.

use std::{
    collections::HashMap,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage, imageops, imageops::FilterType};
use serde_json::Value;

use super::{BACK, Behind, FRONT, Half, Seen, Source, Waker, area};
use crate::{
    Place, Screen,
    system::{
        film::{Film, copy::Eye, window::Changing},
        sway::{TREE, hear, inner_place, list, outer_place, place, say, socket},
    },
};

/// Sway doesn't tell when a floating window is moved. While ours floats, it is asked this often.
const ASK: Duration = Duration::from_millis(100);
/// A window that Sway gave no picture of is tried again after this.
const TRY: Duration = Duration::from_secs(3);
/// The number of the question for its news.
const SUBSCRIBE: u32 = 2;
/// The number of its news about a screen.
const OUTPUT: u32 = 1 << 31 | 1;
/// The bars and borders around other windows, as Sway has them from the start.
const FRAME: [u8; 3] = [0x22, 0x22, 0x22];

pub fn can() -> bool {
    Eye::sees_windows() && socket().is_ok() && !wallpapers().is_empty()
}

pub struct Below {
    ask: UnixStream,
    events: UnixStream,
    title: String,
    /// In the window's own pixels.
    around: u32,
    under: Vec<Under>,
    /// The wallpaper of a screen at half the size, by the name of the screen.
    walls: HashMap<String, RgbaImage>,
    screens: Vec<Screen>,
    ours: Option<Ours>,
    /// Where things are has to be asked; something was drawn.
    moved: bool,
    drawn: bool,
    hidden: bool,
    asked: Instant,
    last: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Ours {
    place: Place,
    front: bool,
    floats: bool,
}

/// A window below ours, with its frame and without.
#[derive(Clone, Debug, PartialEq)]
struct Window {
    id: String,
    frame: Place,
    place: Place,
}

struct Under {
    window: Window,
    eye: Option<Eye>,
    /// When Sway gave no picture of it.
    failed: Option<Instant>,
}

impl Below {
    pub fn new(title: String, around: u32) -> Result<Self> {
        let mut events = socket()?;
        say(&mut events, SUBSCRIBE, r#"["window","workspace","output"]"#)?;
        hear(&mut events)?;
        Ok(Self {
            ask: socket()?,
            events,
            title,
            around,
            under: Vec::new(),
            walls: HashMap::new(),
            screens: Vec::new(),
            ours: None,
            moved: true,
            drawn: true,
            hidden: false,
            asked: Instant::now(),
            last: None,
        })
    }

    /// Finds our window and those below it.
    fn look(&mut self) -> Result<()> {
        self.moved = false;
        self.asked = Instant::now();
        say(&mut self.ask, TREE, "")?;
        let tree = hear(&mut self.ask)?.1;
        let screens = screens(&tree);
        if self.screens != screens {
            self.screens = screens;
            self.walls.clear();
            self.drawn = true;
        }
        let (ours, below) = find(&tree, std::process::id(), &self.title);
        self.drawn |= ours.map(|ours| ours.place) != self.ours.map(|ours| ours.place);
        self.ours = ours;
        let Some(ours) = ours else { return Ok(()) };
        let (area, _, _) = self.part(ours.place);
        let below = below
            .into_iter()
            .filter(|window| window.frame.common(area).is_some());
        let below: Vec<_> = below.collect();
        if self.under.iter().map(|under| &under.window).ne(&below) {
            self.drawn = true;
            let mut old = std::mem::take(&mut self.under);
            let known = |window: Window| {
                let same = |under: &Under| {
                    let (old, new) = (&under.window, &window);
                    let size = |place: Place| (place.width, place.height);
                    old.id == new.id && size(old.place) == size(new.place)
                };
                let at = old.iter().position(same);
                let eye = at.and_then(|at| old.remove(at).eye);
                Under {
                    window,
                    eye,
                    failed: None,
                }
            };
            self.under = below.into_iter().map(known).collect();
        }
        Ok(())
    }

    /// The part around our window, the pixels in one unit there, and its screens.
    fn part(&self, place: Place) -> (Place, f64, Vec<&Screen>) {
        let on = |screen: &&Screen| place.common(screen.place).is_some();
        let screens: Vec<_> = self.screens.iter().filter(on).collect();
        let scale = screens
            .iter()
            .map(|screen| screen.scale())
            .fold(0., f64::max);
        let scale = if scale > 0. { scale } else { 1. };
        let around = (f64::from(self.around) / scale).ceil() as u32;
        (area(place, around, &self.screens).0, scale, screens)
    }

    fn wall(&mut self, screen: &Screen, scale: f64) -> Result<&RgbaImage> {
        let half = |length: u32| ((f64::from(length) * scale / 2.).round() as u32).max(1);
        let size = (half(screen.place.width), half(screen.place.height));
        // (Beside a screen with another scale, the window has other pixels.)
        let known = self.walls.remove(&screen.name);
        let wall = match known.filter(|wall| wall.dimensions() == size) {
            Some(wall) => wall,
            None => wallpaper(&screen.name)?.draw(size, scale / 2. / screen.scale()),
        };
        Ok(self.walls.entry(screen.name.clone()).or_insert(wall))
    }

    fn picture(&mut self, ours: Place) -> Result<Behind> {
        let (area, scale, screens) = self.part(ours);
        let screens: Vec<Screen> = screens.into_iter().cloned().collect();
        // From units of the desktop to pixels of the picture, which has half of the window's.
        let to = |at: i32, from: i32| (f64::from(at - from) * scale / 2.).round() as i64;
        let size = |place: Place| {
            let (width, height) = (place.width as i32, place.height as i32);
            (to(width, 0).max(1) as u32, to(height, 0).max(1) as u32)
        };
        let (width, height) = size(area);
        let mut sheet = RgbaImage::new(width, height);
        for screen in &screens {
            let (x, y) = (to(screen.place.x, area.x), to(screen.place.y, area.y));
            imageops::replace(&mut sheet, self.wall(screen, scale)?, x, y);
        }
        for under in &mut self.under {
            let frame = under.window.frame;
            let corner = (to(frame.x, area.x), to(frame.y, area.y));
            let [r, g, b] = FRAME;
            let whole = RgbaImage::from_pixel(size(frame).0, size(frame).1, Rgba([r, g, b, 255]));
            imageops::replace(&mut sheet, &whole, corner.0, corner.1);
            let place = under.window.place;
            let Some(eye) = &mut under.eye else { continue };
            let half = shrink(eye, size(place))?;
            imageops::overlay(&mut sheet, &half, to(place.x, area.x), to(place.y, area.y));
        }
        let mut pixels = sheet.into_raw();
        pixels
            .as_chunks_mut()
            .0
            .iter_mut()
            .for_each(|[r, _, b, _]| std::mem::swap(r, b));
        let pixel = |to: i32, from: i32| (f64::from(to - from) * scale).round() as i32;
        Ok(Behind {
            half: Some(Half {
                pixels,
                size: (width, height),
            }),
            window: (pixel(ours.x, area.x), pixel(ours.y, area.y)),
        })
    }
}

impl Below {
    /// Nobody sees the window: nothing is kept for it.
    fn rest(&mut self) -> Result<()> {
        self.under.clear();
        self.walls.clear();
        (self.ours, self.moved, self.drawn) = (None, true, true);
        Ok(())
    }
}

impl Source for Below {
    fn next(&mut self, waker: &Waker) -> Result<Seen> {
        loop {
            let pace = if self.ours.is_some_and(|ours| ours.front) {
                FRONT
            } else {
                BACK
            };
            let wait = self.last.and_then(|last| pace.checked_sub(last.elapsed()));
            let wait = wait.filter(|wait| !wait.is_zero());
            let asks = self.ours.is_some_and(|ours| ours.floats);
            if wait.is_none() {
                self.moved |= asks && self.asked.elapsed() >= ASK;
                if self.moved {
                    self.look()?;
                }
                let Some(ours) = self.ours else {
                    if !std::mem::replace(&mut self.hidden, true) {
                        self.rest()?;
                        // (Only an event can bring it back.)
                        self.moved = false;
                        return Ok(Seen::Hidden);
                    }
                    if self.wait(waker, None, false)? {
                        return Ok(Seen::Woken);
                    }
                    continue;
                };
                self.hidden = false;
                for under in &mut self.under {
                    if let Some(eye) = &mut under.eye {
                        match eye.look() {
                            Ok(new) => self.drawn |= new.is_some(),
                            // It has another size, or closed.
                            Err(_) => (under.eye, self.moved) = (None, true),
                        }
                    } else if under.failed.is_none_or(|failed| failed.elapsed() >= TRY) {
                        under.eye = Eye::of_window(&under.window.id, false)
                            .inspect_err(|error| {
                                log::debug!("a window below isn't seen: {error:#}")
                            })
                            .ok();
                        under.failed = under.eye.is_none().then(Instant::now);
                        self.drawn |= under.eye.is_some();
                    }
                }
                if self.moved {
                    self.last = Some(Instant::now());
                    continue;
                }
                if std::mem::take(&mut self.drawn) {
                    self.last = Some(Instant::now());
                    return Ok(Seen::New(self.picture(ours.place)?));
                }
            }
            let ask = asks.then(|| ASK.saturating_sub(self.asked.elapsed()));
            let wait = wait.or(ask);
            // Before it is time, the windows below have to wait too.
            let early = wait.is_some() && wait != ask;
            let again = self.under.iter().filter_map(|under| under.failed);
            let again = again.map(|failed| TRY.saturating_sub(failed.elapsed()));
            let wait = wait.into_iter().chain(again).min();
            if self.wait(waker, wait, !early)? {
                return Ok(Seen::Woken);
            }
        }
    }

    fn look_again(&mut self) {
        self.moved = true;
    }
}

impl Below {
    /// Waits for news of Sway and, if wanted, of the windows below. True: somebody woke it.
    fn wait(&mut self, waker: &Waker, at_most: Option<Duration>, windows: bool) -> Result<bool> {
        let eyes = self.under.iter().filter_map(|under| under.eye.as_ref());
        let eyes = eyes.filter(|_| windows).map(AsFd::as_fd);
        let all: Vec<BorrowedFd> = std::iter::once(self.events.as_fd()).chain(eyes).collect();
        if waker.wait_for(&all, at_most)? {
            return Ok(true);
        }
        self.events.set_nonblocking(true)?;
        let first = rustix::net::recv(&self.events, &mut [0; 1], rustix::net::RecvFlags::PEEK);
        self.events.set_nonblocking(false)?;
        if first.is_ok() {
            // Which one it is doesn't matter: a question for all of it answers any.
            if hear(&mut self.events)?.0 == OUTPUT {
                // Also when only the wallpaper is another one.
                self.walls.clear();
                self.drawn = true;
            }
            self.moved = true;
        }
        Ok(false)
    }
}

/// The picture of a window at the size that it has on the sheet.
fn shrink(eye: &mut Eye, size: (u32, u32)) -> Result<RgbaImage> {
    let (width, height) = eye.size();
    let mut pixels = vec![0; width as usize * height as usize * 4];
    eye.read(
        Place {
            x: 0,
            y: 0,
            width,
            height,
        },
        &mut pixels,
        width as usize * 4,
    )?;
    for [b, _, r, a] in pixels.as_chunks_mut().0 {
        std::mem::swap(b, r);
        *a = 255;
    }
    let whole = RgbaImage::from_raw(width, height, pixels).context("a window without a size")?;
    Ok(imageops::thumbnail(&whole, size.0, size.1))
}

/// The screens that are on.
fn screens(tree: &Value) -> Vec<Screen> {
    let screen = |node: &Value| {
        let (place, scale) = (place(&node["rect"]), node["scale"].as_f64()?);
        let pixels = |length: u32| (f64::from(length) * scale).round() as u32;
        let pixels = (pixels(place.width), pixels(place.height));
        Some(Screen {
            name: node["name"].as_str()?.into(),
            place,
            pixels,
        })
    };
    list(&tree["nodes"]).iter().filter_map(screen).collect()
}

/// Our window and those below it that are to be seen, the lowest first.
fn find(tree: &Value, pid: u32, title: &str) -> (Option<Ours>, Vec<Window>) {
    let mut below = Vec::new();
    let mut open = vec![(tree, false)];
    while let Some((node, floats)) = open.pop() {
        let children = |name: &str| list(&node[name]);
        // The last one is taken next: so the floating ones, which lie above, go in first.
        open.extend(
            children("floating_nodes")
                .iter()
                .rev()
                .map(|child| (child, true)),
        );
        open.extend(children("nodes").iter().rev().map(|child| (child, floats)));
        if node["pid"].is_null() || node["visible"] != true {
            continue;
        }
        let (outside, inside) = (outer_place(node), inner_place(node));
        if node["pid"] == pid {
            if node["name"] == title {
                let front = node["focused"] == true;
                return (
                    Some(Ours {
                        place: inside,
                        front,
                        floats,
                    }),
                    below,
                );
            }
            continue;
        }
        if let Some(id) = node["foreign_toplevel_identifier"].as_str() {
            below.push(Window {
                id: id.into(),
                frame: outside,
                place: inside,
            });
        }
    }
    (None, below)
}

/// What Sway's wallpaper program shows on a screen.
#[derive(Clone, Debug, Default, PartialEq)]
struct Wallpaper {
    picture: Option<PathBuf>,
    mode: String,
    colour: [u8; 3],
}

/// By the name of the screen; `*` is any other.
fn wallpapers() -> HashMap<String, Wallpaper> {
    let mut all = HashMap::new();
    let Ok(programs) = std::fs::read_dir("/proc") else {
        return all;
    };
    for program in programs.flatten().map(|program| program.path()) {
        if std::fs::read(program.join("comm")).is_ok_and(|name| name == b"swaybg\n")
            && let Ok(words) = std::fs::read(program.join("cmdline"))
        {
            let words = words
                .split(|byte| *byte == 0)
                .filter(|word| !word.is_empty());
            all.extend(shown(words, &program.join("cwd")));
        }
    }
    all
}

/// Reads what it was started with. What comes after a screen's name is for that screen.
fn shown<'a>(words: impl Iterator<Item = &'a [u8]>, folder: &Path) -> HashMap<String, Wallpaper> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut all: HashMap<String, Wallpaper> = HashMap::new();
    let mut screen = "*".to_owned();
    let mut words = words.skip(1);
    while let (Some(option), Some(value)) = (words.next(), words.next()) {
        let text = || String::from_utf8_lossy(value).into_owned();
        if matches!(option, b"-o" | b"--output") {
            screen = text();
        }
        let wallpaper = all.entry(screen.clone()).or_default();
        match option {
            b"-i" | b"--image" => {
                wallpaper.picture = Some(folder.join(Path::new(OsStr::from_bytes(value))));
            }
            b"-m" | b"--mode" => wallpaper.mode = text(),
            b"-c" | b"--color" => {
                let number = u32::from_str_radix(text().trim_start_matches('#'), 16);
                let [_, r, g, b] = number.unwrap_or_default().to_be_bytes();
                wallpaper.colour = [r, g, b];
            }
            _ => {}
        }
    }
    all
}

fn wallpaper(screen: &str) -> Result<Wallpaper> {
    let mut all = wallpapers();
    // It is gone for a moment while the wallpaper is changed.
    ensure!(!all.is_empty(), "nothing shows Sway's wallpaper");
    let its = all.remove(screen).or_else(|| all.remove("*"));
    Ok(its.unwrap_or_default())
}

impl Wallpaper {
    /// As it is on a screen of this size. `scale`: its pixels in one of the picture's, where it keeps its size.
    fn draw(&self, (width, height): (u32, u32), scale: f64) -> RgbaImage {
        let [r, g, b] = self.colour;
        let mut screen = RgbaImage::from_pixel(width, height, Rgba([r, g, b, 255]));
        let read = |path: &PathBuf| {
            Ok::<_, anyhow::Error>(
                image::ImageReader::open(path)?
                    .with_guessed_format()?
                    .decode()?,
            )
        };
        let picture = match self
            .picture
            .as_ref()
            .filter(|_| self.mode != "solid_color")
            .map(read)
        {
            Some(Ok(picture)) => picture,
            Some(Err(error)) => {
                log::warn!("the wallpaper can't be read: {error:#}");
                return screen;
            }
            None => return screen,
        };
        let (wide, high) = (f64::from(picture.width()), f64::from(picture.height()));
        let (across, down) = (f64::from(width) / wide, f64::from(height) / high);
        let (across, down) = match self.mode.as_str() {
            "stretch" => (across, down),
            "fit" => (across.min(down), across.min(down)),
            "center" | "tile" => (scale, scale),
            _ => (across.max(down), across.max(down)),
        };
        let size = |length: f64, by: f64| ((length * by).round() as u32).max(1);
        let picture =
            picture.resize_exact(size(wide, across), size(high, down), FilterType::Triangle);
        let picture = picture.into_rgba8();
        if self.mode == "tile" {
            imageops::tile(&mut screen, &picture);
        } else {
            let middle = |room: u32, length: u32| (i64::from(room) - i64::from(length)) / 2;
            let (x, y) = (
                middle(width, picture.width()),
                middle(height, picture.height()),
            );
            imageops::overlay(&mut screen, &picture, x, y);
        }
        screen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_below_ours_are_found_in_their_order() {
        let window = |pid: u32, name: &str, id: &str| {
            serde_json::json!({"pid": pid, "name": name, "visible": true, "focused": false,
                "foreign_toplevel_identifier": id, "border": "normal", "deco_rect": {"height": 15},
                "rect": {"x": 10, "y": 20, "width": 100, "height": 50},
                "window_rect": {"x": 2, "y": 0, "width": 96, "height": 48}})
        };
        let tree = serde_json::json!({"nodes": [{"nodes": [{
            "nodes": [window(1, "a", "tiled")],
            "floating_nodes": [window(2, "b", "low"), window(7, "Ours", "us"), window(3, "c", "high")],
        }]}]});
        let (ours, below) = find(&tree, 7, "Ours");
        let inside = Place {
            x: 12,
            y: 20,
            width: 96,
            height: 48,
        };
        assert_eq!(
            ours,
            Some(Ours {
                place: inside,
                front: false,
                floats: true
            })
        );
        let ids: Vec<_> = below.iter().map(|window| window.id.as_str()).collect();
        assert_eq!(ids, ["tiled", "low"]);
        // The title bar is a part of what's around it.
        let around = Place {
            x: 10,
            y: 5,
            width: 100,
            height: 65,
        };
        assert_eq!((below[0].frame, below[0].place), (around, inside));
        assert_eq!(find(&tree, 8, "Ours").0, None);
        let tree = serde_json::json!({"nodes": [{"name": "__i3"}, {"name": "DP-1", "scale": 1.5,
            "rect": {"x": 0, "y": 0, "width": 1280, "height": 720}}]});
        assert_eq!(screens(&tree)[0].pixels, (1920, 1080));
        assert_eq!(screens(&tree).len(), 1);
    }

    #[test]
    fn the_wallpaper_of_each_screen_is_read() {
        let words =
            b"swaybg\0-o\0*\0-c\0#102030\0-o\0DP-1\0-i\0a.png\0-m\0fit".split(|byte| *byte == 0);
        let all = shown(words, Path::new("/home"));
        assert_eq!(all["*"].colour, [16, 32, 48]);
        let one = Wallpaper {
            picture: Some("/home/a.png".into()),
            mode: "fit".into(),
            colour: [0; 3],
        };
        assert_eq!(all["DP-1"], one);
    }
}
