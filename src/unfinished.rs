//! Recordings that Sharecrab, the computer or the power broke off. Each recording that runs has a note, which is
//! locked as long as it runs, so another Sharecrab leaves it alone. A note that nobody holds any more is one of
//! a recording that broke off: the next start finishes its file and puts it into the gallery.

use crate::faults::{self, Code};
use crate::locks::Mutex;
use crate::{gifrec, matroska, mp4file, mp4read, savefile, working::InUse};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What the next start needs to know of a recording.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct About {
    pub path: String,
    pub size: (u32, u32),
    /// `NameInfo::window`.
    pub window: String,
    /// It was to have an exact copy, which can't be made any more.
    #[serde(default)]
    pub exact: bool,
    /// Of a GIF, which only comes to its place at the end.
    #[serde(default)]
    pub gif: Option<Gif>,
    /// How often a start has tried to finish it.
    #[serde(default)]
    pub tried: u32,
    /// The temporary file with the pictures of an exact copy, which nobody can use after it broke off. (Not of one that
    /// is as large as its GIF: that has the same pictures.)
    #[serde(default)]
    pub copys: Option<String>,
    /// How many starts had no room for it.
    #[serde(default)]
    pub no_room: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Gif {
    /// The temporary file with its pictures.
    pub kept: String,
    pub dither: bool,
    /// (An older note doesn't say it.)
    #[serde(default)]
    pub near: bool,
    /// What was written of it meanwhile, beside its place.
    #[serde(default)]
    pub half: Option<String>,
}

/// The note of a recording that runs. It goes with this.
pub struct Note {
    file: Option<File>,
    path: PathBuf,
    /// Of a GIF.
    kept: Option<PathBuf>,
    /// The person threw the recording away.
    thrown: bool,
}

/// What was in the way can be gone at the next start. After these the file stays as it is.
const TRIES: u32 = 2;
/// So many starts wait for room.
const WAIT_FOR_ROOM: u32 = 10;
/// How long another program (a virus scanner) can have a file.
const BUSY: Duration = Duration::from_secs(5);
/// A note that says nothing is being written, or was cut off then.
const BEING_WRITTEN: Duration = Duration::from_secs(60);
/// A folder that isn't there can be on a drive that comes back.
const WAITS: Duration = Duration::from_secs(90 * 24 * 3600);

/// Where the notes are.
fn folder() -> PathBuf {
    crate::folders::data_dir().join(crate::folders::RECORDING)
}

/// A recording begins. (Without a note it's a recording all the same.)
pub fn note(about: &About) -> Option<Note> {
    note_in(&folder(), about).inspect_err(|e| crate::applog::line(&format!("The recording has no note: {e}"))).ok()
}

pub(crate) fn note_in(folder: &Path, about: &About) -> io::Result<Note> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join(format!("{:x}.json", crate::naming::random_u64()));
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    file.lock()?;
    let kept = about.gif.as_ref().map(|gif| gif.kept.clone().into());
    // (Half a note goes with its lock.)
    let note = Note { file: Some(file), path, kept, thrown: false };
    write(note.file.as_ref().ok_or(io::ErrorKind::NotFound)?, about)?;
    Ok(note)
}

fn write(mut file: &File, about: &About) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let text = serde_json::to_vec(about)?;
    file.write_all(&text)?;
    // (The one before can have been longer.)
    file.set_len(text.len() as u64)?;
    file.sync_all()
}

impl Drop for Note {
    fn drop(&mut self) {
        // (The program's own fault ends the recording here, and the pictures of a GIF that couldn't be put in its place
        // are kept: the next start looks after both.)
        let left = std::thread::panicking() || self.kept.as_ref().is_some_and(|kept| kept.is_file() && !gifrec::is_done(kept));
        if left && !self.thrown {
            return;
        }
        // (Closed after it's gone: nobody else takes it for one that broke off.)
        let _ = std::fs::remove_file(&self.path);
        self.file = None;
    }
}

impl Note {
    /// It goes, however throwing the recording away ends.
    pub fn thrown(&mut self) {
        self.thrown = true;
    }

    /// It stays, for the next start.
    pub fn stays(mut self) {
        self.path = PathBuf::new();
    }
}

/// How a note's recording is.
enum Found {
    /// It runs, or its drive isn't there now.
    Later,
    /// Nothing is left to do.
    Done,
    BrokeOff(About, Note, File),
}

