// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Scopes as stored (SPEC.md section 31).
//!
//! A scope is a place in which a thing applies. The store keeps, besides
//! the scopes themselves, three kinds of row keyed by a scope:
//!
//! - [`LayerEntry`]: one entry of an element's relationship vector as one
//!   scope holds it. A session reads the sum over the scopes it loads.
//! - [`RecordRow`]: what one scope keeps for one element besides its
//!   entries: the fields that belong to the view seated in that scope, and
//!   that seat's accounts of what it put into each scope.
//! - [`ViewWide`]: what a typical act of attention is, and how the rater
//!   usually rates, for the view seated in a scope.
//!
//! The root scope has no rows of these kinds. Its entries are the
//! relationship vectors of section 5.3 as they have always been stored, its
//! record of an element is the element's node row, and its view-wide values
//! are in the store-wide row. A store in which no other scope is made
//! therefore holds exactly what it held before scopes (section 31.12,
//! rule 21).
//!
//! [`View`] is not stored. It is what a session with a given seat reads,
//! worked out when a transaction begins.

use crate::element::{BeforeWindow, ElementNode, ElementState};
use crate::ids::{ComponentId, NodeId, RoundNo, ScopeId, TurnNo};
use crate::meaning::MeaningVector;
use crate::node::MovingAverage;
use crate::records::Rating;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What a session may do in a scope it loads (section 31.2). Each mode
/// includes the one before it.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    /// Its elements are visible and its records are read.
    Read,
    /// And the scope takes its share of what the session earns.
    Weights,
    /// And elements may be written to it, revised, moved, merged and
    /// resolved there.
    #[default]
    Full,
}

impl ScopeMode {
    /// The word used in commands, frames and the export.
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeMode::Read => "read",
            ScopeMode::Weights => "weights",
            ScopeMode::Full => "full",
        }
    }

    /// The mode a word names.
    pub fn from_word(word: &str) -> Option<ScopeMode> {
        match word {
            "read" => Some(ScopeMode::Read),
            "weights" => Some(ScopeMode::Weights),
            "full" => Some(ScopeMode::Full),
            _ => None,
        }
    }
}

/// A scope (section 31.1).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScopeRow {
    /// Its id. The root is [`ScopeId::ROOT`].
    pub id: ScopeId,
    /// Its name, unique in the store.
    pub name: String,
    /// One line that says what the scope is for. It may be empty.
    pub about: String,
    /// The meaning vector of `about`, with the id of the component that
    /// made it.
    pub about_vector: Option<MeaningVector>,
    /// The plain scopes it inherits from. Empty for the root and for a
    /// combined scope.
    pub parents: Vec<ScopeId>,
    /// For a combined scope, the plain scopes held together, in order of
    /// name. Empty for a plain scope.
    pub members: Vec<ScopeId>,
    /// The mode in which a session holds the scope when its stack names
    /// none.
    pub mode: ScopeMode,
    /// The round it was made in.
    pub created: RoundNo,
    /// The stores that were joined into it (section 31.2), so that none is
    /// brought twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined: Vec<JoinNote>,
}

/// That a store was joined into a scope, and what it brought.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinNote {
    /// What names the store joined: its folder, as the program that asked
    /// for the join wrote it.
    pub from: String,
    /// The elements brought, live or not.
    pub elements: u64,
    /// The triggers made.
    pub triggers: u64,
    /// The situations made.
    pub situations: u64,
    /// The entries of the relationship vectors brought.
    pub weights: u64,
    /// Whether the meaning vectors came too.
    pub vectors: bool,
}

impl ScopeRow {
    /// Whether the scope is a combined one.
    pub fn is_combined(&self) -> bool {
        !self.members.is_empty()
    }

    /// The id of the component that made `about_vector`.
    pub fn about_by(&self) -> Option<&ComponentId> {
        self.about_vector.as_ref().map(|vector| &vector.by)
    }
}

