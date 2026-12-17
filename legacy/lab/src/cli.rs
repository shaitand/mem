// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The command line: the operator's commands, and `model`, which the wrapper
//! script in a working folder calls for the model's commands.

use crate::chain::{self, Cond, Ctx, Store};
use crate::close::{self, CloseOpts, RoundResult};
use crate::model::{self, Out};
use crate::prompt;
use crate::report;
use crate::util::slashed;
use std::path::PathBuf;

pub const USAGE: &str = "\
lab: the harness of the live test (live-test.md)

Operator commands:
  lab new-chain --name <n> --case <k> --cond <none|flat|system> --seed <u64> --transcripts <dir>
      Make a chain: its working folder (what the model sees) and its hidden
      state folder, with the starting memory of the case. Prints the working folder.
  lab prompt --chain <n> --round <k>
      Print the exact text to give the model instance of that round.
  lab close --chain <n> [--transcript <file>]... [--no-end] [--unmeasured]
      Close the open round: find its transcript, attribute the thinking,
      apply the rules, record the outcome. --transcript names the file(s)
      in place of the search by token. --no-end closes a round the model
      did not end. --unmeasured closes a round with no measurement and says
      so in the record (not in the system condition).
  lab report --chain <n> | --all
      Write live-results.tsv and live-results.txt.

The model's commands (run as ./lab in a working folder, which calls
`lab model <chain> ...`): begin <token>, world <words>, end <worse|usual|better>,
and in the system condition mem search|look|respond|write|revise|fade.
";

struct Args {
    opts: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Args {
    fn parse(args: &[String], with_value: &[&str], flags: &[&str]) -> Result<Args, String> {
        let mut a = Args { opts: Vec::new(), flags: Vec::new() };
        let mut k = 0;
        while k < args.len() {
            let Some(name) = args[k].strip_prefix("--") else {
                return Err(format!("unexpected word '{}'", args[k]));
            };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (name, None),
            };
            if flags.contains(&name) {
                a.flags.push(name.to_string());
            } else if with_value.contains(&name) {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        k += 1;
                        args.get(k).cloned().ok_or_else(|| format!("--{name} needs a value"))?
                    }
                };
                a.opts.push((name.to_string(), v));
            } else {
                return Err(format!("unknown option --{name}"));
            }
            k += 1;
        }
        Ok(a)
    }

    fn get(&self, name: &str) -> Result<&str, String> {
        self.opts.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).ok_or_else(|| format!("--{name} is missing"))
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.opts.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect()
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
}

fn new_chain(ctx: &Ctx, args: &[String]) -> Result<String, String> {
    let a = Args::parse(args, &["name", "case", "cond", "seed", "transcripts"], &[])?;
    let case: u32 = a.get("case")?.parse().map_err(|_| "--case must be a number".to_string())?;
    let seed: u64 = a.get("seed")?.parse().map_err(|_| "--seed must be a whole number of 0 or more".to_string())?;
    let cond = Cond::parse(a.get("cond")?)?;
    let transcripts = PathBuf::from(a.get("transcripts")?);
    let work = chain::create(ctx, a.get("name")?, case, cond, seed, &transcripts)?;
    Ok(format!("{}\n", slashed(&work)))
}

fn prompt_cmd(ctx: &Ctx, args: &[String]) -> Result<String, String> {
    let a = Args::parse(args, &["chain", "round"], &[])?;
    let name = a.get("chain")?;
    let round: u32 = a.get("round")?.parse().map_err(|_| "--round must be a number".to_string())?;
    let (chain, _) = chain::peek(ctx, name)?;
    if round < 1 || round > chain.rounds() {
        return Err(format!("case {} has rounds 1 to {}; there is no round {round}", chain.case, chain.rounds()));
    }
    Ok(prompt::prompt(&slashed(&ctx.work_dir(name)), &chain.token(round), chain.cond == Cond::Flat))
}

/// What the operator is told about a closed round.
pub fn close_summary(r: &RoundResult) -> String {
    let mut s = format!("chain {} round {}: closed; measured: {}\n", r.get("chain"), r.get("round"), r.get("measured"));
    if r.get("measured") == "yes" {
        s.push_str(&format!(
            "  steps {}; thinking tokens {} ({} on the task, {} on elements); output tokens {}; elapsed {} ms\n",
            r.get("steps"),
            r.get("thinking_tokens"),
            r.get("task_thinking_tokens"),
            r.get("element_thinking_tokens"),
            r.get("output_tokens"),
            r.get("elapsed_ms")
        ));
        s.push_str(&format!("  transcript: {}\n", r.get("transcript_files")));
    }
    s.push_str(&format!("  rating {}; passed {}; contamination: {}\n", r.get("rating"), r.get("pass"), r.get("contamination")));
    for e in &r.elements {
        s.push_str(&format!(
            "  element {}: {}, thinking tokens {}, share {}, memory operations {}, response {}, fade step {}\n",
            close::el_get(e, "element"),
            if close::el_get(e, "offered") == "yes" { "offered" } else { "not offered" },
            close::el_get(e, "el_thinking_tokens"),
            close::el_get(e, "share"),
            close::el_get(e, "mem_ops"),
            close::el_get(e, "response"),
            close::el_get(e, "fade_step")
        ));
    }
    for n in &r.notes {
        s.push_str(&format!("  NOTE: {n}\n"));
    }
    s
}

fn close_cmd(ctx: &Ctx, args: &[String]) -> Result<String, String> {
    let a = Args::parse(args, &["chain", "transcript"], &["no-end", "unmeasured"])?;
    let mut store = Store::open(ctx, a.get("chain")?)?;
    let opts = CloseOpts {
        transcripts: a.all("transcript").into_iter().map(PathBuf::from).collect(),
        unmeasured: a.flag("unmeasured"),
        need_end: !a.flag("no-end"),
    };
    let res = close::close(ctx, &mut store, &opts)?;
    store.save()?;
    Ok(close_summary(&res))
}

fn report_cmd(ctx: &Ctx, args: &[String]) -> Result<String, String> {
    let a = Args::parse(args, &["chain"], &["all"])?;
    match (a.get("chain"), a.flag("all")) {
        (Ok(n), false) => report::report(ctx, Some(n)),
        (Err(_), true) => report::report(ctx, None),
        _ => Err("give either --chain <n> or --all".to_string()),
    }
}

/// Runs one command. `args` are the words after the program's name.
pub fn run(ctx: &Ctx, args: &[String]) -> Out {
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    let done = |r: Result<String, String>| match r {
        Ok(text) => Out::ok(text),
        Err(e) => Out::fail(1, format!("lab: {e}\n")),
    };
    match args.first().map(|s| s.as_str()) {
        Some("model") => match rest.first() {
            Some(name) => {
                let mut out = model::run(ctx, name, &rest[1..]);
                if !out.text.ends_with('\n') {
                    out.text.push('\n');
                }
                out
            }
            None => Out::fail(2, "lab: model needs a chain name\n"),
        },
        Some("new-chain") => done(new_chain(ctx, rest)),
        Some("prompt") => done(prompt_cmd(ctx, rest)),
        Some("close") => done(close_cmd(ctx, rest)),
        Some("report") => done(report_cmd(ctx, rest)),
        Some("help" | "--help" | "-h") | None => Out::ok(USAGE),
        Some(other) => Out::fail(2, format!("lab: unknown command '{other}'\n\n{USAGE}")),
    }
}
