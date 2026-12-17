// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Splitting a document into reference chunks (SPEC.md section 18, rules 1
//! and 2, and the numbers and line ranges of rules 3 and 4).
//!
//! [`split_document`] is a pure function of the text of a document and of
//! `CHUNK_MAX`. It gives the pieces in document order as the `ChunkPiece`
//! of `mem-types`; storing them, their vectors and their index entries is
//! the engine's. Reading the file, and refusing one that is not UTF-8 or is
//! over `DOC_MAX`, is the caller's.
//!
//! What always holds, whatever the text:
//!
//! - the texts of the pieces, put end to end, are the document, character
//!   for character;
//! - no piece is longer than `CHUNK_MAX` characters, and none is empty;
//! - nothing here panics.
//!
//! This is the document indexer among the parsers that section 27 puts
//! under property tests.

use mem_types::{ChunkPiece, ContentHash};
use std::collections::HashMap;
use unicode_normalization::char::is_combining_mark;

/// The hash kept for a chunk (section 18, rule 3: "a hash of its text"):
/// the SHA-256 of the piece's text exactly as it stands in the document. A
/// chunk whose hash is unchanged is left alone when the document is indexed
/// again (rule 5), and a source follows the chunk whose hash equals the one
/// it kept (rule 6).
pub fn text_hash(piece: &ChunkPiece) -> ContentHash {
    ContentHash::of_text(&piece.text)
}

/// One line of the document, its line end included.
struct Line {
    /// Where it starts, in bytes from the start of the document.
    start: usize,
    /// Where the next line starts.
    end: usize,
    /// How many characters it has, its line end included.
    chars: usize,
    /// Whether it holds nothing but white space.
    blank: bool,
}

/// A section (rule 1): a heading and the text up to the next heading, as a
/// range of lines.
struct Section {
    /// The headings above its text, outermost first, its own included.
    heading_path: Vec<String>,
    /// Its first line, as an index into the lines.
    first: usize,
    /// One past its last line.
    end: usize,
}

/// The level and the text of a heading line (rule 1: a line that starts
/// with one to six `#` and a space), or nothing for any other line.
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = line[level..].strip_prefix(' ')?;
    Some((level, rest.trim()))
}

/// Whether a line opens or closes a stretch in which no line is a heading
/// (rule 1: a line that starts with three backticks or three tildes).
fn is_fence(line: &str) -> bool {
    line.starts_with("```") || line.starts_with("~~~")
}

/// The lines of a document. A line is ended by LF or CRLF (rule 3); text
/// after the last line end is a last line.
fn lines_of(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        lines.push(Line {
            start,
            end,
            chars: line.chars().count(),
            blank: line.trim().is_empty(),
        });
        start = end;
    }
    lines
}

/// The sections of a document, in order (rule 1).
fn sections_of(text: &str, lines: &[Line]) -> Vec<Section> {
    let mut sections = Vec::new();
    // The headings above the present line, as (level, text), outermost
    // first.
    let mut above: Vec<(usize, String)> = Vec::new();
    let mut first = 0;
    let mut in_fence = false;
    for (at, line) in lines.iter().enumerate() {
        let line_text = &text[line.start..line.end];
        if is_fence(line_text) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some((level, heading)) = heading_of(line_text) else {
            continue;
        };
        // The text before this heading is a section: the text before the
        // first heading with no heading, any other under its own.
        if at > first {
            sections.push(Section {
                heading_path: above.iter().map(|(_, h)| h.clone()).collect(),
                first,
                end: at,
            });
        }
        while above.last().is_some_and(|(l, _)| *l >= level) {
            above.pop();
        }
        above.push((level, heading.to_owned()));
        first = at;
    }
    if lines.len() > first {
        sections.push(Section {
            heading_path: above.into_iter().map(|(_, h)| h).collect(),
            first,
            end: lines.len(),
        });
    }
    sections
}

/// Whether a sentence ends with the character `mark` when `next` follows it
/// (rule 2: `.`, `!` or `?` followed by a space or a line end).
fn ends_sentence(mark: char, next: Option<char>) -> bool {
    matches!(mark, '.' | '!' | '?') && matches!(next, None | Some(' ' | '\n' | '\r'))
}

