// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The text rules of the exact-word index (SPEC.md section 6.4, "Words" and
//! "Identifying words").
//!
//! The index is always present, whatever the meaning component, because a
//! static table has no vector for an error code or a hostname. This module
//! says how a text is split: into **words** (the text lower-cased, unbroken
//! runs of letters, digits and `_`, without the shipped stop list) and into
//! **identifying words** (whole runs of non-space characters that look like
//! a code, a path, a name in camel case, an abbreviation or a number).
//!
//! These are pure functions of the text and of the two chosen values
//! `ID_MIN` and `ID_DIGITS`. What is indexed, and who is called by an
//! identifying word, is the engine's, through the `WordRules` trait of
//! `mem-types`.

use mem_types::config::STOP_LIST_WORDS;
use mem_types::{Config, WordRules};

/// The shipped stop list (section 24: 150 words, fixed by the release): the
/// words the exact-word index drops, in lower case and in byte order.
///
/// They are words of grammar and nothing else: articles, pronouns,
/// prepositions, conjunctions, the forms of *be*, *have* and *do*, the
/// modal verbs, and the commonest words of amount and of time. A word that
/// can name a thing or an act is not in it.
pub const STOP_LIST: [&str; STOP_LIST_WORDS] = [
    "a",
    "about",
    "above",
    "across",
    "after",
    "again",
    "against",
    "all",
    "already",
    "also",
    "although",
    "always",
    "am",
    "among",
    "an",
    "and",
    "another",
    "any",
    "are",
    "as",
    "at",
    "be",
    "because",
    "been",
    "before",
    "being",
    "below",
    "between",
    "both",
    "but",
    "by",
    "can",
    "cannot",
    "could",
    "did",
    "do",
    "does",
    "doing",
    "done",
    "during",
    "each",
    "either",
    "else",
    "etc",
    "ever",
    "every",
    "for",
    "from",
    "had",
    "has",
    "have",
    "having",
    "he",
    "her",
    "here",
    "him",
    "his",
    "how",
    "i",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "itself",
    "just",
    "many",
    "may",
    "me",
    "might",
    "more",
    "most",
    "much",
    "must",
    "my",
    "myself",
    "neither",
    "never",
    "no",
    "nor",
    "not",
    "now",
    "of",
    "off",
    "on",
    "only",
    "onto",
    "or",
    "other",
    "our",
    "out",
    "over",
    "per",
    "s",
    "shall",
    "she",
    "should",
    "so",
    "some",
    "still",
    "such",
    "t",
    "than",
    "that",
    "the",
    "their",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "though",
    "through",
    "to",
    "too",
    "toward",
    "under",
    "unless",
    "until",
    "up",
    "upon",
    "us",
    "very",
    "via",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "within",
    "without",
    "would",
    "yet",
    "you",
    "your",
    "yourself",
];

/// Whether `word`, given in lower case, is in the shipped stop list
/// (section 6.4, "Words").
pub fn is_stop_word(word: &str) -> bool {
    STOP_LIST.binary_search(&word).is_ok()
}

/// Whether a character belongs to a word: a letter, a digit or `_`
/// (section 6.4, "Words").
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The marks that make a run an identifying word when one stands inside it
/// (section 6.4, "Identifying words").
const INNER_MARKS: [char; 8] = ['_', '-', '.', '/', '\\', ':', '@', '#'];

/// The text rules of the exact-word index with their two chosen values
/// (section 6.4; `ID_MIN` and `ID_DIGITS` of section 24). The stop list is
/// [`STOP_LIST`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRules {
    id_min: usize,
    id_digits: usize,
}

impl Default for TextRules {
    /// The rules at the default chosen values.
    fn default() -> Self {
        TextRules::from_config(&Config::default())
    }
}

