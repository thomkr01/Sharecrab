//! The number that `%i` in a file name stands for: one more for each name, also after a restart.

use std::path::Path;

/// The last number, in Sharecrab's own folder.
pub const FILE: &str = "name-number.txt";

/// The number that the next name gets.
pub fn coming(folder: &Path) -> u64 {
    std::fs::read_to_string(folder.join(FILE)).ok().and_then(|n| n.trim().parse::<u64>().ok()).unwrap_or(0).saturating_add(1)
}

/// The same for a page that is drawn again and again: read once a second.
pub fn shown() -> u64 {
    static SEEN: crate::locks::Mutex<Option<(std::time::Instant, u64)>> = crate::locks::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = seen.filter(|(at, _)| at.elapsed().as_secs() < 1);
    seen.insert(fresh.unwrap_or_else(|| (std::time::Instant::now(), coming(&crate::settings::data_dir())))).1
}

/// The number for this name. The next one gets another.
pub fn take(folder: &Path) -> u64 {
    // (What was given last: it goes on from there where the file can't be written.)
    static LAST: crate::locks::Mutex<u64> = crate::locks::Mutex::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let number = coming(folder).max(last.saturating_add(1));
    *last = number;
    let new = folder.join(FILE).with_extension("tmp");
    let _ = std::fs::write(&new, number.to_string()).and_then(|()| std::fs::rename(&new, folder.join(FILE)));
    number
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_on() {
        let folder = std::env::temp_dir().join(format!("sharecrab-count-{:x}", crate::naming::random_u64()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(coming(&folder), 1);
        // (Other tests can take numbers meanwhile, so only the order counts.)
        std::fs::write(folder.join(FILE), "1000000\n").unwrap();
        assert_eq!(coming(&folder), 1_000_001);
        let first = take(&folder);
        assert!(first > 1_000_000 && coming(&folder) == first + 1);
        assert!(std::thread::scope(|s| s.spawn(|| take(&folder)).join().unwrap()) > first);
        // A folder that is gone doesn't stop it.
        let before = take(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(take(&folder) > before);
    }
}
