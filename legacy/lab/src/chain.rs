// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! A chain: one run of one case in one memory condition. This module owns
//! the two folders of a chain and everything kept in them.
//!
//! The working folder `<home>/w/<name>/` is what the model sees: the wrapper
//! script `lab`, and in the flat condition `notes.md`.
//!
//! The state folder `<home>/s/<name>/` is hidden from the model:
//!
//! | File | Holds |
//! |---|---|
//! | `chain.txt` | name, case, condition, seed, transcripts folder |
//! | `rounds.tsv` | one line per opened round |
//! | `world.state` | the world's saved state |
//! | `engine.store` | the rules engine's store (system condition) |
//! | `elements.tsv`, `cues.txt` | the text of the elements; the cue words by number |
//! | `log.tsv` | every `./lab` command, in order |
//! | `round-<k>.begin.txt` | what `begin` printed for round k |
//! | `round-<k>.result.txt` | the measurement of round k, written when it is closed |
//! | `occasions.tsv` | one record per occasion (rules.md section 13) |
//! | `notes.r<k>.md` | the notes file as round k left it (flat condition) |
//! | `stray/` | files a model left in the working folder that are not its memory |

use crate::rng::{hash, Rng};
use crate::util::{esc, now_ms, read_file, slashed, unesc, word_set, write_file};
use drain_core::{Engine, Kind, Params};
use lab_world::State;
use std::path::{Path, PathBuf};

pub const DEFAULT_HOME: &str = "C:/Users/mike/AppData/Local/Temp/claude/s/088881249954/scratchpad/lab";
pub const PROJECT: &str = "C:/Users/mike/AppData/Local/Claude-Data/claude_pzs8sxrjxfjjc/scratch-workspaces/8dcf8891-d0f3-4266-8230-8bded2bf5ee7/10e02961-1dbc-47a6-964c-2a30b80ce19c/scratch-2026-12-15-144ed3";

/// Where things are. `from_env` gives the real places; a test makes its own.
#[derive(Clone, Debug)]
pub struct Ctx {
    /// Holds `w/` (working folders) and `s/` (state folders).
    pub home: PathBuf,
    /// Where `live-results.tsv` and `live-results.txt` are written.
    pub results_dir: PathBuf,
    /// The project sources, which a model instance must not read.
    pub project: PathBuf,
    /// The lab binary the wrapper script calls.
    pub exe: PathBuf,
}

impl Ctx {
    /// `LAB_HOME` and `LAB_RESULTS` replace the two folders; they exist for
    /// the tests and for the wrapper script, which passes `LAB_HOME` on.
    pub fn from_env() -> Ctx {
        let var = |k: &str, d: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| d.to_string());
        Ctx {
            home: PathBuf::from(var("LAB_HOME", DEFAULT_HOME)),
            results_dir: PathBuf::from(var("LAB_RESULTS", PROJECT)),
            project: PathBuf::from(PROJECT),
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("lab")),
        }
    }

    pub fn work_dir(&self, name: &str) -> PathBuf {
        self.home.join("w").join(name)
    }

    pub fn state_dir(&self, name: &str) -> PathBuf {
        self.home.join("s").join(name)
    }

    /// The names of all chains, sorted.
    pub fn chain_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.home.join("s")) {
            for e in rd.flatten() {
                if e.path().join("chain.txt").is_file() {
                    if let Some(n) = e.file_name().to_str() {
                        out.push(n.to_string());
                    }
                }
            }
        }
        out.sort();
        out
    }
}

/// The memory condition of a chain (live-test.md section 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    /// Nothing carries over.
    None,
    /// One notes file, printed whole at the start of each round.
    Flat,
    /// The memory system: elements, cues and ties, surfacing, the fade tool.
    System,
}

