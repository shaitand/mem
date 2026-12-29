// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Telling a memory command from an action (SPEC.md section 30.3; the
//! words are defined in section 4).
//!
//! Section 30.3: "A tool call is a memory command, not an action, when its
//! tool is one of this program's server tools or its command line is one
//! invocation of the program." Every other tool call is an action.
//!
//! The transcript reader marks each call of a reply with this test, and a
//! hook can use the same test before a tool call, so the two never
//! disagree. Nothing here judges, allows or refuses a call: it only names
//! which of the two it is.

use mem_types::Operation;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The prefix the packaged harness puts before the name of a tool that a
/// tool server gives: `mcp__<server>__<tool>`.
pub const SERVER_TOOL_PREFIX: &str = "mcp__";

/// What separates the parts of such a name.
pub const SERVER_TOOL_SEPARATOR: &str = "__";

/// The name of the program on the command line (section 30.3: `mem
/// <operation>`).
pub const PROGRAM_NAME: &str = "mem";

/// Which of the two a tool call is (section 4, "Action" and "Memory
/// command").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// A memory command: a server tool of this program, or one invocation
    /// of the program on a command line. The operation is given where the
    /// call names one of section 30.3.
    Command(Option<Operation>),
    /// Something the model does in the world: any other tool call.
    Action,
}

impl CallKind {
    /// Whether the call is a memory command.
    pub fn is_command(self) -> bool {
        matches!(self, CallKind::Command(_))
    }

    /// Whether the call is an action.
    pub fn is_action(self) -> bool {
        matches!(self, CallKind::Action)
    }
}

/// The test of section 30.3, with the names it goes by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallTest {
    /// The names the tool server may be registered under. Empty means any
    /// server: a tool named `mem_<operation>` is then this program's
    /// whichever server gives it.
    pub servers: Vec<String>,
    /// The names the program goes by on a command line, without `.exe`.
    pub programs: Vec<String>,
    /// The tools that run a command line (the configuration's
    /// `command_tools`, section 30.4).
    pub command_tools: Vec<String>,
    /// The arguments of such a tool that hold the command line.
    pub command_args: Vec<String>,
}

impl Default for CallTest {
    /// The test for the packaged harness: any server, the program `mem`,
    /// the shell tools `Bash` and `PowerShell`, the argument `command`.
    fn default() -> Self {
        CallTest {
            servers: Vec::new(),
            programs: vec![PROGRAM_NAME.to_owned()],
            command_tools: vec!["Bash".to_owned(), "PowerShell".to_owned()],
            command_args: vec!["command".to_owned()],
        }
    }
}

impl CallTest {
    /// The test with the configuration's `command_tools` (section 30.4) in
    /// place of the packaged harness's shell tools.
    pub fn with_command_tools(command_tools: &[String]) -> Self {
        CallTest {
            command_tools: command_tools.to_vec(),
            ..CallTest::default()
        }
    }

    /// Which of the two a tool call is, from the tool's name and its
    /// arguments (section 30.3).
    pub fn kind_of(&self, tool: &str, input: &Value) -> CallKind {
        if let Some(operation) = self.server_tool(tool) {
            return CallKind::Command(Some(operation));
        }
        if self.command_tools.iter().any(|name| name == tool) {
            for arg in &self.command_args {
                if let Some(line) = input.get(arg).and_then(Value::as_str) {
                    return match self.invocation(line) {
                        Some(operation) => CallKind::Command(operation),
                        None => CallKind::Action,
                    };
                }
            }
        }
        CallKind::Action
    }

    /// The operation a tool name gives, when the tool is one of this
    /// program's server tools: `mem_<operation>` for one of the model's
    /// operations, bare or behind the harness's `mcp__<server>__` prefix.
    pub fn server_tool(&self, tool: &str) -> Option<Operation> {
        let name = match tool.strip_prefix(SERVER_TOOL_PREFIX) {
            None => tool,
            Some(rest) => {
                let (server, name) = rest.rsplit_once(SERVER_TOOL_SEPARATOR)?;
                if !self.servers.is_empty() && !self.servers.iter().any(|s| s == server) {
                    return None;
                }
                name
            }
        };
        Operation::ALL
            .into_iter()
            .find(|op| op.tool_name().as_deref() == Some(name))
    }

