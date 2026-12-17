// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Plain-text save and load of the whole store, so that the harness can
//! carry the engine from one program run to the next, in the middle of a
//! round included. Standard library only.
//!
//! The format is line-based: a header line, then sections. A section starts
//! with `[name]` and holds one `key=value` per line. Every field of the
//! engine and of every element is written, the private bookkeeping included,
//! and a load followed by a save gives the same text. Numbers with a
//! fraction are written in the shortest form that reads back to the same
//! bits. `-` is an empty optional value. Lists are comma-separated; records
//! inside a list are separated by `;` and their fields by `:`.
//!
//! A load refuses a file with a missing, repeated or unknown key: a store
//! written by a different version of the engine is not read as if it were
//! this one.

use super::*;
use std::cell::Cell;
use std::fmt::{Display, Write as _};
use std::path::Path;
use std::str::FromStr;

const HEADER: &str = "drain-core store 2";

fn kv(out: &mut String, key: &str, value: impl Display) {
    let _ = writeln!(out, "{key}={value}");
}

fn f(v: f64) -> String {
    format!("{v:?}")
}

fn opt<T: Display>(v: Option<T>) -> String {
    v.map_or("-".to_string(), |x| x.to_string())
}

fn flag(v: bool) -> &'static str {
    if v {
        "1"
    } else {
        "0"
    }
}

fn list<T: Display>(v: impl IntoIterator<Item = T>, sep: &str) -> String {
    v.into_iter().map(|x| x.to_string()).collect::<Vec<_>>().join(sep)
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Fact => "fact",
        Kind::Commitment => "commitment",
        Kind::Procedure => "procedure",
        Kind::Caution => "caution",
    }
}

fn state_name(s: State) -> &'static str {
    match s {
        State::Active => "active",
        State::Leased => "leased",
        State::Standing => "standing",
        State::Resolved => "resolved",
        State::Superseded => "superseded",
        State::Pruned => "pruned",
    }
}

fn form_name(v: Form) -> &'static str {
    match v {
        Form::Full => "full",
        Form::Gist => "gist",
        Form::Stub => "stub",
    }
}

fn showing_name(s: Showing) -> &'static str {
    match s {
        Showing::Cued => "cued",
        Showing::Fetched => "fetched",
        Showing::Recent => "recent",
    }
}

fn shown_list(v: &[Shown]) -> String {
    list(v.iter().map(|s| format!("{}:{}:{}:{}", s.id, showing_name(s.showing), opt(s.cue), s.group)), ";")
}

struct Section<'a> {
    name: &'a str,
    kv: Vec<(&'a str, &'a str, Cell<bool>)>,
}

impl<'a> Section<'a> {
    fn raw(&self, key: &str) -> Result<&'a str, String> {
        let mut found = None;
        for e in &self.kv {
            if e.0 == key {
                if found.is_some() {
                    return Err(format!("[{}]: key '{key}' is given twice", self.name));
                }
                e.2.set(true);
                found = Some(e.1);
            }
        }
        found.ok_or_else(|| format!("[{}]: key '{key}' is missing", self.name))
    }

    fn bad<T>(&self, key: &str, v: &str) -> Result<T, String> {
        Err(format!("[{}]: '{v}' is not a value for '{key}'", self.name))
    }

    fn num<T: FromStr>(&self, key: &str) -> Result<T, String> {
        let v = self.raw(key)?;
        v.parse::<T>().or_else(|_| self.bad(key, v))
    }

    fn opt<T: FromStr>(&self, key: &str) -> Result<Option<T>, String> {
        let v = self.raw(key)?;
        if v == "-" {
            return Ok(None);
        }
        v.parse::<T>().map(Some).or_else(|_| self.bad(key, v))
    }

    fn flag(&self, key: &str) -> Result<bool, String> {
        match self.raw(key)? {
            "1" => Ok(true),
            "0" => Ok(false),
            v => self.bad(key, v),
        }
    }

    fn list<T: FromStr>(&self, key: &str) -> Result<Vec<T>, String> {
        let v = self.raw(key)?;
        v.split(',').filter(|x| !x.is_empty()).map(|x| x.parse::<T>().or_else(|_| self.bad(key, v))).collect()
    }

    /// The records of a list, each split into exactly `n` fields.
    fn records(&self, key: &str, n: usize) -> Result<Vec<Vec<&'a str>>, String> {
        let v = self.raw(key)?;
        let mut out = Vec::new();
        for rec in v.split(';').filter(|x| !x.is_empty()) {
            let fields: Vec<&str> = rec.split(':').collect();
            if fields.len() != n {
                return self.bad(key, v);
            }
            out.push(fields);
        }
        Ok(out)
    }

    fn one_of<T: Copy>(&self, key: &str, names: &[(&str, T)]) -> Result<T, String> {
        let v = self.raw(key)?;
        names.iter().find(|n| n.0 == v).map(|n| n.1).ok_or(()).or_else(|_| self.bad(key, v))
    }

    /// Every key of the section must have been read.
    fn done(&self) -> Result<(), String> {
        match self.kv.iter().find(|e| !e.2.get()) {
            Some(e) => Err(format!("[{}]: unknown key '{}'", self.name, e.0)),
            None => Ok(()),
        }
    }
}