/// Where to cut a text that is longer than `max` characters (rule 2: at the
/// last sentence end that fits, or at `CHUNK_MAX`), in bytes from its
/// start. The cut is after at least one and at most `max` characters.
///
/// After a sentence end the white space that follows goes with the piece
/// before, as far as it fits, so the next piece starts on text. A cut at
/// `max` moves back to the start of a combining sequence (section 4: a cut
/// never splits one) and off the middle of a CRLF, unless that would leave
/// nothing before the cut.
fn cut_point(text: &str, max: usize) -> usize {
    let mut sentence_end: Option<(usize, usize)> = None;
    let mut hard = text.len();
    let mut chars = text.char_indices().peekable();
    let mut seen = 0;
    while let Some((at, c)) = chars.next() {
        if seen == max {
            hard = at;
            break;
        }
        seen += 1;
        let next = chars.peek().map(|(_, n)| *n);
        if ends_sentence(c, next) {
            sentence_end = Some((at + c.len_utf8(), seen));
        }
    }
    if let Some((mut cut, mut count)) = sentence_end {
        let mut rest = text[cut..].chars().peekable();
        while let Some(c) = rest.next() {
            if count == max || !c.is_whitespace() {
                break;
            }
            let next = rest.peek().copied();
            // White space that carries a combining mark, or the first half
            // of a CRLF whose second half no longer fits, stays with what
            // follows.
            let carries_mark = next.is_some_and(is_combining_mark);
            let half_line_end = c == '\r' && next == Some('\n') && count + 1 == max;
            if carries_mark || half_line_end {
                break;
            }
            cut += c.len_utf8();
            count += 1;
        }
        return cut;
    }
    let mut cut = hard;
    while let Some(after) = text[cut..].chars().next() {
        let Some(before) = text[..cut].chars().next_back() else {
            break;
        };
        let splits = is_combining_mark(after) || (before == '\r' && after == '\n');
        if !splits {
            break;
        }
        cut -= before.len_utf8();
    }
    if cut == 0 { hard } else { cut }
}

/// A count as the number a piece carries. A document cannot have more
/// pieces or lines than this holds; the largest is given if it ever did.
fn as_number(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// What is needed to turn a range of the document into a piece.
struct Pieces<'a> {
    text: &'a str,
    /// Where each line starts, in order.
    line_starts: Vec<usize>,
    /// How many pieces each heading path has had so far (rule 4).
    under: HashMap<Vec<String>, u32>,
    pieces: Vec<ChunkPiece>,
}

impl Pieces<'_> {
    /// The number of the line that holds the byte at `at`, from 1.
    fn line_of(&self, at: usize) -> u32 {
        as_number(self.line_starts.partition_point(|start| *start <= at))
    }

    /// Adds the piece that is the document from `start` to `end`.
    fn push(&mut self, heading_path: &[String], start: usize, end: usize) {
        if end <= start {
            return;
        }
        let under = self.under.entry(heading_path.to_vec()).or_insert(0);
        *under = under.saturating_add(1);
        let number_under_heading = *under;
        self.pieces.push(ChunkPiece {
            heading_path: heading_path.to_vec(),
            number: as_number(self.pieces.len()).saturating_add(1),
            number_under_heading,
            line_start: self.line_of(start),
            line_end: self.line_of(end - 1),
            text: self.text[start..end].to_owned(),
        });
    }
}

