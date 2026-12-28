//! Where Sharecrab keeps its own files, and where captures go when no folder is chosen.

use std::path::{Path, PathBuf};

/// In the data folder: what is known of the recordings that run (unfinished.rs).
pub const RECORDING: &str = "Recording";

/// Where captures go when no folder is chosen: Screenshots in Sharecrab's folder, on Linux in the person's pictures.
pub fn own_screenshots() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(pictures) = crate::os::files::pictures_folder() {
        return pictures;
    }
    data_dir().join("Screenshots")
}

/// The folder is Sharecrab's own screenshots folder, or a link (junction) that leads there.
pub fn leads_to_own_screenshots(p: &Path) -> bool {
    match (std::fs::canonicalize(p), std::fs::canonicalize(own_screenshots())) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The app's own folder: Documents\Sharecrab, on Linux where the desktop keeps what programs own.
/// The test build uses it too.
pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    #[cfg(target_os = "linux")]
    if let Some(own) = crate::os::files::own_folder() {
        return DIR.get_or_init(|| own).clone();
    }
    DIR.get_or_init(|| own_folder(&documents_dirs(), &std::env::temp_dir())).clone()
}

/// The places Documents can be: in the person's folder, and where Windows says it was moved to
/// (another drive, OneDrive).
pub fn documents_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    let moved = crate::os::files::documents(home.as_deref()).filter(|d| home.as_ref().map(|h| h.join("Documents")).as_ref() != Some(d));
    home.map(|h| h.join("Documents")).into_iter().chain(moved).collect()
}

/// Sharecrab's folder in Documents: where it is already, else in the last of `documents` (where
/// they are now). It was in the temporary folder when Documents had been moved; the settings and
/// the history come over from there, and captures stay where the history finds them.
fn own_folder(documents: &[PathBuf], temp: &Path) -> PathBuf {
    let temp = temp.join("Sharecrab");
    // (Only for now when their drive isn't there yet: a new folder in the old place would stay in use.)
    let there = || documents.last().filter(|d| d.is_dir()).map(|d| d.join("Sharecrab"));
    let Some(own) = documents.iter().map(|d| d.join("Sharecrab")).find(|d| d.is_dir()).or_else(there) else { return temp };
    if !own.join("settings.json").exists() && temp.join("settings.json").is_file() && std::fs::create_dir_all(&own).is_ok() {
        for name in ["history.jsonl", "settings.json"] {
            if !own.join(name).exists() {
                let _ = std::fs::read(temp.join(name)).and_then(|bytes| crate::savefile::write_whole(&own.join(name), &bytes));
            }
        }
    }
    own
}

/// Replace %NAME% with ShareX's own names of folders and environment values (unknown names stay as they are).
pub fn expand_env(s: &str) -> String {
    let value = |name: &str| {
        let folder = crate::os::files::named_folder(name).and_then(|f| f.into_os_string().into_string().ok());
        folder.or_else(|| std::env::var(name).or_else(|_| std::env::var(name.to_ascii_uppercase())).ok())
    };
    let (mut out, mut rest) = (String::new(), s);
    while let Some((before, after)) = rest.split_once('%') {
        out += before;
        let known = after.split_once('%').filter(|(name, _)| !name.is_empty()).and_then(|(name, then)| Some((value(name)?, then)));
        // (A % that begins no name is a letter like any other.)
        rest = if let Some((value, then)) = known {
            out += &value;
            then
        } else {
            out.push('%');
            after
        };
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percent_sign_that_begins_no_name_stays() {
        let path = std::env::var("PATH").unwrap();
        assert_eq!(expand_env("50% off/%PATH%"), format!("50% off/{path}"));
        assert_eq!(expand_env("%no such name%/x %% 100%"), "%no such name%/x %% 100%");
    }

    /// Documents on another drive: Sharecrab's folder is there, with what it had kept before.
    #[test]
    fn documents_can_be_moved() {
        let base = std::env::temp_dir().join(format!("sharecrab-docs-{}", crate::naming::random_u64()));
        let (home, moved, temp) = (base.join("home"), base.join("moved"), base.join("temp"));
        for d in [&home, &moved, &temp.join("Sharecrab").join("Screenshots")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let both = [home.clone(), moved.clone()];
        assert_eq!(own_folder(&[], &temp), temp.join("Sharecrab"));
        assert_eq!(own_folder(&both, &temp), moved.join("Sharecrab"));
        assert_eq!(own_folder(&[home.clone(), base.join("drive that is gone")], &temp), temp.join("Sharecrab"));
        let was = |n: &str| temp.join("Sharecrab").join(n);
        for n in ["settings.json", "history.jsonl", "Screenshots/a.png"] {
            std::fs::write(was(n), n).unwrap();
        }
        assert_eq!(own_folder(&both, &temp), moved.join("Sharecrab"));
        assert_eq!(std::fs::read_to_string(moved.join("Sharecrab").join("settings.json")).unwrap(), "settings.json");
        assert!(moved.join("Sharecrab").join("history.jsonl").is_file() && was("Screenshots/a.png").is_file());
        // One in the old place stays in use.
        std::fs::create_dir_all(home.join("Sharecrab")).unwrap();
        assert_eq!(own_folder(&both, &base), home.join("Sharecrab"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn own_screenshots_folder_is_recognised() {
        let own = own_screenshots();
        std::fs::create_dir_all(&own).unwrap();
        assert!(leads_to_own_screenshots(&own));
        // Its parent spelled another way still leads there.
        assert!(leads_to_own_screenshots(&own.parent().unwrap().join(".").join(own.file_name().unwrap())));
        let other = std::env::temp_dir().join("sharecrab-not-own-screens");
        std::fs::create_dir_all(&other).unwrap();
        assert!(!leads_to_own_screenshots(&other));
        assert!(!leads_to_own_screenshots(Path::new(r"Z:\does\not\exist")));
        let _ = std::fs::remove_dir(&other);
    }
}
