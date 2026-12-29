// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Reference chunks and kept documents as stored (SPEC.md sections 5.6 and
//! 18, rules 3 to 6, the kept folders, and "Elements written about a
//! chunk").
//!
//! A reference chunk is searchable text with a meaning vector. It is not an
//! element: it has no weights, is never offered unasked, is never in a
//! context and is never pruned (section 23, rule 11). Nothing in this
//! module writes a relationship vector.
//!
//! Reading the file, the UTF-8 and `DOC_MAX` checks, the allowed folders
//! and the splitting of rules 1 and 2 are done by the caller. This module
//! is handed the pieces ([`mem_types::ChunkPiece`]) and stores them, in
//! transactions of about `STORE_BATCH` rows each so that bulk work never
//! holds other writers out (section 22.1, rule 6). The vectors are computed
//! before any transaction begins (rule 5).

use crate::Env;
use crate::transaction::{IdPool, run};
use crate::triggers::normal_path;
use crate::vector_text::chunk_vector_text;
use mem_types::{
    ChunkId, ChunkIdentity, ChunkPiece, ChunkRow, ContentHash, DocId, DocumentRow, ElementNode,
    ElementVersion, EmbedUse, ErrorCode, Holder, IdKind, MeaningVector, MemError, MemResult,
    Source, Store, StoreResult, TriggerSpec, Txn, WordRow,
};
use std::collections::{BTreeMap, BTreeSet};

/// A document as the caller read and split it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexInput {
    /// The document's path in the normal form of section 5.4.
    pub path: String,
    /// The hash of the whole file.
    pub file_hash: ContentHash,
    /// Whether it lies in a kept folder.
    pub kept: bool,
    /// Its pieces, in document order (section 18, rules 1 to 3).
    pub pieces: Vec<ChunkPiece>,
}

/// A document ready to be stored: each piece with the hash of its text and
/// its meaning vector.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedIndex {
    /// What was given.
    pub input: IndexInput,
    /// The hash of each piece's text, in the same order.
    pub hashes: Vec<ContentHash>,
    /// The vector of each piece, in the same order. Empty for a piece whose
    /// stored chunk is unchanged, and where the component gave none.
    pub vectors: Vec<Option<MeaningVector>>,
}

/// What an indexing did (section 30.3, `index`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexCounts {
    /// Chunks added.
    pub added: u64,
    /// Chunks whose text changed.
    pub changed: u64,
    /// Chunks removed.
    pub removed: u64,
}

/// The identity of a piece within its document: its heading path and its
/// number under that heading path (section 18, rule 4).
type Place = (Vec<String>, u32);

/// The identity of a stored chunk (section 18, rule 4): the same chunk when
/// its path, its heading path and its number under that heading path are
/// the same.
pub fn identity_of(document: &DocumentRow, chunk: &ChunkRow) -> ChunkIdentity {
    ChunkIdentity {
        path: document.path.clone(),
        heading_path: chunk.heading_path.clone(),
        number: chunk.number_under_heading,
    }
}

