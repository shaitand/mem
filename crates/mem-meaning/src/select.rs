// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Choosing the form of the component from the configuration (SPEC.md
//! section 30.4, key `meaning`), and the refusal rule of section 6.1: a
//! returned vector that is not finite, or not of the component's length, is
//! refused and treated as missing, whichever form returned it.
//!
//! [`select`] makes the built-in, server or none form from the `meaning`
//! key and wraps it in [`Checked`], so that nothing the engine is handed
//! can carry a vector that breaks the rule.

use crate::builtin::{BuiltinError, BuiltinTable};
use crate::calibration::{CalibrationError, CalibrationFile, CalibrationValues, calibrate};
use crate::none::NoMeaning;
use crate::server::{ServerComponent, ServerLimits, server_id_parts};
use mem_types::{
    Calibration, ComponentId, Config, EmbedUse, MeaningComponent, MeaningFailure, MeaningSetting,
    MeaningVector, Nearness,
};
use std::fmt;
use std::path::Path;

/// `values` scaled to length 1 as a vector of the component `by`. Gives
/// nothing when it has not `dimensions` numbers, holds a number that is not
/// finite, or has no direction (section 6.1: such a vector is refused and
/// treated as missing).
///
/// The length is worked out and divided by in double precision, so the
/// stored single-precision numbers are each rounded once.
pub(crate) fn unit_vector(
    by: &ComponentId,
    values: &[f32],
    dimensions: usize,
) -> Option<MeaningVector> {
    if values.len() != dimensions || values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut square = 0.0_f64;
    for v in values {
        square += f64::from(*v) * f64::from(*v);
    }
    let length = square.sqrt();
    if !length.is_finite() || length <= 0.0 {
        return None;
    }
    // Stored vectors are single precision; the narrowing is intended.
    let scaled: Vec<f32> = values
        .iter()
        .map(|v| (f64::from(*v) / length) as f32)
        .collect();
    scaled.iter().all(|v| v.is_finite()).then(|| MeaningVector {
        by: by.clone(),
        values: scaled,
    })
}

/// A meaning component whose every returned vector has been checked
/// (section 6.1): one that is not finite, not of the component's length,
/// or not marked with the component's id is refused and treated as
/// missing. An answer with the wrong number of entries is a failure of the
/// call.
///
/// Everything else is the wrapped component's own: its id, its length, how
/// it combines vectors and how it works out a nearness.
pub struct Checked(Box<dyn MeaningComponent>);

impl Checked {
    /// Wraps a component.
    pub fn new(component: impl MeaningComponent + 'static) -> Self {
        Checked(Box::new(component))
    }
}

impl fmt::Debug for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Checked")
            .field("id", &self.0.id())
            .field("dimensions", &self.0.dimensions())
            .finish()
    }
}

impl MeaningComponent for Checked {
    fn id(&self) -> Option<ComponentId> {
        self.0.id()
    }

    fn dimensions(&self) -> usize {
        self.0.dimensions()
    }

    fn embed(
        &self,
        texts: &[&str],
        used_for: EmbedUse,
    ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
        let found = self.0.embed(texts, used_for)?;
        if found.len() != texts.len() {
            return Err(MeaningFailure {
                message: format!(
                    "{} vectors were given for {} texts",
                    found.len(),
                    texts.len()
                ),
            });
        }
        let id = self.0.id();
        let dimensions = self.0.dimensions();
        Ok(found
            .into_iter()
            .map(|vector| {
                vector.filter(|v| {
                    v.is_finite() && v.values.len() == dimensions && Some(&v.by) == id.as_ref()
                })
            })
            .collect())
    }

    fn combine(&self, parts: &[&MeaningVector]) -> Option<MeaningVector> {
        self.0
            .combine(parts)
            .filter(|v| v.is_finite() && v.values.len() == self.0.dimensions())
    }

    fn near(&self, calibration: &Calibration, a: &MeaningVector, b: &MeaningVector) -> Nearness {
        self.0.near(calibration, a, b)
    }
}

/// The three forms of the meaning component (section 6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeaningForm {
    /// The built-in static table.
    Builtin,
    /// A configured server.
    Server,
    /// No meaning vectors.
    None,
}

