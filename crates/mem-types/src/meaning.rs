// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The meaning component as the rest of the system sees it
//! (SPEC.md sections 6.1, 6.3 and 7.2).
//!
//! The engine never depends on a model crate. It is handed something that
//! implements [`MeaningComponent`]: text in, unit vector out, an id, and the
//! one place where a nearness is worked out. The three forms of section 6.1
//! (built-in table, configured server, none) are implementations of it in
//! the meaning crate; a test may script one.
//!
//! No rule reads a cosine. Every rule reads a nearness from 0 to 1, which is
//! a cosine put on the scale of a stored [`Calibration`].

use crate::ids::ComponentId;
use crate::num::Nearness;
use crate::reference::ContentHash;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A meaning vector with the id of the component that made it (`meaning`
/// and `meaning_by` of section 5.2). Use never changes it.
///
/// The numbers are single precision, as the built-in table holds them and as
/// they are stored (bytes, section 22.2). A nearness worked out from two of
/// them is a double.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MeaningVector {
    /// The component that made the vector.
    pub by: ComponentId,
    /// The numbers of the vector. A stored vector has length 1.
    pub values: Vec<f32>,
}

impl MeaningVector {
    /// Whether every number of the vector is finite. A returned vector that
    /// is not is refused and treated as missing (section 6.1).
    pub fn is_finite(&self) -> bool {
        self.values.iter().all(|v| v.is_finite())
    }
}

/// The dot product of two rows of numbers, accumulated in index order as a
/// double. Gives `None` when the lengths differ.
pub fn dot(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != b.len() {
        return None;
    }
    let mut sum = 0.0_f64;
    for (x, y) in a.iter().zip(b) {
        sum += f64::from(*x) * f64::from(*y);
    }
    Some(sum)
}

/// The cosine between two rows of numbers. Gives `None` when the lengths
/// differ, when either has length 0, or when the result is not finite.
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    let ab = dot(a, b)?;
    let aa = dot(a, a)?;
    let bb = dot(b, b)?;
    if aa <= 0.0 || bb <= 0.0 {
        return None;
    }
    let cos = ab / (aa.sqrt() * bb.sqrt());
    cos.is_finite().then_some(cos)
}

/// The stored calibration of one component (sections 5.7 and 6.3): where
/// nearness 0 and nearness 1 lie on that component's cosines.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    /// The component it was computed for.
    pub component: ComponentId,
    /// The `CAL_PCT` percentile of the cosine between sentences of different
    /// pairs: the level unrelated sentences rarely reach.
    pub c0: f64,
    /// The median cosine between the two sentences of a pair: the level a
    /// paraphrase usually reaches.
    pub c1: f64,
    /// The hash of the calibration file it was computed from.
    pub file_hash: ContentHash,
    /// For a configured server, the vectors of the first eight calibration
    /// sentences, kept to check that the server is still the same component
    /// (section 6.1). Empty for the built-in table.
    pub probes: Vec<MeaningVector>,
}

impl Calibration {
    /// `clamp((cos - c0) / (c1 - c0), 0, 1)` (section 6.3). Gives 0 for a
    /// cosine that is not a number and for a calibration with no gap.
    pub fn near_of_cosine(&self, cos: f64) -> Nearness {
        let gap = self.c1 - self.c0;
        if gap.is_nan() || gap <= 0.0 || cos.is_nan() {
            return 0.0;
        }
        ((cos - self.c0) / gap).clamp(0.0, 1.0)
    }
}

/// The nearness of two stored vectors under a calibration (section 6.3).
///
/// Two vectors made by different components, or by a component other than
/// the calibrated one, are never compared: the nearness is 0. So is the
/// nearness of vectors that cannot be compared at all.
pub fn calibrated_near(
    calibration: &Calibration,
    a: &MeaningVector,
    b: &MeaningVector,
) -> Nearness {
    if a.by != b.by || a.by != calibration.component {
        return 0.0;
    }
    match cosine(&a.values, &b.values) {
        Some(cos) => calibration.near_of_cosine(cos),
        None => 0.0,
    }
}

/// The sum of vectors scaled to length 1 (section 7.2: the context vector is
/// `u_in + u_act` scaled to length 1, a part that is empty being left out).
///
/// The sum is accumulated as doubles, part by part in the order given.
/// Gives `None` when there is no part, when the parts are of different
/// components or lengths, or when the sum has no direction.
pub fn sum_to_unit(parts: &[&MeaningVector]) -> Option<MeaningVector> {
    let first = parts.first()?;
    let mut sum = vec![0.0_f64; first.values.len()];
    for part in parts {
        if part.by != first.by || part.values.len() != sum.len() {
            return None;
        }
        for (s, v) in sum.iter_mut().zip(&part.values) {
            *s += f64::from(*v);
        }
    }
    let mut square = 0.0_f64;
    for s in &sum {
        square += s * s;
    }
    let length = square.sqrt();
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    Some(MeaningVector {
        by: first.by.clone(),
        // Stored vectors are single precision; the narrowing is intended.
        values: sum.iter().map(|s| (s / length) as f32).collect(),
    })
}

