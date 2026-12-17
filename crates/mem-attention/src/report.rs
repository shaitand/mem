// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The attention report (SPEC.md section 11, "The attention report" and
//! "When reports are sent").
//!
//! [`build_report`] makes the report of a turn from the replies read in a
//! transcript: every step listed in order and numbered from 1, each with
//! its whole amount, the calls it made and its measured text where there
//! is one, and a total equal to the sum.
//!
//! [`check_report`] is the other direction: a report handed in by any
//! other harness is held against what section 11 says the store refuses,
//! and [`parse_report`] reads one from JSON. A refusal names what was
//! wrong; it is reported with the error code `refused_report`
//! (section 30.1).

use crate::methods::measure;
use crate::transcript::ModelReply;
use mem_types::{
    AttentionReport, BuiltinMethod, ErrorCode, MemError, ReportStep, ReportSubject, StepCall,
    UNIT_TOKENS,
};
use serde_json::Value;
use std::fmt;

/// Why a report could not be built from a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportError {
    /// The amounts are too large to be summed as whole numbers.
    TooLarge,
    /// The content of the turn's first replies is no longer kept by the
    /// reader; the transcript has to be read again from its start.
    NotKept {
        /// The first reply of the turn.
        first_reply: u64,
        /// The first reply whose content is kept.
        kept_from: u64,
    },
}

impl fmt::Display for ReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReportError::TooLarge => f.write_str("the amounts of the turn are too large to sum"),
            ReportError::NotKept {
                first_reply,
                kept_from,
            } => write!(
                f,
                "the turn begins at reply {first_reply} and replies are kept only from {kept_from}"
            ),
        }
    }
}

impl std::error::Error for ReportError {}

/// The attention report of a turn (section 11, "The attention report").
///
/// `replies` are the replies of the turn so far, in order; the reply that
/// makes the present call is among them, because its thinking precedes
/// its call (section 11, "When reports are sent"). Every one is listed,
/// those with no thinking and no call too, so that the total is the whole
/// of the turn's thought. Steps are numbered from 1 within the turn
/// (section 4). Each call carries the number of the reply that made it,
/// as counted in the transcript, and the harness's call id.
pub fn build_report(
    subject: ReportSubject,
    method: BuiltinMethod,
    replies: &[ModelReply],
) -> Result<AttentionReport, ReportError> {
    let mut steps = Vec::with_capacity(replies.len());
    let mut total: i64 = 0;
    for (at, reply) in replies.iter().enumerate() {
        let measured = measure(method, reply);
        let amount = i64::try_from(measured.amount).map_err(|_| ReportError::TooLarge)?;
        total = total.checked_add(amount).ok_or(ReportError::TooLarge)?;
        steps.push(ReportStep {
            number: at as u64 + 1,
            amount,
            calls: reply
                .calls()
                .map(|call| StepCall {
                    reply: reply.number,
                    call_id: call.id.clone(),
                })
                .collect(),
            text: measured.text,
        });
    }
    Ok(AttentionReport {
        subject,
        method: method.as_str().to_owned(),
        unit: UNIT_TOKENS.to_owned(),
        steps,
        total,
    })
}

/// The method and unit a round is measured in (section 11: "one method
/// and one unit for every turn of a round").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundMeasure {
    /// The round's method.
    pub method: String,
    /// The round's unit.
    pub unit: String,
}

