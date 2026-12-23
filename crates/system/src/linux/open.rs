//! Opening files, folders and links with the programs the person chose.

use std::{
    ffi::OsStr,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use futures_lite::future::block_on;

use super::portal;
use crate::Shown;

/// Opens a file, a folder or a link. An opener that is still running after
/// two seconds counts as done: some stay as long as the program they started.
pub fn open(target: impl AsRef<OsStr>) -> Result<()> {
    let target = target.as_ref();
    let mut failed = None;
    for mut command in ::open::commands(target) {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                // A missing opener says less than one that failed.
                failed.get_or_insert_with(|| anyhow::Error::from(error));
                continue;
            }
        };
        let start = Instant::now();
        loop {
            match child.try_wait()? {
                Some(status) if status.success() => return Ok(()),
                Some(status) => {
                    let why = format!("{:?}: {status}", command.get_program());
                    if failed
                        .as_ref()
                        .is_none_or(|earlier| earlier.is::<std::io::Error>())
                    {
                        failed = Some(anyhow::Error::msg(why));
                    }
                    break;
                }
                None if start.elapsed() > Duration::from_secs(2) => {
                    // Collect it when it ends, or it stays listed as ended.
                    std::thread::spawn(move || child.wait());
                    return Ok(());
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    match failed {
        Some(error) => Err(error).with_context(|| format!("could not open {}", target.display())),
        None => bail!("no program opens things here"),
    }
}

/// Shows the folder of `file` in the file manager, with the file marked. A
/// file manager that cannot mark gets the folder only, and the answer says so.
pub fn show_in_folder(file: &Path) -> Result<Shown> {
    let file = std::path::absolute(file)?;
    if !file.exists() {
        bail!("{} is not there", file.display());
    }
    let marked = block_on(async {
        const FILES: &str = "org.freedesktop.FileManager1";
        let connection = ashpd::zbus::Connection::session().await?;
        let files =
            ashpd::zbus::Proxy::new(&connection, FILES, "/org/freedesktop/FileManager1", FILES)
                .await?;
        let shown = [portal::address_of(&file)];
        files.call::<_, _, ()>("ShowItems", &(&shown[..], "")).await
    });
    match marked {
        Ok(()) => Ok(Shown::Marked),
        Err(error) => {
            log::info!("the file manager cannot mark a file: {error}");
            open(file.parent().context("the file has no folder")?)?;
            Ok(Shown::FolderOnly)
        }
    }
}
