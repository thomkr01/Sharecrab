//! GNOME and KDE: the portal shares the screens, and PipeWire brings a picture
//! each time when something changed. The newest one stays in the desktop's own
//! memory until the next comes, so nothing is copied before it is read.

use std::{
    mem::offset_of,
    slice,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use ashpd::desktop::screencast::CursorMode;
use image::{
    RgbaImage,
    imageops::{FilterType, resize},
};
use pipewire::{
    channel,
    context::ContextRc,
    core::CoreRc,
    keys,
    main_loop::MainLoopRc,
    properties::properties,
    spa::{
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, ChoiceValue, Object, Pod, Property, Value, serialize::PodSerializer},
        sys as spa_sys,
        utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Id, SpaTypes},
    },
    stream::{Stream, StreamFlags, StreamListener, StreamRc, StreamState},
    sys::pw_buffer,
};
use rustix::time::{ClockId, clock_gettime};

use super::{Film, Memory, Order, Pointer, Reads, Stopped, window::Changing, x11};
use crate::{
    NoPicture, Picture, Place, Screen,
    system::{cast, pixels, wayland},
};

/// A shared screen sends its first picture at once.
const LONGEST_WAIT: Duration = Duration::from_secs(3);
/// The picture comes at the same time as the place of the pointer, if it comes.
const BESIDE_POINTER: Duration = Duration::from_millis(100);

/// Can wait for the person, the first time and after a change of the screens.
pub fn open(
    screens: &[Screen],
    pointer: Pointer,
    called_off: &AtomicBool,
) -> Result<Vec<Box<dyn Film>>> {
    let boxed = |film| Box::new(film) as Box<dyn Film>;
    let films = films(screens, pointer, called_off)?;
    Ok(films.into_iter().map(boxed).collect())
}

pub fn films(screens: &[Screen], pointer: Pointer, called_off: &AtomicBool) -> Result<Vec<Cast>> {
    let mode = if pointer.drawn {
        CursorMode::EMBEDDED
    } else {
        CursorMode::HIDDEN
    };
    let (shown, running) = start(screens, mode, called_off)?;
    let end = Instant::now() + LONGEST_WAIT;
    for shown in &shown {
        shown.wait(end).map_err(|error| match shown.stopped() {
            Some(at) => Stopped(at).into(),
            None => error,
        })?;
    }
    // A sharing of its own, as a desktop that tells the pointer beside the pictures sends fewer of them.
    // The film goes on without it.
    let place = || {
        // (Nothing is shared anew when that has just been ended.)
        if shown.iter().any(|shown| shown.stopped().is_some()) {
            return None;
        }
        start(screens, CursorMode::METADATA, called_off)
            .inspect_err(|error| log::warn!("no place of the pointer: {error:#}"))
            .ok()
    };
    let pointing = pointer.told.then(place).flatten();
    // (Also when it is called off: the person's word comes first.)
    for shown in &shown {
        // (GNOME lets the first sharing rest for a moment when the second one begins.)
        while let Some(at) = shown.stopped() {
            ensure!(shown.state().stopped.is_none(), Stopped(at));
            thread::sleep(Duration::from_millis(5));
        }
    }
    ensure!(!called_off.load(Ordering::SeqCst), NoPicture::Refused);
    let films = shown.into_iter().enumerate().map(|(index, shown)| {
        Ok(Cast {
            shown,
            pointing: pointing.as_ref().map(|(shown, running)| Pointing {
                shown: shown[index].clone(),
                running: running.clone(),
            }),
            draws: false,
            finer: 1.,
            scale: screens[index].scale(),
            _running: running.clone(),
        })
    });
    films.collect()
}

