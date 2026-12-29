// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem idle drive` (SPEC.md sections 17 and 32.2): runs a harness
//! headless so that a model makes the idle pass with the memory's tools.
//! It is what `idle_command` is set to by a user who wants the pass made
//! by a model at the end of each session, and it spends that user's own
//! model use: nothing sets it unasked.
//!
//! The harness is started only when a pass is due. The session it runs
//! is marked, so that the end of that session starts no pass of its own.

use crate::client::{Caller, Client};
use crate::home::Home;
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Set, for the harness this command runs and everything under it, to
/// say that the session is an idle pass being driven. The hook for the
/// end of such a session starts no `idle_command`.
pub const DRIVER_ENV: &str = "MEM_IDLE_DRIVER";

/// The packaged harness, headless, allowed the memory's tools and no
/// others. The prompt is added as its last argument. The option that
/// names the tools takes every word after it that is no option, so it
/// does not come last: the prompt would be read as one more tool.
pub const PACKAGED: [&str; 4] = ["claude", "--allowedTools", "mcp__plugin_mem_mem", "-p"];

/// What the model is asked to do.
pub const PROMPT: &str = "Make the memory's idle pass now, and do nothing else. \
Call the memory's idle tool with cmd begin; if it is refused, stop. \
Then call it with cmd next, again and again, and consider what each review shows. \
Where an episode holds a lesson worth keeping, write it with the memory's write tool and name the episode's turn among its sources, as the review prints it (such as t12). \
Revise an element that is wrong or out of date. Merge two that say the same thing. Keep one as a standing concern with cmd keep where it must not fade. Doing nothing with a review is an honest answer. \
When the tool says every place has been reviewed, call it with cmd end, and stop.";

/// Whether this process runs under a driven idle pass.
pub fn driven() -> bool {
    std::env::var_os(DRIVER_ENV).is_some_and(|value| !value.is_empty())
}

/// The words of a command line as a shell would split them where it
/// matters here: at white space, with `"…"` keeping what is inside it
/// together. Nothing else is special; a `\` is a letter of a path.
pub fn words_of(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut begun = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                begun = true;
            }
            c if c.is_whitespace() && !quoted => {
                if begun {
                    words.push(std::mem::take(&mut word));
                    begun = false;
                }
            }
            c => {
                word.push(c);
                begun = true;
            }
        }
    }
    if begun {
        words.push(word);
    }
    words
}

/// The harness to run: the packaged one, or the words after `--`.
fn harness(words: &[String]) -> Result<Vec<String>, String> {
    match words.split_first() {
        None => Ok(PACKAGED.iter().map(|word| (*word).to_owned()).collect()),
        Some((first, rest)) if first == "--" && !rest.is_empty() => Ok(rest.to_vec()),
        _ => Err(
            "mem idle drive [-- PROGRAM [ARGUMENT]...]: the program that runs a model headless, the prompt added as its last argument"
                .to_owned(),
        ),
    }
}

/// Whether a pass can start now; the reason where it cannot.
fn due(home: &Home) -> Result<Option<String>, String> {
    let wait = Duration::from_millis(home.config.serve_wait);
    let mut client = Client::connect(home, wait, None)
        .map_err(|error| format!("the store process could not be reached: {error}"))?;
    let outcome = client.ask(&Caller::default(), "idle", json!({ "cmd": "due" }));
    client.bye();
    match outcome {
        Err(error) => Err(format!("the store process could not be reached: {error}")),
        Ok(Err(refusal)) => Err(format!("{}: {}", refusal.code.as_str(), refusal.message)),
        Ok(Ok(result)) => Ok(match result["due"].as_bool() {
            Some(true) => None,
            _ => Some(
                result["why"]
                    .as_str()
                    .unwrap_or("the store did not say")
                    .to_owned(),
            ),
        }),
    }
}

/// Ends a pass the harness left open, so that the next one can start.
fn end_left_open(home: &Home) {
    let wait = Duration::from_millis(home.config.serve_wait);
    if let Ok(mut client) = Client::connect(home, wait, None) {
        // Refused with `no_pass` where the model ended it, as it should.
        let _ = client.ask(&Caller::default(), "idle", json!({ "cmd": "end" }));
        client.bye();
    }
}

/// `mem idle drive`: the words after `drive`. Gives the exit code.
pub fn run(words: &[String]) -> i32 {
    // A driven pass drives no pass.
    if driven() {
        return 0;
    }
    let harness = match harness(words) {
        Ok(harness) => harness,
        Err(usage) => {
            eprintln!("{usage}");
            return 2;
        }
    };
    let home = match Home::from_env() {
        Ok(home) => home,
        Err(message) => {
            eprintln!("mem idle drive: {message}");
            return 2;
        }
    };
    match due(&home) {
        Err(message) => {
            eprintln!("mem idle drive: {message}");
            return 2;
        }
        Ok(Some(why)) => {
            // No model is run for a pass that cannot start.
            println!("no idle pass is due: {why}");
            return 0;
        }
        Ok(None) => {}
    }
    let (program, arguments) = match harness.split_first() {
        Some(split) => split,
        None => return 2,
    };
    let status = Command::new(program)
        .args(arguments)
        .arg(PROMPT)
        .env(DRIVER_ENV, "1")
        .stdin(Stdio::null())
        .status();
    end_left_open(&home);
    match status {
        Ok(status) if status.success() => 0,
        Ok(status) => {
            eprintln!("mem idle drive: {program} ended with {status}");
            1
        }
        Err(error) => {
            eprintln!("mem idle drive: {program} could not be started: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r32_2_a_command_line_is_split_at_white_space_and_quotes_keep_a_path_whole() {
        assert_eq!(words_of("mem idle drive"), ["mem", "idle", "drive"]);
        assert_eq!(
            words_of(r#"mem idle drive -- "C:\Program Files\x\claude.exe" -p  --flag"#),
            [
                "mem",
                "idle",
                "drive",
                "--",
                r"C:\Program Files\x\claude.exe",
                "-p",
                "--flag"
            ]
        );
        assert_eq!(words_of(r#"a "" b"#), ["a", "", "b"]);
        assert_eq!(words_of("  \t "), Vec::<String>::new());
        // A quote left open keeps the rest together.
        assert_eq!(words_of(r#"a "b c"#), ["a", "b c"]);
    }

    #[test]
    fn r32_2_the_harness_is_the_packaged_one_or_the_words_after_two_dashes() {
        assert_eq!(harness(&[]).unwrap(), PACKAGED);
        let own: Vec<String> = ["--", "runner", "--quiet"].map(str::to_owned).to_vec();
        assert_eq!(harness(&own).unwrap(), ["runner", "--quiet"]);
        assert!(harness(&["--".to_owned()]).is_err());
        assert!(harness(&["runner".to_owned()]).is_err());
        // The packaged harness is allowed the memory's tools and no others.
        assert!(PACKAGED.contains(&"--allowedTools"));
        // The prompt follows an option that takes no word, not the list
        // of tools, or it would be read as a tool.
        assert_eq!(PACKAGED.last(), Some(&"-p"));
        assert!(PROMPT.contains("cmd begin") && PROMPT.contains("cmd end"));
    }
}