fn look(path: &Path) -> io::Result<Found> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Found::Later),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    // (Gone just now: the recording came to its end.)
    if !path.exists() {
        return Ok(Found::Done);
    }
    let old = |by| file.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > by));
    let mut text = Vec::new();
    (&file).take(1 << 16).read_to_end(&mut text)?;
    let note = || Note { file: None, path: path.to_path_buf(), kept: None, thrown: false };
    let Ok(mut about) = serde_json::from_slice::<About>(&text) else {
        if old(BEING_WRITTEN) {
            drop(note());
        }
        return Ok(Found::Later);
    };
    let film = Path::new(&about.path);
    let kept = about.gif.as_ref().map(|gif| Path::new(&gif.kept)).filter(|kept| kept.is_file());
    // (The folder of its month goes when it's empty, as after the pictures were moved to another drive.)
    let again = |folder| kept.is_some() && crate::os::files::drive_there(film) && std::fs::create_dir_all(folder).is_ok();
    let there = film.parent().is_some_and(|folder| folder.is_dir() || again(folder));
    // (The pictures of a copy go when it's in its place: it isn't when they are still here.)
    if there || old(WAITS) {
        about.exact &= match about.copys.take() {
            Some(copys) => std::fs::remove_file(copys).is_ok(),
            None => about.gif.is_none() || kept.is_some(),
        };
    }
    if there && about.tried <= TRIES && (film.is_file() || kept.is_some()) {
        return Ok(Found::BrokeOff(about, note(), file));
    }
    // (The pictures of a GIF that can't be finished stay so long as well.)
    if there && kept.is_none() || old(WAITS) {
        kept.map(std::fs::remove_file);
        drop(note());
        return Ok(Found::Done);
    }
    file.unlock()?;
    Ok(Found::Later)
}

/// The try that runs: its note, and what that says.
static TRYING: Mutex<Option<(File, About)>> = Mutex::new(None);

struct Trying;

impl Trying {
    fn start(note: &File, about: &About) -> Trying {
        *TRYING.lock().unwrap_or_else(|e| e.into_inner()) = note.try_clone().ok().map(|note| (note, about.clone()));
        Trying
    }
}

impl Drop for Trying {
    fn drop(&mut self) {
        *TRYING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Sharecrab ends and can't wait any longer: a try that still runs hasn't failed, so it doesn't count.
pub fn called_off() {
    if let Some((note, about)) = &*TRYING.lock().unwrap_or_else(|e| e.into_inner()) {
        let _ = write(note, &About { tried: about.tried.saturating_sub(1), ..about.clone() });
    }
}

/// Finishes what broke off, on this thread. `saved` gets each one, and when its last picture came.
pub fn finish_all(saved: impl Fn(About, SystemTime)) {
    for entry in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
        let (mut about, note, file) = match look(&entry.path()) {
            Ok(Found::BrokeOff(about, note, file)) => (about, note, file),
            Ok(Found::Later | Found::Done) => continue,
            Err(e) => {
                crate::applog::line(&format!("A recording's note can't be read: {e}"));
                continue;
            }
        };
        // (What was written of a GIF meanwhile is only in the way: it's made of its pictures.)
        if let Some(half) = about.gif.as_mut().and_then(|gif| gif.half.take()) {
            let _ = std::fs::remove_file(half);
        }
        // (No try: a drive that is full now can have room at the next start.)
        if let Err(why) = has_room(&about) {
            about.no_room += 1;
            if about.no_room >= WAIT_FOR_ROOM {
                give_up(about, note, &file, why);
                continue;
            }
            let _ = write(&file, &about);
            faults::say(format!("A recording that broke off can't be finished yet. {why} Make room, then start Sharecrab again."));
            note.stays();
            continue;
        }
        about.tried += 1;
        // (Written before the work, which can end the program.)
        if let Err(e) = write(&file, &about) {
            crate::applog::line(&format!("A recording that broke off waits for the next start: {e}"));
            note.stays();
            continue;
        }
        let why = if about.tried > TRIES {
            "the program ended while it was finished".into()
        } else {
            let _trying = Trying::start(&file, &about);
            match finish(&mut about) {
                Ok(when) => {
                    when.into_iter().for_each(|when| saved(about.clone(), when));
                    continue;
                }
                Err(why) => why,
            }
        };
        if about.tried < TRIES {
            crate::applog::line(&format!("A recording that broke off couldn't be finished, and the next start tries it again: {why}"));
            note.stays();
            continue;
        }
        give_up(about, note, &file, why);
    }
}

/// No start tries it again. The person is told where what there is of it stays.
fn give_up(mut about: About, note: Note, file: &File, why: String) {
    let stays = about.gif.as_ref().map_or_else(|| format!("stays here: {}", about.path), |gif| format!("stays here for {} days: {}", WAITS.as_secs() / (24 * 3600), gif.kept));
    faults::report_as(Code::Record, format!("A recording that broke off couldn't be finished. What there is of it {stays}"), why);
    if about.gif.is_some() {
        // (Its file is safe as long as there is a note.)
        about.tried = TRIES + 1;
        let _ = write(file, &about);
        note.stays();
    }
}

/// The temporary files that a note still speaks of. None: that can't be told, as on Windows while another Sharecrab
/// has one of the notes.
pub fn needed() -> Option<Vec<PathBuf>> {
    Some(all()?.into_iter().filter_map(|about| Some(about.gif?.kept.into())).collect())
}

/// What all notes say. None: one can't be read now.
fn all() -> Option<Vec<About>> {
    let notes = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|note| std::fs::read(note.path()).ok());
    Some(notes.collect::<Option<Vec<_>>>()?.iter().filter_map(|text| serde_json::from_slice(text).ok()).collect())
}

