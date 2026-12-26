//! Work on the rows of a picture or on a long list, spread over the cores of the processor.

/// The least for one more thread, in numbers of the result: starting it takes time too.
const LEAST: usize = 1 << 16;

/// More cores than this are never used at once.
pub const MOST: usize = 8;

/// Makes the rows of `to`, each `row` numbers long. `make` gets some of them and the number of the first. The
/// threads end with the work: nothing of them stays in memory.
pub fn rows<T: Send>(to: &mut [T], row: usize, make: impl Fn(usize, &mut [T]) + Sync) {
    rows_on(MOST, to, row, make);
}

/// The same on so many cores at most.
pub fn rows_on<T: Send>(cores: usize, to: &mut [T], row: usize, make: impl Fn(usize, &mut [T]) + Sync) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(cores).max(1);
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
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MOST);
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

/// Does so many jobs, each on the next core that is free, and gives their results in order. `own` makes what a
/// thread uses again for each of its jobs.
pub fn jobs<K, T: Send>(count: usize, own: impl Fn() -> K + Sync, job: impl Fn(&mut K, usize) -> T + Sync) -> Vec<T> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MOST).min(count);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let some = || {
        let (mut own, mut done) = (own(), Vec::new());
        loop {
            let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n >= count {
                return done;
            }
            done.push((n, job(&mut own, n)));
        }
    };
    let mut done = std::thread::scope(|s| {
        let others: Vec<_> = (1..cores).map(|_| s.spawn(some)).collect();
        let mut done = some();
        for other in others {
            done.extend(other.join().unwrap_or_else(|broke| std::panic::resume_unwind(broke)));
        }
        done
    });
    done.sort_unstable_by_key(|(n, _)| *n);
    done.into_iter().map(|(_, made)| made).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let done = jobs(count, || 0usize, |own, n| {
                *own += 1;
                (n, *own)
            });
            assert!(done.iter().map(|d| d.0).eq(0..count));
            assert_eq!(done.iter().filter(|d| d.1 == 1).count().min(1), count.min(1));
        }
    }
}
