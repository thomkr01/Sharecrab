//! Work spread over the cores of the processor: on the rows of a picture, or on a list.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// The least for one more thread, in numbers of the result: starting it takes time too.
const LEAST: usize = 1 << 16;

/// More cores than this are never used at once.
pub const MOST: usize = 8;

/// How many cores there are, up to `most`.
pub fn usable(most: usize) -> usize {
    // (Linux reads several files for the answer, and each picture of a video asks some times.)
    static ALL: OnceLock<usize> = OnceLock::new();
    let all = *ALL.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    all.min(most).max(1)
}

/// Makes the rows of `to`, each `row` numbers long. `make` gets some of them and the number of the first. The
/// threads end with the work: nothing of them stays in memory.
pub fn rows<T: Send>(to: &mut [T], row: usize, make: impl Fn(usize, &mut [T]) + Sync) {
    rows_on(MOST, to, row, make);
}

/// The same on so many cores at most.
pub fn rows_on<T: Send>(cores: usize, to: &mut [T], row: usize, make: impl Fn(usize, &mut [T]) + Sync) {
    let cores = usable(cores);
    let row = row.max(1);
    let each = (to.len() / row).div_ceil(cores).max(LEAST.div_ceil(row));
    let make = &make;
    std::thread::scope(|s| {
        let mut parts = to.chunks_mut(each * row).enumerate();
        let first = parts.next();
        for (n, part) in parts {
            s.spawn(move || make(n * each, part));
        }
        // (This thread has nothing else to do meanwhile.)
        if let Some((_, part)) = first {
            make(0, part);
        }
    });
}

/// A list made from a long one, in its order. `work` gets a part of it and the number of the first one there;
/// fewer than `least` aren't worth one more thread.
pub fn parts<T: Sync, R: Send>(all: &[T], least: usize, work: impl Fn(usize, &[T]) -> Vec<R> + Sync) -> Vec<R> {
    let cores = usable(MOST);
    let each = all.len().div_ceil(cores).max(least).max(1);
    if all.len() <= each {
        return work(0, all);
    }
    let work = &work;
    std::thread::scope(|s| {
        let others: Vec<_> = all.chunks(each).enumerate().skip(1).map(|(n, part)| s.spawn(move || work(n * each, part))).collect();
        let mut out = work(0, &all[..each]);
        for other in others {
            out.extend(other.join().unwrap_or_else(|why| std::panic::resume_unwind(why)));
        }
        out
    })
}

