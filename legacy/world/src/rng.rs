// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Deterministic hashing. Every value a world shows is a pure function of
//! (seed, case, round, a tag, an index); nothing is drawn from a running stream,
//! so a world can be rebuilt at any round without replaying earlier ones.

pub(crate) const T_BATCH: u64 = 1;
pub(crate) const T_RECORDS: u64 = 2;
pub(crate) const T_RECEIPT: u64 = 3;
pub(crate) const T_START: u64 = 4;
pub(crate) const T_TASK: u64 = 5;
pub(crate) const T_FACT: u64 = 6;
pub(crate) const T_STAFF: u64 = 7;
pub(crate) const T_DAY: u64 = 8;

/// The splitmix64 finaliser.
pub(crate) fn mix(z: u64) -> u64 {
    let mut z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Hash of a seed and a list of small integers.
pub(crate) fn h(seed: u64, parts: &[u64]) -> u64 {
    let mut v = mix(seed);
    for &p in parts {
        v = mix(v ^ mix(p.wrapping_add(0x51_7C_C1_B7_27_22_0A_95)));
    }
    v
}

/// Fisher-Yates shuffle keyed by (seed, parts).
pub(crate) fn shuffle<T>(v: &mut [T], seed: u64, parts: &[u64]) {
    let mut key: Vec<u64> = parts.to_vec();
    key.push(0);
    let last = key.len() - 1;
    let n = v.len();
    for i in (1..n).rev() {
        key[last] = i as u64;
        let j = (h(seed, &key) % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}
