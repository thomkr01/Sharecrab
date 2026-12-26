//! The portal's screen sharing: the question, and one picture from each shared
//! screen. The desktop asks once and remembers the answer. What the shared
//! screens send is read in `film::cast`.

use std::{
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use ashpd::{
    Error,
    desktop::{
        CreateSessionOptions, PersistMode, ResponseError,
        screencast::{
            CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType,
            StartCastOptions, Stream, Streams,
        },
    },
    zbus,
};
use futures_lite::future::{self, block_on};

use super::{film, portal};
use crate::{NoPicture, Picture, Screen};

/// Whether the desktop can share all screens together.
pub fn can() -> bool {
    offers().screens
}

/// Whether the person can choose a window that is shared by itself.
pub fn can_choose() -> bool {
    offers().windows
}

#[derive(Clone, Copy, Default)]
struct Offers {
    screens: bool,
    windows: bool,
}

/// Each capture asks for it, so the answer is kept: then a portal that hangs later is noticed, and told,
/// where the pictures are asked for.
fn offers() -> Offers {
    static ANSWER: OnceLock<Offers> = OnceLock::new();
    if let Some(offers) = ANSWER.get() {
        return *offers;
    }
    let offers = async {
        let connection = zbus::Connection::session().await?;
        let portal = Screencast::with_connection(connection).await?;
        let sources = portal.available_source_types().await?;
        Ok::<_, Error>(Offers {
            // No portal says whether it can share several screens at once. The ones of
            // GNOME and KDE can, and they are known by the offer to make up a screen.
            // The one of Sway shares one screen, which the person chooses each time.
            screens: sources.contains(SourceType::VIRTUAL),
            windows: sources.contains(SourceType::WINDOW),
        })
    };
    let offers = block_on(portal::soon(offers)).unwrap_or_default();
    if offers.screens || offers.windows {
        let _ = ANSWER.set(offers);
    }
    offers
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
        Ok::<_, Error>(portal.available_cursor_modes().await?)
    };
    let modes = block_on(portal::soon(modes));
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
    asking(called_off, async |connection| {
        ask(connection, screens, pointer).await
    })
}

/// Lets the person choose one window in the desktop's own list, and gives its stream. The answer is not
/// kept, as the next one is often about another window. It is taken back as in [`share`].
pub fn choose(pointer: CursorMode, called_off: &AtomicBool) -> Result<(u32, Shared)> {
    asking(called_off, async |connection| {
        let wanted = SelectSourcesOptions::default()
            .set_sources(SourceType::WINDOW)
            .set_multiple(false)
            .set_cursor_mode(pointer)
            .set_persist_mode(PersistMode::DoNot);
        let (streams, shared) = start(connection, wanted).await?;
        let stream = streams.streams().first().context("no window is shared")?;
        Ok((stream.pipe_wire_node_id(), shared))
    })
}

