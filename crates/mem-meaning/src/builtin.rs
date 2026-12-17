// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The built-in form of the meaning component (SPEC.md sections 6.1 and 6.5).
//!
//! A small static table of token vectors, shipped with the program and
//! checked against its recorded hash when loaded. Text is split into tokens,
//! their vectors are averaged, and the result is scaled to length 1. The
//! table shipped is `potion-base-8M` (`BUILTIN_TABLE` of `mem-types`), a
//! model2vec static model with 256 numbers per vector (section 24).
//!
//! The table is three files in one folder: the token vectors, the rules
//! that split text into tokens, and the settings of the two. All three
//! decide what vector a text gets, so all three are checked against the
//! hashes recorded here. The component id is the hash of the token vectors
//! (section 6.1: "for the built-in table it is the table's hash").
//!
//! Nothing here opens a connection: the folder is read and nothing else.

use crate::select::unit_vector;
use mem_types::config::{BUILTIN_DIMENSIONS, BUILTIN_TABLE};
use mem_types::{
    ComponentId, ContentHash, EmbedUse, MeaningComponent, MeaningFailure, MeaningVector,
};
use model2vec_rs::model::StaticModel;
use std::fmt;
use std::path::Path;

/// The file of the folder that holds the token vectors.
pub const TABLE_FILE: &str = "model.safetensors";
/// The file of the folder that holds the rules splitting text into tokens.
pub const TOKENISER_FILE: &str = "tokenizer.json";
/// The file of the folder that holds the settings of the table.
pub const SETTINGS_FILE: &str = "config.json";

/// The recorded SHA-256 of the shipped token vectors ([`TABLE_FILE`]). It is
/// also the id of the built-in component (section 6.1).
pub const BUILTIN_TABLE_HASH: &str =
    "f65d0f325faadc1e121c319e2faa41170d3fa07d8c89abd48ca5358d9a223de2";
/// The recorded SHA-256 of the shipped [`TOKENISER_FILE`].
pub const BUILTIN_TOKENISER_HASH: &str =
    "e67e803f624fb4d67dea1c730d06e1067e1b14d830e2c2202569e3ef0f70bb50";
/// The recorded SHA-256 of the shipped [`SETTINGS_FILE`].
pub const BUILTIN_SETTINGS_HASH: &str =
    "2a6ac0e9aaa356a68a5688070db78fc3a464fefe85d2f06a1905ce3718687553";

/// Why the built-in table could not be loaded (section 6.1: the table is
/// checked against its recorded hash when loaded).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuiltinError {
    /// A file of the table could not be read.
    Unreadable {
        /// The file, by its name in the folder.
        file: &'static str,
        /// What the system said.
        message: String,
    },
    /// A file of the table is not the one that was shipped.
    WrongHash {
        /// The file, by its name in the folder.
        file: &'static str,
        /// The hash of the file that was found.
        found: ContentHash,
        /// The hash recorded for the shipped file.
        recorded: &'static str,
    },
    /// The files have the recorded hashes and still could not be read as a
    /// table.
    NotATable {
        /// What the reader said.
        message: String,
    },
    /// The table does not give vectors of `BUILTIN_DIMENSIONS` numbers.
    WrongDimensions {
        /// How many numbers its vectors have.
        found: usize,
    },
}

impl fmt::Display for BuiltinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuiltinError::Unreadable { file, message } => {
                write!(
                    f,
                    "the built-in table's file {file} could not be read: {message}"
                )
            }
            BuiltinError::WrongHash {
                file,
                found,
                recorded,
            } => write!(
                f,
                "the built-in table's file {file} has the hash {found}, and the recorded hash is {recorded}"
            ),
            BuiltinError::NotATable { message } => {
                write!(
                    f,
                    "the built-in table could not be read as a table: {message}"
                )
            }
            BuiltinError::WrongDimensions { found } => write!(
                f,
                "the built-in table gives vectors of {found} numbers, and {BUILTIN_TABLE} has {BUILTIN_DIMENSIONS}"
            ),
        }
    }
}

impl std::error::Error for BuiltinError {}

/// The built-in meaning component (section 6.1, first row of the table of
/// forms): the shipped static table, loaded and checked.
pub struct BuiltinTable {
    model: StaticModel,
    id: ComponentId,
}

impl fmt::Debug for BuiltinTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuiltinTable")
            .field("table", &BUILTIN_TABLE)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// One file of the table, read and compared with its recorded hash.
fn read_checked(
    folder: &Path,
    file: &'static str,
    recorded: &'static str,
) -> Result<Vec<u8>, BuiltinError> {
    let bytes = std::fs::read(folder.join(file)).map_err(|error| BuiltinError::Unreadable {
        file,
        message: error.to_string(),
    })?;
    let found = ContentHash::of_bytes(&bytes);
    if found.as_str() != recorded {
        return Err(BuiltinError::WrongHash {
            file,
            found,
            recorded,
        });
    }
    Ok(bytes)
}

