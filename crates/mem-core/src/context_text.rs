// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The context text of a turn (SPEC.md section 7.1).
//!
//! The context text has two parts: the input text the turn was opened with,
//! cut to `CTX_INPUT` characters, and the action text of the last
//! `CTX_ACTIONS` actions of the present turn, each the tool's name and its
//! scalar argument values, cut to `CTX_ACTION` characters.
//!
//! Nothing this program printed can enter it: before text is taken in, and
//! before any cut, every framed block is removed, each opening marker through
//! the next closing marker (section 23, rule 10). An invocation of this
//! program inside another command line is cut out, and so is any text the
//! configuration lists under `context_strip`. Memory commands, results of
//! actions, thinking and prose never reach this module: the caller passes
//! only the input text and the turn's actions.

use crate::frames::{CLOSE_MARKER, FrameKind, OPEN_PREFIX, cut_chars};
use mem_types::{ActionRecord, Config};

/// The name of this program on a command line (section 30.3: every
/// operation is `mem <operation>`).
pub const PROGRAM_NAME: &str = "mem";

/// The two parts of the context text (section 7.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextText {
    /// The input text, cleaned and cut to `CTX_INPUT` characters.
    pub input: String,
    /// The action text: one line per action, oldest first, each cleaned and
    /// cut to `CTX_ACTION` characters.
    pub action: String,
}

impl ContextText {
    /// Both parts as one text, the input first, for the rules that read the
    /// context text as a whole (the identifying words of section 6.4).
    pub fn whole(&self) -> String {
        match (self.input.is_empty(), self.action.is_empty()) {
            (false, false) => format!("{}\n{}", self.input, self.action),
            (false, true) => self.input.clone(),
            (true, _) => self.action.clone(),
        }
    }
}

/// Where the first opening marker of any kind starts in `text` at or after
/// `from`, and where it ends.
fn find_open(text: &str, from: usize) -> Option<(usize, usize)> {
    let mut at = from;
    while let Some(found) = text[at..].find(OPEN_PREFIX) {
        let start = at + found;
        let after = start + OPEN_PREFIX.len();
        for kind in FrameKind::ALL {
            let word = kind.as_str();
            if text[after..].starts_with(word) && text[after + word.len()..].starts_with('>') {
                return Some((start, after + word.len() + 1));
            }
        }
        at = after;
    }
    None
}

/// One pass of [`strip_frames`]: whether anything was removed, and the text
/// left.
fn strip_frames_once(text: &str) -> (bool, String) {
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    let mut removed = false;
    while let Some((start, open_end)) = find_open(text, at) {
        match text[open_end..].find(CLOSE_MARKER) {
            Some(close) => {
                out.push_str(&text[at..start]);
                at = open_end + close + CLOSE_MARKER.len();
                removed = true;
            }
            // An opening marker with no closing marker is left as text; no
            // later opening marker has one either.
            None => break,
        }
    }
    out.push_str(&text[at..]);
    (removed, out)
}

/// `text` with every framed block removed: each opening marker, wherever it
/// stands, through the next closing marker. An opening marker with no
/// closing marker is left as text (section 7.1). The removal is repeated
/// until nothing is left to remove, so that the text on either side of a
/// removed block cannot join into a new one.
pub fn strip_frames(text: &str) -> String {
    let mut current = text.to_owned();
    loop {
        let (removed, next) = strip_frames_once(&current);
        if !removed {
            return next;
        }
        current = next;
    }
}

/// `text` with every text the configuration lists under `context_strip`
/// removed (section 7.1). An empty entry removes nothing.
pub fn strip_listed(text: &str, strips: &[String]) -> String {
    let mut out = text.to_owned();
    for strip in strips {
        if !strip.is_empty() && out.contains(strip.as_str()) {
            out = out.replace(strip.as_str(), "");
        }
    }
    out
}

/// One command of a command line, with the separator that follows it.
struct Segment<'a> {
    text: &'a str,
    separator: &'a str,
}

/// Splits a command line into its commands at `;`, `&`, `&&`, `|`, `||` and
/// line breaks that stand outside quotes.
fn command_segments(line: &str) -> Vec<Segment<'_>> {
    let bytes = line.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' && q == b'"' {
                    i += 1;
                } else if b == q {
                    quote = None;
                }
                i += 1;
            }
            None => match b {
                b'\'' | b'"' => {
                    quote = Some(b);
                    i += 1;
                }
                b'\\' => i += 2,
                b';' | b'&' | b'|' | b'\n' | b'\r' => {
                    let mut end = i + 1;
                    if (b == b'&' || b == b'|') && bytes.get(end) == Some(&b) {
                        end += 1;
                    }
                    segments.push(Segment {
                        text: &line[start..i],
                        separator: &line[i..end],
                    });
                    start = end;
                    i = end;
                }
                _ => i += 1,
            },
        }
    }
    // Separators are ASCII, so `start` is on a character boundary; a
    // backslash at the very end can leave `i` one past the end.
    segments.push(Segment {
        text: &line[start.min(line.len())..],
        separator: "",
    });
    segments
}

