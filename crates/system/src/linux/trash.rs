//! The recycle bin, through the desktop portal.

use std::{fs::OpenOptions, os::fd::AsFd, os::unix::fs::OpenOptionsExt, path::Path};

use anyhow::{Context, Result, bail};
use ashpd::desktop::trash::TrashProxy;
use futures_lite::future::block_on;

use super::{portal, session};
use crate::Can;

pub fn can() -> Can {
    if session().is_some() && block_on(portal::has("Trash")) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Moves a file to the recycle bin. After an error the file is still where it
/// was: on a network folder, or for a file that is read-only or a link. The
/// app then asks before it deletes.
pub fn put(file: &Path) -> Result<()> {
    // A link is moved itself, not the file it names.
    let link = std::fs::symlink_metadata(file)?.is_symlink();
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if link {
        options.custom_flags(libc::O_PATH | libc::O_NOFOLLOW);
    }
    let open = options
        .open(file)
        .with_context(|| format!("{} cannot be changed, so it stays", file.display()))?;
    block_on(async {
        let connection = portal::connect().await?;
        let trash = TrashProxy::with_connection(connection.clone()).await?;
        portal::unless_gone(&connection, async {
            Ok(trash.trash_file(&open.as_fd()).await?)
        })
        .await
    })?;
    if std::fs::symlink_metadata(file).is_ok() {
        bail!("{} is still there", file.display());
    }
    Ok(())
}