/// A chosen whole number as a count of characters. One that does not fit a
/// count on this machine is larger than any text, and is taken as the
/// largest count.
fn as_count(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

impl TextRules {
    /// The rules with these values of `ID_MIN` (the shortest identifying
    /// word, in characters) and `ID_DIGITS` (the shortest bare number that
    /// counts as one, in digits).
    pub fn new(id_min: u64, id_digits: u64) -> Self {
        TextRules {
            id_min: as_count(id_min),
            id_digits: as_count(id_digits),
        }
    }

    /// The rules with the values of a configuration (section 30.4).
    pub fn from_config(config: &Config) -> Self {
        TextRules::new(config.id_min, config.id_digits)
    }

    /// The run of non-space characters `run` as an identifying word, whole
    /// and in lower case, or nothing when it is not one (section 6.4,
    /// "Identifying words").
    fn identifying(&self, run: &str) -> Option<String> {
        // Punctuation is trimmed from the ends: everything that could not
        // stand in a word.
        let trimmed = run.trim_matches(|c: char| !is_word_char(c));
        let count = trimmed.chars().count();
        if count == 0 || count < self.id_min {
            return None;
        }
        let lower = trimmed.to_lowercase();
        // A stop-list word never is one.
        if is_stop_word(&lower) {
            return None;
        }
        // A run of digits is one from ID_DIGITS digits, and a shorter run of
        // digits is not one, whatever else holds of it.
        if trimmed.chars().all(char::is_numeric) {
            return (count >= self.id_digits).then_some(lower);
        }
        let is_one = has_inner_mark(trimmed, count)
            || has_capital_after_lower_case(trimmed)
            || has_letter_and_digit(trimmed)
            || is_all_capitals(trimmed)
            || is_between_backticks(run);
        is_one.then_some(lower)
    }
}

/// Whether one of the marks `_ - . / \ : @ #` stands inside the run: not as
/// its first or its last character.
fn has_inner_mark(trimmed: &str, count: usize) -> bool {
    trimmed
        .chars()
        .enumerate()
        .any(|(at, c)| at > 0 && at + 1 < count && INNER_MARKS.contains(&c))
}

/// Whether a capital stands directly after a lower-case letter, as in
/// `parseHeader`.
fn has_capital_after_lower_case(trimmed: &str) -> bool {
    let mut before_is_lower = false;
    for c in trimmed.chars() {
        if before_is_lower && c.is_uppercase() {
            return true;
        }
        before_is_lower = c.is_lowercase();
    }
    false
}

/// Whether the run holds both a letter and a digit.
fn has_letter_and_digit(trimmed: &str) -> bool {
    trimmed.chars().any(char::is_alphabetic) && trimmed.chars().any(char::is_numeric)
}

/// Whether the run is all capitals: it has a letter and every letter in it
/// is a capital.
fn is_all_capitals(trimmed: &str) -> bool {
    let mut letters = trimmed.chars().filter(|c| c.is_alphabetic()).peekable();
    letters.peek().is_some() && letters.all(char::is_uppercase)
}

/// Whether the run is one run written between backticks: a backtick, the
/// run, a backtick, with nothing but punctuation outside the two.
fn is_between_backticks(run: &str) -> bool {
    let (Some(first), Some(last)) = (run.find('`'), run.rfind('`')) else {
        return false;
    };
    if first == last {
        return false;
    }
    let inside = &run[first + 1..last];
    let outside_is_punctuation =
        !run[..first].chars().any(is_word_char) && !run[last + 1..].chars().any(is_word_char);
    outside_is_punctuation && !inside.contains('`') && inside.chars().any(is_word_char)
}

impl WordRules for TextRules {
    /// Section 6.4, "Words": the text is lower-cased and split into unbroken
    /// runs of letters, digits and `_`; the words of the stop list are
    /// dropped.
    fn words(&self, text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !is_word_char(c))
            .filter(|word| !word.is_empty() && !is_stop_word(word))
            .map(str::to_owned)
            .collect()
    }

    /// Section 6.4, "Identifying words": each unbroken run of non-space
    /// characters, with punctuation trimmed from its ends, of at least
    /// `ID_MIN` characters, that has an inner `_ - . / \ : @ #`, or a
    /// capital after a lower-case letter, or both a letter and a digit, or
    /// is all capitals, or is a run of at least `ID_DIGITS` digits, or is
    /// one run written between backticks. A shorter run of digits is not
    /// one; a stop-list word never is.
    ///
    /// Each is given whole and in lower case, so two of them are the same
    /// run without regard to case exactly when the two strings are equal.
    fn identifying_words(&self, text: &str) -> Vec<String> {
        text.split(char::is_whitespace)
            .filter_map(|run| self.identifying(run))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::WordKind;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    fn rules() -> TextRules {
        TextRules::default()
    }

    fn ids(text: &str) -> Vec<String> {
        rules().identifying_words(text)
    }

    #[test]
    fn r6_4_1_text_is_lower_cased_and_split_into_runs_of_letters_digits_and_underscore() {
        assert_eq!(
            rules().words("Rotate the API_KEY, then restart worker-7 (twice)!"),
            ["rotate", "api_key", "restart", "worker", "7", "twice"]
        );
        // Letters and digits of any script; everything else breaks a word.
        assert_eq!(
            rules().words("Größe=42µm; naïve café → 日本語"),
            ["größe", "42µm", "naïve", "café", "日本語"]
        );
        // The order they stand in, repeats kept.
        assert_eq!(
            rules().words("retry, Retry; RETRY"),
            ["retry", "retry", "retry"]
        );
        assert!(rules().words("").is_empty());
        assert!(rules().words(" \t\n .,;:!? ").is_empty());
    }

    #[test]
    fn r6_4_1_words_of_the_stop_list_are_dropped() {
        assert_eq!(
            rules().words("The batch is not in the archive, and it must never be"),
            ["batch", "archive"]
        );
        // A stop word is dropped as a whole word only.
        assert_eq!(rules().words("then thenceforth"), ["thenceforth"]);
        // What an apostrophe leaves behind is dropped too.
        assert_eq!(rules().words("it's the server's can't"), ["server"]);
    }

    #[test]
    fn r24_the_stop_list_has_150_distinct_lower_case_words_in_order() {
        assert_eq!(STOP_LIST.len(), 150);
        assert_eq!(STOP_LIST.len(), STOP_LIST_WORDS);
        assert!(
            STOP_LIST.windows(2).all(|pair| pair[0] < pair[1]),
            "in byte order with none twice, so the search finds every one"
        );
        for word in STOP_LIST {
            assert!(is_stop_word(word), "{word}");
            assert!(
                word.chars().all(|c| c.is_ascii_lowercase()),
                "{word} is one lower-case word"
            );
        }
        assert!(!is_stop_word("archive"));
        assert!(!is_stop_word("The"), "the list is asked in lower case");
        assert!(!is_stop_word(""));
    }

    #[test]
    fn r6_4_2_the_examples_of_the_specification_are_identifying_words() {
        assert_eq!(
            ids("ERR_CONN_42 db-prod-03.internal src/auth/login.rs parseHeader HNSW 404"),
            [
                "err_conn_42",
                "db-prod-03.internal",
                "src/auth/login.rs",
                "parseheader",
                "hnsw",
                "404"
            ]
        );
    }

    #[test]
    fn r6_4_2_an_inner_mark_makes_an_identifying_word() {
        for run in [
            "snake_case",
            "db-prod",
            "login.rs",
            "src/auth",
            r"C:\Users",
            "std::fmt",
            "ops@example",
            "issue#12",
        ] {
            assert_eq!(ids(run), [run.to_lowercase()], "{run}");
        }
        // A mark at an end is not inner: `_` there stays and does not count,
        // and the other marks are trimmed as punctuation.
        assert!(ids("_private").is_empty());
        assert!(ids("trailing_").is_empty());
        assert!(ids("-flag").is_empty());
        assert!(ids("#channel").is_empty());
        assert!(ids("@someone").is_empty());
        assert!(ids("ending.").is_empty());
        // Other punctuation inside a run does not make one.
        assert!(ids("don't").is_empty());
        assert!(ids("this,that").is_empty());
        assert!(ids("key=value").is_empty());
    }

    #[test]
    fn r6_4_2_a_capital_after_a_lower_case_letter_makes_an_identifying_word() {
        assert_eq!(ids("parseHeader"), ["parseheader"]);
        assert_eq!(ids("iPhone"), ["iphone"]);
        // A capital at the start of an ordinary word is not after a
        // lower-case letter.
        assert!(ids("Header").is_empty());
        assert!(ids("Berlin").is_empty());
    }

    #[test]
    fn r6_4_2_a_letter_with_a_digit_makes_an_identifying_word() {
        assert_eq!(ids("sha256"), ["sha256"]);
        assert_eq!(ids("v12"), ["v12"]);
        assert_eq!(ids("3des"), ["3des"]);
        assert!(ids("sha").is_empty());
    }

    #[test]
    fn r6_4_2_all_capitals_makes_an_identifying_word() {
        assert_eq!(ids("HNSW"), ["hnsw"]);
        assert_eq!(ids("(TLS)"), ["tls"]);
        assert_eq!(ids("AT&T"), ["at&t"]);
        assert!(ids("Tls").is_empty());
        assert!(ids("tls").is_empty());
        // A script with no capitals is never all capitals.
        assert!(ids("日本語の文").is_empty());
    }

    #[test]
    fn r6_4_2_a_bare_number_counts_from_id_digits_digits() {
        assert_eq!(ids("404"), ["404"]);
        assert_eq!(ids("port 8080."), ["8080"]);
        assert!(ids("42").is_empty(), "a shorter run of digits is not one");
        assert!(ids("7").is_empty());
        // The line moves with the chosen value.
        let five = TextRules::new(3, 5);
        assert!(five.identifying_words("404 8080").is_empty());
        assert_eq!(five.identifying_words("12345"), ["12345"]);
        // A shorter run of digits is not one even between backticks, and
        // even where ID_MIN alone would let it in.
        assert!(ids("`42`").is_empty());
        assert!(TextRules::new(1, 3).identifying_words("42 `42`").is_empty());
        // A number with an inner mark is not a bare run of digits.
        assert_eq!(ids("3.14 10:30"), ["3.14", "10:30"]);
    }

    #[test]
    fn r6_4_2_one_run_between_backticks_is_an_identifying_word() {
        assert_eq!(ids("run `deploy` now"), ["deploy"]);
        assert_eq!(ids("(`deploy`), then"), ["deploy"]);
        assert_eq!(ids("`Deploy`"), ["deploy"]);
        // Two words between one pair of backticks are not one run.
        assert!(ids("`git push`").is_empty());
        // One backtick is no pair, and a word outside the pair spoils it.
        assert!(ids("`deploy").is_empty());
        assert!(ids("re`deploy`").is_empty());
    }

    #[test]
    fn r6_4_2_words_between_double_quotes_are_not_for_that_reason_alone() {
        assert!(ids("say \"deploy\" twice").is_empty());
        assert!(ids("\"deploy\"").is_empty());
        // For another reason they are.
        assert_eq!(ids("\"ERR_CONN_42\""), ["err_conn_42"]);
    }

    #[test]
    fn r6_4_2_a_run_shorter_than_id_min_is_not_an_identifying_word() {
        assert!(ids("OK").is_empty());
        assert!(ids("a.b").len() == 1, "three characters reach ID_MIN");
        assert!(ids("a_").is_empty());
        assert!(ids("x1").is_empty());
        let five = TextRules::new(5, 3);
        assert!(five.identifying_words("HNSW x1_y 404").is_empty());
        assert_eq!(five.identifying_words("HNSW2 12345"), ["hnsw2", "12345"]);
        // The length is counted after the punctuation is trimmed, in
        // characters and not in bytes.
        assert!(ids("(OK),").is_empty());
        assert_eq!(ids("ÄÖÜ"), ["äöü"]);
    }

    #[test]
    fn r6_4_2_a_stop_list_word_is_never_an_identifying_word() {
        assert!(ids("THE AND NOT NEVER MUST").is_empty());
        assert!(ids("`the` `never`").is_empty());
        assert_eq!(ids("NEVER_AGAIN"), ["never_again"]);
    }

    #[test]
    fn r6_4_2_punctuation_is_trimmed_from_the_ends_and_the_run_is_given_whole() {
        assert_eq!(
            ids("see (src/auth/login.rs), \"db-prod-03.internal\"; [ERR_CONN_42]!"),
            ["src/auth/login.rs", "db-prod-03.internal", "err_conn_42"]
        );
        // The run is whole: its parts are not given.
        assert_eq!(ids("src/auth/login.rs:42"), ["src/auth/login.rs:42"]);
        // The order they stand in, repeats kept, compared without case.
        assert_eq!(
            ids("HNSW then hnsw_v2 then Hnsw then HNSW"),
            ["hnsw", "hnsw_v2", "hnsw"]
        );
        assert!(ids("").is_empty());
        assert!(ids("... !!! ---").is_empty());
    }

    #[test]
    fn r6_4_3_an_identifying_word_is_indexed_whole_and_also_by_its_words() {
        let entries = rules().entries("The host db-prod-03.internal rejects ERR_CONN_42");
        let expected: BTreeSet<(WordKind, String)> = [
            (WordKind::Word, "host"),
            (WordKind::Word, "db"),
            (WordKind::Word, "prod"),
            (WordKind::Word, "03"),
            (WordKind::Word, "internal"),
            (WordKind::Word, "rejects"),
            (WordKind::Word, "err_conn_42"),
            (WordKind::Identifying, "db-prod-03.internal"),
            (WordKind::Identifying, "err_conn_42"),
        ]
        .into_iter()
        .map(|(kind, word)| (kind, word.to_owned()))
        .collect();
        assert_eq!(entries, expected);
    }

    #[test]
    fn r6_4_4_the_same_whole_run_matches_without_regard_to_case_and_its_parts_do_not() {
        // What the engine compares to call an element unasked: the
        // identifying words of the context text with those of the element's
        // own text.
        let of_element: BTreeSet<String> = ids("Fails with ERR_CONN_42 on db-prod-03.internal")
            .into_iter()
            .collect();
        let shared = |context: &str| ids(context).into_iter().any(|w| of_element.contains(&w));
        assert!(shared("why does err_conn_42 come back"));
        assert!(shared("ssh DB-PROD-03.INTERNAL"));
        // A part of the run, or a longer run that holds it, is another run.
        assert!(!shared("the ERR_CONN family"));
        assert!(!shared("db-prod-03"));
        assert!(!shared("logs/ERR_CONN_42.txt"));
        // Ordinary words call nothing unasked.
        assert!(!shared("it fails on the internal host"));
    }

    fn hostile_text() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            proptest::collection::vec(any::<u8>(), 0..400)
                .prop_map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            "[ -~\\t\\n]{0,300}",
            "[`_\\-./\\\\:@#a-zA-Z0-9 ]{0,200}",
            "[!-/:-@\\[-`{-~]{0,200}",
            "[a-zA-Z0-9_]{0,3000}",
            "(\u{301}|\u{130}|Σ|ß|ǅ|a|A|1|_|-| ){0,200}",
        ]
    }

    proptest! {
        // A failing case is written into a unit test by hand, not into a
        // file beside the sources.
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn r6_4_1_any_text_splits_into_lower_case_words_without_a_panic(
            text in hostile_text()
        ) {
            let r = rules();
            let words = r.words(&text);
            for word in &words {
                prop_assert!(!word.is_empty());
                prop_assert!(word.chars().all(is_word_char), "{word:?}");
                prop_assert!(!is_stop_word(word));
                prop_assert_eq!(&word.to_lowercase(), word);
            }
            // Lower-casing first changes nothing: the split is the same
            // whoever lower-cased the text.
            prop_assert_eq!(&r.words(&text.to_lowercase()), &words);
            // Nothing is lost but what is not a word: every word stands in
            // the lower-cased text, in order.
            let lower = text.to_lowercase();
            let mut from = 0;
            for word in &words {
                let at = lower[from..].find(word.as_str());
                prop_assert!(at.is_some(), "{word:?} not found in order");
                from += at.unwrap_or(0) + word.len();
            }
        }

        #[test]
        fn r6_4_2_any_text_gives_identifying_words_that_keep_the_rules(
            text in hostile_text(),
            id_min in 1_u64..8,
            id_digits in 1_u64..8,
        ) {
            let r = TextRules::new(id_min, id_digits);
            let found = r.identifying_words(&text);
            prop_assert!(found.len() <= text.split(char::is_whitespace).count());
            for whole in &found {
                prop_assert!(!whole.chars().any(char::is_whitespace), "{whole:?}");
                prop_assert!(!is_stop_word(whole));
                prop_assert!(whole.chars().next().is_some());
                if whole.chars().all(char::is_numeric) {
                    prop_assert!(whole.chars().count() >= as_count(id_digits));
                }
            }
            // The index entries hold every one of them whole.
            let entries = r.entries(&text);
            for whole in found {
                prop_assert!(entries.contains(&(WordKind::Identifying, whole)));
            }
        }

        #[test]
        fn r6_4_2_a_run_of_ascii_letters_and_marks_at_least_id_min_long_with_an_inner_mark_is_one(
            left in "[a-z]{1,10}",
            mark in "[_\\-./\\\\:@#]",
            right in "[a-z]{1,10}",
        ) {
            let run = format!("{left}{mark}{right}");
            prop_assert_eq!(rules().identifying_words(&run), vec![run.clone()]);
            // With spaces round the mark it is two ordinary words.
            let apart = format!("{left} {mark} {right}");
            prop_assert!(rules().identifying_words(&apart).is_empty());
        }
    }
}
