// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

// Shared helpers; identical copy in spike_turso and spike_sqlite.
#![allow(dead_code)]
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Rng(pub u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// uniform in [-1, 1)
    pub fn f32(&mut self) -> f32 {
        ((self.next() >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

pub const N_ELEMENTS: i64 = 200;
pub const NODES_PER: i64 = 5;
pub const N_NODES: i64 = 40;
pub fn node_of(e: i64, k: i64) -> i64 {
    (e * 7 + k * 13) % N_NODES
}

pub const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS elements(id INTEGER PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, state INTEGER NOT NULL DEFAULT 0, strength REAL NOT NULL DEFAULT 0, created INTEGER NOT NULL, meaning BLOB)",
    "CREATE TABLE IF NOT EXISTS weights(element INTEGER NOT NULL, node INTEGER NOT NULL, weight REAL NOT NULL, avg REAL NOT NULL, n INTEGER NOT NULL, PRIMARY KEY(element, node))",
    "CREATE INDEX IF NOT EXISTS weights_node ON weights(node)",
    "CREATE TABLE IF NOT EXISTS chunks(id INTEGER PRIMARY KEY, doc TEXT NOT NULL, seq INTEGER NOT NULL, text TEXT NOT NULL, meaning BLOB)",
    "CREATE TABLE IF NOT EXISTS occasions(id INTEGER PRIMARY KEY, worker INTEGER NOT NULL, seq INTEGER NOT NULL, ts INTEGER NOT NULL, note TEXT)",
];

/// (median, p99, max) of a list of microsecond samples
pub fn stats(v: &mut Vec<u64>) -> (u64, u64, u64) {
    if v.is_empty() {
        return (0, 0, 0);
    }
    v.sort_unstable();
    let n = v.len();
    (v[n / 2], v[((n * 99) / 100).min(n - 1)], v[n - 1])
}

const CONS: &[u8] = b"bcdfghjklmnprstvwz";
const VOW: &[u8] = b"aeiou";
pub fn make_word(mut i: u64) -> String {
    let mut s = String::new();
    for _ in 0..3 {
        let d = (i % 90) as usize;
        i /= 90;
        s.push(CONS[d / 5] as char);
        s.push(VOW[d % 5] as char);
    }
    s
}
pub const VOCAB: u64 = 3000;
/// deterministic short text for document id
pub fn make_text(id: u64) -> String {
    let mut r = Rng::new(id ^ 0xABCDEF);
    let n = 8 + r.below(9);
    let mut s = String::new();
    for k in 0..n {
        let u = r.unit();
        let w = ((VOCAB as f64) * u * u * u) as u64;
        if k > 0 {
            s.push(' ');
        }
        s.push_str(&make_word(w.min(VOCAB - 1)));
    }
    s
}

pub const DIM: usize = 256;
pub const N_CENTERS: u64 = 200;
/// deterministic clustered vector for id (not normalised)
pub fn make_vec(id: u64) -> Vec<f32> {
    let c = id % N_CENTERS;
    let mut rc = Rng::new(1_000_000_007 + c);
    let mut r = Rng::new(id.wrapping_mul(31) + 17);
    (0..DIM).map(|_| rc.f32() + 0.6 * r.f32()).collect()
}
pub fn vec_to_blob(v: &[f32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(v.len() * 4);
    for x in v {
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}
pub fn cos_dist_blob(q: &[f32], qn: f32, blob: &[u8]) -> f32 {
    let mut dot = 0f32;
    let mut nb = 0f32;
    for (i, ch) in blob.chunks_exact(4).enumerate() {
        let x = f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
        dot += x * q[i];
        nb += x * x;
    }
    1.0 - dot / (qn * nb.sqrt())
}
pub fn norm(q: &[f32]) -> f32 {
    q.iter().map(|x| x * x).sum::<f32>().sqrt()
}
/// keep the k smallest (dist, id)
pub fn push_top(top: &mut Vec<(f32, i64)>, k: usize, d: f32, id: i64) {
    if top.len() < k {
        top.push((d, id));
        top.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    } else if d < top[k - 1].0 {
        top[k - 1] = (d, id);
        top.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    }
}

/// Per-worker result file writer
pub struct WorkerOut {
    pub lat_us: Vec<u64>,
    pub read_us: Vec<u64>,
    pub committed: Vec<i64>,
    pub retries: u64,
    pub busy: u64,
    pub conflict: u64,
    pub errors: u64,
    pub err_msgs: Vec<String>,
}
impl WorkerOut {
    pub fn new() -> Self {
        WorkerOut { lat_us: vec![], read_us: vec![], committed: vec![], retries: 0, busy: 0, conflict: 0, errors: 0, err_msgs: vec![] }
    }
    pub fn note_err(&mut self, m: String) {
        if self.err_msgs.len() < 5 && !self.err_msgs.contains(&m) {
            self.err_msgs.push(m);
        }
    }
    pub fn write(&self, path: &str, worker: i64, elapsed_ms: u64) {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        writeln!(f, "S {} {} {} {} {} {} {}", worker, self.committed.len(), self.errors, self.retries, self.busy, self.conflict, elapsed_ms).unwrap();
        for l in &self.lat_us {
            writeln!(f, "L {}", l).unwrap();
        }
        for l in &self.read_us {
            writeln!(f, "R {}", l).unwrap();
        }
        for c in &self.committed {
            writeln!(f, "C {} {}", worker, c).unwrap();
        }
        for m in &self.err_msgs {
            writeln!(f, "E {}", m.replace('\n', " ")).unwrap();
        }
    }
}

/// read all "C worker seq" lines from result files
pub fn read_committed(files: &[String]) -> std::collections::HashSet<(i64, i64)> {
    let mut set = std::collections::HashSet::new();
    for p in files {
        let s = std::fs::read_to_string(p).unwrap_or_default();
        for line in s.lines() {
            let mut it = line.split_whitespace();
            if it.next() == Some("C") {
                let w: i64 = it.next().unwrap().parse().unwrap();
                let q: i64 = it.next().unwrap().parse().unwrap();
                set.insert((w, q));
            }
        }
    }
    set
}

pub fn wait_until(start_at_ms: u64) {
    let now = now_ms();
    if start_at_ms > now {
        std::thread::sleep(std::time::Duration::from_millis(start_at_ms - now));
    }
}
