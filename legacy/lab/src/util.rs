// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Small helpers: words, escaping for the tab-separated files, the clock.

use std::path::Path;

/// The words of a text: runs of letters and digits, lower-cased. Cue matching
/// is by whole words, without regard to case.
pub fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            cur.extend(ch.to_lowercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The words of a text, each once, in order of first appearance.
pub fn word_set(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words(text) {
        if !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// One field of a tab-separated line: no tab, line break or bare backslash.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

pub fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match it.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(c) => {
                out.push('\\');
                out.push(c);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A text on one line: line breaks and tabs become spaces, runs of spaces
/// collapse.
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Milliseconds since 1970, from the system clock.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `2026-12-16T01:19:52.188Z` to milliseconds since 1970. Only UTC stamps
/// (ending in `Z`) are read; anything else is `None`.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day) = (d.next()?.parse::<i64>().ok()?, d.next()?.parse::<i64>().ok()?, d.next()?.parse::<i64>().ok()?);
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, frac) = match time.split_once('.') {
        Some((a, b)) => (a, b),
        None => (time, ""),
    };
    let mut t = hms.split(':');
    let (h, mi, sec) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    if t.next().is_some() || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut ms = 0i64;
    let mut scale = 100;
    for c in frac.chars().take(3) {
        ms += i64::from(c.to_digit(10)?) * scale;
        scale /= 10;
    }
    // Days from 1970-01-01 (the civil-date algorithm of H. Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
}

/// Milliseconds since 1970 as `2026-12-16T01:19:52.188Z`.
pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        d,
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

/// A path as text with forward slashes.
pub fn slashed(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Writes a file by way of a temporary file beside it.
pub fn write_file(path: &Path, text: &str) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", slashed(&tmp)))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", slashed(path)))
}

pub fn read_file(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", slashed(path)))
}

/// A number with at most `places` decimals and no trailing zeros.
pub fn num(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_whole_and_lower_case() {
        assert_eq!(words("Publish batch AD-4051, to the Archive!"), vec!["publish", "batch", "ad", "4051", "to", "the", "archive"]);
        assert_eq!(word_set("a b A c b"), vec!["a", "b", "c"]);
        assert!(words(" .. ").is_empty());
    }

    #[test]
    fn escaping_round_trips() {
        for s in ["", "plain", "a\tb\nc\r\\d", "\\t literal", "ends with \\"] {
            let e = esc(s);
            assert!(!e.contains('\t') && !e.contains('\n'));
            assert_eq!(unesc(&e), s);
        }
    }

    #[test]
    fn iso_stamps() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso_ms("1970-01-02T00:00:01.5Z"), Some(86_401_500));
        let a = parse_iso_ms("2026-12-16T01:19:52.188Z").unwrap();
        let b = parse_iso_ms("2026-12-15T22:36:06.384Z").unwrap();
        assert_eq!(a - b, ((2 * 60 + 43) * 60 + 46) * 1000 - 196);
        assert_eq!(iso_from_ms(a), "2026-12-16T01:19:52.188Z");
        assert_eq!(parse_iso_ms("2024-02-29T12:00:00Z").map(iso_from_ms).as_deref(), Some("2024-02-29T12:00:00.000Z"));
        assert_eq!(parse_iso_ms("2026-12-16 01:19:52"), None);
        assert_eq!(parse_iso_ms("yesterday"), None);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(num(0.5, 4), "0.5");
        assert_eq!(num(2.0, 4), "2");
        assert_eq!(num(0.123456, 4), "0.1235");
        assert_eq!(num(100.0, 0), "100");
    }
}
