//! The best lengths for a table of codes: what comes often gets a short one.

/// How long the code of each symbol is, `limit` bits at most, so that all together take the fewest bits (the
/// package-merge way). `single`: how often each symbol comes, two at least; they come back sorted by that. All codes
/// are used up.
pub fn lengths(mut single: Vec<(u64, usize)>, limit: usize) -> Vec<(usize, u8)> {
    single.sort_by_key(|s| s.0);
    // In each round, two and two of the round before are a pack beside the single symbols, sorted by how often they
    // come. Only which ones are packs has to be known later.
    let mut weights: Vec<u64> = single.iter().map(|s| s.0).collect();
    let mut rounds = vec![vec![false; single.len()]];
    for _ in 1..limit {
        let mut packs = weights.chunks_exact(2).map(|two| two[0] + two[1]).peekable();
        let (mut next, mut is_pack) = (Vec::with_capacity(2 * single.len()), Vec::with_capacity(2 * single.len()));
        for (count, _) in &single {
            while let Some(pack) = packs.next_if(|pack| pack < count) {
                next.push(pack);
                is_pack.push(true);
            }
            next.push(*count);
            is_pack.push(false);
        }
        for pack in packs {
            next.push(pack);
            is_pack.push(true);
        }
        weights = next;
        rounds.push(is_pack);
    }
    // The first ones of the last round are taken, and with each pack the two that it is made of.
    let mut lengths: Vec<(usize, u8)> = single.iter().map(|s| (s.1, 0)).collect();
    let mut taken = 2 * single.len() - 2;
    for round in rounds.iter().rev() {
        let packs = round[..taken].iter().filter(|pack| **pack).count();
        lengths[..taken - packs].iter_mut().for_each(|l| l.1 += 1);
        taken = 2 * packs;
    }
    lengths
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All codes are used up, none is too long, and with room for long ones no table can be shorter.
    #[test]
    fn the_lengths_make_a_whole_table() {
        let mut noise = 9u64;
        for symbols in [2usize, 3, 7, 16, 128, 280] {
            for grows in [1u64, 2, 40] {
                let counts: Vec<(u64, usize)> = (0..symbols).map(|s| {
                    noise = noise.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    (1 + (noise >> 40) % 50 * grows.pow((s % 5) as u32), s)
                }).collect();
                for limit in [9, 15, 40] {
                    let made = lengths(counts.clone(), limit);
                    assert_eq!(made.len(), symbols);
                    assert!(made.iter().all(|l| (1..=limit).contains(&(l.1 as usize))));
                    assert_eq!(made.iter().map(|l| 1u64 << (limit - l.1 as usize)).sum::<u64>(), 1 << limit);
                    if limit == 40 {
                        // (The well-known way without a limit: the two rarest become one, again and again.)
                        let (mut left, mut bits) = (counts.iter().map(|c| c.0).collect::<Vec<_>>(), 0);
                        while left.len() > 1 {
                            left.sort_unstable_by(|a, b| b.cmp(a));
                            let two = left.pop().unwrap() + left.pop().unwrap();
                            bits += two;
                            left.push(two);
                        }
                        assert_eq!(made.iter().map(|(s, l)| counts[*s].0 * u64::from(*l)).sum::<u64>(), bits);
                    }
                }
            }
        }
    }
}
