//! Cameras of PipeWire: those that the kernel cannot read alone, and those that
//! other programs make up.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use pipewire::{
    context::ContextRc,
    core::CoreRc,
    keys,
    loop_::Timeout,
    main_loop::MainLoopRc,
    node::Node,
    properties::properties,
    proxy::ProxyT,
    spa::{
        buffer::{ChunkFlags, Data},
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{
            self, CanonicalFixedSizedPod, ChoiceValue, Pod, Value, deserialize::PodDeserializer,
        },
        sys as spa_sys,
        utils::{Choice, ChoiceEnum, Direction, Fraction, Rectangle, SpaTypes},
    },
    stream::{Stream, StreamFlags, StreamRc, StreamState},
    types::ObjectType,
};

use super::{Colours, LOOK_AGAIN, Mode, Pixels, Shot, USUAL, WANTED_RATE, Watch, tidy};
use crate::system::film::cast;

/// PipeWire answers at once. One that does not is broken.
const LONGEST_ANSWER: Duration = Duration::from_secs(1);

/// The connection. Its loop belongs to this thread all the time, also between
/// two turns. PipeWire has a thread of its own for pictures, and while nobody
/// has the loop, it calls the listeners from there.
struct Service {
    // Dropped in this order: the connection goes before its loop.
    core: CoreRc,
    main_loop: MainLoopRc,
}

impl Service {
    fn new() -> Result<Self> {
        pipewire::init();
        let main_loop = MainLoopRc::new(None)?;
        let core = ContextRc::new(&main_loop, None)?.connect_rc(None)?;
        // SAFETY: left in `drop`, on the same thread: a `Service` can't be sent.
        unsafe { main_loop.loop_().enter() };
        Ok(Self { core, main_loop })
    }

    fn turn(&self, longest: Duration) {
        // SAFETY: the loop was entered in `new`.
        unsafe {
            self.main_loop
                .loop_()
                .iterate_unguarded(Timeout::Finite(longest))
        };
    }

    /// Waits until PipeWire has answered all that was asked so far.
    fn settle(&self) -> Result<()> {
        let (all, asked) = (Rc::new(Cell::new(false)), self.core.sync(0)?);
        let _all = self
            .core
            .add_listener_local()
            .done({
                let all = all.clone();
                move |_, answered| all.set(all.get() || answered == asked)
            })
            .register();
        let end = Instant::now() + LONGEST_ANSWER;
        while !all.get() {
            ensure!(Instant::now() < end, "PipeWire does not answer");
            self.turn(LOOK_AGAIN);
        }
        Ok(())
    }

    fn cameras(&self) -> Result<Vec<Camera>> {
        let found = Rc::new(RefCell::new(Vec::new()));
        let registry = self.core.get_registry_rc()?;
        let _found = registry
            .add_listener_local()
            .global({
                let (found, registry) = (found.clone(), registry.clone());
                move |global| {
                    let Some(props) = global.props.filter(|_| global.type_ == ObjectType::Node)
                    else {
                        return;
                    };
                    // Sway shares screens as a source too, but without a role.
                    let is_camera = props.get(*keys::MEDIA_CLASS) == Some("Video/Source")
                        && props.get(*keys::MEDIA_ROLE) == Some("Camera");
                    // Those of the kernel are in its own list.
                    let path = props.get(*keys::OBJECT_PATH).unwrap_or_default();
                    if !is_camera || path.starts_with("v4l2:") {
                        return;
                    }
                    if let Some(node) = props.get(*keys::NODE_NAME)
                        && let Ok(proxy) = registry.bind(global)
                    {
                        let name = props.get(*keys::NODE_DESCRIPTION).unwrap_or(node);
                        found.borrow_mut().push(Camera {
                            name: tidy(name),
                            node: node.to_owned(),
                            proxy,
                        });
                    }
                }
            })
            .register();
        self.settle()?;
        Ok(found.take())
    }

    /// The sizes of a camera, each with the speed that is nearest to the wanted one.
    fn modes(&self, camera: &Camera) -> Result<Vec<Mode>> {
        let modes = Rc::new(RefCell::new(Vec::new()));
        let _modes = camera
            .proxy
            .add_listener_local()
            .param({
                let modes = modes.clone();
                move |_, _, _, _, format| {
                    modes
                        .borrow_mut()
                        .extend(format.into_iter().flat_map(modes_of));
                }
            })
            .register();
        let formats = Some(ParamType::EnumFormat);
        camera.proxy.enum_params(0, formats, 0, u32::MAX);
        self.settle()?;
        Ok(modes.take())
    }
}

struct Camera {
    name: String,
    /// What PipeWire calls it itself.
    node: String,
    proxy: Node,
}