fn asking<T>(
    called_off: &AtomicBool,
    ask: impl AsyncFnOnce(&zbus::Connection) -> Result<T>,
) -> Result<T> {
    // One question at a time: who comes second uses the answer to the first.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = loop {
        match ONE.try_lock() {
            Ok(one) => break one,
            Err(TryLockError::Poisoned(one)) => break one.into_inner(),
            // (The other question can stay open for long.)
            Err(TryLockError::WouldBlock) => {
                ensure!(!called_off.load(Ordering::SeqCst), NoPicture::Refused);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let (question, taken_back) = async_channel::bounded::<()>(1);
    {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        ensure!(!called_off.load(Ordering::SeqCst), NoPicture::Refused);
        open.push((of(called_off), question));
    }
    // Nothing is ever sent: it ends when the other side is dropped.
    let taken_back = async || {
        let _ = taken_back.recv().await;
    };
    let answer = block_on(async {
        let given_up = async {
            taken_back().await;
            bail!(NoPicture::Refused)
        };
        let connection = future::or(portal::soon(portal::connect()), given_up).await?;
        let answer = async {
            let answer = portal::unless_gone(&connection, ask(&connection)).await;
            Some(answer)
        };
        let closing = async {
            taken_back().await;
            None
        };
        // (Nothing more is asked after this.)
        if let Some(answer) = future::or(answer, closing).await {
            return answer;
        }
        portal::close_questions(&connection).await;
        bail!(NoPicture::Refused)
    });
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.retain(|(_, open)| !open.is_closed());
    answer
}

/// The questions that the person has not answered yet, and whose they are.
static OPEN: Mutex<Vec<(usize, async_channel::Sender<()>)>> = Mutex::new(Vec::new());

/// Whose question it is: each asks with a `called_off` of its own, which stays where it is meanwhile.
fn of(called_off: &AtomicBool) -> usize {
    std::ptr::from_ref(called_off).addr()
}

/// Takes back the question that was asked with this `called_off`, as if the person had said no.
pub fn take_back(called_off: &AtomicBool) {
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.retain(|(whose, _)| *whose != of(called_off));
}

async fn ask(
    connection: &zbus::Connection,
    screens: &[Screen],
    pointer: CursorMode,
) -> Result<(Vec<Stream>, Shared)> {
    // The desktop lists the screens in any order.
    let mut names: Vec<_> = screens.iter().map(|screen| screen.name.as_str()).collect();
    names.sort_unstable();
    let file = answer_file(&names.join(" ")).context("there is no home folder")?;
    let answer = std::fs::read_to_string(&file).ok();
    let wanted = SelectSourcesOptions::default()
        .set_sources(SourceType::MONITOR)
        .set_multiple(true)
        .set_cursor_mode(pointer)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(answer.as_deref());
    let (streams, shared) = start(connection, wanted).await?;
    // Not kept, so the person can choose again.
    if streams.streams().len() < screens.len() {
        bail!(NoPicture::SomeScreens);
    }
    // Each answer can be used once and brings the next one.
    if let Some(answer) = streams.restore_token()
        && let Err(error) = remember(&file, answer)
    {
        log::warn!(
            "the desktop will ask again, {} cannot be written: {error}",
            file.display()
        );
    }
    Ok((streams.streams().to_vec(), shared))
}

async fn start(
    connection: &zbus::Connection,
    wanted: SelectSourcesOptions,
) -> Result<(Streams, Shared)> {
    let (portal, session) = portal::soon(async {
        let portal = Screencast::with_connection(connection.clone()).await?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await?;
        Ok::<_, Error>((portal, session))
    })
    .await?;
    // (Some desktops ask the person here already.)
    portal.select_sources(&session, wanted).await?.response()?;
    let streams = portal
        .start(&session, None, StartCastOptions::default())
        .await?
        .response();
    let streams = match streams {
        Err(Error::Response(ResponseError::Cancelled)) => bail!(NoPicture::Refused),
        streams => streams?,
    };
    let options = OpenPipeWireRemoteOptions::default();
    let remote = portal::soon(portal.open_pipe_wire_remote(&session, options)).await?;
    Ok((
        streams,
        Shared {
            remote: Some(remote),
            _connection: connection.clone(),
        },
    ))
}

/// What shares the pictures, as long as it is kept.
pub struct Shared {
    /// Where the pictures come from. `None`: from where all programs of the person have theirs.
    pub remote: Option<OwnedFd>,
    _connection: zbus::Connection,
}

impl Shared {
    /// A sharing that ends with this connection, without the portal.
    pub fn of(connection: zbus::Connection) -> Self {
        Self {
            remote: None,
            _connection: connection,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The window chooser of a recording stays open when a film of replay ends.
    #[test]
    fn only_the_own_question_is_taken_back() {
        let (replay, recording) = (AtomicBool::new(false), AtomicBool::new(false));
        let ask = |called_off: &AtomicBool| {
            let (question, taken_back) = async_channel::bounded(1);
            OPEN.lock().unwrap().push((of(called_off), question));
            taken_back
        };
        let (first, second) = (ask(&replay), ask(&recording));
        take_back(&replay);
        assert_eq!((first.is_closed(), second.is_closed()), (true, false));
        take_back(&recording);
        assert!(second.is_closed());
    }
}
