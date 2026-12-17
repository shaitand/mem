// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Triggers (SPEC.md section 5.4).
//!
//! A trigger is identified by its type and pattern; elements that declare
//! the same trigger share one node. A declared trigger says where the
//! element may be called and carries no weight of its own. This module puts
//! patterns in normal form, finds or makes the trigger node, and says which
//! stored triggers fire at a point: a keyword in the input text, a path
//! written in the input text or carried by an action, a tool by name, a time
//! by round.
//!
//! Paths are handled by text alone: no link is followed and no file is
//! looked for.

use crate::context_text::strip_frames;
use crate::transaction::IdPool;
use mem_types::{
    ActionRecord, Config, ElementKind, ElementState, ErrorCode, IdKind, MemError, MemResult,
    NodeId, RoundNo, StoreResult, TriggerRow, TriggerSpec, TriggerType, Txn,
};
use std::collections::BTreeSet;

/// A trigger as a command gives it: a type and a pattern (section 30.3,
/// `triggers[]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerInput {
    /// The type.
    pub kind: TriggerType,
    /// The pattern as written.
    pub pattern: String,
}

/// Text in lower case with each run of white space made one space and none
/// at the ends: the form in which a keyword and the text it is looked for in
/// are compared.
pub fn fold_text(text: &str) -> String {
    text.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a path, with `/` as its separator, is absolute: it starts at a
/// root or at a drive.
fn root_of(path: &str) -> Option<(String, &str)> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &path[2..];
        if rest.is_empty() || rest.starts_with('/') {
            return Some((format!("{}/", &path[..2]), rest));
        }
        return None;
    }
    if let Some(rest) = path.strip_prefix("//") {
        return Some(("//".to_owned(), rest));
    }
    path.strip_prefix('/').map(|rest| ("/".to_owned(), rest))
}

/// The normal form of a path or of a glob (section 5.4, "Paths"): absolute,
/// taken against the session's working folder; `.` and `..` removed by text
/// alone; `/` as separator; and, where `windows` is set, in lower case, so
/// that paths are compared without regard to case. No link is followed and
/// no file is looked for. With no working folder a relative path stays
/// relative.
pub fn normal_path(path: &str, working_folder: Option<&str>, windows: bool) -> String {
    let path = path.trim().replace('\\', "/");
    let joined = match (root_of(&path), working_folder) {
        (Some(_), _) | (None, None) => path,
        (None, Some(folder)) => format!("{}/{}", folder.trim().replace('\\', "/"), path),
    };
    let (root, rest) = match root_of(&joined) {
        Some((root, rest)) => (root, rest.to_owned()),
        None => (String::new(), joined.clone()),
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let normal = format!("{root}{}", segments.join("/"));
    if windows {
        normal.to_lowercase()
    } else {
        normal
    }
}

/// Whether a glob in normal form matches a path in normal form: `*` within
/// one segment, `**` across segments, `?` one character of a segment.
/// Nothing else is special (section 5.4, "Paths"). A `**` segment also
/// matches no segment at all, so `a/**/b` matches `a/b`.
pub fn glob_match(glob: &str, path: &str) -> bool {
    let p: Vec<char> = glob.chars().collect();
    let s: Vec<char> = path.chars().collect();
    let (m, n) = (p.len(), s.len());
    // matches[i][j]: the glob from i matches the path from j.
    let mut matches = vec![vec![false; n + 1]; m + 1];
    matches[m][n] = true;
    for i in (0..m).rev() {
        for j in (0..=n).rev() {
            let here = match p[i] {
                '*' if p.get(i + 1) == Some(&'*') => {
                    let mut next = i + 2;
                    while p.get(next) == Some(&'*') {
                        next += 1;
                    }
                    let any = matches[next][j] || (j < n && matches[i][j + 1]);
                    let whole_segment = (i == 0 || p[i - 1] == '/') && p.get(next) == Some(&'/');
                    any || (whole_segment && matches[next + 1][j])
                }
                '*' => matches[i + 1][j] || (j < n && s[j] != '/' && matches[i][j + 1]),
                '?' => j < n && s[j] != '/' && matches[i + 1][j + 1],
                c => j < n && s[j] == c && matches[i + 1][j + 1],
            };
            matches[i][j] = here;
        }
    }
    matches[0][0]
}

/// Whether a character belongs to a word (section 6.4: letters, digits and
/// `_`).
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a keyword appears in a text as whole words, without regard to
/// case (section 5.4, row 1). Both must be in the form of [`fold_text`].
pub fn keyword_in(keyword: &str, folded_text: &str) -> bool {
    if keyword.is_empty() {
        return false;
    }
    let needs_start = keyword.chars().next().is_some_and(is_word_char);
    let needs_end = keyword.chars().next_back().is_some_and(is_word_char);
    let mut from = 0usize;
    while let Some(found) = folded_text[from..].find(keyword) {
        let start = from + found;
        let end = start + keyword.len();
        let free_before = !needs_start
            || !folded_text[..start]
                .chars()
                .next_back()
                .is_some_and(is_word_char);
        let free_after = !needs_end || !folded_text[end..].chars().next().is_some_and(is_word_char);
        if free_before && free_after {
            return true;
        }
        // Move on by one character.
        from = start
            + folded_text[start..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
    }
    false
}

/// The runs of non-space characters of a text that hold `/` or `\`: each is
/// a path (section 5.4, "Paths"). A run is given as it stands and also with
/// punctuation trimmed from its ends, so that a path at the end of a
/// sentence or between quotes is still found.
pub fn paths_in_text(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for run in text.split_whitespace() {
        if !(run.contains('/') || run.contains('\\')) {
            continue;
        }
        found.push(run.to_owned());
        let trimmed = run.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\''
                    | '`'
                    | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
            )
        });
        let trimmed = trimmed.strip_suffix('.').unwrap_or(trimmed);
        if trimmed != run && (trimmed.contains('/') || trimmed.contains('\\')) {
            found.push(trimmed.to_owned());
        }
    }
    found
}

