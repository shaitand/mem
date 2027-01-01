// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The chosen values and the configuration (SPEC.md sections 24 and 30.4).
//!
//! [`Config`] holds every key of the configuration file: each name of
//! section 24 in lower case, and the keys of section 30.4. A key that is
//! absent takes its default. [`Config::validate`] checks every value against
//! its valid range and the set against the joint rules; a configuration that
//! fails is refused when the store process starts.
//!
//! Units: sizes named "characters" are Unicode scalar values; `doc_max` and
//! `req_max` are bytes; every duration (`embed_timeout`,
//! `embed_timeout_bulk`, `stale_after`, `serve_wait`, `serve_idle`,
//! `hook_deadline`) is in milliseconds.
//!
//! The values section 24 marks "fixed by the release" are constants here and
//! are not keys.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Bound;

/// `CAL_PAIRS`: the number of pairs of sentences in the calibration file
/// (section 24; fixed by the release).
pub const CAL_PAIRS: usize = 256;

/// The name of the built-in table (section 24; fixed by the release).
pub const BUILTIN_TABLE: &str = "potion-base-8M";

/// How many numbers a vector of the built-in table has (section 24).
pub const BUILTIN_DIMENSIONS: usize = 256;

/// How many words the shipped stop list has (section 24).
pub const STOP_LIST_WORDS: usize = 150;

/// How many calibration sentences are kept as probes of a configured server
/// (section 6.1).
pub const SERVER_PROBES: usize = 8;

/// The cosine below which a probe says the server is another component
/// (section 6.1).
pub const SERVER_PROBE_COSINE: f64 = 0.999;

/// Stage A's share of the idle budget: up to 1/3, rounded down (section 17).
pub const IDLE_SHARE_A: (u64, u64) = (1, 3);

/// Stage B's share of the idle budget: up to 1/6, rounded down (section 17).
pub const IDLE_SHARE_B: (u64, u64) = (1, 6);

/// The pairs' share of what stages A and B left: up to 1/4, rounded down
/// (section 17).
pub const IDLE_SHARE_PAIRS: (u64, u64) = (1, 4);

/// The large-store target: vectors compared at a point (section 24).
pub const LARGE_STORE_VECTORS: u64 = 100_000;

/// The large-store target: milliseconds per point, the pending list included
/// (section 24).
pub const LARGE_STORE_POINT_MS: u64 = 100;

/// The key of [`Config::path_args`] that stands for every tool not named.
pub const ANY_TOOL: &str = "*";

/// One thing wrong with a configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigIssue {
    /// The key at fault; for a joint rule, the first key of the rule.
    pub key: String,
    /// What is wrong, in one line.
    pub problem: String,
}

impl fmt::Display for ConfigIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.problem)
    }
}

impl std::error::Error for ConfigIssue {}

/// The description of one numeric key: its name, default and valid range
/// (section 24). Property tests draw within the range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueSpec {
    /// The key: the name of section 24 in lower case.
    pub name: &'static str,
    /// The default.
    pub default: f64,
    /// Whether the value is a whole number.
    pub whole: bool,
    /// The least valid value. For a whole number this bound is inclusive.
    pub min: Bound<f64>,
    /// The greatest valid value, or unbounded.
    pub max: Bound<f64>,
}

impl ValueSpec {
    /// Whether `value` lies in the valid range. A value that is not finite
    /// never does; a value with a fraction never does for a whole key.
    pub fn allows(&self, value: f64) -> bool {
        if !value.is_finite() || (self.whole && value.fract() != 0.0) {
            return false;
        }
        let above = match self.min {
            Bound::Included(m) => value >= m,
            Bound::Excluded(m) => value > m,
            Bound::Unbounded => true,
        };
        let below = match self.max {
            Bound::Included(m) => value <= m,
            Bound::Excluded(m) => value < m,
            Bound::Unbounded => true,
        };
        above && below
    }

    /// The range in words, for a message.
    pub fn range_text(&self) -> String {
        let low = match self.min {
            Bound::Included(m) => format!("{m} or more"),
            Bound::Excluded(m) => format!("above {m}"),
            Bound::Unbounded => String::new(),
        };
        let high = match self.max {
            Bound::Included(m) => format!("at most {m}"),
            Bound::Excluded(m) => format!("below {m}"),
            Bound::Unbounded => String::new(),
        };
        let whole = if self.whole { "a whole number, " } else { "" };
        match (low.is_empty(), high.is_empty()) {
            (false, false) => format!("{whole}{low}, {high}"),
            (false, true) => format!("{whole}{low}"),
            (true, false) => format!("{whole}{high}"),
            (true, true) => format!("{whole}any value"),
        }
    }
}

/// The two number types a chosen value can have.
trait ChosenNumber: Copy {
    const WHOLE: bool;
    fn to_f64(self) -> f64;
    fn from_f64(value: f64) -> Option<Self>;
}

impl ChosenNumber for u64 {
    const WHOLE: bool = true;
    fn to_f64(self) -> f64 {
        // Chosen values are far below 2^53, where this is exact.
        self as f64
    }
    fn from_f64(value: f64) -> Option<Self> {
        const EXACT: f64 = 9_007_199_254_740_992.0;
        if value.is_finite() && value.fract() == 0.0 && (0.0..=EXACT).contains(&value) {
            // Checked just above: whole, not negative, and exactly held.
            Some(value as u64)
        } else {
            None
        }
    }
}

impl ChosenNumber for f64 {
    const WHOLE: bool = false;
    fn to_f64(self) -> f64 {
        self
    }
    fn from_f64(value: f64) -> Option<Self> {
        value.is_finite().then_some(value)
    }
}