fn field<T: FromStr>(sect: &Section, key: &str, v: &str) -> Result<T, String> {
    v.parse::<T>().or_else(|_| sect.bad(key, v))
}

fn field_opt<T: FromStr>(sect: &Section, key: &str, v: &str) -> Result<Option<T>, String> {
    if v == "-" {
        Ok(None)
    } else {
        field(sect, key, v).map(Some)
    }
}

const SHOWINGS: [(&str, Showing); 3] =
    [("cued", Showing::Cued), ("fetched", Showing::Fetched), ("recent", Showing::Recent)];

fn read_shown(sect: &Section, key: &str) -> Result<Vec<Shown>, String> {
    let mut out = Vec::new();
    for r in sect.records(key, 4)? {
        let showing = match SHOWINGS.iter().find(|n| n.0 == r[1]) {
            Some(n) => n.1,
            None => return sect.bad(key, r[1]),
        };
        out.push(Shown { id: field(sect, key, r[0])?, showing, cue: field_opt(sect, key, r[2])?, group: field(sect, key, r[3])? });
    }
    Ok(out)
}

impl Engine {
    /// The whole store as plain text: every parameter, the clock and the
    /// counters, the open round if there is one, and every field of every
    /// element. `Engine::load` of this text gives an engine equal to this
    /// one in every field.
    pub fn save(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "{HEADER}");
        let p = &self.p;
        let _ = writeln!(o, "[params]");
        kv(&mut o, "n_period", p.n_period);
        kv(&mut o, "rate_win", p.rate_win);
        kv(&mut o, "s0", f(p.s0));
        kv(&mut o, "t0", f(p.t0));
        kv(&mut o, "x", p.x);
        kv(&mut o, "rescue_quiet", p.rescue_quiet);
        kv(&mut o, "e_pulse", f(p.e_pulse));
        kv(&mut o, "a_idle", f(p.a_idle));
        kv(&mut o, "r_max", p.r_max);
        kv(&mut o, "lease", p.lease);
        kv(&mut o, "rest", p.rest);
        kv(&mut o, "near", p.near);
        kv(&mut o, "gamma", f(p.gamma));
        kv(&mut o, "f_work", f(p.f_work));
        kv(&mut o, "f_gist", f(p.f_gist));
        kv(&mut o, "f_stub", f(p.f_stub));
        kv(&mut o, "h_start", f(p.h_start));
        kv(&mut o, "h_min", f(p.h_min));
        kv(&mut o, "h_max", f(p.h_max));
        kv(&mut o, "h_up", f(p.h_up));
        kv(&mut o, "h_down", f(p.h_down));
        kv(&mut o, "trace_life", p.trace_life);
        kv(&mut o, "k_prompt", p.k_prompt);
        kv(&mut o, "idle_b", p.idle_b);
        kv(&mut o, "idle_every", p.idle_every);
        kv(&mut o, "v_min", p.v_min);
        kv(&mut o, "v_margin", f(p.v_margin));
        kv(&mut o, "v_z", f(p.v_z));
        kv(&mut o, "sal_win", p.sal_win);
        kv(&mut o, "sal_min", p.sal_min);
        kv(&mut o, "sal_up", f(p.sal_up));
        kv(&mut o, "sal_down", f(p.sal_down));

