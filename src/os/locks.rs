//! The standard library's locks, for tasks that can break off (`faults`).
//!
//! The library's own lock stays shut for good once a thread broke off while it held it, and every later
//! user gets an error: `Shared::settings` would then hand out the default settings. These open again. What
//! they hold must be whole at any moment: change a copy, and put it in place in one step.

use std::sync::{self, LockResult, MutexGuard};

#[derive(Debug, Default)]
pub struct Mutex<T: ?Sized>(sync::Mutex<T>);

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Mutex<T> {
        Mutex(sync::Mutex::new(value))
    }
}

impl<T: ?Sized> Mutex<T> {
    pub fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
        Ok(self.0.lock().unwrap_or_else(|shut| {
            self.0.clear_poison();
            shut.into_inner()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_again_after_a_task_broke_off() {
        static KEPT: Mutex<Vec<i32>> = Mutex::new(Vec::new());
        let broke = std::thread::spawn(|| {
            let mut kept = KEPT.lock().unwrap();
            kept.push(1);
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(broke.join().is_err());
        assert_eq!(KEPT.lock().map(|k| k.len()).ok(), Some(1));
    }
}
