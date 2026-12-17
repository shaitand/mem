// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Nodes, relationship vectors, triggers and situations as stored
//! (SPEC.md sections 5.1, 5.3, 5.4, 5.5 and 7.3).

use crate::ids::{NodeId, RoundNo};
use crate::meaning::MeaningVector;
use crate::num::Weight;
use serde::{Deserialize, Serialize};

/// What a node is (section 5.1).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// An element, across all its versions.
    #[default]
    Element,
    /// A trigger.
    Trigger,
    /// A situation.
    Situation,
    /// The pruning node.
    Pruning,
}

/// One node present in a context, with its presence from 0 to 1
/// (section 7.3). A context is a list of these in order of node id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextEntry {
    /// The node present.
    pub node: NodeId,
    /// What the node is: a trigger that fired, an element in hand, or a
    /// situation present.
    pub kind: NodeKind,
    /// Its presence: 1 for a trigger or an element in hand; for a situation
    /// its largest nearness to the context vector so far in the turn.
    pub presence: f64,
}

/// A moving average of what attention added to one entry (section 15).
/// `avg * n` is what the fade tool takes back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MovingAverage {
    /// The average of the values entered.
    pub avg: f64,
    /// How many values it holds, at most `X`.
    pub n: u64,
    /// Set once a value has been entered after `n` reached `X`: older
    /// movements are then leaving the window.
    pub passed: bool,
}

/// One entry of an element's relationship vector (section 5.3): the weight
/// from `owner` toward `target`, with the moving average of what attention
/// added to it.
///
/// - `target == PRUNING_NODE`: the weight is `prune_weight` and the average
///   is `away` (it holds falls, not gains). This weight may be below 0.
/// - `target == owner`: the weight is the strength and the average is `gain`.
/// - Otherwise the target is a trigger, a situation or another element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WeightEntry {
    /// The element whose row this entry is in.
    pub owner: NodeId,
    /// The node the weight points at.
    pub target: NodeId,
    /// The weight, in turns' worth of thought.
    pub weight: Weight,
    /// The moving average of this entry.
    pub average: MovingAverage,
}

/// The four types of trigger (section 5.4).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TriggerType {
    /// A word or phrase in the turn's input text.
    #[default]
    Keyword,
    /// A path written in the input text or carried by an action.
    Path,
    /// The name of an action.
    Tool,
    /// A round number. Commitments only.
    Time,
}

/// A trigger's type and pattern: its identity (section 5.4). Elements that
/// declare the same trigger share one node.
///
/// Patterns are held in normal form: a keyword in lower case, a path as
/// section 5.4 "Paths" says. Putting them in that form is the engine's work.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "pattern")]
pub enum TriggerSpec {
    /// A word or phrase, matched as whole words without regard to case.
    Keyword(String),
    /// A glob (`*`, `**`, `?`) or a path, matched against paths.
    Path(String),
    /// A literal path, compared for equality: the trigger made from a
    /// document's path (sections 5.4 and 18). It is of type `Path`; it is a
    /// separate identity so that a path holding `*` or `?` is not read as a
    /// glob.
    DocumentPath(String),
    /// A tool name.
    Tool(String),
    /// The round at which a commitment's time has come.
    Time(RoundNo),
}

impl TriggerSpec {
    /// The type of the trigger (section 5.4).
    pub fn trigger_type(&self) -> TriggerType {
        match self {
            TriggerSpec::Keyword(_) => TriggerType::Keyword,
            TriggerSpec::Path(_) | TriggerSpec::DocumentPath(_) => TriggerType::Path,
            TriggerSpec::Tool(_) => TriggerType::Tool,
            TriggerSpec::Time(_) => TriggerType::Time,
        }
    }
}

impl Default for TriggerSpec {
    fn default() -> Self {
        TriggerSpec::Keyword(String::new())
    }
}

/// A stored trigger node (section 5.4). It carries no weight of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerRow {
    /// The trigger's node.
    pub node: NodeId,
    /// Its type and pattern.
    pub spec: TriggerSpec,
}

/// A stored situation (section 5.5): a landmark for a kind of circumstance.
/// It is never moved, merged or deleted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SituationRow {
    /// The situation's node.
    pub id: NodeId,
    /// The input-text part of the context text it was made from (section 7.1).
    pub input_text: String,
    /// The action-text part of the context text it was made from.
    pub action_text: String,
    /// Its meaning vector with the id of the component that made it
    /// (`vector`, `vector_by`). Changed only by a change of component.
    pub vector: Option<MeaningVector>,
    /// The round it was created in.
    pub created: RoundNo,
    /// The round it was last in the final context of a turn with a measured
    /// occasion (section 13, step 8).
    pub last_attended: RoundNo,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r5_4_1_a_trigger_is_identified_by_type_and_pattern() {
        let a = TriggerSpec::Keyword("publish".into());
        let b = TriggerSpec::Keyword("publish".into());
        let c = TriggerSpec::Tool("publish".into());
        assert_eq!(a, b);
        assert_ne!(
            a, c,
            "the same pattern under another type is another trigger"
        );
        assert_eq!(a.trigger_type(), TriggerType::Keyword);
        assert_eq!(c.trigger_type(), TriggerType::Tool);
        assert_eq!(
            TriggerSpec::Time(RoundNo(4)).trigger_type(),
            TriggerType::Time
        );
    }

    #[test]
    fn r5_4_paths_5_a_document_path_is_a_path_trigger_and_never_a_glob_identity() {
        let glob = TriggerSpec::Path("notes/a*.md".into());
        let literal = TriggerSpec::DocumentPath("notes/a*.md".into());
        assert_ne!(glob, literal);
        assert_eq!(glob.trigger_type(), TriggerType::Path);
        assert_eq!(literal.trigger_type(), TriggerType::Path);
    }

    #[test]
    fn trigger_spec_is_written_as_type_and_pattern() {
        let json = serde_json::to_string(&TriggerSpec::Keyword("publish".into())).unwrap();
        assert_eq!(json, r#"{"type":"keyword","pattern":"publish"}"#);
        let back: TriggerSpec = serde_json::from_str(r#"{"type":"time","pattern":12}"#).unwrap();
        assert_eq!(back, TriggerSpec::Time(RoundNo(12)));
    }
}
