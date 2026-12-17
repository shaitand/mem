// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The program's own fixed tokeniser (SPEC.md section 11, "Methods").
//!
//! `thinking_text` and `step_tokens` count the tokens of a text "by the
//! program's own fixed tokeniser". This is that tokeniser. It has no
//! vocabulary and no table that a later release could replace: every class
//! of character is given below by code point, so the same text has the same
//! count in every release that reads the same store. It does not use the
//! Unicode tables of the standard library, which grow from one compiler
//! release to the next.
//!
//! The count is a measure of how much was written, close to what a
//! sub-word tokeniser gives for prose. It is not the count of any model's
//! own tokeniser and is never compared with one.
//!
//! The rule, over the characters of the text in order:
//!
//! | Run | Counts |
//! |---|---|
//! | Word characters (letters of any script written with spaces, and every character no other row names) | 1 for each [`WORD_PIECE`] characters begun |
//! | ASCII digits | 1 for each [`DIGIT_PIECE`] digits begun |
//! | One punctuation mark or symbol repeated | 1 for each [`REPEAT_PIECE`] of them begun |
//! | A character of a script written without spaces (Han, kana, Hangul syllables, Yi, Thai, Lao, Myanmar, Khmer) | 1 each |
//! | White space with a line break in it | 1 |
//! | White space with no line break | 0 |
//! | Combining marks, joiners, variation selectors | 0, and they end no run |

/// How many word characters one token covers.
pub const WORD_PIECE: u64 = 5;

/// How many digits one token covers.
pub const DIGIT_PIECE: u64 = 3;

/// How many repeats of one punctuation mark or symbol one token covers.
pub const REPEAT_PIECE: u64 = 4;

/// The class of one character. Fixed by code point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// White space that is not a line break.
    Space,
    /// A line break.
    Break,
    /// Counts nothing and ends no run.
    Joiner,
    /// An ASCII digit.
    Digit,
    /// A punctuation mark or symbol.
    Mark,
    /// A character that is one token by itself.
    Each,
    /// Anything else: a word character.
    Word,
}

/// The class of a character. Every character has exactly one.
fn class_of(c: char) -> Class {
    let n = c as u32;
    match n {
        // Line breaks.
        0x0A..=0x0D | 0x85 | 0x2028 | 0x2029 => Class::Break,
        // Other white space.
        0x09 | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000 => Class::Space,
        // Soft hyphen, combining marks, zero-width characters, variation
        // selectors, the byte-order mark.
        0xAD
        | 0x0300..=0x036F
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200B..=0x200D
        | 0x2060
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0xFEFF
        | 0xE0100..=0xE01EF => Class::Joiner,
        0x30..=0x39 => Class::Digit,
        // ASCII letters.
        0x41..=0x5A | 0x61..=0x7A => Class::Word,
        // The rest of ASCII: controls, punctuation, symbols.
        0x00..=0x7F => Class::Mark,
        // Latin-1 letters that sit among its symbols.
        0xAA | 0xB5 | 0xBA => Class::Word,
        // Latin-1 controls, punctuation and symbols; the two signs among
        // its letters.
        0x80..=0xBF | 0xD7 | 0xF7 => Class::Mark,
        // Scripts written without spaces between words.
        0x0E00..=0x0EFF
        | 0x1000..=0x109F
        | 0x1780..=0x17FF
        | 0x2E80..=0x2FFF
        | 0x3040..=0xA4CF
        | 0xAC00..=0xD7AF
        | 0xF900..=0xFAFF
        | 0x20000..=0x3FFFF => Class::Each,
        // General punctuation, symbols, arrows, mathematics, boxes,
        // dingbats; supplemental punctuation; CJK punctuation; the
        // presentation and width forms; specials; pictographs.
        0x2010..=0x2BFF
        | 0x2E00..=0x2E7F
        | 0x3001..=0x303F
        | 0xFE10..=0xFE1F
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFFFF
        | 0x1F000..=0x1FAFF => Class::Mark,
        _ => Class::Word,
    }
}

/// The run being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    /// Nothing is open.
    None,
    /// White space; whether a line break was seen in it.
    White(bool),
    /// Word characters, this many.
    Word(u64),
    /// Digits, this many.
    Digits(u64),
    /// This mark, this many times.
    Marks(char, u64),
}

/// What a finished run counts.
fn value(run: Run) -> u64 {
    match run {
        Run::None | Run::White(false) => 0,
        Run::White(true) => 1,
        Run::Word(n) => n.div_ceil(WORD_PIECE),
        Run::Digits(n) => n.div_ceil(DIGIT_PIECE),
        Run::Marks(_, n) => n.div_ceil(REPEAT_PIECE),
    }
}