/// The paths of an action, in normal form (section 5.4, "Paths"): the values
/// of the arguments the configuration names as path arguments of its tool
/// (`path_args`), and every run of non-space characters in its argument
/// values that holds `/` or `\`.
pub fn action_paths(
    config: &Config,
    action: &ActionRecord,
    working_folder: Option<&str>,
    windows: bool,
) -> BTreeSet<String> {
    let named = config.path_args_of(&action.name);
    let mut paths = BTreeSet::new();
    for arg in &action.args {
        if named.contains(&arg.name) && !arg.value.trim().is_empty() {
            paths.insert(normal_path(&arg.value, working_folder, windows));
        }
        for run in paths_in_text(&strip_frames(&arg.value)) {
            paths.insert(normal_path(&run, working_folder, windows));
        }
    }
    paths
}

/// The paths written in an input text, in normal form.
pub fn input_paths(text: &str, working_folder: Option<&str>, windows: bool) -> BTreeSet<String> {
    paths_in_text(text)
        .iter()
        .map(|run| normal_path(run, working_folder, windows))
        .collect()
}

/// The trigger a command names, in normal form (section 5.4): a keyword in
/// lower case with single spaces; a path or glob as [`normal_path`] gives
/// it; a tool name as written; a time as a round number. A pattern that is
/// empty, or a time that is not a round number, is refused with
/// `bad_argument`.
pub fn normal_spec(
    input: &TriggerInput,
    working_folder: Option<&str>,
    windows: bool,
) -> MemResult<TriggerSpec> {
    let pattern = input.pattern.trim();
    if pattern.is_empty() {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "a trigger needs a pattern",
        ));
    }
    Ok(match input.kind {
        TriggerType::Keyword => TriggerSpec::Keyword(fold_text(pattern)),
        TriggerType::Path => TriggerSpec::Path(normal_path(pattern, working_folder, windows)),
        TriggerType::Tool => TriggerSpec::Tool(pattern.to_owned()),
        TriggerType::Time => {
            let round: u64 = pattern.parse().map_err(|_| {
                MemError::refused(
                    ErrorCode::BadArgument,
                    format!("a time trigger is a round number, not {pattern:?}"),
                )
            })?;
            TriggerSpec::Time(RoundNo(round))
        }
    })
}

/// The node of the trigger with this type and pattern, made if no element
/// has declared it yet: elements that declare the same trigger share one
/// node (section 5.4).
pub fn find_or_make(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    spec: &TriggerSpec,
) -> MemResult<NodeId> {
    if let Some(row) = txn.trigger_by_spec(spec)? {
        return Ok(row.node);
    }
    let node = NodeId(ids.take(IdKind::Node)?);
    txn.put_trigger(&TriggerRow {
        node,
        spec: spec.clone(),
    })?;
    Ok(node)
}