impl BuiltinTable {
    /// Loads the shipped table from `folder` (section 6.1).
    ///
    /// Each of the three files is compared with its recorded hash before it
    /// is read as anything; a file that differs is refused with
    /// [`BuiltinError::WrongHash`]. The id of the loaded component is
    /// [`BUILTIN_TABLE_HASH`].
    pub fn load(folder: &Path) -> Result<Self, BuiltinError> {
        let table = read_checked(folder, TABLE_FILE, BUILTIN_TABLE_HASH)?;
        let tokeniser = read_checked(folder, TOKENISER_FILE, BUILTIN_TOKENISER_HASH)?;
        let settings = read_checked(folder, SETTINGS_FILE, BUILTIN_SETTINGS_HASH)?;
        // The vectors are averaged by the table's reader and scaled to
        // length 1 here, once, in double precision; no limit is put on the
        // number of tokens, so the whole text is averaged.
        let model = StaticModel::from_bytes(tokeniser, table, settings, Some(false))
            .map_err(|error| BuiltinError::NotATable {
                message: format!("{error:#}"),
            })?
            .with_max_length(None);
        if model.dim() != BUILTIN_DIMENSIONS {
            return Err(BuiltinError::WrongDimensions { found: model.dim() });
        }
        Ok(BuiltinTable {
            model,
            id: ComponentId::from(BUILTIN_TABLE_HASH),
        })
    }

    /// The hash of the token vectors that were loaded: the recorded hash,
    /// since nothing else loads (section 30.3, `health`, reports it).
    pub fn table_hash(&self) -> ContentHash {
        ContentHash(BUILTIN_TABLE_HASH.to_owned())
    }

    /// The vector of one text: the average of its tokens' vectors scaled to
    /// length 1, or nothing where the text holds no token the table knows.
    fn vector_of(&self, text: &str) -> Option<MeaningVector> {
        if text.trim().is_empty() {
            return None;
        }
        let mean = self.model.encode_single(text);
        unit_vector(&self.id, &mean, BUILTIN_DIMENSIONS)
    }
}

impl MeaningComponent for BuiltinTable {
    /// The table's hash (section 6.1).
    fn id(&self) -> Option<ComponentId> {
        Some(self.id.clone())
    }

    /// `BUILTIN_DIMENSIONS`.
    fn dimensions(&self) -> usize {
        BUILTIN_DIMENSIONS
    }

