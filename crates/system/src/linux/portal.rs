//! What the portal parts share: a connection that carries our name.

use std::{
    collections::HashMap,
    ffi::OsString,
    future::Future,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{Mutex, Once, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use ashpd::{AppID, zbus};
use futures_lite::{StreamExt, future};

/// Opens a connection and says who we are on it. That has to be its first call:
/// the portal keeps permissions under the name, and gives hotkeys to no program
/// without one.
pub async fn connect() -> Result<zbus::Connection> {
    let connection = zbus::Connection::session().await?;
    if installed() {
        let name = AppID::try_from(crate::APP_ID)?;
        // Portals before 1.19 can't be told. They take the name from the way
        // the desktop started the program, so this is no reason to stop.
        let _ = ashpd::register_host_app_with_connection(connection.clone(), name).await;
    }
    Ok(connection)
}

/// Waits for an answer that the portal gives without the person. One that hangs never gives it.
/// (The bus itself gives a program 25 seconds to start.)
pub async fn soon<T, E: Into<anyhow::Error>>(
    answer: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    in_time(Duration::from_secs(30), async { answer.await.map_err(Into::into) }).await
}

async fn in_time<T>(longest: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    let too_long = async {
        async_io::Timer::after(longest).await;
        bail!("the desktop portal does not answer")
    };
    future::or(work, too_long).await
}

/// Does `work`, but not longer than the portal lives. An answer that is still
/// open when the portal ends never comes.
pub async fn unless_gone<T>(
    connection: &zbus::Connection,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let portal = zbus::fdo::DBusProxy::new(connection).await?;
    let mut owners = portal
        .receive_name_owner_changed_with_args(&[(0, DESKTOP)])
        .await?;
    let gone = async {
        while let Some(change) = owners.next().await {
            if change.args()?.new_owner().is_none() {
                break;
            }
        }
        bail!("the desktop portal ended")
    };
    future::or(work, gone).await
}

/// When the portal, or the part of it that belongs to the desktop, last left the bus. The first call
/// starts to listen.
pub fn fell_over() -> Option<Instant> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    static LISTENS: Once = Once::new();
    LISTENS.call_once(|| {
        let listen = async {
            let connection = zbus::Connection::session().await?;
            let news = zbus::MessageStream::for_match_rule(NEWS, &connection, None);
            let mut news = news.await?;
            while let Some(message) = news.next().await {
                let message = message?;
                let body = message.body();
                let (name, _, now): (&str, &str, &str) = body.deserialize()?;
                if now.is_empty() && shares(name) {
                    *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                }
            }
            anyhow::Ok(())
        };
        let thread = std::thread::Builder::new().name("portal-ends".into());
        let listens = thread.spawn(move || {
            if let Err(error) = future::block_on(listen) {
                log::warn!("the end of the desktop portal is not noticed: {error:#}");
            }
        });
        if let Err(error) = listens {
            log::warn!("the end of the desktop portal is not noticed: {error}");
        }
    });
    *LAST.lock().unwrap_or_else(PoisonError::into_inner)
}

const NEWS: &str = "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',\
                    arg0namespace='org.freedesktop'";

/// Whether the sharing of screens ends with the program of this name. The part for GTK, which runs
/// beside the desktop's own, shares none.
fn shares(name: &str) -> bool {
    let part = name.strip_prefix("org.freedesktop.impl.portal.desktop.");
    name == DESKTOP || part.is_some_and(|part| part != "gtk")
}

pub const DESKTOP: &str = "org.freedesktop.portal.Desktop";

/// Closes what is still asked on this connection. The end of the connection closes it too, but then
/// the portal never closes the file with which it knows us. With about 1,000 of them it refuses every
/// program until the person signs in again (seen with 1.21.1).
pub async fn close_questions(connection: &zbus::Connection) {
    let close = async {
        let me = connection.unique_name().context("no name on the bus")?;
        let me = me.trim_start_matches(':').replace('.', "_");
        let ours = format!("/org/freedesktop/portal/desktop/request/{me}");
        let all = zbus::Proxy::new(connection, DESKTOP, ours.as_str(), DESKTOP).await?;
        loop {
            // (Another one can come while one is closed.)
            let list = all.introspect().await?;
            let mut open = inside(&list).peekable();
            if open.peek().is_none() {
                return anyhow::Ok(());
            }
            for question in open {
                let question = format!("{ours}/{question}");
                let request = "org.freedesktop.portal.Request";
                let question = zbus::Proxy::new(connection, DESKTOP, question, request).await?;
                // (One that is answered just now is gone.)
                let _ = question.call::<_, _, ()>("Close", &()).await;
            }
        }
    };
    // (The person is out of it all the same.)
    if let Err(error) = in_time(Duration::from_secs(1), close).await {
        log::debug!("a question of the desktop is not closed: {error}");
    }
}

/// The names of what lies directly in a place on the bus, as the place describes itself.
fn inside(description: &str) -> impl Iterator<Item = &str> {
    let names = description.split("<node name=\"").skip(1);
    names.filter_map(|rest| Some(rest.split_once('"')?.0))
}

/// Whether a program answers to `name` on the desktop's bus, or is started
/// when somebody asks for it. This starts nothing, so it is quick even where
/// such a start would hang.
pub async fn offered(name: &str) -> bool {
    let offered = async {
        let connection = zbus::Connection::session().await?;
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        if bus.name_has_owner(name.try_into()?).await? {
            return anyhow::Ok(true);
        }
        let can_start = bus.list_activatable_names().await?;
        Ok(can_start.iter().any(|other| other.as_str() == name))
    };
    offered.await.unwrap_or(false)
}

/// A program that runs already. Its number on the bus is asked first, because a call to
/// its name could start it.
pub async fn running(
    connection: &zbus::Connection,
    (name, path, interface): (&str, &str, &str),
) -> zbus::Result<zbus::Proxy<'static>> {
    let bus = zbus::fdo::DBusProxy::new(connection).await?;
    let program = bus.get_name_owner(name.try_into()?).await?;
    zbus::proxy::Builder::new(connection)
        .destination(program)
        .path(path.to_owned())
        .interface(interface.to_owned())
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

/// Whether the desktop has this part, such as `Screenshot`.
pub async fn has(part: &str) -> bool {
    let version = async {
        let connection = zbus::Connection::session().await?;
        let portal = zbus::Proxy::new(
            &connection,
            DESKTOP,
            "/org/freedesktop/portal/desktop",
            format!("org.freedesktop.portal.{part}"),
        )
        .await?;
        portal.get_property::<u32>("version").await
    };
    version.await.is_ok()
}

/// What the person once answered to the question about pictures. `None` before
/// the first answer.
pub async fn remembered(connection: &zbus::Connection) -> Option<bool> {
    const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
    let path = "/org/freedesktop/impl/portal/PermissionStore";
    let store = zbus::Proxy::new(connection, STORE, path, STORE)
        .await
        .ok()?;
    type Answers = (HashMap<String, Vec<String>>, zbus::OwnedVariant);
    let (answers, _): Answers = store
        .call("Lookup", &("screenshot", "screenshot"))
        .await
        .ok()?;
    let name = if installed() { crate::APP_ID } else { "" };
    match answers.get(name)?.first()?.as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        // Set to ask each time.
        _ => None,
    }
}