/// Why the configured form could not be made. The system then runs with
/// the form "none" ([`Selected::none`]) until the cause is gone; nothing
/// learned changes because of it (section 2, principle 9).
#[derive(Clone, Debug, PartialEq)]
pub enum SelectError {
    /// The built-in table could not be loaded.
    Builtin(BuiltinError),
    /// A configured server is being installed and did not say how long its
    /// vectors are.
    Server(MeaningFailure),
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SelectError::Builtin(error) => write!(f, "{error}"),
            SelectError::Server(failure) => write!(f, "{failure}"),
        }
    }
}

impl std::error::Error for SelectError {}

/// A meaning component made from the configuration, and which form it is.
#[derive(Debug)]
pub struct Selected {
    /// The component, with every vector it returns checked.
    pub component: Checked,
    /// Its form.
    pub form: MeaningForm,
}

impl Selected {
    /// The form "none": what the system runs with when no component is
    /// configured, when the configured one could not be made, and after a
    /// component is refused by the calibration (section 6.3, step 4).
    pub fn none() -> Self {
        Selected {
            component: Checked::new(NoMeaning),
            form: MeaningForm::None,
        }
    }

    /// Steps 1 to 5 of section 6.3 for this component. For a configured
    /// server the vectors of the first eight sentences are kept in the
    /// calibration (section 6.1); for the built-in table none are.
    pub fn calibrate(
        &self,
        file: &CalibrationFile,
        values: CalibrationValues,
    ) -> Result<Calibration, CalibrationError> {
        calibrate(
            &self.component,
            file,
            values,
            self.form == MeaningForm::Server,
        )
    }
}

