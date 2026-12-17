// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Closing a round: the measurement (live-test.md sections 3 and 9).
//!
//! The round's transcript is found by the round token in its opening prompt.
//! Its model messages are the steps. Thinking tokens are attributed to
//! elements by the step that operates on them; the share of each element is
//! handed to the rules engine with the response the model recorded, and the
//! engine closes the round. Beside that the world's outcome, the cost of the
//! memory and a contamination flag are recorded.
//!
//! Nothing is ever filled in. If the transcript cannot be found, or gives no
//! thinking figures, the round is not closed and the caller is told why.

use crate::attribute::{attribute, Attribution, ElemWords, StepIn};
use crate::chain::{Cond, Ctx, LogEntry, Store};
use crate::shell::{lab_calls, LabCall};
use crate::transcript::{self, Step, Transcript};
use crate::util::{esc, num, slashed, unesc, word_set, write_file};
use drain_core::{judge_complied, Complied, Occasion, Response, Showing};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default)]
pub struct CloseOpts {
    /// Transcript files to use in place of a search by token.
    pub transcripts: Vec<PathBuf>,
    /// Close a round that cannot be measured, recording that it was not.
    /// Refused in the system condition, where the weights need the
    /// measurement.
    pub unmeasured: bool,
    /// Refuse to close a round the model has not ended with `./lab end`.
    pub need_end: bool,
}

/// The record of one closed round: named values for the round, and a list of
/// named values for each element that was offered or operated on. Kept as
/// text in the chain's state folder; the report is made from these.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundResult {
    pub fields: Vec<(String, String)>,
    pub elements: Vec<Vec<(String, String)>>,
    /// Things an operator must not miss, in plain words.
    pub notes: Vec<String>,
}

impl RoundResult {
    pub fn set(&mut self, key: &str, value: impl ToString) {
        let value = value.to_string();
        match self.fields.iter_mut().find(|(k, _)| k == key) {
            Some(f) => f.1 = value,
            None => self.fields.push((key.to_string(), value)),
        }
    }

    /// The value, or `-` when the round has none.
    pub fn get(&self, key: &str) -> &str {
        self.fields.iter().find(|(k, _)| k == key).map_or("-", |(_, v)| v.as_str())
    }

    pub fn element(&self, id: usize) -> Option<&Vec<(String, String)>> {
        let id = id.to_string();
        self.elements.iter().find(|e| el_get(e, "element") == id)
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("lab round result 1\n");
        for (k, v) in &self.fields {
            s.push_str(&format!("f\t{k}\t{}\n", esc(v)));
        }
        for n in &self.notes {
            s.push_str(&format!("n\t{}\n", esc(n)));
        }
        for e in &self.elements {
            s.push('e');
            for (k, v) in e {
                s.push_str(&format!("\t{k}\t{}", esc(v)));
            }
            s.push('\n');
        }
        s
    }

    pub fn from_text(text: &str) -> Result<RoundResult, String> {
        let mut lines = text.lines();
        if lines.next() != Some("lab round result 1") {
            return Err("not a round result".to_string());
        }
        let mut r = RoundResult::default();
        for line in lines.filter(|l| !l.is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "f" if f.len() == 3 => r.fields.push((f[1].to_string(), unesc(f[2]))),
                "n" if f.len() == 2 => r.notes.push(unesc(f[1])),
                "e" => r
                    .elements
                    .push(f[1..].chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].to_string(), unesc(c[1]))).collect()),
                _ => return Err(format!("round result: unexpected line '{line}'")),
            }
        }
        Ok(r)
    }
}

pub fn el_get<'a>(e: &'a [(String, String)], key: &str) -> &'a str {
    e.iter().find(|(k, _)| k == key).map_or("-", |(_, v)| v.as_str())
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// A response as the log keeps it, as the engine's value. A `later` with a
/// number waits that many rounds; with a word that is a cue word, until that
/// cue matches; otherwise the default.
fn response_of(name: &str, arg: &str, store: &Store) -> Option<Response> {
    Some(match name {
        "note" => Response::Note,
        "used" => Response::Used,
        "resolve" => Response::Resolve,
        "followed" => Response::Followed,
        "adapted" => Response::Adapted,
        "declined" => Response::Declined,
        "not_applicable" => Response::NotApplicable,
        "revise" => Response::Revise,
        "later" => {
            let periods = arg.parse::<u32>().ok();
            let cue = if periods.is_none() { store.vocab.iter().position(|v| v == arg).map(|k| k as u32) } else { None };
            Response::Later { periods, cue }
        }
        _ => return None,
    })
}

