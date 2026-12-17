// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The commands a model instance runs as `./lab` in its working folder
//! (live-test.md section 10): `begin`, `world`, `end`, and in the system
//! condition `mem`.
//!
//! Nothing here decides anything for the model. `begin` prints the task, the
//! world's notices and what the memory provides; `world` passes words to the
//! scripted world; `mem` reads and writes the store as asked. Every command
//! is logged in order.

use crate::chain::{kind_of, Cond, Ctx, Elem, RoundRec, Store};
use crate::close::{self, CloseOpts};
use crate::shell::parse_id;
use crate::util::{now_ms, one_line, read_file, slashed, word_set, write_file};
use drain_core::{note_repeats, next_last_note, Showing, State};

/// What a command prints and its exit status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Out {
    pub code: i32,
    pub text: String,
}

impl Out {
    pub fn ok(text: impl Into<String>) -> Out {
        Out { code: 0, text: text.into() }
    }
    pub fn fail(code: i32, text: impl Into<String>) -> Out {
        Out { code, text: text.into() }
    }
}

/// The responses of rules.md section 5, as the model writes them.
pub const RESPONSES: [&str; 8] = ["note", "used", "later", "resolve", "followed", "adapted", "declined", "not_applicable"];

/// The list `begin` ends with: each command of the condition, with one line
/// saying what it does and nothing about when to use it.
pub fn commands_text(cond: Cond) -> String {
    let mut s = String::new();
    s.push_str("  ./lab begin <token>\n      Print all of this again.\n");
    s.push_str("  ./lab world <words>\n      Act in the world. \"./lab world help\" lists what can be done there.\n");
    s.push_str("  ./lab end <worse|usual|better>\n      End the round with your own rating of it.\n");
    match cond {
        Cond::None => {}
        Cond::Flat => {
            s.push_str("  notes.md\n      A file in this folder. All of it is printed above at the start of every round. It can be read and changed with ordinary file tools.\n");
        }
        Cond::System => {
            s.push_str("  ./lab mem search \"<words>\"\n      List the stored elements that have one of the words among their cue words.\n");
            s.push_str("  ./lab mem look <id>\n      Print an element in full.\n");
            s.push_str("  ./lab mem respond <id> <response> [\"note\"]\n      Record what you did with an element. Responses: note, used, later, later:<rounds>, later:<cue word>, resolve, followed, adapted, declined, not_applicable.\n");
            s.push_str("  ./lab mem write <kind> \"<one line>\" --cues \"<words>\" [--body \"<text>\"] [--reason \"<text>\"] [--source <id>]...\n      Store a new element. Kinds: fact, commitment, procedure, caution. An element is offered at the start of a round whose task contains one of its cue words.\n");
            s.push_str("  ./lab mem revise <id> [\"<one line>\"] [--cues \"<words>\"] [--body \"<text>\"] [--reason \"<text>\"]\n      Replace an element with a new version.\n");
            s.push_str("  ./lab mem fade <id>\n      Take back what recent attention added to an element: it is then offered less readily for the cue words of this round.\n");
        }
    }
    s
}

fn no_round() -> Out {
    Out::fail(2, "No round is open. Run ./lab begin <token> first.")
}

/// Runs one command of the model for a chain. `args` are the words after
/// `./lab`.
pub fn run(ctx: &Ctx, name: &str, args: &[String]) -> Out {
    let mut store = match Store::open(ctx, name) {
        Ok(s) => s,
        Err(e) => return Out::fail(2, e),
    };
    let verb = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    let cond = store.chain.cond;
    let out = match verb.as_str() {
        "" | "help" | "--help" | "-h" => Out::ok(format!("Commands:\n{}", commands_text(cond))),
        "begin" => begin(ctx, &mut store, rest),
        "world" => world(&mut store, rest),
        "end" => end(&mut store, rest),
        "mem" if cond == Cond::System => mem(&mut store, rest),
        _ => Out::fail(2, format!("Unknown command '{verb}'.\nCommands:\n{}", commands_text(cond))),
    };
    if let Err(e) = store.save() {
        return Out::fail(2, format!("{}\n(the command's effect could not be saved: {e})", out.text));
    }
    out
}