/// The picture of the screen that has the pointer, with it if `pointer`. `None` if no screen has it.
/// With several screens, GNOME can send the place of the pointer again and again, and put off the
/// picture each time. Then the screen is shared once more without that place.
pub fn pointed(screens: &[Screen], pointer: bool) -> Result<Option<Picture>> {
    let asked_for = AtomicBool::new(false);
    let (shown, running) = start(screens, CursorMode::METADATA, &asked_for)?;
    let end = Instant::now() + LONGEST_WAIT;
    let (screen, shown) = loop {
        let mut both = screens.iter().zip(&shown);
        // Near an edge, the picture of the pointer is on two screens, and its tip only on one.
        let found = both.find(|(_, shown)| shown.state().has_tip());
        if let Some(found) = found {
            break found;
        }
        for shown in &shown {
            if let Some(why) = &shown.state().ended {
                bail!("the shared screen ended: {why}");
            }
        }
        if Instant::now() > end {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(2));
    };
    let image = if shown.wait(Instant::now() + BESIDE_POINTER).is_ok() {
        let state = shown.state();
        let mut image = state.picture()?;
        if let (true, Some(at), Some(look)) = (pointer, state.pointer, &state.look) {
            let stride = image.width() as usize * 4;
            look.draw(at, image.dimensions(), &mut image, stride)
                .context("the pointer")?;
        }
        image
    } else {
        // The first sharing ends before the next begins.
        drop(running);
        let pointer = Pointer {
            drawn: pointer,
            told: false,
        };
        let films = films(slice::from_ref(screen), pointer, &asked_for)?;
        films.first().context("no screen")?.picture()?
    };
    Ok(Some(Picture {
        screen: screen.clone(),
        image,
    }))
}

fn start(
    screens: &[Screen],
    pointer: CursorMode,
    called_off: &AtomicBool,
) -> Result<(Vec<Arc<Shown>>, Arc<Running>)> {
    // The answer is kept for all screens together, so all of them are shared.
    let (streams, shared) = cast::share(&wayland::screens()?, pointer, called_off)?;
    let node = |screen: &Screen| {
        let place = Some((screen.place.x, screen.place.y));
        let found = streams.iter().find(|stream| stream.position() == place);
        Ok(found
            .context("the desktop did not share this screen")?
            .pipe_wire_node_id())
    };
    let nodes: Vec<u32> = screens.iter().map(node).collect::<Result<_>>()?;
    let shown: Vec<_> = nodes.iter().map(|_| Arc::new(Shown::default())).collect();
    let wanted = Wanted {
        pointer: pointer == CursorMode::METADATA,
        window: false,
    };
    let running = listening(Some(shared), nodes, wanted, shown.clone())?;
    Ok((shown, running))
}

/// What a stream has beside its pictures.
#[derive(Clone, Copy, Default)]
struct Wanted {
    /// The place of the pointer.
    pointer: bool,
    /// It shows one window by itself: its pictures have see-through places, and the window fills only a
    /// part of them, which changes with the window.
    window: bool,
}

/// Takes in the pictures of these streams on a thread of its own. Without `shared`, they are streams
/// that this program may see by itself.
fn listening(
    shared: Option<cast::Shared>,
    nodes: Vec<u32>,
    wanted: Wanted,
    shown: Vec<Arc<Shown>>,
) -> Result<Arc<Running>> {
    let (stop, stopped) = channel::channel();
    let thread = thread::Builder::new().name("film".into()).spawn(move || {
        if let Err(error) = run(shared, &nodes, wanted, &shown, stopped) {
            shown.iter().for_each(|shown| shown.end(&error));
        }
    })?;
    Ok(Arc::new(Running {
        stop,
        thread: Some(thread),
    }))
}

/// The film of one screen.
pub struct Cast {
    shown: Arc<Shown>,
    pointing: Option<Pointing>,
    /// The pointer is drawn here, as it is not in the pictures.
    draws: bool,
    /// How much finer the pictures are than what the desktop tells beside them.
    finer: f64,
    scale: f64,
    _running: Arc<Running>,
}

/// Tells the place of the pointer.
#[derive(Clone)]
struct Pointing {
    shown: Arc<Shown>,
    running: Arc<Running>,
}

impl Cast {
    /// The film of a stream that the desktop made for this program, without the portal. `news` is
    /// called on another thread for each new picture and at the end.
    pub fn of(node: u32, news: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let shown = Arc::new(Shown {
            news: Some(Box::new(news)),
            ..Default::default()
        });
        let running = listening(None, vec![node], Wanted::default(), vec![shown.clone()])?;
        Ok(Self {
            shown,
            pointing: None,
            draws: false,
            finer: 1.,
            scale: 1.,
            _running: running,
        })
    }

