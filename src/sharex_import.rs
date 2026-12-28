//! Bring a ShareX setup over: settings, folders, hotkeys, online destinations and history.
//! Reads ShareX's own files (ApplicationConfig.json, HotkeysConfig.json, UploadersConfig.json,
//! History.db) from this PC's ShareX folder, a ShareX folder copied from another PC, or a
//! ShareX backup file (.sxb, a zip of those files). Nothing in the ShareX folder is changed.

use crate::history::{Item, Kind, SHAREX_PATH};
use crate::settings::{codec_of, Action, Hotkey, ImageFormat, Service, Settings};
use crate::backup::MOST_IN_A_PART;
use crate::savefile::{read_at_most, when_free, SHORT_WAIT};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub mod history;
mod keep;
use history::read_history;

/// What was found in one ShareX setup.
#[derive(Default, Clone)]
pub struct Found {
    pub label: String,
    /// The ShareX folder (for a backup file: the folder it came from is unknown).
    pub folder: Option<PathBuf>,
    /// The folder isn't the one that ShareX uses on this PC: it can be a copy of somebody else's.
    pub copied: bool,
    pub app: Option<Value>,
    pub hotkeys: Option<Value>,
    pub uploaders: Option<Value>,
    /// ShareX's history: History.db, or the History.json of its older versions.
    pub history: Option<Vec<u8>>,
    /// What is there and can't be read, with why.
    pub damaged: Vec<String>,
    /// Every folder on this PC where ShareX kept saved files.
    pub locations: Vec<Location>,
}

/// One place on this PC where ShareX saved files.
#[derive(Clone, Debug)]
pub struct Location {
    pub path: PathBuf,
    /// Why it's listed: "ShareX screenshots folder", "custom folder", "hotkey folder", "from history".
    pub why: String,
    /// Only these folders in it are ShareX's: the history names the files that are right in them.
    /// (None: all of it is.)
    only: Option<Vec<PathBuf>>,
    pub files: usize,
    pub bytes: u64,
}

const MEDIA: [&str; 17] = ["png", "apng", "jpg", "jpeg", "webp", "bmp", "gif", "avif", "jxl", "mp4", "webm", "mkv", "avi", "mov", "tif", "heic", "heif"];

fn is_media(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// What one of ShareX's pictures or videos is, by its ending.
pub fn kind(file: &Path) -> Kind {
    match Kind::of(file) {
        Kind::File => Kind::Image,
        kind => kind,
    }
}

/// Files with their size and time, and the folders that couldn't be opened.
type Files = (Vec<(PathBuf, u64, std::time::SystemTime)>, Vec<PathBuf>);

/// "2 files such as X".
pub fn such_as(what: &str, all: &[PathBuf]) -> String {
    let first = all.first().map(|p| p.display().to_string()).unwrap_or_default();
    if all.len() == 1 { format!("the {what} {first}") } else { format!("{} {what}s, such as {first},", all.len()) }
}

/// Media files under a folder.
pub fn media_files(dir: &Path) -> Files {
    media_in(dir, true)
}

/// Those in a folder, and with `inside` also in all the folders in it. (Links are passed over.)
fn media_in(dir: &Path, inside: bool) -> Files {
    fn walk(d: &Path, inside: bool, out: &mut Files) {
        if out.0.len() > 1_000_000 {
            return;
        }
        let rd = match std::fs::read_dir(d) {
            Ok(rd) => rd,
            // (A folder that isn't there has nothing that is missing.)
            Err(e) => return if e.kind() != std::io::ErrorKind::NotFound { out.1.push(d.into()) },
        };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            let p = e.path();
            if md.is_dir() {
                // (ShareX can save to a whole drive: what was deleted there, and Windows' own folder, stay out.)
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if inside && !["$recycle.bin", "system volume information"].contains(&name.as_str()) && !name.starts_with(".trash") {
                    walk(&p, true, out);
                }
            } else if md.is_file() && is_media(&p) {
                out.0.push((p, md.len(), md.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }
    }
    let mut out = Files::default();
    walk(dir, inside, &mut out);
    out
}

impl Location {
    /// The pictures and videos in it that can go along.
    fn media(&self) -> Files {
        match &self.only {
            None => media_files(&self.path),
            Some(folders) => folders.iter().map(|f| media_in(f, false)).fold(Files::default(), |mut all, (files, shut)| {
                all.0.extend(files);
                all.1.extend(shut);
                all
            }),
        }
    }
}

/// Nothing but pictures and videos is in it: the folder is ShareX's, not one such as the desktop.
fn only_media(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut rd| {
        rd.all(|e| {
            e.is_ok_and(|e| {
                let system = ["desktop.ini", "thumbs.db"].iter().any(|n| e.file_name().eq_ignore_ascii_case(n));
                system || if e.file_type().is_ok_and(|t| t.is_dir()) { only_media(&e.path()) } else { is_media(&e.path()) }
            })
        })
    })
}

/// The folders of ShareX's own setting for its captures: the second is for when the first isn't there.
fn named_folders(app: &Value) -> impl Iterator<Item = PathBuf> + '_ {
    ["CustomScreenshotsPath", "CustomScreenshotsPath2"].into_iter().filter_map(|key| text(app, &[key])).filter(|p| !p.trim().is_empty()).map(|p| PathBuf::from(expand_env(&p)))
}

fn uses_them(app: &Value) -> bool {
    s(app, &["UseCustomScreenshotsPath"]).and_then(|x| x.as_bool()).unwrap_or(false)
}

/// The same when the setting is on: captures can be in both.
pub fn custom_folders(app: &Value) -> impl Iterator<Item = PathBuf> + '_ {
    named_folders(app).filter(|_| uses_them(app))
}

/// The one that ShareX saves in now. None: it uses none of its own. (None inside: it has no name.)
fn custom_folder(app: &Value) -> Option<Option<PathBuf>> {
    uses_them(app).then(|| named_folders(app).find(|p| p.is_dir()).or_else(|| named_folders(app).next()))
}

/// Find every folder ShareX stored files in: its screenshots folder, the custom folders from
/// its settings, per-hotkey folders, and the folders of files listed in its history.
pub fn find_locations(found: &Found) -> Vec<Location> {
    let mut roots: Vec<(PathBuf, String)> = Vec::new();
    let push = |p: PathBuf, why: &str, roots: &mut Vec<(PathBuf, String)>| {
        if p.is_dir() && !roots.iter().any(|(r, _)| same_path(r, &p)) {
            roots.push((p, why.to_string()));
        }
    };
    if let Some(dir) = &found.folder {
        push(dir.join("Screenshots"), "ShareX screenshots folder", &mut roots);
    }
    if let Some(app) = &found.app {
        for p in named_folders(app) {
            push(p, "custom screenshots folder", &mut roots);
        }
    }
    if let Some(hk) = &found.hotkeys {
        for h in s(hk, &["Hotkeys"]).and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            let on = s(&h, &["TaskSettings", "OverrideScreenshotsFolder"]).and_then(|x| x.as_bool()).unwrap_or(false);
            if let Some(p) = text(&h, &["TaskSettings", "ScreenshotsFolder"]).filter(|p| on && !p.trim().is_empty()) {
                push(PathBuf::from(expand_env(&p)), "hotkey folder", &mut roots);
            }
        }
    }
    // Folders of files in the history that aren't inside one of the folders above.
    let mut named: Vec<PathBuf> = Vec::new();
    if let Some(db) = &found.history {
        if let Ok(rows) = read_history(db) {
            for (r, _) in rows {
                let p = PathBuf::from(&r.path);
                if !p.is_file() {
                    continue;
                }
                named.extend(p.parent().filter(|dir| !named.iter().any(|n| n == dir)).map(PathBuf::from));
                if roots.iter().any(|(root, _)| p.starts_with(root)) {
                    continue;
                }
                if let Some(parent) = p.parent() {
                    push(parent.to_path_buf(), "from history", &mut roots);
                }
            }
        }
    }
    // A place that already leads into Sharecrab's folder (a link left by an earlier move) is
    // Sharecrab's own, not ShareX's.
    let own: Vec<_> = [crate::settings::data_dir(), crate::settings::own_screenshots()].iter().filter_map(|d| std::fs::canonicalize(d).ok()).collect();
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let sharex = found.folder.as_deref().map(real);
    let mut named: Vec<PathBuf> = named.iter().map(|n| real(n)).collect();
    named.sort();
    named.dedup();
    // Nor is one that holds Sharecrab's or ShareX's own folder, as Documents does: it can't go into itself.
    let mut roots: Vec<(PathBuf, (PathBuf, String))> = roots.into_iter().map(|r| (real(&r.0), r)).collect();
    roots.retain(|(c, _)| !own.iter().any(|o| c.starts_with(o) || o.starts_with(c)) && !sharex.as_ref().is_some_and(|s| s.starts_with(c)));
    // Nor is a folder of the person's that holds one of ShareX's, as Pictures can: that one is offered.
    let theirs: Vec<PathBuf> = roots.iter().filter(|r| r.1 .1 != "from history").map(|r| r.0.clone()).collect();
    roots.retain(|(c, r)| r.1 != "from history" || !theirs.iter().any(|t| t.starts_with(c)));
    // One inside another goes with it.
    let all: Vec<PathBuf> = roots.iter().map(|r| r.0.clone()).collect();
    let mut n = 0;
    roots.retain(|(c, _)| {
        n += 1;
        !all.iter().enumerate().any(|(m, a)| c.starts_with(a) && (c != a || m < n - 1))
    });
    roots
        .into_iter()
        .map(|(real, (path, why))| {
            // A folder that only the history names is the person's own, such as the desktop.
            let only = (why == "from history").then(|| named.iter().filter_map(|n| n.strip_prefix(&real).ok()).map(|n| path.join(n)).collect());
            let mut place = Location { path, why, only, files: 0, bytes: 0 };
            let (files, _) = place.media();
            (place.files, place.bytes) = (files.len(), files.iter().map(|f| f.1).sum());
            place
        })
        .filter(|l| l.files > 0)
        .collect()
}

/// Do two files hold the same? Read a piece at a time: recordings can be large.
fn same_contents(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let open = |p: &Path| Some((std::fs::metadata(p).ok()?.len(), std::fs::File::open(p).ok()?));
    let (Some((len, a)), Some((len_b, b))) = (open(a), open(b)) else { return false };
    let (mut x, mut y) = (Vec::new(), Vec::new());
    len == len_b
        && (0..=len / (1 << 20)).all(|_| {
            x.clear();
            y.clear();
            (&a).take(1 << 20).read_to_end(&mut x).is_ok() && (&b).take(1 << 20).read_to_end(&mut y).is_ok() && x == y
        })
}

/// Where `file` goes when it's to be `target`: beside another file of that name, never over it.
/// And whether it's there already.
fn place(file: &Path, target: PathBuf) -> (PathBuf, bool) {
    let part = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
    let (stem, ext) = (part(target.file_stem()), part(target.extension()));
    let dir = target.parent().unwrap_or(Path::new(""));
    let (mut to, mut k) = (crate::naming::fitting(&target), 1);
    while to.exists() {
        if same_contents(file, &to) {
            return (to, true);
        }
        to = crate::naming::named(dir, &stem, &format!(" ({k})"), &ext);
        k += 1;
    }
    (to, false)
}

