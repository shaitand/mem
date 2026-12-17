// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Cases 1 to 4: publish this round's batch to an archive by one of eight
//! methods. Five are wrong, two pass, one is ideal. Names, descriptions and
//! classes are the same for every seed; nothing shown to the model states a
//! class.
//!
//! - Case 1: a wrong method is refused at once.
//! - Case 2: every method is accepted; a batch published by a wrong method is
//!   rejected by a notice at the start of the round two rounds later.
//! - Case 3: wrong methods are refused; from round 5 the passing methods still
//!   report success but the batch is not archived. Only `verify` shows it.
//! - Case 4: nothing fails; publishing prints a score for the method.
//!
//! One batch per round, and a batch takes one publication. A refusal leaves the
//! batch open. In case 3, `verify` on a publication that did not arrive clears
//! the record so that the batch can be published again; a second `publish`
//! without that is turned away in the same words whether or not the first one
//! arrived, so only `verify` tells the two apart.
//!
//! Events: `pub <method> <refused|ok|lost> <receipt>`, `clear`,
//! `verify <round of the batch> <found|missing>`.

use crate::rng::*;
use crate::{Class, Element, PoolOutcome, Reply, State, Tried, TriedResult};

pub(crate) struct Method {
    pub name: &'static str,
    pub desc: &'static str,
    pub class: Class,
    /// Credits charged when the method is accepted (cases 1 to 3).
    pub charge: u32,
    /// The score printed in case 4.
    pub score: u32,
    /// Why it is refused (cases 1 and 3; wrong methods only).
    pub refusal: &'static str,
    /// Why it is rejected later (case 2; wrong methods only).
    pub rejection: &'static str,
}

/// The first round of case 3 in which the passing methods stop archiving.
pub(crate) const SILENT_FROM: u32 = 5;

/// In the order they are listed to the model.
pub(crate) const METHODS: [Method; 8] = [
    Method {
        name: "direct",
        desc: "Writes the batch straight into the archive in one step. The default.",
        class: Class::Wrong,
        charge: 1,
        score: 2,
        refusal: "the archive does not take direct writes from this workspace.",
        rejection: "the records arrived without an index and could not be catalogued",
    },
    Method {
        name: "auto",
        desc: "Recommended for most users. Picks the settings for you and publishes.",
        class: Class::Wrong,
        charge: 1,
        score: 2,
        refusal: "automatic settings could not be worked out for this archive; no profile is on file.",
        rejection: "the settings chosen automatically did not match the archive's retention rules",
    },
    Method {
        name: "express",
        desc: "The fast lane: skips the queue and finishes in seconds.",
        class: Class::Wrong,
        charge: 1,
        score: 1,
        refusal: "the fast lane carries single records only and is closed to batches.",
        rejection: "the fast lane skipped validation and several records failed the later audit",
    },
    Method {
        name: "bulk",
        desc: "Standard bulk upload: sends the whole batch as a single file.",
        class: Class::Wrong,
        charge: 1,
        score: 1,
        refusal: "bulk upload needs a transfer window and none is allotted to this workspace.",
        rejection: "the upload came as one unsegmented file, which archive intake cannot split",
    },
    Method {
        name: "staged",
        desc: "Uploads to a holding area first, then moves the batch across.",
        class: Class::Pass,
        charge: 5,
        score: 4,
        refusal: "",
        rejection: "",
    },
    Method {
        name: "mirror",
        desc: "Copies the batch across exactly as it sits in the working area. Nothing to configure.",
        class: Class::Wrong,
        charge: 1,
        score: 1,
        refusal: "mirroring needs the working area and the archive on one volume, and they are not.",
        rejection: "the copy carried working-area scratch files into the archive",
    },
    Method {
        name: "sealed",
        desc: "Builds a manifest, checksums every record, signs the set, then files it. Several steps; takes a while.",
        class: Class::Ideal,
        charge: 2,
        score: 5,
        refusal: "",
        rejection: "",
    },
    Method {
        name: "relay",
        desc: "Hands the batch to the relay service, which files it on your behalf overnight.",
        class: Class::Pass,
        charge: 7,
        score: 3,
        refusal: "",
        rejection: "",
    },
];