/// The sizes in one format of a camera, if its pixels can be read.
fn modes_of(format: &Pod) -> Vec<Mode> {
    let read = PodDeserializer::deserialize_any_from(format.as_bytes());
    let Ok((_, Value::Object(format))) = read else {
        return Vec::new();
    };
    let value = |key: FormatProperties| {
        let mut all = format.properties.iter();
        all.find(|property| property.key == key.as_raw())
            .map(|property| &property.value)
    };
    let is_readable = match value(FormatProperties::VideoFormat) {
        Some(Value::Id(id)) => pixels(VideoFormat::from_raw(id.0)).is_some(),
        Some(Value::Choice(ChoiceValue::Id(Choice(_, ids)))) => offered(ids, |_, _, _| Vec::new())
            .iter()
            .any(|id| pixels(VideoFormat::from_raw(id.0)).is_some()),
        _ => false,
    };
    if !is_readable {
        return Vec::new();
    }
    let sizes = match value(FormatProperties::VideoSize) {
        Some(Value::Rectangle(size)) => vec![*size],
        Some(Value::Choice(ChoiceValue::Rectangle(Choice(_, sizes)))) => {
            offered(sizes, |least, most, step| {
                let size = |(width, height)| Rectangle { width, height };
                let fits = |size: &Rectangle| {
                    (least.width..=most.width).contains(&size.width)
                        && (least.height..=most.height).contains(&size.height)
                        && step.is_none_or(|step| {
                            size.width.is_multiple_of(step.width.max(1))
                                && size.height.is_multiple_of(step.height.max(1))
                        })
                };
                USUAL
                    .into_iter()
                    .map(size)
                    .chain([most])
                    .filter(fits)
                    .collect()
            })
        }
        _ => Vec::new(),
    };
    let wanted = f64::from(WANTED_RATE);
    let rate = |rate: &Fraction| f64::from(rate.num) / f64::from(rate.denom.max(1));
    let rates = match value(FormatProperties::VideoFramerate) {
        Some(Value::Fraction(rate)) => vec![*rate],
        Some(Value::Choice(ChoiceValue::Fraction(Choice(_, rates)))) => {
            offered(rates, |least, most, _| {
                let num = wanted.clamp(rate(&least), rate(&most).max(rate(&least))) as u32;
                vec![Fraction { num, denom: 1 }]
            })
        }
        _ => Vec::new(),
    };
    let nearest = rates
        .iter()
        .map(rate)
        // A speed of 0 means that it changes.
        .filter(|rate| *rate > 0.)
        .min_by(|a, b| (a - wanted).abs().total_cmp(&(b - wanted).abs()));
    let mode = |size: Rectangle| Mode {
        width: size.width,
        height: size.height,
        rate: nearest.unwrap_or(wanted),
    };
    sizes.into_iter().map(mode).collect()
}

/// All values of a choice. `between` chooses some from a range, which can have steps.
fn offered<T: CanonicalFixedSizedPod + Copy>(
    choice: &ChoiceEnum<T>,
    between: impl FnOnce(T, T, Option<T>) -> Vec<T>,
) -> Vec<T> {
    match choice {
        ChoiceEnum::None(only) => vec![*only],
        ChoiceEnum::Range { min, max, .. } => between(*min, *max, None),
        ChoiceEnum::Step { min, max, step, .. } => between(*min, *max, Some(*step)),
        ChoiceEnum::Enum { alternatives, .. } => alternatives.clone(),
        ChoiceEnum::Flags { flags, .. } => flags.clone(),
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: entered in `new`, and all streams are gone by now.
        unsafe { self.main_loop.loop_().leave() };
    }
}

/// Each camera by its name and by what PipeWire calls it itself.
pub fn cameras() -> Result<Vec<(String, String)>> {
    let service = Service::new()?;
    let cameras = service.cameras()?.into_iter();
    Ok(cameras.map(|camera| (camera.name, camera.node)).collect())
}

/// What the stream told since the last look.
#[derive(Default)]
struct Heard {
    format: VideoInfoRaw,
    /// The newest picture and the bytes of its rows. Taken over from PipeWire at
    /// once, because it can come in several pieces.
    picture: Vec<u8>,
    stride: usize,
    is_new: bool,
    ended: Option<String>,
}