    /// The film of one window by itself, in the corner of a larger picture. `pointing` is one more sharing
    /// of it, which tells where the pointer is. `draws`: the film has no pointer and gets it here; without
    /// `pointing`, it tells the pointer itself.
    pub fn of_window(
        (node, shared): (u32, cast::Shared),
        pointing: Option<(u32, cast::Shared)>,
        draws: bool,
    ) -> Result<Self> {
        let one = |node, shared, pointer| {
            let shown = Arc::new(Shown::default());
            let wanted = Wanted {
                pointer,
                window: true,
            };
            let running = listening(Some(shared), vec![node], wanted, vec![shown.clone()])?;
            anyhow::Ok(Pointing { shown, running })
        };
        let film = one(node, shared, draws && pointing.is_none())?;
        film.shown.wait(Instant::now() + LONGEST_WAIT)?;
        let pointing = match pointing {
            Some((node, shared)) => one(node, shared, true)
                .inspect_err(|error| log::warn!("no place of the pointer: {error:#}"))
                .ok(),
            None => draws.then(|| film.clone()),
        };
        Ok(Self {
            shown: film.shown,
            pointing,
            draws,
            finer: 1.,
            scale: 1.,
            _running: film.running,
        })
    }

    /// The size of the window as the desktop told it beside the last picture.
    pub fn told(&self) -> Option<(u32, u32)> {
        self.shown.state().window
    }

    /// Says how much finer the pictures are than the told size.
    pub fn set_finer(&mut self, finer: f64) {
        self.finer = finer;
    }

    /// The size of the newest picture, if there is one yet. An error means that the film has ended.
    pub fn size(&self) -> Result<Option<(u32, u32)>> {
        let state = self.shown.state();
        if state.newest.is_none() && state.ended.is_none() {
            return Ok(None);
        }
        Ok(Some(state.newest()?.size))
    }

    /// A part of the newest picture as the desktop sent it, blue first. A pointer that is drawn here isn't
    /// in it.
    pub fn bare(&self, part: Place) -> Result<Vec<u8>> {
        let stride = part.width as usize * 4;
        let mut dots = vec![0; stride * part.height as usize];
        let state = self.shown.state();
        state.newest()?.memory().copy(part, &mut dots, stride)?;
        Ok(dots)
    }

    /// The whole newest picture.
    pub fn picture(&self) -> Result<RgbaImage> {
        self.shown.state().picture()
    }
}

impl Changing for Cast {
    fn size(&self) -> (u32, u32) {
        let state = self.shown.state();
        state.newest.as_ref().map_or((0, 0), |newest| newest.size)
    }
}

impl Film for Cast {
    fn look(&mut self) -> Result<Option<Instant>> {
        let mut state = self.shown.state();
        if let Some(why) = &state.ended {
            bail!("the shared screen ended: {why}");
        }
        // (None while it changes its form.)
        let new = state.new.take();
        drop(state);
        let pointing = self.pointing.as_ref().filter(|_| self.draws);
        let moved = pointing.and_then(|pointing| pointing.shown.state().moved.take());
        Ok(new.max(moved))
    }

    fn hold(&mut self, part: Place, then: Reads) -> Result<()> {
        let pointer = self.pointer().filter(|_| self.draws);
        let pointer = pointer.and_then(|(at, _)| {
            let look = self.pointing.as_ref()?.shown.state().look.clone()?;
            Some((at, look.blue_first(self.finer)?))
        });
        let state = self.shown.state();
        let newest = state.newest()?;
        let (width, height) = newest.size;
        let whole = Place {
            x: 0,
            y: 0,
            width,
            height,
        };
        ensure!(part.is_in(&whole), "the part is outside the screen");
        let memory = newest.memory();
        then(&|part, into, stride| {
            memory.copy(part, into, stride)?;
            let Some((at, look)) = &pointer else {
                return Ok(());
            };
            let at = (at.0 - part.x, at.1 - part.y);
            let size = (part.width, part.height);
            look.draw(at, size, into, stride).context("the pointer")
        })
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let state = self.pointing.as_ref()?.shown.state();
        // (Its sharing can end alone.)
        let told = state.ended.is_none() && state.has_tip();
        let here = |at: i32| (f64::from(at) * self.finer).round() as i32;
        let at = state.pointer.filter(|_| told)?;
        Some(((here(at.0), here(at.1)), false))
    }

