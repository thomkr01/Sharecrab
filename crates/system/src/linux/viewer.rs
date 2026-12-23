//! Opening pictures and videos from the file manager: a second `.desktop` file
//! that names the kinds of files. It is not in the menu of programs, only under
//! "Open with". The person chooses there, or in the desktop's settings, what
//! opens a kind by itself; a kind without any other program gets this one.

use std::{fs, path::PathBuf, process::Command};

use anyhow::{Context, Result};

use super::{desktop, install};

fn entry() -> Result<PathBuf> {
    let data = dirs::data_dir().context("this person has no data folder")?;
    Ok(data.join(format!("applications/{}.Viewer.desktop", crate::APP_ID)))
}

fn content(kinds: &[&str]) -> Result<String> {
    let exec = desktop::exec(&install::program()?, &["--view", "%f"])?;
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Sharecrab Viewer\n\
         Comment=Look at pictures and videos\n\
         Exec={exec}\n\
         Icon={}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         Categories=Graphics;Viewer;\n\
         MimeType={};\n",
        crate::APP_ID,
        kinds.join(";")
    ))
}

/// Whether Sharecrab is offered for any files.
pub fn is_offered() -> bool {
    entry().is_ok_and(|file| file.exists())
}

/// Whether it is offered for these kinds, such as `image/png`.
pub fn is_offered_for(kinds: &[&str]) -> bool {
    let told = entry().and_then(|file| Ok(fs::read_to_string(file)?));
    matches!((told, content(kinds)), (Ok(told), Ok(wanted)) if told == wanted)
}

/// Offers the installed program for these kinds of files, or for none.
pub fn offer(kinds: &[&str]) -> Result<()> {
    let file = entry()?;
    if kinds.is_empty() {
        install::ignore_missing(fs::remove_file(&file))?;
    } else {
        desktop::write(&file, content(kinds)?.as_bytes())?;
    }
    // GNOME and others read a list that this makes from all the files. KDE makes its own.
    let folder = file.parent().context("a file needs a folder")?;
    match Command::new("update-desktop-database").arg(folder).status() {
        Ok(done) if done.success() => {}
        Ok(done) => log::warn!("the list of programs for files was not made: {done}"),
        Err(error) => log::info!("no list of programs for files is made here: {error}"),
    }
    Ok(())
}