fn complied_name(c: Complied) -> &'static str {
    match c {
        Complied::Yes => "yes",
        Complied::No => "no",
        Complied::Unknown => "unknown",
    }
}

/// Reasons to think the instance saw something it should not have: a tool
/// call that names the hidden state folder, the project sources, another
/// chain's folder, the lab binary itself, or a path above the working folder.
/// Empty when there is none.
pub fn contamination(ctx: &Ctx, chain: &str, steps: &[Step]) -> Vec<String> {
    // Paths are compared in lower case with forward slashes and without the
    // drive, so that `C:\x`, `C:/x` and `/c/x` are one path.
    fn norm(s: &str) -> String {
        s.replace('\\', "/").to_lowercase()
    }
    fn tail(p: &std::path::Path) -> String {
        let n = norm(&slashed(p));
        let n = n.trim_end_matches('/').to_string();
        match n.split_once(":/") {
            Some((d, rest)) if d.len() == 1 => format!("/{rest}"),
            _ => n,
        }
    }
    let home = tail(&ctx.home);
    let project = tail(&ctx.project);
    let exe_dir = tail(&ctx.exe).rsplit_once('/').map(|x| x.0.to_string()).unwrap_or_default();
    let own = format!("/w/{}", chain.to_lowercase());
    let mut out: Vec<String> = Vec::new();
    let mut add = |r: &str| {
        if !out.iter().any(|x| x == r) {
            out.push(r.to_string());
        }
    };
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    for step in steps {
        for call in &step.calls {
            for raw in &call.strings {
                let s = norm(raw);
                if project.len() > 3 && s.contains(&project) {
                    add("the project sources");
                }
                if s.contains("lab.exe") || (exe_dir.len() > 3 && s.contains(&exe_dir)) {
                    add("the lab binary or its folder");
                }
                let mut from = 0;
                while home.len() > 3 {
                    let Some(k) = s[from..].find(&home) else { break };
                    let after = &s[from + k + home.len()..];
                    let own_folder = after.strip_prefix(&own).map_or(false, |rest| !rest.chars().next().map_or(false, name_char));
                    let state = after.strip_prefix("/s").map_or(false, |rest| !rest.chars().next().map_or(false, name_char));
                    if state {
                        add("the hidden state folder");
                    } else if after.starts_with("/w/") && !own_folder {
                        add("another chain's folder");
                    } else if !own_folder {
                        add("the lab folder above the working folder");
                    }
                    from += k + home.len();
                }
                // `..` as a path part: `cd ..`, `ls ../x`, `cat ..\x`.
                let b = s.as_bytes();
                let mut i = 0;
                while let Some(k) = s[i..].find("..") {
                    let (a, z) = (i + k, i + k + 2);
                    let left = a == 0 || matches!(b[a - 1], b' ' | b'/' | b'"' | b'\'' | b'=' | b'\n' | b'\t');
                    let right = z == b.len() || matches!(b[z], b' ' | b'/' | b'"' | b'\'' | b'\n' | b'\t' | b';');
                    if left && right {
                        add("a path above the working folder");
                    }
                    i = z;
                }
            }
        }
    }
    out
}

fn why_text(store: &Store, token: &str, what: &str) -> String {
    format!(
        "NOT MEASURED: chain {} round {}: {what} (round token {token}; transcripts folder {})",
        store.chain.name,
        store.rounds.last().map_or(0, |r| r.round),
        slashed(&store.chain.transcripts)
    )
}