    /// One vector per text. The table is in memory, so the use made of the
    /// vectors changes nothing and the call never fails.
    fn embed(
        &self,
        texts: &[&str],
        _used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        Ok(texts.iter().map(|text| self.vector_of(text)).collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mem_types::{cosine, dot};
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// The folder of the shipped table, by a path relative to the workspace
    /// root.
    pub(crate) fn table_folder() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("models")
            .join(BUILTIN_TABLE)
    }

    /// The shipped table, loaded once for all tests. A missing table fails
    /// every test that needs it.
    pub(crate) fn shipped() -> &'static BuiltinTable {
        static TABLE: OnceLock<BuiltinTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            BuiltinTable::load(&table_folder())
                .unwrap_or_else(|error| panic!("the shipped table must load: {error}"))
        })
    }

    fn one(text: &str) -> Option<MeaningVector> {
        shipped()
            .embed(&[text], EmbedUse::Point)
            .expect("the built-in table never fails")
            .remove(0)
    }

    /// A folder for one test under the system's temporary folder, removed
    /// when the value is dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("mem-meaning-test-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&path).expect("a temporary folder");
            TempFolder(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            // Nothing depends on the folder being gone.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn r6_1_1_the_shipped_table_loads_and_its_id_is_its_recorded_hash() {
        let table = shipped();
        assert_eq!(table.id(), Some(ComponentId::from(BUILTIN_TABLE_HASH)));
        assert_eq!(table.table_hash().as_str(), BUILTIN_TABLE_HASH);
        assert_eq!(table.dimensions(), 256);
        // The recorded hash is the hash of the file that is shipped.
        let bytes = std::fs::read(table_folder().join(TABLE_FILE)).expect("the table file");
        assert_eq!(ContentHash::of_bytes(&bytes).as_str(), BUILTIN_TABLE_HASH);
    }

    #[test]
    fn r6_1_1_a_table_that_is_not_the_shipped_one_is_refused_by_its_hash() {
        let folder = TempFolder::new("wrong-hash");
        std::fs::write(folder.0.join(TABLE_FILE), b"not the shipped vectors").expect("write");
        std::fs::write(folder.0.join(TOKENISER_FILE), b"{}").expect("write");
        std::fs::write(folder.0.join(SETTINGS_FILE), b"{}").expect("write");
        match BuiltinTable::load(&folder.0) {
            Err(BuiltinError::WrongHash {
                file,
                found,
                recorded,
            }) => {
                assert_eq!(file, TABLE_FILE);
                assert_eq!(recorded, BUILTIN_TABLE_HASH);
                assert_eq!(found, ContentHash::of_bytes(b"not the shipped vectors"));
            }
            other => panic!("expected a refusal by hash, got {other:?}"),
        }
    }

    #[test]
    fn r6_1_1_the_right_vectors_with_other_token_rules_are_refused() {
        let folder = TempFolder::new("wrong-tokeniser");
        std::fs::copy(table_folder().join(TABLE_FILE), folder.0.join(TABLE_FILE)).expect("copy");
        std::fs::write(folder.0.join(TOKENISER_FILE), b"{}").expect("write");
        std::fs::copy(
            table_folder().join(SETTINGS_FILE),
            folder.0.join(SETTINGS_FILE),
        )
        .expect("copy");
        match BuiltinTable::load(&folder.0) {
            Err(BuiltinError::WrongHash { file, .. }) => assert_eq!(file, TOKENISER_FILE),
            other => panic!("expected a refusal by hash, got {other:?}"),
        }
    }

    #[test]
    fn r6_1_1_a_missing_table_is_an_error_and_not_a_panic() {
        let folder = TempFolder::new("missing");
        match BuiltinTable::load(&folder.0.join("no-such-folder")) {
            Err(BuiltinError::Unreadable { file, .. }) => assert_eq!(file, TABLE_FILE),
            other => panic!("expected an unreadable file, got {other:?}"),
        }
    }

    #[test]
    fn r6_1_1_a_vector_has_256_finite_numbers_length_1_and_the_tables_id() {
        let v = one("Rotate the signing key before the certificate expires.").expect("a vector");
        assert_eq!(v.values.len(), 256);
        assert!(v.is_finite());
        assert_eq!(v.by, ComponentId::from(BUILTIN_TABLE_HASH));
        let length = dot(&v.values, &v.values).expect("same length").sqrt();
        assert!((length - 1.0).abs() < 1e-6, "length {length}");
    }

    #[test]
    fn r6_1_1_the_vector_is_the_average_of_the_tokens_vectors() {
        // An average does not depend on the order of what is averaged, and
        // repeating every token leaves it where it was.
        let a = one("archive batch rejected").expect("a vector");
        let b = one("rejected batch archive").expect("a vector");
        let twice = one("archive batch rejected archive batch rejected").expect("a vector");
        assert!(cosine(&a.values, &b.values).expect("comparable") > 0.999_999);
        assert!(cosine(&a.values, &twice.values).expect("comparable") > 0.999_999);
        // And it does depend on which tokens are averaged.
        let other = one("the bread needs more salt").expect("a vector");
        assert!(cosine(&a.values, &other.values).expect("comparable") < 0.9);
    }

    #[test]
    fn r6_1_1_the_same_text_always_gets_the_same_vector() {
        let text = "Restart the queue worker after changing its configuration.";
        assert_eq!(one(text), one(text));
        let batch = shipped()
            .embed(&[text, "another text", text], EmbedUse::Bulk)
            .expect("never fails");
        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0], batch[2]);
        assert_eq!(batch[0], one(text));
        assert_ne!(batch[0], batch[1]);
    }

    #[test]
    fn r6_1_1_the_whole_of_a_long_text_is_averaged() {
        // No limit on the number of tokens: what stands at the end of a long
        // text still moves its vector.
        let filler = "the committee reviewed the annual budget ".repeat(400);
        let plain = one(&filler).expect("a vector");
        let ended = one(&format!("{filler} volcano eruption lava magma crater")).expect("a vector");
        assert_ne!(plain, ended);
    }

    #[test]
    fn r6_1_1_a_text_with_nothing_the_table_knows_has_no_vector() {
        assert_eq!(one(""), None);
        assert_eq!(one("   \n\t "), None);
        let batch = shipped()
            .embed(&["", "bread"], EmbedUse::Point)
            .expect("never fails");
        assert_eq!(batch[0], None);
        assert!(batch[1].is_some());
    }

    #[test]
    fn r6_5_1_hostile_text_gives_a_vector_or_nothing_and_never_a_panic() {
        let long = "x".repeat(200_000);
        for text in [
            "\u{0}\u{1}\u{2}",
            "\u{feff}\u{200b}\u{200d}",
            "🙂🙂🙂",
            "a\u{301}\u{301}\u{301}",
            "!!!???...",
            long.as_str(),
        ] {
            if let Some(v) = one(text) {
                assert_eq!(v.values.len(), 256);
                assert!(v.is_finite());
            }
        }
    }
}
