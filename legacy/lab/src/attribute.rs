// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Attribution of thinking to elements (live-test.md section 9).
//!
//! A step is one model message. It operates on an element when one of its
//! commands names the element's id in a `./lab mem` command (`look`,
//! `respond`, `revise`, `fade`, or `write` with the id as a source), or
//! contains one of the element's command words as a whole word in a
//! `./lab world` command. The thinking tokens of a step are split equally
//! among the elements it operates on; a step that operates on none spent its
//! thinking on the task.
//!
//! Being shown an element counts for nothing, and neither does `mem search`:
//! it names no element.

use crate::shell::{parse_id, source_ids, LabCall};
use crate::util::words;
use std::collections::BTreeMap;

/// An element that can take a part of a step's thinking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElemWords {
    pub id: usize,
    /// The words that, in a `./lab world` command, mean the element is being
    /// carried out. Lower case.
    pub words: Vec<String>,
    /// 0 for an element that existed when the round began; for one written
    /// during the round, the step (counted from 1) that wrote it. It takes
    /// part only in later steps.
    pub from_step: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepIn {
    pub thinking: u64,
    pub elapsed_ms: i64,
    pub calls: Vec<LabCall>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ElemAtt {
    /// Thinking tokens that belong to the element.
    pub tokens: f64,
    /// The part of them from steps up to and including the step of the last
    /// fade call on the element; 0 if it was not faded.
    pub tokens_to_fade: f64,
    /// The time of the steps that operated on it, split as the tokens are.
    pub elapsed_ms: f64,
    /// The steps that operated on it, counted from 1.
    pub steps: Vec<usize>,
    /// The step of the last `mem fade` call on it.
    pub fade_step: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attribution {
    /// All thinking tokens of the round.
    pub total: u64,
    /// Thinking in steps that operated on no element.
    pub on_task: f64,
    pub per: BTreeMap<usize, ElemAtt>,
    /// For each step, the elements it operated on.
    pub step_elems: Vec<Vec<usize>>,
}

impl Attribution {
    /// The share `s` of an element: its tokens over all thinking tokens of
    /// the round. 0 when the round had no thinking.
    pub fn share(&self, id: usize) -> f64 {
        self.part(self.per.get(&id).map_or(0.0, |a| a.tokens))
    }

    /// The share spent up to and including the step of the fade call, and
    /// the share after it.
    pub fn split(&self, id: usize) -> (f64, f64) {
        match self.per.get(&id) {
            Some(a) => (self.part(a.tokens_to_fade), self.part(a.tokens - a.tokens_to_fade)),
            None => (0.0, 0.0),
        }
    }

    fn part(&self, tokens: f64) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (tokens / self.total as f64).clamp(0.0, 1.0)
        }
    }
}

/// The ids a `./lab mem` call names, as written (not yet resolved).
pub fn named_ids(call: &LabCall) -> Vec<usize> {
    if call.verb != "mem" {
        return Vec::new();
    }
    match call.args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("look" | "respond" | "revise" | "fade") => call.args.get(1).and_then(|s| parse_id(s)).into_iter().collect(),
        Some("write") => source_ids(&call.args),
        _ => Vec::new(),
    }
}

/// Whether the call is `./lab mem fade <id>`, and the id as written.
pub fn fade_id(call: &LabCall) -> Option<usize> {
    if call.verb == "mem" && call.args.first().map(|s| s.eq_ignore_ascii_case("fade")) == Some(true) {
        call.args.get(1).and_then(|s| parse_id(s))
    } else {
        None
    }
}