/// The pictures of all that broke off go, before the notes about them do.
pub fn give_up_all() {
    for kept in all().unwrap_or_default().into_iter().flat_map(|about| about.gif.map(|gif| gif.kept).into_iter().chain(about.copys)) {
        let _ = std::fs::remove_file(kept);
    }
}

/// The person threw this video, or the pictures of this GIF, away: its note goes too. (Else another one with its name
/// would be taken for it.)
pub fn forget(thrown: &Path) {
    forget_in(&folder(), thrown);
}

pub(crate) fn forget_in(folder: &Path, thrown: &Path) {
    for note in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let about = std::fs::read(note.path()).ok().and_then(|text| serde_json::from_slice::<About>(&text).ok());
        if about.is_some_and(|about| Path::new(about.gif.as_ref().map_or(&about.path, |gif| &gif.kept)) == thrown) {
            let _ = std::fs::remove_file(note.path());
        }
    }
}

/// Room to finish it.
fn has_room(about: &About) -> Result<(), String> {
    let film = Path::new(&about.path);
    let folder = film.parent().ok_or("it has no folder")?;
    let Some(gif) = &about.gif else {
        // (A WebM is copied, an MP4 only gets its index.)
        let long = film.metadata().map_or(0, |m| m.len());
        return savefile::has_room(folder, if film.extension().is_some_and(|e| e == "webm") { long } else { (long / 100).max(1 << 20) });
    };
    // For a GIF, and for its pictures, which are read into another such file.
    let kept = Path::new(&gif.kept);
    // (Its GIF is there already: the pictures only go.)
    if !kept.is_file() || gifrec::is_done(kept) {
        return Ok(());
    }
    let bytes = kept.metadata().map_or(0, |m| m.len());
    let working = crate::os::files::working_folder();
    if crate::os::files::one_drive(&working, folder) {
        return savefile::has_room(folder, bytes + gifrec::needs(bytes));
    }
    savefile::has_room(&working, bytes)?;
    savefile::has_room(folder, gifrec::needs(bytes))
}

/// Makes a file whole that a recording left behind. When its last picture came; None: nothing was recorded.
fn finish(about: &mut About) -> Result<Option<SystemTime>, String> {
    match about.gif.clone().filter(|gif| Path::new(&gif.kept).is_file()) {
        Some(left) => gif(about, &left),
        // (A GIF comes to its place as a whole: only its note was left.)
        None if about.gif.is_some() => Path::new(&about.path).metadata().and_then(|m| m.modified()).map(Some).map_err(|e| e.to_string()),
        None => film(Path::new(&about.path)),
    }
}

/// Makes the GIF of the pictures that are there.
fn gif(about: &mut About, left: &Gif) -> Result<Option<SystemTime>, String> {
    let (kept, mut to) = (Path::new(&left.kept), PathBuf::from(&about.path));
    let when = kept.metadata().and_then(|m| m.modified()).map_err(|e| e.to_string())?;
    let folder = to.parent().ok_or("it has no folder")?.to_path_buf();
    let mut pictures = 0;
    if !gifrec::is_done(kept) {
        let made = savefile::half_name(&to);
        pictures = gifrec::finish_left(kept, &made, gifrec::Style { dither: left.dither, near: left.near, ..Default::default() })?;
        if pictures > 0 {
            savefile::on_the_drive(&made).map_err(|e| e.to_string())?;
            let _only = crate::os::files::Placing::start(&to);
            // (Its name is only taken at the end, and another one can have it by now.)
            to = crate::naming::free_path(&folder, &to.file_stem().unwrap_or_default().to_string_lossy(), "gif");
            savefile::put_kept(&made, &to).map_err(|e| e.to_string())?;
        }
    }
    let _ = std::fs::remove_file(kept);
    about.path = to.to_string_lossy().into_owned();
    // (One that was done and isn't there was deleted.)
    Ok((pictures > 0 || to.is_file()).then_some(when))
}