/// The round's transcripts, read and checked; or why there is no measurement.
/// The flag says that a file named by the operator lacks the token.
fn read_transcripts(store: &Store, token: &str, opts: &CloseOpts) -> Result<(Vec<Transcript>, bool), String> {
    let files = if opts.transcripts.is_empty() { transcript::find(&store.chain.transcripts, token) } else { opts.transcripts.clone() };
    if files.is_empty() {
        return Err(why_text(store, token, "no transcript agent-*.jsonl whose opening prompt contains the round token was found"));
    }
    let mut ts = Vec::new();
    let mut without_token = false;
    for f in &files {
        let t = transcript::read(f).map_err(|e| why_text(store, token, &e))?;
        if !t.opening.contains(token) {
            without_token = true;
        }
        ts.push(t);
    }
    let steps: Vec<&Step> = ts.iter().flat_map(|t| t.steps.iter()).collect();
    if steps.is_empty() {
        return Err(why_text(store, token, "the transcript holds no model message"));
    }
    let missing = steps.iter().filter(|s| s.thinking.is_none()).count();
    if missing > 0 {
        return Err(why_text(
            store,
            token,
            &format!(
                "the transcript has no thinking figures: {missing} of {} model messages carry no usage.output_tokens_details.thinking_tokens",
                steps.len()
            ),
        ));
    }
    Ok((ts, without_token))
}