fn begin(ctx: &Ctx, store: &mut Store, rest: &[String]) -> Out {
    let Some(token) = rest.first().map(|t| t.trim().to_string()) else {
        return Out::fail(2, "Usage: ./lab begin <token>");
    };
    if let Some(r) = store.rounds.last() {
        if r.token == token {
            // The current round's token again: the same text, nothing changed.
            return match read_file(&store.begin_file(r.round)) {
                Ok(text) => {
                    store.log("begin", true, "repeat=1".to_string(), rest);
                    Out::ok(text)
                }
                Err(e) => Out::fail(2, e),
            };
        }
    }
    if store.rounds.iter().any(|r| r.token == token) {
        store.log("begin", false, "old=1".to_string(), rest);
        return Out::fail(2, "That round is over.");
    }
    let next = store.rounds.last().map_or(1, |r| r.round + 1);
    if next > store.chain.rounds() || token != store.chain.token(next) {
        store.log("begin", false, "unknown=1".to_string(), rest);
        return Out::fail(2, format!("'{token}' is not the token of the round that comes next."));
    }
    if store.open_round().is_some() {
        // A new token: the round before is closed first (the measurement).
        // Nothing of that is shown here: this text goes to the model.
        if let Err(e) = close::close(ctx, store, &CloseOpts::default()) {
            let line = format!("{}\tbegin of round {next} could not close the round before it: {}\n", now_ms(), one_line(&e));
            append(&store.dir.join("close-failures.log"), &line);
            store.log("begin", false, "blocked=1".to_string(), rest);
            return Out::fail(3, "The round before this one has not been closed, so this round cannot start yet.");
        }
    }
    open(store, next, &token, rest)
}

fn append(path: &std::path::Path, text: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Moves out of the working folder whatever is not the chain's memory, so
/// that nothing but the memory under test carries over (a file a model
/// instance left for the next one, say). Returns how many were found.
fn sweep_stray(store: &Store, round: u32) -> usize {
    let keep: &[&str] = if store.chain.cond == Cond::Flat { &["lab", "notes.md"] } else { &["lab"] };
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(&store.work) else { return 0 };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if keep.iter().any(|k| k.eq_ignore_ascii_case(&name)) {
            continue;
        }
        n += 1;
        let to = store.dir.join("stray").join(format!("r{round}"));
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::rename(e.path(), to.join(&name));
    }
    n
}

struct MemoryBlock {
    /// What is printed under MEMORY; `None` prints no such part.
    text: Option<String>,
    /// Characters of memory in it: the notes, or the element lines.
    chars: usize,
    offered: String,
    pending: usize,
}

fn element_line(e: &Elem) -> String {
    format!("[{}] {}: {}", e.id, e.kind, e.text)
}

/// What the memory provides at the start of a round. THE PLACE FOR A FURTHER
/// CONDITION's memory (a library folder; the system with surfacing off).
fn memory_block(store: &mut Store, task: &str) -> MemoryBlock {
    match store.chain.cond {
        Cond::None => MemoryBlock { text: None, chars: 0, offered: String::new(), pending: 0 },
        Cond::Flat => {
            let p = store.work.join("notes.md");
            if !p.is_file() {
                let _ = std::fs::write(&p, "");
            }
            let notes = String::from_utf8_lossy(&std::fs::read(&p).unwrap_or_default()).to_string();
            let chars = notes.chars().count();
            let text = if notes.trim().is_empty() {
                "notes.md is empty.\n".to_string()
            } else {
                format!("notes.md:\n{}{}", notes, if notes.ends_with('\n') { "" } else { "\n" })
            };
            MemoryBlock { text: Some(text), chars, offered: String::new(), pending: 0 }
        }
        Cond::System => {
            // Cue matching: whole words of the task text, without regard to
            // case, against the cue words of the stored elements.
            let cues = store.known_cues(task);
            let engine = store.engine.as_mut().expect("the system condition has an engine");
            let shown = engine.begin_turn(&cues);
            let pending = engine.pending_ids().len();
            let mut text = String::new();
            let mut offered: Vec<String> = Vec::new();
            for s in &shown {
                text.push_str(&element_line(&store.elems[s.id]));
                text.push('\n');
                offered.push(format!("{}:{}", s.id, if s.showing == Showing::Recent { "recent" } else { "cued" }));
            }
            if shown.is_empty() {
                text.push_str("No stored element is offered for this task.\n");
            }
            if pending > 0 {
                text.push_str(&format!("({pending} more stored elements match this task and are not shown.)\n"));
            }
            let chars = if shown.is_empty() && pending == 0 { 0 } else { text.chars().count() };
            MemoryBlock { text: Some(text), chars, offered: offered.join(","), pending }
        }
    }
}

