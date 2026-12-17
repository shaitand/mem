// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Calibrated nearness (SPEC.md section 6.3).
//!
//! Cosines differ from one component to another, so no rule reads a cosine.
//! Every rule reads a nearness from 0 to 1, and this module finds where 0
//! and 1 lie for a component: from the shipped calibration file of
//! `CAL_PAIRS` pairs of sentences, the two sentences of a pair saying the
//! same thing in different words and different pairs being about different
//! things.
//!
//! When a component is installed or replaced ([`calibrate`]):
//!
//! 1. the vector of every sentence in the file is computed;
//! 2. `c0` is the `CAL_PCT` percentile of the cosine between sentences of
//!    different pairs;
//! 3. `c1` is the median cosine between the two sentences of a pair;
//! 4. a component with `c1 - c0 < CAL_MIN_GAP` cannot tell meanings apart
//!    and is refused;
//! 5. `c0`, `c1`, the component id and the file's hash are given back as
//!    the `Calibration` of `mem-types`, which the engine stores and applies.
//!
//! The file is part of the release and is checked against its recorded
//! hash ([`CalibrationFile::shipped`]).

use mem_types::config::{CAL_PAIRS, SERVER_PROBES};
use mem_types::{
    Calibration, ComponentId, Config, ContentHash, EmbedUse, MeaningComponent, MeaningFailure,
    MeaningVector, cosine,
};
use std::fmt;

/// The text of the shipped calibration file: one pair on each line, its two
/// sentences separated by one tab.
pub const SHIPPED_CALIBRATION_TEXT: &str = include_str!("../data/calibration.tsv");

/// The recorded SHA-256 of the shipped calibration file (section 6.3: "the
/// file is part of the release and is checked against its recorded hash").
pub const SHIPPED_CALIBRATION_HASH: &str =
    "9cf614f5949e9d649f3440adf42bccb65d1d0430a6b19dd4a53ab04464a7f37a";

/// Why there is no calibration (section 6.3).
#[derive(Clone, Debug, PartialEq)]
pub enum CalibrationError {
    /// The shipped file is not the one whose hash is recorded.
    WrongHash {
        /// The hash of the text that was found.
        found: ContentHash,
        /// The recorded hash.
        recorded: &'static str,
    },
    /// A line of the file is not two sentences separated by one tab.
    BadLine {
        /// The number of the line, from 1.
        line: usize,
    },
    /// The file has not the number of pairs it must have: `CAL_PAIRS` for
    /// the shipped file, at least two for any other.
    WrongCount {
        /// How many pairs it has.
        found: usize,
    },
    /// The component is of the form "none": there is nothing to calibrate.
    NoComponent,
    /// The component failed while the sentences were being computed. No
    /// calibration is made and the system runs as with none (section 6.5).
    Failed(MeaningFailure),
    /// The component gave no vector for a sentence of the file.
    NoVector {
        /// The number of the sentence in the file, from 1: the two
        /// sentences of the first pair are 1 and 2.
        sentence: usize,
    },
    /// Step 4: `c1 - c0 < CAL_MIN_GAP`. The component cannot tell meanings
    /// apart; it is refused, and the system runs with none until another is
    /// set.
    Refused {
        /// The level unrelated sentences rarely reach.
        c0: f64,
        /// The level a paraphrase usually reaches.
        c1: f64,
        /// `CAL_MIN_GAP`.
        min_gap: f64,
    },
    /// `CAL_PCT` or `CAL_MIN_GAP` is outside its range (section 24).
    BadValue {
        /// The name of the chosen value.
        name: &'static str,
    },
}

impl fmt::Display for CalibrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalibrationError::WrongHash { found, recorded } => write!(
                f,
                "the calibration file has the hash {found}, and the recorded hash is {recorded}"
            ),
            CalibrationError::BadLine { line } => write!(
                f,
                "line {line} of the calibration file is not two sentences separated by one tab"
            ),
            CalibrationError::WrongCount { found } => {
                write!(f, "the calibration file has {found} pairs")
            }
            CalibrationError::NoComponent => {
                write!(f, "there is no meaning component to calibrate")
            }
            CalibrationError::Failed(failure) => write!(f, "{failure}"),
            CalibrationError::NoVector { sentence } => write!(
                f,
                "the meaning component gave no vector for sentence {sentence} of the calibration file"
            ),
            CalibrationError::Refused { c0, c1, min_gap } => write!(
                f,
                "the meaning component cannot tell meanings apart: paraphrases reach {c1} and unrelated sentences {c0}, a gap below {min_gap}"
            ),
            CalibrationError::BadValue { name } => {
                write!(f, "the chosen value {name} is outside its range")
            }
        }
    }
}

impl std::error::Error for CalibrationError {}

/// A calibration file, read (section 6.3): pairs of sentences and the hash
/// of the text they were read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationFile {
    pairs: Vec<(String, String)>,
    hash: ContentHash,
}