/// Why a report is refused (section 11: "The store refuses a report
/// whose step numbers are not 1 to n in order, whose amounts are negative
/// or not whole, whose amounts do not sum to `total`, or whose method or
/// unit differs from the round's").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The text is not a report: not JSON, or a field is missing or of
    /// the wrong kind.
    Malformed(String),
    /// The step numbers are not 1 to n in order.
    StepNumbers {
        /// The place in the list, counted from 1.
        place: u64,
        /// The number found there.
        found: u64,
    },
    /// An amount is negative.
    NegativeAmount {
        /// The step, or `None` for the total.
        step: Option<u64>,
    },
    /// An amount is not a whole number.
    NotWhole {
        /// The place of the step in the list, counted from 1, or `None`
        /// for the total.
        place: Option<u64>,
    },
    /// The amounts do not sum to the total.
    TotalMismatch {
        /// The sum of the steps' amounts, where it can be formed.
        sum: Option<i64>,
        /// The total the report states.
        total: i64,
    },
    /// The method differs from the round's.
    MethodDiffers {
        /// The round's method.
        round: String,
        /// The report's method.
        found: String,
    },
    /// The unit differs from the round's.
    UnitDiffers {
        /// The round's unit.
        round: String,
        /// The report's unit.
        found: String,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Malformed(why) => write!(f, "not an attention report: {why}"),
            Refusal::StepNumbers { place, found } => write!(
                f,
                "step numbers must be 1 to n in order: place {place} holds step {found}"
            ),
            Refusal::NegativeAmount { step: Some(step) } => {
                write!(f, "the amount of step {step} is negative")
            }
            Refusal::NegativeAmount { step: None } => f.write_str("the total is negative"),
            Refusal::NotWhole { place: Some(place) } => {
                write!(
                    f,
                    "the amount of the step at place {place} is not a whole number"
                )
            }
            Refusal::NotWhole { place: None } => f.write_str("the total is not a whole number"),
            Refusal::TotalMismatch {
                sum: Some(sum),
                total,
            } => write!(f, "the amounts sum to {sum} and the total says {total}"),
            Refusal::TotalMismatch { sum: None, total } => {
                write!(
                    f,
                    "the amounts are too large to sum and the total says {total}"
                )
            }
            Refusal::MethodDiffers { round, found } => {
                write!(
                    f,
                    "the round is measured by {round:?} and the report by {found:?}"
                )
            }
            Refusal::UnitDiffers { round, found } => {
                write!(
                    f,
                    "the round is measured in {round:?} and the report in {found:?}"
                )
            }
        }
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    /// The refusal as the error a request is answered with:
    /// `refused_report` (section 30.1).
    pub fn into_error(self) -> MemError {
        MemError::refused(ErrorCode::RefusedReport, self.to_string())
    }
}

/// Holds a report against section 11. The four refusals, in the order
/// the section gives them: step numbers 1 to n in order; no negative
/// amount (an amount that is not whole cannot be held by the report's
/// type, and is refused by [`parse_report`]); amounts that sum to the
/// total; the round's method and unit, where the round has them.
///
/// What a harness owes beyond this (amounts that measure consideration,
/// every step listed) is its duty and is not checked.
pub fn check_report(report: &AttentionReport, round: Option<&RoundMeasure>) -> Result<(), Refusal> {
    for (at, step) in report.steps.iter().enumerate() {
        let place = at as u64 + 1;
        if step.number != place {
            return Err(Refusal::StepNumbers {
                place,
                found: step.number,
            });
        }
    }
    if let Some(step) = report.steps.iter().find(|step| step.amount < 0) {
        return Err(Refusal::NegativeAmount {
            step: Some(step.number),
        });
    }
    let sum = report
        .steps
        .iter()
        .try_fold(0i64, |sum, step| sum.checked_add(step.amount));
    if sum != Some(report.total) {
        return Err(Refusal::TotalMismatch {
            sum,
            total: report.total,
        });
    }
    if let Some(round) = round {
        if round.method != report.method {
            return Err(Refusal::MethodDiffers {
                round: round.method.clone(),
                found: report.method.clone(),
            });
        }
        if round.unit != report.unit {
            return Err(Refusal::UnitDiffers {
                round: round.unit.clone(),
                found: report.unit.clone(),
            });
        }
    }
    Ok(())
}

/// Makes a JSON amount a whole number where it is one. A number written
/// with a fraction of zero (`5.0`) is whole. `Err` when it is a number
/// that is not whole.
fn whole(value: &mut Value) -> Result<(), ()> {
    let Value::Number(number) = &*value else {
        // Not a number at all: left for the shape check to refuse.
        return Ok(());
    };
    if number.is_i64() || number.is_u64() {
        // Whole as written. One too large for the report is refused by
        // the shape check.
        return Ok(());
    }
    // 2^63 as a double; a whole double below it in size fits an i64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    match number.as_f64() {
        Some(x) if x.is_finite() && x.fract() == 0.0 && (-LIMIT..LIMIT).contains(&x) => {
            // The cast is exact: x is whole and within the range.
            *value = Value::from(x as i64);
            Ok(())
        }
        _ => Err(()),
    }
}