/// Whether our `.desktop` file is where the desktop looks for it.
pub fn installed() -> bool {
    let dirs = |name, other: OsString| {
        let set = std::env::var_os(name).filter(|dirs| !dirs.is_empty());
        std::env::split_paths(&set.unwrap_or(other)).collect::<Vec<_>>()
    };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let own = dirs("XDG_DATA_HOME", home.join(".local/share").into());
    let shared = dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share".into());
    let file = format!("applications/{}.desktop", crate::APP_ID);
    own.iter()
        .chain(&shared)
        .any(|dir| dir.join(&file).is_file())
}

/// The `file://` address of a full path.
pub fn address_of(path: &Path) -> String {
    let mut address = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            address.push(byte.into());
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// The path in a `file://` address, where `%20` stands for a space.
pub fn path_of(address: &str) -> Result<PathBuf> {
    let path = address
        .strip_prefix("file://")
        .context("the picture is not a file")?;
    let mut parts = path.split('%');
    let mut bytes = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        match part.get(..2).map(|code| u8::from_str_radix(code, 16)) {
            Some(Ok(byte)) => bytes.push(byte),
            _ => bail!("the address of the picture is broken: {address}"),
        }
        bytes.extend_from_slice(&part.as_bytes()[2..]);
    }
    Ok(OsString::from_vec(bytes).into())
}

#[cfg(test)]
mod tests {
    use super::{address_of, inside, path_of};

    #[test]
    fn the_open_questions_are_found() {
        let none = "<node>\n  <interface name=\"a.b\"/>\n</node>";
        assert_eq!(inside(none).count(), 0);
        let two = "<node>\n  <node name=\"ashpd_a1\"/>\n  <node name=\"ashpd_b2\"/>\n</node>";
        assert_eq!(inside(two).collect::<Vec<_>>(), ["ashpd_a1", "ashpd_b2"]);
    }

    #[test]
    fn only_the_programs_that_share_screens_count() {
        let names = [super::DESKTOP, "org.freedesktop.impl.portal.desktop.gnome", "org.freedesktop.impl.portal.desktop.gtk", "org.freedesktop.Notifications"];
        assert_eq!(names.map(super::shares), [true, true, false, false]);
    }

    #[test]
    fn a_portal_that_hangs_is_given_up() {
        let short = std::time::Duration::from_millis(20);
        let hangs = super::in_time(short, super::future::pending::<super::Result<()>>());
        assert!(super::future::block_on(hangs).is_err());
        let answers = super::in_time(short, async { Ok(7) });
        assert_eq!(super::future::block_on(answers).unwrap(), 7);
    }

    #[test]
    fn an_address_leads_back_to_its_path() {
        let path = std::path::Path::new("/home/a/für #1 ?%.png");
        assert_eq!(path_of(&address_of(path)).unwrap(), path);
    }

    #[test]
    fn a_picture_with_a_space_and_an_umlaut_in_its_path_is_found() {
        let path = path_of("file:///home/a/Bilder/Bildschirmfoto%20f%C3%BCr%20a.png").unwrap();
        assert_eq!(
            path.to_str(),
            Some("/home/a/Bilder/Bildschirmfoto für a.png")
        );
        assert!(path_of("file:///a%2").is_err());
        assert!(path_of("file:///a%zz").is_err());
        assert!(path_of("https://example.org/a.png").is_err());
    }
}
