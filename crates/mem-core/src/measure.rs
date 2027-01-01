// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Whether anything is being measured (SPEC.md section 33.2). Nothing is
//! learned in a turn that is unmeasured, and a turn can be measured and
//! still credit no element. Both are silent; `stats` and `health` say so.

use crate::attribution::{counts, unused_answer};
use crate::scopes::Scopes;
use mem_types::{
    Config, ExposureDetail, MemResult, NodeId, RoundId, Row, ScopeId, Showing, ShowingKind, Table,
    TurnNo, TurnRow, Txn,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// How many turn rows are read at a time.
const PAGE: usize = 256;

/// What the last `HEALTH_WIN` closed turns of one seat show.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SeatHealth {
    /// The seat's name.
    pub seat: String,
    /// How many closed turns were looked at.
    pub turns: u64,
    /// How many of them were measured.
    pub measured: u64,
    /// How many were unmeasured.
    pub unmeasured: u64,
    /// The measured turns by the method that measured them.
    pub by_method: BTreeMap<String, u64>,
    /// The measured turns that offered at least one element.
    pub measured_and_offered: u64,
    /// Of those, the turns that credited no element.
    pub offered_and_credited_none: u64,
    /// Answers the model was shown to look back at in the rounds of
    /// those turns (section 14.1).
    pub answers_shown: u64,
    /// Of those, the answers it changed.
    pub answers_changed: u64,
    /// The answers it left standing, with a word on why.
    pub answers_stood: u64,
    /// The judgments, of either sort, that took no measured thought.
    pub answers_unthought: u64,
    /// The answers given in those turns, of every sort.
    pub answers_given: u64,
    /// Of those, the answers of `not_applicable`: where most are, the
    /// memory is calling what does not bear on the work.
    pub answers_not_applicable: u64,
    /// Elements named in the warning of a pattern in those rounds
    /// (section 14.1): answered `not_applicable` together time after time.
    pub pattern_named: u64,
    /// Answers that gave no rest, being given together again after such a
    /// warning (section 12).
    pub answers_unrested: u64,
    /// Judgments whose note repeated another of the same call word for
    /// word.
    pub notes_same: u64,
    /// The elements offered in those turns, by the way each was called,
    /// and how each way's offers were answered (section 33.2).
    pub offers: BTreeMap<String, OfferCount>,
    /// The elements offered for an answer: those called, not those shown
    /// for recall.
    pub to_answer: u64,
    /// Of those, the ones that were answered.
    pub answered: u64,
    /// The turns by who opened them, and what they were offered: `user`,
    /// `notice` (a notice of the harness, a message of another agent, or
    /// the same input once more) and `cut` (the cut of a long run).
    pub by_opener: BTreeMap<String, OpenerCount>,
    /// What fading did in those turns.
    pub fades: FadeEffect,
    /// The same, for the fades made under each set of rules (section
    /// 33.2): `first`, as the fade tool was first built, and `wider`,
    /// where it also takes back from the entries toward the work the
    /// element was set aside in, gives a rest and keeps the run.
    pub fades_by_rule: BTreeMap<String, FadeEffect>,
    /// The actions of the model in those turns: its tool calls that are
    /// not commands of the memory.
    pub work_calls: u64,
    /// The commands of the memory the model made in those turns.
    pub memory_calls: u64,
    /// The answers that did not fit the kind of their element (section
    /// 12) and were taken as seen.
    pub answers_misfit: u64,
    /// The showings that were dropped because no client confirmed them
    /// shown (section 9.4): each was offered again.
    pub showings_dropped: u64,
    /// The commands of the model that were refused in the rounds of
    /// those turns, by the code of the refusal.
    pub refusals: BTreeMap<String, u64>,
    /// The warning of section 33.2, where one holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// How the elements offered one way were answered, each answer taken as
/// it was first given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct OfferCount {
    /// How many were offered.
    pub offers: u64,
    /// Answered as bearing on the work: used, followed, adapted,
    /// declined, resolved, revised or wanted back later.
    pub bore: u64,
    /// Answered `note`, or with an answer that does not fit the kind:
    /// seen, not used.
    pub seen: u64,
    /// Answered `not_applicable`.
    pub not_applicable: u64,
    /// Given no answer.
    pub unanswered: u64,
}

/// The turns one kind of opening opened, and what they were offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct OpenerCount {
    /// How many turns.
    pub turns: u64,
    /// How many elements they were offered.
    pub offers: u64,
    /// How many of the turns made no action.
    pub idle: u64,
    /// The actions of the model in them.
    pub work_calls: u64,
    /// The commands of the memory the model made in them.
    pub memory_calls: u64,
}

