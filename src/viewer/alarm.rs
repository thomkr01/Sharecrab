//! Draws a window again at a time.

use crate::faults::{self, Code};
use gpui::Context;
use std::sync::mpsc;
use std::time::Instant;

/// The executor's timers go by the clock tick of Windows, which can be 16 ms late. A thread sleeps to the
/// millisecond.
pub(super) struct Alarm {
    to: mpsc::Sender<Instant>,
    _draws: gpui::Task<()>,
}

impl Alarm {
    pub(super) fn new<V: 'static>(cx: &mut Context<V>) -> Alarm {
        let (to, asked) = mpsc::channel();
        let (ring, rings) = async_channel::bounded(1);
        faults::spawn(Code::Action, move || keep_time(&asked, &ring));
        let draws = cx.spawn(async move |view, cx| {
            while rings.recv().await.is_ok() && view.update(cx, |_, cx| cx.notify()).is_ok() {}
        });
        Alarm { to, _draws: draws }
    }

    /// Draw at `at`. The time before it, if that's still to come, doesn't count any more.
    pub(super) fn ring(&self, at: Instant) {
        let _ = self.to.send(at);
    }
}

/// Ends with its `Alarm`.
fn keep_time(asked: &mpsc::Receiver<Instant>, ring: &async_channel::Sender<()>) {
    while let Ok(mut at) = asked.recv() {
        loop {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            match asked.try_iter().last() {
                Some(newer) => at = newer,
                None => break,
            }
        }
        if ring.try_send(()).is_err_and(|e| e.is_closed()) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Only the newest time rings, once, and not before it's there.
    #[test]
    fn the_newest_time_rings_once() {
        let (to, asked) = mpsc::channel();
        let (ring, rings) = async_channel::bounded(1);
        let start = Instant::now();
        for ms in [5, 20, 40] {
            to.send(start + Duration::from_millis(ms)).unwrap();
        }
        let keeps = std::thread::spawn(move || keep_time(&asked, &ring));
        rings.recv_blocking().unwrap();
        assert!(start.elapsed() >= Duration::from_millis(40));
        drop(to);
        keeps.join().unwrap();
        assert!(rings.try_recv().is_err());
    }
}