    fn stopped(&self) -> Option<Instant> {
        self.shown.stopped()
    }

    fn scale(&self) -> f64 {
        self.scale
    }
}

/// Ends the thread and with it the sharing, when the last film is dropped.
struct Running {
    stop: channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // An error means that it has ended by itself.
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a shared screen shows. The lock is held while a picture is read, so
/// the desktop does not get its memory back in the middle.
#[derive(Default)]
struct Shown {
    state: Mutex<State>,
    changed: Condvar,
    news: Option<Box<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
struct State {
    newest: Option<Newest>,
    /// Told once.
    new: Option<Instant>,
    size: Option<(u32, u32)>,
    /// The size of the window, as the desktop said last.
    window: Option<(u32, u32)>,
    /// Where the pointer is, if it is on this screen and the desktop was asked to tell it.
    pointer: Option<(i32, i32)>,
    /// When the pointer moved or changed its look. Told once.
    moved: Option<Instant>,
    /// How the pointer looks, which is told only when it changes.
    look: Option<Look>,
    /// Since when the desktop sends nothing, if the film may go on.
    rests: Option<Instant>,
    /// Since when it is no longer shared. The film can have ended before, for another reason.
    stopped: Option<Instant>,
    ended: Option<String>,
}

impl State {
    fn newest(&self) -> Result<&Newest> {
        if let Some(why) = &self.ended {
            bail!("the shared screen ended: {why}");
        }
        self.newest.as_ref().context("no picture yet")
    }

    fn picture(&self) -> Result<RgbaImage> {
        let newest = self.newest()?;
        let Memory { stride, order, .. } = newest.memory();
        pixels::picture(newest.memory().bytes, stride, newest.size, order)
            .context("the shared picture is damaged")
    }

    /// Whether the pointer points at this screen.
    fn has_tip(&self) -> bool {
        self.pointer.zip(self.size).is_some_and(|((x, y), size)| {
            (0..size.0 as i32).contains(&x) && (0..size.1 as i32).contains(&y)
        })
    }
}

impl Shown {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, why: &anyhow::Error) {
        self.state().ended.get_or_insert(format!("{why:#}"));
        self.tell();
    }

    fn stopped(&self) -> Option<Instant> {
        let state = self.state();
        state.stopped.or(state.rests)
    }

    /// The desktop ended the sharing.
    fn stop(&self, why: &anyhow::Error) {
        let mut state = self.state();
        // (It can have rested first.)
        let since = state.rests.unwrap_or_else(Instant::now);
        state.stopped.get_or_insert(since);
        drop(state);
        self.end(why);
    }

    /// Ends a film that rests for too long.
    fn end_rested(&self) {
        let rested = self
            .state()
            .rests
            .is_some_and(|since| since.elapsed() >= LONGEST_REST);
        if rested {
            self.stop(&anyhow!(NOT_SHARED));
        }
    }

    fn tell(&self) {
        self.changed.notify_all();
        if let Some(news) = &self.news {
            news();
        }
    }

    fn wait(&self, end: Instant) -> Result<()> {
        let mut state = self.state();
        while state.newest.is_none() && state.ended.is_none() {
            let left = end.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "the shared screen sent no picture");
            let waited = self.changed.wait_timeout(state, left);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        state.newest().map(|_| ())
    }
}

/// A picture in the memory of the desktop, which does not touch it until the
/// buffer is given back.
struct Newest {
    buffer: *mut pw_buffer,
    bytes: *const u8,
    length: usize,
    stride: usize,
    size: (u32, u32),
    order: Order,
}

// SAFETY: the buffer is given back only on the thread that took it. Others only
// read the bytes, and only under the lock of `Shown`.
unsafe impl Send for Newest {}

impl Newest {
    /// `None` for a buffer without a picture: some only tell where the mouse is.
    ///
    /// # Safety
    /// `buffer` was just taken from its stream, which maps the memory.
    unsafe fn of(buffer: *mut pw_buffer, size: (u32, u32), order: Order) -> Option<Self> {
        // SAFETY: PipeWire fills these in before it hands the buffer out.
        let (data, chunk) = unsafe {
            let parts = (*buffer).buffer.as_ref()?;
            let data = parts.datas.as_ref().filter(|_| parts.n_datas > 0)?;
            (data, data.chunk.as_ref()?)
        };
        if chunk.size == 0 || chunk.flags as u32 & spa_sys::SPA_CHUNK_FLAG_CORRUPTED != 0 {
            return None;
        }
        let length = data.maxsize.checked_sub(chunk.offset)? as usize;
        let stride = usize::try_from(chunk.stride).ok()?;
        let row = size.0 as usize * order.bytes;
        let enough = stride >= row && stride * (size.1 as usize).checked_sub(1)? + row <= length;
        if data.data.is_null() || !enough {
            return None;
        }
        // SAFETY: the offset is inside the memory, as was looked at above.
        let bytes = unsafe { data.data.cast::<u8>().add(chunk.offset as usize) };
        Some(Self {
            buffer,
            bytes,
            length,
            stride,
            size,
            order,
        })
    }

