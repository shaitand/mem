// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! An element as stored (SPEC.md sections 5.2, 12, 18 and 19).
//!
//! An element is kept as two rows. [`ElementVersion`] is one version of its
//! text: `revise` makes a new one and the old one is kept. [`ElementNode`]
//! is everything that belongs to the node and passes from version to version
//! unchanged: the state, the lease, the counters and the round marks. The
//! relationship vector is a third thing, keyed by the node
//! ([`crate::node::WeightEntry`]); `prune_weight` and strength are entries of
//! it and are not repeated here. The meaning vector is stored beside the
//! node (`Txn::element_vector`).

use crate::ids::{ElementId, NodeId, RoundNo, ScopeId, TurnNo};
use crate::reference::{ChunkIdentity, ContentHash};
use serde::{Deserialize, Serialize};

/// The kind of an element (section 5.2). Every rule that names procedures
/// applies to cautions too.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    /// A detail that is true.
    #[default]
    Fact,
    /// A detail that is owed.
    Commitment,
    /// A way of doing something.
    Procedure,
    /// Something to avoid.
    Caution,
}

impl ElementKind {
    /// Whether the rules for procedures apply: a procedure or a caution.
    pub fn is_procedure_like(self) -> bool {
        matches!(self, ElementKind::Procedure | ElementKind::Caution)
    }

    /// The word used in commands, frames and the export.
    pub fn as_str(self) -> &'static str {
        match self {
            ElementKind::Fact => "fact",
            ElementKind::Commitment => "commitment",
            ElementKind::Procedure => "procedure",
            ElementKind::Caution => "caution",
        }
    }
}

/// The state of an element (section 5.2). The first three are live.
///
/// Apart from `Superseded` the state belongs to the node, so
/// [`ElementNode::state`] never holds `Superseded`; a version is superseded
/// when [`ElementVersion::superseded`] is set.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementState {
    /// Live and offered during work.
    #[default]
    Active,
    /// Live, held back until its lease ends (sections 12 and 13).
    Leased,
    /// Live, kept as a standing concern by an idle review (section 17).
    Standing,
    /// A commitment that was resolved.
    Resolved,
    /// A version replaced by a later one (section 19).
    Superseded,
    /// Pruned by stage D; kept as a trace until it expires (section 16).
    Pruned,
}

impl ElementState {
    /// Whether the element is live: `active`, `leased` or `standing`.
    pub fn is_live(self) -> bool {
        matches!(
            self,
            ElementState::Active | ElementState::Leased | ElementState::Standing
        )
    }

    /// The word used in frames and the export.
    pub fn as_str(self) -> &'static str {
        match self {
            ElementState::Active => "active",
            ElementState::Leased => "leased",
            ElementState::Standing => "standing",
            ElementState::Resolved => "resolved",
            ElementState::Superseded => "superseded",
            ElementState::Pruned => "pruned",
        }
    }
}

/// What stage D has deleted from an element and a revision has not since
/// given back (sections 5.2, 16 and 19).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementForm {
    /// Nothing is deleted.
    #[default]
    Full,
    /// `body` is deleted.
    Gist,
    /// `when`, `do`, `why` and `check` are deleted too.
    Stub,
}

/// What a `check` is expected to find (section 5.2).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Expect {
    /// The observation is expected to be made.
    #[default]
    Seen,
    /// The observation is expected not to be made.
    NotSeen,
}

/// One observation that tells whether `do` was carried out (section 12).
/// It is observed and recorded; no rule reads the result.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "check")]
pub enum Check {
    /// An action in the window has this tool name.
    ToolCalled {
        /// The tool's name.
        name: String,
    },
    /// An action in the window has a path that matches this glob.
    PathTouched {
        /// The glob, in the normal form of section 5.4.
        glob: String,
    },
    /// The full argument text of an action of a command tool matches.
    CommandRan {
        /// A linear-time regex of at most `REGEX_MAX` characters.
        regex: String,
    },
    /// A file touched in the turn that matches the glob holds a match of the
    /// regex. Tested by the client that closes the turn.
    FileContains {
        /// The glob for the files.
        glob: String,
        /// The regex looked for in them.
        regex: String,
    },
}