/// Whether a command word names this program: `mem`, with or without a
/// folder before it, quotes around it or `.exe` after it.
fn is_program_word(word: &str) -> bool {
    let word = word.trim_matches(|c| c == '"' || c == '\'');
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    stem == PROGRAM_NAME
}

/// Whether a word is a variable assignment that may stand before a command
/// (`NAME=value`).
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// Whether one command of a command line is an invocation of this program.
fn is_invocation(segment: &str) -> bool {
    segment
        .trim_start_matches(|c: char| c.is_whitespace() || c == '(')
        .split_whitespace()
        .find(|word| !is_assignment(word))
        .is_some_and(is_program_word)
}

/// A command line with every invocation of this program cut out of it
/// (section 7.1: memory commands and their arguments, the words of a query
/// included, are never part of the context text).
pub fn cut_invocations(line: &str) -> String {
    let segments = command_segments(line);
    if !segments.iter().any(|s| is_invocation(s.text)) {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut pending_separator = "";
    for segment in &segments {
        if is_invocation(segment.text) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(pending_separator);
        }
        out.push_str(segment.text);
        pending_separator = segment.separator;
    }
    out.trim().to_owned()
}

/// Whether a whole command line is one invocation of this program and
/// nothing else: such a tool call is a memory command, not an action
/// (section 30.3).
pub fn is_memory_command_line(line: &str) -> bool {
    let segments = command_segments(line);
    let mut commands = segments.iter().filter(|s| !s.text.trim().is_empty());
    match (commands.next(), commands.next()) {
        (Some(only), None) => is_invocation(only.text),
        _ => false,
    }
}

/// Text made fit to be taken into the context text, before any cut: framed
/// blocks removed, then the texts of `context_strip` (section 7.1).
pub fn clean(config: &Config, text: &str) -> String {
    strip_listed(&strip_frames(text), &config.context_strip)
}

/// The input-text part: the text the turn was opened with, cleaned, then
/// cut to its first `CTX_INPUT` characters (section 7.1, row 1).
pub fn input_part(config: &Config, input_text: &str) -> String {
    let cleaned = clean(config, input_text);
    let max = usize::try_from(config.ctx_input).unwrap_or(usize::MAX);
    cut_chars(&cleaned, max).to_owned()
}

/// The text of one action: the tool's name, then each scalar argument value
/// in the order the harness gave them, values only, separated by one space,
/// with no quoting added; cleaned, then cut to `CTX_ACTION` characters
/// (section 7.1, row 2). For a tool the configuration lists under
/// `command_tools`, invocations of this program are cut out of each value.
pub fn action_line(config: &Config, action: &ActionRecord) -> String {
    let is_command_tool = config.command_tools.contains(&action.name);
    let mut line = clean(config, &action.name);
    for arg in &action.args {
        let mut value = clean(config, &arg.value);
        if is_command_tool {
            value = cut_invocations(&value);
        }
        line.push(' ');
        line.push_str(&value);
    }
    let max = usize::try_from(config.ctx_action).unwrap_or(usize::MAX);
    cut_chars(&line, max).to_owned()
}