/// Splits a document into reference chunks (section 18, rules 1 and 2).
///
/// 1. **Sections.** A line that starts with one to six `#` and a space is a
///    heading. Lines between a line that starts with three backticks or
///    three tildes and the next such line are never headings. A section is
///    a heading and the text up to the next heading of any level. Text
///    before the first heading is a section with no heading. A document
///    with no headings is one section.
/// 2. **Size.** A section longer than `chunk_max` characters is cut at
///    blank lines into pieces no longer than `chunk_max`, each as long as
///    fits. A paragraph longer than `chunk_max` is cut at the last sentence
///    end that fits, or at `chunk_max`.
///
/// Each piece carries its heading path (the headings above it, outermost
/// first, its section's own included), its number in the document, its
/// number under its heading path (rule 4) and its line range, counting
/// lines ended by LF or CRLF (rule 3). The heading line is part of the
/// text of its section's first piece, and the blank lines after a paragraph
/// go with the piece that holds the paragraph: the texts of the pieces put
/// end to end are the document. An empty document gives no pieces.
///
/// `chunk_max` is in characters; a value below 1 is taken as 1.
pub fn split_document(text: &str, chunk_max: u64) -> Vec<ChunkPiece> {
    let max = usize::try_from(chunk_max).unwrap_or(usize::MAX).max(1);
    let lines = lines_of(text);
    let sections = sections_of(text, &lines);
    let mut out = Pieces {
        text,
        line_starts: lines.iter().map(|line| line.start).collect(),
        under: HashMap::new(),
        pieces: Vec::new(),
    };
    for section in &sections {
        let path = &section.heading_path;
        // The piece being filled: where it starts and how many characters
        // it has so far.
        let mut start = lines[section.first].start;
        let mut filled = 0_usize;
        let mut at = section.first;
        while at < section.end {
            // A block is a paragraph with the blank lines after it; a cut
            // "at blank lines" falls between two blocks.
            let block_first = at;
            let mut block_chars = 0_usize;
            while at < section.end {
                let starts_next = at > block_first && lines[at - 1].blank && !lines[at].blank;
                if starts_next {
                    break;
                }
                block_chars = block_chars.saturating_add(lines[at].chars);
                at += 1;
            }
            let block_start = lines[block_first].start;
            let block_end = lines[at - 1].end;
            if filled.saturating_add(block_chars) <= max {
                filled += block_chars;
                continue;
            }
            // The block does not fit beside what is there: what is there is
            // a piece, and the block starts the next one.
            out.push(path, start, block_start);
            start = block_start;
            filled = block_chars;
            // A block longer than the limit is cut at sentence ends, and
            // what is left of it goes on being filled.
            while filled > max {
                let cut = cut_point(&text[start..block_end], max);
                let cut_chars = text[start..start + cut].chars().count();
                out.push(path, start, start + cut);
                start += cut;
                filled -= cut_chars;
            }
        }
        out.push(path, start, lines[section.end - 1].end);
    }
    out.pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn texts(pieces: &[ChunkPiece]) -> Vec<&str> {
        pieces.iter().map(|piece| piece.text.as_str()).collect()
    }

    fn paths(pieces: &[ChunkPiece]) -> Vec<Vec<&str>> {
        pieces
            .iter()
            .map(|piece| piece.heading_path.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn r18_1_a_line_of_one_to_six_hashes_and_a_space_is_a_heading() {
        let doc = "# One\na\n## Two\nb\n###### Six\nc\n";
        let pieces = split_document(doc, 1500);
        assert_eq!(
            texts(&pieces),
            ["# One\na\n", "## Two\nb\n", "###### Six\nc\n"]
        );
        // Seven hashes, no space, or a space before the hashes: not a
        // heading.
        for not_a_heading in ["####### Seven", "#NoSpace", " # Indented", "#\tTab", "#"] {
            let doc = format!("before\n{not_a_heading}\nafter\n");
            let pieces = split_document(&doc, 1500);
            assert_eq!(pieces.len(), 1, "{not_a_heading:?}");
            assert!(pieces[0].heading_path.is_empty());
        }
    }

    #[test]
    fn r18_1_lines_inside_a_fence_are_never_headings() {
        let doc = "# Real\n```sh\n# a comment, not a heading\n```\ntext\n~~~\n## nor this\n~~~\n## Next\nmore\n";
        let pieces = split_document(doc, 1500);
        assert_eq!(paths(&pieces), [vec!["Real"], vec!["Real", "Next"]]);
        assert_eq!(
            pieces[0].text,
            "# Real\n```sh\n# a comment, not a heading\n```\ntext\n~~~\n## nor this\n~~~\n"
        );
        // A fence opened with one mark is closed by the next line that
        // starts with either.
        let mixed = "```\n# inside\n~~~\n# Outside\n";
        assert_eq!(
            paths(&split_document(mixed, 1500)),
            [vec![], vec!["Outside"]]
        );
        // A fence that is never closed runs to the end.
        let open = "# A\n```\n# B\n# C\n";
        assert_eq!(paths(&split_document(open, 1500)), [vec!["A"]]);
    }

    #[test]
    fn r18_1_a_section_is_a_heading_and_the_text_up_to_the_next_heading_of_any_level() {
        let doc = "## Deep first\nx\n# Top\ny\n### Under top\nz\n## Middle\nw\n";
        let pieces = split_document(doc, 1500);
        assert_eq!(
            texts(&pieces),
            [
                "## Deep first\nx\n",
                "# Top\ny\n",
                "### Under top\nz\n",
                "## Middle\nw\n"
            ]
        );
        // The heading path is the headings above the piece, outermost
        // first: a heading ends every heading of its own level or deeper.
        assert_eq!(
            paths(&pieces),
            [
                vec!["Deep first"],
                vec!["Top"],
                vec!["Top", "Under top"],
                vec!["Top", "Middle"],
            ]
        );
    }

    #[test]
    fn r18_1_text_before_the_first_heading_is_a_section_with_no_heading() {
        let doc = "preface line\n\n# First\nbody\n";
        let pieces = split_document(doc, 1500);
        assert_eq!(texts(&pieces), ["preface line\n\n", "# First\nbody\n"]);
        assert_eq!(paths(&pieces), [vec![], vec!["First"]]);
        // A document that starts with a heading has no such section.
        let pieces = split_document("# First\nbody\n", 1500);
        assert_eq!(paths(&pieces), [vec!["First"]]);
    }

    #[test]
    fn r18_1_a_document_with_no_headings_is_one_section() {
        let doc = "one\n\ntwo\n\nthree";
        let pieces = split_document(doc, 1500);
        assert_eq!(texts(&pieces), [doc]);
        assert!(pieces[0].heading_path.is_empty());
        assert_eq!((pieces[0].number, pieces[0].number_under_heading), (1, 1));
        assert!(split_document("", 1500).is_empty());
    }

    #[test]
    fn r18_1_a_heading_text_is_the_line_without_its_marks_and_line_end() {
        let doc = "#   Spaced out  \r\nbody\r\n## \r\nempty heading\r\n";
        let pieces = split_document(doc, 1500);
        assert_eq!(paths(&pieces), [vec!["Spaced out"], vec!["Spaced out", ""]]);
    }

    #[test]
    fn r18_2_a_long_section_is_cut_at_blank_lines_each_piece_as_long_as_fits() {
        // Four paragraphs of 40 characters each with a blank line after:
        // 42 characters a block.
        let para = format!("{}\n\n", "p".repeat(40));
        assert_eq!(para.chars().count(), 42);
        let doc = para.repeat(4);
        // Two blocks fit in 100 and three do not.
        let pieces = split_document(&doc, 100);
        assert_eq!(texts(&pieces), [para.repeat(2), para.repeat(2)]);
        // Three fit in 126 exactly.
        let pieces = split_document(&doc, 126);
        assert_eq!(texts(&pieces), [para.repeat(3), para.clone()]);
        // All four fit in 168: the section is not cut.
        assert_eq!(split_document(&doc, 168).len(), 1);
        assert_eq!(split_document(&doc, 167).len(), 2);
    }

    #[test]
    fn r18_2_a_cut_at_blank_lines_leaves_paragraphs_whole() {
        let doc = "# H\n\nalpha line one\nalpha line two\n\nbeta line one\nbeta line two\n";
        // The limit falls inside the second paragraph: the cut is before
        // it, at the blank line.
        let pieces = split_document(doc, 50);
        assert_eq!(
            texts(&pieces),
            [
                "# H\n\nalpha line one\nalpha line two\n\n",
                "beta line one\nbeta line two\n"
            ]
        );
        assert_eq!(paths(&pieces), [vec!["H"], vec!["H"]]);
    }

    #[test]
    fn r18_2_a_long_paragraph_is_cut_at_the_last_sentence_end_that_fits() {
        let doc = "First sentence here. Second one follows! Third asks why? Fourth ends.";
        // 45 characters reach into the third sentence; the last sentence
        // end that fits is after "follows!".
        let pieces = split_document(doc, 45);
        assert_eq!(
            texts(&pieces),
            [
                "First sentence here. Second one follows! ",
                "Third asks why? Fourth ends."
            ]
        );
        // A full stop inside a word or a number is not a sentence end.
        let doc = "Version 3.14 of file.rs is slow. The rest follows on and on";
        let pieces = split_document(doc, 40);
        assert_eq!(pieces[0].text, "Version 3.14 of file.rs is slow. ");
        // A sentence end before a line end counts.
        let doc = "Line one ends.\nline two has no end and goes on and on";
        let pieces = split_document(doc, 30);
        assert_eq!(pieces[0].text, "Line one ends.\n");
    }

    #[test]
    fn r18_2_a_paragraph_with_no_sentence_end_that_fits_is_cut_at_chunk_max() {
        let doc = "x".repeat(250);
        let pieces = split_document(&doc, 100);
        assert_eq!(
            pieces
                .iter()
                .map(|p| p.text.chars().count())
                .collect::<Vec<_>>(),
            [100, 100, 50]
        );
        // The limit is in characters, not bytes.
        let doc = "é".repeat(250);
        let pieces = split_document(&doc, 100);
        assert_eq!(
            pieces
                .iter()
                .map(|p| p.text.chars().count())
                .collect::<Vec<_>>(),
            [100, 100, 50]
        );
    }

    #[test]
    fn r4_10_a_cut_never_splits_a_combining_sequence() {
        // 99 letters, then a letter with a combining accent across the
        // limit of 100.
        let doc = format!("{}e\u{301}{}", "a".repeat(99), "b".repeat(50));
        let pieces = split_document(&doc, 100);
        assert_eq!(pieces[0].text, "a".repeat(99));
        assert!(pieces[1].text.starts_with("e\u{301}b"));
        // Nor the two characters of a CRLF.
        let doc = format!("{}\r\n{}", "a".repeat(99), "b".repeat(50));
        let pieces = split_document(&doc, 100);
        assert_eq!(pieces[0].text, "a".repeat(99));
        // A sequence longer than the limit cannot be kept whole: the limit
        // holds.
        let doc = format!("e{}", "\u{301}".repeat(30));
        let pieces = split_document(&doc, 10);
        assert!(pieces.iter().all(|p| p.text.chars().count() <= 10));
        assert_eq!(
            pieces.iter().map(|p| p.text.as_str()).collect::<String>(),
            doc
        );
        // A space that carries a mark is not taken off it after a sentence
        // end.
        let doc = "Sentence one. \u{301}and the rest of it goes on";
        let pieces = split_document(doc, 20);
        assert_eq!(pieces[0].text, "Sentence one.");
        assert!(pieces[1].text.starts_with(" \u{301}and"));
    }

    #[test]
    fn r18_3_each_piece_has_its_number_in_the_document_and_its_line_range() {
        let doc = "intro\n\n# A\r\nline 4\r\nline 5\r\n\r\n## B\nline 8\n# C\nlast line, no end";
        let pieces = split_document(doc, 1500);
        assert_eq!(
            pieces.iter().map(|p| p.number).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        // Lines are ended by LF or CRLF; a lone CR ends nothing.
        assert_eq!(
            pieces
                .iter()
                .map(|p| (p.line_start, p.line_end))
                .collect::<Vec<_>>(),
            [(1, 2), (3, 6), (7, 8), (9, 10)]
        );
        let lone_cr = split_document("a\rb\rc", 1500);
        assert_eq!((lone_cr[0].line_start, lone_cr[0].line_end), (1, 1));
    }

    #[test]
    fn r18_3_pieces_cut_inside_a_line_share_that_line() {
        let doc = "First sentence here. Second one follows! Third asks why?\nnext line\n";
        let pieces = split_document(doc, 45);
        assert_eq!(pieces.len(), 2);
        assert_eq!((pieces[0].line_start, pieces[0].line_end), (1, 1));
        assert_eq!((pieces[1].line_start, pieces[1].line_end), (1, 2));
    }

    #[test]
    fn r18_3_the_hash_of_a_chunk_is_the_hash_of_its_text() {
        let pieces = split_document("# A\none\n# B\ntwo\n", 1500);
        assert_eq!(text_hash(&pieces[0]), ContentHash::of_text("# A\none\n"));
        assert_ne!(text_hash(&pieces[0]), text_hash(&pieces[1]));
        // Indexing the same text again gives the same hashes (rule 5: an
        // unchanged chunk is left alone), and a change elsewhere in the
        // document leaves this chunk's hash as it was.
        let again = split_document("# A\none\n# B\ntwo, changed\n", 1500);
        assert_eq!(text_hash(&again[0]), text_hash(&pieces[0]));
        assert_ne!(text_hash(&again[1]), text_hash(&pieces[1]));
    }

    #[test]
    fn r18_4_a_piece_is_numbered_under_its_heading_path() {
        let para = format!("{}\n\n", "p".repeat(40));
        let doc = format!(
            "{para}{para}{para}# A\n\n{para}{para}{para}## Notes\n{para}# B\n## Notes\n{para}## Notes\n{para}"
        );
        let pieces = split_document(&doc, 100);
        let seen: Vec<(Vec<&str>, u32, u32)> = pieces
            .iter()
            .map(|p| {
                (
                    p.heading_path.iter().map(String::as_str).collect(),
                    p.number,
                    p.number_under_heading,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (vec![], 1, 1),
                (vec![], 2, 2),
                (vec!["A"], 3, 1),
                (vec!["A"], 4, 2),
                (vec!["A", "Notes"], 5, 1),
                (vec!["B"], 6, 1),
                // The same heading under another parent is another path;
                // the same path a second time goes on counting.
                (vec!["B", "Notes"], 7, 1),
                (vec!["B", "Notes"], 8, 2),
            ]
        );
    }

    #[test]
    fn r18_4_a_change_inside_one_section_keeps_the_identity_of_the_others() {
        let before = split_document("# A\none\n# B\ntwo\n# C\nthree\n", 1500);
        let after = split_document(
            "# A\none\nand more\n\nand more\n# B\ntwo\n# C\nthree\n",
            1500,
        );
        let identity = |p: &ChunkPiece| (p.heading_path.clone(), p.number_under_heading);
        assert_eq!(identity(&before[1]), identity(&after[1]));
        assert_eq!(identity(&before[2]), identity(&after[2]));
        assert_eq!(text_hash(&before[2]), text_hash(&after[2]));
    }

    #[test]
    fn r18_2_a_chunk_max_below_1_is_taken_as_1() {
        let pieces = split_document("abc", 0);
        assert_eq!(texts(&pieces), ["a", "b", "c"]);
    }

    /// Documents made to be awkward: headings, fences, blank lines, long
    /// lines, no line ends, only punctuation, combining marks, CRLF.
    fn hostile_document() -> impl Strategy<Value = String> {
        let line = prop_oneof![
            Just(String::new()),
            Just("   ".to_owned()),
            Just("```".to_owned()),
            Just("~~~".to_owned()),
            "#{1,7} [a-z ]{0,12}",
            "[a-z .!?]{0,80}",
            "[!-/:-@]{0,60}",
            "[a-z]{100,400}",
            "(e\u{301}|\u{301}|a|\\.| ){0,60}",
            any::<String>(),
        ];
        let line_end = prop_oneof![Just("\n"), Just("\r\n"), Just("\r"), Just("")];
        let structured = proptest::collection::vec((line, line_end), 0..40).prop_map(|parts| {
            parts
                .into_iter()
                .map(|(line, end)| format!("{line}{end}"))
                .collect::<String>()
        });
        prop_oneof![
            structured,
            any::<String>(),
            proptest::collection::vec(any::<u8>(), 0..2000)
                .prop_filter_map("valid UTF-8", |bytes| String::from_utf8(bytes).ok()),
            proptest::collection::vec(any::<u8>(), 0..2000)
                .prop_map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            "[^\\n]{0,3000}",
            "[!-/:-@\\[-`{-~\\n ]{0,2000}",
            "\\PC{0,50}(\u{301}){0,300}",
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
        fn r18_2_any_document_is_cut_into_pieces_within_the_limit_that_give_it_back(
            doc in hostile_document(),
            chunk_max in prop_oneof![1_u64..40, 100_u64..400, Just(1500_u64)],
        ) {
            let pieces = split_document(&doc, chunk_max);
            // Put back together they give the document.
            let whole: String = pieces.iter().map(|p| p.text.as_str()).collect();
            prop_assert_eq!(&whole, &doc);
            // Never a chunk over the limit, never an empty one.
            for piece in &pieces {
                let count = piece.text.chars().count() as u64;
                prop_assert!(count >= 1);
                prop_assert!(count <= chunk_max, "{} characters", count);
            }
            prop_assert_eq!(pieces.is_empty(), doc.is_empty());
            // The same document gives the same pieces.
            prop_assert_eq!(&split_document(&doc, chunk_max), &pieces);
        }

        #[test]
        fn r18_3_numbers_and_line_ranges_follow_the_document(
            doc in hostile_document(),
            chunk_max in prop_oneof![1_u64..40, 100_u64..400],
        ) {
            let pieces = split_document(&doc, chunk_max);
            let mut under: HashMap<Vec<String>, u32> = HashMap::new();
            let mut before = 0_usize;
            for (at, piece) in pieces.iter().enumerate() {
                prop_assert_eq!(piece.number as usize, at + 1);
                let count = under.entry(piece.heading_path.clone()).or_insert(0);
                *count += 1;
                prop_assert_eq!(piece.number_under_heading, *count);
                // The first line of a piece is one more than the line ends
                // before it; its last line is the line of its last
                // character.
                let line_ends_before = doc[..before].matches('\n').count();
                prop_assert_eq!(piece.line_start as usize, line_ends_before + 1);
                let inside = &piece.text[..piece.text.len() - last_char_len(&piece.text)];
                prop_assert_eq!(
                    piece.line_end as usize,
                    line_ends_before + inside.matches('\n').count() + 1
                );
                prop_assert!(piece.line_start <= piece.line_end);
                before += piece.text.len();
            }
        }

        #[test]
        fn r18_1_a_piece_under_a_heading_path_starts_its_section_with_that_heading(
            doc in hostile_document(),
        ) {
            let pieces = split_document(&doc, 1500);
            for piece in &pieces {
                if piece.number_under_heading == 1 && !piece.heading_path.is_empty() {
                    let first_line = piece.text.lines().next().unwrap_or("");
                    let heading = heading_of(first_line);
                    prop_assert!(heading.is_some(), "{first_line:?}");
                    let text = heading.map(|(_, text)| text.to_owned());
                    prop_assert_eq!(text.as_ref(), piece.heading_path.last());
                    prop_assert!(piece.heading_path.len() <= 6);
                }
            }
        }

        #[test]
        fn r4_10_a_piece_starts_inside_a_combining_sequence_only_when_the_limit_forces_it(
            doc in "(e\u{301}|o\u{308}\u{304}|\u{301}|a|b|\\. |\n){0,300}",
            chunk_max in 2_u64..30,
        ) {
            let pieces = split_document(&doc, chunk_max);
            for pair in pieces.windows(2) {
                let starts_with_mark = pair[1].text.chars().next().is_some_and(is_combining_mark);
                // A mark at the start of a line combines with nothing: a
                // line end carries no mark.
                let after_line_end = pair[0].text.ends_with('\n');
                if starts_with_mark && !after_line_end {
                    // Then the piece before is one sequence from its start:
                    // moving the cut back would have left nothing.
                    prop_assert!(
                        pair[0].text.chars().skip(1).all(is_combining_mark),
                        "{:?} | {:?}", pair[0].text, pair[1].text
                    );
                }
            }
        }
    }

    /// The length in bytes of the last character of a text that is not
    /// empty.
    fn last_char_len(text: &str) -> usize {
        text.chars().next_back().map_or(0, char::len_utf8)
    }
}