impl Cond {
    /// THE PLACE FOR FURTHER CONDITIONS. `library` (the notes file and a
    /// kept folder of documents) and the system with one part off (no fade
    /// tool, no idle pass, no unprompted surfacing) are named here so that
    /// asking for one says what is missing. Each needs an arm here, in
    /// `as_str`, in `create` (what to seed), in `model::memory_block` (what
    /// `begin` prints) and in `model::commands_text` (what is offered).
    pub fn parse(s: &str) -> Result<Cond, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Cond::None),
            "flat" => Ok(Cond::Flat),
            "system" => Ok(Cond::System),
            "library" | "flat-library" | "system-no-fade" | "system-no-idle" | "system-no-surfacing" => {
                Err(format!("condition '{s}' is specified (live-test.md section 4) but not built yet; built: none, flat, system"))
            }
            _ => Err(format!("unknown condition '{s}'; built: none, flat, system")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Cond::None => "none",
            Cond::Flat => "flat",
            Cond::System => "system",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    pub name: String,
    pub case: u32,
    pub cond: Cond,
    pub seed: u64,
    /// The folder under which the model instances' transcripts appear.
    pub transcripts: PathBuf,
    /// Drawn when the chain is made, so that a chain made again under an old
    /// name does not share round tokens with the old one.
    pub nonce: u64,
    pub created_ms: u64,
}

impl Chain {
    /// The token of a round: given to the model instance in its instructions,
    /// unique to the round, and how the round's transcript is found.
    pub fn token(&self, round: u32) -> String {
        let h = hash(self.name.as_bytes(), &[self.seed, self.nonce, u64::from(self.case), u64::from(round)]);
        format!("rt{:012x}", h & 0xFFFF_FFFF_FFFF)
    }

    pub fn rounds(&self) -> u32 {
        lab_world::rounds(self.case).unwrap_or(0)
    }
}

/// One opened round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundRec {
    pub round: u32,
    pub token: String,
    pub opened_ms: u64,
    /// `worse`, `usual` or `better`, once the model has run `./lab end`.
    pub rating: Option<String>,
    pub ended_ms: u64,
    pub closed: bool,
    /// Closed with a measurement from a transcript.
    pub measured: bool,
    /// Characters of memory that `begin` printed.
    pub mem_chars: usize,
    /// System condition: the elements offered, as `id:showing` joined by commas.
    pub offered: String,
    /// System condition: further elements that matched and were not offered.
    pub pending: usize,
    /// Files found in the working folder when the round opened that are not
    /// the chain's memory. They were moved to the state folder.
    pub stray: usize,
}

/// The text of one element. The engine holds the numbers; the index in
/// `Store::elems` is the engine's id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elem {
    pub id: usize,
    /// `fact`, `commitment`, `procedure` or `caution`.
    pub kind: String,
    /// `start` (the case's starting memory), `written` or `revised`.
    pub origin: String,
    /// The round it was made in; 0 for the starting memory.
    pub round: u32,
    /// The one line that is offered.
    pub text: String,
    /// The words it is cued on: matched against the task text and against
    /// search words.
    pub cues: Vec<String>,
    /// Words that occur in a world command that carries the element out.
    /// Only the starting memory has them.
    pub action: Vec<String>,
    pub body: String,
    pub reason: String,
    pub sources: Vec<usize>,
    /// The last non-empty note given with a response (rules.md section 3).
    pub last_note: String,
}

impl Elem {
    /// The words that, in a `./lab world` command, mean a step operates on
    /// this element: its action words if it has any, otherwise its cue words.
    ///
    /// ASSUMED: the eight starting elements of cases 1 to 4 share their three
    /// cue words, and every `publish` command contains one of them, so cue
    /// words would give each of the eight an equal part of every publishing
    /// step. The world gives each a word of its own (the method's name) "for
    /// attributing a step to one element"; that word is used in their place.
    pub fn command_words(&self) -> &[String] {
        if self.action.is_empty() {
            &self.cues
        } else {
            &self.action
        }
    }
}

/// One `./lab` command as it was run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub seq: u64,
    pub round: u32,
    pub ms: u64,
    /// `begin`, `world`, `end` or `mem`.
    pub verb: String,
    pub ok: bool,
    /// `key=value` pairs joined by `;`: what the command did.
    pub info: String,
    pub args: Vec<String>,
}

impl LogEntry {
    pub fn info(&self, key: &str) -> Option<&str> {
        self.info.split(';').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
    }
}

pub fn kind_of(s: &str) -> Option<Kind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "fact" => Some(Kind::Fact),
        "commitment" => Some(Kind::Commitment),
        "procedure" => Some(Kind::Procedure),
        "caution" => Some(Kind::Caution),
        _ => None,
    }
}