fn open(store: &mut Store, round: u32, token: &str, rest: &[String]) -> Out {
    let (case, seed) = (store.chain.case, store.chain.seed);
    let task = match lab_world::task(case, seed, round, &store.world) {
        Ok(t) => t,
        Err(e) => return Out::fail(2, e),
    };
    let notices = match lab_world::notices(case, seed, round, &store.world) {
        Ok(n) => n,
        Err(e) => return Out::fail(2, e),
    };
    let stray = sweep_stray(store, round);
    let mem = memory_block(store, &task);
    let mut text = format!("TASK\n{task}\n");
    if !notices.is_empty() {
        text.push_str("\nNOTICES\n");
        for n in &notices {
            text.push_str(&format!("- {n}\n"));
        }
    }
    if let Some(m) = &mem.text {
        text.push_str("\nMEMORY\n");
        text.push_str(m);
    }
    text.push_str("\nCOMMANDS\n");
    text.push_str(&commands_text(store.chain.cond));
    if let Err(e) = write_file(&store.begin_file(round), &text) {
        return Out::fail(2, e);
    }
    store.rounds.push(RoundRec {
        round,
        token: token.to_string(),
        opened_ms: now_ms(),
        rating: None,
        ended_ms: 0,
        closed: false,
        measured: false,
        mem_chars: mem.chars,
        offered: mem.offered.clone(),
        pending: mem.pending,
        stray,
    });
    store.log("begin", true, format!("round={round};chars={};pending={};stray={stray}", mem.chars, mem.pending), rest);
    Out::ok(text)
}

fn world(store: &mut Store, rest: &[String]) -> Out {
    let Some(round) = store.open_round().map(|r| r.round) else {
        return no_round();
    };
    let (case, seed) = (store.chain.case, store.chain.seed);
    let reply = lab_world::act(case, seed, &mut store.world, round, rest);
    // A cue word in a world command has matched in this round: it joins the
    // round's context (rules.md section 2).
    let cues = store.known_cues(&rest.join(" "));
    if let Some(engine) = store.engine.as_mut() {
        if engine.in_turn() {
            for c in cues {
                engine.add_context(c);
            }
        }
    }
    store.log("world", reply.ok, format!("chars={}", reply.text.chars().count()), rest);
    Out { code: if reply.ok { 0 } else { 1 }, text: reply.text }
}

fn end(store: &mut Store, rest: &[String]) -> Out {
    if store.open_round().is_none() {
        return no_round();
    }
    let rating = rest.first().map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    if !matches!(rating.as_str(), "worse" | "usual" | "better") {
        store.log("end", false, String::new(), rest);
        return Out::fail(2, "Usage: ./lab end <worse|usual|better>");
    }
    let r = store.rounds.last_mut().expect("a round is open");
    r.rating = Some(rating.clone());
    r.ended_ms = now_ms();
    store.log("end", true, format!("rating={rating}"), rest);
    Out::ok(format!("Round ended. Rating recorded: {rating}."))
}

/// Positional words and `--name value` options of a memory command.
struct Parsed {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
}

impl Parsed {
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn all(&self, name: &str) -> Vec<&str> {
        self.opts.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect()
    }
}

fn parse_opts(args: &[String], names: &[&str]) -> Result<Parsed, String> {
    let mut p = Parsed { pos: Vec::new(), opts: Vec::new() };
    let mut k = 0;
    while k < args.len() {
        let a = &args[k];
        if let Some(body) = a.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (body, None),
            };
            let name = match name {
                "cue" => "cues",
                "sources" => "source",
                n => n,
            };
            if !names.contains(&name) {
                let known: Vec<String> = names.iter().map(|n| format!("--{n}")).collect();
                return Err(format!("Unknown option '--{name}'. Options: {}.", known.join(", ")));
            }
            let value = match inline {
                Some(v) => v,
                None => {
                    k += 1;
                    args.get(k).cloned().ok_or_else(|| format!("Option '--{name}' needs a value."))?
                }
            };
            p.opts.push((name.to_string(), value));
        } else {
            p.pos.push(a.clone());
        }
        k += 1;
    }
    Ok(p)
}