    fn memory(&self) -> Memory<'_> {
        Memory {
            // SAFETY: the memory is mapped until the buffer is removed, and
            // then this is dropped first. `of` looked at the length.
            bytes: unsafe { slice::from_raw_parts(self.bytes, self.length) },
            stride: self.stride,
            order: self.order,
        }
    }
}

/// The size of the window, if the desktop writes it beside the picture. (GNOME's is wrong for pictures
/// in plain memory: they are finer than it says on a screen with a scale like 1.25.)
///
/// # Safety
/// `buffer` was just taken from its stream.
unsafe fn window_in(buffer: *mut pw_buffer) -> Option<(u32, u32)> {
    // SAFETY: the function looks for a part of this size and kind.
    let region = unsafe {
        spa_sys::spa_buffer_find_meta_data(
            (*buffer).buffer,
            spa_sys::SPA_META_VideoCrop,
            size_of::<spa_sys::spa_meta_region>(),
        )
        .cast::<spa_sys::spa_meta_region>()
        .as_ref()?
        .region
    };
    let size = (region.size.width, region.size.height);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// When a picture was made, which the desktop writes beside it.
///
/// # Safety
/// `buffer` was just taken from its stream.
unsafe fn made(buffer: *mut pw_buffer) -> Instant {
    let now = Instant::now();
    // SAFETY: the function looks for a part of this size and kind.
    let header = unsafe {
        spa_sys::spa_buffer_find_meta_data(
            (*buffer).buffer,
            spa_sys::SPA_META_Header,
            size_of::<spa_sys::spa_meta_header>(),
        )
        .cast::<spa_sys::spa_meta_header>()
        .as_ref()
    };
    let clock = clock_gettime(ClockId::Monotonic);
    let clock = clock.tv_sec * 1_000_000_000 + clock.tv_nsec;
    let age = header
        .and_then(|header| u64::try_from(clock - header.pts).ok())
        .map(Duration::from_nanos)
        // Another clock, or none.
        .filter(|age| *age < Duration::from_secs(1));
    age.and_then(|age| now.checked_sub(age)).unwrap_or(now)
}

/// The picture of the pointer.
#[derive(Clone)]
struct Look {
    /// Red first, and already multiplied with their cover.
    dots: Vec<u32>,
    size: (u32, u32),
    /// The dot that points.
    tip: (i32, i32),
}

impl Look {
    /// `None` if the desktop says nothing new about it.
    fn of(beside: &[u8]) -> Option<Self> {
        let number = |at: usize| Some(u32::from_ne_bytes(*beside.get(at..)?.first_chunk()?));
        let from = number(offset_of!(spa_sys::spa_meta_cursor, bitmap_offset))? as usize;
        if from == 0 {
            return None;
        }
        let of_picture = |field| number(from + field);
        let size = offset_of!(spa_sys::spa_meta_bitmap, size);
        let size = (of_picture(size)?, of_picture(size + 4)?);
        let stride = of_picture(offset_of!(spa_sys::spa_meta_bitmap, stride))? as usize;
        let start = of_picture(offset_of!(spa_sys::spa_meta_bitmap, offset))? as usize;
        let tip = offset_of!(spa_sys::spa_meta_cursor, hotspot);
        let tip = (number(tip)? as i32, number(tip + 4)? as i32);
        let row = size.0 as usize * 4;
        if start == 0 || row == 0 || size.1 == 0 {
            // It can't be seen now.
            return Some(Self {
                dots: Vec::new(),
                size: (0, 0),
                tip,
            });
        }
        let format = of_picture(offset_of!(spa_sys::spa_meta_bitmap, format))?;
        let blue_first = match VideoFormat::from_raw(format) {
            VideoFormat::BGRA => true,
            VideoFormat::RGBA => false,
            _ => return None,
        };
        if stride < row {
            return None;
        }
        let length = stride.checked_mul(size.1 as usize - 1)?.checked_add(row)?;
        let bytes = beside.get(from + start..)?.get(..length)?;
        let dots = bytes.chunks(stride).flat_map(|line| {
            line[..row].as_chunks::<4>().0.iter().map(|dot| {
                let [a, b, c, cover] = *dot;
                u32::from_le_bytes(if blue_first { [c, b, a, cover] } else { *dot })
            })
        });
        Some(Self {
            dots: dots.collect(),
            size,
            tip,
        })
    }

    /// Lays it over the picture of this size, with its tip `at` this dot.
    fn draw(
        &self,
        at: (i32, i32),
        (width, height): (u32, u32),
        into: &mut [u8],
        stride: usize,
    ) -> Option<()> {
        let size = (self.size.0 as usize, width as i32, height as i32);
        let corner = (at.0 - self.tip.0, at.1 - self.tip.1);
        x11::draw(&self.dots, size, corner, into, stride)
    }

    /// For a picture with blue first that is this much finer.
    fn blue_first(&self, finer: f64) -> Option<Self> {
        let bytes = self.dots.iter().flat_map(|dot| {
            let [red, green, blue, cover] = dot.to_le_bytes();
            [blue, green, red, cover]
        });
        let mut picture = RgbaImage::from_raw(self.size.0, self.size.1, bytes.collect())?;
        let long = |length: f64| (length * finer).round();
        if finer != 1. && !self.dots.is_empty() {
            let size = (long(self.size.0.into()), long(self.size.1.into()));
            picture = resize(&picture, size.0 as u32, size.1 as u32, FilterType::Triangle);
        }
        let dots = picture.pixels().map(|dot| u32::from_le_bytes(dot.0));
        Some(Self {
            dots: dots.collect(),
            size: picture.dimensions(),
            tip: (
                long(self.tip.0.into()) as i32,
                long(self.tip.1.into()) as i32,
            ),
        })
    }
}

/// Where the pointer is on this screen, and how it looks if that has changed. The desktop writes
/// it beside a picture or without one. `None` if it says nothing about it.
///
/// # Safety
/// `buffer` was just taken from its stream.
unsafe fn pointer_beside(buffer: *mut pw_buffer) -> Option<(Option<(i32, i32)>, Option<Look>)> {
    // SAFETY: the function looks for a part of this kind, which is as long as it says.
    let beside = unsafe {
        let kind = spa_sys::SPA_META_Cursor;
        let found = spa_sys::spa_buffer_find_meta((*buffer).buffer, kind).as_ref()?;
        if found.data.is_null() || (found.size as usize) < size_of::<spa_sys::spa_meta_cursor>() {
            return None;
        }
        slice::from_raw_parts(found.data.cast::<u8>(), found.size as usize)
    };
    let number = |at: usize| {
        beside[at..]
            .first_chunk()
            .map(|bytes| i32::from_ne_bytes(*bytes))
    };
    // Number 0 is no pointer.
    if number(offset_of!(spa_sys::spa_meta_cursor, id))? == 0 {
        return Some((None, None));
    }
    let place = offset_of!(spa_sys::spa_meta_cursor, position);
    let place = (number(place)?, number(place + 4)?);
    Some((Some(place), Look::of(beside)))
}

/// GNOME can stop a film for some milliseconds when another one begins. One that rests for longer was
/// stopped by the person or the desktop.
const LONGEST_REST: Duration = Duration::from_millis(500);
const NOT_SHARED: &str = "nothing is shared any more";

/// Runs until it is stopped. The sharing ends when `shared` is dropped.
fn run(
    shared: Option<cast::Shared>,
    nodes: &[u32],
    wanted: Wanted,
    shown: &[Arc<Shown>],
    stopped: channel::Receiver<()>,
) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = match shared.as_ref().and_then(|shared| shared.remote.as_ref()) {
        Some(remote) => context.connect_fd_rc(remote.try_clone()?, None)?,
        None => context.connect_rc(None)?,
    };
    let _stopped = stopped.attach(main_loop.loop_(), {
        let main_loop = main_loop.clone();
        move |()| main_loop.quit()
    });
    let can_rest = shared.is_some();
    let listening: Result<Vec<_>> = nodes
        .iter()
        .zip(shown)
        .map(|(node, shown)| listen(&core, *node, wanted, can_rest, shown.clone()))
        .collect();
    let listening = listening?;
    let look = main_loop.loop_().add_timer({
        let shown = shown.to_vec();
        move |_| shown.iter().for_each(|shown| shown.end_rested())
    });
    if can_rest {
        let often = Some(LONGEST_REST / 2);
        look.update_timer(often, often).into_result()?;
    }
    main_loop.run();
    for (_, stream) in &listening {
        // It takes the buffers away, and each newest picture with them.
        stream.disconnect()?;
    }
    Ok(())
}

