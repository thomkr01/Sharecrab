//! The portal's screen sharing: the question, and one picture from each shared
//! screen. The desktop asks once and remembers the answer. What the shared
//! screens send is read in `film::cast`.

use std::{
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, bail, ensure};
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
use futures_lite::future::{self, block_on};

use super::{film, portal};
use crate::{NoPicture, Picture, Screen};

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
pub fn picture(screens: &[Screen], pointer: bool) -> Result<Vec<Picture>> {
    let pointer = film::Pointer {
        drawn: pointer,
        told: false,
    };
    let films = film::cast::films(screens, pointer, &AtomicBool::new(false))?;
    let picture = |(screen, film): (&Screen, film::cast::Cast)| {
        Ok(Picture {
            screen: screen.clone(),
            image: film.picture()?,
        })
    };
    screens.iter().zip(films).map(picture).collect()
}

/// The picture of the screen that has the pointer, with it if `pointer`. `None` if the desktop does
/// not tell where it is.
pub fn pointed(screens: &[Screen], pointer: bool) -> Result<Option<Picture>> {
    let modes = async {
        let connection = zbus::Connection::session().await?;
        let portal = Screencast::with_connection(connection).await?;
        portal.available_cursor_modes().await
    };
    let modes: Result<_, Error> = block_on(modes);
    if !modes?.contains(CursorMode::METADATA) {
        return Ok(None);
    }
    film::cast::pointed(screens, pointer)
}

/// Asks for all screens, with the answer from last time if the screens are the
/// same. The sharing ends when the connection is dropped, and that has to be
/// after the pictures, so it comes along.
///
/// Nobody is asked any more once it is `called_off`: set that before `take_back`.
pub fn share(
    screens: &[Screen],
    pointer: CursorMode,
    called_off: &AtomicBool,
) -> Result<(Vec<Stream>, Shared)> {
    // One question at a time: who comes second uses the answer to the first.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (question, taken_back) = async_channel::bounded::<()>(1);
    {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        ensure!(!called_off.load(Ordering::SeqCst), NoPicture::Refused);
        open.push(question);
    }
    let answer = async {
        let connection = portal::connect().await?;
        portal::unless_gone(&connection, ask(&connection, screens, pointer)).await
    };
    let taken_back = async move {
        // Nothing is ever sent: it ends when the other side is dropped.
        let _ = taken_back.recv().await;
        bail!(NoPicture::Refused)
    };
    let answer = block_on(future::or(answer, taken_back));
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.retain(|open| !open.is_closed());
    answer
}

/// The questions that the person has not answered yet.
static OPEN: Mutex<Vec<async_channel::Sender<()>>> = Mutex::new(Vec::new());

/// Takes back the questions that are open now, as if the person had said no. The desktop closes one
/// when its connection ends.
pub fn take_back() {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
}

async fn ask(
    connection: &zbus::Connection,
    screens: &[Screen],
    pointer: CursorMode,
) -> Result<(Vec<Stream>, Shared)> {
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
        .set_cursor_mode(pointer)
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

pub struct Shared {
    pub remote: OwnedFd,
    _connection: zbus::Connection,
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