impl CalibrationFile {
    /// The shipped file, checked against its recorded hash and its size of
    /// `CAL_PAIRS` pairs.
    pub fn shipped() -> Result<Self, CalibrationError> {
        Self::checked(SHIPPED_CALIBRATION_TEXT, SHIPPED_CALIBRATION_HASH)
    }

    /// The text of a release's file, refused unless it has the recorded
    /// hash and `CAL_PAIRS` pairs.
    fn checked(text: &str, recorded: &'static str) -> Result<Self, CalibrationError> {
        let found = ContentHash::of_text(text);
        if found.as_str() != recorded {
            return Err(CalibrationError::WrongHash { found, recorded });
        }
        let file = Self::parse(text)?;
        if file.pairs.len() != CAL_PAIRS {
            return Err(CalibrationError::WrongCount {
                found: file.pairs.len(),
            });
        }
        Ok(file)
    }

    /// Reads the text of a calibration file: one pair on each line, its two
    /// sentences separated by one tab. Lines end with LF or CRLF. There
    /// must be at least two pairs, since `c0` compares sentences of
    /// different pairs.
    ///
    /// The hash is of the text exactly as given, so any change to the file
    /// changes it.
    pub fn parse(text: &str) -> Result<Self, CalibrationError> {
        let mut pairs = Vec::new();
        for (at, line) in text.lines().enumerate() {
            let mut parts = line.split('\t');
            let (Some(first), Some(second), None) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(CalibrationError::BadLine { line: at + 1 });
            };
            let (first, second) = (first.trim(), second.trim());
            if first.is_empty() || second.is_empty() {
                return Err(CalibrationError::BadLine { line: at + 1 });
            }
            pairs.push((first.to_owned(), second.to_owned()));
        }
        if pairs.len() < 2 {
            return Err(CalibrationError::WrongCount { found: pairs.len() });
        }
        Ok(CalibrationFile {
            pairs,
            hash: ContentHash::of_text(text),
        })
    }

    /// The pairs, in the order of the file.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// The hash of the file, stored with a calibration made from it
    /// (step 5).
    pub fn hash(&self) -> &ContentHash {
        &self.hash
    }

    /// Every sentence in the order of the file: the two of the first pair,
    /// then the two of the second, and so on.
    pub fn sentences(&self) -> Vec<&str> {
        self.pairs
            .iter()
            .flat_map(|(first, second)| [first.as_str(), second.as_str()])
            .collect()
    }

    /// The first eight sentences of the file (`SERVER_PROBES`), whose
    /// vectors are stored for a configured server and asked for again to
    /// see that it is still the same component (section 6.1).
    pub fn probe_sentences(&self) -> Vec<&str> {
        let mut sentences = self.sentences();
        sentences.truncate(SERVER_PROBES);
        sentences
    }
}

/// The two chosen values a calibration reads (section 24).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationValues {
    /// `CAL_PCT`: the percentile of unrelated cosines at which nearness 0
    /// is set. Above 50 and below 100.
    pub cal_pct: f64,
    /// `CAL_MIN_GAP`: the least `c1 - c0` of a component that is accepted.
    /// Above 0.
    pub cal_min_gap: f64,
}

impl CalibrationValues {
    /// The values of a configuration (section 30.4).
    pub fn from_config(config: &Config) -> Self {
        CalibrationValues {
            cal_pct: config.cal_pct,
            cal_min_gap: config.cal_min_gap,
        }
    }
}

impl Default for CalibrationValues {
    /// The default chosen values.
    fn default() -> Self {
        CalibrationValues::from_config(&Config::default())
    }
}

/// The `pct` percentile of values sorted from the smallest: the value at
/// the place `pct / 100` of the way from the first to the last, taken
/// between the two values beside that place in proportion to how near each
/// is. The 50th percentile is the median. Nothing for no values.
pub fn percentile(sorted: &[f64], pct: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let place = (pct / 100.0).clamp(0.0, 1.0) * last as f64;
    // The place lies between 0 and `last`, so both conversions are whole
    // counts within the values.
    let below = (place.floor() as usize).min(last);
    let above = (place.ceil() as usize).min(last);
    let part = place - place.floor();
    Some(sorted[below] + (sorted[above] - sorted[below]) * part)
}