/// One entry of an element's relationship vector as one scope other than
/// the root holds it (section 31.4, "the layer").
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LayerEntry {
    /// The scope whose record holds the entry.
    pub scope: ScopeId,
    /// The element whose row the entry belongs to.
    pub owner: NodeId,
    /// The node the entry points at.
    pub target: NodeId,
    /// The weight this scope holds.
    pub weight: f64,
}

/// What one seat put into one scope for one element (section 31.6,
/// "Accounts"): the tracked quantities of section 15.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The sum of everything this seat has added to the entry toward the
    /// pruning node in that scope.
    pub put: f64,
    /// `put` when the account was last settled.
    pub settle_base: f64,
    /// The moving average of each entry, by the node it points at: `away`
    /// under the pruning node, `gain` under the element itself.
    pub averages: BTreeMap<NodeId, MovingAverage>,
}

/// The fields of an element that belong to a view (section 31.4, the third
/// group), as the record of the view's seat holds them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewFields {
    /// `active`, `leased` or `standing`.
    pub state: ElementState,
    /// The round at whose start a lease ends.
    pub lease_until: Option<RoundNo>,
    /// The trigger whose firing ends a lease.
    pub lease_trigger: Option<NodeId>,
    /// Set only by cooling off.
    pub lease_c: Option<f64>,
    /// Consecutive called occasions that were not attended.
    pub unanswered: u64,
    /// The sum of their call strengths.
    pub unanswered_c: f64,
    /// The largest of their call strengths.
    pub unanswered_top: f64,
    /// How many of them were misses.
    pub miss_run: u64,
    /// Set when a `called` occasion ends with no response.
    pub insistent: bool,
    /// Set by cooling off.
    pub flagged: bool,
    /// The mean call strength of the occasions that led to the flag.
    pub flag_strength: f64,
    /// How many times the element has cooled off.
    pub cooled_n: u64,
    /// Answers of `not_applicable` one after the other.
    #[serde(default, skip_serializing_if = "crate::records::is_no_count")]
    pub na_run: u64,
    /// Whether such a run was shown to the model to look back at.
    #[serde(default, skip_serializing_if = "crate::records::is_false")]
    pub na_warned: bool,
    /// What the run stood at when the element was last faded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub na_faded: Option<u64>,
    /// The situations it is tied to by an example, not yet met.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supposed: Vec<NodeId>,
    /// 0, 1 or 2.
    pub salience: u8,
    /// Called occasions since salience last changed.
    pub sal_n: u64,
    /// Miss or not for the last `SAL_WIN` called occasions.
    pub sal_seen: Vec<bool>,
    /// Rounds rated better in which the element counted.
    pub v_for: u64,
    /// Rounds rated worse in which the element counted.
    pub v_against: u64,
    /// Whether the element is marked for stage B.
    pub marked: bool,
    /// The last non-empty note given with a response.
    pub last_note: Option<String>,
    /// The round of the last attended occasion.
    pub last_attended: Option<RoundNo>,
    /// The round of the last idle review.
    pub last_reviewed: Option<RoundNo>,
    /// The round from which the element counts as recent. Empty where the
    /// view has neither written nor attended it: it is then not recent.
    pub recent_from: Option<RoundNo>,
    /// The turn of the last showing of any kind.
    pub last_shown: Option<TurnNo>,
    /// The round of the last showing as a slow return or as `recent`.
    pub last_slow: Option<RoundNo>,
    /// The round in which a commitment's time trigger last fired.
    pub time_fired: Option<RoundNo>,
    /// Recency as it stood when the first attention of a window counted.
    pub before_window: Option<BeforeWindow>,
}