/// Does so many jobs, `at_once` side by side: each thread takes the next one when it is done. The results come in
/// order. `own` makes what a thread uses again for each of its jobs.
pub fn jobs<K, T: Send>(at_once: usize, count: usize, own: impl Fn() -> K + Sync, job: impl Fn(&mut K, usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let some = || {
        let (mut own, mut done) = (own(), Vec::new());
        loop {
            let n = next.fetch_add(1, Relaxed);
            if n >= count {
                return done;
            }
            done.push((n, job(&mut own, n)));
        }
    };
    let mut done = std::thread::scope(|s| {
        let others: Vec<_> = (1..at_once.min(count)).map(|_| s.spawn(some)).collect();
        let mut done = some();
        for other in others {
            done.extend(other.join().unwrap_or_else(|broke| std::panic::resume_unwind(broke)));
        }
        done
    });
    done.sort_unstable_by_key(|(n, _)| *n);
    done.into_iter().map(|(_, made)| made).collect()
}

/// The same work for each of these, in the same way.
pub fn each<T: Sync, A: Send>(at_once: usize, all: &[T], work: impl Fn(&T) -> A + Sync) -> Vec<A> {
    jobs(at_once, all.len(), || (), |_, n| work(&all[n]))
}

/// How many pictures of so many pixels are worked on at once, up to `most`: together they take no more memory than
/// four in 4K.
pub fn pictures(most: usize, pixels: u64) -> usize {
    usable(most).min((36_000_000 / pixels.max(1)) as usize).max(1)
}

/// The same work for each that `from` gives, `at_once` side by side, and `then` gets what was made in the order of
/// `from`. A thread whose turn hasn't come waits with what it made, so no more than `at_once` are in memory. The first
/// error of `then` ends it: it gets no more, and `from` isn't asked again.
pub fn in_order<A, B: Send, E: Send>(at_once: usize, from: impl Iterator<Item = A> + Send, work: impl Fn(A) -> B + Sync, mut then: impl FnMut(B) -> Result<(), E> + Send) -> Result<(), E> {
    if at_once <= 1 {
        return from.map(work).try_for_each(then);
    }
    struct Turn<F, E> {
        now: usize,
        then: F,
        /// `then` said so, or a thread broke.
        over: bool,
        error: Option<E>,
    }
    /// The others don't wait for a thread that broke.
    struct Broke<'a, F, E>(&'a Mutex<Turn<F, E>>, &'a Condvar);
    impl<F, E> Drop for Broke<'_, F, E> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                locked(self.0).over = true;
                self.1.notify_all();
            }
        }
    }
    let from = Mutex::new(from.enumerate());
    let (turn, changed) = (Mutex::new(Turn { now: 0, then: &mut then, over: false, error: None }), Condvar::new());
    let some = || {
        let _broke = Broke(&turn, &changed);
        loop {
            let next = {
                let mut from = locked(&from);
                if locked(&turn).over { None } else { from.next() }
            };
            let Some((n, one)) = next else { return };
            let made = work(one);
            let mut turn = changed.wait_while(locked(&turn), |turn| turn.now != n && !turn.over).unwrap_or_else(PoisonError::into_inner);
            if turn.over {
                return;
            }
            turn.now += 1;
            if let Err(e) = (turn.then)(made) {
                (turn.over, turn.error) = (true, Some(e));
            }
            changed.notify_all();
        }
    };
    std::thread::scope(|s| {
        let others: Vec<_> = (1..at_once).map(|_| s.spawn(some)).collect();
        some();
        for other in others {
            other.join().unwrap_or_else(|broke| std::panic::resume_unwind(broke));
        }
    });
    turn.into_inner().unwrap_or_else(PoisonError::into_inner).error.map_or(Ok(()), Err)
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Red and blue change places in each pixel of four bytes, in the picture's own memory. Screens and
/// windows have blue first, pictures red.
pub fn swap_red_blue(pixels: &mut [u8]) {
    // (A megabyte is done sooner than a thread starts.)
    rows_on((pixels.len() >> 20).min(MOST), pixels, 4, |_, part| part.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = swapped(*p).to_le_bytes()));
}

/// (As one number, so that the processor does several pixels in one step. Byte by byte takes over twice as long.)
#[inline(always)]
fn swapped(pixel: [u8; 4]) -> u32 {
    let v = u32::from_le_bytes(pixel);
    v & 0xFF00_FF00 | v >> 16 & 0xFF | (v & 0xFF) << 16
}