/// Whether a path trigger fires for any of these paths: a glob by matching,
/// a document's path by equality (section 5.4). The paths are in normal
/// form.
pub fn path_fires(spec: &TriggerSpec, paths: &BTreeSet<String>) -> bool {
    match spec {
        TriggerSpec::Path(glob) => paths.iter().any(|path| glob_match(glob, path)),
        TriggerSpec::DocumentPath(path) => paths.contains(path),
        _ => false,
    }
}

/// The keyword and path triggers that fire at a prompt point: a keyword
/// that appears in the input text as whole words, a path trigger that
/// matches a path written in it (section 5.4, rows 1 and 2). `input_text`
/// is the turn's input text with framed blocks already removed.
pub fn fired_by_input(
    txn: &dyn Txn,
    input_text: &str,
    working_folder: Option<&str>,
    windows: bool,
) -> StoreResult<Vec<NodeId>> {
    let folded = fold_text(input_text);
    let paths = input_paths(input_text, working_folder, windows);
    let mut fired = Vec::new();
    for row in txn.triggers(Some(TriggerType::Keyword))? {
        if let TriggerSpec::Keyword(keyword) = &row.spec
            && keyword_in(keyword, &folded)
        {
            fired.push(row.node);
        }
    }
    if !paths.is_empty() {
        for row in txn.triggers(Some(TriggerType::Path))? {
            if path_fires(&row.spec, &paths) {
                fired.push(row.node);
            }
        }
    }
    fired.sort_unstable();
    fired.dedup();
    Ok(fired)
}

/// The path and tool triggers that fire at the point of an action: a path
/// trigger that matches one of the action's paths, a tool trigger that
/// equals its name (section 5.4, rows 2 and 3).
pub fn fired_by_action(
    txn: &dyn Txn,
    config: &Config,
    action: &ActionRecord,
    working_folder: Option<&str>,
    windows: bool,
) -> StoreResult<Vec<NodeId>> {
    let paths = action_paths(config, action, working_folder, windows);
    let mut fired = Vec::new();
    if !paths.is_empty() {
        for row in txn.triggers(Some(TriggerType::Path))? {
            if path_fires(&row.spec, &paths) {
                fired.push(row.node);
            }
        }
    }
    if let Some(row) = txn.trigger_by_spec(&TriggerSpec::Tool(action.name.clone()))? {
        fired.push(row.node);
    }
    fired.sort_unstable();
    fired.dedup();
    Ok(fired)
}

/// Whether a commitment's time trigger is due for it in round `now`: `now`
/// has reached the trigger's round and the trigger has not yet fired for
/// this element in this round (section 5.4, row 4; `time_fired` records the
/// round).
pub fn time_due(round: RoundNo, time_fired: Option<RoundNo>, now: RoundNo) -> bool {
    now >= round && time_fired.is_none_or(|fired| fired < now)
}

