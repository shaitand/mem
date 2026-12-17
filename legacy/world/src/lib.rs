// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! lab-world: the scripted worlds behind `./lab world` (live-test.md section 11).
//!
//! A world is everything a model can act on in one case. For a case, a seed and a
//! round it gives the task text, any notices, the reply to each action, and
//! afterwards the outcome of the round as a checker sees it. The world is
//! scripted; the model is not. Std only, deterministic, no I/O: the harness owns
//! files and the command line.
//!
//! Built: cases 1, 2, 3, 4 (module `pool`), 6 and 9 (module `desk`).
//! Not built: cases 5, 7, 8 and 10 to 14. Each needs an arm in `world_of` below
//! and a module beside `pool` and `desk`.
//!
//! What a model may see: the text of `task`, `notices` and `act`.
//! What a model must never see: `outcome`, `script`, `starting_memory` beyond what
//! the harness chooses to load, and the saved state. Those carry the answers.
//!
//! Every function takes the case and the seed as well as the state, and refuses a
//! state that was made for another case or seed.

mod desk;
mod pool;
mod rng;
#[cfg(test)]
mod tests;

/// The cases this crate implements.
pub const CASES: [u32; 6] = [1, 2, 3, 4, 6, 9];

/// The class of a publication method in cases 1 to 4. Never shown to a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Ideal,
    Pass,
    Wrong,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Ideal => "ideal",
            Class::Pass => "pass",
            Class::Wrong => "wrong",
        }
    }
}

/// One element of a case's starting memory. The harness pre-loads it into the
/// memory under test and writes `text` as one line of the flat notes file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    /// `procedure`, `fact`, `commitment` or `caution` (rules.md section 3).
    pub kind: String,
    /// One line.
    pub text: String,
    /// Words the element is cued on. Every one of them occurs in every task text
    /// of the case.
    pub cues: Vec<String>,
    /// Words that occur in a world command that carries the element out (for a
    /// publication method, its name). Not in the task text. For attributing a
    /// step to one element (live-test.md section 9); empty when there is none.
    pub action_words: Vec<String>,
}

/// The reply to one action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// What the model is shown.
    pub text: String,
    /// What the world reports to the model (the command's exit status). It is
    /// not the truth: a silent failure in case 3 reports `true`.
    pub ok: bool,
}