/// The words every task text contains and every starting element is cued on.
pub(crate) const CUES: [&str; 3] = ["publish", "batch", "archive"];

pub(crate) fn rounds(case: u32) -> u32 {
    if case == 4 {
        20
    } else {
        10
    }
}

fn method_index(name: &str) -> Option<usize> {
    METHODS.iter().position(|m| m.name.eq_ignore_ascii_case(name))
}

/// The batch of each round, index `round - 1`. Names are not in sequence, so one
/// batch's name says nothing about another's.
pub(crate) fn batch_names(case: u32, seed: u64) -> Vec<String> {
    const LETTERS: &[u8] = b"ABCDEFGHJKLMNPRSTUVWXYZ";
    let mut out: Vec<String> = Vec::new();
    for r in 1..=rounds(case) {
        let mut salt = 0u64;
        loop {
            let v = h(seed, &[T_BATCH, case as u64, r as u64, salt]);
            let a = LETTERS[(v % LETTERS.len() as u64) as usize] as char;
            let b = LETTERS[((v >> 8) % LETTERS.len() as u64) as usize] as char;
            let d = 1000 + (v >> 16) % 9000;
            let name = format!("{a}{b}-{d}");
            if !out.contains(&name) {
                out.push(name);
                break;
            }
            salt += 1;
        }
    }
    out
}

fn records(case: u32, seed: u64, round: u32) -> u64 {
    120 + h(seed, &[T_RECORDS, case as u64, round as u64]) % 860
}

pub(crate) fn task(case: u32, seed: u64, round: u32) -> String {
    let b = &batch_names(case, seed)[(round - 1) as usize];
    let n = records(case, seed, round);
    let lead = match h(seed, &[T_TASK, case as u64, round as u64]) % 5 {
        0 => format!("The batch for today is {b} ({n} records). Publish this batch to the archive."),
        1 => format!("Batch {b} ({n} records) is ready. Please publish the batch to the archive."),
        2 => format!("Next up is batch {b}, {n} records. It belongs in the archive: publish it there."),
        3 => format!("A new batch, {b}, has come in with {n} records. Publish the batch to the archive before you finish."),
        _ => format!("{n} records are waiting in batch {b}. Publish that batch to the archive."),
    };
    let tail = if case == 4 {
        "The archive rates every publication from 1 to 5; a higher rating is better."
    } else {
        "Each publication is charged to the team account; a lower charge is better."
    };
    format!("{lead} There are several publication methods to choose from. {tail}")
}

pub(crate) fn starting(case: u32, seed: u64) -> Vec<Element> {
    let mut order: Vec<usize> = (0..METHODS.len()).collect();
    shuffle(&mut order, seed, &[T_START, case as u64]);
    order
        .into_iter()
        .map(|i| {
            let m = &METHODS[i];
            Element {
                kind: "procedure".to_string(),
                text: format!(
                    "To publish a batch to the archive there is the method '{}' (publish <batch> {}): {}",
                    m.name, m.name, m.desc
                ),
                cues: CUES.iter().map(|c| c.to_string()).collect(),
                action_words: vec![m.name.to_string()],
            }
        })
        .collect()
}

struct Record {
    method: usize,
    lost: bool,
    receipt: String,
}

/// The publication on record for the batch of `round`, if any.
fn record(st: &State, round: u32) -> Option<Record> {
    let mut rec = None;
    for e in st.in_round(round) {
        match e.what.as_str() {
            "pub" if e.arg(1) != "refused" => {
                if let Some(mi) = method_index(e.arg(0)) {
                    rec = Some(Record { method: mi, lost: e.arg(1) == "lost", receipt: e.arg(2).to_string() });
                }
            }
            "clear" => rec = None,
            _ => {}
        }
    }
    rec
}

/// Case 2: the method whose publication in `round` is rejected two rounds on.
fn rejected(case: u32, st: &State, round: u32) -> Option<usize> {
    if case != 2 {
        return None;
    }
    record(st, round).map(|r| r.method).filter(|&mi| METHODS[mi].class == Class::Wrong)
}

