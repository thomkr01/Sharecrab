//! The package: installing into the person's own folder, updating and
//! uninstalling. No part needs an administrator.

use std::{
    fs, io,
    io::{ErrorKind, Read},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use ashpd::zbus::{self, Variant, wire::OwnedObjectPath};
use futures_lite::future::or;
use lzma_rust2::XzReader;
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
const TEXTS: [&str; 3] = ["LICENSE", "CREDITS.md", "TRADEMARKS.md"];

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
    let texts = texts(folder)?;
    desktop::write(&places.icon, &icon)?;
    for (name, text) in texts {
        desktop::write(&places.texts.join(name), &text)?;
    }
    Ok(Swap::new(&places.program).put_in()?)
}

fn texts(folder: &Path) -> Result<Vec<(&'static str, Vec<u8>)>> {
    TEXTS.into_iter().map(|name| Ok((name, read(folder, name)?))).collect()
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
    desktop::write(&places.entry, entry.as_bytes())?;
    let too_long = async {
        async_io::Timer::after(LISTENS).await;
        bail!("it took too long")
    };
    if let Err(error) = futures_lite::future::block_on(or(icon_changed(), too_long)) {
        // The installation is right without it.
        log::info!("KDE may show the icon from before: {error:#}");
    }
    Ok(())
}

/// How long the desktop may take to hear of it.
const LISTENS: Duration = Duration::from_secs(1);

/// KDE keeps what it once drew of an icon, also after a new sign-in, until a program says that icons
/// changed. Nobody else listens to this.
async fn icon_changed() -> Result<()> {
    const DESKTOP: i32 = 0;
    let (path, part) = ("/KIconLoader", "org.kde.KIconLoader");
    let connection = zbus::Connection::session().await?;
    let nobody = None::<&str>;
    Ok(connection.emit_signal(nobody, path, part, "iconChanged", &DESKTOP).await?)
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
    if let Err(error) = unpack_into(&bytes, &unpacked, LARGEST) {
        remove_folder(&unpacked)?;
        return Err(error);
    }
    fs::read_dir(&unpacked)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.join(PROGRAM).is_file())
        .context("the download is not a package of Sharecrab")
}

/// How a package begins that is packed with gzip, and one with xz.
pub const STARTS: [&[u8]; 2] = [&[0x1f, 0x8b], &[0xfd, b'7', b'z', b'X', b'Z', 0]];

/// The most that a package can hold, in bytes.
const LARGEST: u64 = 500 << 20;

/// The most memory that a package may ask for, in KiB: what `xz -9` makes needs a bit more than 64 MiB.
const MEMORY: u32 = 72 << 10;

/// The most entries that a package can have. (It has seven.)
const MOST: usize = 100;

