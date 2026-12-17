// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The text a meaning vector is made from (SPEC.md section 6.2), and the
//! text the exact-word index reads (section 6.4, "What is indexed").
//!
//! For an element the vector is made from `gist`, then `when`, `do`, `why`
//! where it has them, and not from `body`. For a reference chunk it is made
//! from its heading path and its text. For a query it is made from the
//! words of the query. The vectors of a situation and of the context of a
//! point are made in the `context` module (section 7.2).
//!
//! A stub or a trace keeps the vector it had when its text was cut: cutting
//! text (stage D) never calls for a new vector. On a change of component
//! its vector is computed again from the text it still has, which is what
//! [`element_vector_text`] gives for it.

use crate::Env;
use mem_types::{ElementVersion, EmbedUse, MeaningVector};

/// The text an element's meaning vector is made from: `gist`, then `when`,
/// `do`, `why` where it has them, one to a line. Not `body` (section 6.2,
/// row 1).
pub fn element_vector_text(version: &ElementVersion) -> String {
    let mut parts: Vec<&str> = vec![version.gist.as_str()];
    for field in [&version.when, &version.do_, &version.why] {
        if let Some(text) = field
            && !text.is_empty()
        {
            parts.push(text.as_str());
        }
    }
    parts.join("\n")
}

/// The text the exact-word index reads for an element: `gist`, `body`,
/// `when`, `do`, `why` (section 6.4, "What is indexed").
pub fn element_index_text(version: &ElementVersion) -> String {
    let mut parts: Vec<&str> = vec![version.gist.as_str()];
    for field in [&version.body, &version.when, &version.do_, &version.why] {
        if let Some(text) = field
            && !text.is_empty()
        {
            parts.push(text.as_str());
        }
    }
    parts.join("\n")
}

/// The text a reference chunk's meaning vector is made from, and the text
/// the exact-word index reads for it: its heading path, outermost first,
/// then its text (section 6.2, row 2; section 6.4).
pub fn chunk_vector_text(heading_path: &[String], text: &str) -> String {
    if heading_path.is_empty() {
        text.to_owned()
    } else {
        format!("{}\n{}", heading_path.join("\n"), text)
    }
}

/// The text a query's meaning vector is made from: the words of the query
/// as given (section 6.2, row 5).
pub fn query_vector_text(words: &str) -> &str {
    words.trim()
}

/// The vector of one text, for use at a point, a query or a write. `None`
/// where the component gives none: the form "none", a text it knows nothing
/// of, an empty text, or a failure, after which the caller runs as with no
/// component (section 6.5). Never called inside a transaction (section
/// 22.1, rule 5).
pub fn embed_one(env: &Env<'_>, text: &str, used_for: EmbedUse) -> Option<MeaningVector> {
    if text.trim().is_empty() || env.meaning.id().is_none() {
        return None;
    }
    match env.meaning.embed(&[text], used_for) {
        Ok(mut vectors) if vectors.len() == 1 => vectors.pop().flatten(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::ElementKind;

    fn procedure() -> ElementVersion {
        ElementVersion {
            kind: ElementKind::Procedure,
            gist: "publish through the staging queue".into(),
            body: Some("the long body".into()),
            when: Some("a batch is ready".into()),
            do_: Some("submit to staging, then promote".into()),
            why: Some("the archive checks manifests".into()),
            ..ElementVersion::default()
        }
    }

    #[test]
    fn r6_2_1_an_element_s_vector_is_made_from_gist_when_do_why_and_not_body() {
        let text = element_vector_text(&procedure());
        assert_eq!(
            text,
            "publish through the staging queue\na batch is ready\nsubmit to staging, then promote\nthe archive checks manifests"
        );
        assert!(!text.contains("long body"));
        let fact = ElementVersion {
            gist: "a fact".into(),
            body: Some("its body".into()),
            ..ElementVersion::default()
        };
        assert_eq!(element_vector_text(&fact), "a fact");
    }

    #[test]
    fn r6_2_1_a_stub_s_text_is_what_it_still_has() {
        let mut stub = procedure();
        stub.body = None;
        stub.when = None;
        stub.do_ = None;
        stub.why = None;
        assert_eq!(
            element_vector_text(&stub),
            "publish through the staging queue"
        );
    }

    #[test]
    fn r6_2_2_a_chunk_s_vector_is_made_from_its_heading_path_and_its_text() {
        let headings = vec!["Guide".to_owned(), "Publishing".to_owned()];
        assert_eq!(
            chunk_vector_text(&headings, "Use the queue."),
            "Guide\nPublishing\nUse the queue."
        );
        assert_eq!(chunk_vector_text(&[], "No heading."), "No heading.");
    }

    #[test]
    fn r6_2_5_a_query_s_vector_is_made_from_its_words() {
        assert_eq!(
            query_vector_text("  manifest checksum "),
            "manifest checksum"
        );
    }

    #[test]
    fn r6_4_3_the_index_reads_gist_body_when_do_and_why() {
        let text = element_index_text(&procedure());
        for part in [
            "publish through the staging queue",
            "the long body",
            "a batch is ready",
            "submit to staging, then promote",
            "the archive checks manifests",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }
}