/// The longest file that holds only its beginning. (4.1 KB for an MP4, less for a WebM.)
const BEGUN: u64 = 5000;

/// Whether this video that broke off has no picture, so that no start can finish it. False: it can't be read now.
fn without_picture(film: &Path) -> bool {
    let short = film.metadata().is_ok_and(|m| m.len() < BEGUN);
    if film.extension().is_some_and(|e| e.eq_ignore_ascii_case("webm")) {
        return short && matroska::picture_times(film, f64::MAX).is_none_or(|p| p.0.is_empty());
    }
    // (A longer one that gives no tracks can be on a drive that fails.)
    let empty = |tracks: Vec<mp4read::Track>| tracks.iter().all(|t| t.sound || t.samples.is_empty());
    std::fs::File::open(film).is_ok_and(|mut file| mp4file::is_open(&mut file) && mp4read::read(&mut file).map_or(short, empty))
}

/// The same. When it holds nothing else either, it's removed.
pub fn is_nothing(film: &Path) -> bool {
    let nothing = without_picture(film);
    if nothing && film.metadata().is_ok_and(|m| m.len() < BEGUN) {
        let _ = std::fs::remove_file(film);
    }
    nothing
}

fn film(film: &Path) -> Result<Option<SystemTime>, String> {
    let _in_use = InUse::start(film);
    let told = film.metadata().map_err(|e| e.to_string())?;
    let when = told.modified().map_err(|e| e.to_string())?;
    if told.len() == 0 {
        std::fs::remove_file(film).map_err(|e| e.to_string())?;
        return Ok(None);
    }
    if is_nothing(film) && !film.exists() {
        return Ok(None);
    }
    if film.extension().is_some_and(|e| e.eq_ignore_ascii_case("webm")) {
        webm(film)?;
    } else {
        let mut file = savefile::when_free(BUSY, crate::os::files::used, || OpenOptions::new().read(true).write(true).open(film)).map_err(|e| e.to_string())?;
        if mp4file::is_open(&mut file) {
            mp4file::mend(&mut file).map_err(|e| e.to_string())?;
        } else if !mp4read::read(&mut file).is_some_and(|tracks| tracks.iter().any(|t| !t.sound && !t.samples.is_empty())) {
            return Err("it says nothing of what is in it".into());
        }
    }
    Ok(Some(when))
}