/// What fading did (section 33.2): for each fade with turns of the seat
/// on both sides of it, how often the faded element was offered in the
/// turns before and in as many turns after; and the same two counts for
/// the elements that were not faded in those turns and were offered in
/// the turns before about as often, at least half and at most twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FadeEffect {
    /// The fades counted.
    pub fades: u64,
    /// The turns looked at on each side of them, in all.
    pub turns_each_side: u64,
    /// Offers of the faded elements before their fades.
    pub faded_before: u64,
    /// Offers of the faded elements after.
    pub faded_after: u64,
    /// Offers of the elements compared, before.
    pub others_before: u64,
    /// Offers of the elements compared, after.
    pub others_after: u64,
}

/// The way an offered element was called, as `stats` names it: the first
/// that holds of its own trigger, a learned tie to a fired trigger or to
/// an element in hand, a situation, meaning, another element of ring 1,
/// and recency alone.
pub fn way_of(showing: &Showing) -> &'static str {
    let ways = &showing.ways;
    if showing.kind == ShowingKind::Recent {
        "recent"
    } else if ways.own_trigger {
        "own_trigger"
    } else if ways.trigger || ways.in_hand {
        "tie"
    } else if ways.through_ring1 || showing.ring == Some(2) {
        "ring2"
    } else if ways.situation {
        "situation"
    } else if ways.meaning || ways.exact_words {
        "meaning"
    } else {
        "other"
    }
}

/// Who opened a turn, as `stats` names it.
fn opener_of(turn: &TurnRow) -> &'static str {
    if turn.segment > 1 {
        "cut"
    } else if turn.unspoken {
        "notice"
    } else {
        "user"
    }
}

/// The name `stats` gives the rules a fade was made under.
pub fn rule_name(rule: u8) -> &'static str {
    match rule {
        0 => "first",
        _ => "wider",
    }
}

/// What the fades of these turns did. `offered` holds, turn by turn in
/// order, how often each element was offered; `faded` holds each fade by
/// the place of its turn in that order.
fn fade_effect(offered: &[BTreeMap<NodeId, u64>], faded: &[(usize, NodeId)]) -> FadeEffect {
    fade_effect_of(offered, faded, faded)
}

/// What the fades `counted` did, compared with the elements that none of
/// `all` the fades of these turns named.
fn fade_effect_of(
    offered: &[BTreeMap<NodeId, u64>],
    all: &[(usize, NodeId)],
    counted: &[(usize, NodeId)],
) -> FadeEffect {
    let faded = counted;
    let mut effect = FadeEffect::default();
    let ever_faded: BTreeSet<NodeId> = all.iter().map(|(_, node)| *node).collect();
    let count = |turns: &[BTreeMap<NodeId, u64>]| {
        let mut all: BTreeMap<NodeId, u64> = BTreeMap::new();
        for turn in turns {
            for (node, offers) in turn {
                *all.entry(*node).or_default() += offers;
            }
        }
        all
    };
    for (at, node) in faded {
        // As many turns after as before, and as many as there are.
        let span = (*at).min(offered.len().saturating_sub(at + 1));
        if span == 0 {
            continue;
        }
        let before = count(&offered[at - span..*at]);
        let after = count(&offered[at + 1..=at + span]);
        let was = before.get(node).copied().unwrap_or(0);
        effect.fades += 1;
        effect.turns_each_side += span as u64;
        effect.faded_before += was;
        effect.faded_after += after.get(node).copied().unwrap_or(0);
        for (other, offers) in &before {
            if !ever_faded.contains(other) && offers * 2 >= was && *offers <= was * 2 {
                effect.others_before += offers;
                effect.others_after += after.get(other).copied().unwrap_or(0);
            }
        }
    }
    effect
}

