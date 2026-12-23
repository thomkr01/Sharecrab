//! Pictures through the portal's screen sharing: one picture from each shared
//! screen, then it ends. The desktop asks once and remembers the answer.

use std::{
    cell::RefCell,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use ashpd::{
    Error,
    desktop::{
        CreateSessionOptions, PersistMode, ResponseError,
        screencast::{
            CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
            StartCastOptions, Stream,
        },
    },
    zbus,
};
use futures_lite::future::block_on;
use image::RgbaImage;
use pipewire::{
    context::ContextRc,
    keys,
    main_loop::MainLoopRc,
    properties::properties,
    spa::{
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, Pod, Value, serialize::PodSerializer},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};

use super::{
    pixels::{self, Order},
    portal,
};
use crate::{NoPicture, Picture, Screen};

/// A shared screen sends its first picture at once.
const LONGEST_WAIT: Duration = Duration::from_secs(3);

/// Whether the desktop can share all screens together.
pub fn can() -> bool {
    let sources = async {
        let connection = zbus::Connection::session().await?;
        let portal = Screencast::with_connection(connection).await?;
        portal.available_source_types().await
    };
    // No portal says whether it can share several screens at once. The ones of
    // GNOME and KDE can, and they are known by the offer to make up a screen.
    // The one of Sway shares one screen, which the person chooses each time.
    let sources: Result<_, Error> = block_on(sources);
    sources.is_ok_and(|sources| sources.contains(SourceType::VIRTUAL))
}

/// Can wait for the person, the first time and after a change of the screens.
pub fn picture(screens: &[Screen]) -> Result<Vec<Picture>> {
    let (shared, desktop) = block_on(share(screens))?;
    let images = first_pictures(desktop, &shared)?;
    let of_screen = |(stream, image): (&Stream, RgbaImage)| {
        let place = |screen: &&Screen| stream.position() == Some((screen.place.x, screen.place.y));
        let screen = screens
            .iter()
            .find(place)
            .context("the desktop shared an unknown screen")?;
        Ok(Picture {
            screen: screen.clone(),
            image,
        })
    };
    shared.iter().zip(images).map(of_screen).collect()
}

/// Asks for all screens, with the answer from last time if the screens are the
/// same. The sharing ends when the connection is dropped, and that has to be
/// after the pictures, so it comes along.
async fn share(screens: &[Screen]) -> Result<(Vec<Stream>, Shared)> {
    let connection = portal::connect().await?;
    portal::unless_gone(&connection, ask(&connection, screens)).await
}

async fn ask(connection: &zbus::Connection, screens: &[Screen]) -> Result<(Vec<Stream>, Shared)> {
    // The desktop lists the screens in any order.
    let mut names: Vec<_> = screens.iter().map(|screen| screen.name.as_str()).collect();
    names.sort_unstable();
    let portal = Screencast::with_connection(connection.clone()).await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let file = answer_file(&names.join(" ")).context("there is no home folder")?;
    let answer = std::fs::read_to_string(&file).ok();
    let wanted = SelectSourcesOptions::default()
        .set_sources(SourceType::MONITOR)
        .set_multiple(true)
        .set_cursor_mode(CursorMode::HIDDEN)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(answer.as_deref());
    portal.select_sources(&session, wanted).await?.response()?;
    let shared = portal
        .start(&session, None, StartCastOptions::default())
        .await?
        .response();
    let shared = match shared {
        Err(Error::Response(ResponseError::Cancelled)) => bail!(NoPicture::Refused),
        shared => shared?,
    };
    // Not kept, so the person can choose again.
    if shared.streams().len() < screens.len() {
        bail!(NoPicture::SomeScreens);
    }
    // Each answer can be used once and brings the next one.
    if let Some(answer) = shared.restore_token()
        && let Err(error) = remember(&file, answer)
    {
        log::warn!(
            "the desktop will ask again, {} cannot be written: {error}",
            file.display()
        );
    }
    let options = OpenPipeWireRemoteOptions::default();
    let remote = portal.open_pipe_wire_remote(&session, options).await?;
    Ok((
        shared.streams().to_vec(),
        Shared {
            remote,
            _connection: connection.clone(),
        },
    ))
}

struct Shared {
    remote: OwnedFd,
    _connection: zbus::Connection,
}

/// Waits for one picture from each stream.
fn first_pictures(shared: Shared, streams: &[Stream]) -> Result<Vec<RgbaImage>> {
    type Images = RefCell<Vec<Option<Result<RgbaImage>>>>;
    let images: Rc<Images> = Rc::new(RefCell::new(streams.iter().map(|_| None).collect()));

    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(shared.remote, None)?;
    let mut listening = Vec::new();
    for (index, stream) in streams.iter().enumerate() {
        let kind = properties! {
            *keys::MEDIA_TYPE => "Video",
            *keys::MEDIA_CATEGORY => "Capture",
            *keys::MEDIA_ROLE => "Screen",
        };
        let source = StreamRc::new(core.clone(), "sharecrab-picture", kind)?;
        let done = {
            let (images, main_loop) = (images.clone(), main_loop.clone());
            Rc::new(move |image| {
                let mut images = images.borrow_mut();
                images[index].get_or_insert(image);
                if images.iter().all(Option::is_some) {
                    main_loop.quit();
                }
            })
        };
        let listener = source
            .add_local_listener_with_user_data(VideoInfoRaw::default())
            .state_changed({
                let done = done.clone();
                move |_, _, _, state| {
                    if let StreamState::Error(error) = state {
                        done(Err(anyhow::anyhow!("the shared screen failed: {error}")));
                    }
                }
            })
            .param_changed(|_, format, id, param| {
                if id == ParamType::Format.as_raw()
                    && let Some(param) = param
                {
                    let _ = format.parse(param);
                }
            })
            .process(move |stream, format| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let chunk = data.chunk();
                let (offset, size, stride) = (chunk.offset(), chunk.size(), chunk.stride());
                // Buffers that only tell where the mouse is are empty.
                if size > 0
                    && let Some(bytes) = data.data()
                {
                    let bytes = bytes.get(offset as usize..).unwrap_or_default();
                    done(image_of(bytes, stride, format).context("the shared picture is damaged"));
                }
            })
            .register()?;
        let wanted = wanted_format()?;
        let mut wanted = [Pod::from_bytes(&wanted).context("no picture format")?];
        let flags = StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS;
        source.connect(
            Direction::Input,
            Some(stream.pipe_wire_node_id()),
            flags,
            &mut wanted,
        )?;
        // The listener has to go before its stream, and a tuple is dropped in order.
        listening.push((listener, source));
    }
    let too_long = main_loop.loop_().add_timer({
        let main_loop = main_loop.clone();
        move |_| main_loop.quit()
    });
    too_long
        .update_timer(Some(LONGEST_WAIT), None)
        .into_result()?;
    main_loop.run();
    drop(listening);

    let images = std::mem::take(&mut *images.borrow_mut());
    let missing = "the shared screen sent no picture";
    images
        .into_iter()
        .map(|image| image.context(missing)?)
        .collect()
}