/// A WebM only lacks its length and its index. They come with a copy, which takes its place once it's whole.
fn webm(film: &Path) -> Result<(), String> {
    let pictures = |file: &Path| matroska::picture_times(file, f64::MAX).map_or(0, |p| p.0.len());
    let has = pictures(film);
    if has == 0 {
        return Err("there is no picture in it".into());
    }
    if !crate::mkvcues::lacks_index(film) {
        return Ok(());
    }
    let made = savefile::half_name(film);
    let done = matroska::copy(film, &made, 0., 0.).and_then(|_| {
        if pictures(&made) != has || crate::mkvcues::lacks_index(&made) {
            return Err("the finished file isn't whole".into());
        }
        savefile::put(&made, film).map_err(|e| e.to_string())
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&made);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mf::{self, Session, Setup, Writer};
    use crate::mixfirst::Layout;
    use std::process::Command;
    use std::time::Instant;

    /// What `look` finds once the lock is free: a program that another test starts has it for a moment too.
    fn settled(note: &Path) -> Found {
        let mut found = Found::Later;
        crate::replay::tests::until("the lock is free", || {
            found = look(note).unwrap();
            !matches!(found, Found::Later)
        });
        found
    }

    /// A start that can't finish it leaves a note that the next one can read, also when it says less than before.
    #[test]
    fn a_shorter_note_can_be_read_again() {
        let dir = own_folder("shorter");
        let (film, copys) = (dir.join("film.mp4"), dir.join("pictures.tmp"));
        std::fs::write(&film, b"half a film").unwrap();
        std::fs::write(&copys, b"pictures").unwrap();
        let about = About { path: film.to_string_lossy().into_owned(), exact: true, copys: Some(copys.to_string_lossy().into_owned()), ..Default::default() };
        let runs = note_in(&dir.join("notes"), &about).unwrap();
        let path = runs.path.clone();
        std::mem::ManuallyDrop::new(runs).file = None;
        let Found::BrokeOff(mut about, note, file) = settled(&path) else { panic!() };
        about.no_room += 1;
        write(&file, &about).unwrap();
        note.stays();
        drop(file);
        let Found::BrokeOff(about, ..) = settled(&path) else { panic!() };
        assert!(about.exact && about.no_room == 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn own_folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sharecrab-{name}-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A long GIF isn't given up only because Sharecrab was ended before it was made.
    #[test]
    fn a_try_that_was_called_off_does_not_count() {
        let dir = own_folder("called-off");
        let path = dir.join("note.json");
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        let about = About { path: "film.gif".into(), tried: TRIES, ..Default::default() };
        write(&file, &about).unwrap();
        let tried = || serde_json::from_slice::<About>(&std::fs::read(&path).unwrap()).unwrap().tried;
        let trying = Trying::start(&file, &about);
        (0..2).for_each(|_| called_off());
        assert_eq!(tried(), TRIES - 1);
        write(&file, &about).unwrap();
        // It has come to its end.
        drop(trying);
        called_off();
        assert_eq!(tried(), TRIES);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A full drive is no try, for a video as for a GIF.
    #[test]
    fn a_video_waits_for_room() {
        let dir = own_folder("full");
        let film = dir.join("film").with_extension(crate::movie::RECORDED);
        std::fs::write(&film, b"half a film").unwrap();
        std::fs::write(dir.join("drive is full"), b"").unwrap();
        let runs = note_in(&folder(), &About { path: film.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        let note = runs.path.clone();
        // (The program is gone: its note stays, and nobody holds it.)
        std::mem::ManuallyDrop::new(runs).file = None;
        finish_all(|_, _| {});
        let tried = std::fs::read(&note).ok().and_then(|t| serde_json::from_slice::<About>(&t).ok()).map(|a| a.tried);
        let _ = std::fs::remove_file(&note);
        std::fs::remove_dir_all(&dir).unwrap();
            assert_eq!(tried, Some(0));
    }

    /// The pictures of an exact copy go at the next start: only its video can be mended.
    #[test]
    fn the_pictures_of_a_copy_go_with_a_video_that_broke_off() {
        const NAME: &str = "unfinished::tests::the_pictures_of_a_copy_go_with_a_video_that_broke_off";
        if crate::oldfiles::in_a_folder_of_its_own(NAME).is_none() {
            return;
        }
        let dir = own_folder("copys");
        let copys = dir.join("pictures.tmp");
        std::fs::write(&copys, b"pictures").unwrap();
        let about = About { path: dir.join("film.mp4").to_string_lossy().into_owned(), copys: Some(copys.to_string_lossy().into_owned()), ..Default::default() };
        let runs = note_in(&folder(), &about).unwrap();
        finish_all(|_, _| {});
        assert!(copys.exists(), "it still runs");
        std::mem::ManuallyDrop::new(runs).file = None;
        finish_all(|_, _| {});
        assert!(!copys.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its pictures go when an exact copy is in its place.
    #[test]
    fn a_missing_exact_copy_is_known() {
        let dir = own_folder("lacks");
        let (film, copys) = (dir.join("film.mp4"), dir.join("pictures.tmp"));
        std::fs::write(&film, b"film").unwrap();
        for lacks in [true, false] {
            if lacks {
                std::fs::write(&copys, b"pictures").unwrap();
            }
            let about = About { path: film.to_string_lossy().into_owned(), exact: true, copys: Some(copys.to_string_lossy().into_owned()), ..Default::default() };
            let runs = note_in(&dir.join("notes"), &about).unwrap();
            let note = runs.path.clone();
            std::mem::ManuallyDrop::new(runs).file = None;
            let Found::BrokeOff(about, ..) = settled(&note) else { panic!() };
            assert!(about.exact == lacks && about.copys.is_none() && !copys.exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A drive that stays full: after so many starts the person is told, once, and the pictures stay.
    #[test]
    fn a_gif_does_not_wait_for_room_for_ever() {
        const NAME: &str = "unfinished::tests::a_gif_does_not_wait_for_room_for_ever";
        if crate::oldfiles::in_a_folder_of_its_own(NAME).is_none() {
            return;
        }
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        faults::tell_through(|told| {
            SAID.lock().unwrap().push(match told {
                faults::Told::Says(says) => says,
                faults::Told::Fault(fault) => fault.why,
            });
        });
        let dir = own_folder("never-room");
        let kept = dir.join("pictures.tmp");
        std::fs::write(&kept, b"pictures").unwrap();
        std::fs::write(dir.join("drive is full"), b"").unwrap();
        let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
        let runs = note_in(&folder(), &About { path: dir.join("film.gif").to_string_lossy().into_owned(), gif, ..Default::default() }).unwrap();
        let note = runs.path.clone();
        std::mem::ManuallyDrop::new(runs).file = None;
        let told = || SAID.lock().unwrap().iter().filter(|says| says.contains("stays here for 90 days")).count();
        for start in 1..=WAIT_FOR_ROOM + 2 {
            finish_all(|_, _| {});
            assert_eq!(told(), usize::from(start >= WAIT_FOR_ROOM), "{start}");
            assert!(kept.exists() && note.exists());
        }
        let _ = std::fs::remove_file(&note);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The pictures are read into a second file, and the GIF comes beside it: one drive needs room for both.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_gif_asks_for_room_for_both() {
        let dir = crate::os::files::working_folder().join(format!("sharecrab-both-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let kept = dir.join("pictures.tmp");
        // (Room for the pictures, and for the GIF, but not for both.)
        File::create(&kept).unwrap().set_len(savefile::room(&dir).unwrap() / 4 * 3).unwrap();
        let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
        let room = has_room(&About { path: dir.join("film.gif").to_string_lossy().into_owned(), gif, ..Default::default() });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(room.is_err());
    }

    /// Its month folder went when the pictures were moved to another drive.
    #[test]
    fn a_gif_gets_its_folder_back() {
        let dir = own_folder("month");
        let kept = dir.join("pictures.tmp");
        std::fs::write(&kept, b"pictures").unwrap();
        let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
        let about = About { path: dir.join("2026-12/film.gif").to_string_lossy().into_owned(), gif, ..Default::default() };
        let runs = note_in(&dir.join("notes"), &about).unwrap();
        let note = runs.path.clone();
        std::mem::ManuallyDrop::new(runs).file = None;
        let found = settled(&note);
        assert!(matches!(found, Found::BrokeOff(..)));
        drop(found);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Records at the speed of the clock until it's ended from outside.
    #[test]
    #[ignore = "started and ended by the test after it"]
    fn a_recording_to_kill() {
        let Some(film) = std::env::var_os("SHARECRAB_KILL") else { return };
        let _s = Session::start().unwrap();
        let setup = Setup { live: std::env::var_os("SHARECRAB_KILL_NOT_LIVE").is_none(), ..mf::RECORDING };
        let (w, h) = (320, 180);
        let writer = Writer::set_up(Path::new(&film), w, h, 30, 2000, 2, setup).unwrap();
        let begun = Instant::now();
        for i in 0..30 * 60 {
            let px: Vec<u8> = (0..w * h * 4).map(|p| ((p * (i + 7)) >> 6) as u8).collect();
            writer.write(&px, i64::from(i) * 333_333, 333_333).unwrap();
            let tone: Vec<i16> = (0..1600).flat_map(|n| [((n as f32 * 0.13).sin() * 16_000.) as i16; 2]).collect();
            (0..2).for_each(|n| writer.write_audio(n, u64::from(i) * 1600, &tone).unwrap());
            if i == 30 * 6 {
                // (Not `println`, which the test program keeps to itself.)
                std::io::Write::write_all(&mut std::io::stdout(), b"\nfar enough\n").unwrap();
            }
            std::thread::sleep((begun + Duration::from_millis(u64::from(i) * 33)).saturating_duration_since(Instant::now()));
        }
    }

    /// How many pictures there are to see, and when the last one is shown (100 ns).
    fn pictures(film: &Path) -> (usize, i64) {
        let mut seen = (0, 0);
        mf::decode(film, |_, _, _, t| seen = (seen.0 + 1, t)).unwrap_or_else(|e| panic!("{e}"));
        seen
    }

    #[test]
    fn a_recording_that_was_killed_plays_and_is_finished() {
        let _s = Session::start().unwrap();
        let dir = own_folder("killed");
        let film = dir.join("film").with_extension(crate::movie::RECORDED);
        let mut child = crate::convert::hidden(&mut Command::new(std::env::current_exe().unwrap()))
            .args(["--ignored", "--exact", "unfinished::tests::a_recording_to_kill"])
            .env("SHARECRAB_KILL", &film)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut says = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
        assert!(says.any(|line| line.unwrap() == "far enough"), "it ended by itself");
        child.kill().unwrap();
        child.wait().unwrap();
        // It plays as it is, up to a moment before the end. (A WebM is written from key picture to key picture.)
        let (count, last) = pictures(&film);
        let least = crate::movie::by_kind("4", "2").parse::<usize>().unwrap() * 30;
        assert!(count >= least, "{count} pictures");
        assert!(super::film(&film).unwrap().is_some());
        // (Windows rounds the times of an open file in another way.)
        let (all, end) = pictures(&film);
        let off = if cfg!(windows) { 112 } else { 0 };
        assert!(all == count && end.abs_diff(last) <= off, "{count} pictures to {last} became {all} to {end}");
        let long = crate::vidtools::length(&film).unwrap();
        assert!((last..last + 10_000_000).contains(&((long * 1e7) as i64)), "{long} s, and the last picture at {last}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // Its sounds and their mix are still told apart.
        let mixed = (Layout::of(&film), mf::facts(&film).unwrap().1);
        assert_eq!(mixed, if crate::movie::WEBM_ONLY { (Layout::Together, 1) } else { (Layout::Mix, 2) });
        // Once more changes nothing.
        let whole = std::fs::read(&film).unwrap();
        assert!(super::film(&film).unwrap().is_some());
        assert!(whole == std::fs::read(&film).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_gif_is_made_at_the_next_start() {
        let dir = own_folder("gif");
        let film = dir.join("film.gif");
        // (The second time another one has its name. The third time it was finished, but not its exact copy.)
        for (done, goes, count) in [(false, "film.gif", 1), (false, "film (1).gif", 2), (true, "film.gif", 2)] {
            let kept = gifrec::Kept::new();
            let mut rec = gifrec::GifRecorder::for_recording(20, 10, kept.clone(), 0.0, None).unwrap();
            (1..4).for_each(|i| rec.push(&[i * 60; 800], i64::from(i) * 1_000_000).unwrap());
            let since = Instant::now();
            // (Written on a thread of its own.)
            while kept.stored.load(std::sync::atomic::Ordering::Relaxed) < 100 && since.elapsed().as_secs() < 5 {
                std::thread::yield_now();
            }
            if done {
                rec.done();
            }
            std::mem::forget(rec);
            let before = std::fs::read(&film).ok();
            let gif = Some(Gif { kept: kept.path.to_string_lossy().into_owned(), dither: true, near: false, half: None });
            let mut about = About { path: film.to_string_lossy().into_owned(), gif, ..Default::default() };
            assert!(finish(&mut about).unwrap().is_some());
            assert!(!kept.path.exists() && Path::new(&about.path) == dir.join(goes));
            assert_eq!(image::image_dimensions(dir.join(goes)).unwrap(), (20, 10));
            assert!(before.is_none_or(|before| before == std::fs::read(&film).unwrap()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), count);
            // Once more finds it finished.
            assert!(finish(&mut about).unwrap().is_some());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its GIF couldn't be put in its place: the note stays with the pictures. A note that is done goes.
    #[test]
    fn a_gif_without_a_place_is_for_the_next_start() {
        let dir = own_folder("place");
        let kept = dir.join("pictures.tmp");
        let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
        let about = About { path: dir.join("film.gif").to_string_lossy().into_owned(), gif, ..Default::default() };
        for (there, stays) in [(Some(&b"gif1"[..]), true), (Some(b"done"), false), (None, false)] {
            let _ = std::fs::remove_file(&kept);
            there.map(|what| std::fs::write(&kept, what).unwrap());
            let note = note_in(&dir, &about).unwrap();
            let path = note.path.clone();
            drop(note);
            assert_eq!(path.exists(), stays);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A fault of the program itself ends what was to finish the recording.
    #[test]
    fn a_video_whose_end_broke_off_is_for_the_next_start() {
        let dir = own_folder("broke");
        let film = dir.join("film.mp4");
        std::fs::write(&film, b"half a film").unwrap();
        let breaks_off = |thrown| {
            let mut note = note_in(&dir.join("notes"), &About { path: film.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
            let path = note.path.clone();
            if thrown {
                note.thrown();
            }
            let broke = std::thread::spawn(move || {
                let _note = note;
                std::panic::resume_unwind(Box::new(()));
            });
            assert!(broke.join().is_err());
            path
        };
        assert!(matches!(settled(&breaks_off(false)), Found::BrokeOff(..)));
        // (But not one that was thrown away.)
        assert!(!breaks_off(true).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Only the note of the pictures that were thrown away goes.
    #[test]
    fn a_gif_that_was_thrown_away_has_no_note() {
        let dir = own_folder("forget");
        let notes = dir.join("notes");
        let note = |kept: &Path| {
            std::fs::write(kept, b"gif1").unwrap();
            let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
            let note = note_in(&notes, &About { path: dir.join("film.gif").to_string_lossy().into_owned(), gif, ..Default::default() }).unwrap();
            note.path.clone()
        };
        let (one, two) = (dir.join("one.tmp"), dir.join("two.tmp"));
        let (of_one, of_two) = (note(&one), note(&two));
        assert!(of_one.exists() && of_two.exists());
        forget_in(&notes, &one);
        assert!(!of_one.exists() && of_two.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its folder can be on a drive that comes later, and what can't be finished isn't tried for ever.
    #[test]
    fn a_gif_waits_for_its_folder() {
        let dir = own_folder("later");
        let kept = dir.join("pictures.tmp");
        std::fs::write(&kept, b"pictures").unwrap();
        let about = |path: &str, tried| {
            let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
            About { path: dir.join(path).to_string_lossy().into_owned(), gif, tried, ..Default::default() }
        };
        let nowhere = if cfg!(windows) {
            let mut letters = (b'D'..=b'Z').map(|l| format!("{}:\\film.gif", l as char));
            letters.find(|p| !crate::os::files::drive_there(Path::new(p))).unwrap()
        } else {
            "/media/nobody/USB/film.gif".into()
        };
        for (path, tried, now) in [(&*nowhere, 0, false), ("film.gif", 0, true), ("film.gif", TRIES, true), ("film.gif", TRIES + 1, false)] {
            let runs = note_in(&dir.join("notes"), &about(path, tried)).unwrap();
            let note = runs.path.clone();
            std::mem::ManuallyDrop::new(runs).file = None;
            let found = if now { settled(&note) } else { look(&note).unwrap() };
            assert!(if now { matches!(found, Found::BrokeOff(..)) } else { matches!(found, Found::Later) }, "{path} {tried}");
            assert!(kept.exists() && note.exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_running_recording_is_left_alone() {
        let dir = own_folder("notes");
        let film = dir.join("film.mp4");
        std::fs::write(&film, b"half a film").unwrap();
        let about = About { path: film.to_string_lossy().into_owned(), size: (64, 32), ..Default::default() };
        let notes = dir.join("notes");
        let runs = note_in(&notes, &about).unwrap();
        let path = runs.path.clone();
        assert!(matches!(look(&path).unwrap(), Found::Later));
        // The program is gone: its note stays, and nobody holds it.
        let mut runs = std::mem::ManuallyDrop::new(runs);
        runs.file = None;
        let Found::BrokeOff(found, note, file) = settled(&path) else { panic!() };
        assert_eq!((&found.path, found.size), (&about.path, (64, 32)));
        // Another one that starts now leaves it to this one.
        assert!(matches!(look(&path).unwrap(), Found::Later));
        write(&file, &About { tried: 1, ..found }).unwrap();
        std::mem::forget(note);
        drop(file);
        let Found::BrokeOff(found, note, file) = settled(&path) else { panic!() };
        assert_eq!(found.tried, 1);
        drop((note, file));
        assert!(!path.exists());
        // Deleted by the person meanwhile.
        let runs = note_in(&notes, &About { path: dir.join("gone.mp4").to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        let path = runs.path.clone();
        std::mem::ManuallyDrop::new(runs).file = None;
        assert!(matches!(settled(&path), Found::Done) && !path.exists());
        // On a drive that isn't there now.
        let runs = note_in(&notes, &About { path: dir.join("no drive/film.mp4").to_string_lossy().into_owned(), ..Default::default() }).unwrap();
        let path = runs.path.clone();
        std::mem::ManuallyDrop::new(runs).file = None;
        assert!(matches!(look(&path).unwrap(), Found::Later) && path.exists());
        // What can't be finished stays as it is.
        assert!(super::film(&film).is_err());
        assert_eq!(std::fs::read(&film).unwrap(), b"half a film");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its GIF is in its place, and only the exact copy broke off: nothing needs room, and the pictures go.
    /// One that does need it waits, and the person is told.
    #[test]
    fn only_what_needs_room_waits_for_it() {
        const NAME: &str = "unfinished::tests::only_what_needs_room_waits_for_it";
        if crate::oldfiles::in_a_folder_of_its_own(NAME).is_none() {
            return;
        }
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        faults::tell_through(|told| {
            if let faults::Told::Says(says) = told {
                SAID.lock().unwrap().push(says);
            }
        });
        for done in [true, false] {
            let dir = own_folder("room");
            let (film, kept) = (dir.join("film.gif"), dir.join("pictures.tmp"));
            std::fs::write(&film, b"a GIF").unwrap();
            std::fs::write(&kept, if done { "done, and pictures" } else { "pictures" }).unwrap();
            std::fs::write(dir.join("drive is full"), b"").unwrap();
            let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
            let runs = note_in(&folder(), &About { path: film.to_string_lossy().into_owned(), gif, ..Default::default() }).unwrap();
            let note = runs.path.clone();
            std::mem::ManuallyDrop::new(runs).file = None;
            finish_all(|_, _| {});
            assert_eq!((kept.exists(), note.exists()), (!done, !done));
            let said = std::mem::take(&mut *SAID.lock().unwrap());
            assert!(if done { said.is_empty() } else { said.len() == 1 && said[0].contains("no room") }, "{said:?}");
            let _ = std::fs::remove_file(&note);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