impl ViewFields {
    /// The fields of the view as a node row holds them.
    pub fn of(node: &ElementNode) -> ViewFields {
        ViewFields {
            state: if node.state.is_live() {
                node.state
            } else {
                ElementState::Active
            },
            lease_until: node.lease_until,
            lease_trigger: node.lease_trigger,
            lease_c: node.lease_c,
            unanswered: node.unanswered,
            unanswered_c: node.unanswered_c,
            unanswered_top: node.unanswered_top,
            miss_run: node.miss_run,
            insistent: node.insistent,
            flagged: node.flagged,
            flag_strength: node.flag_strength,
            cooled_n: node.cooled_n,
            na_run: node.na_run,
            na_warned: node.na_warned,
            na_faded: node.na_faded,
            supposed: node.supposed.clone(),
            salience: node.salience,
            sal_n: node.sal_n,
            sal_seen: node.sal_seen.clone(),
            v_for: node.v_for,
            v_against: node.v_against,
            marked: node.marked,
            last_note: node.last_note.clone(),
            last_attended: node.last_attended,
            last_reviewed: node.last_reviewed,
            recent_from: (!node.unseen).then_some(node.recent_from),
            last_shown: node.last_shown,
            last_slow: node.last_slow,
            time_fired: node.time_fired,
            before_window: node.before_window,
        }
    }

    /// Puts the fields of the view onto a node row, in place of those it
    /// carries. A state that belongs to the element (`resolved`,
    /// `superseded`, `pruned`) is left as the row has it.
    pub fn onto(&self, node: &mut ElementNode) {
        if node.state.is_live() {
            node.state = self.state;
        }
        node.lease_until = self.lease_until;
        node.lease_trigger = self.lease_trigger;
        node.lease_c = self.lease_c;
        node.unanswered = self.unanswered;
        node.unanswered_c = self.unanswered_c;
        node.unanswered_top = self.unanswered_top;
        node.miss_run = self.miss_run;
        node.insistent = self.insistent;
        node.flagged = self.flagged;
        node.flag_strength = self.flag_strength;
        node.cooled_n = self.cooled_n;
        node.na_run = self.na_run;
        node.na_warned = self.na_warned;
        node.na_faded = self.na_faded;
        node.supposed.clone_from(&self.supposed);
        node.salience = self.salience;
        node.sal_n = self.sal_n;
        node.sal_seen.clone_from(&self.sal_seen);
        node.v_for = self.v_for;
        node.v_against = self.v_against;
        node.marked = self.marked;
        node.last_note.clone_from(&self.last_note);
        node.last_attended = self.last_attended;
        node.last_reviewed = self.last_reviewed;
        node.recent_from = self.recent_from.unwrap_or_default();
        node.unseen = self.recent_from.is_none();
        node.last_shown = self.last_shown;
        node.last_slow = self.last_slow;
        node.time_fired = self.time_fired;
        node.before_window = self.before_window;
    }
}

/// The record of one element in one scope other than the root (section
/// 31.4), less its entries, which are [`LayerEntry`] rows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordRow {
    /// The scope.
    pub scope: ScopeId,
    /// The element.
    pub node: NodeId,
    /// The fields of the view seated in this scope.
    pub view: ViewFields,
    /// That seat's accounts, by the scope it wrote to.
    pub accounts: BTreeMap<ScopeId, Account>,
}

/// The values of section 5.7 that are kept by seat (section 31.4), for a
/// seat other than the root.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewWide {
    /// The seat.
    pub seat: ScopeId,
    /// The running mean of the share of every measured occasion.
    pub s_mean: f64,
    /// How many shares `s_mean` holds.
    pub s_count: u64,
    /// For each loaded scope, the sum of the shares of the measured
    /// occasions of elements that live in it (section 31.8).
    pub drawn: BTreeMap<ScopeId, f64>,
    /// The last `RATE_WIN` ratings, oldest first.
    pub rating_window: Vec<Rating>,
    /// Rounds rated better.
    pub rated_better: u64,
    /// Rounds rated worse.
    pub rated_worse: u64,
    /// The running mean of the total thinking of the seat's measured turns
    /// (section 32.1).
    pub t_mean: f64,
    /// How many turns `t_mean` holds.
    pub t_count: u64,
    /// The running mean of the total thinking of the seat's measured turns
    /// that carried words of the user's own (section 11, "Share").
    #[serde(default)]
    pub spoken_mean: f64,
    /// How many turns `spoken_mean` holds.
    #[serde(default)]
    pub spoken_count: u64,
}

