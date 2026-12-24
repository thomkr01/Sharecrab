//! How the program is packed in the setup: in parts of one length, each on its own, so that the processor
//! unpacks them all at once. In front stand the program's length and the length of each packed part.

use lzma_rust2::{Lzma2Reader, filter::bcj::BcjReader};
use std::io::{Error, ErrorKind, Read, Result};

pub const PARTS: usize = 8;

/// The length of a part (the last one can be shorter), and how far back the packing looks: all of its part.
pub fn part(program: usize) -> (usize, u32) {
    let long = program.div_ceil(PARTS).max(1);
    (long, long.next_power_of_two().max(4096) as u32)
}

pub fn unpack(packed: &[u8]) -> Result<Vec<u8>> {
    let damaged = || Error::from(ErrorKind::InvalidData);
    let (head, mut rest) = packed.split_at_checked(4 * (1 + PARTS)).ok_or_else(damaged)?;
    let mut numbers = head.chunks_exact(4).map(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize);
    // (No program packs to a tenth. A damaged length must not ask for all the memory.)
    let length = numbers.next().filter(|&length| length / 10 <= packed.len()).ok_or_else(damaged)?;
    let mut program = vec![0; length];
    let (long, back) = part(program.len());
    std::thread::scope(|all| {
        let mut work = Vec::new();
        for (part, length) in program.chunks_mut(long).zip(numbers) {
            let (one, next) = rest.split_at_checked(length).ok_or_else(damaged)?;
            rest = next;
            work.push(all.spawn(move || BcjReader::new_x86(Lzma2Reader::new(one, back, None), 0).read_exact(part)));
        }
        work.into_iter().try_for_each(|one| one.join().unwrap_or_else(|_| Err(damaged())))
    })?;
    Ok(program)
}