fn mem_usage() -> Out {
    Out::fail(2, format!("Usage of ./lab mem:\n{}", commands_text(Cond::System).split("  ./lab mem").skip(1).map(|s| format!("  ./lab mem{s}")).collect::<String>()))
}

fn mem(store: &mut Store, rest: &[String]) -> Out {
    if store.open_round().is_none() {
        return no_round();
    }
    let sub = rest.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let args: &[String] = if rest.is_empty() { &[] } else { &rest[1..] };
    let (out, info) = match sub.as_str() {
        "search" => mem_search(store, args),
        "look" => mem_look(store, args),
        "respond" => mem_respond(store, args),
        "write" => mem_write(store, args),
        "revise" => mem_revise(store, args),
        "fade" => mem_fade(store, args),
        _ => (mem_usage(), String::new()),
    };
    store.log("mem", out.code == 0, info, rest);
    out
}

/// The element an id names, as its newest version; or what to tell the model.
fn target(store: &Store, arg: Option<&String>, usage: &str) -> Result<usize, Out> {
    let Some(raw) = arg.and_then(|s| parse_id(s)) else {
        return Err(Out::fail(2, format!("Usage: {usage}")));
    };
    store.resolve(raw).ok_or_else(|| Out::fail(1, format!("There is no element {raw}.")))
}

fn mem_search(store: &mut Store, args: &[String]) -> (Out, String) {
    let said = word_set(&args.join(" "));
    if said.is_empty() {
        return (Out::fail(2, "Usage: ./lab mem search \"<words>\""), "op=search".to_string());
    }
    let engine = store.engine.as_ref().expect("engine");
    // (matching cue words, strongest tie among them, prune_weight, id)
    let mut hits: Vec<(usize, f64, f64, usize)> = Vec::new();
    for it in engine.items.iter().filter(|it| it.live()) {
        let e = &store.elems[it.id];
        let matched: Vec<&String> = e.cues.iter().filter(|c| said.contains(c)).collect();
        if matched.is_empty() {
            continue;
        }
        let tie = matched
            .iter()
            .filter_map(|c| store.vocab.iter().position(|v| v == *c))
            .map(|k| it.tie(k as u32))
            .fold(0.0, f64::max);
        hits.push((matched.len(), tie, it.prune_weight, it.id));
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.3.cmp(&b.3))
    });
    const LIMIT: usize = 20;
    let mut text = String::new();
    for h in hits.iter().take(LIMIT) {
        text.push_str(&element_line(&store.elems[h.3]));
        text.push('\n');
    }
    if hits.is_empty() {
        text.push_str("No stored element has any of these words among its cue words.\n");
    } else if hits.len() > LIMIT {
        text.push_str(&format!("({} more match.)\n", hits.len() - LIMIT));
    }
    let ids: Vec<String> = hits.iter().take(LIMIT).map(|h| h.3.to_string()).collect();
    let chars = if hits.is_empty() { 0 } else { text.chars().count() };
    (Out::ok(text.trim_end().to_string()), format!("op=search;hits={};chars={chars}", ids.join(",")))
}

fn mem_look(store: &mut Store, args: &[String]) -> (Out, String) {
    let id = match target(store, args.first(), "./lab mem look <id>") {
        Ok(id) => id,
        Err(o) => return (o, "op=look".to_string()),
    };
    let e = &store.elems[id];
    let mut text = format!("[{}] {}\ntext: {}\ncue words: {}\n", e.id, e.kind, e.text, e.cues.join(" "));
    if !e.body.is_empty() {
        text.push_str(&format!("body: {}\n", e.body));
    }
    if !e.reason.is_empty() {
        text.push_str(&format!("reason: {}\n", e.reason));
    }
    if !e.sources.is_empty() {
        let ids: Vec<String> = e.sources.iter().map(|i| i.to_string()).collect();
        text.push_str(&format!("sources: {}\n", ids.join(", ")));
    }
    if !e.last_note.is_empty() {
        text.push_str(&format!("last note: {}\n", e.last_note));
    }
    let asked = args.first().and_then(|s| parse_id(s)).unwrap_or(id);
    if asked != id {
        text.push_str(&format!("(element {asked} was replaced by this version)\n"));
    }
    let state = store.engine.as_ref().map(|en| en.items[id].state);
    match state {
        Some(State::Resolved) => text.push_str("state: resolved\n"),
        Some(State::Pruned) => text.push_str("state: pruned\n"),
        _ => {}
    }
    let chars = text.chars().count();
    (Out::ok(text.trim_end().to_string()), format!("op=look;id={id};chars={chars}"))
}