impl Check {
    /// The forms a check is written in, for a description or a refusal.
    pub const FORMS: &'static str = "{check: tool_called, name}, {check: path_touched, glob}, \
        {check: command_ran, regex}, {check: file_contains, glob, regex}";
}

/// An element's `check` with its `expect` (section 5.2).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CheckSpec {
    /// The observation.
    #[serde(flatten)]
    pub check: Check,
    /// Whether it is expected to be seen.
    pub expect: Expect,
}

/// What an element was derived from (`sources[]`, sections 5.2 and 18).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum Source {
    /// Another element, by its node.
    Element {
        /// The node of the source element.
        node: NodeId,
    },
    /// A reference chunk, by its identity, with the hash of its text when
    /// this element was written or revised.
    Chunk {
        /// Path, heading path and number under that heading path.
        identity: ChunkIdentity,
        /// The hash of the chunk's text at that time.
        text_hash: ContentHash,
    },
    /// A chunk whose text changed or went and could not be followed: the
    /// source stays as the document's path alone, and the element is listed
    /// marked `source changed` (section 18, rule 6).
    Document {
        /// The document's path.
        path: String,
    },
    /// A turn the element was written from in a review of it (section
    /// 32.2).
    Turn {
        /// The turn's number.
        turn: TurnNo,
    },
}

/// One version of an element's text (section 5.2, the fields that are
/// "given"). A revision makes a new row with the same `node`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementVersion {
    /// This version.
    pub id: ElementId,
    /// The element across versions.
    pub node: NodeId,
    /// The kind. A revision cannot change it.
    pub kind: ElementKind,
    /// The one line that is offered: at most `GIST_MAX` characters, no line
    /// break.
    pub gist: String,
    /// Loaded on request; at most `BODY_MAX`. Empty once stage D has deleted
    /// it.
    pub body: Option<String>,
    /// The element's own triggers, as trigger nodes; at most `TRIGGERS_MAX`.
    pub triggers: Vec<NodeId>,
    /// The situation it applies in (procedure, caution).
    pub when: Option<String>,
    /// The action (procedure, caution).
    #[serde(rename = "do")]
    pub do_: Option<String>,
    /// The outcome it serves: one line of at most `WHY_MAX` characters
    /// (procedure, caution).
    pub why: Option<String>,
    /// The optional observation of whether `do` was carried out.
    pub check: Option<CheckSpec>,
    /// What the element was derived from.
    pub sources: Vec<Source>,
    /// The version this one supersedes. For the record; no rule reads it.
    pub prev: Option<ElementId>,
    /// Set when a later version has replaced this one.
    pub superseded: bool,
}

/// `last_attended` and `recent_from` as they stood when the first attention
/// of a window was counted (`before_window`, sections 5.2, 13 and 15).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeforeWindow {
    /// `last_attended` at that moment; it may have been empty.
    pub last_attended: Option<RoundNo>,
    /// `recent_from` at that moment.
    pub recent_from: RoundNo,
    /// Whether `recent_from` was empty at that moment (section 31.4).
    #[serde(default, skip_serializing_if = "crate::records::is_false")]
    pub unseen: bool,
}

