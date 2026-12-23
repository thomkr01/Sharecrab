//! The pointer highlighter: a ring that goes with the pointer, over everything. Clicks go through it.

use crate::webcam::ring_at;
use crate::tasks::{Event, Shared};
use sharecrab_linux::ring::{self, Look, Ring};
use sharecrab_linux::Can;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Each has a number of its own: one that ended leaves the next alone.
static RING: Mutex<Option<(u32, Ring)>> = Mutex::new(None);

fn ring() -> MutexGuard<'static, Option<(u32, Ring)>> {
    RING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn can() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| ring::can() == Can::Yes)
}

pub fn highlighter_on() -> bool {
    ring().is_some()
}

/// Takes the ring away. Whether there was one.
pub fn end() -> bool {
    // (Not under the lock: this waits for the ring's thread, which can need it.)
    let shown = ring().take();
    shown.is_some()
}

/// Shows the ring, or takes it away.
pub fn toggle(shared: &Arc<Shared>) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    if end() {
        return;
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let draw = |scale: f64, held| {
        let picture = ring_at(held, scale as f32);
        Look { pixels: picture.px, side: picture.w }
    };
    let failed = {
        let shared = shared.clone();
        move |e| {
            let ended = self::ring().take_if(|r| r.0 == number);
            drop(ended);
            shared.send(Event::Failed(format!("The pointer highlighter ended: {e:#}.")));
        }
    };
    let mut ring = ring();
    match Ring::new(Box::new(draw), failed) {
        Ok(new) => *ring = Some((number, new)),
        Err(e) => shared.send(Event::Failed(format!("The pointer highlighter couldn't start: {e:#}."))),
    }
}
