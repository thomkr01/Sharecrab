//! The package: installing into the person's own folder, updating and
//! uninstalling. No part needs an administrator.

use std::{
    fs, io,
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use sharecrab_swap::Swap;

use super::{autostart, desktop, folders, secrets};
use crate::NoStore;

/// A distribution that packs Sharecrab adds an empty file with this name, seen from
/// the folder of the program: `/usr/share/sharecrab/packed` for `/usr/bin/sharecrab`.
/// It brings the updates itself then.
const PACKED: &str = "../share/sharecrab/packed";

/// The files of an unpacked package.
const PROGRAM: &str = "sharecrab";
const ICON: &str = "sharecrab.svg";
const TEXTS: [&str; 2] = ["LICENSE", "CREDITS.md"];

struct Places {
    program: PathBuf,
    entry: PathBuf,
    icon: PathBuf,
    texts: PathBuf,
}

fn places() -> Result<Places> {
    let home = dirs::home_dir().context("this person has no home folder")?;
    let data = dirs::data_dir().context("this person has no data folder")?;
    Ok(Places {
        program: home.join(".local/bin").join(PROGRAM),
        entry: data.join(format!("applications/{}.desktop", crate::APP_ID)),
        icon: data.join(format!("icons/hicolor/scalable/apps/{}.svg", crate::APP_ID)),
        texts: data.join("doc/sharecrab"),
    })
}

/// Where the installed program is.
pub fn program() -> Result<PathBuf> {
    Ok(places()?.program)
}

/// Whether the running program is the installed one. Only that one updates
/// itself.
pub fn is_installed_copy() -> bool {
    let here = std::env::current_exe().and_then(fs::canonicalize);
    let there = program().and_then(|path| Ok(fs::canonicalize(path)?));
    matches!((here, there), (Ok(here), Ok(there)) if here == there)
}

/// Whether a distribution looks after this copy, and brings its updates.
pub fn is_packed() -> bool {
    // The real place of the program: `/bin` can be another name for `/usr/bin`.
    let program = std::env::current_exe().and_then(fs::canonicalize);
    program.is_ok_and(|program| packed_beside(&program))
}

fn packed_beside(program: &Path) -> bool {
    program
        .parent()
        .is_some_and(|folder| folder.join(PACKED).exists())
}

/// Installs the unpacked package in `folder`, over an older one if there is
/// one. Nothing changes until the new program has started once, and after a
/// failure the old one is back.
pub fn install(folder: &Path) -> Result<()> {
    prepare(folder)?;
    put_in(folder)?;
    let swap = Swap::new(&program()?);
    if let Err(error) = settle() {
        if swap.unfinished() {
            swap.put_back()?;
        }
        return Err(error);
    }
    Ok(swap.finish()?)
}

/// Writes the program of the unpacked package in `folder` beside the installed
/// one and starts it there once. A program that lacks a library of this system
/// must not replace one that runs.
pub fn prepare(folder: &Path) -> Result<()> {
    Swap::new(&program()?)
        .prepare(&read(folder, PROGRAM)?)
        .context("the new program does not work here")
}

/// Puts the prepared program in its place, with the icon and the texts of the
/// package. The old one stays beside it until the `Swap` is finished.
pub fn put_in(folder: &Path) -> Result<()> {
    let places = places()?;
    let icon = read(folder, ICON)?;
    let texts = TEXTS.map(|name| read(folder, name).map(|text| (name, text)));
    let texts = texts.into_iter().collect::<Result<Vec<_>>>()?;
    desktop::write(&places.icon, &icon)?;
    for (name, text) in texts {
        desktop::write(&places.texts.join(name), &text)?;
    }
    Ok(Swap::new(&places.program).put_in()?)
}

fn read(folder: &Path, name: &str) -> Result<Vec<u8>> {
    fs::read(folder.join(name)).with_context(|| format!("the package holds no {name}"))
}

/// Tells the desktop about the installed program, in the words of this version.
pub fn settle() -> Result<()> {
    let places = places()?;
    let exec = desktop::exec(&places.program, &[])?;
    // The lines that the desktop adds to the right-click menu of the icon.
    let quit = desktop::exec(&places.program, &["--quit"])?;
    let uninstall = desktop::exec(&places.program, &["--uninstall"])?;
    let entry = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Sharecrab\n\
         Comment=Take, edit and share pictures of the screen\n\
         Exec={exec}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Graphics;\n\
         X-KDE-Wayland-Interfaces=org_kde_plasma_window_management\n\
         Actions=quit;uninstall;\n\
         \n\
         [Desktop Action quit]\n\
         Name=Exit Sharecrab\n\
         Exec={quit}\n\
         \n\
         [Desktop Action uninstall]\n\
         Name=Uninstall Sharecrab\n\
         Exec={uninstall}\n",
        crate::APP_ID
    );
    desktop::write(&places.entry, entry.as_bytes())
}

