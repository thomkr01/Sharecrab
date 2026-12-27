//! What a video's window still has to take, between the thread that prepares it and the one that draws.
//!
//! A window that is covered by another one, or on a slow screen, is drawn only every 35 ms or so. A video of 60
//! pictures a second has two of them and as many blocks of sound in that time. When pictures and sound share one
//! limit, the sound comes too late and has holes. A picture takes a lot of memory, sound takes none to speak of:
//! so each has its own.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};

/// So many blocks of sound wait beside the pictures. (A block can be as short as 2.5 ms.)
const SOUNDS: usize = 32;
/// So many parts has the room of one picture.
const PARTS: usize = 4;

/// Pictures that come fast take less of the room, so that more of them wait: else they hold up the sound again.
fn parts(after: f64) -> usize {
    match after {
        ..0.00625 => 1,
        ..0.0125 => 2,
        _ => PARTS,
    }
}

pub(super) struct Giver<T> {
    to: SyncSender<(usize, T)>,
    /// One for each part of a picture that waits.
    parts: SyncSender<()>,
}

pub(super) struct Taker<T> {
    from: Receiver<(usize, T)>,
    parts: Receiver<()>,
}

pub(super) fn queue<T>(pictures: usize) -> (Giver<T>, Taker<T>) {
    let ((to, from), (give, take)) = (sync_channel(pictures * PARTS + SOUNDS), sync_channel(pictures * PARTS));
    (Giver { to, parts: give }, Taker { from, parts: take })
}

impl<T> Giver<T> {
    /// Waits until there is room for a picture that comes so long after the one before. False: nobody takes it any
    /// more.
    pub(super) fn picture(&self, one: T, after: f64) -> bool {
        let parts = parts(after);
        (0..parts).all(|_| self.parts.send(()).is_ok()) && self.to.send((parts, one)).is_ok()
    }

    /// The same for all that is no picture.
    pub(super) fn give(&self, one: T) -> bool {
        self.to.send((0, one)).is_ok()
    }

    /// The same for what isn't worth a wait.
    pub(super) fn offer(&self, one: T) -> bool {
        !matches!(self.to.try_send((0, one)), Err(TrySendError::Disconnected(_)))
    }
}

impl<T> Taker<T> {
    pub(super) fn try_recv(&self) -> Result<T, TryRecvError> {
        let (parts, one) = self.from.try_recv()?;
        // (They were put there before the picture was.)
        self.parts.try_iter().take(parts).for_each(drop);
        Ok(one)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::until;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Arc;

    /// A window that is drawn only every 36 ms gets all the pictures and the sound of that time at each look, for
    /// each number of pictures a second, and never more pictures than there may be.
    #[test]
    fn pictures_do_not_hold_up_the_sound() {
        for (each_second, most, block) in [(30, 3, 21), (60, 3, 21), (60, 5, 21), (120, 6, 21), (240, 12, 21), (60, 3, 3)] {
            // Two seconds: (time in ms, whether it's a picture).
            let mut all: Vec<(u32, bool)> = (0..each_second * 2).map(|n| (n * 1000 / each_second, true)).collect();
            all.extend((0..2000 / block).map(|n| (n * block, false)));
            all.sort_unstable();
            let (to, from) = queue(match each_second { 240 => most / 4, 120 => most / 2, _ => most });
            let given = Arc::new(AtomicUsize::new(0));
            let gives = std::thread::spawn({
                let (all, given) = (all.clone(), given.clone());
                move || all.into_iter().all(|one| {
                    let taken = if one.1 { to.picture(one, 1. / f64::from(each_second)) } else { to.give(one) };
                    given.fetch_add(1, SeqCst);
                    taken
                })
            });
            let mut got = Vec::new();
            for look in 0.. {
                // (Up to the picture that has no room.)
                let there = all.iter().enumerate().skip(got.len()).filter(|(_, one)| one.1).nth(most).map_or(all.len(), |(n, _)| n);
                until("the queue is full", || given.load(SeqCst) == there);
                assert!(there == all.len() || all[there].0 > look * 36, "{each_second} a second: late at {} ms", look * 36);
                // It takes what is due.
                while got.len() < all.len() && all[got.len()].0 <= look * 36 {
                    got.push(from.try_recv().unwrap());
                }
                if got.len() == all.len() {
                    break;
                }
            }
            assert!(gives.join().unwrap() && got == all);
        }
    }

    /// Whoever waits for room ends with the window, and what is only offered never waits.
    #[test]
    fn nothing_waits_for_a_window_that_is_gone() {
        let (to, from) = queue(1);
        assert!(to.picture(1, 1.));
        (0..50).for_each(|_| assert!(to.offer(0)));
        let waits = std::thread::spawn(move || (to.picture(2, 1.), to.give(0), to.offer(0)));
        drop(from);
        assert_eq!(waits.join().unwrap(), (false, false, false));
    }
}