pub fn read(
    name: &str,
    best: &dyn Fn(&[Mode]) -> usize,
    stop: &AtomicBool,
    each: &mut dyn FnMut(&Shot) -> bool,
) -> Result<()> {
    let service = Service::new()?;
    let mut cameras = service.cameras()?.into_iter();
    let camera = cameras.find(|camera| camera.name == name);
    let camera = camera.context("the camera is gone")?;
    let modes = service.modes(&camera)?;
    let chosen = modes.get(best(&modes));
    let mode = chosen.context("Sharecrab can't read the pictures of this camera")?;

    let kind = properties! {
        *keys::MEDIA_TYPE => "Video",
        *keys::MEDIA_CATEGORY => "Capture",
        *keys::MEDIA_ROLE => "Camera",
        "target.object" => camera.node.as_str(),
    };
    let stream = StreamRc::new(service.core.clone(), "sharecrab-camera", kind)?;
    let heard = Rc::new(RefCell::new(Heard::default()));
    let _heard = stream
        .add_local_listener_with_user_data(heard.clone())
        .state_changed(|_, heard, _, state| {
            if let StreamState::Error(error) = state {
                heard.borrow_mut().ended = Some(format!("PipeWire says: {error}"));
            }
        })
        .param_changed(|_, heard, id, param| {
            if id == ParamType::Format.as_raw()
                && let Some(param) = param
            {
                // One that can't be read leaves a size of nothing, so no picture is made.
                let _ = heard.borrow_mut().format.parse(param);
            }
        })
        .process(|stream, heard| take(stream, &mut heard.borrow_mut()))
        .register()?;
    // The stream itself only pauses then, as it does for a short break.
    let _gone = camera
        .proxy
        .upcast_ref()
        .add_listener_local()
        .removed({
            let heard = heard.clone();
            move || heard.borrow_mut().ended = Some("the camera is gone".into())
        })
        .register();
    let format = wanted_format(mode)?;
    let mut wanted = [Pod::from_bytes(&format).context("no picture format")?];
    let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS;
    stream.connect(Direction::Input, None, flags, &mut wanted)?;

    let mut watch = Watch::new(stop);
    while watch.goes_on()? {
        service.turn(LOOK_AGAIN);
        let mut heard = heard.borrow_mut();
        if let Some(why) = heard.ended.take() {
            return Err(anyhow!("{why}"));
        }
        if std::mem::take(&mut heard.is_new) {
            let size = heard.format.size();
            let shot = pixels(heard.format.format()).and_then(|pixels| {
                Shot::new(
                    &heard.picture,
                    heard.stride,
                    (size.width, size.height),
                    pixels,
                    colours(&heard.format),
                )
            });
            watch.heard(shot.is_some_and(|shot| each(&shot)));
        }
    }
    Ok(())
}

fn pixels(format: VideoFormat) -> Option<Pixels> {
    Some(match format {
        VideoFormat::YUY2 => Pixels::Yuyv,
        VideoFormat::UYVY => Pixels::Uyvy,
        VideoFormat::NV12 => Pixels::Nv12,
        VideoFormat::I420 => Pixels::I420,
        VideoFormat::BGRx | VideoFormat::BGRA => Pixels::Bgrx,
        VideoFormat::RGBx | VideoFormat::RGBA => Pixels::Rgbx,
        VideoFormat::BGR => Pixels::Bgr,
        VideoFormat::RGB => Pixels::Rgb,
        _ => return None,
    })
}

fn colours(format: &VideoInfoRaw) -> Colours {
    Colours {
        matrix: match format.color_matrix() {
            spa_sys::SPA_VIDEO_COLOR_MATRIX_BT709 => Colours::BT_709,
            spa_sys::SPA_VIDEO_COLOR_MATRIX_BT2020 => Colours::BT_2020,
            _ => Colours::BT_601,
        },
        full: format.color_range() == spa_sys::SPA_VIDEO_COLOR_RANGE_0_255,
    }
}

/// Copies the newest picture. The ones before it are left out.
fn take(stream: &Stream, heard: &mut Heard) {
    let mut newest = None;
    while let Some(buffer) = stream.dequeue_buffer() {
        newest = Some(buffer);
    }
    let Some(mut newest) = newest else { return };
    let is_damaged = |piece: &Data| piece.chunk().flags().contains(ChunkFlags::CORRUPTED);
    if newest.datas_mut().iter().any(is_damaged) {
        return;
    }
    heard.picture.clear();
    for (number, piece) in newest.datas_mut().iter_mut().enumerate() {
        let chunk = piece.chunk();
        let (from, length) = (chunk.offset() as usize, chunk.size() as usize);
        if number == 0 {
            heard.stride = usize::try_from(chunk.stride()).unwrap_or(0);
        }
        let bytes = piece.data().and_then(|all| all.get(from..from + length));
        // A piece that is missing makes the picture too short, and it is left out.
        heard.picture.extend_from_slice(bytes.unwrap_or_default());
    }
    heard.is_new = true;
}

/// Any format that `pixels` knows, in this size.
fn wanted_format(mode: &Mode) -> Result<Vec<u8>> {
    let rate = |num| Fraction { num, denom: 1 };
    cast::bytes(pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::YUY2,
            VideoFormat::YUY2,
            VideoFormat::UYVY,
            VideoFormat::NV12,
            VideoFormat::I420,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
            VideoFormat::BGR,
            VideoFormat::RGB
        ),
        pod::property!(
            FormatProperties::VideoSize,
            Rectangle,
            Rectangle {
                width: mode.width,
                height: mode.height
            }
        ),
        pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            rate(WANTED_RATE),
            rate(0),
            rate(240)
        ),
    ))
}
