// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! What the tests of the harness share: a lab in a folder of its own, and a
//! hand-driven "instance" that runs commands and writes the transcript a real
//! one would leave. Every transcript made here is marked as fake.
#![allow(dead_code)]

use labkit::chain::{self, Cond, Ctx};
use labkit::close::RoundResult;
use labkit::model::{self, Out};
use labkit::shell::lab_calls;
use labkit::transcript::fake::{self, FakeStep};
use labkit::util::{now_ms, slashed};
use std::path::PathBuf;

/// A folder for one test, emptied first. It lies beside the test binary, in
/// the build's own folder.
pub fn test_dir(name: &str) -> PathBuf {
    let base = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("lab-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test folder can be made");
    dir
}

pub struct Lab {
    pub ctx: Ctx,
    /// Where the fake transcripts go.
    pub tr: PathBuf,
    pub root: PathBuf,
}

impl Lab {
    pub fn new(test: &str) -> Lab {
        let root = test_dir(test);
        let ctx = Ctx {
            home: root.join("home"),
            results_dir: root.join("results"),
            project: PathBuf::from("C:/nowhere/the-project"),
            exe: PathBuf::from("C:/nowhere/bin/lab.exe"),
        };
        std::fs::create_dir_all(&ctx.results_dir).unwrap();
        let tr = root.join("tr");
        std::fs::create_dir_all(tr.join("deeper/still")).unwrap();
        Lab { ctx, tr, root }
    }

    pub fn new_chain(&self, name: &str, case: u32, cond: Cond, seed: u64) -> PathBuf {
        chain::create(&self.ctx, name, case, cond, seed, &self.tr).expect("the chain can be made")
    }

    pub fn token(&self, name: &str, round: u32) -> String {
        chain::peek(&self.ctx, name).unwrap().0.token(round)
    }

    /// Runs the words after `./lab` for a chain.
    pub fn run(&self, name: &str, words: &[&str]) -> Out {
        let args: Vec<String> = words.iter().map(|s| s.to_string()).collect();
        model::run(&self.ctx, name, &args)
    }

    /// An operator's command.
    pub fn op(&self, words: &[&str]) -> Out {
        let args: Vec<String> = words.iter().map(|s| s.to_string()).collect();
        labkit::cli::run(&self.ctx, &args)
    }

    pub fn round<'a>(&'a self, name: &str, round: u32) -> Instance<'a> {
        Instance {
            lab: self,
            chain: name.to_string(),
            round,
            token: self.token(name, round),
            steps: Vec::new(),
            start_ms: now_ms() as i64,
        }
    }

    pub fn state_file(&self, name: &str, file: &str) -> PathBuf {
        self.ctx.state_dir(name).join(file)
    }

    pub fn result(&self, name: &str, round: u32) -> RoundResult {
        let text = std::fs::read_to_string(self.state_file(name, &format!("round-{round}.result.txt"))).expect("the round has a result");
        RoundResult::from_text(&text).unwrap()
    }

    pub fn rounds(&self, name: &str) -> Vec<chain::RoundRec> {
        chain::peek(&self.ctx, name).unwrap().1
    }
}

/// A stand-in for one model instance: each `step` is one model message with
/// its thinking tokens and one shell command, which is carried out.
pub struct Instance<'a> {
    pub lab: &'a Lab,
    pub chain: String,
    pub round: u32,
    pub token: String,
    pub steps: Vec<FakeStep>,
    pub start_ms: i64,
}

impl Instance<'_> {
    /// One message: the thinking, and a shell command whose `./lab` calls are
    /// run. Returns what the last call printed.
    pub fn step(&mut self, thinking: u64, command: &str) -> Out {
        let at_ms = now_ms() as i64;
        let mut last = Out { code: 0, text: String::new() };
        for call in lab_calls(command) {
            let mut args = vec![call.verb.clone()];
            args.extend(call.args.iter().cloned());
            last = model::run(&self.lab.ctx, &self.chain, &args);
        }
        self.steps.push(FakeStep { thinking, output: thinking + 40, commands: vec![command.to_string()], at_ms });
        last
    }

    /// The first step of every instance.
    pub fn begin(&mut self, thinking: u64) -> Out {
        let work = slashed(&self.lab.ctx.work_dir(&self.chain));
        let cmd = format!("cd \"{work}\" && ./lab begin {}", self.token);
        self.step(thinking, &cmd)
    }

    pub fn thinking(&self) -> u64 {
        self.steps.iter().map(|s| s.thinking).sum()
    }

    /// Writes the transcript this instance would have left, marked as fake,
    /// somewhere under the transcripts folder.
    pub fn write_transcript(&self) -> PathBuf {
        let work = slashed(&self.lab.ctx.work_dir(&self.chain));
        let prompt = labkit::prompt::prompt(&work, &self.token, false);
        let text = fake::write(&prompt, self.start_ms, &self.steps);
        let dir = if self.round % 2 == 0 { self.lab.tr.join("deeper/still") } else { self.lab.tr.clone() };
        let path = dir.join(format!("agent-fake-{}-r{}.jsonl", self.chain, self.round));
        std::fs::write(&path, text).unwrap();
        path
    }
}

/// The ids of the elements a `begin` or `mem search` text lists: lines that
/// start with `[<id>] `.
pub fn listed_ids(text: &str) -> Vec<usize> {
    text.lines()
        .filter_map(|l| l.strip_prefix('['))
        .filter_map(|l| l.split_once("] "))
        .filter_map(|(id, _)| id.parse().ok())
        .collect()
}

pub fn num(r: &RoundResult, key: &str) -> f64 {
    r.get(key).parse().unwrap_or_else(|_| panic!("'{key}' is not a number: '{}'", r.get(key)))
}

pub fn el_num(e: &[(String, String)], key: &str) -> f64 {
    labkit::close::el_get(e, key).parse().unwrap_or_else(|_| panic!("'{key}' is not a number: '{}'", labkit::close::el_get(e, key)))
}
