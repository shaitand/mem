// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The form of the meaning component that gives no vectors (SPEC.md
//! sections 6.1 and 6.5).
//!
//! With this form nothing is called by meaning except by exact words, no
//! situation is found or created, no element has neighbours and the idle
//! pass draws no pairs. Those consequences are the engine's; what this
//! module gives is the component they follow from: one with no id, whose
//! every text has no vector. It is also what the system runs with after a
//! component is refused by the calibration (section 6.3, step 4) and while
//! a configured server has changed (section 6.1).

use mem_types::{ComponentId, EmbedUse, MeaningComponent, MeaningFailure, MeaningVector};

/// The meaning component of the form "none" (section 6.1, third row of the
/// table of forms): it has no id and gives no meaning vector for any text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoMeaning;

impl MeaningComponent for NoMeaning {
    /// No id: nothing it could have made is stored.
    fn id(&self) -> Option<ComponentId> {
        None
    }

    /// 0: it makes no vectors.
    fn dimensions(&self) -> usize {
        0
    }

    /// One missing entry per text. It never fails.
    fn embed(
        &self,
        texts: &[&str],
        _used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        Ok(vec![None; texts.len()])
    }

    /// No context vector, whatever the parts (section 7.2: with the
    /// component none there is no context vector at a point).
    fn combine(&self, _parts: &[&MeaningVector]) -> Option<MeaningVector> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::Calibration;

    #[test]
    fn r6_1_3_the_form_none_has_no_id_and_gives_no_vector_for_any_text() {
        let none = NoMeaning;
        assert_eq!(none.id(), None);
        assert_eq!(none.dimensions(), 0);
        for used_for in [EmbedUse::Point, EmbedUse::Bulk] {
            let vectors = none
                .embed(
                    &["the archive rejects a batch", "", "ERR_CONN_42"],
                    used_for,
                )
                .expect("the form none never fails");
            assert_eq!(vectors, vec![None, None, None]);
        }
        assert_eq!(none.embed(&[], EmbedUse::Point), Ok(Vec::new()));
    }

    #[test]
    fn r6_5_3_with_none_there_is_no_context_vector_and_nothing_is_near() {
        let none = NoMeaning;
        // Vectors left in the store by an earlier component do nothing.
        let old = MeaningVector {
            by: ComponentId::from("an-earlier-table"),
            values: vec![1.0, 0.0],
        };
        assert_eq!(none.combine(&[&old, &old]), None);
        assert_eq!(none.combine(&[]), None);
        // A calibration of the form none does not exist; against any other
        // calibration a vector of another component has nearness 0.
        let calibration = Calibration {
            component: ComponentId::from("the-present-table"),
            c0: 0.0,
            c1: 1.0,
            ..Calibration::default()
        };
        assert_eq!(none.near(&calibration, &old, &old), 0.0);
    }
}
