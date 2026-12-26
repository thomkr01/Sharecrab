//! The gallery's small pictures that are kept on the disk: how their files are named, and how they go
//! when the picture does. thumbs.rs makes and reads them.

use std::collections::HashSet;
use std::path::Path;
use std::time::SystemTime;

/// In the folder with Sharecrab's own files.
pub const FOLDER: &str = "Thumbnails";
/// How wide or high they are: the usual size, and the bigger ones kept for sharp gallery pictures.
pub const SIZES: [u32; 4] = [420, 840, 1280, 1920];

pub fn name_of(path: &str, meta: &std::fs::Metadata, side: u32) -> Option<String> {
    Some(cache_name(path, meta.len(), meta.modified().ok()?, side))
}

fn cache_name(path: &str, size: u64, changed: SystemTime, side: u32) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    size.hash(&mut h);
    changed.hash(&mut h);
    side.hash(&mut h);
    // Those made before pictures were shown in their own colours aren't used any more.
    "colours".hash(&mut h);
    format!("{:016x}.webp", h.finish())
}

/// Delete the kept small pictures of a file that was there with this size and changed time.
pub fn forget_kept(folder: &Path, path: &str, size: u64, changed: SystemTime) {
    for side in SIZES {
        remove_kept(&folder.join(cache_name(path, size, changed, side)));
    }
}

/// Delete the kept small pictures that aren't of one of these files as it is now: they still show what
/// was redacted or deleted since.
pub fn keep_only(folder: &Path, paths: &[String]) {
    let mut fit = HashSet::new();
    for p in paths {
        if let Ok(meta) = std::fs::metadata(p) {
            fit.extend(SIZES.into_iter().filter_map(|s| name_of(p, &meta, s)));
        }
    }
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if ours(&name).is_some_and(|(n, end)| end == "tmp" || !fit.contains(&format!("{n}.webp"))) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A file named as they are here: its name and its ending.
fn ours(name: &str) -> Option<(&str, &str)> {
    name.split_once('.').filter(|(n, end)| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()) && ["webp", "video", "tmp"].contains(end))
}

/// Delete the oldest ones, until the others take no more than so many bytes.
pub fn make_room(folder: &Path, most: u64) {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let pictures = files.filter(|e| ours(&e.file_name().to_string_lossy()).is_some_and(|(_, end)| end == "webp"));
    let mut pictures: Vec<_> = pictures.filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path())))).collect();
    let mut all: u64 = pictures.iter().map(|(_, bytes, _)| bytes).sum();
    if all <= most {
        return;
    }
    pictures.sort();
    for (_, bytes, picture) in pictures {
        if all <= most {
            return;
        }
        remove_kept(&picture);
        all -= bytes;
    }
}

/// With the facts kept beside it.
pub fn remove_kept(picture: &Path) {
    let _ = std::fs::remove_file(picture);
    let _ = std::fs::remove_file(picture.with_extension("video"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The oldest go, with what is kept beside them, and nothing else in the folder.
    #[test]
    fn the_oldest_make_room() {
        let folder = std::env::temp_dir().join(format!("sharecrab-room-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |n: u64, end: &str| folder.join(format!("{n:016x}.{end}"));
        for n in 0..4 {
            std::fs::write(file(n, "webp"), [0; 100]).unwrap();
            std::fs::write(file(n, "video"), "1 2 3").unwrap();
            let made = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000 - n);
            std::fs::File::options().write(true).open(file(n, "webp")).unwrap().set_modified(made).unwrap();
        }
        std::fs::write(folder.join("mine.webp"), [0; 5000]).unwrap();
        let there = || (0..4).filter(|n| file(*n, "webp").is_file() && file(*n, "video").is_file()).collect::<Vec<_>>();
        make_room(&folder, 400);
        assert_eq!(there(), [0, 1, 2, 3]);
        make_room(&folder, 399);
        assert_eq!(there(), [0, 1, 2]);
        make_room(&folder, 150);
        assert_eq!(there(), [0]);
        assert!(!file(1, "video").exists() && folder.join("mine.webp").is_file());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
