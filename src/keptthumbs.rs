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
        // (Only files named as they are here.)
        let ours = name.split_once('.').filter(|(n, end)| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()) && ["webp", "video", "tmp"].contains(end));
        if ours.is_some_and(|(n, end)| end == "tmp" || !fit.contains(&format!("{n}.webp"))) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// With the facts kept beside it.
pub fn remove_kept(picture: &Path) {
    let _ = std::fs::remove_file(picture);
    let _ = std::fs::remove_file(picture.with_extension("video"));
}
