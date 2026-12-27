//! A video edit that wasn't saved when Windows ended Sharecrab: its cuts are kept in a small file of
//! its own, the next start says so, and the video's editor goes on with them.

use crate::cutlist::State;
use crate::locks::Mutex;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const FOLDER: &str = "Unsaved edits";

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    video: PathBuf,
    /// How the video was then: size and time.
    was: (u64, SystemTime),
    /// A start said that it's there.
    told: bool,
    cuts: State,
}

fn as_it_is(video: &Path) -> std::io::Result<(u64, SystemTime)> {
    let m = std::fs::metadata(video)?;
    Ok((m.len(), m.modified()?))
}

impl Kept {
    /// It still fits its video. None: that can't be read now (its drive can be away).
    fn fits(&self) -> Option<bool> {
        match as_it_is(&self.video) {
            Ok(now) => Some(now == self.was),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.video.parent().is_some_and(Path::is_dir) => Some(false),
            Err(_) => None,
        }
    }
}

/// All that are kept, and their files.
fn all(data: &Path) -> impl Iterator<Item = (PathBuf, Kept)> {
    let files = std::fs::read_dir(data.join(FOLDER)).into_iter().flatten().flatten().map(|f| f.path());
    // (Not one that's being written.)
    files.filter(|f| f.extension().is_some_and(|e| e == "json")).filter_map(|f| {
        let kept = serde_json::from_slice(&std::fs::read(&f).ok()?).ok()?;
        Some((f, kept))
    })
}

fn write(file: &Path, kept: &Kept) -> std::io::Result<()> {
    crate::savefile::write_whole(file, &serde_json::to_vec(kept)?)
}

/// (Only that is written new: a newer Sharecrab can have kept more in it.)
fn tell(file: &Path) -> std::io::Result<()> {
    let mut kept: serde_json::Value = serde_json::from_slice(&std::fs::read(file)?)?;
    kept["told"] = true.into();
    crate::savefile::write_whole(file, &serde_json::to_vec(&kept)?)
}

/// The files that this program wrote. Another window of the same video keeps an edit of its own.
static OWN: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

/// What this program kept of a video isn't needed: it's saved, or kept anew.
pub fn drop_own(video: &Path) {
    OWN.lock().unwrap_or_else(|e| e.into_inner()).retain(|(of, file)| {
        if of == video {
            let _ = std::fs::remove_file(file);
        }
        of != video
    });
}

pub fn keep(data: &Path, video: &Path, cuts: &State) {
    drop_own(video);
    let made = || {
        let kept = Kept { video: video.into(), was: as_it_is(video)?, told: false, cuts: cuts.clone() };
        std::fs::create_dir_all(data.join(FOLDER))?;
        let file = data.join(FOLDER).join(format!("{:016x}.json", crate::naming::random_u64()));
        write(&file, &kept)?;
        OWN.lock().unwrap_or_else(|e| e.into_inner()).push((video.into(), file));
        std::io::Result::Ok(())
    };
    if let Err(e) = made() {
        crate::applog::line(&format!("Error: an unsaved video edit wasn't kept: {e}"));
    }
}

/// The cuts that were kept for a video. They are the editor's from now on. (Of several, each call gives one.)
pub fn take(data: &Path, video: &Path) -> Option<State> {
    let name = crate::os::files::one_name(video);
    all(data).filter(|(_, k)| crate::os::files::one_name(&k.video) == name).find_map(|(file, kept)| {
        // (On a drive that isn't there now: kept until it is.)
        let fits = kept.fits()?;
        let _ = std::fs::remove_file(file);
        fits.then_some(kept.cuts)
    })
}

/// What to say at a start, once for each edit. One whose video is gone or changed is let go.
pub fn news(data: &Path) -> Vec<String> {
    let new = all(data).filter(|(file, k)| {
        let fits = k.fits();
        if fits == Some(false) {
            let _ = std::fs::remove_file(file);
        }
        fits == Some(true) && !k.told
    });
    new.map(|(file, k)| {
        let _ = tell(&file);
        // (With its folder: the log leaves the name out then.)
        format!("Your edit of {} wasn't saved, but its cuts are kept. Open the video and choose Edit video to go on.", k.video.display())
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutlist::CutList;

    /// Each window is a program of its own: the second one leaves alone what the first kept.
    #[test]
    fn two_windows_keep_an_edit_each() {
        let data = std::env::temp_dir().join(format!("sharecrab-kept-two-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&data).unwrap();
        let video = data.join("a.mp4");
        std::fs::write(&video, "a").unwrap();
        let [one, two, three] = [4., 6., 8.].map(|at| {
            let mut list = CutList::new(10., 1);
            assert!(list.split(at));
            list.state().clone()
        });
        keep(&data, &video, &one);
        // (The other program knows nothing of it.)
        OWN.lock().unwrap().retain(|(of, _)| *of != video);
        keep(&data, &video, &two);
        // The same window once more: its last edit counts.
        keep(&data, &video, &three);
        let back = [take(&data, &video), take(&data, &video)];
        assert!(back.contains(&Some(one.clone())) && back.contains(&Some(three)) && take(&data, &video).is_none());
        // Saved: only its own goes.
        keep(&data, &video, &one);
        OWN.lock().unwrap().retain(|(of, _)| *of != video);
        keep(&data, &video, &two);
        drop_own(&video);
        assert_eq!((take(&data, &video), take(&data, &video)), (Some(one), None));
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn an_unsaved_edit_comes_back_once() {
        let data = std::env::temp_dir().join(format!("sharecrab-kept-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&data).unwrap();
        let (a, b) = (data.join("a.mp4"), data.join("b.mp4"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let mut l = CutList::new(10., 1);
        assert!(l.split(4.) && l.delete(0));
        l.set_crop(Some([0., 0., 0.5, 1.]));
        keep(&data, &a, l.state());
        keep(&data, &b, l.state());
        // This one is another video by now.
        std::fs::write(&b, "changed").unwrap();
        let says = news(&data);
        assert!(says.len() == 1 && says[0].contains("a.mp4"), "{says:?}");
        assert!(news(&data).is_empty(), "said once");
        assert_eq!(std::fs::read_dir(data.join(FOLDER)).unwrap().count(), 1);
        assert_eq!(take(&data, &b), None);
        // The folder of a third one isn't there now.
        let away = data.join("away");
        std::fs::create_dir(&away).unwrap();
        std::fs::write(away.join("c.mp4"), "c").unwrap();
        keep(&data, &away.join("c.mp4"), l.state());
        std::fs::rename(&away, data.join("back")).unwrap();
        assert!(news(&data).is_empty());
        std::fs::rename(data.join("back"), &away).unwrap();
        assert_eq!(news(&data).len(), 1, "it waited");
        let back = take(&data, &a).unwrap();
        assert_eq!(take(&data, &a), None);
        let mut l2 = CutList::new(10., 1);
        assert!(l2.go_on(back.clone()) && l2.changed());
        assert_eq!((l2.kept(), l2.crop()), (l.kept(), l.crop()));
        assert!(l2.undo() && !l2.changed(), "undo gives the whole video back");
        assert!(!CutList::new(10., 2).go_on(back.clone()), "another number of sound tracks");
        assert!(!CutList::new(5., 1).go_on(back), "another length");
        std::fs::remove_dir_all(&data).unwrap();
    }
}
