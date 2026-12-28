//! The files that the viewer opens, and the ones beside them in the folder.

use crate::plaintext::extension;
use std::path::{Path, PathBuf};

/// The files it opens.
pub const IMAGES: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jfif", "bmp", "gif", "webp", "tif", "tiff", "ico", "tga", "ppm",
    "pgm", "pbm", "pam", "pnm", "qoi", "hdr", "exr", "dds", "ff", "svg", "avif", "jxl",
    #[cfg(any(windows, feature = "heic"))] "heic",
    #[cfg(any(windows, feature = "heic"))] "heif",
];
pub const VIDEOS: &[&str] = &["mp4", "m4v", "mov", "mkv", "3gp", "webm", "wmv", "avi", "mpg", "mpeg", "m2ts"];

pub(super) fn is_video(path: &Path) -> bool {
    VIDEOS.contains(&extension(path).as_str())
}

pub(super) fn is_gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

/// Videos and GIFs play in a program of their own: a damaged one can't stop the hotkeys or a recording.
pub(super) fn plays(path: &Path) -> bool {
    is_video(path) || is_gif(path)
}

pub fn known(path: &Path) -> bool {
    let ext = extension(path);
    IMAGES.iter().chain(VIDEOS).any(|e| ext == *e)
}

pub fn supported_file(path: &Path) -> bool {
    known(path) && path.is_file()
}

/// The pictures and videos in this file's folder, in the order the file manager sorts names. The file
/// itself has its place among them also when it's gone.
fn folder_files(path: &Path) -> Vec<PathBuf> {
    let Some(entries) = path.parent().and_then(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
    let mut files: Vec<_> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_dir())).map(|e| e.path()).filter(|p| known(p)).collect();
    if !files.iter().any(|p| same_name(p, path)) {
        files.push(path.to_path_buf());
    }
    files.sort_by_cached_key(|p| crate::sys::files::by_name(p));
    files
}

/// Two files of one folder are one: in Windows small and capital letters are alike.
fn same_name(a: &Path, b: &Path) -> bool {
    let name = |p: &Path| p.file_name().map(|n| crate::os::files::one_name(Path::new(n)));
    name(a) == name(b)
}

/// The next file in the folder and the one before; after the last comes the first.
pub(super) fn beside(path: &Path) -> Option<[PathBuf; 2]> {
    let files = folder_files(path);
    let at = files.iter().position(|p| same_name(p, path))?;
    let n = files.len();
    (n > 1).then(|| [at + 1, at + n - 1].map(|to| files[to % n].clone()))
}

/// The next (or previous) file in the folder.
pub(super) fn neighbour(path: &Path, forward: bool) -> Option<PathBuf> {
    beside(path).map(|[next, before]| if forward { next } else { before })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder's pictures and videos come one after the other as Windows sorts them, round and
    /// round; other files are passed over.
    #[test]
    fn steps_through_the_folder() {
        let dir = std::env::temp_dir().join(format!("sharecrab-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["shot 10.png", "shot 2.JPG", "clip.mp4", "notes.txt"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let step = |from: &str, forward| neighbour(&dir.join(from), forward).map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        assert_eq!(step("clip.mp4", true).as_deref(), Some("shot 2.JPG"));
        assert_eq!(step("shot 2.JPG", true).as_deref(), Some("shot 10.png"));
        assert_eq!(step("shot 10.png", true).as_deref(), Some("clip.mp4"));
        assert_eq!(step("clip.mp4", false).as_deref(), Some("shot 10.png"));
        assert_eq!(step("gone.png", true).as_deref(), Some("shot 2.JPG"), "deleted while it was shown");
        #[cfg(windows)]
        assert_eq!(step("SHOT 10.PNG", false).as_deref(), Some("shot 2.JPG"), "one file, whatever its capitals");
        std::fs::remove_file(dir.join("shot 2.JPG")).unwrap();
        assert_eq!(beside(&dir.join("clip.mp4")), Some([dir.join("shot 10.png"), dir.join("shot 10.png")]), "the other one on both sides");
        std::fs::remove_file(dir.join("shot 10.png")).unwrap();
        assert_eq!(beside(&dir.join("clip.mp4")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