/// Reads a report another harness hands in as JSON.
///
/// The fields are those of section 11. The subject may be given as
/// `subject: {session: ...}` or `subject: {pass: ...}`, or by a
/// `session` or `pass` field of the report itself. An amount that is not
/// whole is refused here; the rest is [`check_report`]'s.
pub fn parse_report(text: &str) -> Result<AttentionReport, Refusal> {
    let mut value: Value =
        serde_json::from_str(text).map_err(|e| Refusal::Malformed(e.to_string()))?;
    let Some(fields) = value.as_object_mut() else {
        return Err(Refusal::Malformed("not a JSON object".to_owned()));
    };
    if !fields.contains_key("subject") {
        for key in ["session", "pass"] {
            if let Some(named) = fields.remove(key) {
                let mut subject = serde_json::Map::new();
                subject.insert(key.to_owned(), named);
                fields.insert("subject".to_owned(), Value::Object(subject));
                break;
            }
        }
    }
    if let Some(Value::Array(steps)) = fields.get_mut("steps") {
        for (at, step) in steps.iter_mut().enumerate() {
            if let Some(amount) = step.get_mut("amount") {
                whole(amount).map_err(|()| Refusal::NotWhole {
                    place: Some(at as u64 + 1),
                })?;
            }
        }
    }
    if let Some(total) = fields.get_mut("total") {
        whole(total).map_err(|()| Refusal::NotWhole { place: None })?;
    }
    for required in ["subject", "method", "unit", "steps", "total"] {
        if !fields.contains_key(required) {
            return Err(Refusal::Malformed(format!(
                "the field `{required}` is missing"
            )));
        }
    }
    serde_json::from_value(value).map_err(|e| Refusal::Malformed(e.to_string()))
}