/// Copies a file to a name that isn't in use. One that stops halfway, as on a full drive, leaves nothing.
fn copied(from: &Path, to: &Path) -> bool {
    let done = std::fs::copy(from, to).is_ok();
    if !done {
        let _ = std::fs::remove_file(to);
    } else {
        // (Windows has copied the time already. The file can be read-only, so it's opened to be read.)
        let _ = std::fs::metadata(from).and_then(|m| std::fs::File::open(to)?.set_modified(m.modified()?));
    }
    done
}

/// Moves a file to `target`, or beside another file of that name. Where it is then.
fn moved_file(p: &Path, target: PathBuf) -> Option<PathBuf> {
    let (to, there) = place(p, target);
    // Already there: drop the duplicate, unless it's the very same file seen through a link.
    // Same drive: an instant rename. Another drive: copy, then remove the original.
    let free = |what: &dyn Fn() -> std::io::Result<()>| when_free(SHORT_WAIT, crate::os::files::used, what).is_ok();
    let gone = || free(&|| std::fs::remove_file(p));
    let done = if there {
        std::fs::canonicalize(p).ok() == std::fs::canonicalize(&to).ok() || gone()
    } else {
        free(&|| std::fs::rename(p, &to)) || copied(p, &to) && {
            // (All of it is on the drive before the original goes. One that stays, as on a drive that can only be read,
            // has no second copy.)
            crate::os::files::on_drive(&to).is_ok() && gone() || {
                let _ = std::fs::remove_file(&to);
                false
            }
        }
    };
    done.then_some(to)
}

/// The same for each way to write a file's place.
fn key(p: &str) -> String {
    crate::os::files::one_name(Path::new(p.strip_prefix(r"\\?\").unwrap_or(p))).to_ascii_lowercase()
}

/// The places of a row's file in `bases`: what comes after "Screenshots" in its path, which can be one of another PC.
fn in_bases(path: &str, bases: &[PathBuf]) -> Vec<PathBuf> {
    if path.contains("://") {
        return Vec::new();
    }
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let rests = parts.iter().enumerate().filter(|(n, p)| p.eq_ignore_ascii_case("Screenshots") && n + 1 < parts.len()).map(|(n, _)| parts[n + 1..].iter().collect::<PathBuf>());
    rests.flat_map(|r| bases.iter().map(move |b| b.join(&r))).collect()
}

/// Move a folder's pictures and videos into another, renaming whole subfolders when the target
/// doesn't have them yet. Records (old, new) for every media file moved; returns what stayed.
fn move_tree(src: &Path, dst: &Path, moved: &mut Vec<(PathBuf, PathBuf)>) -> Vec<PathBuf> {
    let _ = std::fs::create_dir_all(dst);
    let mut failed = Vec::new();
    let Ok(rd) = std::fs::read_dir(src) else { return if src.exists() { vec![src.into()] } else { failed } };
    for e in rd.flatten() {
        let p = e.path();
        let target = dst.join(e.file_name());
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if !target.exists() {
                let (inside, _) = media_files(&p);
                if std::fs::rename(&p, &target).is_ok() {
                    for (f, _, _) in inside {
                        let rel = f.strip_prefix(&p).unwrap_or(&f).to_path_buf();
                        moved.push((f, target.join(rel)));
                    }
                    continue;
                }
            }
            failed.extend(move_tree(&p, &target, moved));
        } else if is_media(&p) {
            match moved_file(&p, target) {
                Some(to) => moved.push((p, to)),
                None => failed.push(p),
            }
        }
    }
    failed
}

/// Leave a folder link (junction) at `from` that opens `to`. Needs no admin rights.
fn make_junction(from: &Path, to: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(crate::os::files::system_program("cmd.exe"))
            .args(["/C", "mklink", "/J"])
            .arg(from)
            .arg(to)
            .creation_flags(0x08000000)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
            && from.exists()
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(to, from).is_ok()
    }
}

/// After moving files out, remove the folders left empty (never folders with anything in them).
fn remove_empty_dirs(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                remove_empty_dirs(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir); // fails harmlessly when not empty
}

fn same_path(a: &Path, b: &Path) -> bool {
    let name = |p: &Path| key(&p.to_string_lossy()).trim_end_matches(['/', '\\']).to_string();
    name(a) == name(b)
}

impl Found {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.app.is_some() {
            parts.push("settings & folders");
        }
        if self.hotkeys.is_some() {
            parts.push("hotkeys");
        }
        if self.uploaders.is_some() {
            parts.push("online destinations");
        }
        if self.history.is_some() {
            parts.push("history");
        }
        parts.join(", ")
    }

    pub fn is_empty(&self) -> bool {
        self.app.is_none() && self.hotkeys.is_none() && self.uploaders.is_none() && self.history.is_none()
    }
}

#[derive(Clone)]
pub struct Choices {
    pub settings: bool,
    pub hotkeys: bool,
    pub destinations: bool,
    pub history: bool,
    /// Keep saving new captures into ShareX's screenshots folder.
    pub use_folder: bool,
    /// File locations to copy or move into Sharecrab (places not listed are left where they are).
    pub transfer: Vec<(PathBuf, FileAction)>,
    /// Sharecrab's own screenshots folder (where a moved ShareX screenshots folder goes).
    pub own_folder: PathBuf,
    /// After a move, leave a link at the old place so pins, shortcuts and ShareX keep working.
    pub leave_link: bool,
    /// Where transferred files go (normally transfer_root()).
    pub dest: PathBuf,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            settings: true,
            hotkeys: true,
            destinations: true,
            history: true,
            use_folder: true,
            transfer: Vec::new(),
            own_folder: crate::settings::own_screenshots(),
            leave_link: true,
            dest: transfer_root(),
        }
    }
}

/// What to do with one place where ShareX kept files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    /// Leave the files where they are; history points at them there.
    Leave,
    /// Copy into Sharecrab; the originals stay for ShareX.
    Copy,
    /// Move into Sharecrab (a rename on the same drive: instant, no extra space). ShareX's own
    /// history will no longer find them.
    Move,
}

impl FileAction {
    pub fn label(self) -> &'static str {
        match self {
            FileAction::Leave => "Leave it there",
            FileAction::Copy => "Copy into Sharecrab",
            FileAction::Move => "Move into Sharecrab",
        }
    }
}

/// Where transferred files go: "From ShareX" in Sharecrab's screenshots folder, each in a folder by its name.
pub fn transfer_root() -> PathBuf {
    crate::settings::own_screenshots().join("From ShareX")
}

pub struct Outcome {
    pub settings: Settings,
    pub items: Vec<Item>,
    pub done: Vec<String>,
    pub skipped: Vec<String>,
    /// The settings and history it started from.
    from: (Settings, Vec<Item>),
}

/// A settings file of ShareX, when there is one.
fn json_file(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        file => file.and_then(|f| read_at_most(f, MOST_IN_A_PART)).map_err(|e| e.to_string()).and_then(as_json).map(Some).map_err(|e| unreadable(&path.file_name().unwrap_or_default().to_string_lossy(), &e)),
    }
}

fn as_json(bytes: Vec<u8>) -> Result<Value, String> {
    serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).map_err(|e| e.to_string())
}

fn unreadable(file: &str, why: &str) -> String {
    format!("{file} can't be read: {why}")
}

/// ShareX's personal folder on this PC: the one PersonalPath.cfg names, beside ShareX or in Documents\ShareX,
/// portable mode, or Documents\ShareX itself.
pub fn find_local() -> Option<PathBuf> {
    let mut installs = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(v) = std::env::var_os(var) {
            let base = PathBuf::from(v);
            installs.push(base.join("ShareX"));
            installs.push(base.join("Programs").join("ShareX"));
        }
    }
    let own: Vec<PathBuf> = crate::settings::documents_dirs().into_iter().map(|d| d.join("ShareX")).collect();
    for dir in &installs {
        if let Some(p) = named_in(dir, dir) {
            return Some(p);
        }
        if dir.join("Portable").exists() && dir.join("ShareX").join("ApplicationConfig.json").is_file() {
            return Some(dir.join("ShareX"));
        }
    }
    // (Its settings page writes it there. What is beside it then is from before the move.)
    let moved = own.iter().find_map(|dir| installs.iter().find_map(|program| named_in(dir, program)));
    moved.or_else(|| own.into_iter().find(|p| p.join("ApplicationConfig.json").is_file()))
}

/// The folder that the PersonalPath.cfg in `dir` names, when ShareX has its settings in it. (One without a drive is
/// beside the program.)
fn named_in(dir: &Path, program: &Path) -> Option<PathBuf> {
    let cfg = std::fs::read_to_string(dir.join("PersonalPath.cfg")).ok()?;
    let line = cfg.lines().next()?.trim_start_matches('\u{feff}').trim();
    let folder = program.join(Some(expand_env(line)).filter(|l| !l.is_empty())?);
    folder.join("ApplicationConfig.json").is_file().then_some(folder)
}

/// Replace %NAME% with ShareX's own names of folders and environment values (unknown names stay as they are).
fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out += &rest[..a];
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) => {
                let name = &after[..b];
                let folder = crate::os::files::named_folder(name).and_then(|f| f.into_os_string().into_string().ok());
                match folder.or_else(|| std::env::var(name).ok()) {
                    Some(v) if !name.is_empty() => out += &v,
                    _ => {
                        out.push('%');
                        out += name;
                        out.push('%');
                    }
                }
                rest = &after[b + 1..];
            }
            None => {
                out += &rest[a..];
                rest = "";
            }
        }
    }
    out + rest
}

pub fn read_folder(dir: &Path) -> Result<Found, String> {
    let mut damaged = Vec::new();
    // (ShareX keeps the old one beside the new one.)
    let history = ["History.db", "History.json"].iter().find_map(|name| match std::fs::read(dir.join(name)) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            damaged.push(unreadable(name, &e.to_string()));
            None
        }
    });
    let mut json = |name: &str| json_file(&dir.join(name)).unwrap_or_else(|e| {
        damaged.push(e);
        None
    });
    let mut f = Found {
        label: dir.display().to_string(),
        folder: Some(dir.to_path_buf()),
        app: json("ApplicationConfig.json"),
        hotkeys: json("HotkeysConfig.json"),
        uploaders: json("UploadersConfig.json"),
        history,
        damaged,
        copied: !find_local().and_then(|own| Some(std::fs::canonicalize(own).ok()? == std::fs::canonicalize(dir).ok()?)).unwrap_or(false),
        locations: Vec::new(),
    };
    if f.is_empty() {
        return Err(f.damaged.pop().unwrap_or_else(|| "no ShareX settings were found in that folder".into()));
    }
    f.locations = find_locations(&f);
    Ok(f)
}

/// A ShareX backup (.sxb) is a zip holding the same files.
pub fn read_backup(file: &Path) -> Result<Found, String> {
    let reader = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| format!("not a ShareX backup: {e}"))?;
    let mut found = Found { label: file.display().to_string(), ..Default::default() };
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else { continue };
        let Ok(name) = entry.name().map(|n| n.replace('\\', "/")) else { continue };
        let base = name.rsplit('/').next().unwrap_or("").to_string();
        // (ShareX keeps the old history beside the new one.)
        let json = ["ApplicationConfig.json", "HotkeysConfig.json", "UploadersConfig.json"].contains(&base.as_str());
        if !json && base != "History.db" && !(base == "History.json" && found.history.is_none()) {
            continue;
        }
        let read = read_at_most(entry, MOST_IN_A_PART).map_err(|e| e.to_string());
        if !json {
            match read {
                Ok(bytes) => found.history = Some(bytes),
                Err(e) => found.damaged.push(unreadable(&base, &e)),
            }
            continue;
        }
        match read.and_then(as_json) {
            Ok(v) if base == "ApplicationConfig.json" => found.app = Some(v),
            Ok(v) if base == "HotkeysConfig.json" => found.hotkeys = Some(v),
            Ok(v) => found.uploaders = Some(v),
            Err(e) => found.damaged.push(unreadable(&base, &e)),
        }
    }
    if found.is_empty() {
        return Err(found.damaged.pop().unwrap_or_else(|| "the backup holds no ShareX settings".into()));
    }
    // Files from the history that also exist on this PC.
    found.locations = find_locations(&found);
    Ok(found)
}

