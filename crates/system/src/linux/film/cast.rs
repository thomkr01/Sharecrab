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
use image::RgbaImage;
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

use super::{Film, Memory, Order, Pointer, Reads, x11};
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
        shown.wait(end)?;
    }
    // A sharing of its own, as a desktop that tells the pointer beside the pictures sends fewer of them.
    // The film goes on without it.
    let place = || {
        start(screens, CursorMode::METADATA, called_off)
            .inspect_err(|error| log::warn!("no place of the pointer: {error:#}"))
            .ok()
    };
    let pointing = pointer.told.then(place).flatten();
    ensure!(!called_off.load(Ordering::SeqCst), NoPicture::Refused);
    let films = shown.into_iter().enumerate().map(|(index, shown)| {
        Ok(Cast {
            shown,
            pointing: pointing.as_ref().map(|(shown, running)| Pointing {
                shown: shown[index].clone(),
                _running: running.clone(),
            }),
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
            look.draw(at, &mut image).context("the pointer")?;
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
    let told = pointer == CursorMode::METADATA;
    let running = listening(Some(shared), nodes, told, shown.clone())?;
    Ok((shown, running))
}

/// Takes in the pictures of these streams on a thread of its own. Without `shared`, they are streams
/// that this program may see by itself.
fn listening(
    shared: Option<cast::Shared>,
    nodes: Vec<u32>,
    told: bool,
    shown: Vec<Arc<Shown>>,
) -> Result<Arc<Running>> {
    let (stop, stopped) = channel::channel();
    let thread = thread::Builder::new().name("film".into()).spawn(move || {
        if let Err(error) = run(shared, &nodes, told, &shown, stopped) {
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
    _running: Arc<Running>,
}

/// Tells the place of the pointer.
struct Pointing {
    shown: Arc<Shown>,
    _running: Arc<Running>,
}

impl Cast {
    /// The film of a stream that the desktop made for this program, without the portal. `news` is
    /// called on another thread for each new picture and at the end.
    pub fn of(node: u32, news: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let shown = Arc::new(Shown {
            news: Some(Box::new(news)),
            ..Default::default()
        });
        let running = listening(None, vec![node], false, vec![shown.clone()])?;
        Ok(Self {
            shown,
            pointing: None,
            _running: running,
        })
    }

    /// The size of the newest picture, if there is one yet. An error means that the film has ended.
    pub fn size(&self) -> Result<Option<(u32, u32)>> {
        let state = self.shown.state();
        if state.newest.is_none() && state.ended.is_none() {
            return Ok(None);
        }
        Ok(Some(state.newest()?.size))
    }

    /// The whole newest picture.
    pub fn picture(&self) -> Result<RgbaImage> {
        self.shown.state().picture()
    }
}

impl Film for Cast {
    fn look(&mut self) -> Result<Option<Instant>> {
        let mut state = self.shown.state();
        if let Some(why) = &state.ended {
            bail!("the shared screen ended: {why}");
        }
        // (None while it changes its form.)
        Ok(state.new.take())
    }

    fn hold(&mut self, part: Place, then: Reads) -> Result<()> {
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
        then(&|part, into, stride| memory.copy(part, into, stride))
    }

    fn pointer(&self) -> Option<((i32, i32), bool)> {
        let state = self.pointing.as_ref()?.shown.state();
        // (Its sharing can end alone.)
        let told = state.ended.is_none() && state.has_tip();
        state.pointer.filter(|_| told).map(|at| (at, false))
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
    /// Where the pointer is, if it is on this screen and the desktop was asked to tell it.
    pointer: Option<(i32, i32)>,
    /// How the pointer looks, which is told only when it changes.
    look: Option<Look>,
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

    /// Lays it over the picture, with its tip `at` this dot.
    fn draw(&self, at: (i32, i32), image: &mut RgbaImage) -> Option<()> {
        let size = (
            self.size.0 as usize,
            image.width() as i32,
            image.height() as i32,
        );
        let corner = (at.0 - self.tip.0, at.1 - self.tip.1);
        let stride = image.width() as usize * 4;
        x11::draw(&self.dots, size, corner, image, stride)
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

/// Runs until it is stopped. The sharing ends when `shared` is dropped.
fn run(
    shared: Option<cast::Shared>,
    nodes: &[u32],
    told: bool,
    shown: &[Arc<Shown>],
    stopped: channel::Receiver<()>,
) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = match &shared {
        Some(shared) => context.connect_fd_rc(shared.remote.try_clone()?, None)?,
        None => context.connect_rc(None)?,
    };
    let _stopped = stopped.attach(main_loop.loop_(), {
        let main_loop = main_loop.clone();
        move |()| main_loop.quit()
    });
    let listening: Result<Vec<_>> = nodes
        .iter()
        .zip(shown)
        .map(|(node, shown)| listen(&core, *node, told, shown.clone()))
        .collect();
    let listening = listening?;
    main_loop.run();
    for (_, stream) in &listening {
        // It takes the buffers away, and each newest picture with them.
        stream.disconnect()?;
    }
    Ok(())
}

/// The listener has to go before its stream, and a tuple is dropped in order.
type Listening = (StreamListener<VideoInfoRaw>, StreamRc);

/// `told`: the desktop tells the pointer beside the pictures.
fn listen(core: &CoreRc, node: u32, told: bool, shown: Arc<Shown>) -> Result<Listening> {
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
                StreamState::Error(error) => shown.end(&anyhow!(error)),
                // The person or the desktop stopped the sharing.
                _ if before == StreamState::Streaming => {
                    shown.end(&anyhow!("nothing is shared any more"));
                }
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
                    if first != size {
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
        .process(move |stream, format| take(stream, format, &shown))
        .register()?;
    let times = Value::Int(size_of::<spa_sys::spa_meta_header>() as i32);
    let mut wanted = vec![wanted_format()?, beside(spa_sys::SPA_META_Header, times)?];
    if told {
        wanted.push(beside(spa_sys::SPA_META_Cursor, pointer_sizes())?);
    }
    let wanted = wanted.iter().map(|bytes| Pod::from_bytes(bytes));
    let wanted: Option<Vec<_>> = wanted.collect();
    let mut wanted = wanted.context("no picture format")?;
    let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS;
    stream.connect(Direction::Input, Some(node), flags, &mut wanted)?;
    Ok((listener, stream))
}

/// Keeps the newest picture and gives the one before back.
fn take(stream: &Stream, format: &VideoInfoRaw, shown: &Shown) {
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
            if let Some((at, look)) = pointer_beside(buffer) {
                state.pointer = at;
                state.look = look.or(state.look.take());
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

/// Four bytes for a pixel, in the order that the desktops use themselves.
fn wanted_format() -> Result<Vec<u8>> {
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
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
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
        look.draw((1, 0), &mut image).unwrap();
        assert_eq!(image.get_pixel(0, 0).0[..3], [1, 2, 3]);
        assert_eq!(image.get_pixel(0, 1).0[..3], [4, 5, 6]);
        // Cut off, it isn't read. Without a picture, nothing is new.
        assert!(Look::of(&bytes[..bytes.len() - 1]).is_none());
        bytes[24..28].fill(0);
        assert!(Look::of(&bytes).is_none());
    }
}