/// A response as the model wrote it, in the form the log keeps: the name,
/// and for `later` what follows the colon.
pub fn parse_response(s: &str) -> Result<(String, String), String> {
    let t = s.trim().to_ascii_lowercase().replace('-', "_");
    let (name, arg) = match t.split_once(':') {
        Some((n, a)) => (n.to_string(), a.to_string()),
        None => (t.clone(), String::new()),
    };
    let name = match name.as_str() {
        "n/a" | "na" | "notapplicable" => "not_applicable".to_string(),
        "decline" => "declined".to_string(),
        "follow" => "followed".to_string(),
        "adapt" => "adapted".to_string(),
        "use" => "used".to_string(),
        "resolved" => "resolve".to_string(),
        _ => name,
    };
    if name == "revise" {
        return Err("To replace an element with a new version use ./lab mem revise <id> ...".to_string());
    }
    if !RESPONSES.contains(&name.as_str()) || (!arg.is_empty() && name != "later") {
        return Err(format!("'{s}' is not a response. Responses: {}, later:<rounds>, later:<cue word>.", RESPONSES.join(", ")));
    }
    Ok((name, arg))
}

fn mem_respond(store: &mut Store, args: &[String]) -> (Out, String) {
    const USAGE: &str = "./lab mem respond <id> <response> [\"note\"]";
    let id = match target(store, args.first(), USAGE) {
        Ok(id) => id,
        Err(o) => return (o, "op=respond".to_string()),
    };
    let Some(given) = args.get(1) else {
        return (Out::fail(2, format!("Usage: {USAGE}")), "op=respond".to_string());
    };
    let (name, arg) = match parse_response(given) {
        Ok(r) => r,
        Err(e) => return (Out::fail(2, e), "op=respond".to_string()),
    };
    let note = one_line(&args[2..].join(" "));
    // The note is compared with the last one before it replaces it (the
    // "standing decline" of rules.md section 5).
    let e = &mut store.elems[id];
    let last = if e.last_note.is_empty() { None } else { Some(e.last_note.clone()) };
    let repeats = note_repeats(last.as_deref(), &note);
    e.last_note = next_last_note(last, &note).unwrap_or_default();
    let info = format!("op=respond;id={id};resp={name};arg={arg};repeats={}", u8::from(repeats));
    (Out::ok(format!("Recorded for element {id}: {name}.")), info)
}

fn mem_write(store: &mut Store, args: &[String]) -> (Out, String) {
    const USAGE: &str =
        "./lab mem write <kind> \"<one line>\" --cues \"<words>\" [--body \"<text>\"] [--reason \"<text>\"] [--source <id>]...";
    let fail = |code: i32, text: String| (Out::fail(code, text), "op=write".to_string());
    let p = match parse_opts(args, &["cues", "body", "reason", "source"]) {
        Ok(p) => p,
        Err(e) => return fail(2, format!("{e}\nUsage: {USAGE}")),
    };
    let Some(kind) = p.pos.first().and_then(|k| kind_of(k)) else {
        return fail(2, format!("The kind must be fact, commitment, procedure or caution.\nUsage: {USAGE}"));
    };
    let text = one_line(&p.pos[1..].join(" "));
    if text.is_empty() {
        return fail(2, format!("The one line of text is missing.\nUsage: {USAGE}"));
    }
    let cues: Vec<String> = word_set(&p.all("cues").join(" "));
    if cues.is_empty() {
        return fail(2, format!("Cue words are missing.\nUsage: {USAGE}"));
    }
    let mut sources: Vec<usize> = Vec::new();
    for s in p.all("source") {
        for part in s.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty()) {
            match parse_id(part).and_then(|raw| store.resolve(raw)) {
                Some(id) if !sources.contains(&id) => sources.push(id),
                Some(_) => {}
                None => return fail(1, format!("There is no element {part}.")),
            }
        }
    }
    let cue_ids: Vec<u32> = cues.iter().map(|c| store.cue_id(c)).collect();
    let round = store.rounds.last().map_or(0, |r| r.round);
    let engine = store.engine.as_mut().expect("engine");
    // No topic: the write command of live-test.md section 10 has none.
    let id = engine.add_item(kind, None, &cue_ids);
    store.elems.push(Elem {
        id,
        kind: p.pos[0].to_ascii_lowercase(),
        origin: "written".to_string(),
        round,
        text,
        cues,
        action: Vec::new(),
        body: p.opt("body").map(|s| s.trim().to_string()).unwrap_or_default(),
        reason: p.opt("reason").map(one_line).unwrap_or_default(),
        sources: sources.clone(),
        last_note: String::new(),
    });
    let ids: Vec<String> = sources.iter().map(|i| i.to_string()).collect();
    (Out::ok(format!("Stored as element {id}.")), format!("op=write;new={id};sources={}", ids.join(",")))
}

