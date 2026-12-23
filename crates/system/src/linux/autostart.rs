//! Starting with the system: a file in the person's `autostart` folder.

use std::{fs, io::ErrorKind, path::Path, path::PathBuf};

use anyhow::{Context, Result, bail};

use super::desktop;
use crate::Can;

/// Desktops that start the programs in the `autostart` folder by themselves.
/// A window manager such as Sway does not, unless the person set that up.
const READ_IT: [&str; 10] = [
    "GNOME",
    "KDE",
    "XFCE",
    "X-Cinnamon",
    "MATE",
    "LXQt",
    "LXDE",
    "Budgie",
    "Pantheon",
    "COSMIC",
];

pub fn can() -> Can {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let known = |name: &str| READ_IT.iter().any(|read| read.eq_ignore_ascii_case(name));
    if desktop.split(':').any(known) {
        Can::Yes
    } else {
        Can::No
    }
}

fn entry() -> Result<PathBuf> {
    let config = dirs::config_dir().context("this person has no settings folder")?;
    Ok(config.join(format!("autostart/{}.desktop", crate::APP_ID)))
}

/// Whether Sharecrab starts at sign-in. The desktop's own settings can switch
/// it off and keep the file, and that counts.
pub fn is_on() -> bool {
    entry()
        .and_then(|file| Ok(fs::read_to_string(file)?))
        .is_ok_and(|content| {
            !content
                .lines()
                .map(str::trim)
                .any(|line| line == "Hidden=true" || line == "X-GNOME-Autostart-enabled=false")
        })
}

/// `program` is the file to start, with `--minimized`.
pub fn set(on: bool, program: &Path) -> Result<()> {
    let file = entry()?;
    if !on {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    if can() == Can::No {
        bail!("this desktop starts nothing by itself; add Sharecrab in its own settings");
    }
    let exec = desktop::exec(program, &["--minimized"])?;
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=Sharecrab\nExec={exec}\nIcon={}\nTerminal=false\n",
        crate::APP_ID
    );
    desktop::write(&file, content.as_bytes())
}