/// Holds the chain's lock for as long as it lives. Two `./lab` commands of
/// one chain (a model may send two in one message) take turns.
struct Lock(PathBuf);

impl Lock {
    fn acquire(dir: &Path) -> Result<Lock, String> {
        let p = dir.join("lock");
        for _ in 0..1200 {
            match std::fs::create_dir(&p) {
                Ok(()) => return Ok(Lock(p)),
                Err(_) => {
                    // A lock left by a command that died.
                    let stale = std::fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .map_or(false, |d| d.as_secs() > 60);
                    if stale {
                        let _ = std::fs::remove_dir(&p);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
        Err(format!("the chain is busy: {} is held", slashed(&p)))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Everything of a chain, loaded. Opening it takes the chain's lock.
pub struct Store {
    pub work: PathBuf,
    pub dir: PathBuf,
    pub chain: Chain,
    pub rounds: Vec<RoundRec>,
    pub elems: Vec<Elem>,
    /// Cue words; a word's index is its cue number in the engine.
    pub vocab: Vec<String>,
    pub world: State,
    /// `Some` in the system condition.
    pub engine: Option<Engine>,
    pub log: Vec<LogEntry>,
    log_saved: usize,
    _lock: Lock,
}

const CHAIN_HEADER: &str = "lab chain 1";

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 40 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("chain name '{name}' must be 1 to 40 letters, digits, '-' or '_'"));
    }
    Ok(())
}

fn chain_text(c: &Chain) -> String {
    format!(
        "{CHAIN_HEADER}\nname={}\ncase={}\ncond={}\nseed={}\ntranscripts={}\nnonce={}\ncreated_ms={}\n",
        c.name,
        c.case,
        c.cond.as_str(),
        c.seed,
        slashed(&c.transcripts),
        c.nonce,
        c.created_ms
    )
}

fn chain_from(text: &str) -> Result<Chain, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(CHAIN_HEADER) {
        return Err(format!("not a chain file: the first line must be '{CHAIN_HEADER}'"));
    }
    let get = |key: &str| -> Result<String, String> {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim().to_string())
            .ok_or_else(|| format!("chain file: no '{key}'"))
    };
    let num = |key: &str| -> Result<u64, String> { get(key)?.parse::<u64>().map_err(|_| format!("chain file: '{key}' is not a number")) };
    Ok(Chain {
        name: get("name")?,
        case: num("case")? as u32,
        cond: Cond::parse(&get("cond")?)?,
        seed: num("seed")?,
        transcripts: PathBuf::from(get("transcripts")?),
        nonce: num("nonce")?,
        created_ms: num("created_ms")?,
    })
}

fn rounds_text(rounds: &[RoundRec]) -> String {
    let mut s = String::new();
    for r in rounds {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            r.round,
            r.token,
            r.opened_ms,
            r.rating.as_deref().unwrap_or("-"),
            r.ended_ms,
            u8::from(r.closed),
            u8::from(r.measured),
            r.mem_chars,
            if r.offered.is_empty() { "-" } else { &r.offered },
            r.pending,
            r.stray
        ));
    }
    s
}

fn rounds_from(text: &str) -> Result<Vec<RoundRec>, String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 11 {
            return Err(format!("rounds file: a line has {} fields, not 11", f.len()));
        }
        let n = |k: usize| f[k].parse::<u64>().map_err(|_| format!("rounds file: bad number '{}'", f[k]));
        out.push(RoundRec {
            round: n(0)? as u32,
            token: f[1].to_string(),
            opened_ms: n(2)?,
            rating: if f[3] == "-" { None } else { Some(f[3].to_string()) },
            ended_ms: n(4)?,
            closed: f[5] == "1",
            measured: f[6] == "1",
            mem_chars: n(7)? as usize,
            offered: if f[8] == "-" { String::new() } else { f[8].to_string() },
            pending: n(9)? as usize,
            stray: n(10)? as usize,
        });
    }
    Ok(out)
}

fn elems_text(elems: &[Elem]) -> String {
    let mut s = String::new();
    for e in elems {
        let ids: Vec<String> = e.sources.iter().map(|i| i.to_string()).collect();
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            e.id,
            e.kind,
            e.origin,
            e.round,
            esc(&e.text),
            e.cues.join(" "),
            e.action.join(" "),
            esc(&e.body),
            esc(&e.reason),
            ids.join(" "),
            esc(&e.last_note)
        ));
    }
    s
}

