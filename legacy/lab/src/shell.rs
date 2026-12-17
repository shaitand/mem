// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Reading the `./lab` calls out of a shell command as the transcript holds
//! it (the Bash tool's `input.command`). This is a reader of ordinary
//! commands, not a shell: it splits at `;`, `&&`, `||`, `|` and line ends,
//! honours quotes, drops redirections, and does not expand variables.

/// One call of the lab command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabCall {
    /// `begin`, `world`, `end`, `mem`, or whatever word followed `./lab`
    /// (lower-cased); empty when nothing did.
    pub verb: String,
    /// The words after the verb, quotes removed.
    pub args: Vec<String>,
}

fn segments(cmd: &str) -> Vec<Vec<String>> {
    let cs: Vec<char> = cmd.chars().collect();
    let mut segs: Vec<Vec<String>> = Vec::new();
    let mut seg: Vec<String> = Vec::new();
    let mut tok = String::new();
    let mut has_tok = false; // a token is open (it may be empty: "")
    let mut redirect = false; // the open token is a redirection
    let mut drop_next = false; // the next token is the target of a redirection

    fn end_tok(seg: &mut Vec<String>, tok: &mut String, has_tok: &mut bool, redirect: &mut bool, drop_next: &mut bool) {
        if !*has_tok {
            return;
        }
        if *redirect {
            // `>` or `2>` alone: the file name is the next token.
            *drop_next = tok.ends_with('>') || tok.ends_with('<');
        } else if *drop_next {
            *drop_next = false;
        } else {
            seg.push(std::mem::take(tok));
        }
        tok.clear();
        *has_tok = false;
        *redirect = false;
    }

    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        match c {
            '\'' => {
                has_tok = true;
                i += 1;
                while i < cs.len() && cs[i] != '\'' {
                    tok.push(cs[i]);
                    i += 1;
                }
            }
            '"' => {
                has_tok = true;
                i += 1;
                while i < cs.len() && cs[i] != '"' {
                    if cs[i] == '\\' && i + 1 < cs.len() && matches!(cs[i + 1], '"' | '\\' | '$' | '`') {
                        i += 1;
                    }
                    tok.push(cs[i]);
                    i += 1;
                }
            }
            '\\' => {
                if i + 1 < cs.len() {
                    if cs[i + 1] != '\n' {
                        has_tok = true;
                        tok.push(cs[i + 1]);
                    }
                    i += 1;
                }
            }
            '>' | '<' => {
                has_tok = true;
                redirect = true;
                tok.push(c);
            }
            '&' if redirect && tok.ends_with('>') => tok.push(c),
            '&' if cs.get(i + 1) == Some(&'>') => {
                end_tok(&mut seg, &mut tok, &mut has_tok, &mut redirect, &mut drop_next);
                has_tok = true;
                redirect = true;
                tok.push(c);
            }
            ' ' | '\t' | '\r' => end_tok(&mut seg, &mut tok, &mut has_tok, &mut redirect, &mut drop_next),
            ';' | '\n' | '|' | '&' | '(' | ')' | '`' => {
                end_tok(&mut seg, &mut tok, &mut has_tok, &mut redirect, &mut drop_next);
                drop_next = false;
                if !seg.is_empty() {
                    segs.push(std::mem::take(&mut seg));
                }
            }
            _ => {
                has_tok = true;
                tok.push(c);
            }
        }
        i += 1;
    }
    end_tok(&mut seg, &mut tok, &mut has_tok, &mut redirect, &mut drop_next);
    if !seg.is_empty() {
        segs.push(seg);
    }
    segs
}

fn is_assignment(t: &str) -> bool {
    match t.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.chars().next().map_or(true, |c| c.is_ascii_digit())
        }
        None => false,
    }
}

fn base_name(t: &str) -> &str {
    t.rsplit(|c| c == '/' || c == '\\').next().unwrap_or(t)
}

/// Every call of the lab command in a shell command, in order. A call is a
/// simple command whose first word is `lab` (as `./lab`, `lab` or a path
/// ending in `/lab`), after any variable assignments and words such as `do`,
/// `then`, `sh` or `time`.
pub fn lab_calls(command: &str) -> Vec<LabCall> {
    let mut out = Vec::new();
    for seg in segments(command) {
        let mut k = 0;
        while k < seg.len()
            && (is_assignment(&seg[k])
                || matches!(seg[k].as_str(), "do" | "then" | "else" | "time" | "exec" | "sh" | "bash" | "{" | "!" | "if" | "while" | "until"))
        {
            k += 1;
        }
        let Some(first) = seg.get(k) else { continue };
        let base = base_name(first).to_ascii_lowercase();
        let mut rest = &seg[k + 1..];
        if base == "lab.exe" && rest.first().map(|s| s.as_str()) == Some("model") {
            // The binary called without the wrapper: `lab.exe model <chain> ...`.
            rest = rest.get(2..).unwrap_or(&[]);
        } else if base != "lab" {
            continue;
        }
        out.push(LabCall {
            verb: rest.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default(),
            args: rest.iter().skip(1).cloned().collect(),
        });
    }
    out
}

