// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Documents, reference chunks and the rows of the exact-word index
//! (SPEC.md sections 5.6, 6.4 and 18).
//!
//! A reference chunk is searchable text with a meaning vector. It is not an
//! element: it has no relationship vector, is never offered unasked, is never
//! in a context and is never pruned.

use crate::ids::{ChunkId, DocId, NodeId};
use crate::meaning::MeaningVector;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

/// A hash of some bytes: SHA-256, written as 64 lower-case hexadecimal
/// digits. Used for the text of a chunk, a whole document, the built-in
/// table and the calibration file (sections 5.6, 6.1, 6.3 and 18).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContentHash(pub String);

impl ContentHash {
    /// The hash of these bytes.
    pub fn of_bytes(bytes: &[u8]) -> Self {
        use fmt::Write as _;
        let digest = Sha256::digest(bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            // Writing to a String cannot fail.
            let _ = write!(hex, "{byte:02x}");
        }
        ContentHash(hex)
    }

    /// The hash of this text as UTF-8.
    pub fn of_text(text: &str) -> Self {
        Self::of_bytes(text.as_bytes())
    }

    /// The hexadecimal text of the hash.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An indexed document (section 5.6).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRow {
    /// The document's id.
    pub id: DocId,
    /// Its path in the normal form of section 5.4.
    pub path: String,
    /// The hash of the whole file when it was last indexed.
    pub file_hash: ContentHash,
    /// Whether it lies in a kept folder (section 18).
    pub kept: bool,
    /// Set by an action that touched it; cleared when its hash has been
    /// compared and it has been indexed again if it changed.
    pub marked: bool,
}

/// What makes a chunk the same chunk (section 18, rule 4): its document's
/// path, its heading path and its number under that heading path.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChunkIdentity {
    /// The document's path in normal form.
    pub path: String,
    /// The headings above the chunk, outermost first.
    pub heading_path: Vec<String>,
    /// The chunk's number under that heading path, from 1.
    pub number: u32,
}

/// A reference chunk (sections 5.6 and 18, rule 3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChunkRow {
    /// The chunk's id.
    pub id: ChunkId,
    /// The document it is a section of.
    pub doc: DocId,
    /// The headings above it, outermost first.
    pub heading_path: Vec<String>,
    /// Its number in the document, from 1, in document order.
    pub number: u32,
    /// Its number under its heading path, from 1 (the identity of rule 4).
    pub number_under_heading: u32,
    /// The first line of the chunk, from 1, counting lines ended by LF or
    /// CRLF.
    pub line_start: u32,
    /// The last line of the chunk.
    pub line_end: u32,
    /// Its text.
    pub text: String,
    /// The hash of its text.
    pub text_hash: ContentHash,
    /// Its meaning vector with the id of the component that made it
    /// (`meaning_by`); empty where none could be computed.
    pub vector: Option<MeaningVector>,
}

/// One piece of a document as the splitter of section 18 gives it (rules 1
/// to 3), before it has an id, a hash or a vector: what the part that reads
/// and splits a document hands to the part that stores it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkPiece {
    /// The headings above the piece, outermost first; empty for text
    /// before the first heading and for a document with no headings.
    pub heading_path: Vec<String>,
    /// Its number in the document, from 1, in document order.
    pub number: u32,
    /// Its number under its heading path, from 1 (rule 4).
    pub number_under_heading: u32,
    /// The first line of the piece, from 1, counting lines ended by LF or
    /// CRLF.
    pub line_start: u32,
    /// The last line of the piece.
    pub line_end: u32,
    /// Its text.
    pub text: String,
}

/// What a row of the exact-word index points at (section 6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    /// An element, by node.
    Element(NodeId),
    /// A reference chunk.
    Chunk(ChunkId),
}

impl Default for Holder {
    fn default() -> Self {
        Holder::Element(NodeId(0))
    }
}

/// The two kinds of entry in the exact-word index (section 6.4).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WordKind {
    /// A word: an unbroken run of letters, digits and `_`, in lower case,
    /// not in the stop list.
    #[default]
    Word,
    /// An identifying word, indexed whole, in lower case.
    Identifying,
}

/// One row of the exact-word index: this holder's text holds this word
/// (section 6.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WordRow {
    /// Whether `word` is a plain word or an identifying word.
    pub kind: WordKind,
    /// The word, in lower case.
    pub word: String,
    /// The element or chunk that holds it.
    pub holder: Holder,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_hash_is_sha_256_in_lower_case_hex() {
        // The published test vectors of SHA-256.
        assert_eq!(
            ContentHash::of_text("").as_str(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            ContentHash::of_text("abc").as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(ContentHash::of_bytes(b"abc"), ContentHash::of_text("abc"));
    }

    #[test]
    fn r18_5_a_changed_text_has_another_hash() {
        assert_ne!(
            ContentHash::of_text("the archive rejects a batch"),
            ContentHash::of_text("the archive rejects a batch.")
        );
    }

    #[test]
    fn r18_4_chunk_identity_is_path_heading_path_and_number() {
        let a = ChunkIdentity {
            path: "/notes/a.md".into(),
            heading_path: vec!["Setup".into(), "Keys".into()],
            number: 1,
        };
        let mut b = a.clone();
        assert_eq!(a, b);
        b.number = 2;
        assert_ne!(a, b);
        let mut c = a.clone();
        c.heading_path.pop();
        assert_ne!(a, c);
        let mut d = a.clone();
        d.path = "/notes/b.md".into();
        assert_ne!(a, d);
    }
}