/// Unpacks a downloaded package after its checksum was found right, and returns
/// the folder with its files. The folder of an earlier one goes.
/// `sha256` is the text of the `.sha256` file: the sum, then perhaps a name.
pub fn unpack(package: &Path, sha256: &str) -> Result<PathBuf> {
    let wanted = sha256.split_whitespace().next().unwrap_or_default();
    let bytes = fs::read(package)?;
    let found: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !found.eq_ignore_ascii_case(wanted) {
        bail!("the download is broken: its checksum is not the published one");
    }
    // Unpacked from the bytes that were checked, into a folder that only this
    // person can change.
    let unpacked = unpacked()?;
    remove_folder(&unpacked)?;
    fs::create_dir_all(&unpacked)?;
    fs::set_permissions(&unpacked, fs::Permissions::from_mode(0o700))?;
    // `unpack` leaves out every name that leads out of the folder.
    tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice())).unpack(&unpacked)?;
    fs::read_dir(&unpacked)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.join(PROGRAM).is_file())
        .context("the download is not a package of Sharecrab")
}

/// Where [`unpack`] puts a package.
fn unpacked() -> Result<PathBuf> {
    Ok(folders::list()?.cache.join("update"))
}

/// Removes what [`unpack`] made. A program that still runs from there goes on.
pub fn remove_unpacked() -> Result<()> {
    remove_folder(&unpacked()?)
}

/// Takes away what [`install`] and the program added. Settings, history and
/// pictures stay, as on Windows. A running program ends by itself later.
pub fn uninstall() -> Result<()> {
    let places = places()?;
    let folders = folders::list()?;
    // Before anything is removed: after a "no" at the password question the
    // program is still there to try again.
    if let Err(error) = secrets::forget_all()
        && !error.is::<NoStore>()
    {
        return Err(error.context("the sign-ins are still kept, so nothing was removed"));
    }
    autostart::set(false, &places.program)?;
    remove_folder(&places.texts)?;
    remove_folder(&folders.cache)?;
    remove_folder(&folders.state)?;
    // What a stopped installation left beside the program.
    Swap::new(&places.program).finish()?;
    for file in [places.entry, places.icon, places.program] {
        ignore_missing(fs::remove_file(file))?;
    }
    Ok(())
}

fn remove_folder(folder: &Path) -> Result<()> {
    ignore_missing(fs::remove_dir_all(folder))
}

fn ignore_missing(done: io::Result<()>) -> Result<()> {
    match done {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::packed_beside;

    #[test]
    fn a_distribution_marks_its_program() {
        let system = std::env::temp_dir().join(format!("sharecrab-packed-{}", std::process::id()));
        std::fs::create_dir_all(system.join("bin")).unwrap();
        let program = system.join("bin/sharecrab");
        assert!(!packed_beside(&program));
        std::fs::create_dir_all(system.join("share/sharecrab")).unwrap();
        std::fs::write(system.join("share/sharecrab/packed"), "").unwrap();
        assert!(packed_beside(&program));
        std::fs::remove_dir_all(system).unwrap();
    }
}
