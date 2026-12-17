// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A small deterministic generator (SplitMix64) for the starting weights and
//! the round tokens. Nothing here is random in the sense of the clock: the
//! same seed gives the same draws.

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    /// A value in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A hash of some bytes and numbers, for the round tokens.
pub fn hash(bytes: &[u8], nums: &[u64]) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    for &n in nums {
        h = mix(h ^ mix(n));
    }
    mix(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_draws() {
        let (mut a, mut b, mut c) = (Rng::new(7), Rng::new(7), Rng::new(8));
        let xa: Vec<u64> = (0..5).map(|_| a.next()).collect();
        let xb: Vec<u64> = (0..5).map(|_| b.next()).collect();
        let xc: Vec<u64> = (0..5).map(|_| c.next()).collect();
        assert_eq!(xa, xb);
        assert_ne!(xa, xc);
        for _ in 0..1000 {
            let u = a.unit();
            assert!((0.0..1.0).contains(&u));
        }
    }

    #[test]
    fn hash_depends_on_every_part() {
        let h = hash(b"chain", &[1, 2]);
        assert_ne!(h, hash(b"chain", &[1, 3]));
        assert_ne!(h, hash(b"chain", &[2, 1]));
        assert_ne!(h, hash(b"chaim", &[1, 2]));
        assert_eq!(h, hash(b"chain", &[1, 2]));
    }
}