/// One entry of a session's stack (section 31.2): a scope, and the mode it
/// was named with, if any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackEntry {
    /// The scope named.
    pub scope: ScopeId,
    /// The mode given with the name.
    pub mode: Option<ScopeMode>,
}

/// One scope a view loads.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// The scope.
    pub scope: ScopeId,
    /// Its name.
    pub name: String,
    /// The mode the session holds it in.
    pub mode: ScopeMode,
    /// Every scope in its closure, itself included.
    pub closure: BTreeSet<ScopeId>,
}

/// A near sibling that lends to a view (section 31.7).
#[derive(Clone, Debug, PartialEq)]
pub struct Lender {
    /// The sibling.
    pub sibling: ScopeId,
    /// Its name.
    pub name: String,
    /// The calibrated nearness of its `about` to that of the scope it
    /// stands beside.
    pub presence: f64,
    /// The scopes whose records it lends: its own, and every combined
    /// scope that has it as a member and whose other members are loaded.
    pub scopes: Vec<ScopeId>,
}

/// What a session with a given seat reads (section 31.2), worked out from
/// the stored scopes when a transaction begins. It is never stored.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The seat.
    pub seat: ScopeId,
    /// The closure of the seat, in order of precedence: the first is the
    /// seat itself.
    pub loaded: Vec<Loaded>,
    /// The near siblings that lend, nearest first.
    pub lenders: Vec<Lender>,
    /// `drawn` of the seat, by scope.
    pub drawn: BTreeMap<ScopeId, f64>,
    /// For each visible element that shadows another (section 31.3), the
    /// one it shadows.
    pub shadow_of: BTreeMap<NodeId, NodeId>,
    /// For each element shadowed in this view, the visible element of the
    /// narrowest scope that shadows it.
    pub shadowed_by: BTreeMap<NodeId, NodeId>,
    /// Whether every element of the store is shown: the `all` of `look`,
    /// `list` and `search` (section 31.3). It changes what is visible and
    /// nothing that is read of a weight.
    pub all: bool,
}

impl View {
    /// Whether the view loads a scope.
    pub fn loads(&self, scope: ScopeId) -> bool {
        self.loaded.iter().any(|loaded| loaded.scope == scope)
    }

    /// Whether an element living in `scope` is shown: its scope is loaded,
    /// or the command asked for all.
    pub fn shows(&self, scope: ScopeId) -> bool {
        self.all || self.loads(scope)
    }

    /// The mode the session holds a loaded scope in.
    pub fn mode_of(&self, scope: ScopeId) -> Option<ScopeMode> {
        self.loaded
            .iter()
            .find(|loaded| loaded.scope == scope)
            .map(|loaded| loaded.mode)
    }

    /// The place of a loaded scope in the order of precedence, the seat
    /// first.
    pub fn rank_of(&self, scope: ScopeId) -> Option<usize> {
        self.loaded.iter().position(|loaded| loaded.scope == scope)
    }

    /// The loaded scopes that see an element living in `scope`: those with
    /// `scope` in their closure.
    pub fn seeing(&self, scope: ScopeId) -> impl Iterator<Item = &Loaded> {
        self.loaded
            .iter()
            .filter(move |loaded| loaded.closure.contains(&scope))
    }