/// The listener has to go before its stream, and a tuple is dropped in order.
type Listening = (StreamListener<VideoInfoRaw>, StreamRc);

fn listen(
    core: &CoreRc,
    node: u32,
    wanted: Wanted,
    can_rest: bool,
    shown: Arc<Shown>,
) -> Result<Listening> {
    let kind = properties! {
        *keys::MEDIA_TYPE => "Video",
        *keys::MEDIA_CATEGORY => "Capture",
        *keys::MEDIA_ROLE => "Screen",
    };
    let stream = StreamRc::new(core.clone(), "sharecrab-film", kind)?;
    let listener = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .state_changed({
            let shown = shown.clone();
            move |_, _, before, state| match state {
                StreamState::Error(error) => shown.stop(&anyhow!(error)),
                StreamState::Streaming => shown.state().rests = None,
                StreamState::Paused if can_rest && before == StreamState::Streaming => {
                    shown.state().rests = Some(Instant::now());
                }
                // The person or the desktop stopped the sharing.
                _ if matches!(before, StreamState::Streaming | StreamState::Paused) => shown.stop(&anyhow!(NOT_SHARED)),
                _ => {}
            }
        })
        .param_changed({
            let shown = shown.clone();
            move |_, format, id, param| {
                if id == ParamType::Format.as_raw()
                    && let Some(param) = param
                    && format.parse(param).is_ok()
                {
                    let size = (format.size().width, format.size().height);
                    let first = *shown.state().size.get_or_insert(size);
                    if first != size && !wanted.window {
                        shown.end(&anyhow!("it has another size now"));
                    }
                }
            }
        })
        .remove_buffer({
            let shown = shown.clone();
            move |_, _, buffer| {
                let newest = &mut shown.state().newest;
                newest.take_if(|newest| newest.buffer == buffer);
            }
        })
        .process(move |stream, format| take(stream, format, &shown, wanted))
        .register()?;
    let times = Value::Int(size_of::<spa_sys::spa_meta_header>() as i32);
    let format = wanted_format(wanted.window)?;
    let mut asked = vec![format, beside(spa_sys::SPA_META_Header, times)?];
    if wanted.pointer {
        asked.push(beside(spa_sys::SPA_META_Cursor, pointer_sizes())?);
    }
    if wanted.window {
        let part = Value::Int(size_of::<spa_sys::spa_meta_region>() as i32);
        asked.push(beside(spa_sys::SPA_META_VideoCrop, part)?);
    }
    let wanted = asked.iter().map(|bytes| Pod::from_bytes(bytes));
    let wanted: Option<Vec<_>> = wanted.collect();
    let mut wanted = wanted.context("no picture format")?;
    let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS;
    stream.connect(Direction::Input, Some(node), flags, &mut wanted)?;
    Ok((listener, stream))
}