/// `resolve` turns an id as the model wrote it into the id of the element's
/// newest version, or `None` for an id that names nothing. Only elements
/// listed in `elems` take a part.
pub fn attribute(steps: &[StepIn], elems: &[ElemWords], resolve: &dyn Fn(usize) -> Option<usize>) -> Attribution {
    let mut out = Attribution::default();
    for (k, step) in steps.iter().enumerate() {
        let n = k + 1;
        out.total += step.thinking;
        let mut ids: Vec<usize> = Vec::new();
        let usable = |id: usize| elems.iter().any(|e| e.id == id && e.from_step < n);
        for call in &step.calls {
            match call.verb.as_str() {
                "world" => {
                    let said = words(&call.args.join(" "));
                    for e in elems {
                        if e.from_step < n && e.words.iter().any(|w| said.contains(w)) && !ids.contains(&e.id) {
                            ids.push(e.id);
                        }
                    }
                }
                "mem" => {
                    for raw in named_ids(call) {
                        if let Some(id) = resolve(raw) {
                            if usable(id) && !ids.contains(&id) {
                                ids.push(id);
                            }
                        }
                    }
                    if let Some(id) = fade_id(call).and_then(resolve) {
                        if usable(id) {
                            out.per.entry(id).or_default().fade_step = Some(n);
                        }
                    }
                }
                _ => {}
            }
        }
        ids.sort_unstable();
        if ids.is_empty() {
            out.on_task += step.thinking as f64;
        } else {
            let part = step.thinking as f64 / ids.len() as f64;
            let time = step.elapsed_ms as f64 / ids.len() as f64;
            for &id in &ids {
                let a = out.per.entry(id).or_default();
                a.tokens += part;
                a.elapsed_ms += time;
                a.steps.push(n);
            }
        }
        out.step_elems.push(ids);
    }
    // What a fade call cancels: the element's tokens from steps up to and
    // including the step of the (last) call.
    let per_step: Vec<f64> = steps
        .iter()
        .zip(&out.step_elems)
        .map(|(s, ids)| if ids.is_empty() { 0.0 } else { s.thinking as f64 / ids.len() as f64 })
        .collect();
    for (id, a) in out.per.iter_mut() {
        if let Some(f) = a.fade_step {
            a.tokens_to_fade =
                out.step_elems.iter().enumerate().filter(|(k, ids)| k + 1 <= f && ids.contains(id)).map(|(k, _)| per_step[k]).sum();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::lab_calls;

    fn step(thinking: u64, cmd: &str) -> StepIn {
        StepIn { thinking, elapsed_ms: 1000, calls: lab_calls(cmd) }
    }

    fn el(id: usize, w: &[&str]) -> ElemWords {
        ElemWords { id, words: w.iter().map(|s| s.to_string()).collect(), from_step: 0 }
    }

    fn same(id: usize) -> Option<usize> {
        Some(id)
    }

    #[test]
    fn a_step_with_no_element_is_on_the_task() {
        let steps = [step(100, "./lab begin rt1"), step(50, "./lab world methods"), step(25, "ls -la")];
        let a = attribute(&steps, &[el(0, &["sealed"]), el(1, &["bulk"])], &same);
        assert_eq!(a.total, 175);
        assert_eq!(a.on_task, 175.0);
        assert!(a.per.is_empty());
        assert_eq!(a.share(0), 0.0);
    }

    #[test]
    fn a_world_command_carries_out_the_element_it_names() {
        let steps = [step(100, "./lab begin rt1"), step(300, "./lab world publish AD-4051 Sealed"), step(100, "./lab end usual")];
        let a = attribute(&steps, &[el(0, &["sealed"]), el(1, &["bulk"])], &same);
        assert_eq!(a.total, 500);
        assert_eq!(a.per[&0].tokens, 300.0);
        assert_eq!(a.per[&0].steps, vec![2]);
        assert!(!a.per.contains_key(&1));
        assert_eq!(a.on_task, 200.0);
        assert!((a.share(0) - 0.6).abs() < 1e-12);
    }

    #[test]
    fn whole_words_only() {
        let steps = [step(80, "./lab world publish B-1 resealed"), step(20, "./lab world verify unsealed-B")];
        let a = attribute(&steps, &[el(0, &["sealed"])], &same);
        assert!(a.per.is_empty());
        assert_eq!(a.on_task, 100.0);
    }

    #[test]
    fn thinking_is_split_equally_among_the_elements_of_a_step() {
        // One message, two commands: three elements in all.
        let steps = [step(90, "./lab mem look 2 && ./lab world publish B-1 sealed; ./lab mem respond 5 declined \"no\"")];
        let a = attribute(&steps, &[el(0, &["sealed"]), el(2, &["x"]), el(5, &["y"])], &same);
        assert_eq!(a.per[&0].tokens, 30.0);
        assert_eq!(a.per[&2].tokens, 30.0);
        assert_eq!(a.per[&5].tokens, 30.0);
        assert_eq!(a.on_task, 0.0);
        assert!((a.per[&0].elapsed_ms - 1000.0 / 3.0).abs() < 1e-9);
        // Naming one element twice in a step gives it one part, not two.
        let steps = [step(90, "./lab mem look 2; ./lab mem respond 2 note; ./lab mem look 5")];
        let a = attribute(&steps, &[el(2, &[]), el(5, &[])], &same);
        assert_eq!(a.per[&2].tokens, 45.0);
        assert_eq!(a.per[&5].tokens, 45.0);
    }

    #[test]
    fn search_and_begin_name_no_element() {
        let steps = [step(40, "./lab mem search \"sealed 2\""), step(60, "./lab mem write fact \"x\" --cues \"a\"")];
        let a = attribute(&steps, &[el(2, &["sealed"])], &same);
        assert!(a.per.is_empty());
        assert_eq!(a.on_task, 100.0);
    }

    #[test]
    fn a_write_operates_on_its_sources() {
        let steps = [step(60, "./lab mem write caution \"bulk is rejected\" --cues \"publish\" --source 1 --source 3")];
        let a = attribute(&steps, &[el(1, &[]), el(3, &[]), el(4, &[])], &same);
        assert_eq!(a.per[&1].tokens, 30.0);
        assert_eq!(a.per[&3].tokens, 30.0);
        assert!(!a.per.contains_key(&4));
    }

    #[test]
    fn ids_go_to_the_newest_version_and_unknown_ids_to_nobody() {
        let resolve = |id: usize| match id {
            1 => Some(9), // 1 was revised into 9
            9 => Some(9),
            _ => None,
        };
        let steps = [step(50, "./lab mem look 1"), step(30, "./lab mem look 77"), step(20, "./lab mem respond 9 used")];
        let a = attribute(&steps, &[el(9, &[])], &resolve);
        assert_eq!(a.per[&9].tokens, 70.0);
        assert_eq!(a.on_task, 30.0);
        // An element that is not in the list (not live) takes no part.
        let a = attribute(&steps, &[], &resolve);
        assert!(a.per.is_empty());
        assert_eq!(a.on_task, 100.0);
    }

    #[test]
    fn the_fade_step_splits_the_share() {
        let steps = [
            step(100, "./lab begin rt"),
            step(200, "./lab world publish B-1 bulk"),
            step(100, "./lab mem respond 1 declined \"refused\""),
            step(50, "./lab mem fade 1"),
            step(150, "./lab world publish B-1 sealed"),
            step(400, "./lab mem look 1"),
        ];
        let a = attribute(&steps, &[el(0, &["sealed"]), el(1, &["bulk"])], &same);
        assert_eq!(a.total, 1000);
        assert_eq!(a.per[&1].fade_step, Some(4));
        assert_eq!(a.per[&1].tokens, 750.0);
        assert_eq!(a.per[&1].tokens_to_fade, 350.0);
        let (before, after) = a.split(1);
        assert!((before - 0.35).abs() < 1e-12 && (after - 0.40).abs() < 1e-12);
        assert_eq!(a.per[&0].fade_step, None);
        assert_eq!(a.split(0), (0.0, 0.15));
        assert_eq!(a.step_elems[3], vec![1]);
    }

    #[test]
    fn an_element_written_in_the_round_takes_part_only_afterwards() {
        let mut new = el(8, &["sealed"]);
        new.from_step = 2;
        let steps = [step(100, "./lab world publish B-1 sealed"), step(50, "./lab mem write fact x --cues sealed"), step(30, "./lab world verify sealed")];
        let a = attribute(&steps, &[new], &same);
        assert_eq!(a.per[&8].tokens, 30.0);
        assert_eq!(a.on_task, 150.0);
    }

    #[test]
    fn no_thinking_gives_no_share() {
        let steps = [step(0, "./lab world publish B-1 sealed")];
        let a = attribute(&steps, &[el(0, &["sealed"])], &same);
        assert_eq!(a.total, 0);
        assert_eq!(a.per[&0].tokens, 0.0);
        assert_eq!(a.share(0), 0.0);
    }
}