/// Checks the pieces of a document and computes what storing them needs,
/// before any transaction begins: the hash of each piece's text, and a
/// vector for each piece whose text is new or changed, asked for in calls
/// of at most `EMBED_BATCH` texts. A piece over `CHUNK_MAX` characters is
/// refused with `too_large`; two pieces with one identity are refused with
/// `bad_argument`. If the component fails, the pieces are stored without
/// vectors until `mem recompute` fills them in (section 6.5).
pub fn prepare_index(txn: &dyn Txn, env: &Env<'_>, input: IndexInput) -> MemResult<PreparedIndex> {
    let mut seen: BTreeSet<Place> = BTreeSet::new();
    for piece in &input.pieces {
        let length = u64::try_from(piece.text.chars().count()).unwrap_or(u64::MAX);
        if length > env.config.chunk_max {
            return Err(MemError::refused(
                ErrorCode::TooLarge,
                format!(
                    "a piece of {length} characters is over CHUNK_MAX ({})",
                    env.config.chunk_max
                ),
            ));
        }
        if !seen.insert((piece.heading_path.clone(), piece.number_under_heading)) {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                "two pieces of the document have the same heading path and number",
            ));
        }
    }
    let hashes: Vec<ContentHash> = input
        .pieces
        .iter()
        .map(|piece| ContentHash::of_text(&piece.text))
        .collect();

    // A chunk whose hash is unchanged is left alone, so it needs no vector.
    let mut stored: BTreeMap<Place, ContentHash> = BTreeMap::new();
    if let Some(document) = txn.document_by_path(&input.path)? {
        for chunk in txn.chunks_of_document(document.id)? {
            if chunk.vector.is_some() {
                stored.insert(
                    (chunk.heading_path, chunk.number_under_heading),
                    chunk.text_hash,
                );
            }
        }
    }
    let mut vectors: Vec<Option<MeaningVector>> = vec![None; input.pieces.len()];
    if env.meaning.id().is_some() {
        let wanted: Vec<usize> = (0..input.pieces.len())
            .filter(|at| {
                let piece = &input.pieces[*at];
                stored.get(&(piece.heading_path.clone(), piece.number_under_heading))
                    != Some(&hashes[*at])
            })
            .collect();
        let batch = usize::try_from(env.config.embed_batch)
            .unwrap_or(usize::MAX)
            .max(1);
        'batches: for group in wanted.chunks(batch) {
            let texts: Vec<String> = group
                .iter()
                .map(|at| {
                    chunk_vector_text(&input.pieces[*at].heading_path, &input.pieces[*at].text)
                })
                .collect();
            let borrowed: Vec<&str> = texts.iter().map(String::as_str).collect();
            match env.meaning.embed(&borrowed, EmbedUse::Bulk) {
                Ok(found) if found.len() == group.len() => {
                    for (at, vector) in group.iter().zip(found) {
                        vectors[*at] = vector;
                    }
                }
                // The component failed: no weight changes, and the rest is
                // stored without vectors.
                _ => break 'batches,
            }
        }
    }
    Ok(PreparedIndex {
        input,
        hashes,
        vectors,
    })
}

/// Replaces the rows of the exact-word index for a chunk with those of its
/// heading path and text (section 6.4, "What is indexed"). Gives how many
/// rows were written.
fn index_chunk(txn: &mut dyn Txn, env: &Env<'_>, chunk: &ChunkRow) -> StoreResult<u64> {
    let holder = Holder::Chunk(chunk.id);
    txn.delete_words_of(holder)?;
    let mut written = 0u64;
    for (kind, word) in env
        .words
        .entries(&chunk_vector_text(&chunk.heading_path, &chunk.text))
    {
        txn.put_word(&WordRow { kind, word, holder })?;
        written += 1;
    }
    Ok(written)
}

/// Deletes a chunk with its index entries. Nothing learned is lost,
/// because a chunk has no weights (section 18, rule 5).
fn delete_chunk(txn: &mut dyn Txn, chunk: ChunkId) -> StoreResult<()> {
    txn.delete_words_of(Holder::Chunk(chunk))?;
    txn.delete_chunk(chunk)
}

/// The document row for a path, made if the path is new. A new row has an
/// empty file hash until the indexing that made it is complete.
fn document_row(
    txn: &mut dyn Txn,
    ids: &mut IdPool<'_>,
    path: &str,
    kept: bool,
) -> MemResult<DocumentRow> {
    if let Some(row) = txn.document_by_path(path)? {
        return Ok(row);
    }
    let row = DocumentRow {
        id: DocId(ids.take(IdKind::Document)?),
        path: path.to_owned(),
        file_hash: ContentHash::default(),
        kept,
        marked: false,
    };
    txn.put_document(&row)?;
    Ok(row)
}

