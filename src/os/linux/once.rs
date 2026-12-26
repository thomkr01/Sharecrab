//! Names that one program of this session holds at a time.

use crate::locks::Mutex;
use sharecrab_linux::instance;
use std::fs::File;
use std::time::Duration;

static HELD: Mutex<Vec<(String, File)>> = Mutex::new(Vec::new());

/// The first one to ask, until this program ends.
pub fn only_setup(name: &str) -> bool {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held.iter().any(|(n, _)| n == name) {
        return false;
    }
    // (Another program that only looks (`held`) has it for a moment.)
    for _ in 0..10 {
        match instance::keep_out(name) {
            Ok(Some(lock)) => {
                held.push((name.to_string(), lock));
                return true;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            // (No folder for running programs: nobody else can hold it.)
            Err(_) => return true,
        }
    }
    false
}

/// Some program holds this name (`only_setup`).
pub fn held(name: &str) -> bool {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(n, _)| n == name) || instance::is_kept_out(name)
}

/// Takes away what is left of a name that nobody uses again.
pub fn forget(name: &str) {
    instance::forget(name);
}

/// A name that is held until this goes.
pub struct Held {
    _lock: Option<File>,
}

impl Held {
    pub fn new(name: &str) -> Held {
        // (Another program that only looks has it for a moment.)
        let lock = (0..10).find_map(|_| match instance::keep_out(name) {
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(5));
                None
            }
            lock => lock.ok()?,
        });
        Held { _lock: lock }
    }
}
