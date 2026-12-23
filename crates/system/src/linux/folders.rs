//! Where Sharecrab's files go, by the desktop's standard (XDG).

use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::Folders;

/// The name of Sharecrab's folder inside the system's folders.
const NAME: &str = "sharecrab";

/// Nothing is made on disk here. Whoever writes the first file makes the folder.
pub fn list() -> Result<Folders> {
    let home = dirs::home_dir().context("this person has no home folder")?;
    let base = |dir: Option<PathBuf>, other: &str| dir.unwrap_or_else(|| home.join(other));
    Ok(Folders {
        settings: base(dirs::config_dir(), ".config").join(NAME),
        data: base(dirs::data_dir(), ".local/share").join(NAME),
        cache: base(dirs::cache_dir(), ".cache").join(NAME),
        state: base(dirs::state_dir(), ".local/state").join(NAME),
        // Both have another name on a system in another language.
        pictures: base(dirs::picture_dir(), "Pictures").join("Sharecrab"),
        documents: base(dirs::document_dir(), "Documents"),
    })
}
