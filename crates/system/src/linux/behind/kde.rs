//! KDE: a stream of the part of the screen that is behind our window. From Plasma 6.6 on, KDE leaves
//! the windows of the program that asks out of it. It sends a picture only when something changed.

use std::{
    collections::HashMap,
    os::fd::AsFd,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::ObjectId,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols_plasma::{
    plasma_window_management::client::{
        org_kde_plasma_window::{self as kde_window, OrgKdePlasmaWindow},
        org_kde_plasma_window_management::{self as kde_windows, OrgKdePlasmaWindowManagement},
    },
    screencast::v1::client::{
        zkde_screencast_stream_unstable_v1::{self as kde_stream, ZkdeScreencastStreamUnstableV1},
        zkde_screencast_unstable_v1::{Pointer, ZkdeScreencastUnstableV1},
    },
};

use super::{BACK, Behind, FRONT, Half, Seen, Source, Waker, area};
use crate::{
    Place, Screen,
    system::{
        film::{Film, cast::Cast},
        wayland,
    },
};

/// The list of windows has had this version since KDE leaves our own windows out (Plasma 6.6).
const LEAVES_OURS_OUT: u32 = 20;
const ACTIVE: u32 = 0x1;
const MINIMIZED: u32 = 0x2;
/// After so long at one place, a window that was moved gets a stream of only its part again.
const STEADY: Duration = Duration::from_secs(1);

/// KDE gives both parts only to a program whose installed `.desktop` file asks for them.
pub fn can() -> bool {
    let ask = || -> Result<bool> {
        let connection = Connection::connect_to_env()?;
        let (globals, _) = registry_queue_init::<Found>(&connection)?;
        let known = globals.contents().clone_list();
        let has = |name: &str, version: u32| {
            known
                .iter()
                .any(|global| global.interface == name && global.version >= version)
        };
        Ok(has(
            OrgKdePlasmaWindowManagement::interface().name,
            LEAVES_OURS_OUT,
        ) && has(ZkdeScreencastUnstableV1::interface().name, 3))
    };
    ask().unwrap_or_default()
}

pub struct Below {
    queue: EventQueue<Found>,
    found: Found,
    casts: ZkdeScreencastUnstableV1,
    title: String,
    /// In the window's own pixels.
    around: u32,
    screens: Vec<Screen>,
    /// The stream that is shown, and the one that will take its place with its first picture.
    stream: Option<Stream>,
    next: Option<Stream>,
    /// A stream has news.
    news: Waker,
    /// Where the window was when it was last told, and since when it is at its place.
    told: Option<(i32, i32)>,
    place: Option<(Place, Instant)>,
    hidden: bool,
    last: Option<Instant>,
}

struct Stream {
    stream: ZkdeScreencastStreamUnstableV1,
    /// The part of the desktop, and the pixels of its screens in one of its units.
    area: Place,
    scale: f64,
    film: Option<Cast>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.film = None;
        self.stream.close();
    }
}

/// What KDE told.
#[derive(Default)]
struct Found {
    windows: HashMap<ObjectId, Window>,
    /// The streams it made, and the number that PipeWire knows them by.
    nodes: HashMap<ObjectId, Result<u32, String>>,
    screens_changed: bool,
}

#[derive(Default)]
struct Window {
    title: String,
    ours: bool,
    state: u32,
    place: Option<Place>,
}

impl Below {
    pub fn new(title: String, around: u32) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Found>(&connection)?;
        let handle = queue.handle();
        // (Version 18 is the first that tells the place without the title bar.)
        let _windows: OrgKdePlasmaWindowManagement = globals.bind(&handle, 18..=18, ())?;
        let casts = globals.bind(&handle, 3..=4, ())?;
        let mut found = Found::default();
        // Once for the windows, once for what they say about themselves.
        queue.roundtrip(&mut found)?;
        queue.roundtrip(&mut found)?;
        Ok(Self {
            screens: wayland::screens()?,
            queue,
            found,
            casts,
            title,
            around,
            stream: None,
            next: None,
            news: Waker::new()?,
            told: None,
            place: None,
            hidden: false,
            last: None,
        })
    }

    fn open(&self, area: Place, scale: f64) -> Stream {
        let Place {
            x,
            y,
            width,
            height,
        } = area;
        let handle = self.queue.handle();
        let hidden = Pointer::Hidden.into();
        // Half the size is what the glass begins with.
        let stream = self
            .casts
            .stream_region(x, y, width, height, scale / 2., hidden, &handle, ());
        Stream {
            stream,
            area,
            scale,
            film: None,
        }
    }

    /// Has a stream for this part of the desktop, while the window stays and while it is moved.
    /// Gives the time until it has to look again.
    fn follow(
        &mut self,
        wanted: Place,
        room: Place,
        scale: f64,
        steady: Duration,
    ) -> Option<Duration> {
        let now = self.next.as_ref().or(self.stream.as_ref());
        let area = match now {
            Some(now) if now.scale == scale && now.area == wanted => return None,
            Some(now) if now.scale == scale && wanted.is_in(&now.area) => {
                if let Some(left) = STEADY.checked_sub(steady).filter(|left| !left.is_zero()) {
                    return Some(left);
                }
                wanted
            }
            // It is being moved: with all of the screen, each further step needs no other stream.
            Some(_) => room,
            None => wanted,
        };
        self.next = Some(self.open(area, scale));
        None
    }

    /// Takes in what a new stream says. The old one stays until the new one has a picture.
    fn renew(&mut self) -> Result<()> {
        let Some(next) = &mut self.next else {
            return Ok(());
        };
        match self.found.nodes.remove(&next.stream.id()) {
            Some(Err(why)) => bail!("KDE gives no pictures: {why}"),
            Some(Ok(node)) => {
                let news = self.news.clone();
                next.film = Some(Cast::of(node, move || news.wake())?);
            }
            None => {}
        }
        let size = next.film.as_ref().map(Cast::size).transpose()?;
        if size.flatten().is_some() {
            self.stream = self.next.take();
            self.told = None;
        }
        Ok(())
    }

    /// The newest picture, if there is a new one.
    fn picture(&mut self) -> Result<Option<Half>> {
        let Some(film) = self.stream.as_mut().and_then(|stream| stream.film.as_mut()) else {
            return Ok(None);
        };
        if film.look()?.is_none() {
            return Ok(None);
        }
        let size = film.size()?.context("no picture yet")?;
        let mut pixels = vec![0; size.0 as usize * size.1 as usize * 4];
        let whole = Place {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        };
        film.read(whole, &mut pixels, size.0 as usize * 4)?;
        Ok(Some(Half { pixels, size }))
    }
}

