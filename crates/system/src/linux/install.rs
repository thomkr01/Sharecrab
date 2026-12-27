//! The package: installing into the person's own folder, updating and
//! uninstalling. No part needs an administrator.

use std::{
    fs, io,
    io::ErrorKind,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use ashpd::zbus::{self, Variant, wire::OwnedObjectPath};
use sha2::{Digest, Sha256};
use sharecrab_swap::Swap;

use super::{autostart, desktop, folders, gnome, secrets, viewer};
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

/// Whether Sharecrab is installed, also when a part of it is gone.
pub fn is_installed() -> bool {
    places().is_ok_and(|places| places.program.exists() || places.entry.exists())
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
         X-KDE-Wayland-Interfaces=org_kde_plasma_window_management,zkde_screencast_unstable_v1\n\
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

/// Starts the installed program from a terminal, with these arguments. It goes on when the terminal is
/// closed.
pub fn start_with(arguments: &[String]) -> Result<Child> {
    if let Err(error) = futures_lite::future::block_on(leave_the_terminal()) {
        // Only older portals need it, and not every system has systemd.
        log::info!("still a part of the terminal: {error:#}");
    }
    let program = program()?;
    Ok(Command::new(&program)
        .args(arguments)
        .current_dir(program.parent().context("a file needs a folder")?)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?)
}

/// The same without any, and looks for a moment whether it stays.
pub fn start() -> Result<()> {
    let mut new = start_with(&[])?;
    let start = Instant::now();
    while start.elapsed() < STAYS {
        if let Some(status) = new.try_wait()? {
            bail!("the new program stopped at its start ({status})");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

const STAYS: Duration = Duration::from_secs(2);

/// Portals before 1.19 take the name of a program from the systemd unit it runs
/// in. In the unit of the terminal, Sharecrab would lose its hotkeys and its
/// permissions. So this program, and with it what it starts, moves to a unit
/// with the name that the desktop would give.
async fn leave_the_terminal() -> Result<()> {
    const SYSTEMD: &str = "org.freedesktop.systemd1";
    let connection = zbus::Connection::session().await?;
    let manager = zbus::Proxy::new(
        &connection,
        SYSTEMD,
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await?;
    let me = std::process::id();
    let unit = format!("app-{}-{me}.scope", crate::APP_ID);
    let settings = [("PIDs", Variant::from(vec![me]))];
    let others: [(&str, Vec<(&str, Variant)>); 0] = [];
    let _: OwnedObjectPath = manager
        .call(
            "StartTransientUnit",
            &(
                unit.as_str(),
                "fail",
                settings.as_slice(),
                others.as_slice(),
            ),
        )
        .await?;
    // The answer comes before the move.
    let start = Instant::now();
    while !fs::read_to_string("/proc/self/cgroup")?.contains(&unit) {
        if start.elapsed() > Duration::from_secs(1) {
            bail!("systemd did not move this program");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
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
/// pictures stay, as on Windows, and so do the files of `keep`. A running program ends by itself later.
pub fn uninstall(keep: &[PathBuf]) -> Result<()> {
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
    viewer::offer(&[])?;
    gnome::remove()?;
    remove_folder(&places.texts)?;
    remove_folder_but(&folders.cache, keep)?;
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

/// The files of `keep` stay in it, and nothing else.
fn remove_folder_but(folder: &Path, keep: &[PathBuf]) -> Result<()> {
    if !keep.iter().any(|file| file.starts_with(folder) && file.is_file()) {
        return remove_folder(folder);
    }
    for entry in fs::read_dir(folder)? {
        let (kind, path) = entry.and_then(|entry| Ok((entry.file_type()?, entry.path())))?;
        if kind.is_dir() {
            remove_folder_but(&path, keep)?;
        } else if !keep.contains(&path) {
            ignore_missing(fs::remove_file(path))?;
        }
    }
    Ok(())
}

pub fn ignore_missing(done: io::Result<()>) -> Result<()> {
    match done {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{packed_beside, remove_folder_but};

    #[test]
    fn only_what_is_still_needed_stays() {
        let cache = std::env::temp_dir().join(format!("sharecrab-cache-{}", std::process::id()));
        let kept = cache.join("working/pictures.tmp");
        std::fs::create_dir_all(cache.join("working/other")).unwrap();
        for file in [&kept, &cache.join("working/other/a"), &cache.join("b")] {
            std::fs::write(file, "x").unwrap();
        }
        remove_folder_but(&cache, &[kept.clone()]).unwrap();
        let left = |folder: &std::path::Path| std::fs::read_dir(folder).unwrap().count();
        assert_eq!((left(&cache), left(&cache.join("working")), kept.is_file()), (1, 1, true));
        remove_folder_but(&cache, &[]).unwrap();
        assert!(!cache.exists());
    }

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
