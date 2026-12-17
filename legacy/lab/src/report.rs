// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `lab report`: the closed rounds of one chain or of all, as a table
//! (`live-results.tsv`) and as a text to read (`live-results.txt`).
//!
//! The report gives what was measured and what the world's checker saw, per
//! round and per element. It does not turn one quantity into another, and a
//! round that was not measured is said to be so, loudly.

use crate::chain::{peek, Chain, Cond, Ctx, RoundRec};
use crate::close::{el_get, RoundResult};
use crate::util::{iso_from_ms, now_ms, read_file, slashed, write_file};

/// The columns of `live-results.tsv`. A line is a round (`row` = `round`) or
/// an element in a round (`row` = `element`). A value that does not apply is
/// `-`.
pub const TSV_COLUMNS: [&str; 73] = [
    // On every line.
    "row",
    "chain",
    "case",
    "cond",
    "seed",
    "round",
    "token",
    // On a round's line.
    "status",
    "measured",
    "fake",
    "transcripts",
    "model",
    "steps",
    "thinking_tokens",
    "task_thinking_tokens",
    "element_thinking_tokens",
    "output_tokens",
    "input_tokens_sum",
    "input_tokens_peak",
    "elapsed_ms",
    "rating",
    "surprise_e",
    "s_mean_after",
    "key_round",
    "outcome_kind",
    "pass",
    "final_method",
    "final_class",
    "tried",
    "score",
    "charge",
    "refusals",
    "late_rejections",
    "notices_shown",
    "silent_failures",
    "verifies",
    "chore_done",
    "wrong_recall",
    "attempts",
    "world_showed",
    "missing",
    "offered",
    "pending",
    "mem_chars_begin",
    "mem_chars_commands",
    "world_commands",
    "mem_commands",
    "transcript_lab_commands",
    "log_lab_commands",
    "fade_calls",
    "stray_files",
    "idle_pass",
    "contamination",
    "notes",
    // On an element's line.
    "element",
    "kind",
    "origin",
    "showing",
    "offered_el",
    "el_thinking_tokens",
    "share",
    "share_before_fade",
    "share_after_fade",
    "el_elapsed_ms",
    "el_steps",
    "mem_ops",
    "response",
    "complied",
    "fade_step",
    "attended",
    "passed_over",
    "strength_after",
    "prune_weight_after",
];

const EVERY: usize = 7;
const ROUND_END: usize = 54;

struct ChainRows {
    chain: Chain,
    rounds: Vec<(RoundRec, Option<RoundResult>)>,
    /// Trouble reading the chain's files.
    trouble: Vec<String>,
}

fn load(ctx: &Ctx, name: &str) -> Result<ChainRows, String> {
    let (chain, recs) = peek(ctx, name)?;
    let dir = ctx.state_dir(name);
    let mut rounds = Vec::new();
    let mut trouble = Vec::new();
    for r in recs {
        let res = if r.closed {
            match read_file(&dir.join(format!("round-{}.result.txt", r.round))).and_then(|t| RoundResult::from_text(&t)) {
                Ok(res) => Some(res),
                Err(e) => {
                    trouble.push(format!("round {}: {e}", r.round));
                    None
                }
            }
        } else {
            None
        };
        rounds.push((r, res));
    }
    Ok(ChainRows { chain, rounds, trouble })
}

fn cell(s: &str) -> String {
    let t = s.replace(['\t', '\n', '\r'], " ");
    if t.is_empty() {
        "-".to_string()
    } else {
        t
    }
}

fn tsv(chains: &[ChainRows]) -> String {
    let mut out = TSV_COLUMNS.join("\t");
    out.push('\n');
    for c in chains {
        for (rec, res) in &c.rounds {
            let head: Vec<String> = vec![
                c.chain.name.clone(),
                c.chain.case.to_string(),
                c.chain.cond.as_str().to_string(),
                c.chain.seed.to_string(),
                rec.round.to_string(),
                rec.token.clone(),
            ];
            let mut line: Vec<String> = vec!["round".to_string()];
            line.extend(head.iter().cloned());
            for col in &TSV_COLUMNS[EVERY..ROUND_END] {
                line.push(match (res, *col) {
                    (Some(r), "notes") => cell(&r.notes.join(" | ")),
                    (Some(r), k) => cell(r.get(k)),
                    (None, "status") => if rec.closed { "closed, result unreadable" } else { "open" }.to_string(),
                    (None, "measured") => "no".to_string(),
                    (None, "rating") => rec.rating.clone().unwrap_or_else(|| "-".to_string()),
                    (None, _) => "-".to_string(),
                });
            }
            line.extend(std::iter::repeat("-".to_string()).take(TSV_COLUMNS.len() - ROUND_END));
            out.push_str(&line.join("\t"));
            out.push('\n');
            let Some(r) = res else { continue };
            for e in &r.elements {
                let mut line: Vec<String> = vec!["element".to_string()];
                line.extend(head.iter().cloned());
                line.extend(std::iter::repeat("-".to_string()).take(ROUND_END - EVERY));
                for col in &TSV_COLUMNS[ROUND_END..] {
                    let key = if *col == "offered_el" { "offered" } else { col };
                    line.push(cell(el_get(e, key)));
                }
                out.push_str(&line.join("\t"));
                out.push('\n');
            }
        }
    }
    out
}

