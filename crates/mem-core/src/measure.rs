// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Whether anything is being measured (SPEC.md section 33.2). Nothing is
//! learned in a turn that is unmeasured, and a turn can be measured and
//! still credit no element. Both are silent; `stats` and `health` say so.

use crate::attribution::counts;
use crate::scopes::Scopes;
use mem_types::{
    Config, MemResult, RoundId, Row, ScopeId, ShowingKind, Table, TurnNo, TurnRow, Txn,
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
    /// The warning of section 33.2, where one holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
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
        for turn in turns.values() {
            if !turn.measured {
                health.unmeasured += 1;
                continue;
            }
            health.measured += 1;
            let method = turn.method.clone().unwrap_or_else(|| "unknown".to_owned());
            *health.by_method.entry(method).or_default() += 1;
            let occasions = txn.occasions_of_turn(turn.number)?;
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