/// Four bytes for a pixel, in the order that the desktops use themselves.
fn wanted_format() -> Result<Vec<u8>> {
    let format = pod::object!(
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
    );
    let bytes = std::io::Cursor::new(Vec::new());
    Ok(PodSerializer::serialize(bytes, &Value::Object(format))?
        .0
        .into_inner())
}

fn image_of(bytes: &[u8], stride: i32, format: &VideoInfoRaw) -> Option<RgbaImage> {
    let order = match format.format() {
        VideoFormat::BGRx | VideoFormat::BGRA => Order::BLUE_FIRST,
        _ => Order::RED_FIRST,
    };
    let size = (format.size().width, format.size().height);
    pixels::picture(bytes, usize::try_from(stride).ok()?, size, order)
}

/// Keeps the answer for these screens. Each set of screens has its own file, so
/// a laptop that comes back to its desk is not asked again.
fn answer_file(names: &str) -> Option<PathBuf> {
    let set = |name| {
        std::env::var_os(name)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
    };
    let state = set("XDG_STATE_HOME").or_else(|| Some(set("HOME")?.join(".local/state")))?;
    Some(state.join("sharecrab/screens").join(names))
}

fn remember(file: &Path, answer: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(file.parent().unwrap_or(file))?;
    std::fs::write(file, answer)
}