    /// Whether a command line is one invocation of the program, and the
    /// operation it names where it names one.
    ///
    /// `None`: it is not one invocation (it runs something else, or more
    /// than one command). `Some(None)`: one invocation whose first argument
    /// is not an operation of section 30.3 (`mem --help`). `Some(Some(op))`:
    /// one invocation of that operation.
    ///
    /// One invocation is a single simple command. A line with a command
    /// separator (`;`, `|`, `&`, a line break), a group or sub-shell, or a
    /// command substitution outside single quotes is not one. Assignments
    /// before the command (`MEM_SESSION=s mem look e1`) and PowerShell's
    /// call operator (`& "C:\tools\mem.exe" look e1`) are allowed. The text
    /// is only read, never run.
    pub fn invocation(&self, line: &str) -> Option<Option<Operation>> {
        let line = line.trim();
        let line = match line.strip_prefix('&') {
            // The call operator must stand apart from the program.
            Some(rest) if rest.starts_with([' ', '\t']) => rest.trim_start(),
            Some(_) => return None,
            None => line,
        };
        let words = simple_command(line)?;
        let mut words = words
            .into_iter()
            .skip_while(|word| word.bare && is_assignment(&word.text));
        let program = words.next()?;
        if !self.is_program(&program.text) {
            return None;
        }
        Some(
            words
                .next()
                .and_then(|word| Operation::from_name(&word.text)),
        )
    }

    /// Whether a command word is the program: its file name, without
    /// `.exe`, is one of the program's names, whatever the case of the
    /// letters.
    fn is_program(&self, word: &str) -> bool {
        let file = word.rsplit(['/', '\\']).next().unwrap_or(word);
        let stem = match file.len().checked_sub(4) {
            Some(cut) if file.is_char_boundary(cut) && file[cut..].eq_ignore_ascii_case(".exe") => {
                &file[..cut]
            }
            _ => file,
        };
        !stem.is_empty() && self.programs.iter().any(|p| p.eq_ignore_ascii_case(stem))
    }
}

/// One word of a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Word {
    /// The word with its quotes taken off.
    text: String,
    /// Whether the word began outside quotes.
    bare: bool,
}

/// Whether a word is an assignment before a command: `NAME=value`.
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            let mut chars = name.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