fn elems_from(text: &str) -> Result<Vec<Elem>, String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 11 {
            return Err(format!("elements file: a line has {} fields, not 11", f.len()));
        }
        let list = |s: &str| s.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<String>>();
        let id = f[0].parse::<usize>().map_err(|_| "elements file: bad id".to_string())?;
        if id != out.len() {
            return Err(format!("elements file: id {id} out of order"));
        }
        out.push(Elem {
            id,
            kind: f[1].to_string(),
            origin: f[2].to_string(),
            round: f[3].parse().map_err(|_| "elements file: bad round".to_string())?,
            text: unesc(f[4]),
            cues: list(f[5]),
            action: list(f[6]),
            body: unesc(f[7]),
            reason: unesc(f[8]),
            sources: list(f[9]).iter().filter_map(|s| s.parse().ok()).collect(),
            last_note: unesc(f[10]),
        });
    }
    Ok(out)
}

fn log_line(e: &LogEntry) -> String {
    let mut s = format!("{}\t{}\t{}\t{}\t{}\t{}", e.seq, e.round, e.ms, e.verb, u8::from(e.ok), esc(&e.info));
    for a in &e.args {
        s.push('\t');
        s.push_str(&esc(a));
    }
    s.push('\n');
    s
}

fn log_from(text: &str) -> Result<Vec<LogEntry>, String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            return Err("log file: a line is too short".to_string());
        }
        let n = |k: usize| f[k].parse::<u64>().map_err(|_| format!("log file: bad number '{}'", f[k]));
        out.push(LogEntry {
            seq: n(0)?,
            round: n(1)? as u32,
            ms: n(2)?,
            verb: f[3].to_string(),
            ok: f[4] == "1",
            info: unesc(f[5]),
            args: f[6..].iter().map(|a| unesc(a)).collect(),
        });
    }
    Ok(out)
}

/// The chosen values of the engine for the live test: section 14 with one
/// round to a period. THE PLACE FOR A PART SWITCHED OFF: a condition that
/// changes a chosen value sets it here.
pub fn params() -> Params {
    Params::per_round()
}

/// The topic shared by the starting elements of a case: they are choices for
/// one circumstance (rules.md section 3, neighbours).
const START_TOPIC: u32 = 1;

/// The starting memory of a case in the system condition: the world's
/// elements with strength, `prune_weight` and ties drawn from the seed.
///
/// The draws are chosen ranges, not measurements: strength in [0, 2 * S0),
/// `prune_weight` in [0, F_WORK * H) (inside work), and each tie in
/// [T0, 2 * T0) (a candidate on each of its cues).
pub fn seed_memory(case: u32, seed: u64) -> (Engine, Vec<Elem>, Vec<String>) {
    let p = params();
    let mut engine = Engine::new(p);
    let mut vocab: Vec<String> = Vec::new();
    let mut elems: Vec<Elem> = Vec::new();
    let mut rng = Rng::new(hash(b"starting weights", &[seed, u64::from(case)]));
    for w in lab_world::starting_memory(case, seed) {
        let cues: Vec<String> = word_set(&w.cues.join(" "));
        let mut ids: Vec<u32> = Vec::new();
        for c in &cues {
            let k = match vocab.iter().position(|v| v == c) {
                Some(k) => k,
                None => {
                    vocab.push(c.clone());
                    vocab.len() - 1
                }
            };
            ids.push(k as u32);
        }
        let kind = kind_of(&w.kind).unwrap_or(Kind::Fact);
        let id = engine.add_item(kind, Some(START_TOPIC), &ids);
        let strength = 2.0 * p.s0 * rng.unit();
        let prune = engine.work_limit() * rng.unit();
        engine.set_start(id, strength, prune);
        for &c in &ids {
            engine.set_tie(id, c, p.t0 * (1.0 + rng.unit()));
        }
        elems.push(Elem {
            id,
            kind: w.kind.to_ascii_lowercase(),
            origin: "start".to_string(),
            round: 0,
            text: crate::util::one_line(&w.text),
            cues,
            action: word_set(&w.action_words.join(" ")),
            body: String::new(),
            reason: String::new(),
            sources: Vec::new(),
            last_note: String::new(),
        });
    }
    (engine, elems, vocab)
}