/// Reads and checks a report another harness hands in: [`parse_report`],
/// then [`check_report`].
pub fn accept_report(text: &str, round: Option<&RoundMeasure>) -> Result<AttentionReport, Refusal> {
    let report = parse_report(text)?;
    check_report(&report, round)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::CallKind;
    use crate::transcript::{Call, Part};
    use mem_types::{PassId, SessionId};

    fn subject() -> ReportSubject {
        ReportSubject::Session(SessionId::from("s1"))
    }

    fn call(id: &str) -> Part {
        Part::Call(Call {
            id: Some(id.to_owned()),
            tool: "Read".to_owned(),
            kind: CallKind::Action,
        })
    }

    fn reply(number: u64, thinking: u64, parts: Vec<Part>) -> ModelReply {
        ModelReply {
            number,
            id: format!("r{number}"),
            thinking_tokens: Some(thinking),
            parts,
            ..ModelReply::default()
        }
    }

    /// Three replies of a turn that began at the transcript's 7th reply.
    fn turn() -> Vec<ModelReply> {
        vec![
            reply(
                7,
                600,
                vec![Part::Thinking("which file".into()), call("t1"), call("t2")],
            ),
            reply(8, 0, vec![call("t3")]),
            reply(9, 1400, vec![Part::Text("done".into())]),
        ]
    }

    fn good() -> AttentionReport {
        build_report(subject(), BuiltinMethod::ThinkingTokens, &turn()).unwrap()
    }

    #[test]
    fn r11_report_1_the_report_names_its_session() {
        assert_eq!(good().subject, subject());
        let pass = build_report(
            ReportSubject::Pass(PassId(4)),
            BuiltinMethod::ThinkingTokens,
            &turn(),
        )
        .unwrap();
        assert_eq!(pass.subject, ReportSubject::Pass(PassId(4)));
    }

    #[test]
    fn r11_report_2_the_report_names_its_method_and_unit() {
        for method in BuiltinMethod::IN_ORDER {
            let report = build_report(subject(), method, &turn()).unwrap();
            assert_eq!(report.method, method.as_str());
            assert_eq!(report.unit, "tokens");
        }
    }

    #[test]
    fn r11_report_3_every_step_is_listed_with_number_amount_calls_and_text() {
        let report = good();
        assert_eq!(report.steps.len(), 3);
        assert_eq!(report.steps[0].amount, 600);
        assert_eq!(report.steps[0].text.as_deref(), Some("which file"));
        assert_eq!(
            report.steps[0].calls,
            vec![
                StepCall {
                    reply: 7,
                    call_id: Some("t1".into())
                },
                StepCall {
                    reply: 7,
                    call_id: Some("t2".into())
                },
            ]
        );
        // A step with no thinking is listed, with amount 0 and its call.
        assert_eq!(report.steps[1].amount, 0);
        assert_eq!(report.steps[1].text, None);
        assert_eq!(report.steps[1].calls.len(), 1);
        // A step with no call is listed too.
        assert_eq!(report.steps[2].amount, 1400);
        assert!(report.steps[2].calls.is_empty());
    }

    #[test]
    fn r4_1_steps_are_numbered_from_1_within_the_turn() {
        let report = good();
        let numbers: Vec<u64> = report.steps.iter().map(|s| s.number).collect();
        // The turn began at reply 7 of the transcript; its steps are 1, 2, 3.
        assert_eq!(numbers, [1, 2, 3]);
        // The call still names the reply as the transcript counts it.
        assert_eq!(report.steps[1].calls[0].reply, 8);
    }

    #[test]
    fn r11_report_4_the_total_is_all_thinking_of_the_turn() {
        let report = good();
        // The step that operates on nothing (no call, no text) counts.
        assert_eq!(report.total, 2000);
        let sum: i64 = report.steps.iter().map(|s| s.amount).sum();
        assert_eq!(report.total, sum);
        // An empty turn is a report of nothing.
        let empty = build_report(subject(), BuiltinMethod::ThinkingTokens, &[]).unwrap();
        assert!(empty.steps.is_empty());
        assert_eq!(empty.total, 0);
    }

    #[test]
    fn r11_report_a_built_report_passes_its_own_check() {
        for method in BuiltinMethod::IN_ORDER {
            let report = build_report(subject(), method, &turn()).unwrap();
            let round = RoundMeasure {
                method: method.as_str().to_owned(),
                unit: UNIT_TOKENS.to_owned(),
            };
            assert_eq!(check_report(&report, Some(&round)), Ok(()));
        }
    }

    #[test]
    fn r11_refusal_1_step_numbers_not_1_to_n_in_order_are_refused() {
        let mut swapped = good();
        swapped.steps.swap(0, 1);
        assert_eq!(
            check_report(&swapped, None),
            Err(Refusal::StepNumbers { place: 1, found: 2 })
        );
        let mut from_zero = good();
        for step in &mut from_zero.steps {
            step.number -= 1;
        }
        assert_eq!(
            check_report(&from_zero, None),
            Err(Refusal::StepNumbers { place: 1, found: 0 })
        );
        let mut gap = good();
        gap.steps[2].number = 4;
        assert_eq!(
            check_report(&gap, None),
            Err(Refusal::StepNumbers { place: 3, found: 4 })
        );
        let mut twice = good();
        twice.steps[1].number = 1;
        assert!(matches!(
            check_report(&twice, None),
            Err(Refusal::StepNumbers { place: 2, found: 1 })
        ));
    }

    #[test]
    fn r11_refusal_2_a_negative_amount_is_refused() {
        let mut report = good();
        report.steps[1].amount = -5;
        report.total -= 5;
        assert_eq!(
            check_report(&report, None),
            Err(Refusal::NegativeAmount { step: Some(2) })
        );
    }

    #[test]
    fn r11_refusal_2_an_amount_that_is_not_whole_is_refused() {
        let text = r#"{"session":"s1","method":"m","unit":"u",
            "steps":[{"number":1,"amount":5,"calls":[],"text":null},
                     {"number":2,"amount":2.5,"calls":[],"text":null}],"total":7.5}"#;
        assert_eq!(
            parse_report(text),
            Err(Refusal::NotWhole { place: Some(2) })
        );
        let text = r#"{"session":"s1","method":"m","unit":"u",
            "steps":[{"number":1,"amount":5,"calls":[],"text":null}],"total":5.25}"#;
        assert_eq!(parse_report(text), Err(Refusal::NotWhole { place: None }));
        // A whole number written with a zero fraction is whole.
        let text = r#"{"session":"s1","method":"m","unit":"u",
            "steps":[{"number":1,"amount":5.0,"calls":[],"text":null}],"total":5.0}"#;
        let report = accept_report(text, None).unwrap();
        assert_eq!(report.steps[0].amount, 5);
        assert_eq!(report.total, 5);
        // Too large to be a whole amount at all.
        let text = r#"{"session":"s1","method":"m","unit":"u",
            "steps":[{"number":1,"amount":1e300,"calls":[],"text":null}],"total":5}"#;
        assert_eq!(
            parse_report(text),
            Err(Refusal::NotWhole { place: Some(1) })
        );
    }

    #[test]
    fn r11_refusal_3_amounts_that_do_not_sum_to_the_total_are_refused() {
        let mut report = good();
        report.total = 1999;
        assert_eq!(
            check_report(&report, None),
            Err(Refusal::TotalMismatch {
                sum: Some(2000),
                total: 1999
            })
        );
        // A total with no steps must be 0.
        let mut empty = good();
        empty.steps.clear();
        assert!(matches!(
            check_report(&empty, None),
            Err(Refusal::TotalMismatch { sum: Some(0), .. })
        ));
        // Amounts too large to sum are a mismatch, not a crash.
        let mut huge = good();
        huge.steps[0].amount = i64::MAX;
        huge.steps[2].amount = i64::MAX;
        assert_eq!(
            check_report(&huge, None),
            Err(Refusal::TotalMismatch {
                sum: None,
                total: 2000
            })
        );
    }

    #[test]
    fn r11_refusal_4_a_method_or_unit_that_differs_from_the_rounds_is_refused() {
        let report = good();
        let other_method = RoundMeasure {
            method: "step_tokens".to_owned(),
            unit: "tokens".to_owned(),
        };
        assert_eq!(
            check_report(&report, Some(&other_method)),
            Err(Refusal::MethodDiffers {
                round: "step_tokens".into(),
                found: "thinking_tokens".into()
            })
        );
        let other_unit = RoundMeasure {
            method: "thinking_tokens".to_owned(),
            unit: "seconds".to_owned(),
        };
        assert_eq!(
            check_report(&report, Some(&other_unit)),
            Err(Refusal::UnitDiffers {
                round: "seconds".into(),
                found: "tokens".into()
            })
        );
        // A round with no method yet refuses neither.
        assert_eq!(check_report(&report, None), Ok(()));
    }

    #[test]
    fn r11_report_another_harness_reports_the_same_fields_with_its_own_method_and_unit() {
        let text = r#"{"session":"run-7","method":"gaze_ms","unit":"milliseconds",
            "steps":[{"number":1,"amount":120,"calls":[{"reply":1,"call_id":"a"}],"text":"looked at e4"},
                     {"number":2,"amount":0,"calls":[]}],
            "total":120,"extra":"ignored"}"#;
        let round = RoundMeasure {
            method: "gaze_ms".to_owned(),
            unit: "milliseconds".to_owned(),
        };
        let report = accept_report(text, Some(&round)).unwrap();
        assert_eq!(
            report.subject,
            ReportSubject::Session(SessionId::from("run-7"))
        );
        assert_eq!(report.method, "gaze_ms");
        assert_eq!(report.steps[0].text.as_deref(), Some("looked at e4"));
        assert_eq!(report.steps[1].text, None);
        // The form the program's own types write is read as well, and a
        // pass in place of a session.
        let own = serde_json::to_string(&good()).unwrap();
        assert_eq!(accept_report(&own, None), Ok(good()));
        let pass = r#"{"pass":3,"method":"m","unit":"u","steps":[],"total":0}"#;
        assert_eq!(
            accept_report(pass, None).unwrap().subject,
            ReportSubject::Pass(PassId(3))
        );
    }

    #[test]
    fn r11_refusal_a_text_that_is_not_a_report_is_refused_and_named() {
        for text in [
            "",
            "not json",
            "[]",
            "42",
            r#"{"session":"s"}"#,
            r#"{"session":"s","method":"m","unit":"u","steps":"none","total":0}"#,
            r#"{"session":"s","method":"m","unit":"u","steps":[{"number":"one","amount":1,"calls":[]}],"total":1}"#,
            r#"{"session":"s","method":"m","unit":"u","steps":[{"number":1,"amount":"1","calls":[]}],"total":1}"#,
            r#"{"session":"s","method":"m","unit":"u","steps":[],"total":null}"#,
            r#"{"session":7,"method":"m","unit":"u","steps":[],"total":0}"#,
        ] {
            assert!(
                matches!(parse_report(text), Err(Refusal::Malformed(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn r30_1_a_refused_report_carries_the_code_refused_report() {
        let error = Refusal::NegativeAmount { step: Some(2) }.into_error();
        assert_eq!(error.code(), Some(ErrorCode::RefusedReport));
        match error {
            MemError::Refused { message, .. } => assert!(message.contains("step 2")),
            other => panic!("not a refusal: {other:?}"),
        }
    }

    #[test]
    fn r11_report_amounts_too_large_to_sum_give_an_error_and_no_report() {
        let big = |number| ModelReply {
            number,
            id: format!("r{number}"),
            thinking_tokens: Some(u64::MAX),
            ..ModelReply::default()
        };
        assert_eq!(
            build_report(subject(), BuiltinMethod::ThinkingTokens, &[big(1)]),
            Err(ReportError::TooLarge)
        );
        let half = |number| ModelReply {
            number,
            id: format!("r{number}"),
            thinking_tokens: Some(i64::MAX as u64),
            ..ModelReply::default()
        };
        assert_eq!(
            build_report(
                subject(),
                BuiltinMethod::ThinkingTokens,
                &[half(1), half(2)]
            ),
            Err(ReportError::TooLarge)
        );
    }
}