/// What a call to the component is for. It decides how long a configured
/// server is waited for (`EMBED_TIMEOUT`, section 24).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EmbedUse {
    /// At a point, a query or a write: the short limit.
    Point,
    /// In bulk work (indexing, `mem recompute`, calibration): the long limit.
    Bulk,
}

/// The component could not give vectors for this call (section 6.1: no
/// answer in time, a status other than 200, a wrong count, a vector that is
/// not finite or not of the stored length). The caller runs as with no
/// component for this call; no weight changes because of it (section 6.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeaningFailure {
    /// What went wrong, for the log and the health check. Never a key.
    pub message: String,
}

impl fmt::Display for MeaningFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the meaning component failed: {}", self.message)
    }
}

impl std::error::Error for MeaningFailure {}

/// A replaceable function from text to a unit vector, with an id
/// (section 6.1).
///
/// Nothing learned depends on it: learned weights are keyed by node, and
/// replacing the component, or running with none, leaves every one of them
/// as it is (section 2, principle 9).
pub trait MeaningComponent: Send + Sync {
    /// The id of the component, stored as `meaning_by` beside every vector
    /// it makes. `None` for the form "none", which makes no vectors.
    fn id(&self) -> Option<ComponentId>;

    /// How many numbers each of its vectors has. 0 for the form "none".
    fn dimensions(&self) -> usize;

