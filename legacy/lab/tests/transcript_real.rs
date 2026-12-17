// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The transcript reader against a real transcript: `tests/data/agent-real.jsonl`
//! is a copy of a sub-agent's transcript as Claude Code wrote it (an agent of
//! this project's own workflow; it was interrupted, which does not matter
//! here). The expected figures were taken from the file with grep.

mod common;

use labkit::transcript::{self, fake};
use std::path::PathBuf;

fn real() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/agent-real.jsonl")
}

#[test]
fn thinking_tokens_are_counted_once_per_message() {
    let t = transcript::read(&real()).unwrap();
    assert!(!t.fake);
    assert_eq!(t.bad_lines, 0);
    assert_eq!(t.lines, 58);
    // 13 lines of type assistant, 6 model messages.
    assert_eq!(t.steps.len(), 6);
    let thinking: Vec<u64> = t.steps.iter().map(|s| s.thinking.expect("every message has a figure")).collect();
    assert_eq!(thinking, vec![12, 0, 31787, 29, 114, 139]);
    assert_eq!(thinking.iter().sum::<u64>(), 32081);
    // Counting every line would give 64313: each message's usage is repeated
    // on each of its lines.
    let per_line = 12 * 3 + 31787 * 2 + 29 * 2 + 114 * 2 + 139 * 3;
    assert_eq!(per_line, 64313);
    assert_ne!(thinking.iter().sum::<u64>(), per_line);
    let output: Vec<u64> = t.steps.iter().map(|s| s.output).collect();
    assert_eq!(output, vec![404, 217, 32028, 396, 388, 580]);
    let input: Vec<u64> = t.steps.iter().map(|s| s.input).collect();
    assert_eq!(input, vec![57193, 78307, 82771, 114975, 115717, 118946]);
    assert!(t.steps.iter().all(|s| s.model == "claude-fable-5-2"));
    assert!(t.steps.iter().all(|s| s.msg_id.starts_with("msg_")));
}

#[test]
fn tool_calls_carry_their_commands() {
    let t = transcript::read(&real()).unwrap();
    let tools: Vec<Vec<&str>> = t.steps.iter().map(|s| s.calls.iter().map(|c| c.tool.as_str()).collect()).collect();
    assert_eq!(tools, vec![vec!["Read", "Grep"], vec!["Read"], vec!["Bash"], vec!["Bash"], vec!["Bash"], vec!["Read", "Read"]]);
    let cmd = t.steps[2].calls[0].command.as_deref().unwrap();
    assert!(cmd.starts_with("python --version 2>&1; python -c \"import numpy; print(numpy.__version__)\""));
    assert!(t.steps[0].calls[0].command.is_none());
    assert!(t.steps[0].calls[0].strings.iter().any(|s| s.ends_with("/rules.md")));
    // None of these is a call of the lab command.
    for s in &t.steps {
        for c in &s.calls {
            assert!(c.command.as_deref().map_or(true, |c| labkit::shell::lab_calls(c).is_empty()));
        }
    }
}

#[test]
fn the_opening_prompt_and_the_times() {
    let t = transcript::read(&real()).unwrap();
    // The attachment lines before it (background from the session that
    // started the agent) are not the prompt.
    assert!(t.opening.starts_with("[Workflow harness — user request]"));
    assert!(t.opening.contains("[Workflow harness — computed task]"));
    assert!(t.opening.contains("semantic layer of a memory"));
    assert!(!t.opening.contains("Suggestion. Choose simple scenarios"));
    assert!(!t.opening.contains("[Request interrupted by user]"));
    let at = |s: &str| labkit::util::parse_iso_ms(s).unwrap();
    assert_eq!(t.opening_ms, Some(at("2026-12-16T01:11:37.712Z")));
    assert_eq!(t.last_ms, Some(at("2026-12-16T01:18:58.134Z")));
    assert_eq!(t.elapsed_ms(), 440_422);
    // The first message: its input was complete with the second prompt line,
    // its last line is the Grep call.
    assert_eq!(t.steps[0].start_ms, Some(at("2026-12-16T01:11:37.713Z")));
    assert_eq!(t.steps[0].end_ms, Some(at("2026-12-16T01:11:42.321Z")));
    assert_eq!(t.steps[0].elapsed_ms(), 4608);
    // The long one: 31787 thinking tokens took about six minutes.
    assert_eq!(t.steps[2].end_ms, Some(at("2026-12-16T01:17:52.020Z")));
    assert!(t.steps[2].elapsed_ms() > 360_000 && t.steps[2].elapsed_ms() < 370_000);
}