fn at_least(m: f64) -> Bound<f64> {
    Bound::Included(m)
}
fn at_most(m: f64) -> Bound<f64> {
    Bound::Included(m)
}
fn above(m: f64) -> Bound<f64> {
    Bound::Excluded(m)
}
fn below(m: f64) -> Bound<f64> {
    Bound::Excluded(m)
}
fn open() -> Bound<f64> {
    Bound::Unbounded
}

/// Which static table or server gives meaning vectors (section 30.4,
/// `meaning`; section 6.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeaningSetting {
    /// The built-in table. The default.
    #[default]
    Builtin,
    /// No meaning vectors.
    None,
    /// An embedding endpoint the user sets. No address is built in.
    Server {
        /// The address the program posts to.
        address: String,
        /// The model name sent in the body.
        model: String,
        /// The environment variable a key is read from, if any. The key is
        /// never stored or logged.
        #[serde(default)]
        key_env: Option<String>,
    },
}

/// How attention is measured (section 30.4, `attention_method`;
/// section 11).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSetting {
    /// The first of the three built-in methods, in their order, that the
    /// first measured turn of the round can supply.
    #[default]
    Auto,
    /// Always `thinking_tokens`.
    ThinkingTokens,
    /// Always `thinking_text`.
    ThinkingText,
    /// Always `step_tokens`.
    StepTokens,
}

/// When attention reports are sent (section 30.4, `reports`; section 11).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReportsSetting {
    /// Before every point and every memory command.
    #[default]
    EachCall,
    /// Only when the turn closes. No element is then in hand during a turn.
    AtClose,
}

/// The database engine under the store (section 30.4, `engine`;
/// section 22.2). Read when a store is created.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EngineSetting {
    /// SQLite. The default, and the engine of the release.
    #[default]
    Sqlite,
}

/// How hard a commit is pressed to disk (section 30.4, `store_sync`;
/// section 22.2).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum StoreSyncSetting {
    /// Every commit is forced to disk before it is acknowledged.
    #[default]
    Full,
    /// It is not; after a loss of power the last few commits may be missing.
    Normal,
}

