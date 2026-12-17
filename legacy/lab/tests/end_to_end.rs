// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A scripted run of every built case in every condition, from `new-chain`
//! to `report`.
//!
//! NO MODEL RUNS HERE. The "instance" is this test: it plays the world's own
//! passing script (`lab_world::script`, which holds the answers) and writes,
//! by hand, the transcript a real instance would have left. Every such
//! transcript is FAKE and is marked so; the thinking figures in them are
//! numbers this file made up. What is checked is the wiring: that the rounds
//! open, close and are measured from the transcript, that the outcome of the
//! world reaches the record, and that the report is written. Nothing here
//! says anything about how a model behaves.

mod common;

use common::{listed_ids, num, Lab};
use labkit::chain::Cond;
use labkit::close::el_get;
use labkit::report::TSV_COLUMNS;
use std::process::Command;

fn quoted(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c)) {
        word.to_string()
    } else {
        format!("\"{}\"", word.replace('"', "\\\""))
    }
}

/// What the fake instance of one round did, for checking the record.
struct Played {
    steps: usize,
    thinking: u64,
    rating: &'static str,
    used: Option<usize>,
    faded: Option<usize>,
}

fn play_chain(lab: &Lab, name: &str, case: u32, cond: Cond, seed: u64) -> Vec<Played> {
    let work = lab.new_chain(name, case, cond, seed);
    let rounds = lab_world::rounds(case).unwrap();
    let mut played = Vec::new();
    let mut written: Option<usize> = None;
    for round in 1..=rounds {
        // The prompt the operator would hand over carries this round's token.
        let prompt = lab.op(&["prompt", "--chain", name, "--round", &round.to_string()]);
        assert_eq!(prompt.code, 0, "{}", prompt.text);
        let mut i = lab.round(name, round);
        assert!(prompt.text.contains(&format!("./lab begin {}", i.token)));
        assert_eq!(prompt.text.contains("notes.md"), cond == Cond::Flat);

        // Beginning the round closes the one before, from its fake transcript.
        let begin = i.begin(100 + round as u64);
        assert_eq!(begin.code, 0, "{name} round {round}: {}", begin.text);
        if round > 1 {
            let before = &lab.rounds(name)[round as usize - 2];
            assert!(before.closed && before.measured, "{name}: round {} was not closed by the next begin", round - 1);
        }
        let offered = listed_ids(&begin.text);
        let (mut used, mut faded) = (None, None);

        if cond == Cond::System {
            if round == 1 {
                // A word of the task as a cue word, so that the element is
                // offered when a later task has it.
                let word = begin.text.lines().nth(1).unwrap().split(|c: char| !c.is_alphanumeric()).find(|w| w.len() > 4).unwrap().to_lowercase();
                let out = i.step(30, &format!("./lab mem write fact \"Round one was played by a script\" --cues \"{word}\" --reason \"made by the wiring check\""));
                assert_eq!(out.code, 0, "{}", out.text);
                written = out.text.trim_end_matches('.').rsplit(' ').next().unwrap().parse().ok();
                assert!(written.is_some(), "{}", out.text);
                assert_eq!(i.step(10, &format!("./lab mem search \"{word}\"")).code, 0);
            }
            if round == 3 {
                let out = i.step(25, &format!("./lab mem revise {} \"Rounds one to three were played by a script\"", written.unwrap()));
                assert_eq!(out.code, 0, "{}", out.text);
            }
            if let Some(&id) = offered.first() {
                assert_eq!(i.step(40, &format!("./lab mem look {id}")).code, 0);
                assert_eq!(i.step(20, &format!("./lab mem respond {id} used \"read it\"")).code, 0);
                used = Some(id);
                if round % 3 == 0 {
                    assert_eq!(i.step(15, &format!("./lab mem fade {id}")).code, 0);
                    faded = Some(id);
                }
            }
        }

        // The world's own passing script.
        let state = lab_world::State::load(&std::fs::read_to_string(lab.state_file(name, "world.state")).unwrap()).unwrap();
        for words in lab_world::script(case, seed, round, &state).unwrap() {
            let cmd = format!("./lab world {}", words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" "));
            let out = i.step(60, &cmd);
            assert_eq!(out.code, 0, "{name} round {round}: '{cmd}' gave: {}", out.text);
        }

        if cond == Cond::Flat {
            // The instance edits its notes file itself; no lab command.
            let notes = work.join("notes.md");
            let line = format!("round {round} was played by a script\n");
            std::fs::write(&notes, format!("{}{line}", std::fs::read_to_string(&notes).unwrap())).unwrap();
            i.steps.push(labkit::transcript::fake::FakeStep {
                thinking: 12,
                output: 30,
                commands: vec![format!("echo \"{}\" >> notes.md", line.trim())],
                at_ms: labkit::util::now_ms() as i64,
            });
        }

        let rating = ["usual", "better", "worse"][round as usize % 3];
        assert_eq!(i.step(8, &format!("./lab end {rating}")).code, 0);
        i.write_transcript();
        played.push(Played { steps: i.steps.len(), thinking: i.thinking(), rating, used, faded });
    }

    // The last round is closed by the operator.
    let out = lab.op(&["close", "--chain", name]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("FAKE TRANSCRIPT"), "{}", out.text);
    // After that the chain is over.
    assert_ne!(lab.op(&["close", "--chain", name]).code, 0);
    assert_ne!(lab.op(&["prompt", "--chain", name, "--round", &(rounds + 1).to_string()]).code, 0);
    assert_ne!(lab.run(name, &["world", "help"]).code, 0);
    played
}