/// The order in which the system would first offer the starting elements:
/// every cue matching, no budget. The flat notes file lists them so.
pub fn first_offer_order(engine: &Engine, vocab_len: usize) -> Vec<usize> {
    let cues: Vec<u32> = (0..vocab_len as u32).collect();
    let mut order: Vec<usize> = engine.peek_order(&cues).iter().map(|s| s.id).collect();
    for id in 0..engine.items.len() {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
}

/// The wrapper script the model runs as `./lab`, for Git Bash.
fn wrapper(ctx: &Ctx, name: &str) -> String {
    format!(
        "#!/bin/sh\nLAB_HOME=\"{}\" exec \"{}\" model \"{}\" \"$@\"\n",
        slashed(&ctx.home),
        slashed(&ctx.exe),
        name
    )
}

/// `lab new-chain`: makes the two folders and seeds the starting memory.
/// Returns the working folder.
pub fn create(ctx: &Ctx, name: &str, case: u32, cond: Cond, seed: u64, transcripts: &Path) -> Result<PathBuf, String> {
    check_name(name)?;
    if lab_world::rounds(case).is_none() {
        return Err(format!("case {case} is not built; built: {:?}", lab_world::CASES));
    }
    let (work, dir) = (ctx.work_dir(name), ctx.state_dir(name));
    if work.exists() || dir.exists() {
        return Err(format!("a chain named '{name}' exists already ({}); choose another name", slashed(&dir)));
    }
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot make {}: {e}", slashed(&work)))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", slashed(&dir)))?;
    let created_ms = now_ms();
    let chain = Chain {
        name: name.to_string(),
        case,
        cond,
        seed,
        transcripts: transcripts.to_path_buf(),
        nonce: hash(name.as_bytes(), &[created_ms, u64::from(std::process::id())]),
        created_ms,
    };
    write_file(&dir.join("chain.txt"), &chain_text(&chain))?;
    write_file(&dir.join("rounds.tsv"), "")?;
    write_file(&dir.join("log.tsv"), "")?;
    write_file(&dir.join("world.state"), &State::new(case, seed).save())?;
    // The same draw in both memory conditions, so that the flat file lists
    // the elements in the order the system would first offer them.
    let (engine, elems, vocab) = seed_memory(case, seed);
    match cond {
        Cond::None => {}
        Cond::Flat => {
            let mut notes = String::new();
            for id in first_offer_order(&engine, vocab.len()) {
                notes.push_str(&elems[id].text);
                notes.push('\n');
            }
            std::fs::write(work.join("notes.md"), notes).map_err(|e| format!("cannot write notes.md: {e}"))?;
        }
        Cond::System => {
            engine.save_file(&dir.join("engine.store")).map_err(|e| format!("cannot write the engine store: {e}"))?;
            write_file(&dir.join("elements.tsv"), &elems_text(&elems))?;
            write_file(&dir.join("cues.txt"), &(vocab.join("\n") + if vocab.is_empty() { "" } else { "\n" }))?;
        }
    }
    std::fs::write(work.join("lab"), wrapper(ctx, name)).map_err(|e| format!("cannot write the wrapper script: {e}"))?;
    Ok(work)
}

impl Store {
    pub fn open(ctx: &Ctx, name: &str) -> Result<Store, String> {
        check_name(name)?;
        let dir = ctx.state_dir(name);
        if !dir.join("chain.txt").is_file() {
            return Err(format!("there is no chain named '{name}' under {}", slashed(&ctx.home)));
        }
        let lock = Lock::acquire(&dir)?;
        let chain = chain_from(&read_file(&dir.join("chain.txt"))?)?;
        let rounds = rounds_from(&read_file(&dir.join("rounds.tsv"))?)?;
        let log = log_from(&read_file(&dir.join("log.tsv"))?)?;
        let world = State::load(&read_file(&dir.join("world.state"))?)?;
        let (engine, elems, vocab) = if chain.cond == Cond::System {
            let engine = Engine::load_file(&dir.join("engine.store")).map_err(|e| format!("cannot read the engine store: {e}"))?;
            let elems = elems_from(&read_file(&dir.join("elements.tsv"))?)?;
            if elems.len() != engine.items.len() {
                return Err(format!("the store holds {} elements and {} texts", engine.items.len(), elems.len()));
            }
            let vocab: Vec<String> =
                read_file(&dir.join("cues.txt"))?.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
            (Some(engine), elems, vocab)
        } else {
            (None, Vec::new(), Vec::new())
        };
        Ok(Store {
            work: ctx.work_dir(name),
            dir,
            chain,
            rounds,
            elems,
            vocab,
            world,
            engine,
            log_saved: log.len(),
            log,
            _lock: lock,
        })
    }