/// The number of tokens in a text (section 11, "Methods": the amount of a
/// step under `thinking_text` and `step_tokens`).
///
/// The same text always gives the same count. An empty text gives 0. The
/// count is never more than the number of characters.
pub fn count_tokens(text: &str) -> u64 {
    let mut total: u64 = 0;
    let mut run = Run::None;
    for c in text.chars() {
        let class = class_of(c);
        if class == Class::Joiner {
            continue;
        }
        // The open run goes on, or it is closed and counted and the
        // character opens the next.
        let goes_on = match (class, run) {
            (Class::Space, Run::White(broken)) => Some(Run::White(broken)),
            (Class::Break, Run::White(_)) => Some(Run::White(true)),
            (Class::Word, Run::Word(n)) => Some(Run::Word(n + 1)),
            (Class::Digit, Run::Digits(n)) => Some(Run::Digits(n + 1)),
            (Class::Mark, Run::Marks(mark, n)) if mark == c => Some(Run::Marks(mark, n + 1)),
            _ => None,
        };
        run = match goes_on {
            Some(longer) => longer,
            None => {
                total += value(run);
                match class {
                    Class::Space => Run::White(false),
                    Class::Break => Run::White(true),
                    Class::Word => Run::Word(1),
                    Class::Digit => Run::Digits(1),
                    Class::Mark => Run::Marks(c, 1),
                    // One token by itself; it opens no run. A joiner never
                    // comes here.
                    Class::Each => {
                        total += 1;
                        Run::None
                    }
                    Class::Joiner => Run::None,
                }
            }
        };
    }
    total + value(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r11_methods_2_the_tokeniser_gives_fixed_counts_for_fixed_texts() {
        // These figures are the tokeniser. A release that changes one of
        // them no longer reads the same store.
        let fixed: [(&str, u64); 16] = [
            ("", 0),
            ("   \t ", 0),
            ("the", 1),
            ("The quick brown fox.", 5),
            ("considering", 3),
            ("x = 12345;", 5),
            ("-----", 2),
            ("a\n\nb", 3),
            ("a \n \n b", 3),
            ("日本語", 3),
            ("e\u{301}t\u{e9}", 1),
            ("snake_case_name", 5),
            ("don't", 3),
            ("1000000", 3),
            ("!?", 2),
            ("ok 👍", 2),
        ];
        for (text, count) in fixed {
            assert_eq!(count_tokens(text), count, "text {text:?}");
        }
    }

    #[test]
    fn r11_methods_2_a_word_counts_one_token_for_each_five_characters_begun() {
        for n in 1..=40u64 {
            let word = "a".repeat(n as usize);
            assert_eq!(count_tokens(&word), n.div_ceil(5), "length {n}");
        }
    }

    #[test]
    fn r11_methods_2_digits_and_repeated_marks_are_counted_in_their_own_pieces() {
        assert_eq!(count_tokens("123"), 1);
        assert_eq!(count_tokens("1234"), 2);
        assert_eq!(count_tokens("===="), 1);
        assert_eq!(count_tokens("====="), 2);
        // Different marks do not join.
        assert_eq!(count_tokens("=-=-"), 4);
        // A word after digits is a new run.
        assert_eq!(count_tokens("12ab"), 2);
    }

    #[test]
    fn r11_methods_2_white_space_counts_only_for_a_line_break() {
        assert_eq!(count_tokens("a b"), 2);
        assert_eq!(count_tokens("a\nb"), 3);
        assert_eq!(count_tokens("a\r\nb"), 3);
        assert_eq!(count_tokens("a \u{a0}\u{3000} b"), 2);
        assert_eq!(count_tokens("\n\n\n"), 1);
    }

    #[test]
    fn r11_methods_2_marks_and_joiners_count_nothing_and_end_no_run() {
        // Five letters with a combining mark on each are still one piece.
        let marked = "a\u{300}b\u{301}c\u{302}d\u{303}e\u{308}";
        assert_eq!(count_tokens(marked), 1);
        assert_eq!(count_tokens("\u{feff}"), 0);
        assert_eq!(count_tokens("ab\u{200d}cd"), 1);
    }

    #[test]
    fn r11_methods_2_scripts_without_spaces_count_one_for_each_character() {
        assert_eq!(count_tokens("ありがとう"), 5);
        assert_eq!(count_tokens("한국어"), 3);
        assert_eq!(count_tokens("ไทย"), 3);
        // A repeated character of such a script is not folded.
        assert_eq!(count_tokens("哈哈哈哈哈"), 5);
        // A word before and after is closed and reopened.
        assert_eq!(count_tokens("ab日cd"), 3);
    }

    #[test]
    fn r11_methods_2_every_character_has_a_class_and_the_count_never_exceeds_the_characters() {
        // Every scalar value is classed without a panic, and one character
        // never counts more than one token.
        let mut c = 0u32;
        while c <= 0x10FFFF {
            if let Some(ch) = char::from_u32(c) {
                let mut buf = [0u8; 4];
                assert!(count_tokens(ch.encode_utf8(&mut buf)) <= 1, "U+{c:04X}");
            }
            c += 1;
        }
    }

    #[test]
    fn r11_methods_2_joining_two_texts_never_counts_more_than_the_two_apart() {
        let parts = [
            "abc", "defgh", "12", "345", "--", "--", " ", "\n", "日", "x y",
        ];
        for a in parts {
            for b in parts {
                let joined = format!("{a}{b}");
                let together = count_tokens(&joined);
                assert!(together <= count_tokens(a) + count_tokens(b), "{joined:?}");
                assert!(
                    together >= count_tokens(a).max(count_tokens(b)),
                    "{joined:?}"
                );
            }
        }
    }
}