/// Keeps the newest picture and gives the one before back.
fn take(stream: &Stream, format: &VideoInfoRaw, shown: &Shown, wanted: Wanted) {
    let order = match format.format() {
        VideoFormat::BGRx | VideoFormat::BGRA => Order::BLUE_FIRST,
        _ => Order::RED_FIRST,
    };
    let size = (format.size().width, format.size().height);
    let mut state = shown.state();
    loop {
        // SAFETY: each buffer comes from this stream and goes back to it once.
        // The bytes are read only under the lock that is held here.
        unsafe {
            let buffer = stream.dequeue_raw_buffer();
            if buffer.is_null() {
                break;
            }
            let at = made(buffer);
            if let Some((place, look)) = pointer_beside(buffer) {
                if look.is_some() || state.pointer != place {
                    state.moved = Some(at);
                }
                state.pointer = place;
                state.look = look.or(state.look.take());
            }
            if wanted.window {
                state.window = window_in(buffer).or(state.window);
            }
            let old = match Newest::of(buffer, size, order) {
                Some(newest) => {
                    state.new = Some(at);
                    state.newest.replace(newest).map(|old| old.buffer)
                }
                None => Some(buffer),
            };
            if let Some(old) = old {
                stream.queue_raw_buffer(old);
            }
        }
    }
    drop(state);
    shown.tell();
}