/// The action-text part: one line for each of the last `CTX_ACTIONS`
/// actions of the present turn, the action at the present point included,
/// oldest first (section 7.1, row 2). `actions` are the turn's actions in
/// order.
pub fn action_part(config: &Config, actions: &[ActionRecord]) -> String {
    let keep = usize::try_from(config.ctx_actions).unwrap_or(usize::MAX);
    let from = actions.len().saturating_sub(keep);
    actions[from..]
        .iter()
        .map(|action| action_line(config, action))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The context text of a point: the two parts of section 7.1, from the
/// turn's input text and the actions of the present turn so far.
pub fn context_text(config: &Config, input_text: &str, actions: &[ActionRecord]) -> ContextText {
    ContextText {
        input: input_part(config, input_text),
        action: action_part(config, actions),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::frame;
    use mem_types::{ActionArg, TurnNo};

    fn action(name: &str, values: &[&str]) -> ActionRecord {
        ActionRecord {
            turn: TurnNo(1),
            name: name.to_owned(),
            args: values
                .iter()
                .enumerate()
                .map(|(i, v)| ActionArg {
                    name: format!("a{i}"),
                    value: (*v).to_owned(),
                })
                .collect(),
            ..ActionRecord::default()
        }
    }

    #[test]
    fn r7_1_1_the_input_text_is_cut_to_its_first_ctx_input_characters() {
        let mut config = Config {
            ctx_input: 7,
            ..Config::default()
        };
        assert_eq!(input_part(&config, "Publish batch 7"), "Publish");
        config.ctx_input = 2000;
        assert_eq!(input_part(&config, "Publish batch 7"), "Publish batch 7");
    }

    #[test]
    fn r7_1_2_the_action_text_is_name_and_values_of_the_last_ctx_actions_each_cut() {
        let config = Config {
            ctx_actions: 2,
            ctx_action: 20,
            ..Config::default()
        };
        let actions = [
            action("Read", &["a.txt"]),
            action("world", &["submit", "--method direct-upload now"]),
            action("Edit", &["src/main.rs", "x"]),
        ];
        assert_eq!(
            action_part(&config, &actions),
            "world submit --metho\nEdit src/main.rs x"
        );
        assert_eq!(action_part(&config, &[]), "");
    }

    #[test]
    fn r7_1_3_what_this_program_printed_never_enters_the_context_text() {
        let config = Config::default();
        let printed = frame(FrameKind::Offered, &["e1 fact: secret gist".to_owned()]);
        let input = format!("Publish batch 7\n{printed}\nto the archive");
        let text = context_text(&config, &input, &[action("Bash", &[&printed, "ls"])]);
        assert_eq!(text.input, "Publish batch 7\n\nto the archive");
        assert_eq!(text.action, "Bash  ls");
        assert!(!text.whole().contains("secret"));
    }

    #[test]
    fn r7_1_4_an_invocation_of_this_program_is_cut_out_of_a_command_line() {
        assert_eq!(
            cut_invocations("cd build && mem search \"manifest checksum\" && ls -la"),
            "cd build && ls -la"
        );
        assert_eq!(
            cut_invocations("MEM_SESSION=s1 ./bin/mem.exe look e4; make"),
            "make"
        );
        assert_eq!(cut_invocations("mem pending"), "");
        assert_eq!(
            cut_invocations("echo 'mem search x; y'"),
            "echo 'mem search x; y'"
        );
        assert_eq!(
            cut_invocations("memcheck run | grep mem"),
            "memcheck run | grep mem"
        );

        let config = Config::default();
        let line = action_line(
            &config,
            &action("Bash", &["make && mem search \"query words\""]),
        );
        assert_eq!(line, "Bash make");
        // A tool that is not a command tool keeps its text.
        let kept = action_line(&config, &action("Write", &["mem search is a command"]));
        assert_eq!(kept, "Write mem search is a command");
    }

    #[test]
    fn r7_1_4_a_line_that_is_one_invocation_is_a_memory_command() {
        assert!(is_memory_command_line("mem search \"a b\""));
        assert!(is_memory_command_line("  /usr/local/bin/mem look e3 "));
        assert!(!is_memory_command_line("mem look e3 && ls"));
        assert!(!is_memory_command_line("ls"));
        assert!(!is_memory_command_line(""));
    }

    #[test]
    fn r7_1_7_text_listed_under_context_strip_is_left_out() {
        let config = Config {
            context_strip: vec!["<system-reminder>".to_owned(), String::new()],
            ..Config::default()
        };
        assert_eq!(
            input_part(&config, "<system-reminder>Publish batch 7"),
            "Publish batch 7"
        );
    }

    #[test]
    fn r7_1_8_every_framed_block_is_removed_before_any_cut() {
        let config = Config {
            ctx_input: 5,
            ..Config::default()
        };
        let input = "<memory look>\nlong stored text\n</memory>hello world";
        assert_eq!(input_part(&config, input), "hello");
        // Markers inside a line, and more than one block.
        assert_eq!(
            strip_frames("a<memory reply>x</memory>b<memory rate>y</memory>c"),
            "abc"
        );
        // The text on either side of a removed block cannot join into one.
        assert_eq!(
            strip_frames("<mem<memory idle>x</memory>ory offered>y</memory>z"),
            "z"
        );
    }

    #[test]
    fn r7_1_9_an_opening_marker_with_no_closing_marker_is_left_as_text() {
        assert_eq!(strip_frames("a <memory offered> b"), "a <memory offered> b");
        assert_eq!(strip_frames("a </memory> b"), "a </memory> b");
        // Not a marker of this program: left alone even with a closing one.
        assert_eq!(
            strip_frames("a <memory other> b </memory> c"),
            "a <memory other> b </memory> c"
        );
    }
}