/// The measurement health of every seat that has closed a turn, in order
/// of the seats' names.
pub fn seat_health(txn: &dyn Txn, config: &Config) -> MemResult<Vec<SeatHealth>> {
    let window = usize::try_from(config.health_win).unwrap_or(usize::MAX);
    // By turn number: a scan gives rows shard by shard, in no order of
    // their own.
    let mut last: BTreeMap<ScopeId, BTreeMap<TurnNo, TurnRow>> = BTreeMap::new();
    let mut offset = 0u64;
    loop {
        let page = txn.scan(Table::Turn, offset, PAGE)?;
        let read = page.len();
        for row in page {
            if let Row::Turn(turn) = row
                && !turn.open
            {
                let of_seat = last.entry(turn.seat).or_default();
                of_seat.insert(turn.number, turn);
                if of_seat.len() > window {
                    of_seat.pop_first();
                }
            }
        }
        offset += read as u64;
        if read < PAGE {
            break;
        }
    }
    let scopes = Scopes::read(txn)?;
    let mut all = Vec::new();
    for (seat, turns) in last {
        let mut health = SeatHealth {
            seat: scopes.name_of(seat),
            turns: turns.len() as u64,
            ..SeatHealth::default()
        };
        let mut offered: Vec<BTreeMap<NodeId, u64>> = Vec::new();
        let mut faded: Vec<(usize, NodeId)> = Vec::new();
        let mut faded_under: BTreeMap<u8, Vec<(usize, NodeId)>> = BTreeMap::new();
        for turn in turns.values() {
            let occasions = txn.occasions_of_turn(turn.number)?;
            let mut of_turn: BTreeMap<NodeId, u64> = BTreeMap::new();
            // What the turn cost in calls: the work, and the memory.
            let work_calls = u64::from(turn.action_count);
            let memory_calls = txn
                .commands_of_turn(turn.number)?
                .iter()
                .filter(|command| !command.action)
                .count() as u64;
            health.work_calls += work_calls;
            health.memory_calls += memory_calls;
            health.showings_dropped += u64::from(turn.dropped);
            let opener = health
                .by_opener
                .entry(opener_of(turn).to_owned())
                .or_default();
            opener.turns += 1;
            opener.work_calls += work_calls;
            opener.memory_calls += memory_calls;
            if turn.action_count == 0 {
                opener.idle += 1;
            }
            for occasion in &occasions {
                if occasion.misfit {
                    health.answers_misfit += 1;
                }
                // An answer as it was first given: what the model reached
                // for, whatever it said on looking back.
                let given = occasion.amended_from.or(occasion.response);
                match given {
                    Some(mem_types::Response::NotApplicable) => {
                        health.answers_given += 1;
                        health.answers_not_applicable += 1;
                    }
                    Some(_) => health.answers_given += 1,
                    None => {}
                }
                if occasion.showing.kind == ShowingKind::Fetched {
                    continue;
                }
                // An offer: by the way it was called, and how it was
                // answered.
                *of_turn.entry(occasion.node).or_default() += 1;
                opener.offers += 1;
                let way = health
                    .offers
                    .entry(way_of(&occasion.showing).to_owned())
                    .or_default();
                way.offers += 1;
                match given {
                    None => way.unanswered += 1,
                    Some(mem_types::Response::NotApplicable) => way.not_applicable += 1,
                    Some(answer) if occasion.misfit || unused_answer(answer) => way.seen += 1,
                    Some(_) => way.bore += 1,
                }
                if occasion.showing.kind == ShowingKind::Called {
                    health.to_answer += 1;
                    if given.is_some() {
                        health.answered += 1;
                    }
                }
            }
            if turn.faded {
                for exposure in txn.exposures_of_turn(turn.number)? {
                    if let ExposureDetail::Fade(fade) = &exposure.detail {
                        faded.push((offered.len(), fade.node));
                        faded_under
                            .entry(fade.rule)
                            .or_default()
                            .push((offered.len(), fade.node));
                    }
                }
            }
            offered.push(of_turn);
            if !turn.measured {
                health.unmeasured += 1;
                continue;
            }
            health.measured += 1;
            let method = turn.method.clone().unwrap_or_else(|| "unknown".to_owned());
            *health.by_method.entry(method).or_default() += 1;
            let offered = occasions
                .iter()
                .any(|occasion| occasion.showing.kind != ShowingKind::Fetched);
            if offered {
                health.measured_and_offered += 1;
                if occasions.iter().map(counts).sum::<f64>() <= 0.0 {
                    health.offered_and_credited_none += 1;
                }
            }
        }
        let rounds: BTreeSet<RoundId> = turns.values().map(|turn| turn.round).collect();
        for id in rounds {
            if let Some(round) = txn.round(id)? {
                health.answers_shown += u64::from(round.answers_listed);
                health.answers_changed += u64::from(round.answers_amended);
                health.answers_stood += u64::from(round.answers_upheld);
                health.answers_unthought += u64::from(round.answers_unthought);
                health.pattern_named += u64::from(round.pattern_named);
                health.answers_unrested += u64::from(round.answers_unrested);
                health.notes_same += u64::from(round.notes_same);
                for (code, count) in &round.refusals {
                    *health.refusals.entry(code.clone()).or_default() += u64::from(*count);
                }
            }
        }
        health.fades = fade_effect(&offered, &faded);
        for (rule, under) in &faded_under {
            let effect = fade_effect_of(&offered, &faded, under);
            if effect.fades > 0 {
                health
                    .fades_by_rule
                    .insert(rule_name(*rule).to_owned(), effect);
            }
        }
        let judged = health.answers_changed + health.answers_stood;
        let share = if health.turns == 0 {
            0.0
        } else {
            health.unmeasured as f64 / health.turns as f64
        };
        health.warning = if share > config.unmeasured_warn {
            Some(format!(
                "attention is not reaching the memory in the seat {}: {} of its last {} turns were unmeasured",
                health.seat, health.unmeasured, health.turns
            ))
        } else if health.measured_and_offered > 0
            && health.offered_and_credited_none == health.measured_and_offered
        {
            Some(format!(
                "attention is not reaching the memory in the seat {}: every measured turn that offered an element credited none",
                health.seat
            ))
        } else if judged > 0 && health.answers_unthought >= judged {
            Some(format!(
                "the answers looked back at in the seat {} were all judged with no measured thought: {} of {}",
                health.seat, health.answers_unthought, judged
            ))
        } else {
            None
        };
        all.push(health);
    }
    all.sort_by(|a, b| a.seat.cmp(&b.seat));
    Ok(all)
}