/// Copies pixels of four bytes, with red and blue in each other's place. None stays see-through.
pub fn copy_swapped(from: &[u8], to: &mut [u8]) {
    for (to, from) in to.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
        *to = (swapped(*from) | 0xFF00_0000).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hash;

    /// Each row is made once, with its own number, whatever the size and the number of cores.
    #[test]
    fn every_row_is_made_once() {
        for (row, high) in [(1, 0), (3, 1), (7, 30_000), (40_000, 9), (100_000, 2), (0, 5)] {
            for cores in [0, 1, 3, 8] {
                let mut to = vec![0u32; row * high];
                rows_on(cores, &mut to, row, |first, part| {
                    for (y, line) in part.chunks_mut(row).enumerate() {
                        line.iter_mut().for_each(|v| *v += (first + y) as u32 + 1);
                    }
                });
                assert!(to.iter().enumerate().all(|(i, v)| *v as usize == i / row + 1), "{high} rows of {row} on {cores}");
            }
        }
    }

    #[test]
    fn a_list_keeps_its_order() {
        for n in [0, 1, 2, 9, 100, 1001] {
            let all: Vec<usize> = (0..n).collect();
            assert_eq!(parts(&all, 3, |first, part| part.iter().enumerate().inspect(|(i, v)| assert_eq!(first + i, **v)).map(|(_, v)| v * 2).collect()), all.iter().map(|v| v * 2).collect::<Vec<_>>());
        }
    }

    /// Each job is done once and its result has its place, also when there are more cores than jobs.
    #[test]
    fn every_job_is_done_once() {
        for count in [0, 1, 2, 7, 500] {
            let done = jobs(4, count, || 0usize, |own, n| {
                *own += 1;
                (n, *own)
            });
            assert!(done.iter().map(|d| d.0).eq(0..count));
            assert_eq!(done.iter().filter(|d| d.1 == 1).count().min(1), count.min(1));
        }
    }

    /// Each is done once, the answers are in order, and no more are done at the same time than asked for.
    #[test]
    fn each_is_done_once_and_in_order() {
        for (count, at_once) in [(0, 4), (1, 4), (40, 0), (40, 1), (40, 3), (3, 8)] {
            let all: Vec<usize> = (0..count).collect();
            let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let answers = each(at_once, &all, |n| {
                most.fetch_max(now.fetch_add(1, Relaxed) + 1, Relaxed);
                // (Some take longer than others.)
                (0..n * 7 % 5 * 20_000).for_each(|n| std::hint::black_box(n).hash(&mut std::hash::DefaultHasher::new()));
                now.fetch_sub(1, Relaxed);
                n * 2
            });
            assert_eq!(answers, all.iter().map(|n| n * 2).collect::<Vec<_>>());
            assert!(most.into_inner() <= at_once.max(1), "{count}, {at_once} at once");
        }
    }

    /// What is made comes in order, never more of it is in memory than asked for, and nothing comes after an error.
    #[test]
    fn made_side_by_side_and_taken_in_order() {
        for (count, at_once) in [(0, 4), (1, 4), (60, 0), (60, 1), (60, 3), (3, 8)] {
            for wrong in [0, 1, 17, 59, 100] {
                let (now, most, mut got) = (AtomicUsize::new(0), AtomicUsize::new(0), Vec::new());
                let from = (0..count).inspect(|_| { most.fetch_max(now.fetch_add(1, Relaxed) + 1, Relaxed); });
                let end = in_order(at_once, from, |n| {
                    (0..n * 7 % 5 * 20_000).for_each(|n| std::hint::black_box(n).hash(&mut std::hash::DefaultHasher::new()));
                    n
                }, |n| {
                    now.fetch_sub(1, Relaxed);
                    got.push(n);
                    if n == wrong { Err(n) } else { Ok(()) }
                });
                assert!(got.iter().copied().eq(0..count.min(wrong + 1)), "{got:?}");
                assert_eq!(end, if wrong < count { Err(wrong) } else { Ok(()) });
                assert!(most.into_inner() <= at_once.max(1), "{count}, {at_once} at once");
            }
        }
    }

    /// A thread that breaks breaks the whole work, and no other one waits for it for ever.
    #[test]
    fn broken_work_ends() {
        for bad in [0, 5, 39] {
            for place in 0..3 {
                let broken = |here, n| assert!(here != place || n != bad, "broken on purpose");
                let work = || in_order(4, (0..40).inspect(|n| broken(0, *n)), |n| { broken(1, n); n }, |n| { broken(2, n); Ok::<_, ()>(()) });
                assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err());
            }
        }
    }

    /// The same bytes as one pixel after the other, whatever the size.
    #[test]
    fn red_and_blue_change_places() {
        for pixels in [0, 1, 2, 5, 16_384, 16_385, 700_001] {
            let before: Vec<u8> = (0..pixels * 4).map(|i| (i * 31 % 251) as u8).collect();
            let right = |alpha: fn(u8) -> u8| before.chunks(4).flat_map(|p| [p[2], p[1], p[0], alpha(p[3])]).collect::<Vec<_>>();
            let mut to = before.clone();
            swap_red_blue(&mut to);
            assert!(to == right(|a| a), "{pixels} pixels in place");
            copy_swapped(&before, &mut to);
            assert!(to == right(|_| 255), "{pixels} pixels copied");
        }
    }
}
