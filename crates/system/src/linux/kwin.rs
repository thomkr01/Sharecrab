//! What KDE's window manager, KWin, tells. It runs small scripts for other programs, and such a
//! script knows every window and the pointer.

use std::{
    os::unix::net::UnixStream,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use async_io::{Async, Timer};
use futures_lite::{FutureExt, future::block_on};
use serde::{Deserialize, de::DeserializeOwned};
use zbus::{Connection, connection};

use super::front;
use crate::{FILLS_SCREEN, Place, Seen};

const SCRIPT: &str = include_str!("kwin.js");
const KWIN: &str = "org.kde.KWin";
/// KWin answers within some thousandths of a second, but it can be busy.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// What the script says once.
#[derive(Deserialize)]
struct Told {
    windows: Vec<Window>,
    screen: Option<String>,
}

#[derive(Deserialize)]
struct Rect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct Owner {
    id: String,
    title: String,
}

#[derive(Deserialize)]
struct Window {
    id: String,
    title: String,
    kind: String,
    process: Option<u32>,
    place: Rect,
    inside: Rect,
    front: bool,
    above: bool,
    below: bool,
    full: bool,
    frameless: bool,
    everywhere: bool,
    old: bool,
    seen: bool,
    owner: Option<Owner>,
}

pub struct Look {
    /// Those that are shown, the front one first.
    pub windows: Vec<Seen>,
    /// The screen with the pointer. Plasma 5 does not tell it.
    pub screen: Option<String>,
}

pub fn look() -> Result<Look> {
    let mut told: Told = ask(None)?;
    told.windows.retain(|window| window.seen);
    Ok(Look {
        windows: told.windows.into_iter().map(seen).collect(),
        screen: told.screen,
    })
}

/// Also those that are minimised or on other workspaces.
pub fn all() -> Result<Vec<Seen>> {
    let told: Told = ask(None)?;
    Ok(told.windows.into_iter().map(seen).collect())
}

pub fn raise(id: &str) -> Result<()> {
    let found: bool = ask(Some(id))?;
    ensure!(found, "that window is gone");
    Ok(())
}

/// Runs the script for one answer. `raise`: it brings this window to the front.
fn ask<T: DeserializeOwned>(raise: Option<&str>) -> Result<T> {
    let (running, told) = block_on(Running::new(false, raise))?;
    let late = async {
        Timer::after(LONGEST_WAIT).await;
        None
    };
    let said = block_on(async { told.recv().await.ok() }.or(late));
    let said = said.context("KWin did not answer")?;
    drop(running);
    Ok(serde_json::from_str(&said)?)
}

/// Tells each new place of the pointer, until `stopped` has something to say or `moved` fails.
pub fn follow(stopped: &UnixStream, mut moved: impl FnMut((i32, i32)) -> Result<()>) -> Result<()> {
    let (_running, told) = block_on(Running::new(true, None))?;
    let stopped = Async::new(stopped.try_clone()?)?;
    let over = async || {
        let _ = stopped.readable().await;
        None
    };
    while let Some(at) = block_on(over().or(async { told.recv().await.ok() })) {
        moved(serde_json::from_str(&at)?)?;
    }
    Ok(())
}

fn seen(window: Window) -> Seen {
    let states = [
        (window.above, "always on top"),
        (window.below, "always below"),
        (window.full, FILLS_SCREEN),
        (window.frameless, "without a border"),
        (window.everywhere, "on every workspace"),
        (window.old, "made for X11"),
    ];
    let Rect {
        x,
        y,
        width,
        height,
    } = window.place;
    Seen {
        program: window
            .process
            .and_then(front::program_of)
            .unwrap_or_else(|| front::short(&window.kind).to_owned()),
        id: window.id,
        title: window.title,
        kind: window.kind,
        process: window.process,
        place: Place {
            x,
            y,
            width,
            height,
        },
        inside: Some((window.inside.width, window.inside.height)),
        front: window.front,
        states: Seen::those(&states),
        owner: window.owner.map(|owner| (owner.id, owner.title)),
        parts: None,
    }
}

/// Hears what the script says.
struct Ear(async_channel::Sender<String>);

#[zbus::interface(name = "io.github.thomkr01.Sharecrab.Told")]
impl Ear {
    async fn told(&self, said: String) {
        // Not before it was taken: the script waits for this with the next.
        let _ = self.0.send(said).await;
    }
}

/// A script in KWin, until this is dropped.
struct Running {
    connection: Connection,
    name: String,
}

impl Running {
    async fn new(
        follow: bool,
        raise: Option<&str>,
    ) -> Result<(Self, async_channel::Receiver<String>)> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let (tell, told) = async_channel::bounded(1);
        let connection = connection::Builder::session()
            .method_timeout(LONGEST_WAIT)
            .build()
            .await?;
        connection.object_server().at("/Told", Ear(tell)).await?;
        let own = connection.unique_name().context("D-Bus gave no name")?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sharecrab-{}-{number}", std::process::id());
        // KWin takes a script only as a file. It has read it once it runs.
        let folder = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
        let file = folder.join(format!("{name}.js"));
        let raise = serde_json::to_string(&raise)?;
        let script = format!(
            "const NAME = \"{own}\";\nconst FOLLOW = {follow};\nconst RAISE = {raise};\n{SCRIPT}"
        );
        std::fs::write(&file, script)?;
        let running = Self {
            connection: connection.clone(),
            name,
        };
        let ran = running.run(&file.to_string_lossy()).await;
        let _ = std::fs::remove_file(&file);
        ran?;
        Ok((running, told))
    }

    async fn run(&self, file: &str) -> Result<()> {
        let id: i32 = self
            .scripting("loadScript", &(file, self.name.as_str()))
            .await?
            .body()
            .deserialize()?;
        let run = async |path: String| {
            let script = Some("org.kde.kwin.Script");
            self.connection
                .call_method(Some(KWIN), path, script, "run", &())
                .await
        };
        if run(format!("/Scripting/Script{id}")).await.is_err() {
            // Plasma 5 has no folder for them.
            run(format!("/{id}")).await?;
        }
        Ok(())
    }

    async fn scripting<B: serde::Serialize + zbus::zvariant::DynamicType>(
        &self,
        what: &str,
        with: &B,
    ) -> Result<zbus::Message> {
        let part = Some("org.kde.kwin.Scripting");
        Ok(self
            .connection
            .call_method(Some(KWIN), "/Scripting", part, what, with)
            .await?)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Err(error) = block_on(self.scripting("unloadScript", &self.name.as_str())) {
            log::warn!("KWin still has a script of Sharecrab: {error:#}");
        }
    }
}