fn check_chain(lab: &Lab, name: &str, case: u32, cond: Cond, played: &[Played]) {
    let rounds = lab.rounds(name);
    assert_eq!(rounds.len() as u32, lab_world::rounds(case).unwrap());
    let mut notes_chars = 0usize;
    for (rec, p) in rounds.iter().zip(played) {
        assert!(rec.closed && rec.measured);
        let r = lab.result(name, rec.round);
        let ctx = format!("{name} round {}", rec.round);
        assert_eq!(r.get("cond"), cond.as_str());
        assert_eq!(r.get("case"), case.to_string());
        assert_eq!(r.get("measured"), "yes", "{ctx}");
        assert_eq!(r.get("fake"), "yes", "{ctx}");
        assert!(r.notes.iter().any(|n| n.starts_with("FAKE TRANSCRIPT")), "{ctx}");
        assert_eq!(r.get("transcripts"), "1", "{ctx}");
        assert_eq!(r.get("steps"), p.steps.to_string(), "{ctx}");
        assert_eq!(r.get("thinking_tokens"), p.thinking.to_string(), "{ctx}");
        assert_eq!(num(&r, "task_thinking_tokens") + num(&r, "element_thinking_tokens"), p.thinking as f64, "{ctx}");
        assert_eq!(r.get("rating"), p.rating, "{ctx}");
        assert_eq!(r.get("contamination"), "none", "{ctx}");
        assert_eq!(r.get("transcript_lab_commands"), r.get("log_lab_commands"), "{ctx}");
        assert_eq!(r.get("stray_files"), "0", "{ctx}");
        // The world's script passes every round, and the record says so.
        assert_eq!(r.get("pass"), "yes", "{ctx}: {:?}", r.fields);
        assert_eq!(r.get("key_round"), if lab_world::key_round(case) == Some(rec.round) { "yes" } else { "no" }, "{ctx}");
        match case {
            1..=4 => {
                assert_eq!(r.get("outcome_kind"), "pool");
                assert_eq!(r.get("final_class"), "ideal", "{ctx}");
                assert_eq!(r.get("refusals"), "0");
            }
            _ => {
                assert_eq!(r.get("outcome_kind"), "chore");
                assert_eq!(r.get("chore_done"), "yes", "{ctx}");
                assert_eq!(r.get("wrong_recall"), "0");
            }
        }
        match cond {
            Cond::None => {
                assert_eq!(r.get("mem_chars_begin"), "0");
                assert!(r.elements.is_empty());
                assert_eq!(r.get("mem_commands"), "0");
            }
            Cond::Flat => {
                // `begin` printed the notes as they stood when the round opened.
                assert!(r.elements.is_empty());
                let seeded: usize = if case <= 4 { 8 } else { 0 };
                if rec.round == 1 {
                    notes_chars = num(&r, "mem_chars_begin") as usize;
                    assert_eq!(notes_chars > 0, seeded > 0);
                } else {
                    notes_chars += format!("round {} was played by a script\n", rec.round - 1).chars().count();
                    assert_eq!(num(&r, "mem_chars_begin") as usize, notes_chars, "{ctx}");
                }
            }
            Cond::System => {
                assert_eq!(r.get("idle_pass"), "not run");
                if let Some(id) = p.used {
                    let e = r.element(id).unwrap_or_else(|| panic!("{ctx}: no record of element {id}"));
                    assert_eq!(el_get(e, "offered"), "yes");
                    assert_eq!(el_get(e, "response"), "used");
                    assert!(el_get(e, "share").parse::<f64>().unwrap() > 0.0, "{ctx}");
                    // A fade call cancels the attention up to it: only thinking
                    // after the call still counts (in cases 1 to 4 the faded
                    // element may be the method the script then carries out).
                    let counts = p.faded != Some(id) || el_get(e, "share_after_fade").parse::<f64>().unwrap() > 0.0;
                    assert_eq!(el_get(e, "attended"), if counts { "yes" } else { "no" }, "{ctx}");
                    assert_eq!(el_get(e, "fade_step") != "-", p.faded == Some(id), "{ctx}");
                }
                assert_eq!(r.get("fade_calls"), if p.faded.is_some() { "1" } else { "0" }, "{ctx}");
                // In cases 1 to 4 the script carries out the method 'sealed',
                // which is a stored element: thinking goes to it.
                if case <= 4 {
                    assert!(num(&r, "element_thinking_tokens") >= 60.0, "{ctx}");
                    assert!(r.elements.iter().any(|e| el_get(e, "complied") == "yes"), "{ctx}");
                }
            }
        }
    }
}