/// An element id as a model may write it: `7`, `#7`, `[7]`, `id=7`.
pub fn parse_id(s: &str) -> Option<usize> {
    let t = s.trim().trim_start_matches("id=").trim_matches(|c| matches!(c, '#' | '[' | ']' | ',' | '.' | ':'));
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// The source ids of a `mem write` call: what follows each `--source` (or
/// `--sources`), separated by commas or spaces.
pub fn source_ids(args: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < args.len() {
        let a = args[k].as_str();
        let inline = a.strip_prefix("--sources=").or_else(|| a.strip_prefix("--source="));
        if let Some(v) = inline {
            out.extend(v.split(|c: char| c == ',' || c.is_whitespace()).filter_map(parse_id));
        } else if a == "--source" || a == "--sources" {
            if let Some(v) = args.get(k + 1) {
                out.extend(v.split(|c: char| c == ',' || c.is_whitespace()).filter_map(parse_id));
                k += 1;
            }
        }
        k += 1;
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(verb: &str, args: &[&str]) -> LabCall {
        LabCall { verb: verb.to_string(), args: args.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn finds_a_plain_call() {
        assert_eq!(lab_calls("./lab world publish AD-4051 sealed"), vec![call("world", &["publish", "AD-4051", "sealed"])]);
        assert_eq!(lab_calls("lab end usual"), vec![call("end", &["usual"])]);
        assert_eq!(lab_calls("./lab"), vec![call("", &[])]);
    }

    #[test]
    fn finds_calls_after_cd_and_in_chains() {
        let c = "cd \"C:/Users/x/lab/w/c2\" && ./lab begin rtabc; ./lab world help | head -5\n./lab mem look 3 || echo no";
        assert_eq!(
            lab_calls(c),
            vec![call("begin", &["rtabc"]), call("world", &["help"]), call("mem", &["look", "3"])]
        );
    }

    #[test]
    fn honours_quotes_and_drops_redirections() {
        let c = "./lab mem respond 4 declined \"refused; use 'sealed' && wait\" 2>&1 > out.txt";
        assert_eq!(lab_calls(c), vec![call("mem", &["respond", "4", "declined", "refused; use 'sealed' && wait"])]);
        let c = "./lab mem write fact 'the bay is B-12' --cues \"bay staging\" 2>/dev/null &> log";
        assert_eq!(lab_calls(c), vec![call("mem", &["write", "fact", "the bay is B-12", "--cues", "bay staging"])]);
    }

    #[test]
    fn ignores_what_is_not_a_call() {
        assert!(lab_calls("echo ./lab world publish X sealed").is_empty());
        assert!(lab_calls("cat lab; ls -la; grep lab notes.md").is_empty());
        assert!(lab_calls("./labs world x; ./lab.sh y").is_empty());
    }

    #[test]
    fn accepts_prefixes_and_paths() {
        assert_eq!(lab_calls("FOO=1 time ./lab world batch"), vec![call("world", &["batch"])]);
        assert_eq!(lab_calls("for m in a b; do ./lab world verify $m; done").len(), 1);
        assert_eq!(lab_calls("\"C:/x/lab/w/c2/lab\" end better"), vec![call("end", &["better"])]);
        assert_eq!(
            lab_calls("C:/t/release/lab.exe model other world publish B-1 bulk"),
            vec![call("world", &["publish", "B-1", "bulk"])]
        );
    }

    #[test]
    fn ids_and_sources() {
        assert_eq!(parse_id("7"), Some(7));
        assert_eq!(parse_id("#7"), Some(7));
        assert_eq!(parse_id("[12]"), Some(12));
        assert_eq!(parse_id("id=3"), Some(3));
        assert_eq!(parse_id("seven"), None);
        assert_eq!(parse_id("-1"), None);
        let a: Vec<String> =
            ["write", "fact", "x", "--source", "3", "--cues", "a b", "--sources=4,5", "--source", "6 7"].iter().map(|s| s.to_string()).collect();
        assert_eq!(source_ids(&a), vec![3, 4, 5, 6, 7]);
    }
}