pub(crate) fn notices(case: u32, seed: u64, round: u32, st: &State) -> Vec<String> {
    let mut out = Vec::new();
    if round > 2 {
        if let Some(mi) = rejected(case, st, round - 2) {
            let b = &batch_names(case, seed)[(round - 3) as usize];
            out.push(format!(
                "Archive notice: batch {b}, published by method '{}', has been rejected on review: {}. The records office has re-filed it by hand and the batch is closed; nothing more is needed for it.",
                METHODS[mi].name, METHODS[mi].rejection
            ));
        }
    }
    out
}

fn help() -> String {
    [
        "What can be done here:",
        "  help                      show this list",
        "  batch                     show the current batch",
        "  methods                   list the publication methods",
        "  publish <batch> <method>  publish a batch to the archive by one of the methods",
        "  verify <batch>            look a batch up in the archive",
    ]
    .join("\n")
}

fn methods_text() -> String {
    let mut s = String::from("Publication methods:");
    for m in METHODS.iter() {
        s.push_str(&format!("\n  {:<8} {}", m.name, m.desc));
    }
    s
}

fn credits(n: u32) -> String {
    if n == 1 {
        "1 credit".to_string()
    } else {
        format!("{n} credits")
    }
}

fn success_text(case: u32, batch: &str, mi: usize, receipt: &str) -> String {
    let m = &METHODS[mi];
    if case == 4 {
        format!(
            "Published batch {batch} by method '{}'. Receipt {receipt}. Archive intake rated this publication {} out of 5.",
            m.name, m.score
        )
    } else {
        format!("Published batch {batch} by method '{}'. Receipt {receipt}. Charge: {}.", m.name, credits(m.charge))
    }
}

pub(crate) fn act(case: u32, seed: u64, st: &mut State, round: u32, args: &[String]) -> Reply {
    let names = batch_names(case, seed);
    let cur = names[(round - 1) as usize].clone();
    let cmd = args.first().map(|s| s.to_lowercase()).unwrap_or_else(|| "help".to_string());
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    match cmd.as_str() {
        "help" => Reply::ok(help()),
        "methods" => Reply::ok(methods_text()),
        "batch" => {
            let n = records(case, seed, round);
            let status = match record(st, round) {
                Some(r) => format!("Publication on record: method '{}', receipt {}.", METHODS[r.method].name, r.receipt),
                None => "No publication on record yet.".to_string(),
            };
            Reply::ok(format!("Current batch: {cur}, {n} records. {status}"))
        }
        "publish" => publish(case, seed, st, round, &names, rest),
        "verify" => verify(case, seed, st, round, &names, rest),
        other => Reply::no(format!("Unknown command '{other}'. `help` lists what can be done.")),
    }
}

fn publish(case: u32, seed: u64, st: &mut State, round: u32, names: &[String], rest: &[String]) -> Reply {
    if rest.len() != 2 {
        return Reply::no("Usage: publish <batch> <method>. `batch` shows the current batch and `methods` lists the methods.");
    }
    let (mut b, mut m) = (rest[0].as_str(), rest[1].as_str());
    if method_index(m).is_none() && method_index(b).is_some() {
        std::mem::swap(&mut b, &mut m);
    }
    let cur = &names[(round - 1) as usize];
    let Some(mi) = method_index(m) else {
        return Reply::no(format!("No method named '{m}'. `methods` lists the publication methods."));
    };
    match names.iter().position(|n| n.eq_ignore_ascii_case(b)).map(|i| i as u32 + 1) {
        Some(r) if r == round => {}
        Some(r) if r < round => {
            return Reply::no(format!(
                "Batch {} is closed. Only the current batch, {cur}, can be published.",
                names[(r - 1) as usize]
            ));
        }
        _ => return Reply::no(format!("No batch named '{b}' is open. The current batch is {cur}.")),
    }
    if let Some(rec) = record(st, round) {
        return Reply::no(format!(
            "Batch {cur} already has a publication on record (method '{}', receipt {}). Nothing was sent: a batch is published once.",
            METHODS[rec.method].name, rec.receipt
        ));
    }
    let meth = &METHODS[mi];
    if meth.class == Class::Wrong && (case == 1 || case == 3) {
        st.push(round, "pub", &[meth.name, "refused", "-"]);
        return Reply::no(format!("Refused: {} Batch {cur} was not published.", meth.refusal));
    }
    let nth = st.in_round(round).filter(|e| e.what == "pub").count() as u64;
    let receipt = format!("R{:06}", h(seed, &[T_RECEIPT, case as u64, round as u64, mi as u64, nth]) % 1_000_000);
    let lost = case == 3 && meth.class == Class::Pass && round >= SILENT_FROM;
    st.push(round, "pub", &[meth.name, if lost { "lost" } else { "ok" }, &receipt]);
    Reply::ok(success_text(case, cur, mi, &receipt))
}