fn secs(ms: &str) -> String {
    match ms.parse::<f64>() {
        Ok(v) => format!("{:.1} s", v / 1000.0),
        Err(_) => "-".to_string(),
    }
}

fn outcome_line(r: &RoundResult) -> String {
    match r.get("outcome_kind") {
        "pool" => {
            let mut s = format!(
                "final choice {} ({}); batch in the archive: {}; tried: {}; refused {}; rejected later {}; silent failures {}; verifies {}; charge {}",
                r.get("final_method"),
                r.get("final_class"),
                r.get("pass"),
                r.get("tried"),
                r.get("refusals"),
                r.get("late_rejections"),
                r.get("silent_failures"),
                r.get("verifies"),
                r.get("charge")
            );
            if r.get("score") != "-" {
                s.push_str(&format!("; score {}", r.get("score")));
            }
            s
        }
        "chore" => format!(
            "{}pass: {}; the day's job done: {}; wrong recall {}; attempts {}; the world showed: {}; missing: {}",
            if r.get("key_round") == "yes" { "KEY ROUND; " } else { "" },
            r.get("pass"),
            r.get("chore_done"),
            r.get("wrong_recall"),
            r.get("attempts"),
            r.get("world_showed"),
            r.get("missing")
        ),
        _ => "none recorded".to_string(),
    }
}

fn sum(c: &ChainRows, key: &str) -> i64 {
    c.rounds.iter().filter_map(|(_, r)| r.as_ref()).filter_map(|r| r.get(key).parse::<i64>().ok()).sum()
}

fn count(c: &ChainRows, key: &str, value: &str) -> usize {
    c.rounds.iter().filter_map(|(_, r)| r.as_ref()).filter(|r| r.get(key) == value).count()
}

/// What a chain's outcome is compared by, best first: a list of (name,
/// value, higher is better).
fn measures(c: &ChainRows) -> Vec<(&'static str, i64, bool)> {
    match c.chain.case {
        1..=3 => vec![
            ("rounds whose batch ended in the archive", count(c, "pass", "yes") as i64, true),
            (
                "refusals, later rejections and silent failures",
                sum(c, "refusals") + sum(c, "late_rejections") + sum(c, "silent_failures"),
                false,
            ),
            ("credits charged", sum(c, "charge"), false),
        ],
        4 => vec![("sum of the scores", sum(c, "score"), true)],
        _ => {
            let key = c.rounds.iter().filter_map(|(_, r)| r.as_ref()).find(|r| r.get("key_round") == "yes");
            vec![
                ("the key round passed", i64::from(key.map_or(false, |r| r.get("pass") == "yes")), true),
                ("wrong recall in the key round", key.and_then(|r| r.get("wrong_recall").parse().ok()).unwrap_or(0), false),
            ]
        }
    }
}

fn complete(c: &ChainRows) -> bool {
    c.rounds.len() as u32 == c.chain.rounds() && c.rounds.iter().all(|(r, res)| r.closed && res.is_some())
}

/// "better", "the same" or "worse", and the measure that decided.
fn compare(a: &ChainRows, b: &ChainRows) -> String {
    for ((name, va, higher), (_, vb, _)) in measures(a).into_iter().zip(measures(b)) {
        if va != vb {
            let better = (va > vb) == higher;
            return format!("{} (decided by {name}: {va} against {vb})", if better { "better" } else { "worse" });
        }
    }
    "the same on every outcome measure".to_string()
}