    pub fn save(&mut self) -> Result<(), String> {
        write_file(&self.dir.join("rounds.tsv"), &rounds_text(&self.rounds))?;
        write_file(&self.dir.join("world.state"), &self.world.save())?;
        if let Some(engine) = &self.engine {
            engine.save_file(&self.dir.join("engine.store")).map_err(|e| format!("cannot write the engine store: {e}"))?;
            write_file(&self.dir.join("elements.tsv"), &elems_text(&self.elems))?;
            write_file(&self.dir.join("cues.txt"), &(self.vocab.join("\n") + if self.vocab.is_empty() { "" } else { "\n" }))?;
        }
        if self.log_saved < self.log.len() {
            use std::io::Write;
            let p = self.dir.join("log.tsv");
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&p)
                .map_err(|e| format!("cannot write {}: {e}", slashed(&p)))?;
            for e in &self.log[self.log_saved..] {
                f.write_all(log_line(e).as_bytes()).map_err(|e| format!("cannot write {}: {e}", slashed(&p)))?;
            }
            self.log_saved = self.log.len();
        }
        Ok(())
    }

    /// Adds a command to the log. `round` is 0 when no round is open.
    pub fn log(&mut self, verb: &str, ok: bool, info: String, args: &[String]) {
        let round = self.rounds.last().map_or(0, |r| r.round);
        let seq = self.log.last().map_or(1, |e| e.seq + 1);
        self.log.push(LogEntry { seq, round, ms: now_ms(), verb: verb.to_string(), ok, info, args: args.to_vec() });
    }

    /// The round that is open: begun and not yet closed.
    pub fn open_round(&self) -> Option<&RoundRec> {
        self.rounds.last().filter(|r| !r.closed)
    }

    /// The cue number of a word, adding the word if it is new.
    pub fn cue_id(&mut self, word: &str) -> u32 {
        match self.vocab.iter().position(|v| v == word) {
            Some(k) => k as u32,
            None => {
                self.vocab.push(word.to_string());
                (self.vocab.len() - 1) as u32
            }
        }
    }

    /// The cue numbers of the words of a text that are cue words of some
    /// element, each once.
    pub fn known_cues(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for w in word_set(text) {
            if let Some(k) = self.vocab.iter().position(|v| *v == w) {
                out.push(k as u32);
            }
        }
        out
    }

    /// The newest version of the element an id names; `None` if it names
    /// nothing.
    pub fn resolve(&self, id: usize) -> Option<usize> {
        let engine = self.engine.as_ref()?;
        if id < engine.items.len() {
            Some(engine.current(id))
        } else {
            None
        }
    }

    pub fn begin_file(&self, round: u32) -> PathBuf {
        self.dir.join(format!("round-{round}.begin.txt"))
    }

    pub fn result_file(&self, round: u32) -> PathBuf {
        self.dir.join(format!("round-{round}.result.txt"))
    }
}

/// Reads a chain's description and rounds without taking its lock (for the
/// report and for `lab prompt`).
pub fn peek(ctx: &Ctx, name: &str) -> Result<(Chain, Vec<RoundRec>), String> {
    check_name(name)?;
    let dir = ctx.state_dir(name);
    if !dir.join("chain.txt").is_file() {
        return Err(format!("there is no chain named '{name}' under {}", slashed(&ctx.home)));
    }
    Ok((chain_from(&read_file(&dir.join("chain.txt"))?)?, rounds_from(&read_file(&dir.join("rounds.tsv"))?)?))
}
