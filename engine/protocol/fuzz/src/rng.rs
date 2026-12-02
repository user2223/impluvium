// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: 0BSD

//! A small deterministic generator (SplitMix64). Its stream depends only on
//! the seed, never on the platform, so a recorded seed reproduces a run.

#[derive(Clone, Debug)]
pub struct Rng(u64);

fn mix(a: u64, b: u64) -> u64 {
    Rng::new(a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15)).next_u64()
}

/// A stable 64-bit identifier for a name (FNV-1a), used to separate streams.
pub fn name_id(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The independent stream of one execution of one stream name.
    pub fn for_execution(seed: u64, stream: u64, iteration: u64) -> Self {
        Self::new(mix(mix(seed, stream), iteration))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value below `bound`, or zero for an empty range.
    pub fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }

    /// True once in `one_in` calls on average.
    pub fn chance(&mut self, one_in: u64) -> bool {
        one_in <= 1 || self.next_u64().is_multiple_of(one_in)
    }

    pub fn byte(&mut self) -> u8 {
        self.next_u64() as u8
    }

    /// Any element of a non-empty slice.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_matches_the_published_stream() {
        let mut rng = Rng::new(0);
        assert_eq!(rng.next_u64(), 0xe220_a839_7b1d_cdaf);
        assert_eq!(rng.next_u64(), 0x6e78_9e6a_a1b9_65f4);
    }

    #[test]
    fn executions_are_independent_and_repeatable() {
        let first = Rng::for_execution(7, name_id("a"), 3).next_u64();
        assert_eq!(first, Rng::for_execution(7, name_id("a"), 3).next_u64());
        assert_ne!(first, Rng::for_execution(7, name_id("a"), 4).next_u64());
        assert_ne!(first, Rng::for_execution(7, name_id("b"), 3).next_u64());
        assert_ne!(first, Rng::for_execution(8, name_id("a"), 3).next_u64());
    }

    #[test]
    fn bounds_hold() {
        let mut rng = Rng::new(1);
        assert_eq!(rng.below(0), 0);
        assert!((0..1000).all(|_| rng.below(5) < 5));
        assert!(rng.chance(1));
    }
}
