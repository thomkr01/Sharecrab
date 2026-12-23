//! The package: installing into the person's own folder, updating and
//! uninstalling. No part needs an administrator.

use std::{
    fs, io,
    io::{ErrorKind, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use super::{autostart, desktop, folders, secrets};
use crate::NoStore;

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

/// Installs the unpacked package in `folder`, over an older one if there is
/// one. Nothing changes until the new program has started once, and it goes in
/// last: after a failure the old one is still there.
pub fn install(folder: &Path) -> Result<()> {
    let places = places()?;
    let read = |name: &str| {
        fs::read(folder.join(name)).with_context(|| format!("the package holds no {name}"))
    };
    let program = read(PROGRAM)?;
    let icon = read(ICON)?;
    let texts = TEXTS.map(|name| read(name).map(|text| (name, text)));
    let texts = texts.into_iter().collect::<Result<Vec<_>>>()?;
    // A file of its own under another name, then one step: a running program
    // keeps its old file.
    let staged = places.program.with_extension("new");
    fs::create_dir_all(places.program.parent().context("no folder")?)?;
    fs::write(&staged, program)?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    // On the disk before it takes the old one's place, or a power cut could
    // leave an empty program.
    fs::File::open(&staged)?.sync_all()?;
    // A program that lacks a library of this system must not replace one
    // that runs.
    if let Err(error) = starts(&staged) {
        fs::remove_file(&staged)?;
        return Err(error.context("the new program does not start here"));
    }
    desktop::write(&places.icon, &icon)?;
    for (name, text) in texts {
        desktop::write(&places.texts.join(name), &text)?;
    }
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
    desktop::write(&places.entry, entry.as_bytes())?;
    fs::rename(&staged, &places.program)?;
    Ok(())
}

/// Runs `program --version`, which has to end with success soon.
fn starts(program: &Path) -> Result<()> {
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                let mut why = String::new();
                if let Some(mut errors) = child.stderr.take() {
                    errors.read_to_string(&mut why)?;
                }
                bail!("{status}: {}", why.trim());
            }
            None if start.elapsed() > Duration::from_secs(15) => {
                child.kill()?;
                child.wait()?;
                bail!("it did not answer --version");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Installs a downloaded package after its checksum was found right.
/// `sha256` is the text of the `.sha256` file: the sum, then perhaps a name.
pub fn update(package: &Path, sha256: &str) -> Result<()> {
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
    let unpacked = folders::list()?.cache.join("update");
    remove_folder(&unpacked)?;
    fs::create_dir_all(&unpacked)?;
    fs::set_permissions(&unpacked, fs::Permissions::from_mode(0o700))?;
    // `unpack` leaves out every name that leads out of the folder.
    tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice())).unpack(&unpacked)?;
    let folder = fs::read_dir(&unpacked)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.join(PROGRAM).is_file())
        .context("the download is not a package of Sharecrab")?;
    let installed = install(&folder);
    remove_folder(&unpacked)?;
    installed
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
