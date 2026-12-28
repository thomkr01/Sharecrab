//! What Sharecrab is busy with: the work it finishes before it ends, and the files it uses now.

use crate::faults::{self, Code};
use crate::locks::Mutex;
use crate::os::files::one_name;
use std::path::Path;

static WORKING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Work that the program finishes before it ends: saving, uploading, converting.
pub struct Work(());

impl Work {
    pub fn start() -> Work {
        WORKING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Work(())
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// `faults::spawn` for such work.
pub fn spawn_as(code: Code, job: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    let work = Work::start();
    std::thread::spawn(move || {
        let _work = work;
        faults::run(code, job);
    })
}

/// The same for work that no code of its own fits.
pub fn spawn(job: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    spawn_as(Code::Background, job)
}

/// How many texts were copied. A picture that was asked for before one, and is ready after it, doesn't take its place.
pub static TEXTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn working() -> bool {
    WORKING.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// The files something is busy with now: open in the editor, being uploaded, deleted, made smaller or
/// moved.
static IN_USE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// As long as this is kept, the file isn't moved or made smaller.
pub struct InUse(u64);

impl InUse {
    /// Several can use a file at once.
    pub fn start(file: &Path) -> InUse {
        Self::add(&mut IN_USE.lock().unwrap_or_else(|e| e.into_inner()), file)
    }

    /// Only when nothing else uses it.
    pub fn alone(file: &Path) -> Option<InUse> {
        let mut list = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        let name = one_name(file);
        (!list.iter().any(|(f, _)| *f == name)).then(|| Self::add(&mut list, file))
    }

    /// Nothing else has begun to use it since.
    pub fn only_one(&self) -> bool {
        let list = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().find(|(_, id)| *id == self.0).is_some_and(|(name, _)| list.iter().filter(|(f, _)| f == name).count() == 1)
    }

    fn add(list: &mut Vec<(String, u64)>, file: &Path) -> InUse {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        list.push((one_name(file), id));
        InUse(id)
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        // (Quick for thousands that end together too.)
        let mut list = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = list.iter().position(|(_, id)| *id == self.0) {
            list.swap_remove(at);
        }
    }
}

#[cfg(test)]
pub fn in_use(file: &Path) -> bool {
    let name = one_name(file);
    IN_USE.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(f, _)| *f == name)
}

/// Wait for that work, 3 minutes at most.
pub fn finish_work() {
    crate::outgoing::all_at_once();
    let since = std::time::Instant::now();
    while working() && since.elapsed().as_secs() < 180 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_in_use_until_the_last_is_done() {
        let file = std::env::temp_dir().join("Sharecrab-In-Use.png");
        let same = if cfg!(windows) { std::path::PathBuf::from(file.to_string_lossy().to_uppercase().replace('\\', "/")) } else { file.clone() };
        assert!(!in_use(&file));
        let (editor, upload) = (InUse::start(&file), InUse::start(&same));
        assert!(in_use(&same) && InUse::alone(&file).is_none());
        drop(editor);
        assert!(in_use(&file) && InUse::alone(&file).is_none());
        drop(upload);
        let alone = InUse::alone(&file);
        assert!(alone.is_some() && InUse::alone(&same).is_none());
        drop(alone);
        assert!(!in_use(&file));
    }
}
