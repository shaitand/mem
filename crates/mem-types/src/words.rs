// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The text rules of the exact-word index as an interface (SPEC.md
//! section 6.4).
//!
//! The rules themselves, and the shipped stop list, belong to the meaning
//! part. The engine reads them through this trait: to index what is written,
//! to find the elements an identifying word of the context text calls
//! unasked, to match a query, and for the second way a step operates on an
//! element (section 11).

use crate::reference::WordKind;
use std::collections::BTreeSet;

/// How a text is split into words and identifying words (section 6.4).
///
/// An implementation holds the stop list and the chosen values `ID_MIN` and
/// `ID_DIGITS`, so every caller splits text the same way.
pub trait WordRules: Send + Sync {
    /// The words of `text`, in the order they stand, repeats kept: the text
    /// lower-cased and split into unbroken runs of letters, digits and `_`,
    /// without the words of the stop list.
    fn words(&self, text: &str) -> Vec<String>;

    /// The identifying words of `text`, in the order they stand, repeats
    /// kept, each whole and in lower case (they are compared without regard
    /// to case). A stop-list word is never one.
    fn identifying_words(&self, text: &str) -> Vec<String>;

    /// What the index holds for a text: each word, and each identifying
    /// word whole and also by its words ("What is indexed").
    fn entries(&self, text: &str) -> BTreeSet<(WordKind, String)> {
        let mut entries: BTreeSet<(WordKind, String)> = self
            .words(text)
            .into_iter()
            .map(|word| (WordKind::Word, word))
            .collect();
        for whole in self.identifying_words(text) {
            for part in self.words(&whole) {
                entries.insert((WordKind::Word, part));
            }
            entries.insert((WordKind::Identifying, whole));
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rules simple enough to check the provided method against: words are
    /// runs of letters, digits and `_`; an identifying word is a run of
    /// non-space characters that holds a `-`; "the" is the stop list.
    struct Plain;

    impl WordRules for Plain {
        fn words(&self, text: &str) -> Vec<String> {
            text.to_lowercase()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|word| !word.is_empty() && *word != "the")
                .map(str::to_owned)
                .collect()
        }

        fn identifying_words(&self, text: &str) -> Vec<String> {
            text.split_whitespace()
                .filter(|run| run.contains('-'))
                .map(str::to_lowercase)
                .collect()
        }
    }

    #[test]
    fn r6_4_3_an_identifying_word_is_indexed_whole_and_also_by_its_words() {
        let entries = Plain.entries("the host DB-prod-03 rejects the batch, db-PROD-03 again");
        let expected: BTreeSet<(WordKind, String)> = [
            (WordKind::Word, "03"),
            (WordKind::Word, "again"),
            (WordKind::Word, "batch"),
            (WordKind::Word, "db"),
            (WordKind::Word, "host"),
            (WordKind::Word, "prod"),
            (WordKind::Word, "rejects"),
            (WordKind::Identifying, "db-prod-03"),
        ]
        .into_iter()
        .map(|(kind, word)| (kind, word.to_owned()))
        .collect();
        assert_eq!(entries, expected);
    }
}