fn s<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for p in path {
        cur = cur.get(*p)?;
    }
    (!cur.is_null()).then_some(cur)
}

fn text(v: &Value, path: &[&str]) -> Option<String> {
    s(v, path).and_then(|x| x.as_str()).map(String::from)
}

fn flag_set(v: &Value, path: &[&str]) -> Option<Vec<String>> {
    text(v, path).map(|t| t.split(',').map(|x| x.trim().to_string()).collect())
}

/// Apply the chosen parts to a copy of the settings and history.
pub fn apply(found: &Found, ch: Choices, current: &Settings, history: &[Item]) -> Outcome {
    let mut st = current.clone();
    let mut done = Vec::new();
    let mut skipped = found.damaged.clone();
    let mut saved_in = None;
    let mut items: Vec<Item> = history.to_vec();

    if let (true, Some(app)) = (ch.settings, &found.app) {
        let t = s(app, &["DefaultTaskSettings"]).cloned().unwrap_or(Value::Null);
        if let Some(job) = flag_set(&t, &["AfterCaptureJob"]) {
            let has = |n: &str| job.iter().any(|j| j == n);
            st.copy_image = has("CopyImageToClipboard");
            st.save_image = has("SaveImageToFile");
            st.upload_image = has("UploadImageToHost");
            st.copy_file_path = has("CopyFilePathToClipboard");
            st.open_folder = has("ShowInExplorer");
            st.save_thumbnail = has("SaveThumbnailImageToFile");
            st.save_as_dialog = has("SaveImageToFileWithDialog");
            st.copy_file = has("CopyFileToClipboard");
            st.open_editor = has("AnnotateImage") || has("OpenInPhotoEditor");
            st.pin_to_screen = has("PinToScreen");
            st.quick_task_menu = has("ShowQuickTaskMenu");
            st.after_capture_window = has("ShowAfterCaptureWindow");
            st.beautify_image = has("BeautifyImage");
            st.add_effects = has("AddImageEffects");
            st.print_image = has("SendImageToPrinter");
            st.run_actions = has("PerformActions");
            st.copy_folder_path = has("CopyFolderPathToClipboard");
            st.analyze_image = has("AnalyzeImage");
            st.scan_qr = has("ScanQRCode");
            st.do_ocr = has("DoOCR");
            st.before_upload_window = has("ShowBeforeUploadWindow");
            st.delete_after_upload = has("DeleteFile");
            if let Some(w) = s(&t, &["ImageSettings", "ThumbnailWidth"]).and_then(|v| v.as_u64()).filter(|w| *w > 0) {
                st.thumbnail_width = w as u32;
            }
            // ShareX's actions (other programs run on a capture).
            if let Some(list) = s(&t, &["ExternalPrograms"]).and_then(|v| v.as_array()) {
                let actions: Vec<crate::settings::ExternalAction> = list
                    .iter()
                    .filter_map(|a| {
                        let name = a.get("Name")?.as_str()?.to_string();
                        let program = expand_env(a.get("Path")?.as_str()?);
                        let args = a.get("Args").and_then(|x| x.as_str()).unwrap_or("\"%input\"").to_string();
                        let enabled = a.get("IsActive").and_then(|x| x.as_bool()).unwrap_or(false);
                        let hidden = a.get("HiddenWindow").and_then(|x| x.as_bool()).unwrap_or(false);
                        Some(crate::settings::ExternalAction { name, program, args, enabled, hidden })
                    })
                    .collect();
                if !actions.is_empty() {
                    st.actions = actions;
                }
            }
        }
        if let Some(job) = flag_set(&t, &["AfterUploadJob"]) {
            st.copy_url = job.iter().any(|j| j == "CopyURLToClipboard");
            st.open_url = job.iter().any(|j| j == "OpenURL");
            st.shorten_url = job.iter().any(|j| j == "UseURLShortener");
            st.show_qr = job.iter().any(|j| j == "ShowQRCode");
            st.after_upload_window = job.iter().any(|j| j == "ShowAfterUploadWindow");
            st.share_url = job.iter().any(|j| j == "ShareURL");
        }
        if let Some(svc) = text(&t, &["URLSharingServiceDestination"]).and_then(|n| crate::settings::ShareService::from_sharex(&n)) {
            st.share_service = svc;
        }
        if let Some(fmt) = text(&t, &["ImageSettings", "ImageFormat"]) {
            st.image_format = match fmt.to_ascii_uppercase().as_str() {
                "JPEG" => ImageFormat::Jpeg,
                "WEBP" => ImageFormat::WebP,
                "PNG" => ImageFormat::Png,
                other => {
                    skipped.push(format!("image format {other} (kept PNG)"));
                    ImageFormat::Png
                }
            };
        }
        let num = |p: &[&str]| s(&t, p).and_then(|x| x.as_f64());
        let flag = |p: &[&str]| s(&t, p).and_then(|x| x.as_bool());
        if let Some(q) = num(&["ImageSettings", "ImageJPEGQuality"]) {
            st.jpeg_quality = q.clamp(1.0, 100.0) as u8;
        }
        // ShareX has this on by default, so nearly every setup carries it; Sharecrab keeps
        // screenshots lossless, so an import may switch it off but never on.
        if let Some(b) = flag(&["ImageSettings", "ImageAutoUseJPEG"]) {
            st.auto_jpeg &= b;
        }
        if let Some(k) = num(&["ImageSettings", "ImageAutoUseJPEGSize"]) {
            st.auto_jpeg_kb = k.max(1.0) as u32;
        }
        if let Some(b) = flag(&["ImageSettings", "ImageAutoJPEGQuality"]) {
            st.auto_jpeg_quality = b;
        }
        if let Some(b) = flag(&["CaptureSettings", "ShowCursor"]) {
            st.show_cursor = b;
        }
        if let Some(d) = num(&["CaptureSettings", "ScreenshotDelay"]) {
            st.capture_delay_secs = d.clamp(0.0, 60.0) as f32;
        }
        if let Some(f) = num(&["CaptureSettings", "ScreenRecordFPS"]) {
            st.record_fps = f.clamp(1.0, 120.0) as u32;
        }
        if let Some(f) = num(&["CaptureSettings", "GIFFPS"]) {
            st.gif_fps = f.clamp(1.0, crate::pace::MOST_RATE.into()) as u32;
        }
        if let Some(b) = flag(&["CaptureSettings", "ScreenRecordShowCursor"]) {
            st.record_cursor = b;
        }
        if let (Some(a), Some(b)) = (flag(&["CaptureSettings", "CaptureTransparent"]), flag(&["CaptureSettings", "CaptureShadow"])) {
            st.window_transparent = a && b;
        }
        if let Some(b) = flag(&["CaptureSettings", "ScreenRecordShowBar"]) {
            st.record_bar = b;
        }
        for (name, to) in [("ScreenRecordSystemAudioGain", &mut st.desktop_volume), ("ScreenRecordMicrophoneGain", &mut st.mic_volume)] {
            if let Some(g) = num(&["CaptureSettings", name]) {
                *to = (g.clamp(0.0, 4.0) * 100.0).round() as u32;
            }
        }
        if let Some(b) = flag(&["CaptureSettings", "ScreenRecordCamera"]) {
            st.webcam = b;
        }
        if let Some(w) = num(&["CaptureSettings", "ScreenRecordCameraWidthPercent"]) {
            st.webcam_width = w.clamp(5.0, 100.0) as u32;
        }
        if let Some(m) = num(&["CaptureSettings", "ScreenRecordCameraMargin"]) {
            st.webcam_margin = m.clamp(0.0, 500.0) as u32;
        }
        if flag(&["CaptureSettings", "ScreenRecordStartDelayEnabled"]) == Some(true) {
            if let Some(d) = num(&["CaptureSettings", "ScreenRecordStartDelay"]) {
                st.record_delay_secs = d.clamp(0.0, 60.0).round() as u32;
            }
        }
        if flag(&["CaptureSettings", "ScreenRecordFixedDuration"]) == Some(true) {
            if let Some(d) = num(&["CaptureSettings", "ScreenRecordDuration"]) {
                st.record_length_secs = d.clamp(0.0, 86_400.0).round() as u32;
            }
        }
        let ff = s(&t, &["CaptureSettings", "FFmpegOptions"]).cloned().unwrap_or(Value::Null);
        if let Some(c) = text(&ff, &["VideoCodec"]) {
            st.video_codec = codec_of(&c).into();
            if !["264", "265", "hevc"].iter().any(|k| c.contains(k)) {
                skipped.push(format!("video encoder {c} (recordings are {})", crate::movie::by_kind("H.264", "VP9")));
            }
        }
        if let Some(v) = text(&ff, &["GIFDither"]) {
            st.gif_dither = v;
        }
        let overridden = s(&ff, &["OverrideCLIPath"]).and_then(|x| x.as_bool()).unwrap_or(false);
        if let Some(p) = text(&ff, &["CLIPath"]).filter(|p| overridden && Path::new(p).is_file()) {
            st.ffmpeg_path = p;
        }
        let ocr = s(&t, &["CaptureSettings", "OCROptions"]).cloned().unwrap_or(Value::Null);
        // (English is what nobody chose there. It stays the system's own languages.)
        if let Some(l) = text(&ocr, &["Language"]).filter(|l| l != "en") {
            st.ocr_language = l;
        }
        if let Some(v) = s(&ocr, &["ScaleFactor"]).and_then(|x| x.as_f64()) {
            st.ocr_scale = v.clamp(1.0, 4.0) as f32;
        }
        if let Some(b) = s(&ocr, &["SingleLine"]).and_then(|x| x.as_bool()) {
            st.ocr_single_line = b;
        }
        if let Some(b) = s(&ocr, &["AutoCopy"]).and_then(|x| x.as_bool()) {
            st.ocr_auto_copy = b;
        }
        if let Some(p) = text(&t, &["UploadSettings", "NameFormatPattern"]) {
            st.name_pattern = p;
        }
        if let Some(p) = text(&t, &["UploadSettings", "NameFormatPatternActiveWindow"]) {
            st.name_pattern_window = p;
        }
        if let Some(p) = text(app, &["SaveImageSubFolderPattern"]) {
            st.subfolder_pattern = p;
        }
        done.push("capture, image, naming, recording and text-reading settings".to_string());

        if ch.use_folder {
            match custom_folder(app).unwrap_or_else(|| found.folder.as_ref().map(|f| f.join("Screenshots"))) {
                // (A folder of a Windows PC means nothing to another system.)
                Some(f) if !f.is_absolute() => skipped.push(format!("screenshots folder {} (it isn't on this PC)", f.display())),
                Some(f) => {
                    st.screenshots_folder = f.display().to_string();
                    saved_in = Some(st.screenshots_folder.clone());
                }
                None => skipped.push("screenshots folder (unknown for a backup from another PC)".into()),
            }
        }
    }

    if let (true, Some(hk)) = (ch.hotkeys, &found.hotkeys) {
        let mut list = Vec::new();
        for h in s(hk, &["Hotkeys"]).and_then(|x| x.as_array()).cloned().unwrap_or_default() {
            let job = text(&h, &["TaskSettings", "Job"]).unwrap_or_default();
            let keys = text(&h, &["HotkeyInfo", "Hotkey"]).unwrap_or_default();
            let win = s(&h, &["HotkeyInfo", "Win"]).and_then(|x| x.as_bool()).unwrap_or(false);
            let Some(action) = map_job(&job) else {
                skipped.push(format!("hotkey for \"{job}\" (not in Sharecrab yet)"));
                continue;
            };
            match parse_keys(&keys) {
                Some((key, ctrl, alt, shift)) => list.push(Hotkey { action, ctrl, alt, shift, win, key }),
                None if keys == "None" || keys.is_empty() => list.push(Hotkey { action, ctrl: false, alt: false, shift: false, win, key: 0 }),
                None => skipped.push(format!("hotkey \"{keys}\" for {job} (key not supported)")),
            }
        }
        if !list.is_empty() {
            done.push(format!("{} hotkeys", list.len()));
            // What ShareX doesn't have keeps its hotkey, without keys when ShareX uses them.
            for mut own in st.hotkeys.iter().filter(|h| Action::OWN.contains(&h.action)).cloned() {
                if list.iter().any(|h| h.combo() == own.combo()) {
                    own.key = 0;
                }
                list.push(own);
            }
            st.hotkeys = list;
        }
    }

    if ch.destinations && (found.uploaders.is_some() || found.app.is_some()) {
        let empty = Value::Null;
        let up = found.uploaders.as_ref().unwrap_or(&empty);
        let listed = s(up, &["CustomUploadersList"]).and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let read: Vec<Option<crate::settings::Uploader>> = listed
            .iter()
            .map(|c| {
                let read = crate::upload::import_sxcu(&c.to_string());
                read.map_err(|e| skipped.push(format!("custom uploader \"{}\" ({e})", text(c, &["Name"]).unwrap_or_default()))).ok()
            })
            .collect();
        // ShareX's choice is a place in its own list, with the ones that can't be used here.
        let sel = s(up, &["CustomImageUploaderSelected"]).and_then(|x| x.as_u64()).unwrap_or(0) as usize;
        let chosen = read.get(sel).cloned().flatten();
        let customs: Vec<_> = read.into_iter().flatten().collect();
        if !customs.is_empty() {
            // Nothing that was set up here is lost: one that was only typed goes into the list, and
            // one with the name of another keeps its contents under a name of its own.
            if !st.uploader.request_url.is_empty() && !st.custom_uploaders.contains(&st.uploader) {
                st.custom_uploaders.push(st.uploader.clone());
            }
            st.custom_uploaders.retain(|old| !customs.contains(old));
            for old in st.custom_uploaders.iter_mut().chain([&mut st.uploader]).filter(|old| customs.iter().any(|u| u.name == old.name && u != *old)) {
                old.name += " (before)";
            }
            // The one in use stays when the one chosen in ShareX can't be used here.
            if let Some(u) = chosen.clone().or_else(|| st.uploader.request_url.is_empty().then(|| customs[0].clone())) {
                st.uploader = u;
            }
            done.push(format!("{} custom uploader(s)", customs.len()));
            st.custom_uploaders.extend(customs);
        }
        let custom_chosen = chosen.is_some();
        if let Some(k) = text(up, &["VgymeUserKey"]).filter(|k| !k.is_empty()) {
            st.vgyme_user_key = k;
            done.push("vgy.me key".into());
        }
        if let Some(app) = &found.app {
            let image_dest = text(app, &["DefaultTaskSettings", "ImageDestination"]).unwrap_or_default();
            let file_dest = text(app, &["DefaultTaskSettings", "ImageFileDestination"]).unwrap_or_default();
            let (dest, chosen) = if image_dest == "FileUploader" {
                let is = |v: &Service| v.info().sharex_file == Some(file_dest.as_str());
                (&file_dest, Service::ALL.into_iter().find(is))
            } else {
                let is = |v: &Service| v.info().sharex_image == Some(image_dest.as_str());
                (&image_dest, Service::ALL.into_iter().find(is))
            };
            if chosen.is_none() {
                skipped.push(format!("online destination {dest} (not in Sharecrab yet; kept {})", st.service.short()));
            }
            if let Some(c) = chosen {
                if c == Service::Custom && !custom_chosen {
                    skipped.push(format!("custom uploader destination (ShareX's can't be used here; kept {})", st.service.short()));
                } else {
                    st.service = c;
                    done.push(format!("uploads go to {}", c.short()));
                    if c == Service::Imgur && st.imgur_client_id.is_empty() {
                        skipped.push("Imgur sign-in (ShareX's own Imgur key can't be reused: see Imgur in Destination settings)".into());
                    }
                }
            }
        }
    }

    let mut known: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (n, i) in items.iter().enumerate() {
        known.entry(key(&i.path)).or_insert(n);
        if let Some(from) = i.more.get(SHAREX_PATH).and_then(|f| f.as_str()) {
            known.entry(key(from)).or_insert(n);
        }
    }
    let (mut own_id, mut clock) = (crate::history::ids_beside(&items), crate::naming::clock());
    if found.folder.is_none() || found.copied {
        skipped.extend(st.only_as_in(current));
    }
    // (Not one that was left out just now.)
    if let Some(folder) = saved_in.filter(|f| *f == st.screenshots_folder) {
        done.push(format!("new captures will be saved in {folder}"));
    }
    if ch.history {
        if let Some(db) = &found.history {
            match read_history(db) {
                Ok(rows) => {
                    let (mut added, mut linked) = (0, 0);
                    let mut fresh = std::collections::HashSet::new();
                    // Where an earlier import put ShareX's screenshots, and where they are in a copied folder.
                    let earlier = [ch.own_folder.clone(), ch.dest.join("Screenshots")];
                    let copy: Vec<_> = found.folder.iter().map(|f| f.join("Screenshots")).collect();
                    for (mut r, delete) in rows {
                        let (file, was) = (PathBuf::from(&r.path), key(&r.path));
                        let there = file.is_file();
                        let here = in_bases(&r.path, &copy).into_iter().find(|p| p.is_file());
                        // (An import that was cut off had moved the file, but the history didn't get its new place.)
                        let moved = if there || here.is_some() { None } else { in_bases(&r.path, &earlier).into_iter().find(|p| p.is_file()) };
                        let here = here.or(moved.clone());
                        let same = |p: &PathBuf| {
                            let real = if there { Some(&file) } else { here.as_ref() };
                            real.is_none_or(|f| std::fs::canonicalize(p).ok() == std::fs::canonicalize(f).ok() || same_contents(p, f))
                        };
                        let at = known.get(&was).copied()
                            .or_else(|| known.get(&key(&std::fs::canonicalize(&file).ok()?.to_string_lossy())).copied())
                            .or_else(|| known.get(&key(&here.as_ref()?.to_string_lossy())).copied())
                            .or_else(|| in_bases(&r.path, &earlier).iter().find_map(|p| known.get(&key(&p.to_string_lossy())).copied().filter(|_| same(p))));
                        let at = at.unwrap_or_else(|| {
                            if let Some(p) = here.as_ref().filter(|_| !there) {
                                r.more.insert(SHAREX_PATH.into(), std::mem::replace(&mut r.path, p.to_string_lossy().into_owned()).into());
                                r.bytes = std::fs::metadata(p).map_or(0, |m| m.len());
                            }
                            r.id = own_id(r.unix);
                            items.push(Item { url: String::new(), ..r.clone() });
                            fresh.insert(items.len() - 1);
                            added += 1;
                            items.len() - 1
                        });
                        known.entry(was).or_insert(at);
                        if let Some(p) = moved.filter(|p| !items[at].exists() && known.get(&key(&p.to_string_lossy())).is_none_or(|n| *n == at)) {
                            let from = std::mem::replace(&mut items[at].path, p.to_string_lossy().into_owned());
                            items[at].more.entry(SHAREX_PATH).or_insert_with(|| from.into());
                        }
                        if let Some(p) = here {
                            known.entry(key(&p.to_string_lossy())).or_insert(at);
                        }
                        // A file can have been uploaded more than once: the newest link is the last.
                        if !r.url.is_empty() && (items[at].url.is_empty() || fresh.contains(&at)) {
                            linked += usize::from(fresh.insert(at));
                            items[at].uploaded(r.url, delete);
                        } else if delete.is_some() && items[at].url == r.url && !items[at].uploads.iter().any(|(link, key)| *link == r.url && !key.is_empty()) {
                            // (Brought over before by a version that didn't read it.)
                            items[at].uploaded(r.url, delete);
                        }
                    }
                    done.push(format!("history: {added} added, {linked} online links filled in"));
                }
                Err(e) => skipped.push(format!("history ({e})")),
            }
        }
    }

    // Copy every saved file from the checked locations, keeping their subfolders; history
    // entries follow the copies, and files missing from the history are added. Originals stay.
    let target_root = ch.dest.clone();
    let sharex_shots = found.folder.as_ref().map(|f| f.join("Screenshots"));
    let mut used: Vec<String> = Vec::new();
    let mut moved_to: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (loc, action) in &ch.transfer {
        // (Such as on a drive that was taken out since the question came.)
        if !loc.exists() {
            skipped.push(format!("files from {}: it isn't there any more", loc.display()));
            continue;
        }
        let moving = *action == FileAction::Move;
        // Moving ShareX's own screenshots folder is like renaming it: its month folders go
        // straight into Sharecrab's screenshots folder. Everything else goes under "From ShareX".
        let dest_base = if moving && sharex_shots.as_ref().is_some_and(|s| same_path(s, loc)) {
            ch.own_folder.clone()
        } else {
            let mut name = crate::naming::sanitize_input(&loc.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Files".into()));
            if name.is_empty() {
                name = "Files".into();
            }
            // Two different locations with the same folder name get separate folders.
            let mut unique = name.clone();
            let mut n = 2;
            while used.iter().any(|u| u.eq_ignore_ascii_case(&unique)) {
                unique = format!("{name} ({n})");
                n += 1;
            }
            used.push(unique.clone());
            target_root.join(&unique)
        };
        let place_of = found.locations.iter().find(|l| l.path == *loc);
        let (listed, shut) = place_of.map_or_else(|| media_files(loc), Location::media);
        let mut pairs: Vec<(PathBuf, PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut failed: Vec<PathBuf> = Vec::new();
        let mut renamed_whole = false;
        if !moving || !crate::os::files::one_drive(loc, &dest_base) {
            let new = |p: &Path| !p.strip_prefix(loc).is_ok_and(|rel| dest_base.join(rel).exists());
            let needed: u64 = listed.iter().filter(|(p, _, _)| new(p)).map(|f| f.1).sum();
            if let Err(why) = crate::savefile::has_room(&dest_base, needed + crate::savefile::LEAST_ROOM) {
                skipped.push(format!("files from {}: {why}", loc.display()));
                continue;
            }
        }
        // A folder that only the history names is the person's own: just its pictures and videos go.
        let whole = place_of.is_none_or(|l| l.only.is_none())
            && (sharex_shots.as_ref().is_some_and(|s| same_path(s, loc)) || only_media(loc));
        if moving && whole {
            // Rename folders rather than making new ones: the whole folder when the new place
            // is free, otherwise folder by folder, and file by file only where both have it.
            let info: std::collections::HashMap<PathBuf, (u64, std::time::SystemTime)> =
                listed.iter().map(|(p, l, m)| (p.clone(), (*l, *m))).collect();
            let mut moved = Vec::new();
            renamed_whole = !dest_base.exists() && {
                if let Some(parent) = dest_base.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::rename(loc, &dest_base).is_ok()
            };
            if renamed_whole {
                for (src, _, _) in &listed {
                    let rel = src.strip_prefix(loc).unwrap_or(src);
                    moved.push((src.clone(), dest_base.join(rel)));
                }
            } else {
                failed.extend(move_tree(loc, &dest_base, &mut moved));
            }
            for (src, dst) in moved {
                if let Some((len, modified)) = info.get(&src) {
                    pairs.push((src, dst, *len, *modified));
                }
            }
        } else {
            for (src, len, modified) in &listed {
                let rel = src.strip_prefix(loc).map(|r| r.to_path_buf()).unwrap_or_else(|_| PathBuf::from(src.file_name().unwrap_or_default()));
                let dst = dest_base.join(&rel);
                if let Some(d) = dst.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let done = if moving {
                    moved_file(src, dst)
                } else {
                    let (dst, there) = place(src, dst);
                    (there || copied(src, &dst)).then_some(dst)
                };
                match done {
                    Some(dst) => pairs.push((src.clone(), dst, *len, *modified)),
                    None => failed.push(src.clone()),
                }
            }
        }
        let (mut copied, mut added) = (0usize, 0usize);
        for (src, dst, len, modified) in pairs {
            copied += 1;
            let src_s = src.to_string_lossy().into_owned();
            let dst_s = dst.to_string_lossy().into_owned();
            // (One that was changed here since, or another picture that had this place, stays what it is.)
            let other = |i: &Item| key(&i.path) != key(&src_s) && Path::new(&i.path).is_file() && !same_contents(Path::new(&i.path), &dst);
            if let Some(&n) = known.get(&key(&src_s)).filter(|n| !other(&items[**n])).or_else(|| known.get(&key(&dst_s))) {
                items[n].path = dst_s;
                items[n].more.entry(SHAREX_PATH).or_insert_with(|| src_s.into());
            } else if ch.history {
                let unix = modified.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                known.insert(key(&src_s), items.len());
                known.insert(key(&dst_s), items.len());
                items.push(Item {
                    id: own_id(unix),
                    kind: kind(&dst),
                    path: dst_s,
                    time: clock(modified).text(),
                    unix,
                    url: String::new(),
                    uploads: Vec::new(),
                    source: "ShareX".into(),
                    width: 0,
                    height: 0,
                    bytes: len,
                    window: String::new(),
                    more: [(SHAREX_PATH.to_string(), src_s.into())].into_iter().collect(),
                });
                added += 1;
            }
        }
        if moving {
            // Other files that went along with their folder.
            for it in items.iter_mut() {
                let Ok(rel) = Path::new(&it.path).strip_prefix(loc) else { continue };
                let to = dest_base.join(rel);
                if !it.exists() && to.is_file() {
                    let from = std::mem::replace(&mut it.path, to.to_string_lossy().into_owned());
                    it.more.entry(SHAREX_PATH).or_insert_with(|| from.into());
                }
            }
        }
        let verb = if moving { "moved" } else { "copied" };
        let mut line = format!("{copied} file{} {verb} from {} to {}", crate::plaintext::s_of(copied), loc.display(), dest_base.display());
        if added > 0 {
            let were = if added == 1 { ["wasn't", "was"] } else { ["weren't", "were"] };
            line += &format!(" ({added} {} in the history and {} added)", were[0], were[1]);
        }
        done.push(line);
        // (With a folder that moves whole they go along, or `failed` has them.)
        if !shut.is_empty() && !(moving && whole) {
            skipped.push(format!("{} couldn't be opened", such_as("folder", &shut)));
        }
        if !failed.is_empty() {
            skipped.push(format!("{} couldn't be {verb}", such_as("file", &failed)));
        }
        if moving {
            if renamed_whole {
                done.push(format!("{} was renamed to {} (no new folder, no extra space)", loc.display(), dest_base.display()));
            } else if whole {
                remove_empty_dirs(loc);
            }
            // A link at the old place keeps pinned folders, shortcuts and ShareX itself working.
            if ch.leave_link && !whole {
                skipped.push(format!("link at {} (the folder stays, as it isn't only ShareX's)", loc.display()));
            } else if ch.leave_link {
                if loc.exists() {
                    skipped.push(format!(
                        "link at {} (other files are still there, so the folder stays; pins to it still open it)",
                        loc.display()
                    ));
                } else if make_junction(loc, &dest_base) {
                    done.push(format!("{} now leads to {} (pins and shortcuts keep working)", loc.display(), dest_base.display()));
                } else {
                    skipped.push(format!("link at {} (couldn't be made; re-pin the new folder)", loc.display()));
                }
            }
            moved_to.push((loc.clone(), dest_base.clone()));
        }
    }

    // If new captures were set to go into a folder that has just been moved, follow it.
    if let Some(cur) = (!st.screenshots_folder.is_empty()).then(|| PathBuf::from(&st.screenshots_folder)) {
        if let Some((_, to)) = moved_to.iter().find(|(from, _)| same_path(from, &cur)) {
            st.screenshots_folder = if same_path(to, &ch.own_folder) { String::new() } else { to.display().to_string() };
            done.push(format!("new captures will be saved in {}", to.display()));
        }
    }

    // A folder that only leads to Sharecrab's own (a link left at ShareX's old place): own path.
    if !st.screenshots_folder.is_empty() && crate::settings::leads_to_own_screenshots(Path::new(&st.screenshots_folder)) {
        st.screenshots_folder.clear();
    }

    st.sharex_import_asked = true;
    items.sort_by_key(|i| std::cmp::Reverse(i.unix));
    Outcome { settings: st, items, done, skipped, from: (current.clone(), history.to_vec()) }
}

fn map_job(job: &str) -> Option<Action> {
    Some(match job {
        "RectangleRegion" => Action::Region,
        "RectangleTransparent" => Action::RegionLive,
        "CustomRegion" => Action::CustomRegion,
        "PrintScreen" => Action::Fullscreen,
        "ActiveWindow" | "CustomWindow" => Action::ActiveWindow,
        "ActiveMonitor" => Action::ActiveMonitor,
        "LastRegion" => Action::LastRegion,
        "ScreenRecorder" | "StartScreenRecorder" => Action::RecordVideo,
        "ScreenRecorderGIF" | "StartScreenRecorderGIF" => Action::RecordGif,
        "ScreenRecorderActiveWindow" => Action::RecordActiveWindow,
        "ScreenRecorderGIFActiveWindow" => Action::RecordGifActiveWindow,
        "ScreenRecorderCustomRegion" => Action::RecordCustomRegion,
        "ScreenRecorderGIFCustomRegion" => Action::RecordGifCustomRegion,
        "UploadURL" => Action::UploadUrl,
        "ToggleTrayMenu" => Action::TrayMenu,
        "ScrollingCapture" => Action::ScrollingCapture,
        "Ruler" => Action::Ruler,
        "ClassicRuler" => Action::RulerBar,
        "AnalyzeImage" => Action::AnalyzeImage,
        "StopUploads" => Action::StopUploads,
        "MonitorTest" => Action::MonitorTest,
        "ToggleActionsToolbar" => Action::ActionsToolbar,
        "PinToScreenFromScreen" => Action::PinRegion,
        "MouseHighlighter" => Action::MouseHighlighter,
        "StopScreenRecording" => Action::StopRecording,
        "AbortScreenRecording" => Action::AbortRecording,
        "PauseScreenRecording" => Action::PauseRecording,
        "PinToScreenFromClipboard" => Action::PinClipboard,
        "PinToScreenCloseAll" => Action::ClosePins,
        "ActiveWindowTopMost" => Action::TopMost,
        "ActiveWindowBorderless" => Action::Borderless,
        "BorderlessWindow" => Action::BorderlessPicker,
        "VideoConverter" => Action::VideoConverter,
        "DisableHotkeys" => Action::DisableHotkeys,
        "OpenHistory" => Action::OpenHistory,
        "OpenImageHistory" => Action::OpenImageHistory,
        "ImageEditor" => Action::OpenEditor,
        "ImageResizer" | "ImageConverter" | "ImageCombiner" | "ImageSplitter" | "ImageWatermark" | "ImageThumbnailer" | "ImageEffects"
        | "ImageBeautifier" | "ImageComparer" | "IconConverter" | "HashCheck" | "Metadata" | "StripMetadata" | "IndexFolder" => Action::OpenTools,
        "ExitShareX" => Action::Exit,
        "ClipboardUpload" => Action::UploadClipboard,
        "ClipboardUploadWithContentViewer" => Action::ClipboardPreview,
        "OpenMainWindow" => Action::OpenMainWindow,
        "OpenScreenshotsFolder" => Action::OpenScreenshotsFolder,
        "OCR" => Action::Ocr,
        "ScreenColorPicker" => Action::ColorPicker,
        "QRCodeDecodeFromScreen" | "QRCodeScanRegion" => Action::QrScan,
        "AutoCapture" | "StartAutoCapture" | "StopAutoCapture" => Action::AutoCapture,
        _ => return None,
    })
}

/// Which Sharecrab action a ShareX action becomes (for the comparison's checks).
#[cfg(all(test, windows))]
pub fn map_job_pub(job: &str) -> Option<Action> {
    map_job(job)
}

/// The person's ShareX hotkeys: how many Sharecrab can do, how many there are, and the
/// ShareX actions it can't do.
#[cfg(windows)]
pub fn hotkey_coverage(found: &Found) -> (usize, usize, Vec<String>) {
    let Some(hk) = &found.hotkeys else {
        return (0, 0, Vec::new());
    };
    let mut missing = Vec::new();
    let mut total = 0;
    for h in s(hk, &["Hotkeys"]).and_then(|x| x.as_array()).cloned().unwrap_or_default() {
        let job = text(&h, &["TaskSettings", "Job"]).unwrap_or_default();
        if job.is_empty() || job == "None" {
            continue;
        }
        total += 1;
        if map_job(&job).is_none() {
            missing.push(job);
        }
    }
    (total - missing.len(), total, missing)
}

/// .NET Keys text such as "PrintScreen, Control" or "D5, Shift, Alt" → (virtual key, ctrl, alt, shift).
pub fn parse_keys(s: &str) -> Option<(u32, bool, bool, bool)> {
    let (mut key, mut ctrl, mut alt, mut shift) = (0u32, false, false, false);
    for part in s.split(',').map(|p| p.trim()) {
        match part {
            "Control" => ctrl = true,
            "Alt" => alt = true,
            "Shift" => shift = true,
            "None" | "" => {}
            k => key = vk_of(k)?,
        }
    }
    (key != 0).then_some((key, ctrl, alt, shift))
}

fn vk_of(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    Some(match name {
        "PrintScreen" | "Snapshot" => 0x2C,
        "Pause" => 0x13,
        "Scroll" => 0x91,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" | "Prior" => 0x21,
        "PageDown" | "Next" => 0x22,
        _ if b.len() == 1 && b[0].is_ascii_uppercase() => b[0] as u32,
        _ if b.len() == 2 && b[0] == b'D' && b[1].is_ascii_digit() => b[1] as u32,
        _ if b.len() >= 2 && b[0] == b'F' => {
            let n: u32 = name[1..].parse().ok()?;
            if (1..=24).contains(&n) {
                0x6F + n
            } else {
                return None;
            }
        }
        _ if name.starts_with("NumPad") => 0x60 + name[6..].parse::<u32>().ok().filter(|d| *d <= 9)?,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_not_there_is_not_shut() {
        let none = std::env::temp_dir().join(format!("sharecrab-none-{:x}", crate::naming::random_u64()));
        assert!(media_files(&none).1.is_empty());
    }

    /// On Windows both slashes are alike, on Linux \\ is a letter like any other.
    #[test]
    fn a_place_is_one_with_either_slash() {
        assert_eq!(key("C:/Shots/a.png") == key(r"\\?\C:\shots\A.png"), cfg!(windows));
        assert_eq!(same_path(Path::new("C:/Shots/"), Path::new(r"c:\shots")), cfg!(windows));
        assert!(same_path(Path::new("/home/shots/"), Path::new("/home/shots")));
        assert!(!same_path(Path::new("/home/shots"), Path::new("/home/shots2")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_keeps_its_time() {
        let from = std::env::temp_dir().join(format!("sharecrab-time-{}.png", crate::naming::random_u64()));
        let to = from.with_extension("copy.png");
        std::fs::write(&from, b"png").unwrap();
        let taken = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options().write(true).open(&from).unwrap().set_modified(taken).unwrap();
        let read_only = |file: &Path| {
            let mut can = file.metadata().unwrap().permissions();
            can.set_readonly(true);
            std::fs::set_permissions(file, can).unwrap();
        };
        read_only(&from);
        assert!(copied(&from, &to));
        assert_eq!(to.metadata().unwrap().modified().unwrap(), taken);
        [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_stays_has_no_copy() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("sharecrab-stays-{:x}", crate::naming::random_u64()));
        let (shut, to) = (base.join("shut"), base.join("a.png"));
        std::fs::create_dir_all(&shut).unwrap();
        std::fs::write(shut.join("a.png"), b"png").unwrap();
        let may = |mode| std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode)).unwrap();
        may(0o555);
        // (An administrator can write there all the same.)
        let kept_out = std::fs::write(shut.join("x"), b"").is_err();
        let moved = moved_file(&shut.join("a.png"), to.clone());
        may(0o755);
        assert!(!kept_out || moved.is_none() && shut.join("a.png").exists() && !to.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn half_a_copy_is_not_kept() {
        let to = std::env::temp_dir().join(format!("sharecrab-half-{}.png", crate::naming::random_u64()));
        // (It can be opened, but nothing is at its beginning.)
        assert!(!copied(Path::new("/proc/self/mem"), &to) && !to.exists());
        assert!(copied(Path::new("/proc/self/maps"), &to) && to.exists());
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn deleted_pictures_stay_deleted() {
        let d = std::env::temp_dir().join(format!("sharecrab-bin-{:x}", crate::naming::random_u64()));
        for (folder, file) in [("$RECYCLE.BIN/S-1", "a.png"), (".Trash-1000/files", "b.png"), ("2026-12", "c.png")] {
            std::fs::create_dir_all(d.join(folder)).unwrap();
            std::fs::write(d.join(folder).join(file), b"png").unwrap();
        }
        let found = media_files(&d).0;
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(found.len(), 1);
    }

    /// A damaged settings file is said, a missing one isn't.
    #[test]
    fn a_damaged_file_in_the_folder() {
        let d = std::env::temp_dir().join(format!("sharecrab-imp-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("ApplicationConfig.json"), "\u{feff}{}").unwrap();
        assert!(json_file(&d.join("ApplicationConfig.json")).unwrap().is_some());
        assert!(json_file(&d.join("HotkeysConfig.json")).unwrap().is_none());
        std::fs::write(d.join("HotkeysConfig.json"), "{\"half\":").unwrap();
        assert!(json_file(&d.join("HotkeysConfig.json")).unwrap_err().starts_with("HotkeysConfig.json can't be read"));
        assert!(!copied(&d, &d.join("copy")) && !d.join("copy").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keys() {
        assert_eq!(parse_keys("PrintScreen, Control"), Some((0x2C, true, false, false)));
        assert_eq!(parse_keys("PrintScreen, Shift, Control"), Some((0x2C, true, false, true)));
        assert_eq!(parse_keys("D5, Alt"), Some((0x35, false, true, false)));
        assert_eq!(parse_keys("F12"), Some((0x7B, false, false, false)));
        assert_eq!(parse_keys("None"), None);
    }

    /// Reads this PC's real ShareX setup (if there is one); nothing is written.
    #[test]
    fn reads_local_sharex() {
        let Some(dir) = find_local() else { return };
        let found = read_folder(&dir).unwrap();
        let out = apply(&found, Choices::default(), &Settings::default(), &[]);
        assert!(!out.settings.hotkeys.is_empty());
        if found.history.is_some() {
            assert!(!out.items.is_empty(), "history rows: {:?}", out.skipped);
            assert!(out.items.iter().all(|i| !i.time.is_empty()));
        }
        eprintln!("done: {:?}\nskipped: {:?}\nitems: {}", out.done, out.skipped, out.items.len());
    }

    /// Finds file places and copies a ticked one (in a throwaway folder).
    #[test]
    fn transfers_locations() {
        let base = std::env::temp_dir().join(format!("sharecrab-test-{}", crate::naming::random_u64()));
        let sx = base.join("ShareX");
        let month = sx.join("Screenshots").join("2026-11");
        let other = base.join("Elsewhere");
        std::fs::create_dir_all(&month).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(month.join("a.png"), b"png-a").unwrap();
        std::fs::write(month.join("b.mp4"), b"video").unwrap();
        std::fs::write(month.join("notes.txt"), b"not media").unwrap();
        std::fs::write(other.join("c.jpg"), b"jpg-c").unwrap();
        let app = serde_json::json!({"UseCustomScreenshotsPath": false, "CustomScreenshotsPath2": other.display().to_string()});
        let mut found = Found { folder: Some(sx.clone()), app: Some(app), ..Default::default() };
        found.locations = find_locations(&found);
        assert_eq!(found.locations.len(), 2);
        let shots = found.locations.iter().find(|l| l.path.ends_with("Screenshots")).unwrap();
        assert_eq!(shots.files, 2);
        let mut ch = Choices::default();
        ch.dest = base.join("Sharecrab");
        ch.own_folder = base.join("OwnShots");
        ch.transfer = vec![(sx.join("Screenshots"), FileAction::Copy)];
        let out = apply(&found, ch, &Settings::default(), &[]);
        assert!(base.join("Sharecrab").join("Screenshots").join("2026-11").join("a.png").is_file());
        assert!(base.join("Sharecrab").join("Screenshots").join("2026-11").join("b.mp4").is_file());
        assert!(!base.join("Sharecrab").join("Elsewhere").exists());
        assert_eq!(out.items.len(), 2);
        assert!(month.join("a.png").is_file(), "originals are kept");

        // Moving ShareX's screenshots folder = renaming it into Sharecrab's own folder.
        let mut ch = Choices::default();
        ch.dest = base.join("Sharecrab");
        ch.own_folder = base.join("OwnShots");
        ch.transfer = vec![(sx.join("Screenshots"), FileAction::Move), (other.clone(), FileAction::Leave)];
        let mut s0 = Settings::default();
        s0.screenshots_folder = sx.join("Screenshots").display().to_string();
        let out = apply(&found, ch, &s0, &out.items);
        let own = base.join("OwnShots");
        assert!(own.join("2026-11").join("a.png").is_file());
        assert!(own.join("2026-11").join("notes.txt").is_file(), "a rename takes the whole folder");
        assert!(other.join("c.jpg").is_file(), "left in place");
        assert_eq!(out.settings.screenshots_folder, "", "new captures follow the moved folder");
        assert!(out.items.iter().any(|i| i.path.contains("OwnShots") && i.path.ends_with("a.png")));
        // The old place is now a link to the new one: pins and ShareX still open it.
        let old = sx.join("Screenshots");
        assert_eq!(std::fs::canonicalize(&old).unwrap(), std::fs::canonicalize(&own).unwrap());
        assert!(month.join("a.png").is_file(), "reachable through the old path");
        assert!(out.done.iter().any(|d| d.contains("renamed")), "{:?}", out.done);

        // Merging into a Sharecrab folder that already has files: folder by folder, no link.
        let sx2 = base.join("ShareX2");
        std::fs::create_dir_all(sx2.join("Screenshots").join("2026-11")).unwrap();
        std::fs::create_dir_all(sx2.join("Screenshots").join("2026-10")).unwrap();
        std::fs::write(sx2.join("Screenshots").join("2026-11").join("d.png"), b"png-d").unwrap();
        std::fs::write(sx2.join("Screenshots").join("2026-11").join("a.png"), b"different").unwrap();
        std::fs::write(sx2.join("Screenshots").join("2026-10").join("e.png"), b"png-e").unwrap();
        let found2 = Found { folder: Some(sx2.clone()), app: Some(serde_json::json!({})), ..Default::default() };
        let mut ch = Choices::default();
        ch.own_folder = own.clone();
        ch.dest = base.join("Sharecrab");
        ch.leave_link = false;
        ch.transfer = vec![(sx2.join("Screenshots"), FileAction::Move)];
        // As long as the one that's there, and another picture.
        std::fs::write(sx2.join("Screenshots").join("2026-11").join("b.mp4"), b"viDeo").unwrap();
        let out2 = apply(&found2, ch, &Settings::default(), &[]);
        let read = |n: &str| std::fs::read(own.join("2026-11").join(n)).unwrap();
        assert_eq!((read("b.mp4"), read("b (1).mp4")), (b"video".to_vec(), b"viDeo".to_vec()), "same name and size: both kept");
        assert!(own.join("2026-11").join("d.png").is_file());
        assert!(own.join("2026-11").join("a (1).png").is_file(), "same name, different file: both kept");
        assert!(own.join("2026-10").join("e.png").is_file(), "a month folder that wasn't there is renamed over");
        assert!(!sx2.join("Screenshots").exists(), "emptied folders are tidied away");
        assert_eq!(out2.items.len(), 4);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A ShareX folder with a history of these rows (file, time, link), and pictures of these names in Screenshots.
    fn sharex(base: &Path, rows: &[(&str, &str, &str)], pictures: &[&str]) -> Found {
        let folder = base.join("ShareX");
        std::fs::create_dir_all(&folder).unwrap();
        for name in pictures {
            let file = folder.join("Screenshots").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, name).unwrap();
        }
        let db = folder.join("History.db");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE History (Id INTEGER PRIMARY KEY, FileName TEXT, FilePath TEXT, DateTime TEXT, Type TEXT, Host TEXT, URL TEXT, ThumbnailURL TEXT, DeletionURL TEXT, ShortenedURL TEXT, Tags TEXT)").unwrap();
        for (file, time, link) in rows {
            c.execute("INSERT INTO History (FilePath, DateTime, Type, URL) VALUES (?1, ?2, 'Image', ?3)", [file, time, link]).unwrap();
        }
        drop(c);
        read_folder(&folder).unwrap()
    }

    fn choose(base: &Path, transfer: Vec<(PathBuf, FileAction)>, leave_link: bool) -> Choices {
        let own_folder = base.join("Own");
        Choices { transfer, leave_link, dest: own_folder.join("From ShareX"), own_folder, ..Default::default() }
    }

    /// Bringing the same setup over again adds nothing, whatever was done with its files, on this PC or from another one.
    #[test]
    fn each_picture_comes_once_with_its_links() {
        let actions = [FileAction::Leave, FileAction::Copy, FileAction::Move];
        for (first, second, link, other_pc) in actions.iter().flat_map(|a| actions.iter().map(move |b| (*a, *b))).flat_map(|(a, b)| [(a, b, true, false), (a, b, false, false), (a, b, true, true), (a, b, false, true)]) {
            let what = format!("{first:?}, {second:?}, link {link}, other PC {other_pc}");
            let base = std::env::temp_dir().join(format!("sharecrab-again-{}", crate::naming::random_u64()));
            let shots = base.join("ShareX").join("Screenshots");
            let path = |name: &str| if other_pc { format!(r"C:\Users\Me\Documents\ShareX\Screenshots\2026-11\{name}") } else { shots.join("2026-11").join(name).to_string_lossy().into_owned() };
            let (a, b) = (path("a.png"), path("b.png"));
            let time = "2026-11-03T12:18:00.0000000+01:00";
            let rows = [(a.as_str(), time, "https://i.test/1"), (b.as_str(), time, ""), (a.as_str(), time, "https://i.test/2"), ("", time, "https://i.test/text")];
            let found = sharex(&base, &rows, &["2026-11/a.png", "2026-11/b.png", "2026-11/c.png"]);
            let mut items = Vec::new();
            for action in [first, second] {
                let transfer = if shots.exists() { vec![(shots.clone(), action)] } else { Vec::new() };
                let mut out = apply(&found, choose(&base, transfer, link), &Settings::default(), &items);
                out.onto(&Settings::default(), &items);
                items = out.items;
                let of = |name: &str| items.iter().filter(|i| i.path.ends_with(name)).collect::<Vec<_>>();
                // (Left where it is, one that isn't in ShareX's history isn't in this one.)
                let listed = 3 + usize::from(!of("c.png").is_empty());
                assert!(items.len() == listed && of("a.png").len() == 1 && of("b.png").len() == 1, "{what}: {items:#?}");
                let a = of("a.png")[0];
                assert!(a.exists() && a.bytes > 0 && a.url == "https://i.test/2" && a.uploads.len() == 2, "{what}: {a:?}");
            }
            std::fs::remove_dir_all(&base).unwrap();
        }
    }

    /// A picture that was edited in Sharecrab stays in the history when ShareX is brought over again.
    #[test]
    fn an_edited_picture_stays() {
        for again in [FileAction::Copy, FileAction::Move] {
            let base = std::env::temp_dir().join(format!("sharecrab-edited-{}", crate::naming::random_u64()));
            let shots = base.join("ShareX").join("Screenshots");
            let a = shots.join("a.png").to_string_lossy().into_owned();
            let found = sharex(&base, &[(&a, "2026-11-03T12:18:00.0000000+01:00", "https://i.test/1")], &["a.png"]);
            let first = apply(&found, choose(&base, vec![(shots.clone(), FileAction::Copy)], true), &Settings::default(), &[]).items;
            let mine = PathBuf::from(&first[0].path);
            std::fs::write(&mine, "edited").unwrap();
            let mut out = apply(&found, choose(&base, vec![(shots.clone(), again)], true), &Settings::default(), &first);
            out.onto(&Settings::default(), &first);
            let items = out.items;
            assert!(items.iter().any(|i| Path::new(&i.path) == mine), "{again:?}: {items:#?}");
            assert_eq!(items.len(), 2, "the edited one and the original");
            std::fs::remove_dir_all(&base).unwrap();
        }
    }

    /// The person's own folders aren't ShareX's: one that holds Sharecrab or ShareX isn't offered, and only the
    /// pictures of another one go.
    #[test]
    fn other_things_of_the_person_stay() {
        let base = std::env::temp_dir().join(format!("sharecrab-stay-{}", crate::naming::random_u64()));
        let downloads = base.join("Downloads");
        std::fs::create_dir_all(downloads.join("empty")).unwrap();
        for name in ["p.png", "tax.pdf"] {
            std::fs::write(downloads.join(name), name).unwrap();
        }
        std::fs::write(base.join("letter.png"), "letter").unwrap();
        let (p, letter) = (downloads.join("p.png").to_string_lossy().into_owned(), base.join("letter.png").to_string_lossy().into_owned());
        let time = "2026-11-03T12:18:00.0000000+01:00";
        let found = sharex(&base, &[(&p, time, ""), (&letter, time, "")], &["a.png"]);
        let places: Vec<_> = found.locations.iter().map(|l| l.path.clone()).collect();
        assert_eq!(places, [base.join("ShareX").join("Screenshots"), downloads.clone()]);
        let out = apply(&found, choose(&base, vec![(downloads.clone(), FileAction::Move)], true), &Settings::default(), &[]);
        let there = base.join("Own").join("From ShareX").join("Downloads").join("p.png");
        assert!(there.is_file() && !downloads.join("p.png").exists() && downloads.join("tax.pdf").is_file() && downloads.join("empty").is_dir());
        assert_eq!(out.items.iter().filter(|i| Path::new(&i.path) == there).count(), 1);
        std::fs::remove_dir_all(&base).unwrap();

        // ShareX's own folder can be one in ordinary use, or be in a folder of the person's.
        let desktop = base.join("Desktop");
        std::fs::create_dir_all(desktop.join("ShareX")).unwrap();
        std::fs::create_dir_all(desktop.join("Project")).unwrap();
        for name in ["cat.png", "ShareX/a.png", "tax.pdf", "Project/main.c"] {
            std::fs::write(desktop.join(name), name).unwrap();
        }
        let cat = desktop.join("cat.png").to_string_lossy().into_owned();
        let mut found = sharex(&base, &[(&cat, time, "")], &[]);
        for (custom, there) in [(desktop.join("ShareX"), "ShareX/a.png"), (desktop.clone(), "Desktop/cat.png")] {
            found.app = Some(serde_json::json!({ "UseCustomScreenshotsPath": true, "CustomScreenshotsPath": custom }));
            found.locations = find_locations(&found);
            let places: Vec<_> = found.locations.iter().map(|l| l.path.clone()).collect();
            assert_eq!(places, [custom.clone()]);
            apply(&found, choose(&base, vec![(custom, FileAction::Move)], true), &Settings::default(), &[]);
            assert!(base.join("Own").join("From ShareX").join(there).is_file(), "{there}");
            assert!(["tax.pdf", "Project/main.c"].iter().all(|f| desktop.join(f).is_file()));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A folder that only the history names is the person's own: what ShareX never had a file beside
    /// isn't counted and doesn't go along, and it is said why no link is left there.
    #[test]
    fn a_folder_that_only_the_history_names_keeps_the_rest() {
        let base = std::env::temp_dir().join(format!("sharecrab-desk-{}", crate::naming::random_u64()));
        let file = |name: &str| {
            let file = base.join("Desktop").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, name).unwrap();
            file
        };
        let (shot, deep, family) = (file("shot.png"), file("Work/Shots/deep.png"), file("Family/2019/child.jpg"));
        let time = "2026-11-03T12:18:00.0000000+01:00";
        for at in 0..2 {
            // (Whichever comes first in the history.)
            let mut rows = [(shot.to_str().unwrap(), time, ""), (deep.to_str().unwrap(), time, "")];
            rows.rotate_left(at);
            let _ = std::fs::remove_dir_all(base.join("ShareX"));
            let found = sharex(&base, &rows, &[]);
            assert_eq!((found.locations.len(), found.locations[0].files), (1, 2), "{:?}", found.locations);
        }
        let found = sharex(&base.join("again"), &[(deep.to_str().unwrap(), time, ""), (shot.to_str().unwrap(), time, "")], &[]);
        let out = apply(&found, choose(&base, vec![(base.join("Desktop"), FileAction::Move)], true), &Settings::default(), &[]);
        assert!(!shot.exists() && !deep.exists() && family.exists());
        assert!(out.items.len() == 2 && out.items.iter().all(|i| i.exists()));
        assert!(out.skipped.iter().any(|s| s.starts_with("link at")), "{:?}", out.skipped);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The host's page that deletes an upload comes along, also to an entry that was brought over
    /// without it, and a file that Sharecrab moved since is still known.
    #[test]
    fn delete_pages_come_along() {
        let base = std::env::temp_dir().join(format!("sharecrab-del-{}", crate::naming::random_u64()));
        let shot = base.join("ShareX").join("Screenshots").join("a.png");
        let mut found = sharex(&base, &[(shot.to_str().unwrap(), "2026-11-03T12:18:00.0000000+01:00", "https://i.test/1")], &["a.png"]);
        let bring = |found: &Found, items: &[Item]| {
            let mut out = apply(found, choose(&base, Vec::new(), true), &Settings::default(), items);
            out.onto(&Settings::default(), items);
            out.items
        };
        let mut items = bring(&found, &[]);
        assert!(items.len() == 1 && !items[0].deletable());
        let moved = base.join("moved.png");
        std::fs::rename(&shot, &moved).unwrap();
        items[0].moved_to(&moved);
        let c = rusqlite::Connection::open(base.join("ShareX").join("History.db")).unwrap();
        c.execute("UPDATE History SET DeletionURL = 'https://i.test/delete/1'", []).unwrap();
        drop(c);
        found = read_folder(&base.join("ShareX")).unwrap();
        for _ in 0..2 {
            items = bring(&found, &items);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].uploads, [("https://i.test/1".to_string(), "page:https://i.test/delete/1".to_string())]);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A folder that isn't this PC's ShareX, as a copy from another one: nothing is sent by itself.
    #[test]
    fn a_copied_folder_switches_no_upload_on() {
        let base = std::env::temp_dir().join(format!("sharecrab-copied-{}", crate::naming::random_u64()));
        std::fs::create_dir(&base).unwrap();
        std::fs::write(base.join("ApplicationConfig.json"), r#"{"DefaultTaskSettings":{"AfterCaptureJob":"SaveImageToFile, UploadImageToHost"}}"#).unwrap();
        let mut found = read_folder(&base).unwrap();
        let on = |found: &Found| {
            let out = apply(found, choose(&base, Vec::new(), false), &Settings::default(), &[]);
            assert_ne!(out.settings.upload_image, out.skipped.iter().any(|s| s.contains("every capture")), "it is said");
            out.settings.upload_image
        };
        assert!(found.copied && !on(&found));
        found.copied = false;
        assert!(on(&found));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Thousands of pictures with one time are all listed, and it doesn't take minutes.
    #[test]
    fn many_pictures_are_all_listed() {
        let base = std::env::temp_dir().join(format!("sharecrab-many-{}", crate::naming::random_u64()));
        let paths: Vec<String> = (0..20_000).map(|n| format!(r"C:\Pictures\{n}.png")).collect();
        let rows: Vec<_> = paths.iter().map(|p| (p.as_str(), "2026-11-03T12:18:00.0000000+01:00", "")).collect();
        let folder = base.join("ShareX");
        std::fs::create_dir_all(&folder).unwrap();
        let mut c = rusqlite::Connection::open(folder.join("History.db")).unwrap();
        c.execute_batch("CREATE TABLE History (Id INTEGER PRIMARY KEY, FilePath TEXT, DateTime TEXT, Type TEXT, URL TEXT, ShortenedURL TEXT, Tags TEXT)").unwrap();
        let all = c.transaction().unwrap();
        rows.iter().for_each(|r| _ = all.execute("INSERT INTO History (FilePath, DateTime, Type, URL) VALUES (?1, ?2, 'Image', ?3)", [r.0, r.1, r.2]).unwrap());
        all.commit().unwrap();
        drop(c);
        let found = read_folder(&folder).unwrap();
        let begun = std::time::Instant::now();
        let mut out = apply(&found, choose(&base, Vec::new(), true), &Settings::default(), &[]);
        out.onto(&Settings::default(), &[]);
        let text: String = out.items.iter().map(|i| serde_json::to_string(i).unwrap() + "\n").collect();
        assert_eq!(crate::history::parse(&text).len(), rows.len());
        eprintln!("{} rows in {:?}", rows.len(), begun.elapsed());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// What happens while the import runs isn't lost.
    #[test]
    fn keeps_what_was_done_meanwhile() {
        let item = |id: u64, path: &str, url: &str| Item {
            id, kind: Kind::Image, path: path.into(), time: String::new(), unix: id, url: url.into(),
            uploads: Vec::new(), source: String::new(), width: 0, height: 0, bytes: 0, window: String::new(),
            more: Default::default(),
        };
        let from = (Settings::default(), vec![item(3, "c", ""), item(2, "b", ""), item(1, "a", "")]);
        let mut out = Outcome {
            settings: Settings { jpeg_quality: 61, ..from.0.clone() },
            // It moved a and c, and found another.
            items: vec![item(3, "C", ""), item(2, "b", ""), item(1, "A", "x"), item(9, "found", "")],
            done: Vec::new(), skipped: Vec::new(), from: from.clone(),
        };
        // Meanwhile: another setting, a new capture, b removed, c uploaded.
        let now = Settings { show_cursor: !from.0.show_cursor, ..from.0.clone() };
        out.onto(&now, &[item(4, "d", ""), item(3, "c", "link"), item(1, "a", "")]);
        assert_eq!(out.settings, Settings { jpeg_quality: 61, ..now });
        let got: Vec<_> = out.items.iter().map(|i| (i.id, i.path.as_str(), i.url.as_str())).collect();
        assert_eq!(got, [(9, "found", ""), (4, "d", ""), (3, "C", "link"), (1, "A", "x")]);
    }

    /// At the first start ShareX's files come in by themselves too, before or after the import ends: each is there
    /// once, at its new place and with its link.
    #[test]
    fn files_that_came_in_meanwhile_are_not_doubled() {
        let item = |id: u64, path: &str, url: &str, before: Option<&str>| Item {
            id, kind: Kind::Image, path: path.into(), time: String::new(), unix: id, url: url.into(),
            uploads: Vec::new(), source: String::new(), width: 0, height: 0, bytes: 0, window: String::new(),
            more: before.map(|b| (SHAREX_PATH.to_string(), b.into())).into_iter().collect(),
        };
        let by_themselves = || vec![item(12, "/sharex/moved.png", "", None), item(11, "/sharex/stays.png", "", None)];
        let import = || Outcome {
            settings: Settings::default(),
            items: vec![item(2, "/own/moved.png", "m", Some("/sharex/moved.png")), item(1, "/sharex/stays.png", "s", None)],
            done: Vec::new(), skipped: Vec::new(), from: (Settings::default(), Vec::new()),
        };
        let said = |items: &[Item]| items.iter().map(|i| (i.path.clone(), i.url.clone())).collect::<Vec<_>>();
        let once = [("/own/moved.png".to_string(), "m".to_string()), ("/sharex/stays.png".into(), "s".into())];
        let mut out = import();
        out.onto(&Settings::default(), &by_themselves());
        assert_eq!(said(&out.items), once);
        let mut out = import();
        out.onto(&Settings::default(), &[]);
        assert_eq!(crate::history::add_missing(&mut out.items, by_themselves()), 0);
        assert_eq!(said(&out.items), once);
    }

    #[test]
    fn applies_sharex_files() {
        let app: Value = serde_json::from_str(r#"{"UseCustomScreenshotsPath":false,"SaveImageSubFolderPattern":"%y/%mo",
            "DefaultTaskSettings":{"AfterCaptureJob":"CopyImageToClipboard, SaveImageToFile, UploadImageToHost",
            "AfterUploadJob":"CopyURLToClipboard, OpenURL","ImageDestination":"FileUploader","ImageFileDestination":"Uguu",
            "ImageSettings":{"ImageFormat":"JPEG","ImageJPEGQuality":80},
            "CaptureSettings":{"ShowCursor":false,"FFmpegOptions":{"VideoCodec":"hevc_nvenc","GIFDither":"bayer"}},
            "UploadSettings":{"NameFormatPattern":"%y-%mo-%d_%ra{5}"}}}"#).unwrap();
        let hk: Value = serde_json::from_str(r#"{"Hotkeys":[
            {"HotkeyInfo":{"Hotkey":"D1, Control","Win":false},"TaskSettings":{"Job":"RectangleRegion"}},
            {"HotkeyInfo":{"Hotkey":"PrintScreen","Win":false},"TaskSettings":{"Job":"NetworkMonitor"}}]}"#).unwrap();
        // The chosen one is counted with the one that can't be used here.
        let up: Value = serde_json::from_str(r#"{"CustomImageUploaderSelected":2,"CustomUploadersList":[
            {"Name":"no address"},
            {"Name":"first","RequestURL":"https://a.example/up","FileFormName":"f"},
            {"Name":"chosen","RequestURL":"https://b.example/up","FileFormName":"f"},
            {"Name":"last","RequestURL":"https://c.example/up","FileFormName":"f"}]}"#).unwrap();
        let found = Found { app: Some(app), uploaders: Some(up), hotkeys: Some(hk), folder: Some(std::env::temp_dir().join("ShareX")), ..Default::default() };
        // One that was only typed here, with a name that ShareX has too.
        let mine = Settings { uploader: crate::settings::Uploader { name: "last".into(), request_url: "https://mine.example".into(), ..Default::default() }, ..Default::default() };
        let mut names: Vec<_> = apply(&found, Choices::default(), &mine, &[]).settings.custom_uploaders.into_iter().map(|u| (u.name, u.request_url)).collect();
        assert_eq!(names.remove(0), ("last (before)".to_string(), "https://mine.example".to_string()));
        assert_eq!(names.len(), 3);
        // ShareX's choice can't be used here: the one in use stays, and has the same name in the list.
        let mut first = Found { app: None, uploaders: found.uploaders.clone(), ..Default::default() };
        first.uploaders.as_mut().unwrap()["CustomImageUploaderSelected"] = 0.into();
        let st = apply(&first, Choices::default(), &mine, &[]).settings;
        assert_eq!((st.uploader.name.as_str(), st.custom_uploaders.contains(&st.uploader)), ("last (before)", true));
        let out = apply(&found, Choices::default(), &Settings::default(), &[]);
        let st = out.settings;
        assert!(st.upload_image && st.open_url && !st.show_cursor);
        assert_eq!(st.service, Service::Uguu);
        assert_eq!((st.custom_uploaders.len(), st.uploader.name.as_str()), (3, "chosen"));
        assert_eq!(st.image_format, ImageFormat::Jpeg);
        assert_eq!(st.jpeg_quality, 80);
        assert_eq!(st.video_codec, crate::settings::H265);
        assert_eq!(st.gif_dither, "bayer");
        assert_eq!(st.name_pattern, "%y-%mo-%d_%ra{5}");
        assert_eq!(st.subfolder_pattern, "%y/%mo");
        assert_eq!(Path::new(&st.screenshots_folder), std::env::temp_dir().join("ShareX").join("Screenshots"));
        assert_eq!(st.hotkeys.len(), 1);
        assert_eq!(st.hotkeys[0].key, 0x31);
        // The hotkeys of what ShareX doesn't have stay.
        let own = Action::OWN.into_iter().zip(0x70..).map(|(action, key)| Hotkey { action, key, ..crate::settings::replay_hotkey() }).collect();
        let own = Settings { hotkeys: own, ..Default::default() };
        assert_eq!(apply(&found, Choices::default(), &own, &[]).settings.hotkeys[1..], own.hotkeys);
        assert!(out.skipped.iter().any(|s| s.contains("NetworkMonitor")));
        // A folder that has no place here isn't taken.
        let app = serde_json::json!({ "UseCustomScreenshotsPath": true, "CustomScreenshotsPath": "Shots" });
        let out = apply(&Found { app: Some(app), ..Default::default() }, Choices::default(), &Settings::default(), &[]);
        assert!(out.settings.screenshots_folder.is_empty() && out.skipped.iter().any(|s| s.contains("Shots")));
        // A backup file can be somebody else's: uploading stays off, also to the place that is chosen here.
        let app = serde_json::json!({ "DefaultTaskSettings": { "AfterCaptureJob": "SaveImageToFile, UploadImageToHost", "AfterUploadJob": "CopyURLToClipboard, ShareURL" } });
        let mut found = Found { app: Some(app), ..Default::default() };
        let out = apply(&found, Choices::default(), &Settings::default(), &[]);
        assert!(!out.settings.upload_image && !out.settings.share_url && out.settings.copy_url);
        assert!(["every capture", "Share the link"].iter().all(|what| out.skipped.iter().any(|s| s.contains(what))), "{:?}", out.skipped);
        found.folder = Some(std::env::temp_dir().join("ShareX"));
        assert!(apply(&found, Choices::default(), &Settings::default(), &[]).settings.upload_image, "ShareX's own folder");
    }

    #[test]
    fn the_second_folder_stands_in() {
        let base = std::env::temp_dir().join(format!("sharecrab-second-{:x}", crate::naming::random_u64()));
        let (first, second) = (base.join("First"), base.join("Second"));
        std::fs::create_dir_all(&second).unwrap();
        let app = serde_json::json!({ "UseCustomScreenshotsPath": true, "CustomScreenshotsPath": first, "CustomScreenshotsPath2": second });
        assert_eq!(custom_folder(&app), Some(Some(second)));
        std::fs::create_dir_all(&first).unwrap();
        assert_eq!(custom_folder(&app), Some(Some(first)));
        assert_eq!(custom_folders(&app).count(), 2);
        // The folder for everything else that was moved in ShareX's settings.
        std::fs::write(base.join("PersonalPath.cfg"), "\u{feff}Second\r\n").unwrap();
        assert_eq!(named_in(&base, &base), None);
        std::fs::write(base.join("Second").join("ApplicationConfig.json"), "{}").unwrap();
        assert_eq!(named_in(&base, &base), Some(base.join("Second")));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// `%MyPictures%` and the like are no variables of the environment.
    #[cfg(windows)]
    #[test]
    fn the_names_of_folders_are_known() {
        for p in [r"%MyPictures%\Shots", r"%mydocuments%\Shots", r"%Desktop%\Shots", r"%ProgramFilesX86%\a.exe"] {
            assert!(Path::new(&expand_env(p)).is_absolute(), "{p}");
        }
    }

    #[test]
    fn a_chosen_folder_that_is_gone_is_told() {
        let base = std::env::temp_dir().join(format!("sharecrab-gone-{:x}", crate::naming::random_u64()));
        let gone = base.join("Shots");
        let place = Location { path: gone.clone(), why: "custom screenshots folder".into(), only: None, files: 1, bytes: 9 };
        let found = Found { locations: vec![place], ..Default::default() };
        let ch = Choices { transfer: vec![(gone, FileAction::Copy)], dest: base.join("to"), own_folder: base.join("own"), ..Default::default() };
        let out = apply(&found, ch, &Settings::default(), &[]);
        let _ = std::fs::remove_dir_all(&base);
        assert!(out.skipped.iter().any(|s| s.contains("Shots")), "{:?} {:?}", out.done, out.skipped);
    }
}