/// The warning lines of [`seat_health`].
pub fn warnings(health: &[SeatHealth]) -> Vec<String> {
    health
        .iter()
        .filter_map(|seat| seat.warning.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mem_types::CallWays;

    fn turn(offers: &[(u64, u64)]) -> BTreeMap<NodeId, u64> {
        offers
            .iter()
            .map(|(node, count)| (NodeId(*node), *count))
            .collect()
    }

    #[test]
    fn r33_2_a_fade_is_counted_over_as_many_turns_after_it_as_before_against_elements_offered_as_often()
     {
        // Five turns, the fade of element 1 in the third. Element 1 came
        // up twice before and once after. Element 2, not faded, came up
        // twice before and twice after; element 3 once before and not
        // after; element 4 nine times before, too often to compare.
        let offered = vec![
            turn(&[(1, 1), (2, 1), (3, 1), (4, 5)]),
            turn(&[(1, 1), (2, 1), (4, 4)]),
            turn(&[]),
            turn(&[(1, 1), (2, 1)]),
            turn(&[(2, 1)]),
        ];
        let effect = fade_effect(&offered, &[(2, NodeId(1))]);
        assert_eq!(
            effect,
            FadeEffect {
                fades: 1,
                turns_each_side: 2,
                faded_before: 2,
                faded_after: 1,
                others_before: 3,
                others_after: 2,
            }
        );
        // A fade with no turn before it, or none after, shows nothing.
        assert_eq!(
            fade_effect(&offered, &[(0, NodeId(1)), (4, NodeId(2))]),
            FadeEffect::default()
        );
        // An element faded anywhere in those turns is compared with none.
        let both = fade_effect(&offered, &[(2, NodeId(1)), (3, NodeId(2))]);
        assert_eq!(both.fades, 2);
        assert_eq!((both.others_before, both.others_after), (1, 0));
    }

    #[test]
    fn r33_2_an_offer_is_counted_under_the_first_way_that_called_it() {
        let showing = |kind: ShowingKind, ring: Option<u8>, ways: CallWays| Showing {
            kind,
            ring,
            ways,
            ..Showing::default()
        };
        let called = |ways: CallWays| showing(ShowingKind::Called, Some(0), ways);
        let all = CallWays {
            own_trigger: true,
            trigger: true,
            in_hand: true,
            situation: true,
            meaning: true,
            ..CallWays::default()
        };
        assert_eq!(way_of(&called(all)), "own_trigger");
        assert_eq!(
            way_of(&called(CallWays {
                own_trigger: false,
                ..all
            })),
            "tie"
        );
        assert_eq!(
            way_of(&called(CallWays {
                in_hand: true,
                ..CallWays::default()
            })),
            "tie"
        );
        assert_eq!(
            way_of(&called(CallWays {
                situation: true,
                meaning: true,
                ..CallWays::default()
            })),
            "situation"
        );
        assert_eq!(
            way_of(&called(CallWays {
                meaning: true,
                ..CallWays::default()
            })),
            "meaning"
        );
        assert_eq!(
            way_of(&showing(
                ShowingKind::Called,
                Some(2),
                CallWays {
                    through_ring1: true,
                    ..CallWays::default()
                }
            )),
            "ring2"
        );
        // Recency is no call: whatever else is marked, it is counted as
        // shown for that alone.
        assert_eq!(
            way_of(&showing(ShowingKind::Recent, Some(0), all)),
            "recent"
        );
        assert_eq!(way_of(&called(CallWays::default())), "other");
    }

    #[test]
    fn r33_2_a_turn_is_counted_by_who_opened_it() {
        let turn = |segment: u32, unspoken: bool| TurnRow {
            segment,
            unspoken,
            ..TurnRow::default()
        };
        assert_eq!(opener_of(&turn(1, false)), "user");
        assert_eq!(opener_of(&turn(1, true)), "notice");
        // The cut of a long run is unspoken too, and is counted as a cut.
        assert_eq!(opener_of(&turn(2, true)), "cut");
    }
}