/// Makes the meaning component the configuration names (section 30.4, key
/// `meaning`: `builtin`, `none`, or `server` with `address`, `model` and
/// `key_env`).
///
/// - `builtin`: the shipped table is loaded from `table_folder` and checked
///   against its recorded hashes.
/// - `server`: when `stored` is the id of this same address and model name,
///   the vector length is taken from it and nothing is sent; otherwise the
///   server is being installed and is asked one text to learn the length.
///   No address but the configured one is contacted.
/// - `none`: no vectors.
///
/// `stored` is the store's `meaning_by`. Whether the component made here is
/// the stored one, and whether a recompute is owed, is for the caller to
/// see by comparing ids.
pub fn select(
    config: &Config,
    table_folder: &Path,
    stored: Option<&ComponentId>,
) -> Result<Selected, SelectError> {
    match &config.meaning {
        MeaningSetting::Builtin => {
            let table = BuiltinTable::load(table_folder).map_err(SelectError::Builtin)?;
            Ok(Selected {
                component: Checked::new(table),
                form: MeaningForm::Builtin,
            })
        }
        MeaningSetting::None => Ok(Selected::none()),
        MeaningSetting::Server {
            address,
            model,
            key_env,
        } => {
            let limits = ServerLimits::from_config(config);
            let known = stored
                .and_then(server_id_parts)
                .filter(|(a, m, _)| a == address && m == model)
                .map(|(_, _, dimensions)| dimensions);
            let server = match known {
                Some(dimensions) => ServerComponent::with_dimensions(
                    address,
                    model,
                    key_env.as_deref(),
                    dimensions,
                    limits,
                ),
                None => ServerComponent::install(address, model, key_env.as_deref(), limits)
                    .map_err(SelectError::Server)?,
            };
            Ok(Selected {
                component: Checked::new(server),
                form: MeaningForm::Server,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::BUILTIN_TABLE_HASH;
    use crate::builtin::tests::table_folder;
    use crate::calibration::tests::{Scripted, shipped_file};
    use crate::server::server_component_id;
    use crate::server::tests::{TestServer, plain_vector};

    #[test]
    fn r6_1_a_vector_that_is_not_finite_or_of_the_wrong_length_is_refused() {
        let by = ComponentId::from("t");
        assert_eq!(unit_vector(&by, &[3.0, 4.0], 3), None);
        assert_eq!(unit_vector(&by, &[f32::NAN, 4.0], 2), None);
        assert_eq!(unit_vector(&by, &[f32::INFINITY, 4.0], 2), None);
        assert_eq!(unit_vector(&by, &[0.0, 0.0], 2), None);
        let v = unit_vector(&by, &[3.0, 4.0], 2).expect("a direction");
        assert!((v.values[0] - 0.6).abs() < 1e-7);
        assert!((v.values[1] - 0.8).abs() < 1e-7);
        assert_eq!(v.by, by);
    }

    #[test]
    fn r6_1_a_refused_vector_is_treated_as_missing_whichever_component_returned_it() {
        let component = Checked::new(Scripted {
            id: "sloppy",
            dimensions: 2,
            vector: |text: &str| match text {
                "nan" => Some(vec![f32::NAN, 1.0]),
                "infinite" => Some(vec![1.0, f32::NEG_INFINITY]),
                "short" => Some(vec![1.0]),
                "long" => Some(vec![1.0, 0.0, 0.0]),
                "empty" => Some(Vec::new()),
                "missing" => None,
                _ => Some(vec![0.6, 0.8]),
            },
        });
        let texts = [
            "fine", "nan", "infinite", "short", "long", "empty", "missing", "fine too",
        ];
        let vectors = component
            .embed(&texts, EmbedUse::Point)
            .expect("the call itself does not fail");
        let kept: Vec<bool> = vectors.iter().map(Option::is_some).collect();
        assert_eq!(kept, [true, false, false, false, false, false, false, true]);
        assert_eq!(component.id(), Some(ComponentId::from("sloppy")));
        assert_eq!(component.dimensions(), 2);
    }

    #[test]
    fn r6_1_a_vector_marked_with_another_components_id_is_refused() {
        struct Mislabelled;
        impl MeaningComponent for Mislabelled {
            fn id(&self) -> Option<ComponentId> {
                Some(ComponentId::from("mine"))
            }
            fn dimensions(&self) -> usize {
                2
            }
            fn embed(
                &self,
                texts: &[&str],
                _used_for: EmbedUse,
            ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
                Ok(texts
                    .iter()
                    .map(|text| {
                        Some(MeaningVector {
                            by: ComponentId::from(if *text == "other" { "theirs" } else { "mine" }),
                            values: vec![1.0, 0.0],
                        })
                    })
                    .collect())
            }
        }
        let vectors = Checked::new(Mislabelled)
            .embed(&["own", "other"], EmbedUse::Point)
            .expect("the call does not fail");
        assert!(vectors[0].is_some());
        assert_eq!(vectors[1], None);
    }

    #[test]
    fn r6_1_an_answer_with_the_wrong_number_of_entries_fails_the_call() {
        struct Short;
        impl MeaningComponent for Short {
            fn id(&self) -> Option<ComponentId> {
                Some(ComponentId::from("short"))
            }
            fn dimensions(&self) -> usize {
                1
            }
            fn embed(
                &self,
                _texts: &[&str],
                _used_for: EmbedUse,
            ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
                Ok(vec![None])
            }
        }
        assert!(
            Checked::new(Short)
                .embed(&["a", "b"], EmbedUse::Point)
                .is_err()
        );
        assert_eq!(
            Checked::new(Short).embed(&["a"], EmbedUse::Point),
            Ok(vec![None])
        );
    }

    #[test]
    fn r6_1_the_checked_component_keeps_the_nearness_and_combination_of_the_one_inside() {
        struct Fixed;
        impl MeaningComponent for Fixed {
            fn id(&self) -> Option<ComponentId> {
                Some(ComponentId::from("fixed"))
            }
            fn dimensions(&self) -> usize {
                2
            }
            fn embed(
                &self,
                texts: &[&str],
                _used_for: EmbedUse,
            ) -> Result<Vec<Option<MeaningVector>>, MeaningFailure> {
                Ok(vec![None; texts.len()])
            }
            fn near(&self, _c: &Calibration, _a: &MeaningVector, _b: &MeaningVector) -> Nearness {
                0.8
            }
        }
        let component = Checked::new(Fixed);
        let a = MeaningVector {
            by: ComponentId::from("fixed"),
            values: vec![1.0, 0.0],
        };
        let b = MeaningVector {
            by: ComponentId::from("fixed"),
            values: vec![0.0, 1.0],
        };
        assert_eq!(component.near(&Calibration::default(), &a, &b), 0.8);
        let both = component.combine(&[&a, &b]).expect("a direction");
        assert!((both.values[0] - both.values[1]).abs() < 1e-7);
    }

    #[test]
    fn r30_4_meaning_builtin_gives_the_shipped_table() {
        let config = Config::default();
        assert_eq!(config.meaning, MeaningSetting::Builtin, "the default");
        let selected = select(&config, &table_folder(), None).expect("the shipped table");
        assert_eq!(selected.form, MeaningForm::Builtin);
        assert_eq!(
            selected.component.id(),
            Some(ComponentId::from(BUILTIN_TABLE_HASH))
        );
        assert_eq!(selected.component.dimensions(), 256);
        let vectors = selected
            .component
            .embed(&["bread and butter"], EmbedUse::Point)
            .expect("never fails");
        assert!(vectors[0].is_some());
        // The built-in table keeps no stored sentences.
        let calibration = selected
            .calibrate(shipped_file(), CalibrationValues::from_config(&config))
            .expect("the shipped table calibrates");
        assert!(calibration.probes.is_empty());
    }

    #[test]
    fn r30_4_meaning_builtin_with_no_table_is_an_error_and_none_is_what_runs() {
        let config = Config::default();
        let missing = table_folder().join("no-such-folder");
        match select(&config, &missing, None) {
            Err(SelectError::Builtin(BuiltinError::Unreadable { .. })) => {}
            other => panic!("expected an unreadable table, got {other:?}"),
        }
        let fallback = Selected::none();
        assert_eq!(fallback.form, MeaningForm::None);
        assert_eq!(fallback.component.id(), None);
    }

    #[test]
    fn r30_4_meaning_none_gives_no_vectors_and_no_calibration() {
        let config = Config {
            meaning: MeaningSetting::None,
            ..Config::default()
        };
        // The table folder is not read for this form.
        let selected = select(&config, Path::new("no-such-folder"), None).expect("nothing to load");
        assert_eq!(selected.form, MeaningForm::None);
        assert_eq!(selected.component.id(), None);
        assert_eq!(
            selected.component.embed(&["anything"], EmbedUse::Point),
            Ok(vec![None])
        );
        assert_eq!(
            selected.calibrate(shipped_file(), CalibrationValues::default()),
            Err(CalibrationError::NoComponent)
        );
    }

    #[test]
    fn r30_4_meaning_server_is_installed_by_asking_it_and_keeps_its_stored_sentences() {
        let server = TestServer::answering(plain_vector);
        let config = Config {
            meaning: MeaningSetting::Server {
                address: server.address().to_owned(),
                model: "test-model".to_owned(),
                key_env: None,
            },
            embed_timeout: 10_000,
            embed_timeout_bulk: 20_000,
            ..Config::default()
        };
        let selected =
            select(&config, Path::new("no-such-folder"), None).expect("the server answers");
        assert_eq!(selected.form, MeaningForm::Server);
        let id = server_component_id(server.address(), "test-model", 3);
        assert_eq!(selected.component.id(), Some(id.clone()));
        assert_eq!(selected.component.dimensions(), 3);
        assert_eq!(server.seen().len(), 1, "one text, to learn the length");

        // With the id stored, the length is taken from it and nothing is
        // sent.
        let again = select(&config, Path::new("no-such-folder"), Some(&id)).expect("no call");
        assert_eq!(again.component.id(), Some(id.clone()));
        assert_eq!(server.seen().len(), 1);

        // A stored id of another component does not give the length: the
        // server is installed afresh.
        let builtin = ComponentId::from(BUILTIN_TABLE_HASH);
        let fresh = select(&config, Path::new("no-such-folder"), Some(&builtin)).expect("answers");
        assert_eq!(fresh.component.id(), Some(id));
        assert_eq!(server.seen().len(), 2);
        let other_model = server_component_id(server.address(), "another-model", 99);
        let fresh =
            select(&config, Path::new("no-such-folder"), Some(&other_model)).expect("answers");
        assert_eq!(fresh.component.dimensions(), 3);
        assert_eq!(server.seen().len(), 3);
    }

    #[test]
    fn r30_4_meaning_server_that_does_not_answer_at_install_is_an_error() {
        let address = {
            let listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("a port on this machine");
            let port = listener.local_addr().expect("an address").port();
            format!("http://127.0.0.1:{port}/v1/embeddings")
        };
        let config = Config {
            meaning: MeaningSetting::Server {
                address: address.clone(),
                model: "test-model".to_owned(),
                key_env: None,
            },
            embed_timeout_bulk: 5_000,
            ..Config::default()
        };
        match select(&config, Path::new("no-such-folder"), None) {
            Err(SelectError::Server(failure)) => {
                assert!(failure.message.contains(&address), "{failure}");
            }
            other => panic!("expected a failure, got {other:?}"),
        }
        // With its id stored the component is made without a call, and it
        // is each later call that fails: the point runs as with none.
        let id = server_component_id(&address, "test-model", 3);
        let selected = select(&config, Path::new("no-such-folder"), Some(&id)).expect("no call");
        assert!(
            selected
                .component
                .embed(&["a text"], EmbedUse::Bulk)
                .is_err()
        );
    }
}
