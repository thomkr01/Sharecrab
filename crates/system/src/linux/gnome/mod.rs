//! What GNOME Shell tells. It has no way of its own for this, so a small extension runs inside it once
//! the person has switched that on. It is a part of the program, and is written into the person's own
//! folder of extensions.

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Mutex, Once, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use async_io::Timer;
use futures_lite::{FutureExt, StreamExt, future::block_on};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zbus::{
    Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant, connection,
    message,
    wire::{DynamicType, Type},
};

use super::{
    Session, cast, desktop, install, session,
    told::{LONGEST_WAIT, Window},
};
use crate::{Place, Seen};

const NAME: &str = "sharecrab@thomkr01.github.io";
const FILES: [(&str, &str); 2] = [
    ("extension.js", include_str!("extension.js")),
    ("metadata.json", include_str!("metadata.json")),
];
/// Beside the files: the path of the program that the extension answers.
const PROGRAM: &str = "program";
/// Beside the files: the person switched it on, and GNOME finds it only at the next sign-in.
const WAITS: &str = "waits";

const SHELL: &str = "org.gnome.Shell";
/// The first GNOME that loads extensions in this form.
const OLDEST: u32 = 45;
/// GNOME starts the extension in this time.
const SOON: Duration = Duration::from_secs(1);
/// Right after the sign-in, GNOME can be too busy to answer. It is asked again after this time.
const AGAIN: Duration = Duration::from_secs(5);
/// But for the start of the extension only this often.
const TRIES: u32 = 12;

/// What became of the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// GNOME finds a new extension only when the person signs in.
    AfterSignIn,
    /// The person keeps all extensions off in GNOME.
    NoneAllowed,
    /// This GNOME does not run it, for example because it is newer.
    DoesNotFit,
}

/// Whether this is a GNOME that can have the extension.
pub fn can() -> bool {
    static VERSION: Mutex<(Option<u32>, Option<Instant>)> = Mutex::new((None, None));
    if session() != Some(Session::Wayland) || !is_here() {
        return false;
    }
    let mut known = VERSION.lock().unwrap_or_else(PoisonError::into_inner);
    let (version_known, asked) = *known;
    if version_known.is_none() && asked.is_none_or(|asked| asked.elapsed() >= AGAIN) {
        let answer = block_on(version());
        *known = (
            answer
                .inspect_err(|error| log::warn!("GNOME does not tell its version: {error:#}"))
                .ok(),
            Some(Instant::now()),
        );
    }
    known.0.is_some_and(|version| version >= OLDEST)
}

pub(super) fn is_here() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    desktop.split(':').any(|name| name == "GNOME")
}

pub fn state() -> State {
    if !folder().is_ok_and(|folder| folder.exists()) {
        return State::Off;
    }
    let Some(known) = known() else {
        // The person switched it on, and GNOME has not answered yet.
        return State::On;
    };
    match known.state {
        _ if !known.allowed => State::NoneAllowed,
        None => State::AfterSignIn,
        Some(RUNS) => State::On,
        Some(FAILED | TOO_OLD) => State::DoesNotFit,
        Some(_) => State::Off,
    }
}

/// Whether the extension answers this program now. It is off while the screen is locked.
pub(super) fn is_on() -> bool {
    can() && known().is_some_and(|known| known.state == Some(RUNS) && known.ours)
}

/// Whether GNOME puts each new window in the middle of what its bar leaves free. It is a choice of the
/// person, and new versions of GNOME begin with it.
pub fn centres() -> bool {
    let asked = ["get", "org.gnome.mutter", "center-new-windows"];
    let told = is_here().then(|| std::process::Command::new("gsettings").args(asked).output());
    told.is_some_and(|told| told.is_ok_and(|told| told.stdout.trim_ascii() == b"true"))
}