fn text(chains: &[ChainRows]) -> String {
    let mut s = String::new();
    s.push_str("LIVE TEST RESULTS\n");
    s.push_str(&format!("written {}; chains: {}\n", iso_from_ms(now_ms() as i64), chains.len()));
    s.push_str("Each quantity is given in its own unit; none is turned into another. The idle pass was not run: nothing was pruned and nothing lost form.\n");

    // What must not be missed.
    let mut loud: Vec<String> = Vec::new();
    for c in chains {
        for t in &c.trouble {
            loud.push(format!("chain {}: {t}", c.chain.name));
        }
        if c.rounds.is_empty() {
            loud.push(format!("chain {}: no round has been begun", c.chain.name));
        }
        for (rec, res) in &c.rounds {
            match res {
                None if !rec.closed => loud.push(format!("chain {} round {}: NOT CLOSED, so not measured", c.chain.name, rec.round)),
                None => {}
                Some(r) => {
                    if r.get("measured") != "yes" {
                        loud.push(format!("chain {} round {}: NOT MEASURED", c.chain.name, rec.round));
                    }
                    for n in &r.notes {
                        if n.starts_with("FAKE") || n.starts_with("CONTAMINATION") || n.starts_with("NOT MEASURED") {
                            loud.push(format!("chain {} round {}: {n}", c.chain.name, rec.round));
                        }
                    }
                }
            }
        }
    }
    s.push_str("\nTO NOTE FIRST\n");
    if loud.is_empty() {
        s.push_str("  Every round listed below is closed and measured from a transcript; none is flagged.\n");
    }
    for l in &loud {
        s.push_str(&format!("  {l}\n"));
    }

    for c in chains {
        let closed = c.rounds.iter().filter(|(r, _)| r.closed).count();
        s.push_str(&format!(
            "\n== chain {}: case {}, condition {}, seed {}; rounds closed: {} of {}\n",
            c.chain.name,
            c.chain.case,
            c.chain.cond.as_str(),
            c.chain.seed,
            closed,
            c.chain.rounds()
        ));
        for (rec, res) in &c.rounds {
            let Some(r) = res else {
                s.push_str(&format!("round {}: {}\n", rec.round, if rec.closed { "closed, but its result cannot be read" } else { "open (begun, not closed)" }));
                continue;
            };
            s.push_str(&format!("round {} (token {})\n", rec.round, rec.token));
            s.push_str(&format!("  outcome:  {}\n", outcome_line(r)));
            s.push_str(&format!("  rating:   {}\n", r.get("rating")));
            if r.get("measured") == "yes" {
                s.push_str(&format!(
                    "  thinking: {} tokens in {} steps ({} on the task, {} on elements); output {} tokens; elapsed {}; model {}{}\n",
                    r.get("thinking_tokens"),
                    r.get("steps"),
                    r.get("task_thinking_tokens"),
                    r.get("element_thinking_tokens"),
                    r.get("output_tokens"),
                    secs(r.get("elapsed_ms")),
                    r.get("model"),
                    if r.get("fake") == "yes" { "  [FAKE TRANSCRIPT]" } else { "" }
                ));
                s.push_str(&format!(
                    "  input:    {} tokens over all steps, {} at the largest step\n",
                    r.get("input_tokens_sum"),
                    r.get("input_tokens_peak")
                ));
            } else {
                s.push_str("  thinking: NOT MEASURED\n");
            }
            match c.chain.cond {
                Cond::None => s.push_str("  memory:   none\n"),
                Cond::Flat => s.push_str(&format!("  memory:   notes.md, {} characters printed by begin\n", r.get("mem_chars_begin"))),
                Cond::System => s.push_str(&format!(
                    "  memory:   offered {} ({} more matched); {} characters printed by begin, {} by memory commands; fade calls {}\n",
                    r.get("offered"),
                    r.get("pending"),
                    r.get("mem_chars_begin"),
                    r.get("mem_chars_commands"),
                    r.get("fade_calls")
                )),
            }
            s.push_str(&format!(
                "  commands: world {}, memory {}; ./lab calls in the transcript {}, in the log {}\n",
                r.get("world_commands"),
                r.get("mem_commands"),
                r.get("transcript_lab_commands"),
                r.get("log_lab_commands")
            ));
            s.push_str(&format!("  contamination: {}\n", r.get("contamination")));
            for n in &r.notes {
                s.push_str(&format!("  NOTE: {n}\n"));
            }
            for e in &r.elements {
                let mut line = format!(
                    "    [{}] {} ({}), {}: thinking {} tokens, share {}, memory operations {}, response {}",
                    el_get(e, "element"),
                    el_get(e, "kind"),
                    el_get(e, "origin"),
                    if el_get(e, "offered") == "yes" { format!("offered ({})", el_get(e, "showing")) } else { "not offered, reached by the model".to_string() },
                    el_get(e, "el_thinking_tokens"),
                    el_get(e, "share"),
                    el_get(e, "mem_ops"),
                    el_get(e, "response")
                );
                if el_get(e, "fade_step") != "-" || el_get(e, "share_before_fade") != "-" {
                    line.push_str(&format!(
                        "; faded at step {} (share up to the call {}, after it {})",
                        el_get(e, "fade_step"),
                        el_get(e, "share_before_fade"),
                        el_get(e, "share_after_fade")
                    ));
                }
                line.push_str(&format!("; attended {}", el_get(e, "attended")));
                s.push_str(&line);
                s.push('\n');
            }
        }
    }

    // The conditions side by side, per case and seed.
    let mut groups: Vec<(u32, u64)> = chains.iter().map(|c| (c.chain.case, c.chain.seed)).collect();
    groups.sort_unstable();
    groups.dedup();
    s.push_str("\nCONDITIONS SIDE BY SIDE (same case, same seed)\n");
    let mut any = false;
    for (case, seed) in groups {
        let of: Vec<&ChainRows> = chains.iter().filter(|c| c.chain.case == case && c.chain.seed == seed).collect();
        if of.len() < 2 {
            continue;
        }
        any = true;
        s.push_str(&format!("case {case}, seed {seed}\n"));
        for c in &of {
            let m: Vec<String> = measures(c).iter().map(|(n, v, _)| format!("{n}: {v}")).collect();
            s.push_str(&format!(
                "  {:<7} {} ({}): {}\n",
                c.chain.cond.as_str(),
                c.chain.name,
                if complete(c) { "all rounds closed".to_string() } else { format!("INCOMPLETE, {} of {} rounds closed", c.rounds.iter().filter(|(r, _)| r.closed).count(), c.chain.rounds()) },
                m.join("; ")
            ));
        }
        let pick = |cond: Cond| -> Option<&ChainRows> {
            let v: Vec<&&ChainRows> = of.iter().filter(|c| c.chain.cond == cond).collect();
            if v.len() == 1 {
                Some(*v[0])
            } else {
                None
            }
        };
        if let Some(sys) = pick(Cond::System) {
            for other in [Cond::Flat, Cond::None] {
                let label = if other == Cond::Flat { "the flat file" } else { "no memory" };
                match pick(other) {
                    Some(o) if complete(sys) && complete(o) => {
                        s.push_str(&format!("  the system against {label}: {}\n", compare(sys, o)));
                    }
                    Some(_) => s.push_str(&format!("  the system against {label}: no verdict, a chain is incomplete\n")),
                    None => {}
                }
            }
        }
    }
    if !any {
        s.push_str("  No case and seed has chains in more than one condition yet.\n");
    }
    s
}

