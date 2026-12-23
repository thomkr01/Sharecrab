//! logind, which shuts the computer down. A lock of the kind `delay` gives some
//! seconds to save, one of the kind `block` stops a shutdown and names the reason.

use anyhow::{Result, bail};
use ashpd::zbus::{Connection, OwnedFd, Proxy};
use async_channel::Receiver;
use futures_lite::{StreamExt, future};

use super::Leaver;

enum Told {
    Ends(bool),
    Reason(Option<String>),
}

/// `alone`: the reasons become locks.
pub async fn listen(leaver: Leaver, alone: bool, reasons: &Receiver<Option<String>>) -> Result<()> {
    let connection = Connection::system().await?;
    let logind = Proxy::new(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let lock = async |why: &str, kind: &str| -> Result<OwnedFd> {
        let asked = ("shutdown", "Sharecrab", why, kind);
        Ok(logind.call("Inhibit", &asked).await?)
    };
    let mut ends = logind.receive_signal("PrepareForShutdown").await?;
    // Each lock holds until it is dropped.
    let mut time = Some(lock("Saves your work", "delay").await?);
    let mut held = None;
    loop {
        let end = async {
            let Some(message) = ends.next().await else {
                bail!("logind ended")
            };
            Ok(Told::Ends(message.body().deserialize()?))
        };
        let reason = async { Ok(Told::Reason(reasons.recv().await?)) };
        match future::or(end, reason).await? {
            Told::Ends(true) => {
                (leaver.ends)();
                time = None;
            }
            // It was called off.
            Told::Ends(false) => time = time.or(lock("Saves your work", "delay").await.ok()),
            Told::Reason(Some(why)) if alone => {
                // The new one first: there is no moment without a lock.
                match lock(&why, "block").await {
                    Ok(lock) => held = Some(lock),
                    Err(error) => log::info!("a shutdown is not held: {error:#}"),
                }
            }
            Told::Reason(_) => drop(held.take()),
        }
    }
}