/// The words of a line that is a single simple command, or `None` when the
/// line is anything more.
fn simple_command(line: &str) -> Option<Vec<Word>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut quote = Quote::None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Quote::Single => {
                if c == '\'' {
                    quote = Quote::None;
                } else if let Some(w) = word.as_mut() {
                    w.text.push(c);
                }
            }
            Quote::Double => match c {
                '"' => quote = Quote::None,
                // A substitution runs another command even inside double
                // quotes.
                '`' => return None,
                '$' if chars.peek() == Some(&'(') => return None,
                '\\' if matches!(chars.peek(), Some('"' | '\\')) => {
                    if let (Some(w), Some(escaped)) = (word.as_mut(), chars.next()) {
                        w.text.push(escaped);
                    }
                }
                _ => {
                    if let Some(w) = word.as_mut() {
                        w.text.push(c);
                    }
                }
            },
            Quote::None => match c {
                ';' | '|' | '&' | '\n' | '\r' | '`' | '(' | ')' => return None,
                ' ' | '\t' => {
                    if let Some(done) = word.take() {
                        words.push(done);
                    }
                }
                '\'' | '"' => {
                    quote = if c == '\'' {
                        Quote::Single
                    } else {
                        Quote::Double
                    };
                    word.get_or_insert(Word {
                        text: String::new(),
                        bare: false,
                    });
                }
                _ => word
                    .get_or_insert(Word {
                        text: String::new(),
                        bare: true,
                    })
                    .text
                    .push(c),
            },
        }
    }
    if quote != Quote::None {
        // A quote left open: the line is not a whole command.
        return None;
    }
    if let Some(done) = word.take() {
        words.push(done);
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test() -> CallTest {
        CallTest::default()
    }

    #[test]
    fn r30_3_a_server_tool_of_the_program_is_a_memory_command() {
        let t = test();
        // Every operation for the model is a tool mem_<operation>.
        let model_ops = [
            "write", "look", "search", "respond", "revise", "fade", "list", "pending", "rate",
            "amend", "index", "idle",
        ];
        for name in model_ops {
            let op = Operation::from_name(name).unwrap();
            let bare = format!("mem_{name}");
            let served = format!("mcp__mem__mem_{name}");
            let plugged = format!("mcp__plugin_memory_mem__mem_{name}");
            for tool in [bare, served, plugged] {
                assert_eq!(
                    t.kind_of(&tool, &json!({})),
                    CallKind::Command(Some(op)),
                    "{tool}"
                );
            }
        }
    }

    #[test]
    fn r30_3_any_other_tool_is_an_action() {
        let t = test();
        for tool in [
            "Read",
            "Edit",
            "Bash",
            "mcp__files__read",
            "mem_",
            "mem_open-turn",
            "mem_serve",
            "mcp__mem__open_turn",
            "mcp__mem_look",
            "memo_look",
            "",
        ] {
            assert_eq!(
                t.kind_of(tool, &json!({"file_path": "a.txt"})),
                CallKind::Action,
                "{tool}"
            );
        }
        // The operations of the harness and of the user are not tools.
        assert_eq!(t.server_tool("mem_close-turn"), None);
        assert_eq!(t.server_tool("mem_health"), None);
    }

    #[test]
    fn r30_3_a_named_server_is_the_only_one_whose_tools_are_the_programs() {
        let t = CallTest {
            servers: vec!["mem".to_owned()],
            ..CallTest::default()
        };
        assert_eq!(
            t.kind_of("mcp__mem__mem_look", &json!({"id": "e1"})),
            CallKind::Command(Some(Operation::Look))
        );
        assert_eq!(
            t.kind_of("mcp__other__mem_look", &json!({"id": "e1"})),
            CallKind::Action
        );
    }

    #[test]
    fn r30_3_a_command_line_that_is_one_invocation_of_the_program_is_a_memory_command() {
        let t = test();
        let lines = [
            ("mem look e12", Some(Operation::Look)),
            (
                "  mem  search --exact 'tide tables; moon'  ",
                Some(Operation::Search),
            ),
            ("mem.exe respond e3 used", Some(Operation::Respond)),
            ("/usr/local/bin/mem fade e9", Some(Operation::Fade)),
            ("C:\\tools\\MEM.EXE list", Some(Operation::List)),
            (
                "& \"C:\\Program Files\\mem\\mem.exe\" pending",
                Some(Operation::Pending),
            ),
            ("MEM_SESSION=s1 mem rate better", Some(Operation::Rate)),
            (
                "mem write --kind fact --gist \"a | b && c\"",
                Some(Operation::Write),
            ),
            (
                "mem write --kind fact --gist \"two\nlines\"",
                Some(Operation::Write),
            ),
            ("mem idle next", Some(Operation::Idle)),
            ("mem index notes/plan.md > out.txt", Some(Operation::Index)),
            ("mem --help", None),
            ("mem", None),
        ];
        for (line, op) in lines {
            assert_eq!(t.invocation(line), Some(op), "{line}");
            assert_eq!(
                t.kind_of("Bash", &json!({"command": line})),
                CallKind::Command(op),
                "{line}"
            );
            assert_eq!(
                t.kind_of("PowerShell", &json!({"command": line})),
                CallKind::Command(op),
                "{line}"
            );
        }
    }

    #[test]
    fn r30_3_a_command_line_that_is_more_than_one_invocation_is_an_action() {
        let t = test();
        let lines = [
            "mem look e12 && cargo test",
            "mem look e12; ls",
            "mem look e12 | head",
            "mem look e12 &",
            "mem look e12\nmem look e13",
            "cd src && mem look e12",
            "mem look $(cat id.txt)",
            "mem look `cat id.txt`",
            "mem write --gist \"$(cat secret)\"",
            "mem write --gist \"`date`\"",
            "(mem look e12)",
            "mem look 'e12",
            "&mem look e1",
            "echo mem look e12",
            "memo look e12",
            "mem2 look e12",
            "git status",
            "FOO=bar",
            "",
            "   ",
        ];
        for line in lines {
            assert_eq!(t.invocation(line), None, "{line:?}");
            assert_eq!(
                t.kind_of("Bash", &json!({"command": line})),
                CallKind::Action,
                "{line:?}"
            );
        }
    }

    #[test]
    fn r30_3_only_a_configured_command_tool_is_read_as_a_command_line() {
        let t = test();
        // The same text under a tool that runs no command line is an
        // action.
        assert_eq!(
            t.kind_of("Write", &json!({"command": "mem look e1"})),
            CallKind::Action
        );
        // A command tool with no command line is an action.
        assert_eq!(t.kind_of("Bash", &json!({})), CallKind::Action);
        assert_eq!(t.kind_of("Bash", &json!({"command": 7})), CallKind::Action);
        assert_eq!(t.kind_of("Bash", &json!("mem look e1")), CallKind::Action);
        // The configuration's own list takes the place of the default.
        let other = CallTest::with_command_tools(&["Shell".to_owned()]);
        assert_eq!(
            other.kind_of("Shell", &json!({"command": "mem list"})),
            CallKind::Command(Some(Operation::List))
        );
        assert_eq!(
            other.kind_of("Bash", &json!({"command": "mem list"})),
            CallKind::Action
        );
    }

    #[test]
    fn r4_4_an_action_is_a_tool_call_that_is_not_a_memory_command() {
        assert!(CallKind::Action.is_action());
        assert!(!CallKind::Action.is_command());
        assert!(CallKind::Command(None).is_command());
        assert!(!CallKind::Command(Some(Operation::Look)).is_action());
    }
}