/// Puts the files of a package into `folder`, at most `largest` bytes.
fn unpack_into(package: &[u8], folder: &Path, largest: u64) -> Result<()> {
    let files: Box<dyn Read + '_> = if package.starts_with(STARTS[1]) {
        Box::new(XzReader::new_mem_limit(package, false, MEMORY))
    } else {
        Box::new(flate2::read::GzDecoder::new(package))
    };
    let mut files = tar::Archive::new(files.take(largest));
    // Only plain files and folders. A long name would be read into memory whatever its length, and a file with
    // holes can say that it is larger than all drives.
    let done = files.entries()?.raw(true).enumerate().try_for_each(|(n, file)| {
        let mut file = file?;
        let kind = file.header().entry_type();
        ensure!(n < MOST && (kind.is_file() || kind.is_dir()), "the package holds more than plain files");
        // (It makes the folders of a file itself, and leaves out every name that leads out of `folder`. The entry of a
        // folder could take away the right to write in it.)
        if kind.is_file() {
            file.unpack_in(folder)?;
        }
        Ok(())
    });
    if files.into_inner().limit() == 0 {
        bail!("the package is too large");
    }
    done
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
    use std::{fs, io, io::Write, os::unix::fs::PermissionsExt, path::{Path, PathBuf}, process::Command};

    use lzma_rust2::{XzOptions, XzWriter};

    use super::{ICON, LARGEST, MOST, PROGRAM, packed_beside, read, remove_folder_but, texts, unpack_into};

    /// A package with a program of 200,000 bytes, packed with gzip, and with xz.
    fn packages() -> [Vec<u8>; 2] {
        let mut files = tar::Builder::new(Vec::new());
        // (Its folder forbids everything.)
        let mut head = tar::Header::new_gnu();
        head.set_entry_type(tar::EntryType::Directory);
        head.set_size(0);
        head.set_mode(0);
        files.append_data(&mut head, "p/", io::empty()).unwrap();
        for (name, mode, bytes) in [("p/sharecrab", 0o755, vec![7; 200_000]), ("p/LICENSE", 0o644, b"free".to_vec())] {
            let mut head = tar::Header::new_gnu();
            head.set_size(bytes.len() as u64);
            head.set_mode(mode);
            files.append_data(&mut head, name, bytes.as_slice()).unwrap();
        }
        packed(&files.into_inner().unwrap())
    }

    /// With gzip, and with xz.
    fn packed(files: &[u8]) -> [Vec<u8>; 2] {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(files).unwrap();
        let mut xz = XzWriter::new(Vec::new(), XzOptions::with_preset(1)).unwrap();
        xz.write_all(files).unwrap();
        [gzip.finish().unwrap(), xz.finish().unwrap()]
    }

    /// An empty folder of its own for a test.
    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sharecrab-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn both_kinds_of_packages_are_read() {
        for package in packages() {
            let folder = folder("package");
            unpack_into(&package, &folder, LARGEST).unwrap();
            let program = folder.join("p/sharecrab");
            assert!(fs::read(&program).unwrap() == [7; 200_000]);
            assert_eq!(fs::metadata(program).unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(fs::read(folder.join("p/LICENSE")).unwrap(), b"free");
            fs::remove_dir_all(folder).unwrap();
        }
    }

    /// Packed as for a release (tools/linux/pack.sh), with a stand-in for the program.
    #[test]
    fn a_package_holds_all_that_is_installed() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let folder = folder("whole-package");
        fs::write(folder.join("program"), "program").unwrap();
        let done = Command::new("bash").arg(repo.join("tools/linux/pack.sh")).arg(folder.join("program")).arg("1.2.3").arg(&folder).output();
        let done = done.unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        let name = "sharecrab-1.2.3-linux-x86_64";
        unpack_into(&fs::read(folder.join(format!("{name}.tar.gz"))).unwrap(), &folder, LARGEST).unwrap();
        let package = folder.join(name);
        assert_eq!(read(&package, PROGRAM).unwrap(), b"program");
        assert_eq!(read(&package, ICON).unwrap(), fs::read(repo.join("assets/brand/icon.svg")).unwrap());
        let found = texts(&package).unwrap();
        assert_eq!(found.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["LICENSE", "CREDITS.md", "TRADEMARKS.md"]);
        for (name, text) in found {
            assert!(text == fs::read(repo.join(name)).unwrap(), "{name}");
            // Nothing is installed from a package that lacks one.
            let (there, away) = (package.join(name), folder.join("away"));
            fs::rename(&there, &away).unwrap();
            assert_eq!(texts(&package).unwrap_err().to_string(), format!("the package holds no {name}"));
            fs::rename(&away, &there).unwrap();
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_package_that_grows_too_large_is_refused() {
        let folder = folder("large-package");
        for package in packages() {
            let error = unpack_into(&package, &folder, 100_000).unwrap_err();
            assert_eq!(error.to_string(), "the package is too large");
            assert!(fs::metadata(folder.join("p/sharecrab")).unwrap().len() < 100_000);
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_plain_files_are_taken() {
        let folder = folder("odd-package");
        let refused = |files: Vec<u8>| {
            for package in packed(&files) {
                let error = unpack_into(&package, &folder, LARGEST).unwrap_err();
                assert_eq!(error.to_string(), "the package holds more than plain files");
            }
        };
        let entry = |kind, name: &str| {
            let mut head = tar::Header::new_gnu();
            head.set_entry_type(kind);
            head.set_path(name).unwrap();
            head.set_size(0);
            head.set_mode(0o644);
            head.set_cksum();
            head
        };
        for kind in [tar::EntryType::Symlink, tar::EntryType::Link, tar::EntryType::GNULongName, tar::EntryType::XHeader, tar::EntryType::GNUSparse] {
            refused([entry(kind, "p/sharecrab").as_bytes().as_slice(), &[0; 1024]].concat());
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        refused([entry(tar::EntryType::Regular, "a").as_bytes().repeat(MOST + 1), vec![0; 1024]].concat());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_broken_package_gives_an_error() {
        let folder = folder("broken-package");
        for package in packages() {
            for end in (0..package.len()).step_by(7) {
                // (Without its last bytes, the check sum of all, every file can still be there.)
                if unpack_into(&package[..end], &folder, LARGEST).is_ok() {
                    assert!(end + 64 > package.len(), "{end} of {}", package.len());
                }
            }
            for at in 0..package.len() {
                let mut broken = package.clone();
                broken[at] ^= 0x55;
                // (It ends, whatever comes out: `unpack` has compared the fingerprint before.)
                let _ = unpack_into(&broken, &folder, 1 << 20);
            }
        }
        fs::remove_dir_all(folder).unwrap();
    }

    /// How far back a package looks is how much memory it needs. It says so in its head.
    #[test]
    fn a_package_that_asks_for_too_much_memory_is_refused() {
        let folder = folder("greedy-package");
        let [_, package] = packages();
        // The head of the first block: its length, a zero, the number of the packing, 1, how far back.
        let (head, length) = (12, (package[12] as usize + 1) * 4);
        assert_eq!(package[head + 1..head + 4], [0, 0x21, 1]);
        let looks_back = |far: u8| {
            let mut package = package.clone();
            package[head + 4] = far;
            let mut sum = flate2::Crc::new();
            sum.update(&package[head..head + length - 4]);
            package[head + length - 4..head + length].copy_from_slice(&sum.sum().to_le_bytes());
            unpack_into(&package, &folder, LARGEST)
        };
        // 64 MiB, as much as `xz -9` takes, then 96 MiB and 4 GiB.
        looks_back(28).unwrap();
        for far in [29, 40] {
            let error = looks_back(far).unwrap_err();
            assert_eq!(error.downcast::<io::Error>().unwrap().kind(), io::ErrorKind::OutOfMemory);
        }
        fs::remove_dir_all(folder).unwrap();
    }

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
