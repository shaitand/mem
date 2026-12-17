// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The attention report as data (SPEC.md section 11, "The attention
//! report").
//!
//! The part that reads a model's transcript, and any other harness, report
//! the same thing, once or more per turn and at the latest when the turn
//! closes. The store does the attribution from the report and its own log of
//! commands and actions. Checking a report against section 11 is the
//! engine's work; this module only gives the shape.

use crate::ids::{PassId, SessionId};
use serde::{Deserialize, Serialize};

/// The three built-in ways of measuring attention (section 11, "Methods").
/// A harness that measures some other way reports its own method name.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinMethod {
    /// The reply's thinking-token figure as the harness records it.
    #[default]
    ThinkingTokens,
    /// The tokens of the reply's thinking text, by the program's own fixed
    /// tokeniser.
    ThinkingText,
    /// The tokens generated in the step outside its commands and actions.
    StepTokens,
}

impl BuiltinMethod {
    /// The three, in the order `auto` tries them.
    pub const IN_ORDER: [BuiltinMethod; 3] = [
        BuiltinMethod::ThinkingTokens,
        BuiltinMethod::ThinkingText,
        BuiltinMethod::StepTokens,
    ];

    /// The name carried in a report's `method` and in the configuration.
    pub fn as_str(self) -> &'static str {
        match self {
            BuiltinMethod::ThinkingTokens => "thinking_tokens",
            BuiltinMethod::ThinkingText => "thinking_text",
            BuiltinMethod::StepTokens => "step_tokens",
        }
    }

    /// The built-in method of this name, if it is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::IN_ORDER.into_iter().find(|m| m.as_str() == name)
    }
}

/// The unit the three built-in methods report in.
pub const UNIT_TOKENS: &str = "tokens";

/// What a report is about: a session's open turn, or an idle pass
/// (section 17: "the attention report of a pass carries `pass` in place of
/// `session`").
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportSubject {
    /// The session. The store places each step in a turn.
    Session(SessionId),
    /// The idle pass. Steps are numbered within the pass.
    Pass(PassId),
}

impl Default for ReportSubject {
    fn default() -> Self {
        ReportSubject::Session(SessionId::default())
    }
}

/// One call a step made, as the request that carried it named it
/// (section 11, "Reading a transcript"). It is the join between the report
/// and the store's command log.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StepCall {
    /// The number of the reply that made the call, as counted in the
    /// transcript.
    pub reply: u64,
    /// The harness's call id, where it has one.
    pub call_id: Option<String>,
}

/// One step of the report: one reply of the model (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportStep {
    /// The step's number: 1 to n in order.
    pub number: u64,
    /// The amount of thinking, a whole number. It is signed so that a
    /// harness's report with a negative amount can be received and refused
    /// (`refused_report`); an amount that is not whole does not parse.
    pub amount: i64,
    /// The calls the step made.
    #[serde(default)]
    pub calls: Vec<StepCall>,
    /// The step's measured text, where there is one. Read only to count it
    /// and for the two matches of section 11, way 2.
    #[serde(default)]
    pub text: Option<String>,
}

/// The attention report (section 11).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionReport {
    /// Which session, or which idle pass.
    pub subject: ReportSubject,
    /// How attention was measured: a built-in method name or the harness's
    /// own.
    pub method: String,
    /// The unit of the amounts.
    pub unit: String,
    /// Every step of the turn (or pass) so far, in order.
    pub steps: Vec<ReportStep>,
    /// All thinking of the turn in the same unit, steps that operate on no
    /// element included. Signed for the same reason as a step's amount.
    pub total: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r11_methods_the_three_built_in_names_in_the_order_auto_tries_them() {
        let names: Vec<_> = BuiltinMethod::IN_ORDER.iter().map(|m| m.as_str()).collect();
        assert_eq!(names, ["thinking_tokens", "thinking_text", "step_tokens"]);
        for m in BuiltinMethod::IN_ORDER {
            assert_eq!(BuiltinMethod::from_name(m.as_str()), Some(m));
            assert_eq!(
                serde_json::to_string(&m).unwrap(),
                format!("\"{}\"", m.as_str())
            );
        }
        assert_eq!(BuiltinMethod::from_name("showings"), None);
    }

    #[test]
    fn r11_report_carries_session_method_unit_steps_and_total() {
        let report = AttentionReport {
            subject: ReportSubject::Session(SessionId::from("s1")),
            method: BuiltinMethod::ThinkingTokens.as_str().to_owned(),
            unit: UNIT_TOKENS.to_owned(),
            steps: vec![
                ReportStep {
                    number: 1,
                    amount: 600,
                    calls: vec![StepCall {
                        reply: 4,
                        call_id: Some("toolu_1".into()),
                    }],
                    text: None,
                },
                ReportStep {
                    number: 2,
                    amount: 1400,
                    calls: vec![],
                    text: Some("thinking".into()),
                },
            ],
            total: 2000,
        };
        let json = serde_json::to_string(&report).unwrap();
        let back: AttentionReport = serde_json::from_str(&json).unwrap();
        assert_eq!(back, report);
    }

    #[test]
    fn r11_an_amount_that_is_not_whole_does_not_parse_and_a_negative_one_is_kept_to_be_refused() {
        let whole = r#"{"number":1,"amount":5,"calls":[],"text":null}"#;
        assert!(serde_json::from_str::<ReportStep>(whole).is_ok());
        let part = r#"{"number":1,"amount":5.5,"calls":[],"text":null}"#;
        assert!(serde_json::from_str::<ReportStep>(part).is_err());
        let negative = r#"{"number":1,"amount":-5,"calls":[],"text":null}"#;
        let step: ReportStep = serde_json::from_str(negative).unwrap();
        assert_eq!(step.amount, -5);
    }

    #[test]
    fn r17_a_pass_report_carries_the_pass_in_place_of_the_session() {
        let subject = ReportSubject::Pass(PassId(3));
        let json = serde_json::to_string(&subject).unwrap();
        assert_eq!(json, r#"{"pass":3}"#);
        assert_eq!(
            serde_json::to_string(&ReportSubject::Session(SessionId::from("abc"))).unwrap(),
            r#"{"session":"abc"}"#
        );
    }
}