/// The time triggers that fire at the prompt point of a turn opened in
/// round `now` (section 5.4, row 4): those whose round has been reached and
/// that some commitment, live or kept as a trace, declares and has not yet
/// been shown for in this round. It fires in the first turn opened after
/// its round is reached, and then in the first turn opened in each later
/// round.
pub fn fired_by_time(txn: &dyn Txn, now: RoundNo) -> StoreResult<Vec<NodeId>> {
    let mut fired = Vec::new();
    for row in txn.triggers(Some(TriggerType::Time))? {
        let TriggerSpec::Time(round) = row.spec else {
            continue;
        };
        if now < round {
            continue;
        }
        for entry in txn.weights_to(row.node)? {
            let Some(element) = txn.element_node(entry.owner)? else {
                continue;
            };
            let waiting = element.kind == ElementKind::Commitment
                && (element.state.is_live() || element.state == ElementState::Pruned)
                && time_due(round, element.time_fired, now);
            if !waiting {
                continue;
            }
            let declares = txn
                .element_version(element.current)?
                .is_some_and(|version| version.triggers.contains(&row.node));
            if declares {
                fired.push(row.node);
                break;
            }
        }
    }
    fired.sort_unstable();
    Ok(fired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::World;
    use mem_types::{ActionArg, TurnNo};

    fn action(name: &str, args: &[(&str, &str)]) -> ActionRecord {
        ActionRecord {
            turn: TurnNo(1),
            name: name.to_owned(),
            args: args
                .iter()
                .map(|(n, v)| ActionArg {
                    name: (*n).to_owned(),
                    value: (*v).to_owned(),
                })
                .collect(),
            ..ActionRecord::default()
        }
    }

    #[test]
    fn r5_4_1_a_keyword_fires_on_whole_words_without_regard_to_case() {
        let text = fold_text("Please  PUBLISH\tbatch 7, then re-publish; unpublished stays");
        assert!(keyword_in("publish", &text));
        assert!(keyword_in("publish batch", &text));
        assert!(!keyword_in("publ", &text));
        assert!(!keyword_in("batch 70", &text));
        assert!(!keyword_in("unpublish", &text), "only a part of a word");
        assert!(!keyword_in("", &text));
        assert!(!keyword_in("publish", &fold_text("republishing")));
    }

    #[test]
    fn r5_4_2_a_path_trigger_fires_on_a_path_in_the_input_or_of_an_action() {
        let world = World::new();
        let mut ids = world.ids();
        let mut txn = world.begin();
        let glob = find_or_make(
            txn.as_mut(),
            &mut ids,
            &TriggerSpec::Path("/work/src/**/*.rs".into()),
        )
        .unwrap();
        let fired = fired_by_input(
            txn.as_ref(),
            "look at src/auth/login.rs.",
            Some("/work"),
            false,
        )
        .unwrap();
        assert_eq!(fired, vec![glob]);
        let none =
            fired_by_input(txn.as_ref(), "look at the login code", Some("/work"), false).unwrap();
        assert!(none.is_empty());
        let by_action = fired_by_action(
            txn.as_ref(),
            &world.config,
            &action("Read", &[("file_path", "src/main.rs")]),
            Some("/work"),
            false,
        )
        .unwrap();
        assert_eq!(by_action, vec![glob]);
        let other = fired_by_action(
            txn.as_ref(),
            &world.config,
            &action("Read", &[("file_path", "docs/main.md")]),
            Some("/work"),
            false,
        )
        .unwrap();
        assert!(other.is_empty());
    }

    #[test]
    fn r5_4_3_a_tool_trigger_fires_when_it_equals_the_name_of_the_action() {
        let world = World::new();
        let mut ids = world.ids();
        let mut txn = world.begin();
        let tool = find_or_make(txn.as_mut(), &mut ids, &TriggerSpec::Tool("Bash".into())).unwrap();
        let fired = fired_by_action(
            txn.as_ref(),
            &world.config,
            &action("Bash", &[]),
            None,
            false,
        )
        .unwrap();
        assert_eq!(fired, vec![tool]);
        let not = fired_by_action(
            txn.as_ref(),
            &world.config,
            &action("bash", &[]),
            None,
            false,
        )
        .unwrap();
        assert!(not.is_empty(), "a tool name is compared for equality");
    }

    #[test]
    fn r5_4_4_a_time_trigger_fires_once_its_round_is_reached_and_once_in_each_later_round() {
        assert!(!time_due(RoundNo(5), None, RoundNo(4)));
        assert!(time_due(RoundNo(5), None, RoundNo(5)));
        assert!(time_due(RoundNo(5), None, RoundNo(9)));
        assert!(!time_due(RoundNo(5), Some(RoundNo(5)), RoundNo(5)));
        assert!(time_due(RoundNo(5), Some(RoundNo(5)), RoundNo(6)));
    }

    #[test]
    fn r5_4_5_elements_that_declare_the_same_trigger_share_one_node() {
        let world = World::new();
        let mut ids = world.ids();
        let mut txn = world.begin();
        let spec = TriggerSpec::Keyword("publish".into());
        let a = find_or_make(txn.as_mut(), &mut ids, &spec).unwrap();
        let b = find_or_make(txn.as_mut(), &mut ids, &spec).unwrap();
        let c = find_or_make(txn.as_mut(), &mut ids, &TriggerSpec::Tool("publish".into())).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(txn.triggers(None).unwrap().len(), 2);
    }

    #[test]
    fn r5_4_paths_1_a_path_is_put_in_normal_form_by_text_alone() {
        assert_eq!(
            normal_path("src/./a/../b.rs", Some("/work"), false),
            "/work/src/b.rs"
        );
        assert_eq!(normal_path("/abs//x/", Some("/work"), false), "/abs/x");
        assert_eq!(
            normal_path("Src\\Main.RS", Some("C:\\Users\\Me"), true),
            "c:/users/me/src/main.rs"
        );
        assert_eq!(
            normal_path("Src/Main.rs", Some("/Work"), false),
            "/Work/Src/Main.rs"
        );
        assert_eq!(normal_path("D:\\x\\..\\y", Some("C:/w"), true), "d:/y");
        assert_eq!(normal_path("../../x", Some("/a"), false), "/x");
        assert_eq!(normal_path("a/b", None, false), "a/b");
    }

    #[test]
    fn r5_4_paths_2_the_paths_of_an_action_are_its_path_arguments_and_any_run_with_a_separator() {
        let config = Config::default();
        let paths = action_paths(
            &config,
            &action(
                "Bash",
                &[
                    ("command", "cat docs/guide.md && echo done"),
                    ("path", "notes.txt"),
                    ("other", "plain"),
                ],
            ),
            Some("/work"),
            false,
        );
        let expected: BTreeSet<String> = ["/work/docs/guide.md", "/work/notes.txt"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn r5_4_paths_3_in_input_text_a_run_with_a_separator_is_a_path() {
        let runs = paths_in_text("open src\\a.rs and \"lib/b.rs\", not plain.txt");
        assert!(runs.contains(&"src\\a.rs".to_owned()));
        assert!(runs.contains(&"lib/b.rs".to_owned()));
        assert!(!runs.iter().any(|r| r.contains("plain")));
    }

    #[test]
    fn r5_4_paths_4_a_glob_has_three_marks_and_nothing_else_is_special() {
        assert!(glob_match("/w/src/*.rs", "/w/src/a.rs"));
        assert!(
            !glob_match("/w/src/*.rs", "/w/src/x/a.rs"),
            "* stays in a segment"
        );
        assert!(glob_match("/w/**/*.rs", "/w/src/x/a.rs"));
        assert!(glob_match("/w/**/a.rs", "/w/a.rs"), "** matches no segment");
        assert!(glob_match("/w/a?.rs", "/w/ab.rs"));
        assert!(!glob_match("/w/a?.rs", "/w/a/.rs"));
        assert!(!glob_match("/w/a?.rs", "/w/a.rs"));
        assert!(
            glob_match("/w/[a].rs", "/w/[a].rs"),
            "brackets are plain text"
        );
        assert!(!glob_match("/w/[a].rs", "/w/a.rs"));
        assert!(glob_match("/w/a.rs", "/w/a.rs"));
        assert!(!glob_match("/w/a.rs", "/w/aXrs"), "a dot is a dot");
    }

    #[test]
    fn r5_4_paths_5_a_document_path_trigger_is_compared_for_equality() {
        let paths: BTreeSet<String> = ["/w/notes/a*.md".to_owned()].into_iter().collect();
        let other: BTreeSet<String> = ["/w/notes/abc.md".to_owned()].into_iter().collect();
        let literal = TriggerSpec::DocumentPath("/w/notes/a*.md".into());
        assert!(path_fires(&literal, &paths));
        assert!(
            !path_fires(&literal, &other),
            "a document path is not a glob"
        );
        assert!(path_fires(
            &TriggerSpec::Path("/w/notes/a*.md".into()),
            &other
        ));
    }

    #[test]
    fn r5_4_6_a_trigger_from_a_command_is_stored_in_normal_form() {
        let spec = |kind, pattern: &str| {
            normal_spec(
                &TriggerInput {
                    kind,
                    pattern: pattern.to_owned(),
                },
                Some("/work"),
                false,
            )
        };
        assert_eq!(
            spec(TriggerType::Keyword, "  Publish   Batch ").unwrap(),
            TriggerSpec::Keyword("publish batch".into())
        );
        assert_eq!(
            spec(TriggerType::Path, "src/*.rs").unwrap(),
            TriggerSpec::Path("/work/src/*.rs".into())
        );
        assert_eq!(
            spec(TriggerType::Tool, "Bash").unwrap(),
            TriggerSpec::Tool("Bash".into())
        );
        assert_eq!(
            spec(TriggerType::Time, "40").unwrap(),
            TriggerSpec::Time(RoundNo(40))
        );
        assert_eq!(
            spec(TriggerType::Time, "soon").unwrap_err().code(),
            Some(ErrorCode::BadArgument)
        );
        assert_eq!(
            spec(TriggerType::Keyword, "  ").unwrap_err().code(),
            Some(ErrorCode::BadArgument)
        );
    }
}