/// Stores the pieces `from..` of a prepared document until about
/// `STORE_BATCH` rows are written, and gives the index of the first piece
/// not yet stored (section 18, rules 3 and 5).
fn store_pieces(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    ids: &mut IdPool<'_>,
    prepared: &PreparedIndex,
    from: usize,
) -> MemResult<(usize, IndexCounts)> {
    let input = &prepared.input;
    let document = document_row(txn, ids, &input.path, input.kept)?;
    let mut stored: BTreeMap<Place, ChunkRow> = txn
        .chunks_of_document(document.id)?
        .into_iter()
        .map(|chunk| {
            (
                (chunk.heading_path.clone(), chunk.number_under_heading),
                chunk,
            )
        })
        .collect();
    let mut counts = IndexCounts::default();
    let mut written = 0u64;
    let mut at = from;
    while at < input.pieces.len() && written < env.config.store_batch {
        let piece = &input.pieces[at];
        let hash = &prepared.hashes[at];
        let place = (piece.heading_path.clone(), piece.number_under_heading);
        match stored.remove(&place) {
            // A chunk whose hash is unchanged is left alone; only where it
            // stands in the document may have moved.
            Some(old) if old.text_hash == *hash => {
                let moved = old.number != piece.number
                    || old.line_start != piece.line_start
                    || old.line_end != piece.line_end;
                if moved {
                    txn.put_chunk(&ChunkRow {
                        number: piece.number,
                        line_start: piece.line_start,
                        line_end: piece.line_end,
                        ..old
                    })?;
                    written += 1;
                }
            }
            // A changed chunk has its text, vector and index entries
            // replaced.
            Some(old) => {
                let chunk = ChunkRow {
                    number: piece.number,
                    line_start: piece.line_start,
                    line_end: piece.line_end,
                    text: piece.text.clone(),
                    text_hash: hash.clone(),
                    vector: prepared.vectors[at].clone(),
                    ..old
                };
                txn.put_chunk(&chunk)?;
                written += 1 + index_chunk(txn, env, &chunk)?;
                counts.changed += 1;
            }
            None => {
                let chunk = ChunkRow {
                    id: ChunkId(ids.take(IdKind::Chunk)?),
                    doc: document.id,
                    heading_path: piece.heading_path.clone(),
                    number: piece.number,
                    number_under_heading: piece.number_under_heading,
                    line_start: piece.line_start,
                    line_end: piece.line_end,
                    text: piece.text.clone(),
                    text_hash: hash.clone(),
                    vector: prepared.vectors[at].clone(),
                };
                txn.put_chunk(&chunk)?;
                written += 1 + index_chunk(txn, env, &chunk)?;
                counts.added += 1;
            }
        }
        at += 1;
    }
    Ok((at, counts))
}