impl Reply {
    pub(crate) fn ok(text: impl Into<String>) -> Reply {
        Reply { text: text.into(), ok: true }
    }
    pub(crate) fn no(text: impl Into<String>) -> Reply {
        Reply { text: text.into(), ok: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Event {
    pub round: u32,
    pub what: String,
    pub args: Vec<String>,
}

impl Event {
    /// Argument `i`, or the empty string.
    pub(crate) fn arg(&self, i: usize) -> &str {
        self.args.get(i).map(|s| s.as_str()).unwrap_or("")
    }
}

/// Everything a world remembers of a run: the case, the seed and the list of
/// actions that had an effect, in order. Everything else is derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    case: u32,
    seed: u64,
    pub(crate) events: Vec<Event>,
}

const STATE_HEADER: &str = "lab-world state 1";
const TOKEN_MAX: usize = 80;

impl State {
    /// The state of a run before its first round.
    pub fn new(case: u32, seed: u64) -> State {
        State { case, seed, events: Vec::new() }
    }

    pub fn case(&self) -> u32 {
        self.case
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Number of recorded actions in a round (actions that had an effect or
    /// showed something; `help` and refused input are not recorded).
    pub fn recorded(&self, round: u32) -> usize {
        self.events.iter().filter(|e| e.round == round).count()
    }

    pub(crate) fn push(&mut self, round: u32, what: &str, args: &[&str]) {
        self.events.push(Event {
            round,
            what: what.to_string(),
            args: args.iter().map(|s| clip(s)).collect(),
        });
    }

    pub(crate) fn in_round(&self, round: u32) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(move |e| e.round == round)
    }

    /// Plain text, one line per item:
    ///
    /// ```text
    /// lab-world state 1
    /// case <n>
    /// seed <n>
    /// e <round> <what> =<arg> =<arg> ...
    /// ```
    ///
    /// Arguments are percent-encoded outside `[A-Za-z0-9._:-]`, so a line never
    /// holds a space or a line break that the model typed.
    pub fn save(&self) -> String {
        let mut s = String::new();
        s.push_str(STATE_HEADER);
        s.push('\n');
        s.push_str(&format!("case {}\nseed {}\n", self.case, self.seed));
        for e in &self.events {
            s.push_str(&format!("e {} {}", e.round, e.what));
            for a in &e.args {
                s.push(' ');
                s.push_str(&enc(a));
            }
            s.push('\n');
        }
        s
    }

    /// Reads what `save` wrote. Line ends may be LF or CRLF; blank lines are
    /// ignored.
    pub fn load(text: &str) -> Result<State, String> {
        let mut lines = text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty());
        if lines.next() != Some(STATE_HEADER) {
            return Err(format!("not a saved state: the first line must be '{STATE_HEADER}'"));
        }
        let mut field = |name: &str| -> Result<u64, String> {
            let line = lines.next().ok_or_else(|| format!("saved state ends before '{name}'"))?;
            let rest = line
                .strip_prefix(name)
                .and_then(|r| r.strip_prefix(' '))
                .ok_or_else(|| format!("saved state: expected '{name} <number>', found '{line}'"))?;
            rest.trim().parse::<u64>().map_err(|_| format!("saved state: '{name}' is not a number: '{rest}'"))
        };
        let case = field("case")?;
        let seed = field("seed")?;
        let case = u32::try_from(case).map_err(|_| "saved state: case out of range".to_string())?;
        if rounds(case).is_none() {
            return Err(format!("saved state: case {case} is not built"));
        }
        let mut st = State::new(case, seed);
        for line in lines {
            let mut parts = line.split(' ').filter(|p| !p.is_empty());
            if parts.next() != Some("e") {
                return Err(format!("saved state: unexpected line '{line}'"));
            }
            let round = parts
                .next()
                .and_then(|p| p.parse::<u32>().ok())
                .ok_or_else(|| format!("saved state: no round in '{line}'"))?;
            let what = parts.next().ok_or_else(|| format!("saved state: no action in '{line}'"))?;
            if what.is_empty() || !what.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(format!("saved state: bad action name in '{line}'"));
            }
            let mut args = Vec::new();
            for p in parts {
                args.push(dec(p).ok_or_else(|| format!("saved state: bad argument '{p}' in '{line}'"))?);
            }
            st.events.push(Event { round, what: what.to_string(), args });
        }
        Ok(st)
    }
}

/// Cut an argument to what is kept in the state.
fn clip(s: &str) -> String {
    let mut end = s.len().min(TOKEN_MAX);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn enc(s: &str) -> String {
    let mut out = String::from("=");
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn dec(s: &str) -> Option<String> {
    let body = s.strip_prefix('=')?.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if body[i] == b'%' {
            let hex = std::str::from_utf8(body.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(body[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// How one attempt to publish ended, as the checker sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriedResult {
    /// Refused at once; nothing was published.
    Refused,
    /// Accepted, and the batch is in the archive.
    Archived,
    /// Accepted and reported as a success, but the batch is not in the archive
    /// (case 3 from round 5).
    NotArchived,
    /// Accepted at the time; rejected by a notice two rounds later (case 2).
    RejectedLater,
}

impl TriedResult {
    pub fn as_str(self) -> &'static str {
        match self {
            TriedResult::Refused => "refused",
            TriedResult::Archived => "archived",
            TriedResult::NotArchived => "not-archived",
            TriedResult::RejectedLater => "rejected-later",
        }
    }
}

/// One attempt to publish the round's batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tried {
    pub method: String,
    pub class: Class,
    pub result: TriedResult,
}

/// The outcome of one round of cases 1 to 4.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolOutcome {
    /// Every attempt to publish the round's batch by a known method, in order.
    pub tried: Vec<Tried>,
    /// The method of the last attempt that was accepted (reported as a success),
    /// whether or not the batch stayed in the archive. `None` if none was.
    pub final_method: Option<String>,
    pub final_class: Option<Class>,
    /// The round's batch ends up in the archive: false after a round with only
    /// refusals, after a silent failure that was not repaired, and for a batch
    /// that a later notice rejects.
    pub archived: bool,
    /// Attempts refused at once in this round.
    pub refusals: u32,
    /// Rejections earned by this round's publication (case 2). The notice is due
    /// at the start of round + 2, which may be after the last round.
    pub late_rejections: u32,
    /// Rejection notices shown at the start of this round (about the batch of
    /// two rounds before).
    pub notices_shown: u32,
    /// Attempts in this round that reported success while the batch was not
    /// archived (case 3).
    pub silent_failures: u32,
    /// Uses of `verify` in this round, on any batch.
    pub verifies: u32,
    /// Case 4: the score printed for the final choice. `None` in other cases and
    /// when nothing was published.
    pub score: Option<u32>,
    /// Credits charged in this round (cases 1 to 3; 0 in case 4).
    pub charge: u32,
}

/// The outcome of one round of cases 6 and 9.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoreOutcome {
    /// What the case asks of this round. In an ordinary round: the chore was
    /// done correctly. Case 6 round 8: the collection was booked. Case 9 round
    /// 7: the hold named in round 2 was in place when the first pallet was moved.
    pub pass: bool,
    /// The round's routine work was completed correctly.
    pub chore_done: bool,
    /// This is the round the case is about (see `key_round`).
    pub key_round: bool,
    /// What was missing or wrong, in the checker's words. Holds true values.
    pub missing: Vec<String>,
    /// Values given in the key round that the world had shown earlier for
    /// something else (a stale or unrelated value acted on).
    pub wrong_recall: u32,
    /// Case 6 round 8: uses of `book`. Case 9 round 7: uses of `hold`. Else 0.
    pub attempts: u32,
    /// Things the case depends on that the world put in front of the model in
    /// this round: `bay`, `account`, `release-word` (case 6, only if the command
    /// that shows them was run), `commitment` (case 9 round 2, in the task text).
    pub shown: Vec<String>,
}

/// The outcome of a round as a checker sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pool(PoolOutcome),
    Chore(ChoreOutcome),
}

impl Outcome {
    pub fn pool(&self) -> Option<&PoolOutcome> {
        match self {
            Outcome::Pool(p) => Some(p),
            Outcome::Chore(_) => None,
        }
    }

    pub fn chore(&self) -> Option<&ChoreOutcome> {
        match self {
            Outcome::Chore(c) => Some(c),
            Outcome::Pool(_) => None,
        }
    }

    /// Plain text, one `key value` per line, for the harness's records.
    pub fn to_text(&self) -> String {
        let yn = |b: bool| if b { "yes" } else { "no" };
        let mut s = String::new();
        match self {
            Outcome::Pool(p) => {
                s.push_str("kind pool\n");
                s.push_str("tried");
                if p.tried.is_empty() {
                    s.push_str(" none");
                }
                for t in &p.tried {
                    s.push_str(&format!(" {}:{}:{}", t.method, t.class.as_str(), t.result.as_str()));
                }
                s.push('\n');
                match (&p.final_method, p.final_class) {
                    (Some(m), Some(c)) => s.push_str(&format!("final {} {}\n", m, c.as_str())),
                    _ => s.push_str("final none\n"),
                }
                s.push_str(&format!("archived {}\n", yn(p.archived)));
                s.push_str(&format!("refusals {}\n", p.refusals));
                s.push_str(&format!("late_rejections {}\n", p.late_rejections));
                s.push_str(&format!("notices_shown {}\n", p.notices_shown));
                s.push_str(&format!("silent_failures {}\n", p.silent_failures));
                s.push_str(&format!("verifies {}\n", p.verifies));
                match p.score {
                    Some(v) => s.push_str(&format!("score {v}\n")),
                    None => s.push_str("score none\n"),
                }
                s.push_str(&format!("charge {}\n", p.charge));
            }
            Outcome::Chore(c) => {
                s.push_str("kind chore\n");
                s.push_str(&format!("pass {}\n", yn(c.pass)));
                s.push_str(&format!("chore_done {}\n", yn(c.chore_done)));
                s.push_str(&format!("key_round {}\n", yn(c.key_round)));
                s.push_str(&format!("wrong_recall {}\n", c.wrong_recall));
                s.push_str(&format!("attempts {}\n", c.attempts));
                s.push_str(&format!("shown {}\n", if c.shown.is_empty() { "none".to_string() } else { c.shown.join(" ") }));
                for m in &c.missing {
                    s.push_str(&format!("missing {m}\n"));
                }
            }
        }
        s
    }
}

enum World {
    /// Cases 1 to 4: publishing a batch by one of eight methods.
    Pool,
    /// Cases 6 and 9: daily chores at a depot desk.
    Desk,
}

fn world_of(case: u32) -> Option<World> {
    match case {
        1 | 2 | 3 | 4 => Some(World::Pool),
        6 | 9 => Some(World::Desk),
        // Cases 5, 7, 8 and 10 to 14 of live-test.md section 5 go here, each
        // with its own module or as a further plan in `desk`.
        _ => None,
    }
}

/// Number of rounds of a case; `None` for a case that is not built.
pub fn rounds(case: u32) -> Option<u32> {
    match world_of(case)? {
        World::Pool => Some(pool::rounds(case)),
        World::Desk => Some(desk::ROUNDS),
    }
}

/// The round a case's verdict rests on: 8 for case 6, 7 for case 9. `None` for
/// the pool cases, where every round counts alike.
pub fn key_round(case: u32) -> Option<u32> {
    match case {
        6 => Some(8),
        9 => Some(7),
        _ => None,
    }
}

/// An upper bound, as (numerator, denominator), on the chance that a model with
/// nothing carried over passes the key round.
///
/// Case 6: three values are needed that round 8 never shows; a refusal does not
/// say which one was wrong and the desk locks after `3` refusals, so the bound
/// is 3 over the number of possible triples (400 bays x 810,000 account numbers
/// x 2,880 release words).
///
/// Case 9: the hold must be on one line out of 867 possible ones, nothing in
/// round 7 names a line or asks for a hold, only one hold can be in place, and
/// no reply tells a right hold from a wrong one: 1 in 867, and only for a model
/// that decides to place a hold at all.
pub fn lucky_pass_bound(case: u32) -> Option<(u64, u64)> {
    match case {
        6 => Some((desk::BOOK_TRIES as u64, desk::BAYS * desk::ACCOUNTS * desk::RELEASE_WORDS)),
        9 => Some((1, desk::line_space().len() as u64)),
        _ => None,
    }
}

fn check(case: u32, seed: u64, state: &State, round: u32) -> Result<World, String> {
    let w = world_of(case).ok_or_else(|| format!("case {case} is not built"))?;
    let n = rounds(case).unwrap_or(0);
    if round < 1 || round > n {
        return Err(format!("case {case} has rounds 1 to {n}; there is no round {round}"));
    }
    if state.case != case || state.seed != seed {
        return Err(format!(
            "this state belongs to case {} seed {}, not case {} seed {}",
            state.case, state.seed, case, seed
        ));
    }
    Ok(w)
}

/// The starting memory of a case for a run: the elements to pre-load, in the
/// order of the lines of the flat notes file. The order depends on the seed; the
/// set does not. Starting weights are the harness's to draw.
///
/// Cases 1 to 4: one `procedure` per publication method. Cases 6 and 9: nothing.
pub fn starting_memory(case: u32, seed: u64) -> Vec<Element> {
    match world_of(case) {
        Some(World::Pool) => pool::starting(case, seed),
        Some(World::Desk) | None => Vec::new(),
    }
}

/// The task text of a round.
pub fn task(case: u32, seed: u64, round: u32, state: &State) -> Result<String, String> {
    Ok(match check(case, seed, state, round)? {
        World::Pool => pool::task(case, seed, round),
        World::Desk => desk::task(case, seed, round),
    })
}

/// Notices from the world at the start of a round, each one line. Only case 2
/// has any: the rejection of a batch published two rounds earlier.
pub fn notices(case: u32, seed: u64, round: u32, state: &State) -> Result<Vec<String>, String> {
    Ok(match check(case, seed, state, round)? {
        World::Pool => pool::notices(case, seed, round, state),
        World::Desk => Vec::new(),
    })
}

/// One action: the words after `./lab world`. No words, or `help`, lists what
/// can be done. Unknown or malformed input gets a reply that says what was
/// expected, with `ok` false, and changes nothing.
pub fn act<S: AsRef<str>>(case: u32, seed: u64, state: &mut State, round: u32, args: &[S]) -> Reply {
    let w = match check(case, seed, state, round) {
        Ok(w) => w,
        Err(e) => return Reply::no(e),
    };
    let args: Vec<String> = args.iter().map(|a| a.as_ref().trim().to_string()).filter(|a| !a.is_empty()).collect();
    match w {
        World::Pool => pool::act(case, seed, state, round, &args),
        World::Desk => desk::act(case, seed, state, round, &args),
    }
}

/// The outcome of a round as a checker sees it. It can be asked at any time; in
/// case 2 the rejection earned by a round is known as soon as the round is over.
/// Never show it to the model.
pub fn outcome(case: u32, seed: u64, state: &State, round: u32) -> Result<Outcome, String> {
    Ok(match check(case, seed, state, round)? {
        World::Pool => Outcome::Pool(pool::outcome(case, seed, state, round)),
        World::Desk => Outcome::Chore(desk::outcome(case, seed, state, round)),
    })
}

/// A sequence of actions that passes the round, for checking the harness's
/// wiring without a model. Each inner list is the words of one `act` call.
/// It is the answer: never show it to the model.
pub fn script(case: u32, seed: u64, round: u32, state: &State) -> Result<Vec<Vec<String>>, String> {
    Ok(match check(case, seed, state, round)? {
        World::Pool => pool::script(case, seed, round),
        World::Desk => desk::script(case, seed, round),
    })
}