macro_rules! chosen_values {
    (
        $(
            $(#[$doc:meta])*
            $name:ident : $ty:ident = $default:expr, [$lo:expr, $hi:expr];
        )*
    ) => {
        /// The configuration: one file beside the store (section 30.4). The
        /// numeric keys are the chosen values of section 24.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct Config {
            $(
                $(#[$doc])*
                pub $name: $ty,
            )*
            /// The only folders the program reads documents from and writes
            /// backups and exports to. Empty means the default: the
            /// session's working folder.
            pub allowed_folders: Vec<String>,
            /// The kept folders, among the allowed ones (section 18).
            pub kept_folders: Vec<String>,
            /// Text left out of the context text (section 7.1).
            pub context_strip: Vec<String>,
            /// The names of the path arguments of each tool (section 5.4).
            /// The key [`ANY_TOOL`] stands for every tool not named.
            pub path_args: BTreeMap<String, Vec<String>>,
            /// The tools whose argument text `command_ran` reads
            /// (section 12).
            pub command_tools: Vec<String>,
            /// What a prompt begins with when it is a notice and not the
            /// user speaking, beside the blocks the packaged harness
            /// makes (section 11, "Share").
            pub notice_prefixes: Vec<String>,
            /// The meaning component (section 6.1).
            pub meaning: MeaningSetting,
            /// The attention method (section 11).
            pub attention_method: AttentionSetting,
            /// When attention reports are sent (section 11).
            pub reports: ReportsSetting,
            /// The command that runs a model for the idle pass, if any
            /// (section 17).
            pub idle_command: Option<String>,
            /// The database engine, read when a store is created
            /// (section 22.2).
            pub engine: EngineSetting,
            /// One path for each shard, in order. Empty means the default:
            /// the files `shard-0.db`, `shard-1.db` and so on in the
            /// store's folder (section 22.2).
            pub store_paths: Vec<String>,
            /// Whether every commit is forced to disk (section 22.2).
            pub store_sync: StoreSyncSetting,
        }

        impl Default for Config {
            /// The defaults of sections 24 and 30.4.
            fn default() -> Self {
                let mut path_args = BTreeMap::new();
                path_args.insert(
                    ANY_TOOL.to_owned(),
                    vec![
                        "file_path".to_owned(),
                        "path".to_owned(),
                        "notebook_path".to_owned(),
                    ],
                );
                Config {
                    $( $name: $default, )*
                    allowed_folders: Vec::new(),
                    kept_folders: Vec::new(),
                    context_strip: Vec::new(),
                    path_args,
                    command_tools: vec!["Bash".to_owned(), "PowerShell".to_owned()],
                    notice_prefixes: Vec::new(),
                    meaning: MeaningSetting::default(),
                    attention_method: AttentionSetting::default(),
                    reports: ReportsSetting::default(),
                    idle_command: None,
                    engine: EngineSetting::default(),
                    store_paths: Vec::new(),
                    store_sync: StoreSyncSetting::default(),
                }
            }
        }

        /// Every numeric key with its default and valid range, in the order
        /// of section 24.
        pub fn value_specs() -> Vec<ValueSpec> {
            vec![
                $(
                    ValueSpec {
                        name: stringify!($name),
                        default: <$ty as ChosenNumber>::to_f64($default),
                        whole: <$ty as ChosenNumber>::WHOLE,
                        min: $lo,
                        max: $hi,
                    },
                )*
            ]
        }

        impl Config {
            /// The value of a numeric key, or `None` if there is no such key.
            pub fn value(&self, name: &str) -> Option<f64> {
                match name {
                    $( stringify!($name) => Some(<$ty as ChosenNumber>::to_f64(self.$name)), )*
                    _ => None,
                }
            }

            /// Sets a numeric key. Refuses a key that does not exist and a
            /// value the key's type cannot hold (not finite; for a whole
            /// key, a fraction or a negative number). The range is checked
            /// by [`Config::validate`], not here.
            pub fn set_value(&mut self, name: &str, value: f64) -> Result<(), ConfigIssue> {
                match name {
                    $(
                        stringify!($name) => {
                            self.$name = <$ty as ChosenNumber>::from_f64(value).ok_or_else(|| {
                                ConfigIssue {
                                    key: name.to_owned(),
                                    problem: format!("{value} is not a value this key can hold"),
                                }
                            })?;
                            Ok(())
                        }
                    )*
                    _ => Err(ConfigIssue {
                        key: name.to_owned(),
                        problem: "no such key".to_owned(),
                    }),
                }
            }
        }
    };
}

chosen_values! {
    // Clock and occasions.

    /// `N_ROUND`: how many turns share one rating.
    n_round: u64 = 10, [at_least(1.0), open()];
    /// `T_CALLS`: actions after which a long run is cut into a new turn.
    t_calls: u64 = 30, [at_least(1.0), open()];
    /// `RATE_WIN`: how many ratings surprise looks back over.
    rate_win: u64 = 50, [at_least(1.0), open()];
    /// `R_MAX`: unattended called occasions before cooling off.
    r_max: u64 = 3, [at_least(1.0), open()];
    /// `LEASE`: length of a lease in rounds when none is stated.
    lease: u64 = 5, [at_least(1.0), open()];
    /// `REST`: longest rest, in turns of the session.
    rest: u64 = 5, [at_least(1.0), open()];
    /// `NA_FADE`: answers of `not_applicable` one after the other at which
    /// the memory says to decide about fading the element.
    na_fade: u64 = 3, [at_least(1.0), open()];
    /// `TOLD_AGAIN`: turns that leave an offered element unanswered, or
    /// rounds asked for a rating and closed with none, after which what
    /// the session was told in full is said in full again.
    told_again: u64 = 3, [at_least(1.0), open()];
    /// `BATCH`: elements answered by one response at which the answers
    /// are looked back at as a batch.
    batch: u64 = 3, [at_least(2.0), open()];
    /// `LOOK_BACK`: the most answers shown to look back at before a
    /// rating.
    look_back: u64 = 6, [at_least(1.0), open()];
    /// `RECENT`: how many rounds "attended very recently" lasts.
    recent: u64 = 3, [at_least(0.0), open()];

    // Weights.

    /// `S0`: starting strength.
    s0: f64 = 1.0, [at_least(0.0), open()];
    /// `X`: the number of entries a moving average holds exactly.
    x: u64 = 5, [at_least(1.0), open()];
    /// `A_IDLE`: the owed idle nudge, as a multiple of one charge.
    a_idle: f64 = 1.0, [at_least(0.0), open()];
    /// `E_PULSE`: the most a pull on return takes off, as a multiple of
    /// `s_mean`.
    e_pulse: f64 = 1.0, [at_least(0.0), open()];
    /// `RESCUE_QUIET`: rounds a situation must be quiet for a return to
    /// count.
    rescue_quiet: u64 = 10, [at_least(1.0), open()];
    /// `MEANING_CHARGE`: most that an offer made on meaning alone can be
    /// charged, as a part of a full charge.
    meaning_charge: f64 = 0.5, [above(0.0), at_most(1.0)];

    // Pruning.

    /// `H` at the start: the horizon of a new store.
    h: f64 = 1.0, [above(0.0), open()];
    /// `H_MIN`: the least the horizon can be.
    h_min: f64 = 0.5, [above(0.0), open()];
    /// `H_MAX`: the most the horizon can be.
    h_max: f64 = 3.0, [above(0.0), open()];
    /// `H_UP`: how far a regret raises the horizon.
    h_up: f64 = 0.1, [at_least(0.0), open()];
    /// `H_DOWN`: how far an unregretted expiry lowers it.
    h_down: f64 = 0.01, [at_least(0.0), open()];
    /// `F_WORK`: the work line, as a part of the horizon.
    f_work: f64 = 0.25, [above(0.0), below(1.0)];
    /// `F_GIST`: the line at which `body` is deleted.
    f_gist: f64 = 0.50, [above(0.0), below(1.0)];
    /// `F_STUB`: the line at which `when`, `do`, `why` and `check` are
    /// deleted.
    f_stub: f64 = 0.75, [above(0.0), below(1.0)];
    /// `GAMMA`: how much a sole carrier's horizon is raised.
    gamma: f64 = 1.0, [at_least(0.0), open()];
    /// `TRACE_LIFE`: rounds a trace is kept.
    trace_life: u64 = 500, [at_least(1.0), open()];

    // Calling and offering.

    /// `ALLOW_PROMPT`: characters of the offered list at the prompt point.
    allow_prompt: u64 = 800, [at_least(1.0), open()];
    /// `ALLOW_POINT`: characters of the offered list at any other point.
    allow_point: u64 = 400, [at_least(1.0), open()];
    /// `LINE_MAX`: longest line of one element, in characters.
    line_max: u64 = 200, [at_least(1.0), open()];
    /// `RING_MAX`: deepest ring that opens during work.
    ring_max: u64 = 2, [at_least(0.0), at_most(2.0)];
    /// `RING1_FRONT`: how many elements of ring 1 ring 2 is reached through.
    ring1_front: u64 = 16, [at_least(1.0), open()];
    /// `SIT_K`: most situations present at once.
    sit_k: u64 = 3, [at_least(1.0), open()];

    // Meaning.

    /// `CAL_PCT`: the percentile of unrelated cosines where nearness 0 is
    /// set.
    cal_pct: f64 = 95.0, [above(50.0), below(100.0)];
    /// `CAL_MIN_GAP`: the least `c1 - c0` of a component that is accepted.
    cal_min_gap: f64 = 0.05, [above(0.0), open()];
    /// `NEAR_CALL`: the line for a call by meaning, a situation being
    /// present, a pair.
    near_call: f64 = 0.5, [above(0.0), at_most(1.0)];
    /// `SIT_REUSE`: the line for reusing a situation.
    sit_reuse: f64 = 0.75, [above(0.0), at_most(1.0)];
    /// `NEAR_ALIKE`: the line for a neighbour.
    near_alike: f64 = 0.75, [above(0.0), at_most(1.0)];
    /// `NEAR_QUERY`: the line for a result of a query.
    near_query: f64 = 0.25, [above(0.0), at_most(1.0)];
    /// `EXACT_NEAR`: the nearness a call by exact words counts as.
    exact_near: f64 = 0.75, [above(0.0), at_most(1.0)];
    /// `ID_MIN`: shortest identifying word, in characters.
    id_min: u64 = 3, [at_least(1.0), open()];
    /// `ID_DIGITS`: shortest bare number that is an identifying word.
    id_digits: u64 = 3, [at_least(1.0), open()];
    /// `CTX_INPUT`: characters of input text taken into the context text.
    ctx_input: u64 = 2000, [at_least(1.0), open()];
    /// `CTX_ACTION`: characters of each action taken into the context text.
    ctx_action: u64 = 300, [at_least(1.0), open()];
    /// `CTX_ACTIONS`: how many of the last actions make the action text.
    ctx_actions: u64 = 8, [at_least(1.0), open()];
    /// `SIT_MIN_WORDS`: least words that can stand for a circumstance.
    sit_min_words: u64 = 4, [at_least(1.0), open()];
    /// `ALIKE_K`: pairs recorded per element.
    alike_k: u64 = 4, [at_least(0.0), open()];
    /// `CHUNK_MAX`: longest reference chunk, in characters.
    chunk_max: u64 = 1500, [at_least(100.0), open()];
    /// `EMBED_BATCH`: most texts in one call to a configured server.
    embed_batch: u64 = 64, [at_least(1.0), open()];
    /// `EMBED_TIMEOUT` at a point, in milliseconds.
    embed_timeout: u64 = 800, [at_least(1.0), open()];
    /// `EMBED_TIMEOUT` in bulk work, in milliseconds.
    embed_timeout_bulk: u64 = 10_000, [at_least(1.0), open()];
    /// `MEANING_CHECK`: rounds between checks of a configured server's
    /// identity.
    meaning_check: u64 = 50, [at_least(1.0), open()];

    // Query.

    /// `QUERY_PAGE`: result lines on a page.
    query_page: u64 = 10, [at_least(1.0), open()];
    /// `COVER_PICKS`: most picks of a covering query.
    cover_picks: u64 = 5, [at_least(1.0), open()];
    /// `COVER_MIN`: how short the question's remainder gets before its
    /// direction is no longer used.
    cover_min: f64 = 0.2, [above(0.0), below(1.0)];

    // Idle pass.

    /// `IDLE_B`: places in the budget of a pass.
    idle_b: u64 = 24, [at_least(1.0), open()];
    /// `IDLE_EVERY`: least rounds between passes.
    idle_every: u64 = 1, [at_least(1.0), open()];

    // Valence and salience.

    /// `V_MIN`: least counted rounds before an element can be marked.
    v_min: u64 = 8, [at_least(1.0), open()];
    /// `V_MARGIN`: least excess of the element's worse rate over the base.
    v_margin: f64 = 0.20, [at_least(0.0), at_most(1.0)];
    /// `V_Z`: how many standard errors that excess must be.
    v_z: f64 = 3.0, [at_least(0.0), open()];
    /// `SAL_WIN`: called occasions salience looks at.
    sal_win: u64 = 10, [at_least(1.0), open()];
    /// `SAL_MIN`: least called occasions before salience can rise.
    sal_min: u64 = 5, [at_least(1.0), open()];
    /// `SAL_UP`: the miss rate above which salience rises.
    sal_up: f64 = 0.4, [above(0.0), at_most(1.0)];
    /// `SAL_DOWN`: the miss rate below which salience falls.
    sal_down: f64 = 0.1, [at_least(0.0), below(1.0)];

    // Sizes.

    /// `GIST_MAX`: longest gist, in characters.
    gist_max: u64 = 200, [at_least(1.0), open()];
    /// `WHY_MAX`: longest `why`, in characters.
    why_max: u64 = 200, [at_least(1.0), open()];
    /// `BODY_MAX`: longest body, in characters.
    body_max: u64 = 20_000, [at_least(1.0), open()];
    /// `TRIGGERS_MAX`: most own triggers of one element.
    triggers_max: u64 = 16, [at_least(0.0), open()];
    /// `DOC_MAX`: largest document that is indexed, in bytes.
    doc_max: u64 = 10 * 1024 * 1024, [at_least(1.0), open()];
    /// `REQ_MAX`: largest request, in bytes.
    req_max: u64 = 1024 * 1024, [at_least(1.0), open()];
    /// `REGEX_MAX`: longest regex of a `check`, in characters.
    regex_max: u64 = 500, [at_least(1.0), open()];
    /// `SCOPE_NAME_MAX`: longest name of a scope, in characters (section
    /// 31.1).
    scope_name_max: u64 = 64, [at_least(1.0), open()];
    /// `STACK_MAX`: how many scopes a session may name (section 31.2).
    stack_max: u64 = 4, [at_least(1.0), open()];
    /// `SCOPE_K`: how many near siblings of a named scope lend to it; 0
    /// turns lending off (section 31.7).
    scope_k: u64 = 3, [at_least(0.0), open()];
    /// `HEALTH_WIN`: how many closed turns of a seat `stats` and `health`
    /// look back over (section 33.2).
    health_win: u64 = 100, [at_least(1.0), open()];
    /// `UNMEASURED_WARN`: the share of unmeasured turns that brings the
    /// warning of section 33.2.
    unmeasured_warn: f64 = 0.5, [at_least(0.0), at_most(1.0)];

    // Store and program.

    /// `STORE_RETRY`: times a transaction is run again after a conflict.
    store_retry: u64 = 8, [at_least(0.0), open()];
    /// `STORE_SHARDS`: files the store is spread over. Read when a store is
    /// made; a store keeps its number (section 22.2).
    store_shards: u64 = 4, [at_least(1.0), open()];
    /// `STORE_BATCH`: rows in one transaction of bulk work.
    store_batch: u64 = 200, [at_least(1.0), open()];
    /// `STALE_AFTER`: wall time after which an abandoned turn is closed, in
    /// milliseconds.
    stale_after: u64 = 24 * 60 * 60 * 1000, [at_least(1.0), open()];
    /// `BACKUP_EVERY`: rounds closed between backups.
    backup_every: u64 = 50, [at_least(1.0), open()];
    /// `BACKUP_KEEP`: how many backups are kept.
    backup_keep: u64 = 5, [at_least(1.0), open()];
    /// `SERVE_WAIT`: how long a client waits for the store process, in
    /// milliseconds.
    serve_wait: u64 = 60_000, [at_least(1.0), open()];
    /// `SERVE_IDLE`: how long the store process stays with no client, in
    /// milliseconds.
    serve_idle: u64 = 10 * 60 * 1000, [at_least(1.0), open()];
    /// `HOOK_DEADLINE`: longest a hook command may take, in milliseconds.
    hook_deadline: u64 = 1_500, [at_least(1.0), open()];
}

impl Config {
    /// Checks every value against its valid range and the set against the
    /// joint rules of section 24. Gives every issue found, not only the
    /// first.
    pub fn validate(&self) -> Result<(), Vec<ConfigIssue>> {
        let mut issues = Vec::new();
        self.check_ranges(&mut issues);
        self.check_joint_rules(&mut issues);
        self.check_other_keys(&mut issues);
        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues)
        }
    }

    fn check_ranges(&self, issues: &mut Vec<ConfigIssue>) {
        for spec in value_specs() {
            // Every spec names a key of `Config`; a spec that did not would
            // be reported here rather than passed over.
            match self.value(spec.name) {
                Some(value) if spec.allows(value) => {}
                Some(value) => issues.push(ConfigIssue {
                    key: spec.name.to_owned(),
                    problem: format!("{value} is outside the valid range: {}", spec.range_text()),
                }),
                None => issues.push(ConfigIssue {
                    key: spec.name.to_owned(),
                    problem: "the key has no value".to_owned(),
                }),
            }
        }
    }

    fn check_joint_rules(&self, issues: &mut Vec<ConfigIssue>) {
        let mut rule = |holds: bool, key: &str, text: &str| {
            if !holds {
                issues.push(ConfigIssue {
                    key: key.to_owned(),
                    problem: format!("breaks the joint rule {text}"),
                });
            }
        };
        // Section 24, the four bullets of "Valid ranges", in order.
        rule(
            self.sal_min <= self.sal_win,
            "sal_min",
            "SAL_MIN <= SAL_WIN",
        );
        rule(
            0.0 <= self.sal_down && self.sal_down < self.sal_up && self.sal_up <= 1.0,
            "sal_down",
            "0 <= SAL_DOWN < SAL_UP <= 1",
        );
        rule(
            0.0 < self.f_work
                && self.f_work < self.f_gist
                && self.f_gist < self.f_stub
                && self.f_stub < 1.0,
            "f_work",
            "0 < F_WORK < F_GIST < F_STUB < 1",
        );
        rule(
            0.0 < self.h_min && self.h_min <= self.h && self.h <= self.h_max,
            "h_min",
            "0 < H_MIN <= H <= H_MAX",
        );
        rule(
            self.line_max <= self.allow_point && self.allow_point <= self.allow_prompt,
            "line_max",
            "LINE_MAX <= ALLOW_POINT <= ALLOW_PROMPT",
        );
        rule(
            0.0 < self.near_query
                && self.near_query <= self.near_call
                && self.near_call <= self.sit_reuse
                && self.sit_reuse <= 1.0,
            "near_query",
            "0 < NEAR_QUERY <= NEAR_CALL <= SIT_REUSE <= 1",
        );
        rule(
            self.near_call <= self.exact_near && self.exact_near <= 1.0,
            "exact_near",
            "NEAR_CALL <= EXACT_NEAR <= 1",
        );
    }

    fn check_other_keys(&self, issues: &mut Vec<ConfigIssue>) {
        let mut wrong = |key: &str, problem: &str| {
            issues.push(ConfigIssue {
                key: key.to_owned(),
                problem: problem.to_owned(),
            });
        };
        if let MeaningSetting::Server {
            address,
            model,
            key_env,
        } = &self.meaning
        {
            if address.trim().is_empty() {
                wrong("meaning", "a server needs an address");
            }
            if model.trim().is_empty() {
                wrong("meaning", "a server needs a model name");
            }
            if key_env.as_deref().is_some_and(|k| k.trim().is_empty()) {
                wrong(
                    "meaning",
                    "key_env, when given, names an environment variable",
                );
            }
        }
        let empty_text = |items: &[String]| items.iter().any(|s| s.trim().is_empty());
        if empty_text(&self.allowed_folders) {
            wrong("allowed_folders", "a folder is empty text");
        }
        if empty_text(&self.kept_folders) {
            wrong("kept_folders", "a folder is empty text");
        }
        if empty_text(&self.store_paths) {
            wrong("store_paths", "a path is empty text");
        }
        if !self.store_paths.is_empty()
            && u64::try_from(self.store_paths.len()).ok() != Some(self.store_shards)
        {
            wrong(
                "store_paths",
                "there must be one path for each of the `store_shards` shards",
            );
        }
        if self.context_strip.iter().any(String::is_empty) {
            wrong("context_strip", "a text to strip is empty");
        }
        if empty_text(&self.command_tools) {
            wrong("command_tools", "a tool name is empty text");
        }
        if empty_text(&self.notice_prefixes) {
            wrong("notice_prefixes", "a prefix is empty text");
        }
        for (tool, names) in &self.path_args {
            if tool.trim().is_empty() || empty_text(names) {
                wrong("path_args", "a tool name or an argument name is empty text");
            }
        }
        if self
            .idle_command
            .as_deref()
            .is_some_and(|c| c.trim().is_empty())
        {
            wrong("idle_command", "the command is empty text");
        }
    }

    /// The names of the path arguments of a tool: the tool's own entry in
    /// `path_args`, or the entry for [`ANY_TOOL`], or none.
    pub fn path_args_of(&self, tool: &str) -> &[String] {
        self.path_args
            .get(tool)
            .or_else(|| self.path_args.get(ANY_TOOL))
            .map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defaults, to be changed field by field in a test.
    fn defaults() -> Config {
        Config::default()
    }

    fn issues_of(config: &Config) -> Vec<ConfigIssue> {
        config.validate().err().unwrap_or_default()
    }

    fn has_issue(config: &Config, key: &str) -> bool {
        issues_of(config).iter().any(|i| i.key == key)
    }

    fn breaks_rule(config: &Config, rule: &str) -> bool {
        issues_of(config).iter().any(|i| i.problem.contains(rule))
    }

    /// The defaults of section 24, written out a second time from the
    /// specification, so that a changed default fails here.
    const DEFAULTS: &[(&str, f64)] = &[
        ("n_round", 10.0),
        ("t_calls", 30.0),
        ("rate_win", 50.0),
        ("r_max", 3.0),
        ("na_fade", 3.0),
        ("told_again", 3.0),
        ("batch", 3.0),
        ("look_back", 6.0),
        ("lease", 5.0),
        ("rest", 5.0),
        ("recent", 3.0),
        ("s0", 1.0),
        ("x", 5.0),
        ("a_idle", 1.0),
        ("e_pulse", 1.0),
        ("rescue_quiet", 10.0),
        ("meaning_charge", 0.5),
        ("h", 1.0),
        ("h_min", 0.5),
        ("h_max", 3.0),
        ("h_up", 0.1),
        ("h_down", 0.01),
        ("f_work", 0.25),
        ("f_gist", 0.50),
        ("f_stub", 0.75),
        ("gamma", 1.0),
        ("trace_life", 500.0),
        ("allow_prompt", 800.0),
        ("allow_point", 400.0),
        ("line_max", 200.0),
        ("ring_max", 2.0),
        ("ring1_front", 16.0),
        ("sit_k", 3.0),
        ("cal_pct", 95.0),
        ("cal_min_gap", 0.05),
        ("near_call", 0.5),
        ("sit_reuse", 0.75),
        ("near_alike", 0.75),
        ("near_query", 0.25),
        ("exact_near", 0.75),
        ("id_min", 3.0),
        ("id_digits", 3.0),
        ("ctx_input", 2000.0),
        ("ctx_action", 300.0),
        ("ctx_actions", 8.0),
        ("sit_min_words", 4.0),
        ("alike_k", 4.0),
        ("chunk_max", 1500.0),
        ("embed_batch", 64.0),
        ("embed_timeout", 800.0),
        ("embed_timeout_bulk", 10_000.0),
        ("meaning_check", 50.0),
        ("query_page", 10.0),
        ("cover_picks", 5.0),
        ("cover_min", 0.2),
        ("idle_b", 24.0),
        ("idle_every", 1.0),
        ("v_min", 8.0),
        ("v_margin", 0.20),
        ("v_z", 3.0),
        ("sal_win", 10.0),
        ("sal_min", 5.0),
        ("sal_up", 0.4),
        ("sal_down", 0.1),
        ("gist_max", 200.0),
        ("why_max", 200.0),
        ("body_max", 20_000.0),
        ("triggers_max", 16.0),
        ("doc_max", 10_485_760.0),
        ("req_max", 1_048_576.0),
        ("regex_max", 500.0),
        ("scope_name_max", 64.0),
        ("stack_max", 4.0),
        ("scope_k", 3.0),
        ("health_win", 100.0),
        ("unmeasured_warn", 0.5),
        ("store_retry", 8.0),
        ("store_shards", 4.0),
        ("store_batch", 200.0),
        ("stale_after", 86_400_000.0),
        ("backup_every", 50.0),
        ("backup_keep", 5.0),
        ("serve_wait", 60_000.0),
        ("serve_idle", 600_000.0),
        ("hook_deadline", 1_500.0),
    ];

    #[test]
    fn r24_every_default_is_the_chosen_value() {
        let config = Config::default();
        for (name, expected) in DEFAULTS {
            assert_eq!(config.value(name), Some(*expected), "{name}");
        }
        let specs = value_specs();
        assert_eq!(specs.len(), DEFAULTS.len(), "a key with no stated default");
        for spec in &specs {
            let (_, expected) = DEFAULTS
                .iter()
                .find(|(n, _)| *n == spec.name)
                .unwrap_or_else(|| panic!("{} has no stated default", spec.name));
            assert_eq!(spec.default, *expected, "{}", spec.name);
        }
    }

    #[test]
    fn r24_the_values_fixed_by_the_release_are_as_chosen() {
        assert_eq!(CAL_PAIRS, 256);
        assert_eq!(BUILTIN_TABLE, "potion-base-8M");
        assert_eq!(BUILTIN_DIMENSIONS, 256);
        assert_eq!(STOP_LIST_WORDS, 150);
        assert_eq!(IDLE_SHARE_A, (1, 3));
        assert_eq!(IDLE_SHARE_B, (1, 6));
        assert_eq!(IDLE_SHARE_PAIRS, (1, 4));
        assert_eq!((LARGE_STORE_VECTORS, LARGE_STORE_POINT_MS), (100_000, 100));
    }

    #[test]
    fn r24_the_defaults_are_a_valid_configuration() {
        assert_eq!(Config::default().validate(), Ok(()));
    }

    #[test]
    fn r24_every_value_is_refused_just_outside_its_range() {
        let mut checked_low = 0;
        let mut checked_high = 0;
        for spec in value_specs() {
            let too_low = match spec.min {
                Bound::Included(m) if spec.whole && m >= 1.0 => Some(m - 1.0),
                // A whole key is never negative, so nothing lies below 0.
                Bound::Included(_) if spec.whole => None,
                Bound::Included(m) => Some(m - 1e-9),
                Bound::Excluded(m) => Some(m),
                Bound::Unbounded => None,
            };
            if let Some(v) = too_low {
                let mut config = defaults();
                config
                    .set_value(spec.name, v)
                    .expect("a value the key can hold");
                assert!(
                    has_issue(&config, spec.name),
                    "{} = {v} was accepted",
                    spec.name
                );
                checked_low += 1;
            }
            let too_high = match spec.max {
                Bound::Included(m) if spec.whole => Some(m + 1.0),
                Bound::Included(m) => Some(m + 1e-9),
                Bound::Excluded(m) => Some(m),
                Bound::Unbounded => None,
            };
            if let Some(v) = too_high {
                let mut config = defaults();
                config
                    .set_value(spec.name, v)
                    .expect("a value the key can hold");
                assert!(
                    has_issue(&config, spec.name),
                    "{} = {v} was accepted",
                    spec.name
                );
                checked_high += 1;
            }
            assert!(
                spec.allows(spec.default),
                "{}: the default is outside its own range",
                spec.name
            );
        }
        // Every key has a lower bound; only whole keys that may be 0 have
        // nothing below it to try.
        assert!(checked_low >= 70, "{checked_low}");
        assert!(checked_high >= 15, "{checked_high}");
    }

    #[test]
    fn r24_every_value_is_accepted_at_an_inclusive_edge() {
        for spec in value_specs() {
            if let Bound::Included(m) = spec.min {
                assert!(spec.allows(m), "{} at its least value", spec.name);
            }
            if let Bound::Included(m) = spec.max {
                assert!(spec.allows(m), "{} at its greatest value", spec.name);
            }
            if let Bound::Excluded(m) = spec.min {
                assert!(!spec.allows(m), "{} at its excluded bound", spec.name);
            }
            if let Bound::Excluded(m) = spec.max {
                assert!(!spec.allows(m), "{} at its excluded bound", spec.name);
            }
        }
    }

    #[test]
    fn r24_a_value_that_is_not_finite_is_refused() {
        let mut config = defaults();
        config.s0 = f64::NAN;
        assert!(has_issue(&config, "s0"));
        config.s0 = f64::INFINITY;
        assert!(has_issue(&config, "s0"));
        assert!(config.set_value("s0", f64::NAN).is_err());
        assert!(config.set_value("n_round", 2.5).is_err());
        assert!(config.set_value("n_round", -1.0).is_err());
        assert!(config.set_value("no_such_key", 1.0).is_err());
    }

    #[test]
    fn r24_1_sal_min_must_not_exceed_sal_win() {
        let rule = "SAL_MIN <= SAL_WIN";
        let mut config = defaults();
        config.sal_min = 10;
        config.sal_win = 10;
        assert!(!breaks_rule(&config, rule));
        config.sal_min = 11;
        assert!(breaks_rule(&config, rule));
    }

    #[test]
    fn r24_1_sal_down_must_be_below_sal_up() {
        let rule = "0 <= SAL_DOWN < SAL_UP <= 1";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.sal_down = 0.4;
        config.sal_up = 0.4;
        assert!(breaks_rule(&config, rule), "equal is not below");
        config.sal_down = 0.5;
        assert!(breaks_rule(&config, rule));
        config.sal_down = 0.0;
        config.sal_up = 1.0;
        assert!(!breaks_rule(&config, rule), "the edges are allowed");
    }

    #[test]
    fn r24_2_the_lines_below_the_horizon_must_rise_in_order() {
        let rule = "0 < F_WORK < F_GIST < F_STUB < 1";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.f_gist = config.f_work;
        assert!(breaks_rule(&config, rule), "equal lines are refused");
        config = defaults();
        config.f_stub = 0.4;
        assert!(breaks_rule(&config, rule));
        config = defaults();
        config.f_work = 0.6;
        assert!(breaks_rule(&config, rule));
    }

    #[test]
    fn r24_2_the_starting_horizon_must_lie_within_its_bounds() {
        let rule = "0 < H_MIN <= H <= H_MAX";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.h = 0.4;
        assert!(breaks_rule(&config, rule), "H below H_MIN");
        config.h = 3.5;
        assert!(breaks_rule(&config, rule), "H above H_MAX");
        config.h = 0.5;
        assert!(!breaks_rule(&config, rule), "H at H_MIN");
        config.h = 3.0;
        assert!(!breaks_rule(&config, rule), "H at H_MAX");
        config.h_min = 3.5;
        assert!(breaks_rule(&config, rule), "H_MIN above H_MAX");
    }

    #[test]
    fn r24_3_a_line_must_fit_the_allowance_at_a_point_and_that_the_one_at_the_prompt() {
        let rule = "LINE_MAX <= ALLOW_POINT <= ALLOW_PROMPT";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.line_max = 401;
        assert!(breaks_rule(&config, rule));
        config = defaults();
        config.allow_point = 801;
        assert!(breaks_rule(&config, rule));
        config.allow_point = 800;
        config.line_max = 800;
        assert!(!breaks_rule(&config, rule), "equal sizes are allowed");
    }

    #[test]
    fn r24_4_the_nearness_lines_must_rise_in_order() {
        let rule = "0 < NEAR_QUERY <= NEAR_CALL <= SIT_REUSE <= 1";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.near_query = 0.6;
        assert!(breaks_rule(&config, rule), "NEAR_QUERY above NEAR_CALL");
        config = defaults();
        config.sit_reuse = 0.4;
        assert!(breaks_rule(&config, rule), "SIT_REUSE below NEAR_CALL");
        config = defaults();
        config.near_query = 0.5;
        config.sit_reuse = 0.5;
        assert!(!breaks_rule(&config, rule), "equal lines are allowed");
    }

    #[test]
    fn r24_4_exact_words_must_count_as_at_least_a_call() {
        let rule = "NEAR_CALL <= EXACT_NEAR <= 1";
        let mut config = defaults();
        assert!(!breaks_rule(&config, rule));
        config.exact_near = 0.4;
        assert!(breaks_rule(&config, rule));
        config.exact_near = 0.5;
        assert!(!breaks_rule(&config, rule));
    }

    #[test]
    fn r30_4_1_a_key_that_is_absent_takes_its_default() {
        let config: Config = serde_json::from_str(r#"{"n_round": 1, "meaning": "none"}"#).unwrap();
        assert_eq!(config.n_round, 1);
        assert_eq!(config.meaning, MeaningSetting::None);
        let rest = Config {
            n_round: 10,
            meaning: MeaningSetting::Builtin,
            ..config
        };
        assert_eq!(rest, Config::default());
        let empty: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Config::default());
    }

    #[test]
    fn r30_4_a_key_the_program_does_not_know_is_refused() {
        assert!(serde_json::from_str::<Config>(r#"{"n_rounds": 1}"#).is_err());
        assert!(serde_json::from_str::<Config>(r#"{"n_round": -1}"#).is_err());
        assert!(serde_json::from_str::<Config>(r#"{"n_round": 1.5}"#).is_err());
    }

    #[test]
    fn r30_4_the_other_keys_have_the_stated_defaults() {
        let config = Config::default();
        assert!(
            config.allowed_folders.is_empty(),
            "the session's working folder"
        );
        assert!(config.kept_folders.is_empty());
        assert!(config.context_strip.is_empty());
        assert_eq!(
            config.path_args_of("Read"),
            ["file_path", "path", "notebook_path"]
        );
        assert_eq!(config.meaning, MeaningSetting::Builtin);
        assert_eq!(config.attention_method, AttentionSetting::Auto);
        assert_eq!(config.reports, ReportsSetting::EachCall);
        assert_eq!(config.idle_command, None);
        assert_eq!(config.engine, EngineSetting::Sqlite);
        assert_eq!(config.store_sync, StoreSyncSetting::Full);
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(json["meaning"], "builtin");
        assert_eq!(json["attention_method"], "auto");
        assert_eq!(json["reports"], "each_call");
        assert_eq!(json["engine"], "sqlite");
        assert_eq!(json["store_sync"], "full");
    }

    #[test]
    fn r30_4_a_tool_s_own_path_arguments_replace_the_general_ones() {
        let mut config = defaults();
        config
            .path_args
            .insert("Move".to_owned(), vec!["from".to_owned(), "to".to_owned()]);
        assert_eq!(config.path_args_of("Move"), ["from", "to"]);
        assert_eq!(
            config.path_args_of("Read"),
            ["file_path", "path", "notebook_path"]
        );
        config.path_args.remove(ANY_TOOL);
        assert!(config.path_args_of("Read").is_empty());
    }

    #[test]
    fn r6_1_a_server_is_configured_with_an_address_a_model_and_a_key_variable() {
        let json = r#"{"meaning": {"server": {"address": "http://127.0.0.1:9/v1/embeddings", "model": "m"}}}"#;
        let config: Config = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.meaning,
            MeaningSetting::Server {
                address: "http://127.0.0.1:9/v1/embeddings".into(),
                model: "m".into(),
                key_env: None,
            }
        );
        assert_eq!(config.validate(), Ok(()));
        let mut no_address = config.clone();
        no_address.meaning = MeaningSetting::Server {
            address: " ".into(),
            model: "m".into(),
            key_env: None,
        };
        assert!(has_issue(&no_address, "meaning"), "no address is built in");
    }

    #[test]
    fn a_configuration_reads_back_as_written() {
        let mut config = defaults();
        config.kept_folders = vec!["docs".into()];
        config.idle_command = Some("run-idle".into());
        config.h = 1.5;
        let json = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), config);
    }

    #[test]
    fn validate_reports_every_issue_and_not_only_the_first() {
        let mut config = defaults();
        config.n_round = 0;
        config.cover_min = 1.0;
        config.idle_command = Some(String::new());
        let keys: Vec<_> = issues_of(&config).into_iter().map(|i| i.key).collect();
        assert!(keys.contains(&"n_round".to_owned()));
        assert!(keys.contains(&"cover_min".to_owned()));
        assert!(keys.contains(&"idle_command".to_owned()));
    }
}
