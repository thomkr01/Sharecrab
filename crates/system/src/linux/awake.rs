//! Keeps the screen on. Each desktop listens to another of these ways, and none says whether it
//! does, so all are asked. When the program ends, however it does, the desktop takes them all back.

use std::{collections::HashMap, time::Duration};

use anyhow::Result;
use ashpd::zbus::{Connection, OwnedFd, OwnedObjectPath, Proxy, Variant};
use futures_lite::future::{block_on, or, zip};
use x11rb::{protocol::screensaver, rust_connection::RustConnection};

use super::{Session, portal, session, x11};

/// The screen stays on until this is dropped.
pub struct Kept {
    /// The X server's own saver and its power saving. They wait as long as the connection lives.
    server: Option<RustConnection>,
    /// logind, which small desktops ask before they do something (swayidle, hypridle).
    logind: Option<OwnedFd>,
    /// KDE, GNOME and Xfce: the number to take it back with.
    saver: Option<(Proxy<'static>, u32)>,
    /// The desktop portal: the request that ends it.
    portal: Option<Proxy<'static>>,
}

/// `why` is shown where a desktop lists what keeps it awake. This can take seconds, as a service may have to start.
/// Fails when nothing here can do it.
pub fn keep(why: &str) -> Result<Kept> {
    let said = |way: &str, error: &anyhow::Error| log::debug!("{way} does not keep the screen on: {error:#}");
    let server = match session() {
        Some(Session::X11) => server().inspect_err(|e| said("the X server", e)).ok(),
        _ => None,
    };
    // (All at once: one that hangs doesn't keep the others waiting.)
    let ((logind, saver), portal) = block_on(zip(zip(portal::soon(logind(why)), portal::soon(saver(why))), portal::soon(asked(why))));
    let logind = logind.inspect_err(|e| said("logind", e)).ok();
    let saver = saver.inspect_err(|e| said("the screen saver", e)).ok();
    let portal = portal.inspect_err(|e| said("the portal", e)).ok();
    if server.is_none() && logind.is_none() && saver.is_none() && portal.is_none() {
        anyhow::bail!("nothing on this desktop keeps the screen on");
    }
    Ok(Kept { server, logind, saver, portal })
}

fn server() -> Result<RustConnection> {
    let (connection, _) = x11::connect()?;
    screensaver::query_version(&connection, 1, 1)?.reply()?;
    screensaver::suspend(&connection, 1)?.check()?;
    Ok(connection)
}

/// Only what happens by itself is held back: the person can still put the computer to sleep.
async fn logind(why: &str) -> Result<OwnedFd> {
    const NAME: &str = "org.freedesktop.login1";
    let connection = Connection::system().await?;
    let manager = Proxy::new(&connection, NAME, "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await?;
    Ok(manager.call("Inhibit", &("idle", "Sharecrab", why, "block")).await?)
}

async fn saver(why: &str) -> Result<(Proxy<'static>, u32)> {
    const NAME: &str = "org.freedesktop.ScreenSaver";
    let connection = Connection::session().await?;
    let saver = portal::running(&connection, (NAME, "/org/freedesktop/ScreenSaver", NAME)).await?;
    let number = saver.call("Inhibit", &("Sharecrab", why)).await?;
    Ok((saver, number))
}

async fn asked(why: &str) -> Result<Proxy<'static>> {
    /// Going to sleep by itself, and the session counting as idle.
    const HELD_BACK: u32 = 4 | 8;
    let connection = portal::connect().await?;
    let desktop = Proxy::new(&connection, portal::DESKTOP, "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Inhibit").await?;
    let options = HashMap::from([("reason", Variant::from(why))]);
    let request: OwnedObjectPath = desktop.call("Inhibit", &("", HELD_BACK, options)).await?;
    Ok(Proxy::new(&connection, portal::DESKTOP, request, "org.freedesktop.portal.Request").await?)
}

impl Drop for Kept {
    fn drop(&mut self) {
        drop((self.server.take(), self.logind.take()));
        // (The end of the connection takes these back too, but the portal keeps a file for each that is not closed.)
        let saver = async {
            if let Some((saver, number)) = &self.saver {
                let _ = saver.call::<_, _, ()>("UnInhibit", &(*number,)).await;
            }
        };
        let request = async {
            if let Some(request) = &self.portal {
                let _ = request.call::<_, _, ()>("Close", &()).await;
            }
        };
        let too_long = async { _ = async_io::Timer::after(Duration::from_secs(1)).await };
        block_on(or(async { _ = zip(saver, request).await }, too_long));
    }
}