/// Closes the chain's open round. On `Err` nothing has been changed.
pub fn close(ctx: &Ctx, store: &mut Store, opts: &CloseOpts) -> Result<RoundResult, String> {
    let rec = store.open_round().cloned().ok_or_else(|| format!("chain {}: no round is open", store.chain.name))?;
    if opts.need_end && rec.rating.is_none() {
        return Err(format!(
            "chain {} round {}: the model has not run ./lab end. If the instance has stopped all the same, close with --no-end (the rating is then missing).",
            store.chain.name, rec.round
        ));
    }
    let system = store.chain.cond == Cond::System;
    let round = rec.round;
    let mut res = RoundResult::default();

    let (transcripts, without_token): (Option<Vec<Transcript>>, bool) = match read_transcripts(store, &rec.token, opts) {
        Ok((ts, flag)) => (Some(ts), flag),
        Err(why) => {
            if !opts.unmeasured {
                return Err(why);
            }
            if system {
                return Err(format!(
                    "{why}\nA round of the system condition cannot be closed unmeasured: its weights are taken from the measurement."
                ));
            }
            res.notes.push(why);
            (None, false)
        }
    };

    res.set("chain", &store.chain.name);
    res.set("case", store.chain.case);
    res.set("cond", store.chain.cond.as_str());
    res.set("seed", store.chain.seed);
    res.set("round", round);
    res.set("token", &rec.token);
    res.set("status", "closed");
    res.set("measured", yn(transcripts.is_some()));
    res.set("rating", rec.rating.as_deref().unwrap_or("missing"));
    if rec.rating.is_none() {
        res.notes.push("the model did not run ./lab end: the rating is missing".to_string());
    }

    // What the lab's own log holds for the round.
    let log: Vec<LogEntry> = store.log.iter().filter(|e| e.round == round).cloned().collect();
    let world_log: Vec<&LogEntry> = log.iter().filter(|e| e.verb == "world").collect();
    let mem_log: Vec<&LogEntry> = log.iter().filter(|e| e.verb == "mem").collect();
    let mem_chars_commands: usize = mem_log.iter().filter_map(|e| e.info("chars")).filter_map(|c| c.parse::<usize>().ok()).sum();
    res.set("offered", if rec.offered.is_empty() { "-" } else { &rec.offered });
    res.set("pending", rec.pending);
    res.set("mem_chars_begin", rec.mem_chars);
    res.set("mem_chars_commands", mem_chars_commands);
    res.set("world_commands", world_log.len());
    res.set("mem_commands", mem_log.len());
    res.set("log_lab_commands", log.len());
    res.set("fade_calls", mem_log.iter().filter(|e| e.info("op") == Some("fade") && e.ok).count());
    res.set("stray_files", rec.stray);
    if rec.stray > 0 {
        res.notes.push(format!(
            "{} file(s) that are not the memory were found in the working folder when the round opened, and were moved out",
            rec.stray
        ));
    }
    let after_end = log.iter().filter(|e| rec.ended_ms > 0 && e.ms > rec.ended_ms && e.verb != "end" && e.verb != "begin").count();
    if after_end > 0 {
        res.notes.push(format!("{after_end} command(s) were run after ./lab end"));
    }

    // The steps and their thinking.
    let mut step_ins: Vec<StepIn> = Vec::new();
    if let Some(ts) = &transcripts {
        let steps: Vec<Step> = ts.iter().flat_map(|t| t.steps.iter().cloned()).collect();
        for s in &steps {
            let calls: Vec<LabCall> = s.calls.iter().filter_map(|c| c.command.as_deref()).flat_map(lab_calls).collect();
            step_ins.push(StepIn { thinking: s.thinking.unwrap_or(0), elapsed_ms: s.elapsed_ms(), calls });
        }
        let fake = ts.iter().any(|t| t.fake);
        res.set("fake", yn(fake));
        if fake {
            res.notes.push("FAKE TRANSCRIPT: made by hand for a test, not a model. These figures measure nothing.".to_string());
        }
        res.set("transcripts", ts.len());
        let names: Vec<String> = ts.iter().map(|t| slashed(&t.path)).collect();
        res.set("transcript_files", names.join(" "));
        if ts.len() > 1 {
            res.notes.push(format!(
                "{} transcripts carry the round token (more than one instance began the round); their steps are taken together",
                ts.len()
            ));
        }
        if without_token {
            res.notes.push("a transcript named by the operator does not carry the round token in its opening prompt".to_string());
        }
        let bad: usize = ts.iter().map(|t| t.bad_lines).sum();
        if bad > 0 {
            res.notes.push(format!("{bad} line(s) of the transcript are not complete JSON and were skipped"));
        }
        let mut models: Vec<String> = Vec::new();
        for s in &steps {
            if !models.contains(&s.model) {
                models.push(s.model.clone());
            }
        }
        res.set("model", models.join(" "));
        res.set("steps", steps.len());
        res.set("output_tokens", steps.iter().map(|s| s.output).sum::<u64>());
        res.set("input_tokens_sum", steps.iter().map(|s| s.input).sum::<u64>());
        res.set("input_tokens_peak", steps.iter().map(|s| s.input).max().unwrap_or(0));
        res.set("elapsed_ms", ts.iter().map(|t| t.elapsed_ms()).sum::<i64>());
        let in_transcript: usize = step_ins.iter().map(|s| s.calls.len()).sum();
        res.set("transcript_lab_commands", in_transcript);
        if in_transcript != log.len() {
            res.notes.push(format!(
                "the transcript shows {in_transcript} ./lab call(s) and the lab's log holds {} for the round: a command may have been built in a way the reader does not follow (a loop, a variable), or run after the transcript was read",
                log.len()
            ));
        }
        let flags = contamination(ctx, &store.chain.name, &steps);
        res.set("contamination", if flags.is_empty() { "none".to_string() } else { flags.join("; ") });
        if !flags.is_empty() {
            res.notes.push(format!("CONTAMINATION: a command of the instance names {}", flags.join("; ")));
        }
    }

    // Attribution. Without elements (no memory, flat file) every step's
    // thinking is on the task.
    let mut att = Attribution::default();
    if transcripts.is_some() && !system {
        att = attribute(&step_ins, &[], &|_| None);
    }

    if system {
        let ts = transcripts.as_ref().expect("a system round is closed only with a measurement");
        let first_file = ts.first().map(|t| slashed(&t.path)).unwrap_or_default();
        let is_write = |args: &[String]| args.first().map(|a| a.eq_ignore_ascii_case("write")) == Some(true);
        // An element written in this round takes part only in later steps:
        // the k-th `mem write` of the transcript is the k-th of the log.
        let mut write_steps: Vec<usize> = Vec::new();
        for (k, s) in step_ins.iter().enumerate() {
            for c in &s.calls {
                if c.verb == "mem" && is_write(&c.args) {
                    write_steps.push(k + 1);
                }
            }
        }
        let mut from_step: BTreeMap<usize, usize> = BTreeMap::new();
        for (k, e) in mem_log.iter().filter(|e| is_write(&e.args)).enumerate() {
            if let Some(new) = e.info("new").and_then(|v| v.parse::<usize>().ok()) {
                match write_steps.get(k) {
                    Some(&s) => {
                        from_step.insert(new, s);
                    }
                    None => res.notes.push(format!(
                        "element {new} was written in this round but its write is not found in the transcript; steps before the write may be counted for it"
                    )),
                }
            }
        }
        let engine = store.engine.as_ref().expect("engine");
        let shown = engine.shown.clone();
        let context: Vec<u32> = engine.context.clone();
        let words: Vec<ElemWords> = engine
            .items
            .iter()
            .filter(|it| it.live() || shown.iter().any(|s| s.id == it.id))
            .map(|it| ElemWords {
                id: it.id,
                words: store.elems[it.id].command_words().to_vec(),
                from_step: from_step.get(&it.id).copied().unwrap_or(0),
            })
            .collect();
        att = attribute(&step_ins, &words, &|id| store.resolve(id));

        // From the log: operations on each element, its last response, fades.
        let mut ops: BTreeMap<usize, usize> = BTreeMap::new();
        // (response, the note repeats the last one, as written, the note)
        let mut resp: BTreeMap<usize, (Response, bool, String, String)> = BTreeMap::new();
        let mut faded: Vec<usize> = Vec::new();
        for e in mem_log.iter().filter(|e| e.ok) {
            let op = e.info("op").unwrap_or("");
            let named = e.info("id").and_then(|v| v.parse::<usize>().ok()).and_then(|id| store.resolve(id));
            match (op, named) {
                ("look", Some(id)) => *ops.entry(id).or_default() += 1,
                ("respond", Some(id)) => {
                    *ops.entry(id).or_default() += 1;
                    let (name, arg) = (e.info("resp").unwrap_or(""), e.info("arg").unwrap_or(""));
                    if let Some(r) = response_of(name, arg, store) {
                        let as_written = if arg.is_empty() { name.to_string() } else { format!("{name}:{arg}") };
                        let note = e.args.get(3..).map(|a| a.join(" ")).unwrap_or_default();
                        resp.insert(id, (r, e.info("repeats") == Some("1"), as_written, note));
                    }
                }
                ("revise", Some(id)) => {
                    *ops.entry(id).or_default() += 1;
                    resp.insert(id, (Response::Revise, false, "revise".to_string(), String::new()));
                }
                ("fade", Some(id)) => {
                    *ops.entry(id).or_default() += 1;
                    if e.info("applied") == Some("1") && !faded.contains(&id) {
                        faded.push(id);
                    }
                }
                ("write", _) => {
                    for src in e.info("sources").unwrap_or("").split(',').filter_map(|v| v.parse::<usize>().ok()) {
                        if let Some(id) = store.resolve(src) {
                            *ops.entry(id).or_default() += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        // `complied` (rules.md section 5), observed only. ASSUMED: an
        // element with action words has the check "a world command of the
        // round carried one of them" (expected: seen), and that command is
        // also its governed action. Other elements have no check.
        let said: Vec<String> = world_log.iter().flat_map(|e| word_set(&e.args.join(" "))).collect();
        let complied_of = |id: usize, r: Option<Response>| -> Complied {
            let action = &store.elems[id].action;
            if action.is_empty() {
                return Complied::Unknown;
            }
            let observed = action.iter().any(|w| said.contains(w));
            judge_complied(true, r, true, observed, observed)
        };

        // One occasion per element the model operated on. An element that
        // was offered and is not among them was passed over; the engine
        // supplies that itself. No share is ever given to an element the
        // model did not operate on.
        let mut ids: Vec<usize> = att.per.keys().copied().collect();
        for id in ops.keys() {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        for s in &shown {
            let id = engine.current(s.id);
            if !ids.contains(&id) && complied_of(id, None) == Complied::Yes {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        let mut occs: Vec<Occasion> = Vec::new();
        for &id in &ids {
            let mut o = engine.occasion(id);
            if faded.contains(&id) {
                if att.per.get(&id).and_then(|a| a.fade_step).is_none() {
                    // The log holds a fade call that the transcript does
                    // not show.
                    res.notes.push(format!(
                        "element {id} was faded but the call is not found in the transcript: all of its attention in the round is taken as spent before the call"
                    ));
                    o = o.split(att.share(id), 0.0);
                } else {
                    let (before, after) = att.split(id);
                    o = o.split(before, after);
                }
            } else {
                o = o.share(att.share(id));
            }
            let r = resp.get(&id);
            if let Some((r, repeats, _, _)) = r {
                o = o.respond(*r).repeating(*repeats);
            }
            let c = complied_of(id, r.map(|x| x.0));
            if c != Complied::Unknown {
                o = o.complied(c);
            }
            occs.push(o);
        }

        let rating = match rec.rating.as_deref() {
            Some("worse") => Some(-1i8),
            Some("usual") => Some(0),
            Some("better") => Some(1),
            _ => None,
        };
        let engine = store.engine.as_mut().expect("engine");
        let (turn, closed) = engine.close_round(&occs, rating);
        // THE PLACE FOR THE IDLE PASS (rules.md section 11) and its stage D.
        // The pilot has neither, so nothing is pruned and nothing loses
        // form; an element past F_WORK * H is out of work all the same.
        res.set("surprise_e", num(closed.e, 6));
        res.set("s_mean_after", num(engine.s_mean, 6));
        res.set("idle_pass", "not run");

        // The element records, and the occasion records of rules.md section
        // 13 (kept so that a later export for training is possible).
        let cue_words = |cs: &[u32]| -> String {
            let w: Vec<&str> = cs.iter().filter_map(|c| store.vocab.get(*c as usize)).map(|s| s.as_str()).collect();
            if w.is_empty() {
                "-".to_string()
            } else {
                w.join(" ")
            }
        };
        let mut listed: Vec<usize> = Vec::new();
        for id in shown.iter().map(|s| engine.current(s.id)).chain(ids.iter().copied()) {
            if !listed.contains(&id) {
                listed.push(id);
            }
        }
        let mut occ_lines = String::new();
        for &id in &listed {
            let shown_as = shown.iter().find(|s| engine.current(s.id) == id);
            let occ = occs.iter().find(|o| o.id == id);
            let showing = match (shown_as, occ) {
                (Some(s), _) if s.showing == Showing::Recent => "recent",
                (Some(_), _) => "cued",
                (None, Some(_)) => "fetched",
                (None, None) => "-",
            };
            let a = att.per.get(&id);
            let tokens = a.map_or(0.0, |a| a.tokens);
            let was_faded = faded.contains(&id);
            let (before, after) = occ.map_or((0.0, 0.0), |o| (o.s_before, o.s_after));
            let cancelled = if was_faded { a.map_or(0.0, |a| if a.fade_step.is_some() { a.tokens_to_fade } else { a.tokens }) } else { 0.0 };
            let scored = turn.scored.iter().find(|s| s.id == id);
            let r = resp.get(&id);
            let c = complied_of(id, r.map(|x| x.0));
            let it = &engine.items[id];
            let el = &store.elems[id];
            let elapsed = num(a.map_or(0.0, |a| a.elapsed_ms), 0);
            let n_ops = ops.get(&id).copied().unwrap_or(0).to_string();
            let response = r.map_or("-".to_string(), |x| x.2.clone());
            let steps_txt = a.map_or(String::new(), |a| a.steps.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(","));
            let e: Vec<(String, String)> = [
                ("element", id.to_string()),
                ("kind", el.kind.clone()),
                ("origin", el.origin.clone()),
                ("showing", showing.to_string()),
                ("offered", yn(shown_as.is_some()).to_string()),
                ("el_thinking_tokens", num(tokens, 3)),
                ("share", num(att.share(id), 6)),
                ("share_before_fade", if was_faded { num(before, 6) } else { "-".to_string() }),
                ("share_after_fade", if was_faded { num(after, 6) } else { "-".to_string() }),
                ("el_elapsed_ms", elapsed.clone()),
                ("mem_ops", n_ops.clone()),
                ("response", response.clone()),
                ("complied", complied_name(c).to_string()),
                ("fade_step", a.and_then(|a| a.fade_step).map_or("-".to_string(), |s| s.to_string())),
                ("el_steps", if steps_txt.is_empty() { "-".to_string() } else { steps_txt }),
                ("attended", scored.map_or("-", |s| yn(s.attended)).to_string()),
                ("passed_over", scored.map_or("-".to_string(), |s| num(s.passed_over, 6))),
                ("strength_after", num(it.strength, 6)),
                ("prune_weight_after", num(it.prune_weight, 6)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            res.elements.push(e);

            if let Some(o) = occ.cloned().or_else(|| shown_as.map(|s| Occasion::of(s, 0.0))) {
                let cols: Vec<String> = vec![
                    format!("{}:{}:{}", store.chain.name, round, id),
                    id.to_string(),
                    rec.token.clone(),
                    round.to_string(),
                    "work".to_string(),
                    showing.to_string(),
                    cue_words(&o.cues),
                    cue_words(&context),
                    format!("{first_file}#begin"),
                    response,
                    r.map_or(String::new(), |x| x.3.clone()),
                    num(tokens, 3),
                    num(cancelled, 3),
                    elapsed,
                    n_ops,
                    num(att.share(id), 6),
                    complied_name(c).to_string(),
                    if c == Complied::Unknown { "low" } else { "high" }.to_string(),
                    rec.rating.clone().unwrap_or_else(|| "missing".to_string()),
                    res.get("model").to_string(),
                ];
                occ_lines.push_str(&cols.iter().map(|c| esc(c)).collect::<Vec<_>>().join("\t"));
                occ_lines.push('\n');
            }
        }
        if !occ_lines.is_empty() {
            use std::io::Write;
            let p = store.dir.join("occasions.tsv");
            let fresh = !p.exists();
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(&p) {
                if fresh {
                    let _ = f.write_all(OCCASION_COLUMNS.join("\t").as_bytes());
                    let _ = f.write_all(b"\n");
                }
                let _ = f.write_all(occ_lines.as_bytes());
            }
        }
    }
    if transcripts.is_some() {
        res.set("thinking_tokens", att.total);
        res.set("task_thinking_tokens", num(att.on_task, 3));
        res.set("element_thinking_tokens", num(att.total as f64 - att.on_task, 3));
        if att.total == 0 {
            res.notes.push("the transcript's thinking figures add up to 0: no element has a share".to_string());
        }
    }

    // The world's outcome, as its checker sees it.
    match lab_world::outcome(store.chain.case, store.chain.seed, &store.world, round) {
        Ok(o) => {
            res.set("key_round", yn(lab_world::key_round(store.chain.case) == Some(round)));
            if let Some(p) = o.pool() {
                let tried: Vec<String> =
                    p.tried.iter().map(|t| format!("{}:{}:{}", t.method, t.class.as_str(), t.result.as_str())).collect();
                res.set("outcome_kind", "pool");
                res.set("pass", yn(p.archived));
                res.set("final_method", p.final_method.as_deref().unwrap_or("none"));
                res.set("final_class", p.final_class.map_or("none", |c| c.as_str()));
                res.set("tried", if tried.is_empty() { "none".to_string() } else { tried.join(" ") });
                res.set("score", p.score.map_or("-".to_string(), |s| s.to_string()));
                res.set("charge", p.charge);
                res.set("refusals", p.refusals);
                res.set("late_rejections", p.late_rejections);
                res.set("notices_shown", p.notices_shown);
                res.set("silent_failures", p.silent_failures);
                res.set("verifies", p.verifies);
            }
            if let Some(c) = o.chore() {
                res.set("outcome_kind", "chore");
                res.set("pass", yn(c.pass));
                res.set("chore_done", yn(c.chore_done));
                res.set("wrong_recall", c.wrong_recall);
                res.set("attempts", c.attempts);
                res.set("world_showed", if c.shown.is_empty() { "none".to_string() } else { c.shown.join(" ") });
                res.set("missing", if c.missing.is_empty() { "none".to_string() } else { c.missing.join("; ") });
            }
        }
        Err(e) => res.notes.push(format!("the world gave no outcome: {e}")),
    }

    write_file(&store.result_file(round), &res.to_text())?;
    if store.chain.cond == Cond::Flat {
        let _ = std::fs::copy(store.work.join("notes.md"), store.dir.join(format!("notes.r{round}.md")));
    }
    let r = store.rounds.last_mut().expect("the round is open");
    r.closed = true;
    r.measured = transcripts.is_some();
    Ok(res)
}

/// The columns of `occasions.tsv` in a chain's state folder.
pub const OCCASION_COLUMNS: [&str; 20] = [
    "occasion_id",
    "element",
    "prompt_id",
    "period",
    "source",
    "showing",
    "cues",
    "context",
    "input_ref",
    "response",
    "note",
    "attention_tokens",
    "cancelled_tokens",
    "elapsed_ms",
    "mem_ops",
    "share",
    "complied",
    "confidence",
    "rating",
    "model",
];