impl Below {
    /// Nobody sees the window: nothing is kept for it.
    fn rest(&mut self) -> Result<()> {
        (self.stream, self.next, self.told) = (None, None, None);
        self.queue.flush()?;
        Ok(())
    }
}

impl Source for Below {
    fn next(&mut self, waker: &Waker) -> Result<Seen> {
        loop {
            self.queue.dispatch_pending(&mut self.found)?;
            if std::mem::take(&mut self.found.screens_changed) {
                self.screens = wayland::screens()?;
            }
            let ours = |window: &&Window| window.ours && window.title == self.title;
            let window = self.found.windows.values().find(ours);
            let window = window.filter(|window| window.state & MINIMIZED == 0);
            let front = window.is_some_and(|window| window.state & ACTIVE != 0);
            let mut look_again = None;
            if let Some(place) = window.and_then(|window| window.place) {
                self.hidden = false;
                let since = self.place.filter(|(before, _)| *before == place);
                let (_, since) = *self.place.insert(since.unwrap_or((place, Instant::now())));
                let on = |screen: &&Screen| super::common(place, screen.place).is_some();
                let scales = self.screens.iter().filter(on).map(Screen::scale);
                let scale = scales.fold(0., f64::max);
                if scale > 0. {
                    let around = (f64::from(self.around) / scale).ceil() as u32;
                    let (wanted, room) = area(place, around, &self.screens);
                    look_again = self.follow(wanted, room, scale, since.elapsed());
                }
                self.renew()?;
                let pace = if front { FRONT } else { BACK };
                let left = self.last.and_then(|last| pace.checked_sub(last.elapsed()));
                if let Some(left) = left.filter(|left| !left.is_zero()) {
                    look_again = Some(look_again.map_or(left, |again: Duration| again.min(left)));
                } else if let Some(stream) = &self.stream {
                    let pixels =
                        |to: i32, from: i32| (f64::from(to - from) * stream.scale).round() as i32;
                    let window = (
                        pixels(place.x, stream.area.x),
                        pixels(place.y, stream.area.y),
                    );
                    let half = self.picture()?;
                    if half.is_some() || self.told.is_some_and(|told| told != window) {
                        self.told = Some(window);
                        self.last = Some(Instant::now());
                        return Ok(Seen::New(Behind { half, window }));
                    }
                }
            } else if !std::mem::replace(&mut self.hidden, true) {
                self.rest()?;
                return Ok(Seen::Hidden);
            }

            self.queue.flush()?;
            let Some(reading) = self.queue.prepare_read() else {
                continue;
            };
            let desktop = reading.connection_fd();
            if waker.wait_for(&[desktop, self.news.0.as_fd()], look_again)? {
                return Ok(Seen::Woken);
            }
            self.news.quiet();
            wayland::take(reading)?;
        }
    }
}

impl Dispatch<OrgKdePlasmaWindowManagement, ()> for Found {
    fn event(
        _: &mut Self,
        windows: &OrgKdePlasmaWindowManagement,
        event: kde_windows::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let kde_windows::Event::WindowWithUuid { uuid, .. } = event {
            windows.get_window_by_uuid(uuid, handle, ());
        }
    }
}

impl Dispatch<OrgKdePlasmaWindow, ()> for Found {
    fn event(
        found: &mut Self,
        handle: &OrgKdePlasmaWindow,
        event: kde_window::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let window = found.windows.entry(handle.id()).or_default();
        match event {
            kde_window::Event::TitleChanged { title } => window.title = title,
            kde_window::Event::PidChanged { pid } => window.ours = pid == std::process::id(),
            kde_window::Event::StateChanged { flags } => window.state = flags,
            // (Without the title bar that KDE puts around it.)
            kde_window::Event::ClientGeometry {
                x,
                y,
                width,
                height,
            } => {
                window.place = Some(Place {
                    x,
                    y,
                    width,
                    height,
                });
            }
            kde_window::Event::Unmapped => {
                found.windows.remove(&handle.id());
                handle.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZkdeScreencastStreamUnstableV1, ()> for Found {
    fn event(
        found: &mut Self,
        stream: &ZkdeScreencastStreamUnstableV1,
        event: kde_stream::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let node = match event {
            kde_stream::Event::Created { node } => Ok(node),
            kde_stream::Event::Failed { error } => Err(error),
            // (The film tells that it ended.)
            _ => return,
        };
        found.nodes.insert(stream.id(), node);
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Found {
    fn event(
        found: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        found.screens_changed = true;
    }
}

delegate_noop!(Found: ZkdeScreencastUnstableV1);
