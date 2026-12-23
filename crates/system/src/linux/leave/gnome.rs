//! The session manager of GNOME, which Cinnamon, MATE and Budgie have too. It
//! shows the reasons of all programs in one window, where the person can go on
//! or stay.

use anyhow::{Result, bail};
use ashpd::zbus::{Connection, OwnedObjectPath, Proxy, fdo::DBusProxy};
use futures_lite::StreamExt;

use super::Leaver;

const MANAGER: &str = "org.gnome.SessionManager";
/// In the flags of a question: a "no" changes nothing.
const FORCED: u32 = 1;

/// Runs as long as there is a session. `found` is called once it is listened to.
pub async fn listen(leaver: Leaver, found: impl Fn()) -> Result<()> {
    let connection = Connection::session().await?;
    // (Asking it something would start one on a desktop that has none.)
    let bus = DBusProxy::new(&connection).await?;
    if !bus.name_has_owner(MANAGER.try_into()?).await? {
        bail!("there is none like GNOME's");
    }
    let manager = Proxy::new(&connection, MANAGER, "/org/gnome/SessionManager", MANAGER).await?;
    let register = async |start: &str| -> Result<OwnedObjectPath> {
        Ok(manager
            .call("RegisterClient", &(crate::APP_ID, start))
            .await?)
    };
    // A program that this one starts has the same number, which counts only once.
    let start = std::env::var("DESKTOP_AUTOSTART_ID").unwrap_or_default();
    let me = match register(&start).await {
        Err(_) if !start.is_empty() => register("").await?,
        me => me?,
    };
    let me = Proxy::new(
        &connection,
        MANAGER,
        me,
        "org.gnome.SessionManager.ClientPrivate",
    )
    .await?;
    let mut told = me.receive_all_signals().await?;
    found();
    while let Some(message) = told.next().await {
        let answer = match message.header().member().map(|name| name.as_str()) {
            Some("QueryEndSession") => {
                let flags: u32 = message.body().deserialize()?;
                if flags & FORCED == 0 {
                    (leaver.asked)()
                } else {
                    None
                }
            }
            Some("EndSession" | "Stop") => {
                (leaver.ends)();
                None
            }
            _ => continue,
        };
        let answer = (answer.is_none(), answer.unwrap_or_default());
        if let Err(error) = me.call::<_, _, ()>("EndSessionResponse", &answer).await {
            log::warn!("the session manager did not take the answer: {error:#}");
        }
    }
    bail!("it ended")
}
