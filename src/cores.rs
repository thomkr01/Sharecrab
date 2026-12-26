//! Work on the rows of a picture, spread over the cores of the processor.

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
}
