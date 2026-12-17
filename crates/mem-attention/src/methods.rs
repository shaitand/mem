// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The three built-in methods (SPEC.md section 11, "Methods").
//!
//! | Method | The amount of a step | Its measured text |
//! |---|---|---|
//! | `thinking_tokens` | The reply's thinking-token figure as the harness records it | The reply's thinking text, where the transcript has it |
//! | `thinking_text` | The number of tokens in the reply's thinking text, by the program's own fixed tokeniser | The thinking text |
//! | `step_tokens` | The tokens the model generated in the step outside the text of its memory commands and actions. A step that is only a command or an action has amount 0 | That same generated text |
//!
//! An amount is a whole number, 0 or more. Under `thinking_tokens` it is
//! the figure of the reply's usage and nothing else. Under the two
//! methods that count text it is never more than the most tokens the
//! reply's usage states, where it states any: a reply cannot hold more
//! thought than it holds tokens, whatever the program's tokeniser makes
//! of its text. So no amount is ever more than the reply's usage states.
//!
//! `auto` is "the first of the three, in that order, that the first
//! measured turn of the round can supply". A turn is measured when its
//! total is above 0, so a method supplies a turn when it gives the turn a
//! total above 0. A round uses one method: once the round has one, every
//! later turn of the round is measured by it, and a turn it gives nothing
//! for is unmeasured.

use crate::tokeniser::count_tokens;
use crate::transcript::ModelReply;
use mem_types::{AttentionSetting, BuiltinMethod};

/// What a method gives for one step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    /// The amount of the step: a whole number, 0 or more.
    pub amount: u64,
    /// The step's measured text, where there is one.
    pub text: Option<String>,
}

/// The amount and the measured text of one reply under a method
/// (section 11, the table of methods).
pub fn measure(method: BuiltinMethod, reply: &ModelReply) -> Measure {
    let (amount, text) = match method {
        BuiltinMethod::ThinkingTokens => {
            (reply.thinking_tokens.unwrap_or(0), reply.thinking_text())
        }
        BuiltinMethod::ThinkingText => {
            let text = reply.thinking_text();
            (text.as_deref().map_or(0, count_tokens), text)
        }
        BuiltinMethod::StepTokens => {
            let text = reply.generated_text();
            (text.as_deref().map_or(0, count_tokens), text)
        }
    };
    // A count of text is never more than the most tokens the reply's
    // usage states. The thinking figure is itself what the usage states.
    // A thinking figure alone says nothing of the text outside thinking,
    // so it does not bound a count of that text.
    let bound = match method {
        BuiltinMethod::ThinkingTokens => None,
        BuiltinMethod::ThinkingText => reply.stated_tokens(),
        BuiltinMethod::StepTokens => reply.output_tokens.and(reply.stated_tokens()),
    };
    let amount = bound.map_or(amount, |bound| amount.min(bound));
    Measure { amount, text }
}

/// All thinking of these replies under a method: the sum of their
/// amounts.
pub fn total(method: BuiltinMethod, replies: &[ModelReply]) -> u64 {
    replies.iter().fold(0u64, |sum, reply| {
        sum.saturating_add(measure(method, reply).amount)
    })
}

/// Whether the transcript holds what a method reads for these replies:
/// a thinking-token figure, thinking text, or generated text.
pub fn has_data(method: BuiltinMethod, replies: &[ModelReply]) -> bool {
    replies.iter().any(|reply| match method {
        BuiltinMethod::ThinkingTokens => reply.thinking_tokens.is_some(),
        BuiltinMethod::ThinkingText => reply.thinking_text().is_some(),
        BuiltinMethod::StepTokens => reply.generated_text().is_some(),
    })
}

/// Whether a method can supply a turn: whether the turn is measured by
/// it, with a total above 0.
pub fn supplies(method: BuiltinMethod, replies: &[ModelReply]) -> bool {
    total(method, replies) > 0
}

/// What `auto` gives for a turn that is the first of its round to be
/// measured: the first of the three, in their order, that supplies it.
/// `None` when none does: the turn is not measured, so far.
pub fn auto_method(replies: &[ModelReply]) -> Option<BuiltinMethod> {
    BuiltinMethod::IN_ORDER
        .into_iter()
        .find(|method| supplies(*method, replies))
}

/// The method the configuration names, or `None` for `auto`
/// (section 30.4, `attention_method`).
pub fn named_method(setting: AttentionSetting) -> Option<BuiltinMethod> {
    match setting {
        AttentionSetting::Auto => None,
        AttentionSetting::ThinkingTokens => Some(BuiltinMethod::ThinkingTokens),
        AttentionSetting::ThinkingText => Some(BuiltinMethod::ThinkingText),
        AttentionSetting::StepTokens => Some(BuiltinMethod::StepTokens),
    }
}