/// Everything of an element that belongs to the node (section 5.2, the
/// fields that are not "given"). It passes to a new version unchanged,
/// except as section 19 says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ElementNode {
    /// The element across versions.
    pub node: NodeId,
    /// The kind, the same in every version.
    pub kind: ElementKind,
    /// The current version. An id of an older version given in a command is
    /// taken as this one.
    pub current: ElementId,
    /// The state of the node. Never `Superseded`.
    pub state: ElementState,
    /// What stage D has deleted and a revision has not given back.
    pub form: ElementForm,
    /// `prune_weight` when the element was last settled (section 15).
    pub settle_base: f64,
    /// Set by the first attention counted since the last fade call on the
    /// element, or since it was written.
    pub before_window: Option<BeforeWindow>,
    /// Rounds rated better in which the element counted (section 14, step 6).
    pub v_for: u64,
    /// Rounds rated worse in which the element counted.
    pub v_against: u64,
    /// Whether the element is marked for stage B of the next idle pass
    /// (section 14, step 6).
    pub marked: bool,
    /// 0, 1 or 2 (procedure, caution; section 14, step 7).
    pub salience: u8,
    /// Called occasions since salience last changed.
    pub sal_n: u64,
    /// Miss (`true`) or not for the last `SAL_WIN` called occasions, oldest
    /// first.
    pub sal_seen: Vec<bool>,
    /// The round at whose start a lease ends.
    pub lease_until: Option<RoundNo>,
    /// The trigger whose firing ends a lease, if one was given.
    pub lease_trigger: Option<NodeId>,
    /// Set only by cooling off: the largest strength of call that led to it
    /// (section 13).
    pub lease_c: Option<f64>,
    /// Consecutive called occasions that were not attended.
    pub unanswered: u64,
    /// The sum of their call strengths.
    pub unanswered_c: f64,
    /// The largest of their call strengths.
    pub unanswered_top: f64,
    /// How many of them were misses.
    pub miss_run: u64,
    /// Set when a `called` occasion ends with no response and was not
    /// attended.
    pub insistent: bool,
    /// Set by cooling off; read by the idle pass.
    pub flagged: bool,
    /// The mean call strength of the occasions that led to the flag.
    pub flag_strength: f64,
    /// How many times the element has cooled off.
    pub cooled_n: u64,
    /// How many answers of `not_applicable` it has been given one after
    /// the other, with no other answer between (section 12).
    #[serde(default, skip_serializing_if = "crate::records::is_no_count")]
    pub na_run: u64,
    /// Set when such a run was shown to the model to look back at, for
    /// how often or how the element was answered (section 14.1). While it
    /// is set, an answer of `not_applicable` given to it together with
    /// others gives it no rest (section 12).
    #[serde(default, skip_serializing_if = "crate::records::is_false")]
    pub na_warned: bool,
    /// What `na_run` stood at when the element was last faded (section
    /// 15): a fade does not end the run, and the run is doubted again only
    /// once it has grown past this. Empty where the run has not been
    /// faded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub na_faded: Option<u64>,
    /// The situations it is tied to by an example the model gave of when
    /// it would apply, and has not yet met (section 14.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supposed: Vec<NodeId>,
    /// The last non-empty note given with a response.
    pub last_note: Option<String>,
    /// The round of creation. It stands in where `last_attended` or
    /// `last_reviewed` is empty.
    pub created: RoundNo,
    /// The round of the last attended occasion.
    pub last_attended: Option<RoundNo>,
    /// The round of the last idle review.
    pub last_reviewed: Option<RoundNo>,
    /// The round of creation, or of the last attended occasion whose showing
    /// kind was not `recent`.
    pub recent_from: RoundNo,
    /// The turn of the last showing of any kind.
    pub last_shown: Option<TurnNo>,
    /// The round of the last showing as a slow return or as `recent`.
    pub last_slow: Option<RoundNo>,
    /// The round in which a commitment's time trigger last fired.
    pub time_fired: Option<RoundNo>,
    /// `prune_weight` when stage D last ran (section 16).
    pub checked_weight: f64,
    /// The round in which stage D made the element `pruned`. Emptied by a
    /// regret.
    pub pruned_at: Option<RoundNo>,
    /// The scope the element lives in (section 31.3). It belongs to the
    /// node, not to a version.
    #[serde(default, skip_serializing_if = "ScopeId::is_root")]
    pub scope: ScopeId,
    /// The element of a wider scope this one stands in for (section 31.3,
    /// "Shadowing").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<NodeId>,
    /// The element this one was merged into (section 32.4). An id of this
    /// one given in a later command is taken as that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<NodeId>,
    /// Set only in a row put together for a view that has no record of the
    /// element (section 31.4): `recent_from` is then empty, and the element
    /// is not recent there.
    #[serde(default, skip_serializing_if = "crate::records::is_false")]
    pub unseen: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r5_2_15_the_first_three_states_are_live_and_no_other() {
        let live = [
            ElementState::Active,
            ElementState::Leased,
            ElementState::Standing,
        ];
        let not_live = [
            ElementState::Resolved,
            ElementState::Superseded,
            ElementState::Pruned,
        ];
        assert!(live.iter().all(|s| s.is_live()));
        assert!(not_live.iter().all(|s| !s.is_live()));
    }

    #[test]
    fn r5_2_2_every_rule_for_procedures_applies_to_cautions() {
        assert!(ElementKind::Procedure.is_procedure_like());
        assert!(ElementKind::Caution.is_procedure_like());
        assert!(!ElementKind::Fact.is_procedure_like());
        assert!(!ElementKind::Commitment.is_procedure_like());
    }

    #[test]
    fn r5_2_new_node_row_starts_as_the_table_says() {
        let n = ElementNode::default();
        assert_eq!(n.state, ElementState::Active);
        assert_eq!(n.form, ElementForm::Full);
        assert_eq!((n.v_for, n.v_against, n.salience, n.sal_n), (0, 0, 0, 0));
        assert!(n.sal_seen.is_empty());
        assert_eq!((n.unanswered, n.miss_run, n.cooled_n), (0, 0, 0));
        assert_eq!(
            (n.unanswered_c, n.unanswered_top, n.flag_strength),
            (0.0, 0.0, 0.0)
        );
        assert!(!n.insistent && !n.flagged && !n.marked);
        assert!(n.before_window.is_none() && n.last_note.is_none());
        assert!(n.lease_until.is_none() && n.lease_trigger.is_none() && n.lease_c.is_none());
        assert!(n.last_attended.is_none() && n.last_reviewed.is_none());
        assert!(n.last_shown.is_none() && n.last_slow.is_none());
        assert!(n.time_fired.is_none() && n.pruned_at.is_none());
    }

    #[test]
    fn words_of_kind_and_state_are_the_specification_words() {
        assert_eq!(
            serde_json::to_string(&ElementKind::Caution).unwrap(),
            "\"caution\""
        );
        assert_eq!(ElementKind::Caution.as_str(), "caution");
        assert_eq!(
            serde_json::to_string(&ElementState::Superseded).unwrap(),
            "\"superseded\""
        );
        assert_eq!(
            serde_json::to_string(&Expect::NotSeen).unwrap(),
            "\"not_seen\""
        );
        let check = CheckSpec {
            check: Check::ToolCalled {
                name: "Bash".into(),
            },
            expect: Expect::Seen,
        };
        let json = serde_json::to_string(&check).unwrap();
        assert_eq!(
            json,
            r#"{"check":"tool_called","name":"Bash","expect":"seen"}"#
        );
        assert_eq!(serde_json::from_str::<CheckSpec>(&json).unwrap(), check);
    }

    #[test]
    fn r12_every_form_a_check_is_said_to_take_is_read() {
        // `Check::FORMS` is what the model is told; each form in it, given
        // a value for every field it names, is a check.
        let forms: Vec<&str> = Check::FORMS
            .split('}')
            .map(|form| form.trim_start_matches([',', ' ', '{']))
            .filter(|form| !form.is_empty())
            .collect();
        assert_eq!(forms.len(), 4, "{forms:?}");
        for form in forms {
            let mut fields = form.split(", ");
            let name = fields
                .next()
                .and_then(|first| first.strip_prefix("check: "))
                .expect("the form opens with its name");
            let mut given = serde_json::Map::new();
            given.insert("check".into(), name.into());
            for field in fields {
                given.insert(field.into(), "x".into());
            }
            let read = serde_json::from_value::<Check>(given.into());
            assert!(read.is_ok(), "{form}: {read:?}");
        }
    }

    #[test]
    fn a_version_keeps_the_field_name_do() {
        let v = ElementVersion {
            do_: Some("run the tests".into()),
            ..ElementVersion::default()
        };
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains(r#""do":"run the tests""#), "{json}");
        assert_eq!(serde_json::from_str::<ElementVersion>(&json).unwrap(), v);
    }
}