/// Removes up to `STORE_BATCH` chunks of a document whose identity is not
/// among `keep`, and gives how many were removed (section 18, rule 5: a
/// chunk that is gone from the document is removed).
fn remove_gone(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    path: &str,
    keep: &BTreeSet<Place>,
) -> MemResult<u64> {
    let Some(document) = txn.document_by_path(path)? else {
        return Ok(0);
    };
    let mut removed = 0u64;
    for chunk in txn.chunks_of_document(document.id)? {
        if removed >= env.config.store_batch {
            break;
        }
        if !keep.contains(&(chunk.heading_path.clone(), chunk.number_under_heading)) {
            delete_chunk(txn, chunk.id)?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// The elements whose current version has the document's path as an own
/// trigger: those written or revised with one of its chunks in `sources[]`
/// (section 18, "Elements written about a chunk"), in order of node id.
/// They are found through the trigger, without reading every element.
pub fn elements_about_document(
    txn: &dyn Txn,
    path: &str,
) -> MemResult<Vec<(ElementNode, ElementVersion)>> {
    let Some(trigger) = txn.trigger_by_spec(&TriggerSpec::DocumentPath(path.to_owned()))? else {
        return Ok(Vec::new());
    };
    let mut about = Vec::new();
    for entry in txn.weights_to(trigger.node)? {
        let Some(node) = txn.element_node(entry.owner)? else {
            continue;
        };
        let Some(version) = txn.element_version(node.current)? else {
            continue;
        };
        let points_in = version.sources.iter().any(|source| match source {
            Source::Chunk { identity, .. } => identity.path == path,
            Source::Document { path: theirs } => theirs == path,
            Source::Element { .. } | Source::Turn { .. } => false,
        });
        if points_in {
            about.push((node, version));
        }
    }
    Ok(about)
}

/// Whether an element's sources no longer match the text they were written
/// about: such an element is listed marked `source changed` (section 10,
/// step 5; section 18, rule 6).
pub fn source_changed(version: &ElementVersion) -> bool {
    version
        .sources
        .iter()
        .any(|source| matches!(source, Source::Document { .. }))
}

/// Sources follow the text (section 18, rule 6), for the elements after
/// `after` in order of node id, at most `STORE_BATCH` of them. When the
/// text under an identity named in a `sources[]` changed or went, that
/// source follows the chunk of the same document whose hash equals the one
/// kept, if there is one. Otherwise it stays as the path alone. Gives the
/// last element looked at, or none when all are done.
fn follow_sources(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    path: &str,
    after: Option<mem_types::NodeId>,
) -> MemResult<Option<mem_types::NodeId>> {
    let chunks: Vec<ChunkRow> = match txn.document_by_path(path)? {
        Some(document) => txn.chunks_of_document(document.id)?,
        None => Vec::new(),
    };
    let limit = usize::try_from(env.config.store_batch).unwrap_or(usize::MAX);
    let mut last = None;
    let waiting: Vec<(ElementNode, ElementVersion)> = elements_about_document(txn, path)?
        .into_iter()
        .filter(|(node, _)| after.is_none_or(|done| node.node > done))
        .take(limit)
        .collect();
    for (node, mut version) in waiting {
        last = Some(node.node);
        let mut followed: Vec<Source> = Vec::with_capacity(version.sources.len());
        for source in &version.sources {
            let next = match source {
                Source::Chunk {
                    identity,
                    text_hash,
                } if identity.path == path => {
                    let same_place = chunks.iter().any(|chunk| {
                        chunk.heading_path == identity.heading_path
                            && chunk.number_under_heading == identity.number
                            && chunk.text_hash == *text_hash
                    });
                    let same_text = chunks.iter().find(|chunk| chunk.text_hash == *text_hash);
                    match (same_place, same_text) {
                        (true, _) => source.clone(),
                        (false, Some(chunk)) => Source::Chunk {
                            identity: ChunkIdentity {
                                path: path.to_owned(),
                                heading_path: chunk.heading_path.clone(),
                                number: chunk.number_under_heading,
                            },
                            text_hash: text_hash.clone(),
                        },
                        (false, None) => Source::Document {
                            path: path.to_owned(),
                        },
                    }
                }
                other => other.clone(),
            };
            if !followed.contains(&next) {
                followed.push(next);
            }
        }
        if followed != version.sources {
            version.sources = followed;
            txn.put_element_version(&version)?;
        }
    }
    Ok(last)
}

/// Runs [`follow_sources`] over every element written about a document, a
/// batch to a transaction.
fn follow_all_sources(store: &dyn Store, env: &Env<'_>, path: &str) -> MemResult<()> {
    let mut after = None;
    loop {
        let mut ids = IdPool::new(store);
        let last = run(store, env.config, &mut ids, |txn, _| {
            follow_sources(txn, env, path, after)
        })?;
        match last {
            Some(node) => after = Some(node),
            None => return Ok(()),
        }
    }
}

/// `mem index <path>`: stores a document that was read, split and prepared
/// (section 18, rules 3 to 6), in transactions of about `STORE_BATCH` rows.
///
/// - A chunk whose hash is unchanged is left alone.
/// - A changed chunk has its text, vector and index entries replaced.
/// - A chunk that is gone from the document is removed.
/// - Sources follow the text.
/// - Last, the document's file hash is stored and its mark is cleared.
///
/// Indexing changes nothing that is learned. If it stops part-way, the
/// stored file hash still differs from the file, so the document is indexed
/// again.
pub fn index_document(
    store: &dyn Store,
    env: &Env<'_>,
    prepared: &PreparedIndex,
) -> MemResult<IndexCounts> {
    let input = &prepared.input;
    let mut total = IndexCounts::default();
    let mut from = 0usize;
    loop {
        let mut ids = IdPool::new(store);
        let (next, counts) = run(store, env.config, &mut ids, |txn, ids| {
            store_pieces(txn, env, ids, prepared, from)
        })?;
        total.added += counts.added;
        total.changed += counts.changed;
        from = next;
        if from >= input.pieces.len() {
            break;
        }
    }
    let keep: BTreeSet<Place> = input
        .pieces
        .iter()
        .map(|piece| (piece.heading_path.clone(), piece.number_under_heading))
        .collect();
    loop {
        let mut ids = IdPool::new(store);
        let removed = run(store, env.config, &mut ids, |txn, _| {
            remove_gone(txn, env, &input.path, &keep)
        })?;
        total.removed += removed;
        if removed == 0 {
            break;
        }
    }
    follow_all_sources(store, env, &input.path)?;
    let mut ids = IdPool::new(store);
    run(store, env.config, &mut ids, |txn, ids| {
        let mut document = document_row(txn, ids, &input.path, input.kept)?;
        document.file_hash = input.file_hash.clone();
        document.kept = input.kept;
        document.marked = false;
        txn.put_document(&document)?;
        Ok(())
    })?;
    Ok(total)
}

/// `mem index <path> remove`: takes a document out of the index, an act of
/// the user or the model and never of the pruning rules (section 18, rule
/// 5). Its chunks and their index entries are removed in batches; a source
/// that named one of them stays as the path alone. A path that is not
/// indexed is refused with `bad_argument`.
pub fn remove_document(store: &dyn Store, env: &Env<'_>, path: &str) -> MemResult<IndexCounts> {
    let mut total = IndexCounts::default();
    let mut ids = IdPool::new(store);
    let known = run(store, env.config, &mut ids, |txn, _| {
        Ok(txn.document_by_path(path)?.is_some())
    })?;
    if !known {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            format!("{path} is not an indexed document"),
        ));
    }
    let keep = BTreeSet::new();
    loop {
        let mut ids = IdPool::new(store);
        let removed = run(store, env.config, &mut ids, |txn, _| {
            remove_gone(txn, env, path, &keep)
        })?;
        total.removed += removed;
        if removed == 0 {
            break;
        }
    }
    follow_all_sources(store, env, path)?;
    let mut ids = IdPool::new(store);
    run(store, env.config, &mut ids, |txn, _| {
        if let Some(document) = txn.document_by_path(path)? {
            txn.delete_document(document.id)?;
        }
        Ok(())
    })?;
    Ok(total)
}

/// Whether a path in normal form lies in a folder in normal form.
fn lies_in(folder: &str, path: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a path in normal form lies in one of the kept folders the
/// configuration lists (section 18, "Kept folders"). The folders are put
/// in normal form against the session's working folder.
pub fn in_kept_folder(env: &Env<'_>, path: &str, working_folder: Option<&str>) -> bool {
    env.config.kept_folders.iter().any(|folder| {
        lies_in(
            &normal_path(folder, working_folder, env.windows_paths),
            path,
        )
    })
}

/// What an action's paths mean for the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TouchedDocuments {
    /// The indexed documents that were marked.
    pub marked: Vec<DocId>,
    /// Paths in a kept folder that are not indexed yet: each is indexed
    /// when first seen, by the caller, which reads the file.
    pub to_index: Vec<String>,
}

/// Notes the paths of an action that has happened (section 18, "Kept
/// folders"). A path that is an indexed document marks the document: the
/// program cannot tell a read from a write, so it marks on any action and
/// hashes are compared later. A path in a kept folder that is not indexed
/// yet is given back to be indexed when first seen. The paths are in
/// normal form.
pub fn note_action_paths(
    txn: &mut dyn Txn,
    env: &Env<'_>,
    paths: &BTreeSet<String>,
    working_folder: Option<&str>,
) -> StoreResult<TouchedDocuments> {
    let mut touched = TouchedDocuments::default();
    for path in paths {
        match txn.document_by_path(path)? {
            Some(mut document) => {
                if !document.marked {
                    document.marked = true;
                    txn.put_document(&document)?;
                }
                touched.marked.push(document.id);
            }
            None if in_kept_folder(env, path, working_folder) => {
                touched.to_index.push(path.clone());
            }
            None => {}
        }
    }
    Ok(touched)
}

/// The documents an action marked: before the next query, and at the
/// latest at the turn close, the caller reads each one's file and compares
/// hashes (section 18, "Kept folders").
pub fn marked_documents(txn: &dyn Txn) -> StoreResult<Vec<DocumentRow>> {
    Ok(txn
        .documents()?
        .into_iter()
        .filter(|document| document.marked)
        .collect())
}

/// Whether a document must be indexed again: the hash of its file differs
/// from the one stored.
pub fn file_changed(document: &DocumentRow, file_hash: &ContentHash) -> bool {
    document.file_hash != *file_hash
}

/// Clears the mark of a document whose file hash was compared and found
/// unchanged.
pub fn clear_mark(txn: &mut dyn Txn, document: DocId) -> StoreResult<()> {
    if let Some(mut row) = txn.document(document)?
        && row.marked
    {
        row.marked = false;
        txn.put_document(&row)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "reference_tests.rs"]
mod tests;