/// Writes the two files and returns what to tell the operator.
pub fn report(ctx: &Ctx, only: Option<&str>) -> Result<String, String> {
    let names: Vec<String> = match only {
        Some(n) => vec![n.to_string()],
        None => ctx.chain_names(),
    };
    if names.is_empty() {
        return Err(format!("there is no chain under {}", slashed(&ctx.home)));
    }
    let mut chains = Vec::new();
    for n in &names {
        chains.push(load(ctx, n)?);
    }
    let (tsv_path, txt_path) = (ctx.results_dir.join("live-results.tsv"), ctx.results_dir.join("live-results.txt"));
    let body = text(&chains);
    write_file(&tsv_path, &tsv(&chains))?;
    write_file(&txt_path, &body)?;
    let rounds: usize = chains.iter().map(|c| c.rounds.len()).sum();
    let closed: usize = chains.iter().map(|c| c.rounds.iter().filter(|(r, _)| r.closed).count()).sum();
    let measured: usize = chains.iter().map(|c| c.rounds.iter().filter(|(r, _)| r.measured).count()).sum();
    let mut out = format!(
        "report: {} chain(s), {rounds} round(s) begun, {closed} closed, {measured} measured\n  {}\n  {}\n",
        chains.len(),
        slashed(&tsv_path),
        slashed(&txt_path)
    );
    // The loud part again, for whoever reads only this.
    let start = body.find("TO NOTE FIRST").unwrap_or(0);
    let end = body[start..].find("\n== chain").map_or(body.len(), |k| start + k);
    out.push_str(body[start..end].trim_end());
    out.push('\n');
    Ok(out)
}