/// Four bytes for a pixel, in the order that the desktops use themselves. `clear`: with see-through
/// places, if there are any.
fn wanted_format(clear: bool) -> Result<Vec<u8>> {
    let (first, other) = if clear {
        (VideoFormat::BGRA, VideoFormat::BGRx)
    } else {
        (VideoFormat::BGRx, VideoFormat::BGRA)
    };
    bytes(pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            first,
            first,
            other,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
    ))
}

/// The bytes that a pointer takes with its own picture, which is up to 1024 pixels wide and high.
fn pointer_sizes() -> Value {
    let size = |edge: i32| {
        let head = size_of::<spa_sys::spa_meta_cursor>() + size_of::<spa_sys::spa_meta_bitmap>();
        head as i32 + edge * edge * 4
    };
    Value::Choice(ChoiceValue::Int(Choice(
        ChoiceFlags::empty(),
        ChoiceEnum::Range {
            default: size(256),
            min: size(1),
            max: size(1024),
        },
    )))
}

/// What the desktop writes beside each picture, such as its time.
fn beside(kind: u32, size: Value) -> Result<Vec<u8>> {
    bytes(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(spa_sys::SPA_PARAM_META_type, Value::Id(Id(kind))),
            Property::new(spa_sys::SPA_PARAM_META_size, size),
        ],
    })
}

pub fn bytes(object: Object) -> Result<Vec<u8>> {
    let bytes = std::io::Cursor::new(Vec::new());
    Ok(PodSerializer::serialize(bytes, &Value::Object(object))?
        .0
        .into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_rest_ends_a_film() {
        let shown = Shown::default();
        let after = |rest: Option<Duration>| {
            shown.state().rests = rest.and_then(|rest| Instant::now().checked_sub(rest));
            shown.end_rested();
            shown.state().ended.is_some()
        };
        assert!(!after(None));
        assert!(!after(Some(Duration::from_millis(40))));
        assert!(after(Some(LONGEST_REST)));
    }

    #[test]
    fn a_pointer_is_read_with_its_picture() {
        // The number of the pointer, no marks, its place, its tip, and where its picture is. Then its
        // format, size, bytes in a row, and where its dots are.
        let head = [1, 0, 40, 30, 1, 0, 28, VideoFormat::RGBA.as_raw(), 1, 2, 8, 20];
        let mut bytes: Vec<u8> = head.iter().flat_map(|part| part.to_ne_bytes()).collect();
        // Each row has four bytes too many, except the last.
        bytes.extend([1, 2, 3, 255, 9, 9, 9, 9, 4, 5, 6, 255]);
        let look = Look::of(&bytes).unwrap();
        assert_eq!((look.size, look.tip), ((1, 2), (1, 0)));
        let mut image = RgbaImage::new(2, 2);
        look.draw((1, 0), image.dimensions(), &mut image, 8)
            .unwrap();
        assert_eq!(image.get_pixel(0, 0).0[..3], [1, 2, 3]);
        assert_eq!(image.get_pixel(0, 1).0[..3], [4, 5, 6]);
        // Cut off, it isn't read. Without a picture, nothing is new.
        assert!(Look::of(&bytes[..bytes.len() - 1]).is_none());
        bytes[24..28].fill(0);
        assert!(Look::of(&bytes).is_none());
    }
}
