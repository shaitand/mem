// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Whether an input carries words of the user's own (SPEC.md section 11,
//! "Share"). A notice of the harness, or a message of another agent, opens
//! a turn as a prompt does, and often takes little thought; a reminder
//! weighed there is weighed against almost nothing. Such a turn's shares
//! are taken of what a usual turn takes. A turn the user opened is never
//! held to that: a short remark of theirs can matter more than a long
//! stretch of work.

/// Whether the text of an input is a notice and not the user speaking: it
/// is empty, it begins with one of `prefixes`, or it is nothing but
/// tagged blocks (`<name ...>` to `</name>`), which is how the packaged
/// harness writes what it says itself.
pub fn is_notice(text: &str, prefixes: &[String]) -> bool {
    let text = text.trim();
    text.is_empty()
        || prefixes
            .iter()
            .any(|prefix| !prefix.is_empty() && text.starts_with(prefix.as_str()))
        || wholly_blocks(text)
}

/// Whether `rest` is nothing but tagged blocks and white space.
fn wholly_blocks(mut rest: &str) -> bool {
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return true;
        }
        let Some(after) = rest.strip_prefix('<') else {
            return false;
        };
        let name_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..name_len];
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return false;
        }
        let Some(open_end) = after.find('>') else {
            return false;
        };
        let body = &after[open_end + 1..];
        // The end tag: `</name>`, or `</name` with more before its `>`.
        let close = format!("</{name}");
        let mut from = 0;
        let end = loop {
            let Some(at) = body[from..].find(&close) else {
                return false;
            };
            let tail = &body[from + at + close.len()..];
            if tail.starts_with(|c: char| c == '>' || c.is_whitespace())
                && let Some(shut) = tail.find('>')
            {
                break from + at + close.len() + shut + 1;
            }
            from += at + close.len();
        };
        rest = &body[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r11_a_notice_is_empty_or_all_blocks_or_opens_with_a_named_prefix() {
        let none: Vec<String> = Vec::new();
        for notice in [
            "",
            "   \n",
            "<task-notification>\n<status>completed</status>\n</task-notification>",
            "<system-reminder>a</system-reminder>\n<side-sessions-event id=\"3\">b</side-sessions-event>",
            "<note id=\"7\">a</notes> b</note id=\"7\">",
        ] {
            assert!(is_notice(notice, &none), "{notice:?}");
        }
        for spoken in [
            "ok",
            "Build all four",
            "<system-reminder>a</system-reminder> and do it",
            "see <b>this</b>",
            "<unclosed> text",
            "<note>a</notes>",
            "< 3 is small",
            "<1>x</1>",
        ] {
            assert!(!is_notice(spoken, &none), "{spoken:?}");
        }
        let named = vec!["[from Ted]".to_owned(), String::new()];
        assert!(is_notice("  [from Ted] build finished", &named));
        assert!(!is_notice("tell Ted: [from Ted] is a prefix", &named));
        assert!(!is_notice("ok", &named));
    }
}