    /// The sharers of an element that lives in `scope`, each with its share
    /// (section 31.8). The seat comes first and takes what is left of 1.
    /// The shares sum to 1.
    pub fn shares(&self, scope: ScopeId) -> Vec<(ScopeId, f64)> {
        let others: Vec<ScopeId> = self
            .seeing(scope)
            .filter(|loaded| loaded.scope != self.seat && loaded.mode >= ScopeMode::Weights)
            .map(|loaded| loaded.scope)
            .collect();
        if others.is_empty() {
            return vec![(self.seat, 1.0)];
        }
        let total: f64 = self
            .loaded
            .iter()
            .map(|loaded| self.drawn.get(&loaded.scope).copied().unwrap_or(0.0))
            .sum();
        let mut shares = Vec::with_capacity(others.len() + 1);
        let mut given = 0.0;
        if total.is_nan() || total <= 0.0 {
            let equal = 1.0 / (others.len() as f64 + 1.0);
            for other in &others {
                shares.push((*other, equal));
                given += equal;
            }
        } else {
            for other in &others {
                let share = self.drawn.get(other).copied().unwrap_or(0.0).max(0.0) / total;
                shares.push((*other, share));
                given += share;
            }
        }
        shares.insert(0, (self.seat, (1.0 - given).max(0.0)));
        shares
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(scope: u64, mode: ScopeMode, closure: &[u64]) -> Loaded {
        Loaded {
            scope: ScopeId(scope),
            name: format!("s{scope}"),
            mode,
            closure: closure.iter().map(|id| ScopeId(*id)).collect(),
        }
    }

    /// The administrator of section 31.8: seat 5 over roles 2 and 3 and the
    /// root.
    fn administrator() -> View {
        View {
            seat: ScopeId(5),
            loaded: vec![
                loaded(5, ScopeMode::Full, &[0, 2, 3, 5]),
                loaded(2, ScopeMode::Full, &[0, 2]),
                loaded(3, ScopeMode::Full, &[0, 3]),
                loaded(0, ScopeMode::Full, &[0]),
            ],
            lenders: Vec::new(),
            shadow_of: BTreeMap::new(),
            shadowed_by: BTreeMap::new(),
            all: false,
            drawn: [(2, 14.0), (3, 4.0), (5, 2.0)]
                .into_iter()
                .map(|(scope, drawn)| (ScopeId(scope), drawn))
                .collect(),
        }
    }

    #[test]
    fn r31_8_a_sharer_takes_its_part_of_what_the_seat_has_drawn() {
        let view = administrator();
        let shares = view.shares(ScopeId(2));
        assert_eq!(shares[0].0, ScopeId(5));
        assert_eq!(shares[1], (ScopeId(2), 0.7));
        assert!((shares[0].1 - 0.3).abs() < 1e-12);
        let total: f64 = shares.iter().map(|(_, share)| share).sum();
        assert!((total - 1.0).abs() < 1e-12);
    }

    #[test]
    fn r31_8_an_element_of_the_seat_has_one_sharer() {
        let view = administrator();
        assert_eq!(view.shares(ScopeId(5)), vec![(ScopeId(5), 1.0)]);
    }

    #[test]
    fn r31_8_a_scope_held_read_gives_its_share_to_the_seat() {
        let mut view = administrator();
        view.loaded[1].mode = ScopeMode::Read;
        assert_eq!(view.shares(ScopeId(2)), vec![(ScopeId(5), 1.0)]);
    }

    #[test]
    fn r31_8_with_nothing_drawn_the_sharers_have_equal_shares() {
        let mut view = administrator();
        view.drawn.clear();
        let shares = view.shares(ScopeId(0));
        assert_eq!(shares.len(), 4, "the seat, both roles and the root");
        for (_, share) in &shares {
            assert!((share - 0.25).abs() < 1e-12);
        }
    }

    #[test]
    fn r31_2_a_mode_is_ordered_and_named() {
        assert!(ScopeMode::Read < ScopeMode::Weights && ScopeMode::Weights < ScopeMode::Full);
        for mode in [ScopeMode::Read, ScopeMode::Weights, ScopeMode::Full] {
            assert_eq!(ScopeMode::from_word(mode.as_str()), Some(mode));
        }
        assert_eq!(ScopeMode::from_word("write"), None);
    }
}
