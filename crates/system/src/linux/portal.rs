//! What the portal parts share: a connection that carries our name.

use std::{
    collections::HashMap,
    ffi::OsString,
    future::Future,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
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

pub const DESKTOP: &str = "org.freedesktop.portal.Desktop";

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
    use super::{address_of, path_of};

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