/// Switches the extension on or off. Off, its files are gone, and GNOME only remembers the name as one
/// that is switched off.
pub fn set(on: bool) -> Result<()> {
    if !on {
        return remove();
    }
    let known = known().context("GNOME does not answer")?;
    write()?;
    if known.state.is_none() {
        return desktop::write(&folder()?.join(WAITS), b"");
    }
    block_on(enable(true))?;
    // GNOME starts it a moment later, and the switch is drawn at once.
    let end = Instant::now() + SOON;
    loop {
        renew();
        if state() != State::Off || Instant::now() > end {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Brings the files of the extension to this version, and switches it on after the sign-in that it
/// waited for. Does nothing if the person never switched it on. It can take a minute, until GNOME answers.
pub fn settle() -> Result<()> {
    let folder = folder()?;
    if !folder.exists() {
        return Ok(());
    }
    if session() != Some(Session::Wayland) || !is_here() {
        return Ok(());
    }
    let mut tries = 0;
    let known = loop {
        if can()
            && let Some(known) = known()
        {
            break known.state;
        }
        // (The thread that listens asks again.)
        tries += 1;
        ensure!(tries < TRIES, "GNOME does not answer, or is too old");
        std::thread::sleep(AGAIN);
    };
    let moved = write()?;
    let waits = folder.join(WAITS);
    if waits.exists() && known.is_some() {
        block_on(enable(true))?;
        fs::remove_file(waits)?;
    } else if moved && known == Some(RUNS) {
        // It reads the path of the program when it is switched on.
        block_on(enable(false))?;
        block_on(enable(true))?;
    }
    Ok(())
}

/// Takes the extension away.
pub(super) fn remove() -> Result<()> {
    let folder = folder()?;
    if !folder.exists() {
        return Ok(());
    }
    if can()
        && known().is_some_and(|known| known.state.is_some())
        && let Err(error) = block_on(enable(false))
    {
        // Without its files it does not start again.
        log::warn!("GNOME still runs the extension until the next sign-in: {error:#}");
    }
    install::ignore_missing(fs::remove_dir_all(folder))
}

fn folder() -> Result<PathBuf> {
    let data = dirs::data_dir().context("this person has no data folder")?;
    Ok(data.join("gnome-shell/extensions").join(NAME))
}

/// Writes what is missing or from another version. Tells whether the program has another path now.
fn write() -> Result<bool> {
    let folder = folder()?;
    let differs = |name: &str, wanted: &str| {
        fs::read_to_string(folder.join(name)).map_or(true, |now| now != wanted)
    };
    for (name, text) in FILES {
        if differs(name, text) {
            desktop::write(&folder.join(name), text.as_bytes())?;
        }
    }
    let program = own_path()?;
    let moved = differs(PROGRAM, &program);
    if moved {
        desktop::write(&folder.join(PROGRAM), program.as_bytes())?;
    }
    Ok(moved)
}

fn own_path() -> Result<String> {
    let program = std::env::current_exe()?;
    let program = program
        .to_str()
        .context("the path of the program is not text")?;
    // The system adds this once an update has put another file there.
    let program = program.strip_suffix(" (deleted)").unwrap_or(program);
    Ok(program.to_owned())
}

/// The numbers that GNOME has for the state of an extension.
const RUNS: u32 = 1;
const FAILED: u32 = 3;
const TOO_OLD: u32 = 4;

/// What GNOME says about the extension.
#[derive(Clone, Copy)]
struct Known {
    /// `None`: GNOME has not found it yet.
    state: Option<u32>,
    allowed: bool,
    /// It answers this copy of Sharecrab, and not another one.
    ours: bool,
}

/// It is asked in each frame of a window, so a thread listens for the changes. `None`: GNOME has not
/// answered yet.
fn known() -> Option<Known> {
    static LISTENS: Once = Once::new();
    LISTENS.call_once(|| {
        renew();
        let listen = || {
            while let Err(error) = block_on(listen()) {
                log::warn!("GNOME tells no changes of its extensions: {error:#}");
                std::thread::sleep(AGAIN);
            }
        };
        let listens = std::thread::Builder::new().name("gnome".into());
        if let Err(error) = listens.spawn(listen) {
            log::warn!("no thread to listen to GNOME: {error}");
        }
    });
    *KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// Asks GNOME anew. Tells whether it answered; else the last answer stays.
fn renew() -> bool {
    match block_on(ask()) {
        Ok(now) => {
            *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
            true
        }
        Err(error) => {
            log::warn!("GNOME does not tell about its extensions: {error:#}");
            false
        }
    }
}

async fn ask() -> Result<Known> {
    let about: HashMap<String, OwnedVariant> = extensions("GetExtensionInfo", &NAME).await?;
    let state = about.get("state").map(f64::try_from).transpose()?;
    Ok(Known {
        state: state.map(|state| state as u32),
        allowed: bool::try_from(property("UserExtensionsEnabled").await?)?,
        ours: fs::read_to_string(folder()?.join(PROGRAM)).ok() == Some(own_path()?),
    })
}

async fn listen() -> Result<()> {
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .sender(SHELL)
        .path("/org/gnome/Shell")
        .build()?;
    // (Its own connection: many changes at once fill its queue, and the answers to `renew` would wait
    // behind them.)
    let bus = Connection::session().await?;
    let mut said = MessageStream::for_match_rule(rule, &bus, None).await?;
    // It could have changed before this.
    renew_surely().await;
    while said.next().await.is_some() {
        renew_surely().await;
    }
    Ok(())
}

async fn renew_surely() {
    while !renew() {
        Timer::after(AGAIN).await;
    }
}

async fn enable(on: bool) -> Result<()> {
    let what = if on {
        "EnableExtension"
    } else {
        "DisableExtension"
    };
    let done: bool = extensions(what, &NAME).await?;
    ensure!(done || !on, "GNOME does not switch the extension on");
    Ok(())
}

async fn extensions<T: DeserializeOwned + Type>(
    what: &str,
    with: &(impl Serialize + DynamicType),
) -> Result<T> {
    let part = "org.gnome.Shell.Extensions";
    call("/org/gnome/Shell", part, what, with).await
}

async fn property(name: &str) -> Result<OwnedVariant> {
    let of = ("org.gnome.Shell.Extensions", name);
    let part = "org.freedesktop.DBus.Properties";
    call("/org/gnome/Shell", part, "Get", &of).await
}

/// The first number of GNOME's version.
async fn version() -> Result<u32> {
    let version = String::try_from(property("ShellVersion").await?)?;
    let first = version.split(['.', '~']).next().unwrap_or_default();
    first.parse().context("GNOME has a version of another kind")
}

async fn call<T: DeserializeOwned + Type>(
    path: &str,
    part: &str,
    what: &str,
    with: &(impl Serialize + DynamicType),
) -> Result<T> {
    let bus = bus().await?;
    let said = bus
        .call_method(Some(SHELL), path, Some(part), what, with)
        .await?;
    Ok(said.body().deserialize()?)
}

/// One connection for all short questions.
async fn bus() -> Result<&'static Connection> {
    static BUS: OnceLock<Connection> = OnceLock::new();
    if let Some(bus) = BUS.get() {
        return Ok(bus);
    }
    let new = connection::Builder::session()
        .method_timeout(LONGEST_WAIT)
        .build()
        .await?;
    Ok(BUS.get_or_init(|| new))
}

const OWN: &str = "/io/github/thomkr01/Sharecrab/Shell";
const OWN_PART: &str = "io.github.thomkr01.Sharecrab.Shell";

/// What the extension says once.
#[derive(Deserialize)]
struct Told {
    windows: Vec<Window>,
    pointer: (i32, i32),
}

fn look() -> Result<Told> {
    let said: String = block_on(call(OWN, OWN_PART, "Look", &()))?;
    Ok(serde_json::from_str(&said)?)
}

/// The windows that are shown, the front one first.
pub(super) fn windows() -> Result<Vec<Seen>> {
    let windows = look()?.windows.into_iter();
    Ok(windows
        .filter(|window| window.seen)
        .map(Seen::from)
        .collect())
}

/// Also those that are minimised or on other workspaces.
pub(super) fn all() -> Result<Vec<Seen>> {
    Ok(look()?.windows.into_iter().map(Seen::from).collect())
}

/// Where the pointer is, in the desktop's units.
pub(super) fn pointer() -> Result<(i32, i32)> {
    Ok(look()?.pointer)
}

pub(super) fn raise(id: &str) -> Result<()> {
    let found: bool = block_on(call(OWN, OWN_PART, "Raise", &id))?;
    ensure!(found, "that window is gone");
    Ok(())
}

/// Where a window is.
pub(super) struct Room {
    pub place: Place,
    /// All that its program draws, also its own shadow.
    pub drawn: Place,
}

pub(super) fn room(id: &str) -> Result<Room> {
    let window = look()?.windows.into_iter().find(|window| window.id == id);
    let window = window.context("the window is gone")?;
    let place = window.place.into();
    Ok(Room {
        place,
        drawn: window.drawn.map_or(place, Place::from),
    })
}

/// Whether the pointer is in a film.
#[derive(Clone, Copy)]
pub(super) enum Pointer {
    Hidden = 0,
    Drawn = 1,
    /// The desktop tells its place beside the pictures.
    Told = 2,
}

const FILMS: &str = "org.gnome.Mutter.ScreenCast";

/// Starts the film of this window by itself. The person is not asked: they switched the extension on.
/// GNOME shows its sign for it, and the film ends with what comes along.
pub(super) fn film(id: &str, pointer: Pointer) -> Result<(u32, cast::Shared)> {
    let number: u64 = id.parse().context("no window has this id")?;
    let start = async {
        let connection = Connection::session().await?;
        let films = async |path: &str, part: &str, what: &str, with: &[(&str, Variant<'_>)]| {
            let part = format!("{FILMS}{part}");
            let with: HashMap<_, _> = with.iter().map(|(name, value)| (*name, value)).collect();
            let said = connection
                .call_method(Some(FILMS), path, Some(part.as_str()), what, &with)
                .await?;
            anyhow::Ok(said.body().deserialize::<OwnedObjectPath>()?)
        };
        let session = films("/org/gnome/Mutter/ScreenCast", "", "CreateSession", &[]).await?;
        let wanted = [
            ("window-id", number.into()),
            ("cursor-mode", (pointer as u32).into()),
            ("is-recording", true.into()),
        ];
        let stream = films(&session, ".Session", "RecordWindow", &wanted).await?;
        let rule = MatchRule::builder()
            .msg_type(message::Type::Signal)
            .sender(FILMS)
            .path(&stream)
            .member("PipeWireStreamAdded")
            .build()?;
        let mut added = MessageStream::for_match_rule(rule, &connection, None).await?;
        let part = format!("{FILMS}.Session");
        connection
            .call_method(Some(FILMS), &session, Some(part.as_str()), "Start", &())
            .await?;
        let node: u32 = added
            .next()
            .await
            .context("GNOME ended the film")??
            .body()
            .deserialize()?;
        Ok((node, cast::Shared::of(connection)))
    };
    let late = async {
        Timer::after(LONGEST_WAIT).await;
        anyhow::bail!("GNOME starts no film of the window")
    };
    block_on(start.or(late))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// It answers nobody while it switches its extensions, as GNOME Shell does.
    static BUSY: AtomicBool = AtomicBool::new(false);

    struct Shell;

    #[zbus::interface(name = "org.gnome.Shell.Extensions")]
    impl Shell {
        async fn get_extension_info(&self, _name: &str) -> HashMap<String, OwnedVariant> {
            while BUSY.load(Ordering::SeqCst) {
                Timer::after(Duration::from_millis(1)).await;
            }
            HashMap::from([("state".into(), f64::from(RUNS).into())])
        }
    }

    #[test]
    #[ignore = "needs a bus of its own, without GNOME (dbus-run-session)"]
    fn many_changes_at_once_do_not_cut_it_off() {
        let shell = connection::Builder::session().name(SHELL);
        let shell = shell.serve_at("/org/gnome/Shell", Shell).build();
        let shell = block_on(shell).unwrap();
        std::thread::spawn(|| block_on(listen()));
        std::thread::sleep(SOON);
        BUSY.store(true, Ordering::SeqCst);
        for _ in 0..200 {
            let part = "org.gnome.Shell.Extensions";
            let what = "ExtensionStatusChanged";
            let told = shell.emit_signal(None::<&str>, "/org/gnome/Shell", part, what, &NAME);
            block_on(told).unwrap();
        }
        BUSY.store(false, Ordering::SeqCst);
        std::thread::sleep(SOON);
        let part = "org.gnome.Shell.Extensions";
        let answer = call::<HashMap<String, OwnedVariant>>;
        let answer = answer("/org/gnome/Shell", part, "GetExtensionInfo", &NAME);
        assert!(block_on(answer).is_ok());
    }
}