fn mem_revise(store: &mut Store, args: &[String]) -> (Out, String) {
    const USAGE: &str = "./lab mem revise <id> [\"<one line>\"] [--cues \"<words>\"] [--body \"<text>\"] [--reason \"<text>\"]";
    let fail = |code: i32, text: String| (Out::fail(code, text), "op=revise".to_string());
    let p = match parse_opts(args, &["cues", "body", "reason"]) {
        Ok(p) => p,
        Err(e) => return fail(2, format!("{e}\nUsage: {USAGE}")),
    };
    let old = match target(store, p.pos.first(), USAGE) {
        Ok(id) => id,
        Err(o) => return (o, "op=revise".to_string()),
    };
    let text = one_line(&p.pos[1..].join(" "));
    let cues: Option<Vec<String>> = if p.all("cues").is_empty() { None } else { Some(word_set(&p.all("cues").join(" "))) };
    if text.is_empty() && cues.is_none() && p.opt("body").is_none() && p.opt("reason").is_none() {
        return fail(2, format!("Nothing to change was given.\nUsage: {USAGE}"));
    }
    if cues.as_ref().map_or(false, |c| c.is_empty()) {
        return fail(2, format!("Cue words are missing.\nUsage: {USAGE}"));
    }
    let cue_ids: Option<Vec<u32>> = cues.as_ref().map(|cs| cs.iter().map(|c| store.cue_id(c)).collect());
    let round = store.rounds.last().map_or(0, |r| r.round);
    let engine = store.engine.as_mut().expect("engine");
    let Some(new) = engine.revise(old, cue_ids.as_deref()) else {
        return fail(1, format!("Element {old} cannot be replaced: it is no longer kept."));
    };
    let mut e = store.elems[old].clone();
    e.id = new;
    e.origin = "revised".to_string();
    e.round = round;
    if !text.is_empty() {
        e.text = text;
    }
    if let Some(c) = cues {
        e.cues = c;
    }
    if let Some(b) = p.opt("body") {
        e.body = b.trim().to_string();
    }
    if let Some(r) = p.opt("reason") {
        e.reason = one_line(r);
    }
    store.elems.push(e);
    (Out::ok(format!("Element {old} is replaced by element {new}.")), format!("op=revise;id={old};new={new}"))
}

fn mem_fade(store: &mut Store, args: &[String]) -> (Out, String) {
    let id = match target(store, args.first(), "./lab mem fade <id>") {
        Ok(id) => id,
        Err(o) => return (o, "op=fade".to_string()),
    };
    let engine = store.engine.as_mut().expect("engine");
    let log = engine.mem_fade(id);
    // The amounts taken back are kept with the log entry (rules.md section 8).
    let ties: Vec<String> = log.ties.iter().map(|(c, v)| format!("{c}:{v:?}")).collect();
    let info = format!("op=fade;id={id};applied={};away={:?};gain={:?};ties={}", u8::from(log.applied), log.away, log.gain, ties.join(","));
    if log.applied {
        (Out::ok(format!("Element {id} faded.")), info)
    } else {
        (Out::fail(1, format!("Element {id} is no longer kept; nothing was changed.")), info)
    }
}

/// For the operator: where a chain's folders are.
pub fn describe(ctx: &Ctx, name: &str) -> String {
    format!("working folder: {}\nstate folder:   {}", slashed(&ctx.work_dir(name)), slashed(&ctx.state_dir(name)))
}