/// Steps 1 to 5 of section 6.3 for one component.
///
/// The vectors are asked for as bulk work (`EMBED_TIMEOUT` in bulk work,
/// section 24). With `keep_probes` the vectors of the first eight
/// sentences are kept in the calibration: that is done for a configured
/// server and for no other form (section 6.1).
///
/// The cosines are accumulated in the order of the file, so the same
/// component and the same file give the same calibration bit for bit.
pub fn calibrate(
    component: &dyn MeaningComponent,
    file: &CalibrationFile,
    values: CalibrationValues,
    keep_probes: bool,
) -> Result<Calibration, CalibrationError> {
    if !(values.cal_pct > 50.0 && values.cal_pct < 100.0) {
        return Err(CalibrationError::BadValue { name: "cal_pct" });
    }
    if !(values.cal_min_gap > 0.0 && values.cal_min_gap.is_finite()) {
        return Err(CalibrationError::BadValue {
            name: "cal_min_gap",
        });
    }
    let id: ComponentId = component.id().ok_or(CalibrationError::NoComponent)?;

    // Step 1: the vector of every sentence in the file.
    let sentences = file.sentences();
    let found = component
        .embed(&sentences, EmbedUse::Bulk)
        .map_err(CalibrationError::Failed)?;
    if found.len() != sentences.len() {
        return Err(CalibrationError::Failed(MeaningFailure {
            message: format!(
                "{} vectors were given for {} sentences",
                found.len(),
                sentences.len()
            ),
        }));
    }
    let mut vectors: Vec<MeaningVector> = Vec::with_capacity(found.len());
    for (at, vector) in found.into_iter().enumerate() {
        match vector {
            Some(vector)
                if vector.by == id
                    && vector.is_finite()
                    && vector.values.len() == component.dimensions() =>
            {
                vectors.push(vector);
            }
            _ => return Err(CalibrationError::NoVector { sentence: at + 1 }),
        }
    }
    let cos = |a: usize, b: usize| {
        cosine(&vectors[a].values, &vectors[b].values)
            .ok_or(CalibrationError::NoVector { sentence: b + 1 })
    };

    // Step 2: c0, from the cosines between sentences of different pairs.
    // Sentences 2k and 2k + 1 are a pair.
    let mut unrelated = Vec::with_capacity(vectors.len() * vectors.len() / 2);
    for a in 0..vectors.len() {
        for b in a + 1..vectors.len() {
            if a / 2 != b / 2 {
                unrelated.push(cos(a, b)?);
            }
        }
    }
    unrelated.sort_by(f64::total_cmp);
    let c0 =
        percentile(&unrelated, values.cal_pct).ok_or(CalibrationError::WrongCount { found: 0 })?;

    // Step 3: c1, the median cosine between the two sentences of a pair.
    let mut paraphrases = Vec::with_capacity(vectors.len() / 2);
    for pair in 0..vectors.len() / 2 {
        paraphrases.push(cos(2 * pair, 2 * pair + 1)?);
    }
    paraphrases.sort_by(f64::total_cmp);
    let c1 = percentile(&paraphrases, 50.0).ok_or(CalibrationError::WrongCount { found: 0 })?;

    // Step 4: a component that cannot tell meanings apart is refused.
    let gap = c1 - c0;
    if !gap.is_finite() || gap < values.cal_min_gap {
        return Err(CalibrationError::Refused {
            c0,
            c1,
            min_gap: values.cal_min_gap,
        });
    }

    // Step 5: what is stored.
    let probes = if keep_probes {
        vectors.truncate(SERVER_PROBES);
        vectors
    } else {
        Vec::new()
    };
    Ok(Calibration {
        component: id,
        c0,
        c1,
        file_hash: file.hash().clone(),
        probes,
    })
}