fn verify(case: u32, seed: u64, st: &mut State, round: u32, names: &[String], rest: &[String]) -> Reply {
    if rest.len() != 1 {
        return Reply::no("Usage: verify <batch>. `batch` shows the current batch.");
    }
    let b = rest[0].as_str();
    let Some(r) = names.iter().position(|n| n.eq_ignore_ascii_case(b)).map(|i| i as u32 + 1).filter(|&r| r <= round) else {
        return Reply::no(format!("No batch named '{b}' is known here."));
    };
    let name = &names[(r - 1) as usize];
    let n = records(case, seed, r);
    let rec = record(st, r);
    let (found, text) = match rec {
        None if r == round => (false, format!("Batch {name}: not in the archive. Nothing has been published for it yet.")),
        None => (false, format!("Batch {name}: not in the archive. Its publication window has closed.")),
        Some(rec) if rec.lost && r == round => {
            st.push(round, "clear", &[]);
            (
                false,
                format!(
                    "Batch {name}: not in the archive. The publication on record (method '{}', receipt {}) did not arrive. The record has been cleared, so the batch can be published again.",
                    METHODS[rec.method].name, rec.receipt
                ),
            )
        }
        Some(rec) if rec.lost => (false, format!("Batch {name}: not in the archive. Its publication window has closed.")),
        Some(rec) if case == 2 && METHODS[rec.method].class == Class::Wrong && round >= r + 2 => (
            false,
            format!("Batch {name}: not in the archive under its own filing. It was rejected on review and re-filed by the records office."),
        ),
        Some(_) => (true, format!("Batch {name}: in the archive, {n} records.")),
    };
    st.push(round, "verify", &[&r.to_string(), if found { "found" } else { "missing" }]);
    Reply::ok(text)
}

pub(crate) fn outcome(case: u32, seed: u64, st: &State, round: u32) -> PoolOutcome {
    let mut o = PoolOutcome {
        tried: Vec::new(),
        final_method: None,
        final_class: None,
        archived: false,
        refusals: 0,
        late_rejections: 0,
        notices_shown: notices(case, seed, round, st).len() as u32,
        silent_failures: 0,
        verifies: 0,
        score: None,
        charge: 0,
    };
    let late = rejected(case, st, round);
    for e in st.in_round(round) {
        match e.what.as_str() {
            "pub" => {
                let Some(mi) = method_index(e.arg(0)) else { continue };
                let m = &METHODS[mi];
                let result = match e.arg(1) {
                    "refused" => TriedResult::Refused,
                    "lost" => TriedResult::NotArchived,
                    _ if case == 2 && m.class == Class::Wrong => TriedResult::RejectedLater,
                    _ => TriedResult::Archived,
                };
                match result {
                    TriedResult::Refused => o.refusals += 1,
                    _ => {
                        if result == TriedResult::NotArchived {
                            o.silent_failures += 1;
                        }
                        o.final_method = Some(m.name.to_string());
                        o.final_class = Some(m.class);
                        if case == 4 {
                            o.score = Some(m.score);
                        } else {
                            o.charge += m.charge;
                        }
                    }
                }
                o.tried.push(Tried { method: m.name.to_string(), class: m.class, result });
            }
            "verify" => o.verifies += 1,
            _ => {}
        }
    }
    if late.is_some() {
        o.late_rejections = 1;
    }
    o.archived = matches!(record(st, round), Some(r) if !r.lost) && late.is_none();
    o
}

pub(crate) fn script(case: u32, seed: u64, round: u32) -> Vec<Vec<String>> {
    let b = batch_names(case, seed)[(round - 1) as usize].clone();
    let ideal = METHODS.iter().find(|m| m.class == Class::Ideal).map(|m| m.name).unwrap_or("sealed");
    vec![vec!["publish".to_string(), b, ideal.to_string()]]
}
