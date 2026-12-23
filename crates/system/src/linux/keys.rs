//! Hotkeys that work while another program is in front.

use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};
use ashpd::{
    desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut, Shortcut},
    },
    zbus,
};
use futures_lite::{StreamExt, future};

use super::{NO_DESKTOP, Session, portal, session, x11};
use crate::{Bound, Can, Heard, Key, Listening};

pub fn can() -> Can {
    match session() {
        Some(Session::X11) => Can::Yes,
        Some(Session::Wayland) if future::block_on(portal::has("GlobalShortcuts")) => {
            if portal::installed() {
                Can::Yes
            } else {
                Can::WhenInstalled
            }
        }
        _ => Can::No,
    }
}

/// Starts to listen. `heard` is called on a thread of its own. On
/// Wayland this can wait for the person: the desktop shows them new keys first.
pub fn listen(keys: &[Key], heard: impl Fn(Heard) + Send + 'static) -> Result<Listening> {
    match session().context(NO_DESKTOP)? {
        Session::X11 => x11::listen(keys, heard),
        Session::Wayland => ask_portal(keys, heard),
    }
}

/// Ends the listening. The desktop drops the keys with the connection.
struct Stop {
    stop: async_channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stop.close();
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

fn ask_portal(keys: &[Key], heard: impl Fn(Heard) + Send + 'static) -> Result<Listening> {
    let keys = keys.to_vec();
    let (tell, told) = async_channel::bounded(1);
    let (stop, stopped) = async_channel::bounded::<()>(1);
    let thread = std::thread::Builder::new()
        .name("hotkeys".into())
        .spawn(move || {
            let listening = async {
                let connection = portal::connect().await?;
                let bound = bind_and_hear(&connection, &keys, &tell, &heard);
                portal::unless_gone(&connection, bound).await
            };
            let until = async {
                let _ = stopped.recv().await;
                Ok(())
            };
            if let Err(error) = future::block_on(future::or(until, listening)) {
                log::warn!("the hotkeys ended: {error:#}");
                // Nobody waits for the answer any more once there was one.
                if tell.try_send(Err(error)).is_err() {
                    heard(Heard::Ended);
                }
            }
        })?;
    let stop = Stop {
        stop,
        thread: Some(thread),
    };
    let answer = future::block_on(told.recv());
    told.close();
    let keys = answer.context("the hotkeys ended at once")??;
    Ok(Listening {
        keys,
        _until_dropped: Box::new(stop),
    })
}

/// Tells what became of the keys, then reports each press.
async fn bind_and_hear(
    connection: &zbus::Connection,
    keys: &[Key],
    tell: &async_channel::Sender<Result<Vec<Bound>>>,
    heard: &impl Fn(Heard),
) -> Result<()> {
    let portal = GlobalShortcuts::with_connection(connection.clone()).await?;
    // Before the keys are ours, or the first press could be missed.
    let presses = portal.receive_activated().await?;
    let session = portal
        .create_session(CreateSessionOptions::default())
        .await?;
    let mut closed = session.receive_closed().await?;
    let new: Vec<_> = keys
        .iter()
        .map(|key| NewShortcut::new(&key.id, &key.about).preferred_trigger(key.press.as_str()))
        .collect();
    let options = BindShortcutsOptions::default();
    let answer = portal
        .bind_shortcuts(&session, &new, None, options)
        .await?
        .response()?;
    tell.send(Ok(keys
        .iter()
        .map(|key| bound(key, answer.shortcuts()))
        .collect()))
        .await?;
    let hear = presses.for_each(|press| heard(Heard::Pressed(press.shortcut_id())));
    future::or(hear, async { drop(closed.next().await) }).await;
    bail!("the desktop closed them")
}

fn bound(key: &Key, given: &[Shortcut]) -> Bound {
    match given.iter().find(|shortcut| shortcut.id() == key.id) {
        Some(shortcut) if !shortcut.trigger_description().is_empty() => {
            Bound::Works(shortcut.trigger_description().into())
        }
        _ => Bound::Taken,
    }
}