/// Whether a stored calibration still stands for this component and this
/// calibration file (section 6.3: the calibration is computed when a
/// component is installed or replaced, and is stored with the id of the
/// component and the hash of the file).
///
/// It does not when none is stored, when it was made for another
/// component, or when the file has changed since: then steps 1 to 5 are
/// run again. For the form "none" there is nothing to calibrate, and
/// nothing is owed.
pub fn calibration_is_current(
    stored: Option<&Calibration>,
    component: Option<&ComponentId>,
    file: &CalibrationFile,
) -> bool {
    match (stored, component) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(stored), Some(component)) => {
            stored.component == *component && stored.file_hash == *file.hash()
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::builtin::tests::shipped as shipped_table;
    use crate::none::NoMeaning;
    use crate::words::TextRules;
    use mem_types::WordRules;
    use std::collections::BTreeSet;
    use std::sync::OnceLock;

    /// The shipped file, read once.
    pub(crate) fn shipped_file() -> &'static CalibrationFile {
        static FILE: OnceLock<CalibrationFile> = OnceLock::new();
        FILE.get_or_init(|| {
            CalibrationFile::shipped()
                .unwrap_or_else(|error| panic!("the shipped calibration file must load: {error}"))
        })
    }

    /// The calibration of the shipped table at the default values.
    pub(crate) fn shipped_calibration() -> &'static Calibration {
        static CALIBRATION: OnceLock<Calibration> = OnceLock::new();
        CALIBRATION.get_or_init(|| {
            calibrate(
                shipped_table(),
                shipped_file(),
                CalibrationValues::default(),
                false,
            )
            .unwrap_or_else(|error| panic!("the shipped table must calibrate: {error}"))
        })
    }

    /// A component for tests whose vector for a text is given by a
    /// function.
    pub(crate) struct Scripted<F: Fn(&str) -> Option<Vec<f32>> + Send + Sync> {
        pub(crate) id: &'static str,
        pub(crate) dimensions: usize,
        pub(crate) vector: F,
    }

    impl<F: Fn(&str) -> Option<Vec<f32>> + Send + Sync> MeaningComponent for Scripted<F> {
        fn id(&self) -> Option<ComponentId> {
            Some(ComponentId::from(self.id))
        }
        fn dimensions(&self) -> usize {
            self.dimensions
        }
        fn embed(
            &self,
            texts: &[&str],
            _used_for: EmbedUse,
        ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
            Ok(texts
                .iter()
                .map(|text| {
                    (self.vector)(text).map(|values| MeaningVector {
                        by: ComponentId::from(self.id),
                        values,
                    })
                })
                .collect())
        }
    }

    /// A small file of four pairs, in which every sentence is one word and
    /// a scripted component can place each exactly.
    fn small_file() -> CalibrationFile {
        CalibrationFile::parse("a1\ta2\nb1\tb2\nc1\tc2\nd1\td2\n").expect("a well-formed file")
    }

    /// The vector of a sentence of the small file: each pair has its own
    /// axis, and the second sentence of a pair leans `lean` toward a shared
    /// fifth axis, so paraphrases are near and not the same.
    fn axis_vector(text: &str, lean: f32) -> Option<Vec<f32>> {
        let mut chars = text.chars();
        let axis = match chars.next()? {
            'a' => 0,
            'b' => 1,
            'c' => 2,
            'd' => 3,
            _ => return None,
        };
        let mut values = vec![0.0_f32; 5];
        values[axis] = 1.0;
        if chars.next()? == '2' {
            values[4] = lean;
        }
        Some(values)
    }

    /// A component over the small file with one lean for every pair.
    fn axes(lean: f32) -> Scripted<impl Fn(&str) -> Option<Vec<f32>> + Send + Sync> {
        Scripted {
            id: "axes",
            dimensions: 5,
            vector: move |text: &str| axis_vector(text, lean),
        }
    }

    #[test]
    fn r6_3_the_shipped_file_has_cal_pairs_pairs_and_its_recorded_hash() {
        let file = shipped_file();
        assert_eq!(file.pairs().len(), CAL_PAIRS);
        assert_eq!(file.pairs().len(), 256);
        assert_eq!(file.hash().as_str(), SHIPPED_CALIBRATION_HASH);
        assert_eq!(
            ContentHash::of_text(SHIPPED_CALIBRATION_TEXT).as_str(),
            SHIPPED_CALIBRATION_HASH
        );
        assert_eq!(file.sentences().len(), 512);
        assert_eq!(file.sentences()[0], file.pairs()[0].0);
        assert_eq!(file.sentences()[1], file.pairs()[0].1);
        assert_eq!(file.sentences()[2], file.pairs()[1].0);
    }

    #[test]
    fn r6_3_a_release_file_that_is_not_the_recorded_one_is_refused() {
        // One character changed: the hash no longer matches.
        let changed = SHIPPED_CALIBRATION_TEXT.replacen("kettle", "Kettle", 1);
        assert_ne!(changed, SHIPPED_CALIBRATION_TEXT);
        match CalibrationFile::checked(&changed, SHIPPED_CALIBRATION_HASH) {
            Err(CalibrationError::WrongHash { found, recorded }) => {
                assert_eq!(found, ContentHash::of_text(&changed));
                assert_eq!(recorded, SHIPPED_CALIBRATION_HASH);
            }
            other => panic!("expected a refusal by hash, got {other:?}"),
        }
        // The right hash and the wrong number of pairs is refused too.
        let short = "one\ttwo\nthree\tfour\n";
        let hash: &'static str = Box::leak(
            ContentHash::of_text(short)
                .as_str()
                .to_owned()
                .into_boxed_str(),
        );
        assert_eq!(
            CalibrationFile::checked(short, hash),
            Err(CalibrationError::WrongCount { found: 2 })
        );
    }

    #[test]
    fn r6_3_the_two_sentences_of_a_pair_differ_and_no_sentence_stands_twice() {
        let file = shipped_file();
        let rules = TextRules::default();
        let mut seen = BTreeSet::new();
        for (first, second) in file.pairs() {
            assert_ne!(first, second);
            for sentence in [first, second] {
                assert!(seen.insert(sentence.to_lowercase()), "twice: {sentence}");
                assert!(
                    rules.words(sentence).len() >= 2,
                    "a sentence, not a word: {sentence}"
                );
                assert!(sentence.is_ascii(), "plain text: {sentence}");
            }
            // In different words: the two do not share nearly all of their
            // words.
            let a: BTreeSet<String> = rules.words(first).into_iter().collect();
            let b: BTreeSet<String> = rules.words(second).into_iter().collect();
            let shared = a.intersection(&b).count();
            assert!(
                shared * 10 <= a.len().min(b.len()) * 9,
                "nearly the same words: {first} / {second}"
            );
        }
    }

    #[test]
    fn r6_3_a_file_is_read_as_pairs_and_a_malformed_one_is_refused() {
        let file = CalibrationFile::parse("one\ttwo\r\nthree\tfour\n").expect("two pairs");
        assert_eq!(
            file.pairs(),
            [
                ("one".to_owned(), "two".to_owned()),
                ("three".to_owned(), "four".to_owned())
            ]
        );
        assert_eq!(
            CalibrationFile::parse("one\ttwo\nno tab here\n"),
            Err(CalibrationError::BadLine { line: 2 })
        );
        assert_eq!(
            CalibrationFile::parse("one\ttwo\tthree\nfour\tfive\n"),
            Err(CalibrationError::BadLine { line: 1 })
        );
        assert_eq!(
            CalibrationFile::parse("one\ttwo\n\t\n"),
            Err(CalibrationError::BadLine { line: 2 })
        );
        assert_eq!(
            CalibrationFile::parse("one\ttwo\n"),
            Err(CalibrationError::WrongCount { found: 1 })
        );
        assert_eq!(
            CalibrationFile::parse(""),
            Err(CalibrationError::WrongCount { found: 0 })
        );
    }

    #[test]
    fn r6_3_the_percentile_lies_between_the_values_beside_its_place() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(percentile(&values, 0.0), Some(1.0));
        assert_eq!(percentile(&values, 50.0), Some(3.0));
        assert_eq!(percentile(&values, 100.0), Some(5.0));
        assert_eq!(percentile(&values, 75.0), Some(4.0));
        assert_eq!(percentile(&values, 87.5), Some(4.5));
        // The median of an even number of values is half-way between the
        // two in the middle.
        assert_eq!(percentile(&[1.0, 2.0, 4.0, 8.0], 50.0), Some(3.0));
        assert_eq!(percentile(&[7.0], 95.0), Some(7.0));
        assert_eq!(percentile(&[], 95.0), None);
    }

    #[test]
    fn r6_3_1_every_sentence_of_the_file_is_asked_for_once_in_order_as_bulk_work() {
        use std::sync::Mutex;
        struct Recording(Mutex<Vec<(Vec<String>, EmbedUse)>>);
        impl MeaningComponent for Recording {
            fn id(&self) -> Option<ComponentId> {
                Some(ComponentId::from("recording"))
            }
            fn dimensions(&self) -> usize {
                5
            }
            fn embed(
                &self,
                texts: &[&str],
                used_for: EmbedUse,
            ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
                self.0
                    .lock()
                    .expect("not poisoned")
                    .push((texts.iter().map(|t| (*t).to_owned()).collect(), used_for));
                Ok(texts
                    .iter()
                    .map(|text| {
                        axis_vector(text, 0.5).map(|values| MeaningVector {
                            by: ComponentId::from("recording"),
                            values,
                        })
                    })
                    .collect())
            }
        }
        let recording = Recording(Mutex::new(Vec::new()));
        calibrate(
            &recording,
            &small_file(),
            CalibrationValues::default(),
            false,
        )
        .expect("a calibration");
        let calls = recording.0.lock().expect("not poisoned");
        let asked: Vec<String> = calls.iter().flat_map(|(texts, _)| texts.clone()).collect();
        assert_eq!(asked, ["a1", "a2", "b1", "b2", "c1", "c2", "d1", "d2"]);
        assert!(
            calls
                .iter()
                .all(|(_, used_for)| *used_for == EmbedUse::Bulk)
        );
    }

    #[test]
    fn r6_3_2_c0_is_the_cal_pct_percentile_of_the_cosine_between_different_pairs() {
        // With a lean of 1 the second sentences share half their direction:
        // cos(x2, y2) = 1/2, and every other cosine between different pairs
        // is 0. Of the 24 such cosines 6 are 1/2 and 18 are 0.
        let component = axes(1.0);
        let at = |cal_pct: f64| {
            calibrate(
                &component,
                &small_file(),
                CalibrationValues {
                    cal_pct,
                    cal_min_gap: 0.01,
                },
                false,
            )
            .expect("a calibration")
            .c0
        };
        // The 18 zeros fill the places up to 17 of 23: below 73.9 per cent
        // the percentile is 0, and from 78.3 per cent it is 1/2.
        assert_eq!(at(60.0), 0.0);
        assert_eq!(at(73.0), 0.0);
        assert!((at(80.0) - 0.5).abs() < 1e-6);
        assert!((at(95.0) - 0.5).abs() < 1e-6);
        // Between the two it lies between the two values.
        let between = at(76.0);
        assert!(between > 0.0 && between < 0.5, "{between}");
    }

    #[test]
    fn r6_3_3_c1_is_the_median_cosine_between_the_two_sentences_of_a_pair() {
        // The pairs lean by different amounts, so their cosines differ:
        // cos = 1 / sqrt(1 + lean^2).
        let component = Scripted {
            id: "leans",
            dimensions: 5,
            vector: |text: &str| {
                let lean = match text.chars().next()? {
                    'a' => 0.0_f32,
                    'b' => 0.75,
                    'c' => 4.0 / 3.0,
                    _ => 3.0,
                };
                axis_vector(text, lean)
            },
        };
        let calibration = calibrate(
            &component,
            &small_file(),
            CalibrationValues {
                cal_pct: 60.0,
                cal_min_gap: 0.01,
            },
            false,
        )
        .expect("a calibration");
        // The four cosines are 1, 0.8, 0.6 and 1/sqrt(10); the median is
        // half-way between 0.8 and 0.6.
        assert!((calibration.c1 - 0.7).abs() < 1e-6, "{}", calibration.c1);
    }

    #[test]
    fn r6_3_4_a_component_that_gives_one_vector_for_everything_is_refused() {
        let degenerate = Scripted {
            id: "one-vector",
            dimensions: 3,
            vector: |_: &str| Some(vec![0.6, 0.0, 0.8]),
        };
        match calibrate(
            &degenerate,
            shipped_file(),
            CalibrationValues::default(),
            false,
        ) {
            Err(CalibrationError::Refused { c0, c1, min_gap }) => {
                assert!((c0 - 1.0).abs() < 1e-6);
                assert!((c1 - 1.0).abs() < 1e-6);
                assert_eq!(min_gap, 0.05);
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn r6_3_4_a_gap_below_cal_min_gap_is_refused_and_one_at_it_is_accepted() {
        // With a lean of 1, c1 = 1/sqrt(2) and c0 at the 95th percentile
        // is 1/2: a gap of about 0.2071.
        let component = axes(1.0);
        let with_gap = |cal_min_gap: f64| {
            calibrate(
                &component,
                &small_file(),
                CalibrationValues {
                    cal_pct: 95.0,
                    cal_min_gap,
                },
                false,
            )
        };
        let calibration = with_gap(0.2).expect("the gap is above 0.2");
        let gap = calibration.c1 - calibration.c0;
        assert!((gap - (0.5_f64.sqrt() - 0.5)).abs() < 1e-6, "{gap}");
        // Exactly at the gap is not below it.
        assert!(with_gap(gap).is_ok());
        match with_gap(0.21) {
            Err(CalibrationError::Refused { c0, c1, min_gap }) => {
                assert_eq!((c0, c1), (calibration.c0, calibration.c1));
                assert_eq!(min_gap, 0.21);
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn r6_3_5_the_calibration_carries_c0_c1_the_component_id_and_the_files_hash() {
        let file = small_file();
        let calibration = calibrate(&axes(1.0), &file, CalibrationValues::default(), false)
            .expect("a calibration");
        assert_eq!(calibration.component, ComponentId::from("axes"));
        assert_eq!(&calibration.file_hash, file.hash());
        assert!((calibration.c0 - 0.5).abs() < 1e-6);
        assert!((calibration.c1 - 0.5_f64.sqrt()).abs() < 1e-6);
        assert!(calibration.probes.is_empty());
        // The same component and file give the same calibration bit for
        // bit.
        let again = calibrate(&axes(1.0), &file, CalibrationValues::default(), false)
            .expect("a calibration");
        assert_eq!(calibration, again);
    }

    #[test]
    fn r6_1_server_5_the_vectors_of_the_first_eight_sentences_are_kept_on_request() {
        let file =
            CalibrationFile::parse("a1\ta2\nb1\tb2\nc1\tc2\nd1\td2\na3\ta2\n").expect("five pairs");
        let component = axes(1.0);
        let calibration = calibrate(
            &component,
            &file,
            CalibrationValues {
                cal_pct: 60.0,
                cal_min_gap: 0.01,
            },
            true,
        )
        .expect("a calibration");
        assert_eq!(calibration.probes.len(), SERVER_PROBES);
        assert_eq!(calibration.probes.len(), 8);
        let expected = component
            .embed(&file.probe_sentences(), EmbedUse::Bulk)
            .expect("never fails");
        for (kept, asked) in calibration.probes.iter().zip(expected) {
            assert_eq!(Some(kept), asked.as_ref());
        }
        assert_eq!(file.probe_sentences().len(), 8);
        assert_eq!(file.probe_sentences()[7], "d2");
    }

    #[test]
    fn r6_3_the_form_none_a_failure_and_a_missing_vector_give_no_calibration() {
        let file = small_file();
        assert_eq!(
            calibrate(&NoMeaning, &file, CalibrationValues::default(), false),
            Err(CalibrationError::NoComponent)
        );
        let missing = Scripted {
            id: "gaps",
            dimensions: 5,
            vector: |text: &str| {
                if text == "c1" {
                    None
                } else {
                    axis_vector(text, 1.0)
                }
            },
        };
        assert_eq!(
            calibrate(&missing, &file, CalibrationValues::default(), false),
            Err(CalibrationError::NoVector { sentence: 5 })
        );
        let not_finite = Scripted {
            id: "nan",
            dimensions: 5,
            vector: |text: &str| {
                let mut values = axis_vector(text, 1.0)?;
                if text == "b2" {
                    values[0] = f32::NAN;
                }
                Some(values)
            },
        };
        assert_eq!(
            calibrate(&not_finite, &file, CalibrationValues::default(), false),
            Err(CalibrationError::NoVector { sentence: 4 })
        );
        struct Down;
        impl MeaningComponent for Down {
            fn id(&self) -> Option<ComponentId> {
                Some(ComponentId::from("down"))
            }
            fn dimensions(&self) -> usize {
                5
            }
            fn embed(
                &self,
                _texts: &[&str],
                _used_for: EmbedUse,
            ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
                Err(MeaningFailure {
                    message: "no answer".to_owned(),
                })
            }
        }
        assert_eq!(
            calibrate(&Down, &file, CalibrationValues::default(), false),
            Err(CalibrationError::Failed(MeaningFailure {
                message: "no answer".to_owned()
            }))
        );
    }

    #[test]
    fn r24_chosen_values_outside_their_range_are_refused() {
        let file = small_file();
        for cal_pct in [50.0, 100.0, 0.0, f64::NAN] {
            let values = CalibrationValues {
                cal_pct,
                cal_min_gap: 0.05,
            };
            assert_eq!(
                calibrate(&axes(1.0), &file, values, false),
                Err(CalibrationError::BadValue { name: "cal_pct" })
            );
        }
        for cal_min_gap in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let values = CalibrationValues {
                cal_pct: 95.0,
                cal_min_gap,
            };
            assert_eq!(
                calibrate(&axes(1.0), &file, values, false),
                Err(CalibrationError::BadValue {
                    name: "cal_min_gap"
                })
            );
        }
        assert_eq!(
            CalibrationValues::default(),
            CalibrationValues {
                cal_pct: 95.0,
                cal_min_gap: 0.05
            }
        );
    }

    #[test]
    fn r6_3_a_calibration_is_made_again_when_the_file_or_the_component_changes() {
        let file = small_file();
        let stored = calibrate(&axes(1.0), &file, CalibrationValues::default(), false)
            .expect("a calibration");
        let id = ComponentId::from("axes");
        assert!(calibration_is_current(Some(&stored), Some(&id), &file));
        // Another component.
        let other = ComponentId::from("another-table");
        assert!(!calibration_is_current(Some(&stored), Some(&other), &file));
        // The file changed: its hash is no longer the stored one, and the
        // calibration made again carries the new hash.
        let changed =
            CalibrationFile::parse("b1\tb2\na1\ta2\nc1\tc2\nd1\td2\n").expect("four pairs");
        assert_ne!(changed.hash(), file.hash());
        assert!(!calibration_is_current(Some(&stored), Some(&id), &changed));
        let again = calibrate(&axes(1.0), &changed, CalibrationValues::default(), false)
            .expect("a calibration");
        assert_eq!(&again.file_hash, changed.hash());
        assert!(calibration_is_current(Some(&again), Some(&id), &changed));
        // None stored yet; and nothing is owed for the form none.
        assert!(!calibration_is_current(None, Some(&id), &file));
        assert!(calibration_is_current(None, None, &file));
        assert!(calibration_is_current(Some(&stored), None, &file));
    }

    /// The vector of every sentence of the shipped file from the shipped
    /// table.
    fn shipped_vectors() -> Vec<MeaningVector> {
        shipped_table()
            .embed(&shipped_file().sentences(), EmbedUse::Bulk)
            .expect("the built-in table never fails")
            .into_iter()
            .map(|vector| vector.expect("every sentence of the file has a vector"))
            .collect()
    }

    #[test]
    fn r6_3_the_shipped_table_is_accepted_with_a_wide_gap() {
        let calibration = shipped_calibration();
        assert_eq!(calibration.component, shipped_table().id().expect("an id"));
        assert_eq!(&calibration.file_hash, shipped_file().hash());
        assert!(calibration.probes.is_empty());
        assert!(calibration.c0 > 0.0 && calibration.c0 < calibration.c1);
        assert!(calibration.c1 < 1.0);
        // Far above CAL_MIN_GAP: the table tells meanings apart.
        assert!(
            calibration.c1 - calibration.c0 >= 0.2,
            "c0 {} c1 {}",
            calibration.c0,
            calibration.c1
        );
    }

    #[test]
    fn r6_3_with_the_shipped_table_paraphrases_come_out_near() {
        let table = shipped_table();
        let calibration = shipped_calibration();
        let vectors = shipped_vectors();
        let pairs = vectors.len() / 2;
        let near_of =
            |pair: usize| table.near(calibration, &vectors[2 * pair], &vectors[2 * pair + 1]);
        // By the definition of c1 half the pairs reach nearness 1.
        let at_one = (0..pairs).filter(|pair| near_of(*pair) >= 1.0).count();
        assert_eq!(at_one, pairs / 2);
        // At least three pairs in four reach the line for a call by
        // meaning, and nine in ten the line for a result of a query.
        let config = Config::default();
        let at_call = (0..pairs)
            .filter(|pair| near_of(*pair) >= config.near_call)
            .count();
        let at_query = (0..pairs)
            .filter(|pair| near_of(*pair) >= config.near_query)
            .count();
        assert!(at_call * 4 >= pairs * 3, "{at_call} of {pairs}");
        assert!(at_query * 10 >= pairs * 9, "{at_query} of {pairs}");
    }

    #[test]
    fn r6_3_with_the_shipped_table_unrelated_sentences_come_out_far() {
        let table = shipped_table();
        let calibration = shipped_calibration();
        let vectors = shipped_vectors();
        let config = Config::default();
        let (mut all, mut at_zero, mut at_call, mut at_reuse) =
            (0_usize, 0_usize, 0_usize, 0_usize);
        for a in 0..vectors.len() {
            for b in a + 1..vectors.len() {
                if a / 2 == b / 2 {
                    continue;
                }
                let near = table.near(calibration, &vectors[a], &vectors[b]);
                all += 1;
                at_zero += usize::from(near == 0.0);
                at_call += usize::from(near >= config.near_call);
                at_reuse += usize::from(near >= config.sit_reuse);
            }
        }
        assert_eq!(all, 130_560);
        // By the definition of c0, 95 in 100 are at nearness 0.
        assert!(
            at_zero * 100 >= all * 94 && at_zero * 100 <= all * 96,
            "{at_zero}"
        );
        // Fewer than 1 in 200 reaches the line for a call by meaning, and
        // fewer than 1 in 1,000 the line for reusing a situation.
        assert!(at_call * 200 < all, "{at_call} of {all}");
        assert!(at_reuse * 1000 < all, "{at_reuse} of {all}");
    }

    #[test]
    fn r6_3_with_the_shipped_table_a_sentence_is_nearest_to_its_own_paraphrase() {
        // Different pairs are about different things: for most sentences of
        // the file, no sentence of another pair is as near as its partner.
        let vectors = shipped_vectors();
        let mut partner_is_nearest = 0;
        for a in 0..vectors.len() {
            let partner = a ^ 1;
            let own = cosine(&vectors[a].values, &vectors[partner].values).expect("comparable");
            let best_other = (0..vectors.len())
                .filter(|b| *b != a && *b != partner)
                .filter_map(|b| cosine(&vectors[a].values, &vectors[b].values))
                .fold(f64::MIN, f64::max);
            partner_is_nearest += usize::from(own > best_other);
        }
        assert!(
            partner_is_nearest * 10 >= vectors.len() * 7,
            "{partner_is_nearest} of {}",
            vectors.len()
        );
    }

    #[test]
    fn r6_3_with_the_shipped_table_sentences_outside_the_file_are_told_apart() {
        let table = shipped_table();
        let calibration = shipped_calibration();
        let near = |a: &str, b: &str| {
            let vectors = table.embed(&[a, b], EmbedUse::Point).expect("never fails");
            let a = vectors[0].as_ref().expect("a vector");
            let b = vectors[1].as_ref().expect("a vector");
            table.near(calibration, a, b)
        };
        let config = Config::default();
        // Said again in other words: near.
        for (a, b) in [
            (
                "The deployment failed because the disk was full.",
                "The rollout broke since there was no space left on the drive.",
            ),
            (
                "Remember to water the plants while I am away.",
                "Please give the flowers a drink during my absence.",
            ),
            (
                "The cat chased a mouse across the kitchen.",
                "A mouse was hunted through the kitchen by the cat.",
            ),
        ] {
            assert!(near(a, b) >= config.near_call, "{a} / {b}: {}", near(a, b));
        }
        // About different things: far.
        for (a, b) in [
            (
                "The deployment failed because the disk was full.",
                "Remember to water the plants while I am away.",
            ),
            (
                "The cat chased a mouse across the kitchen.",
                "Interest rates were raised by the central bank.",
            ),
            (
                "Knead the dough until it is elastic.",
                "Rotate the encryption keys every ninety days.",
            ),
        ] {
            assert!(near(a, b) < config.near_query, "{a} / {b}: {}", near(a, b));
        }
        // The same sentence is at nearness 1 to itself.
        let same = "The cat chased a mouse across the kitchen.";
        assert_eq!(near(same, same), 1.0);
    }
}