#[test]
fn a_transcript_is_found_by_its_opening_prompt_only() {
    let dir = common::test_dir("find-by-opening");
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::copy(real(), dir.join("a/b/agent-real.jsonl")).unwrap();
    std::fs::copy(real(), dir.join("a/not-an-agent.jsonl")).unwrap();
    // In the opening prompt.
    let hits = transcript::find(&dir, "semantic layer of a memory");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].ends_with("agent-real.jsonl"));
    // Only in a later tool call, and in a tool's output: not a match.
    assert!(transcript::find(&dir, "numpy.__version__").is_empty());
    assert!(transcript::find(&dir, "Request interrupted by user").is_empty());
    assert!(transcript::find(&dir, "rt-no-such-token").is_empty());

    // A token that one instance was given, and that another quotes.
    let mine = fake::write("Run ./lab begin rtaaaa11112222 first.", 1_000, &[fake::FakeStep { thinking: 5, output: 9, commands: vec!["./lab begin rtaaaa11112222".into()], at_ms: 2_000 }]);
    let other = fake::write("Check the chain.", 1_500, &[fake::FakeStep { thinking: 7, output: 9, commands: vec!["grep rtaaaa11112222 log.tsv".into()], at_ms: 2_500 }])
        .replace("\"content\":\"ok\"", "\"content\":\"the token is rtaaaa11112222\"");
    assert!(other.contains("the token is rtaaaa11112222"));
    std::fs::write(dir.join("a/agent-mine.jsonl"), mine).unwrap();
    std::fs::write(dir.join("agent-other.jsonl"), other).unwrap();
    let hits = transcript::find(&dir, "rtaaaa11112222");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].ends_with("agent-mine.jsonl"));
}

#[test]
fn a_fake_transcript_says_so_and_reads_like_a_real_one() {
    let text = fake::write(
        "prompt with \"quotes\"\nand a token",
        10_000,
        &[
            fake::FakeStep { thinking: 100, output: 150, commands: vec!["./lab begin x".into()], at_ms: 12_000 },
            fake::FakeStep { thinking: 0, output: 20, commands: vec!["./lab world a".into(), "./lab world b".into()], at_ms: 15_000 },
        ],
    );
    let t = transcript::parse(std::path::Path::new("agent-x.jsonl"), &text, false);
    assert!(t.fake);
    assert_eq!(t.opening, "prompt with \"quotes\"\nand a token");
    assert_eq!(t.steps.len(), 2);
    // Each fake message is written on several lines, as a real one is, and
    // still counted once.
    assert_eq!(t.steps[0].thinking, Some(100));
    assert_eq!(t.steps[1].thinking, Some(0));
    assert_eq!(t.steps[1].calls.len(), 2);
    assert_eq!(t.steps[0].elapsed_ms(), 2_000);
    assert_eq!(t.steps[1].elapsed_ms(), 15_000 - 12_001);
    assert_eq!(t.elapsed_ms(), 5_001);
}

#[test]
fn a_message_without_a_thinking_figure_is_seen_as_such() {
    let text = fake::write("p", 0, &[fake::FakeStep { thinking: 3, output: 4, commands: vec!["ls".into()], at_ms: 5 }])
        .replace(",\"output_tokens_details\":{\"thinking_tokens\":3}", "");
    let t = transcript::parse(std::path::Path::new("agent-x.jsonl"), &text, false);
    assert_eq!(t.steps.len(), 1);
    assert_eq!(t.steps[0].thinking, None);
    assert_eq!(t.steps[0].output, 4);
    // A line cut short is skipped and counted.
    let cut = format!("{}{{\"type\":\"assistant\",\"mess", text);
    assert_eq!(transcript::parse(std::path::Path::new("agent-x.jsonl"), &cut, false).bad_lines, 1);
}
