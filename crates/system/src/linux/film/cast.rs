//! GNOME and KDE: the portal shares the screens, and PipeWire brings a picture
//! each time when something changed. The newest one stays in the desktop's own
//! memory until the next comes, so nothing is copied before it is read.

use std::{
    slice,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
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

use super::{Film, Memory, Order};
use crate::{
    Place, Screen,
    system::{cast, pixels, wayland},
};

/// A shared screen sends its first picture at once.
const LONGEST_WAIT: Duration = Duration::from_secs(3);

/// Can wait for the person, the first time and after a change of the screens.
pub fn open(screens: &[Screen], pointer: bool) -> Result<Vec<Box<dyn Film>>> {
    let boxed = |film| Box::new(film) as Box<dyn Film>;
    Ok(films(screens, pointer)?.into_iter().map(boxed).collect())
}

pub fn films(screens: &[Screen], pointer: bool) -> Result<Vec<Cast>> {
    let pointer = if pointer {
        CursorMode::EMBEDDED
    } else {
        CursorMode::HIDDEN
    };
    let (shown, running) = start(screens, pointer)?;
    let end = Instant::now() + LONGEST_WAIT;
    let films = shown.into_iter().map(|shown| {
        shown.wait(end)?;
        Ok(Cast {
            shown,
            _running: running.clone(),
        })
    });
    films.collect()
}

/// The screen that has the pointer, and its place in that screen's picture. `None` if the desktop does
/// not tell it. The pictures themselves can stay away here: GNOME sends none of a screen on which
/// nothing but the pointer moves.
pub fn pointer(screens: &[Screen]) -> Result<Option<(Screen, (i32, i32))>> {
    let (shown, _running) = start(screens, CursorMode::METADATA)?;
    let end = Instant::now() + LONGEST_WAIT;
    while Instant::now() < end {
        for (screen, shown) in screens.iter().zip(&shown) {
            let state = shown.state();
            if let Some(at) = state.pointer {
                return Ok(Some((screen.clone(), at)));
            }
            if let Some(why) = &state.ended {
                bail!("the shared screen ended: {why}");
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(None)
}

fn start(screens: &[Screen], pointer: CursorMode) -> Result<(Vec<Arc<Shown>>, Arc<Running>)> {
    // The answer is kept for all screens together, so all of them are shared.
    let (streams, shared) = cast::share(&wayland::screens()?, pointer)?;
    let node = |screen: &Screen| {
        let place = Some((screen.place.x, screen.place.y));
        let found = streams.iter().find(|stream| stream.position() == place);
        Ok(found
            .context("the desktop did not share this screen")?
            .pipe_wire_node_id())
    };
    let nodes: Vec<u32> = screens.iter().map(node).collect::<Result<_>>()?;
    let shown: Vec<_> = nodes.iter().map(|_| Arc::new(Shown::default())).collect();
    let (stop, stopped) = channel::channel();
    let thread = thread::Builder::new().name("film".into()).spawn({
        let shown = shown.clone();
        move || {
            let told = pointer == CursorMode::METADATA;
            if let Err(error) = run(shared, &nodes, told, &shown, stopped) {
                shown.iter().for_each(|shown| shown.end(&error));
            }
        }
    })?;
    let running = Arc::new(Running {
        stop,
        thread: Some(thread),
    });
    Ok((shown, running))
}

/// The film of one screen.
pub struct Cast {
    shown: Arc<Shown>,
    _running: Arc<Running>,
}

impl Cast {
    /// The whole newest picture.
    pub fn picture(&self) -> Result<RgbaImage> {
        let state = self.shown.state();
        let newest = state.newest()?;
        let Memory { stride, order, .. } = newest.memory();
        pixels::picture(newest.memory().bytes, stride, newest.size, order)
            .context("the shared picture is damaged")
    }
}

impl Film for Cast {
    fn look(&mut self) -> Result<Option<Instant>> {
        let mut state = self.shown.state();
        state.newest()?;
        Ok(state.new.take())
    }

    fn read(&mut self, part: Place, into: &mut [u8], stride: usize) -> Result<()> {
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
        newest.memory().copy(part, into, stride)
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
}

#[derive(Default)]
struct State {
    newest: Option<Newest>,
    /// Told once.
    new: Option<Instant>,
    size: Option<(u32, u32)>,
    /// Where the pointer is, if it is on this screen and the desktop was asked to tell it.
    pointer: Option<(i32, i32)>,
    ended: Option<String>,
}

impl State {
    fn newest(&self) -> Result<&Newest> {
        if let Some(why) = &self.ended {
            bail!("the shared screen ended: {why}");
        }
        self.newest.as_ref().context("no picture yet")
    }
}

impl Shown {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, why: &anyhow::Error) {
        self.state().ended.get_or_insert(format!("{why:#}"));
        self.changed.notify_all();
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

/// Where the pointer is on this screen, which the desktop writes beside a picture or without one.
///
/// # Safety
/// `buffer` was just taken from its stream.
unsafe fn pointer_beside(buffer: *mut pw_buffer) -> Option<(i32, i32)> {
    // SAFETY: the function looks for a part of this size and kind.
    let pointer = unsafe {
        spa_sys::spa_buffer_find_meta_data(
            (*buffer).buffer,
            spa_sys::SPA_META_Cursor,
            size_of::<spa_sys::spa_meta_cursor>(),
        )
        .cast::<spa_sys::spa_meta_cursor>()
        .as_ref()
    };
    // Number 0 is no pointer.
    let pointer = pointer.filter(|pointer| pointer.id != 0)?;
    Some((pointer.position.x, pointer.position.y))
}

/// Runs until it is stopped. The sharing ends when `shared` is dropped.
fn run(
    shared: cast::Shared,
    nodes: &[u32],
    told: bool,
    shown: &[Arc<Shown>],
    stopped: channel::Receiver<()>,
) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(shared.remote.try_clone()?, None)?;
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
            state.pointer = pointer_beside(buffer);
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
    shown.changed.notify_all();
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

fn bytes(object: Object) -> Result<Vec<u8>> {
    let bytes = std::io::Cursor::new(Vec::new());
    Ok(PodSerializer::serialize(bytes, &Value::Object(object))?
        .0
        .into_inner())
}
