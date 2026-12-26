//! Brings what is written into a file onto the drive while it's written. Left alone, a system can keep the
//! last half minute in memory, which is gone when the power is.

use std::fs::File;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

/// How often. (Each time the drive has to finish its work, so not after every piece.)
const EVERY: Duration = Duration::from_secs(2);

/// Works until it's dropped, on a thread of its own: a slow drive doesn't hold up what writes.
pub struct Keeper(Option<(Sender<()>, JoinHandle<Option<()>>)>);

impl Keeper {
    pub fn of(file: &File) -> Option<Keeper> {
        let file = file.try_clone().ok()?;
        let (tx, ends) = channel();
        let work = move || {
            while ends.recv_timeout(EVERY) == Err(RecvTimeoutError::Timeout) {
                // (A drive that can't do it has it later by itself, and one that is gone fails at the next write.)
                let _ = file.sync_data();
            }
        };
        Some(Keeper(Some((tx, crate::faults::spawn(crate::faults::Code::Record, work)))))
    }
}

impl Drop for Keeper {
    /// (Its hold on the file goes with it: on Windows the file couldn't be removed otherwise.)
    fn drop(&mut self) {
        if let Some((ends, thread)) = self.0.take() {
            drop(ends);
            let _ = thread.join();
        }
    }
}