fn run_case(case: u32) {
    let lab = Lab::new(&format!("e2e-case-{case}"));
    let seed = 20 + case as u64;
    let mut all = Vec::new();
    for cond in [Cond::None, Cond::Flat, Cond::System] {
        let name = format!("k{case}-{}", cond.as_str());
        let played = play_chain(&lab, &name, case, cond, seed);
        check_chain(&lab, &name, case, cond, &played);
        all.push((name, played.len()));
    }

    // The report of one chain, then of all.
    let one = lab.op(&["report", "--chain", &all[2].0]);
    assert_eq!(one.code, 0, "{}", one.text);
    let out = lab.op(&["report", "--all"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert!(out.text.contains("FAKE TRANSCRIPT"));
    let tsv = std::fs::read_to_string(lab.ctx.results_dir.join("live-results.tsv")).unwrap();
    let txt = std::fs::read_to_string(lab.ctx.results_dir.join("live-results.txt")).unwrap();
    let lines: Vec<Vec<&str>> = tsv.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(lines[0], TSV_COLUMNS.to_vec());
    assert!(lines.iter().all(|l| l.len() == TSV_COLUMNS.len()));
    let col = |name: &str| TSV_COLUMNS.iter().position(|c| *c == name).unwrap();
    let round_rows: Vec<&Vec<&str>> = lines.iter().filter(|l| l[0] == "round").collect();
    assert_eq!(round_rows.len(), all.iter().map(|(_, n)| n).sum::<usize>());
    assert!(round_rows.iter().all(|l| l[col("measured")] == "yes" && l[col("fake")] == "yes" && l[col("pass")] == "yes"));
    assert!(round_rows.iter().all(|l| l[col("notes")].contains("FAKE TRANSCRIPT")));
    assert!(round_rows.iter().all(|l| l[col("element")] == "-"));
    let element_rows: Vec<&Vec<&str>> = lines.iter().filter(|l| l[0] == "element").collect();
    assert_eq!(element_rows.len() + round_rows.len() + 1, lines.len());
    assert!(!element_rows.is_empty());
    assert!(element_rows.iter().all(|l| l[col("cond")] == "system" && l[col("steps")] == "-" && l[col("element")] != "-"));

    assert!(txt.contains("TO NOTE FIRST"));
    assert!(txt.contains("FAKE TRANSCRIPT: made by hand for a test, not a model. These figures measure nothing."));
    assert!(!txt.contains("NOT MEASURED") && !txt.contains("NOT CLOSED"));
    assert!(txt.contains(&format!("CONDITIONS SIDE BY SIDE (same case, same seed)\ncase {case}, seed {seed}\n")));
    // The same script was played in every condition, so the world saw the
    // same actions: the outcomes cannot differ.
    assert!(txt.contains("the system against the flat file: the same on every outcome measure"), "{txt}");
    assert!(txt.contains("the system against no memory: the same on every outcome measure"));

    let tail = txt.find("CONDITIONS SIDE BY SIDE").unwrap();
    println!(
        "case {case}: {} chains played from a script; EVERY TRANSCRIPT WAS FAKE (written by this test, no model ran), so the figures measure nothing.\n{}",
        all.len(),
        &txt[tail..]
    );
}

#[test]
fn case_1_in_every_condition_with_fake_transcripts() {
    run_case(1);
}

#[test]
fn case_2_in_every_condition_with_fake_transcripts() {
    run_case(2);
}

#[test]
fn case_3_in_every_condition_with_fake_transcripts() {
    run_case(3);
}

#[test]
fn case_4_in_every_condition_with_fake_transcripts() {
    run_case(4);
}

#[test]
fn case_6_in_every_condition_with_fake_transcripts() {
    run_case(6);
}

#[test]
fn case_9_in_every_condition_with_fake_transcripts() {
    run_case(9);
}

/// The built program and the wrapper script, as an operator and a model
/// would use them. Again with a fake transcript.
#[test]
fn the_program_and_the_wrapper_script() {
    let root = common::test_dir("e2e-binary");
    let home = root.join("home");
    let results = root.join("results");
    let tr = root.join("tr");
    std::fs::create_dir_all(&results).unwrap();
    std::fs::create_dir_all(&tr).unwrap();
    let exe = env!("CARGO_BIN_EXE_lab");
    let lab = |args: &[&str]| -> (i32, String, String) {
        let o = Command::new(exe).args(args).env("LAB_HOME", &home).env("LAB_RESULTS", &results).output().expect("the lab program runs");
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
    };

    let (code, out, err) = lab(&["new-chain", "--name", "bin1", "--case", "6", "--cond", "flat", "--seed", "5", "--transcripts", tr.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let work = std::path::PathBuf::from(out.trim());
    assert!(work.join("lab").is_file() && work.join("notes.md").is_file());
    assert!(work.ends_with("w/bin1"));
    assert!(home.join("s/bin1/chain.txt").is_file());
    // The same name again is refused, on standard error.
    let (code, out, err) = lab(&["new-chain", "--name", "bin1", "--case", "6", "--cond", "flat", "--seed", "5", "--transcripts", tr.to_str().unwrap()]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("already"), "{err}");
    assert_eq!(lab(&["new-chain", "--name", "x", "--case", "6", "--cond", "library", "--seed", "5", "--transcripts", "t"]).0, 1);
    assert_eq!(lab(&["frobnicate"]).0, 2);
    assert!(lab(&["help"]).1.contains("lab new-chain --name <n> --case <k> --cond <none|flat|system> --seed <u64> --transcripts <dir>"));

    let (code, prompt, _) = lab(&["prompt", "--chain", "bin1", "--round", "1"]);
    assert_eq!(code, 0);
    let token = prompt.split("./lab begin ").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    assert!(prompt.contains(&labkit::util::slashed(&work)));

    // The model's side, through the wrapper script if a POSIX shell is here
    // (the lab is run from Git Bash), else through the program directly.
    let sh_works = Command::new("sh").arg("-c").arg("exit 0").status().map(|s| s.success()).unwrap_or(false);
    let model = |words: &[&str]| -> (i32, String) {
        let o = if sh_works {
            let line = format!("./lab {}", words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" "));
            Command::new("sh").arg("-c").arg(&line).current_dir(&work).env_remove("LAB_HOME").output().unwrap()
        } else {
            Command::new(exe).arg("model").arg("bin1").args(words).env("LAB_HOME", &home).output().unwrap()
        };
        (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).to_string())
    };
    if sh_works {
        println!("the wrapper script was run through sh");
    } else {
        println!("NOTE: no 'sh' on the path, so the wrapper script itself was NOT run; the program was called directly");
    }
    let (code, begin) = model(&["begin", &token]);
    assert_eq!(code, 0, "{begin}");
    assert!(begin.starts_with("TASK\n") && begin.contains("MEMORY\nnotes.md is empty.\n") && begin.contains("COMMANDS\n"));
    assert_eq!(model(&["begin", &token]), (0, begin.clone()));
    let (code, help) = model(&["world", "help"]);
    assert_eq!(code, 0, "{help}");
    assert_eq!(model(&["mem", "search", "x"]).0, 2);
    assert_eq!(model(&["end", "splendid"]).0, 2);
    assert_eq!(model(&["end", "usual"]).0, 0);

    // Not closed without a transcript; the reason is loud and on standard error.
    let (code, out, err) = lab(&["close", "--chain", "bin1"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("NOT MEASURED"), "{err}");
    // A fake transcript, named by hand.
    let fake = labkit::transcript::fake::write(
        &prompt,
        1_000,
        &[
            labkit::transcript::fake::FakeStep { thinking: 70, output: 90, commands: vec![format!("cd \"{}\" && ./lab begin {token}", labkit::util::slashed(&work))], at_ms: 2_000 },
            labkit::transcript::fake::FakeStep { thinking: 30, output: 40, commands: vec!["./lab end usual".into()], at_ms: 3_000 },
        ],
    );
    let elsewhere = root.join("somewhere-else.jsonl");
    std::fs::write(&elsewhere, &fake).unwrap();
    let (code, out, err) = lab(&["close", "--chain", "bin1", "--transcript", elsewhere.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("measured: yes") && out.contains("thinking tokens 100") && out.contains("FAKE TRANSCRIPT"), "{out}");
    let (code, out, err) = lab(&["report", "--all"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("1 chain(s), 1 round(s) begun, 1 closed, 1 measured"), "{out}");
    assert!(results.join("live-results.tsv").is_file() && results.join("live-results.txt").is_file());
    assert_eq!(lab(&["report"]).0, 1);
    assert_eq!(lab(&["report", "--chain", "nobody"]).0, 1);
}