/// The method a turn is measured by.
///
/// - The round already has a method: that one. A round uses one method.
/// - Otherwise the method the configuration names.
/// - Otherwise, under `auto`, the first of the three that supplies the
///   turn; `None` when none does yet.
pub fn choose(
    setting: AttentionSetting,
    round_method: Option<BuiltinMethod>,
    replies: &[ModelReply],
) -> Option<BuiltinMethod> {
    round_method
        .or_else(|| named_method(setting))
        .or_else(|| auto_method(replies))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::CallKind;
    use crate::transcript::{Call, Part};

    fn call(tool: &str) -> Part {
        Part::Call(Call {
            id: Some(format!("call-{tool}")),
            tool: tool.to_owned(),
            kind: CallKind::Action,
        })
    }

    fn reply(thinking: Option<u64>, output: Option<u64>, parts: Vec<Part>) -> ModelReply {
        ModelReply {
            number: 1,
            id: "r1".to_owned(),
            thinking_tokens: thinking,
            output_tokens: output,
            parts,
            ..ModelReply::default()
        }
    }

    #[test]
    fn r11_methods_1_thinking_tokens_is_the_figure_the_harness_recorded() {
        let with_text = reply(
            Some(640),
            Some(900),
            vec![Part::Thinking("weigh the two plans".into()), call("Read")],
        );
        let m = measure(BuiltinMethod::ThinkingTokens, &with_text);
        // The figure, not a count of the text.
        assert_eq!(m.amount, 640);
        assert_eq!(m.text.as_deref(), Some("weigh the two plans"));

        // A thinking block with only a signature: the figure stands and
        // there is no measured text.
        let signed = reply(Some(2308), Some(3204), vec![Part::Thinking(String::new())]);
        let m = measure(BuiltinMethod::ThinkingTokens, &signed);
        assert_eq!(m.amount, 2308);
        assert_eq!(m.text, None);

        // No figure recorded: nothing, whatever the text.
        let no_figure = reply(None, Some(50), vec![Part::Thinking("some thought".into())]);
        assert_eq!(measure(BuiltinMethod::ThinkingTokens, &no_figure).amount, 0);
    }

    #[test]
    fn r11_methods_2_thinking_text_counts_the_thinking_text_with_the_fixed_tokeniser() {
        let r = reply(
            Some(9999),
            None,
            vec![
                Part::Thinking("The quick brown fox.".into()),
                Part::Text("An answer of many more words than the thought had.".into()),
                call("Read"),
            ],
        );
        let m = measure(BuiltinMethod::ThinkingText, &r);
        // Five tokens by the tokeniser; the figure and the other text are
        // not read.
        assert_eq!(m.amount, 5);
        assert_eq!(m.text.as_deref(), Some("The quick brown fox."));

        // Two thinking blocks are one text.
        let two = reply(
            None,
            None,
            vec![
                Part::Thinking("first".into()),
                call("Read"),
                Part::Thinking("second".into()),
            ],
        );
        let m = measure(BuiltinMethod::ThinkingText, &two);
        assert_eq!(m.text.as_deref(), Some("first\nsecond"));
        assert_eq!(m.amount, count_tokens("first\nsecond"));

        // No thinking text: amount 0 and no text.
        let none = reply(Some(77), None, vec![Part::Thinking(String::new())]);
        assert_eq!(
            measure(BuiltinMethod::ThinkingText, &none),
            Measure::default()
        );
    }

    #[test]
    fn r11_methods_3_step_tokens_counts_what_was_generated_outside_commands_and_actions() {
        let r = reply(
            None,
            None,
            vec![Part::Text("The quick brown fox.".into()), call("Bash")],
        );
        let m = measure(BuiltinMethod::StepTokens, &r);
        assert_eq!(m.amount, 5);
        assert_eq!(m.text.as_deref(), Some("The quick brown fox."));
    }

    #[test]
    fn r11_methods_3_a_step_that_is_only_a_command_or_an_action_has_amount_0() {
        let only_action = reply(None, Some(321), vec![call("Bash")]);
        assert_eq!(
            measure(BuiltinMethod::StepTokens, &only_action),
            Measure::default()
        );
        let only_command = reply(
            None,
            Some(40),
            vec![Part::Call(Call {
                id: Some("c1".into()),
                tool: "mcp__mem__mem_look".into(),
                kind: CallKind::Command(Some(mem_types::Operation::Look)),
            })],
        );
        assert_eq!(
            measure(BuiltinMethod::StepTokens, &only_command),
            Measure::default()
        );
    }

    #[test]
    fn r11_methods_an_amount_never_exceeds_what_the_replys_usage_states() {
        // A hundred tokens of text by the program's tokeniser, in a reply
        // whose usage says it holds thirty.
        let long = "word ".repeat(100);
        let r = reply(Some(20), Some(30), vec![Part::Thinking(long.clone())]);
        assert_eq!(measure(BuiltinMethod::ThinkingTokens, &r).amount, 20);
        assert_eq!(measure(BuiltinMethod::ThinkingText, &r).amount, 30);
        assert_eq!(measure(BuiltinMethod::StepTokens, &r).amount, 30);
        // A usage that states nothing bounds nothing.
        let r = reply(None, None, vec![Part::Thinking(long.clone())]);
        assert_eq!(measure(BuiltinMethod::ThinkingText, &r).amount, 100);
        assert_eq!(measure(BuiltinMethod::StepTokens, &r).amount, 100);
        // Only a thinking figure stated: that is the most the reply
        // holds, as far as the usage says.
        let r = reply(Some(40), None, vec![Part::Thinking(long)]);
        assert_eq!(measure(BuiltinMethod::ThinkingText, &r).amount, 40);
    }

    #[test]
    fn r11_methods_1_the_thinking_figure_stands_when_the_output_figure_is_0() {
        // As the harness writes a reply carried over from another
        // session: output 0, thinking 812. The figure is the amount.
        let r = reply(Some(812), Some(0), vec![Part::Thinking(String::new())]);
        assert_eq!(measure(BuiltinMethod::ThinkingTokens, &r).amount, 812);
        assert_eq!(r.stated_tokens(), Some(812));
    }

    #[test]
    fn r11_auto_takes_the_first_of_the_three_in_order_that_supplies_the_turn() {
        // A figure above 0: thinking_tokens, though the others could too.
        let all = [reply(
            Some(10),
            None,
            vec![
                Part::Thinking("a thought".into()),
                Part::Text("a word".into()),
            ],
        )];
        assert_eq!(auto_method(&all), Some(BuiltinMethod::ThinkingTokens));

        // No figure but thinking text: thinking_text.
        let text = [reply(
            None,
            None,
            vec![
                Part::Thinking("a thought".into()),
                Part::Text("a word".into()),
            ],
        )];
        assert_eq!(auto_method(&text), Some(BuiltinMethod::ThinkingText));

        // No thinking at all: step_tokens.
        let plain = [reply(None, None, vec![Part::Text("a word".into())])];
        assert_eq!(auto_method(&plain), Some(BuiltinMethod::StepTokens));

        // A recorded figure of 0 does not measure the turn, so the next
        // method that does is taken.
        let zero = [reply(Some(0), None, vec![Part::Text("a word".into())])];
        assert!(has_data(BuiltinMethod::ThinkingTokens, &zero));
        assert!(!supplies(BuiltinMethod::ThinkingTokens, &zero));
        assert_eq!(auto_method(&zero), Some(BuiltinMethod::StepTokens));

        // Nothing generated but calls: no method supplies the turn.
        let bare = [reply(Some(0), Some(12), vec![call("Bash")])];
        assert_eq!(auto_method(&bare), None);
        assert_eq!(auto_method(&[]), None);
    }

    #[test]
    fn r11_auto_a_round_uses_one_method() {
        let replies = [reply(
            Some(10),
            None,
            vec![
                Part::Thinking("a thought".into()),
                Part::Text("a word".into()),
            ],
        )];
        // Auto alone would take thinking_tokens; the round's method wins.
        assert_eq!(
            choose(
                AttentionSetting::Auto,
                Some(BuiltinMethod::StepTokens),
                &replies
            ),
            Some(BuiltinMethod::StepTokens)
        );
        // It wins over a named method as well: the round began under it.
        assert_eq!(
            choose(
                AttentionSetting::ThinkingText,
                Some(BuiltinMethod::StepTokens),
                &replies
            ),
            Some(BuiltinMethod::StepTokens)
        );
        assert_eq!(
            choose(AttentionSetting::Auto, None, &replies),
            Some(BuiltinMethod::ThinkingTokens)
        );
    }

    #[test]
    fn r11_auto_the_configuration_can_name_the_method() {
        let replies = [reply(Some(10), None, vec![Part::Text("a word".into())])];
        assert_eq!(
            choose(AttentionSetting::ThinkingText, None, &replies),
            Some(BuiltinMethod::ThinkingText)
        );
        assert_eq!(
            choose(AttentionSetting::StepTokens, None, &replies),
            Some(BuiltinMethod::StepTokens)
        );
        assert_eq!(named_method(AttentionSetting::Auto), None);
        assert_eq!(
            named_method(AttentionSetting::ThinkingTokens),
            Some(BuiltinMethod::ThinkingTokens)
        );
    }

    #[test]
    fn r11_auto_a_turn_the_method_cannot_measure_is_unmeasured() {
        // The round runs on thinking_text; this turn has no thinking
        // text. Its total is 0: unmeasured, whatever else it holds.
        let replies = [reply(
            Some(400),
            None,
            vec![Part::Text("many words here".into())],
        )];
        let method = choose(
            AttentionSetting::Auto,
            Some(BuiltinMethod::ThinkingText),
            &replies,
        );
        assert_eq!(method, Some(BuiltinMethod::ThinkingText));
        assert_eq!(total(BuiltinMethod::ThinkingText, &replies), 0);
    }
}