    /// The vectors of these texts, in the same order, one entry per text.
    ///
    /// An entry is `None` where the text has no vector (the form "none"; a
    /// text with nothing the component knows). Every vector returned has
    /// length 1, is finite, has [`Self::dimensions`] numbers and carries
    /// [`Self::id`]. An `Err` means the component failed for the whole call.
    ///
    /// This may wait on a server, so it is never called inside a transaction
    /// (section 22.1, rule 5).
    fn embed(
        &self,
        texts: &[&str],
        used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure>;

    /// The vector that stands for several texts together: the context vector
    /// of a point and the vector of a situation, from the vectors of the
    /// input text and of the action text (section 7.2). Parts that are empty
    /// are left out by the caller.
    fn combine(&self, parts: &[&MeaningVector]) -> Option<MeaningVector> {
        sum_to_unit(parts)
    }

    /// The nearness of two vectors, from 0 to 1 (section 6.3). This is the
    /// only way the engine obtains a nearness from two vectors.
    fn near(&self, calibration: &Calibration, a: &MeaningVector, b: &MeaningVector) -> Nearness {
        calibrated_near(calibration, a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cal(c0: f64, c1: f64) -> Calibration {
        Calibration {
            component: ComponentId::from("table-a"),
            c0,
            c1,
            ..Calibration::default()
        }
    }

    fn vec_by(by: &str, values: &[f32]) -> MeaningVector {
        MeaningVector {
            by: ComponentId::from(by),
            values: values.to_vec(),
        }
    }

    #[test]
    fn r6_3_near_is_the_cosine_on_the_scale_from_c0_to_c1() {
        let c = cal(0.2, 0.8);
        assert_eq!(c.near_of_cosine(0.2), 0.0);
        assert_eq!(c.near_of_cosine(0.8), 1.0);
        assert!((c.near_of_cosine(0.5) - 0.5).abs() < 1e-15);
        assert!((c.near_of_cosine(0.35) - 0.25).abs() < 1e-15);
    }

    #[test]
    fn r6_3_near_is_clamped_to_0_and_1() {
        let c = cal(0.2, 0.8);
        assert_eq!(c.near_of_cosine(-1.0), 0.0);
        assert_eq!(c.near_of_cosine(0.1), 0.0);
        assert_eq!(c.near_of_cosine(0.9), 1.0);
        assert_eq!(c.near_of_cosine(1.0), 1.0);
    }

    #[test]
    fn r6_3_a_calibration_with_no_gap_or_a_cosine_that_is_no_number_gives_0() {
        assert_eq!(cal(0.5, 0.5).near_of_cosine(0.9), 0.0);
        assert_eq!(cal(0.8, 0.2).near_of_cosine(0.9), 0.0);
        assert_eq!(cal(0.2, 0.8).near_of_cosine(f64::NAN), 0.0);
        assert_eq!(cal(f64::NAN, 0.8).near_of_cosine(0.5), 0.0);
    }

    #[test]
    fn r6_3_vectors_of_different_components_have_nearness_0() {
        let c = cal(0.0, 1.0);
        let a = vec_by("table-a", &[1.0, 0.0]);
        let same = vec_by("table-a", &[1.0, 0.0]);
        let other = vec_by("table-b", &[1.0, 0.0]);
        assert_eq!(calibrated_near(&c, &a, &same), 1.0);
        assert_eq!(calibrated_near(&c, &a, &other), 0.0);
        assert_eq!(calibrated_near(&c, &other, &a), 0.0);
        // Two vectors of one component that is not the calibrated one.
        assert_eq!(calibrated_near(&c, &other, &other), 0.0);
    }

    #[test]
    fn r6_3_calibrated_near_follows_the_cosine_of_the_two_vectors() {
        let c = cal(0.0, 1.0);
        let a = vec_by("table-a", &[1.0, 0.0]);
        let b = vec_by("table-a", &[0.6, 0.8]);
        let near = calibrated_near(&c, &a, &b);
        assert!((near - 0.6).abs() < 1e-6, "{near}");
        let opposite = vec_by("table-a", &[-1.0, 0.0]);
        assert_eq!(calibrated_near(&c, &a, &opposite), 0.0);
    }

    #[test]
    fn r6_1_vectors_that_cannot_be_compared_have_nearness_0() {
        let c = cal(0.0, 1.0);
        let a = vec_by("table-a", &[1.0, 0.0]);
        let short = vec_by("table-a", &[1.0]);
        let zero = vec_by("table-a", &[0.0, 0.0]);
        let broken = vec_by("table-a", &[f32::NAN, 0.0]);
        assert_eq!(calibrated_near(&c, &a, &short), 0.0);
        assert_eq!(calibrated_near(&c, &a, &zero), 0.0);
        assert_eq!(calibrated_near(&c, &a, &broken), 0.0);
        assert!(!broken.is_finite());
        assert!(a.is_finite());
    }

    #[test]
    fn r7_2_the_context_vector_is_the_sum_of_its_parts_scaled_to_length_1() {
        let u_in = vec_by("table-a", &[1.0, 0.0]);
        let u_act = vec_by("table-a", &[0.0, 1.0]);
        let both = sum_to_unit(&[&u_in, &u_act]).expect("a direction");
        let half = (0.5_f64).sqrt() as f32;
        assert!((both.values[0] - half).abs() < 1e-6);
        assert!((both.values[1] - half).abs() < 1e-6);
        let length = dot(&both.values, &both.values).unwrap().sqrt();
        assert!((length - 1.0).abs() < 1e-6);
        assert_eq!(both.by, u_in.by);
        // Equal say: the result is as near to one part as to the other.
        let c = cal(0.0, 1.0);
        let n_in = calibrated_near(&c, &both, &u_in);
        let n_act = calibrated_near(&c, &both, &u_act);
        assert!((n_in - n_act).abs() < 1e-6);
    }

    #[test]
    fn r7_2_a_part_that_is_empty_is_left_out_and_one_part_stands_alone() {
        let u_in = vec_by("table-a", &[0.6, 0.8]);
        let alone = sum_to_unit(&[&u_in]).expect("a direction");
        assert!((alone.values[0] - 0.6).abs() < 1e-6);
        assert!((alone.values[1] - 0.8).abs() < 1e-6);
        assert_eq!(sum_to_unit(&[]), None);
    }

    #[test]
    fn r7_2_parts_that_cannot_be_summed_give_no_context_vector() {
        let a = vec_by("table-a", &[1.0, 0.0]);
        let other_component = vec_by("table-b", &[0.0, 1.0]);
        let other_length = vec_by("table-a", &[0.0, 1.0, 0.0]);
        let opposite = vec_by("table-a", &[-1.0, 0.0]);
        assert_eq!(sum_to_unit(&[&a, &other_component]), None);
        assert_eq!(sum_to_unit(&[&a, &other_length]), None);
        assert_eq!(sum_to_unit(&[&a, &opposite]), None, "no direction");
    }

    /// A component whose nearness is scripted: what a scenario test uses to
    /// give the nearness values of section 29 as inputs.
    struct Scripted;

    impl MeaningComponent for Scripted {
        fn id(&self) -> Option<ComponentId> {
            Some(ComponentId::from("scripted"))
        }
        fn dimensions(&self) -> usize {
            1
        }
        fn embed(
            &self,
            texts: &[&str],
            _used_for: EmbedUse,
        ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
            Ok(texts
                .iter()
                .map(|t| Some(vec_by("scripted", &[t.len() as f32])))
                .collect())
        }
        fn near(&self, _c: &Calibration, a: &MeaningVector, b: &MeaningVector) -> Nearness {
            if a.values == b.values { 1.0 } else { 0.8 }
        }
    }

    #[test]
    fn a_component_can_script_nearness_and_keeps_the_default_combination() {
        let m: &dyn MeaningComponent = &Scripted;
        let vs = m.embed(&["ab", "abc"], EmbedUse::Point).unwrap();
        let a = vs[0].clone().unwrap();
        let b = vs[1].clone().unwrap();
        let c = cal(0.0, 1.0);
        assert_eq!(m.near(&c, &a, &b), 0.8);
        assert_eq!(m.near(&c, &a, &a), 1.0);
        assert!(m.combine(&[&a, &b]).is_some());
    }
}