        let _ = writeln!(o, "[engine]");
        kv(&mut o, "items", self.items.len());
        kv(&mut o, "turn", self.turn);
        kv(&mut o, "period", self.period);
        kv(&mut o, "h", f(self.h));
        kv(&mut o, "rated_n", self.rated_n);
        kv(&mut o, "worse_n", self.worse_n);
        kv(&mut o, "better_n", self.better_n);
        kv(&mut o, "regrets", self.regrets);
        kv(&mut o, "unmissed", self.unmissed);
        kv(&mut o, "s_mean", f(self.s_mean));
        kv(&mut o, "s_n", self.s_n);
        kv(&mut o, "period_rounds", self.period_rounds);
        kv(&mut o, "last_q", f(self.last_q));
        kv(&mut o, "last_e", f(self.last_e));
        kv(&mut o, "in_turn", flag(self.in_turn));
        kv(&mut o, "last_idle", opt(self.last_idle));
        kv(&mut o, "context", list(self.context.iter(), ","));
        kv(&mut o, "ratings", list(self.ratings.iter(), ","));
        kv(&mut o, "shown", shown_list(&self.shown));
        kv(&mut o, "pending", shown_list(&self.pending));

        for it in &self.items {
            let _ = writeln!(o, "[item {}]", it.id);
            kv(&mut o, "kind", kind_name(it.kind));
            kv(&mut o, "topic", opt(it.topic));
            kv(
                &mut o,
                "ties",
                list(
                    it.ties.iter().map(|t| {
                        format!("{}:{}:{}:{}:{}", t.cue, f(t.weight), flag(t.own), f(t.gain.avg), t.gain.n)
                    }),
                    ";",
                ),
            );
            kv(&mut o, "time_cue", opt(it.time_cue));
            kv(&mut o, "strength", f(it.strength));
            kv(&mut o, "prune_weight", f(it.prune_weight));
            kv(&mut o, "period_base", f(it.period_base));
            kv(&mut o, "away", format!("{}:{}", f(it.away.avg), it.away.n));
            kv(&mut o, "gain", format!("{}:{}", f(it.gain.avg), it.gain.n));
            kv(&mut o, "v_for", it.v_for);
            kv(&mut o, "v_against", it.v_against);
            kv(&mut o, "salience", it.salience);
            kv(&mut o, "state", state_name(it.state));
            kv(&mut o, "lease_until", it.lease_until);
            kv(&mut o, "lease_cue", opt(it.lease_cue));
            kv(&mut o, "rest_until", it.rest_until);
            kv(&mut o, "rest_gap", flag(it.rest_gap));
            kv(&mut o, "form", form_name(it.form));
            kv(&mut o, "unanswered", it.unanswered);
            kv(&mut o, "miss_run", it.miss_run);
            kv(&mut o, "insistent", flag(it.insistent));
            kv(&mut o, "flagged", flag(it.flagged));
            kv(&mut o, "cooled_n", it.cooled_n);
            kv(&mut o, "created", it.created);
            kv(&mut o, "last_attended", opt(it.last_attended));
            kv(&mut o, "last_reviewed", opt(it.last_reviewed));
            kv(&mut o, "last_shown", opt(it.last_shown));
            kv(&mut o, "last_slow", opt(it.last_slow));
            kv(&mut o, "recent_from", it.recent_from);
            kv(&mut o, "checked_weight", f(it.checked_weight));
            kv(&mut o, "trace_until", opt(it.trace_until));
            kv(&mut o, "prev", opt(it.prev));
            kv(&mut o, "next", opt(it.next));
            kv(&mut o, "shown_n", it.shown_n);
            kv(&mut o, "fades_n", it.fades_n);
            kv(&mut o, "time_fired", flag(it.time_fired));
            kv(&mut o, "shown_turn", opt(it.shown_turn));
            kv(&mut o, "slow_shown", opt(it.slow_shown));
            kv(&mut o, "recent_shown", opt(it.recent_shown));
            kv(&mut o, "rest_from", it.rest_from);
            kv(&mut o, "faded_turn", opt(it.faded_turn));
            kv(&mut o, "faded_ctx", list(it.faded_ctx.iter(), ","));
            kv(&mut o, "sal_count", it.sal_count);
            kv(&mut o, "sal_hist", list(it.sal_hist.iter().map(|m| flag(*m)), ","));
            kv(&mut o, "w_open", flag(it.w_open));
            kv(&mut o, "w_last_attended", opt(it.w_last_attended));
            kv(&mut o, "w_recent_from", it.w_recent_from);
            kv(&mut o, "p_s", f(it.p_s));
            kv(&mut o, "p_m", f(it.p_m));
            kv(&mut o, "p_cue", list(it.p_cue.iter().map(|(c, s)| format!("{c}:{}", f(*s))), ";"));
            kv(&mut o, "p_followed", flag(it.p_followed));
            kv(&mut o, "p_cued", flag(it.p_cued));
        }
        o
    }

    /// Reads a store written by `save`. The error says what is wrong with
    /// the text.
    pub fn load(text: &str) -> Result<Engine, String> {
        let mut lines = text.lines();
        match lines.next() {
            Some(l) if l.trim_end() == HEADER => {}
            Some(l) => return Err(format!("not a store this engine wrote: the first line is '{l}', expected '{HEADER}'")),
            None => return Err("the store is empty".to_string()),
        }
        let mut sections: Vec<Section> = Vec::new();
        for (k, line) in lines.enumerate() {
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                sections.push(Section { name, kv: Vec::new() });
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("line {}: '{line}' is neither a section nor key=value", k + 2));
            };
            match sections.last_mut() {
                Some(s) => s.kv.push((key, value, Cell::new(false))),
                None => return Err(format!("line {}: a value before any section", k + 2)),
            }
        }
        if sections.len() < 2 || sections[0].name != "params" || sections[1].name != "engine" {
            return Err("the store must begin with [params] and [engine]".to_string());
        }

        let s = &sections[0];
        let p = Params {
            n_period: s.num("n_period")?,
            rate_win: s.num("rate_win")?,
            s0: s.num("s0")?,
            t0: s.num("t0")?,
            x: s.num("x")?,
            rescue_quiet: s.num("rescue_quiet")?,
            e_pulse: s.num("e_pulse")?,
            a_idle: s.num("a_idle")?,
            r_max: s.num("r_max")?,
            lease: s.num("lease")?,
            rest: s.num("rest")?,
            near: s.num("near")?,
            gamma: s.num("gamma")?,
            f_work: s.num("f_work")?,
            f_gist: s.num("f_gist")?,
            f_stub: s.num("f_stub")?,
            h_start: s.num("h_start")?,
            h_min: s.num("h_min")?,
            h_max: s.num("h_max")?,
            h_up: s.num("h_up")?,
            h_down: s.num("h_down")?,
            trace_life: s.num("trace_life")?,
            k_prompt: s.num("k_prompt")?,
            idle_b: s.num("idle_b")?,
            idle_every: s.num("idle_every")?,
            v_min: s.num("v_min")?,
            v_margin: s.num("v_margin")?,
            v_z: s.num("v_z")?,
            sal_win: s.num("sal_win")?,
            sal_min: s.num("sal_min")?,
            sal_up: s.num("sal_up")?,
            sal_down: s.num("sal_down")?,
        };
        s.done()?;

        let s = &sections[1];
        let n_items: usize = s.num("items")?;
        let mut e = Engine {
            p,
            items: Vec::with_capacity(n_items),
            turn: s.num("turn")?,
            period: s.num("period")?,
            h: s.num("h")?,
            rated_n: s.num("rated_n")?,
            worse_n: s.num("worse_n")?,
            better_n: s.num("better_n")?,
            regrets: s.num("regrets")?,
            unmissed: s.num("unmissed")?,
            s_mean: s.num("s_mean")?,
            s_n: s.num("s_n")?,
            period_rounds: s.num("period_rounds")?,
            shown: read_shown(s, "shown")?,
            pending: read_shown(s, "pending")?,
            context: s.list("context")?,
            last_q: s.num("last_q")?,
            last_e: s.num("last_e")?,
            in_turn: s.flag("in_turn")?,
            ratings: s.list::<i8>("ratings")?.into(),
            last_idle: s.opt("last_idle")?,
        };
        s.done()?;
        if sections.len() != 2 + n_items {
            return Err(format!("the store says {n_items} items and holds {}", sections.len() - 2));
        }

        for (id, s) in sections[2..].iter().enumerate() {
            if s.name != format!("item {id}") {
                return Err(format!("expected [item {id}], found [{}]", s.name));
            }
            let mut ties = Vec::new();
            for r in s.records("ties", 5)? {
                ties.push(Tie {
                    cue: field(s, "ties", r[0])?,
                    weight: field(s, "ties", r[1])?,
                    own: match r[2] {
                        "1" => true,
                        "0" => false,
                        v => return s.bad("ties", v),
                    },
                    gain: Avg { avg: field(s, "ties", r[3])?, n: field(s, "ties", r[4])? },
                });
            }
            let avg = |key: &str| -> Result<Avg, String> {
                let r = s.records(key, 2)?;
                match r.first() {
                    Some(r) => Ok(Avg { avg: field(s, key, r[0])?, n: field(s, key, r[1])? }),
                    None => s.bad(key, ""),
                }
            };
            let mut p_cue = Vec::new();
            for r in s.records("p_cue", 2)? {
                p_cue.push((field(s, "p_cue", r[0])?, field(s, "p_cue", r[1])?));
            }
            let mut sal_hist = VecDeque::new();
            for v in s.list::<u8>("sal_hist")? {
                sal_hist.push_back(v != 0);
            }
            let it = Item {
                id,
                kind: s.one_of(
                    "kind",
                    &[
                        ("fact", Kind::Fact),
                        ("commitment", Kind::Commitment),
                        ("procedure", Kind::Procedure),
                        ("caution", Kind::Caution),
                    ],
                )?,
                topic: s.opt("topic")?,
                ties,
                time_cue: s.opt("time_cue")?,
                strength: s.num("strength")?,
                prune_weight: s.num("prune_weight")?,
                period_base: s.num("period_base")?,
                away: avg("away")?,
                gain: avg("gain")?,
                v_for: s.num("v_for")?,
                v_against: s.num("v_against")?,
                salience: s.num("salience")?,
                state: s.one_of(
                    "state",
                    &[
                        ("active", State::Active),
                        ("leased", State::Leased),
                        ("standing", State::Standing),
                        ("resolved", State::Resolved),
                        ("superseded", State::Superseded),
                        ("pruned", State::Pruned),
                    ],
                )?,
                lease_until: s.num("lease_until")?,
                lease_cue: s.opt("lease_cue")?,
                rest_until: s.num("rest_until")?,
                rest_gap: s.flag("rest_gap")?,
                form: s.one_of("form", &[("full", Form::Full), ("gist", Form::Gist), ("stub", Form::Stub)])?,
                unanswered: s.num("unanswered")?,
                miss_run: s.num("miss_run")?,
                insistent: s.flag("insistent")?,
                flagged: s.flag("flagged")?,
                cooled_n: s.num("cooled_n")?,
                created: s.num("created")?,
                last_attended: s.opt("last_attended")?,
                last_reviewed: s.opt("last_reviewed")?,
                last_shown: s.opt("last_shown")?,
                last_slow: s.opt("last_slow")?,
                recent_from: s.num("recent_from")?,
                checked_weight: s.num("checked_weight")?,
                trace_until: s.opt("trace_until")?,
                prev: s.opt("prev")?,
                next: s.opt("next")?,
                shown_n: s.num("shown_n")?,
                fades_n: s.num("fades_n")?,
                time_fired: s.flag("time_fired")?,
                shown_turn: s.opt("shown_turn")?,
                slow_shown: s.opt("slow_shown")?,
                recent_shown: s.opt("recent_shown")?,
                rest_from: s.num("rest_from")?,
                faded_turn: s.opt("faded_turn")?,
                faded_ctx: s.list("faded_ctx")?,
                sal_count: s.num("sal_count")?,
                sal_hist,
                w_open: s.flag("w_open")?,
                w_last_attended: s.opt("w_last_attended")?,
                w_recent_from: s.num("w_recent_from")?,
                p_s: s.num("p_s")?,
                p_m: s.num("p_m")?,
                p_cue,
                p_followed: s.flag("p_followed")?,
                p_cued: s.flag("p_cued")?,
            };
            s.done()?;
            for link in [it.prev, it.next].into_iter().flatten() {
                if link >= n_items || link == id {
                    return Err(format!("[item {id}]: version link {link} points at no other item"));
                }
            }
            e.items.push(it);
        }
        for s in e.shown.iter().chain(e.pending.iter()) {
            if s.id >= n_items {
                return Err(format!("[engine]: item {} is listed as shown or pending and does not exist", s.id));
            }
        }
        Ok(e)
    }

    /// Writes the store to a file: to a temporary file beside it first, then
    /// renamed over it, so a run that dies while writing leaves the old
    /// store whole.
    pub fn save_file(&self, path: &Path) -> std::io::Result<()> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        std::fs::write(&tmp, self.save())?;
        std::fs::rename(&tmp, path)
    }

    /// Reads a store from a file written by `save_file`.
    pub fn load_file(path: &Path) -> std::io::Result<Engine> {
        let text = std::fs::read_to_string(path)?;
        Engine::load(&text).map_err(|m| std::io::Error::new(std::io::ErrorKind::InvalidData, m))
    }
}
