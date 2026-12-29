// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The `scope` command (SPEC.md section 31.10): what a session sits in and
//! loads, a change of its stack from its next prompt, and the making and
//! describing of scopes.

use super::{Engine, Who};
use crate::frames::one_line;
use crate::scopes::{self, Held, Named, NewScope, Scopes};
use crate::vector_text::embed_one;
use mem_types::{
    EmbedUse, ErrorCode, MemError, MemResult, ScopeMode, ScopeRow, SessionId, StackEntry,
};

impl Engine<'_> {
    /// `scope` with no argument: the stack, the seat, the mode each loaded
    /// scope is held in, the siblings that lend, and the scopes of the
    /// store with their parents, `mode` and `about`.
    pub fn scope_show(&self, session: Option<&SessionId>) -> MemResult<Vec<String>> {
        self.read(|txn| {
            let scopes = Scopes::read(txn)?;
            let row = match session {
                Some(session) => txn.session(session)?,
                None => None,
            };
            let (seat, stack): (_, Vec<StackEntry>) = match &row {
                Some(row) => (row.seat, row.stack.clone()),
                None => (self.outside(), Vec::new()),
            };
            let entry = |entry: &StackEntry| match entry.mode {
                Some(mode) => format!("{}:{}", scopes.name_of(entry.scope), mode.as_str()),
                None => scopes.name_of(entry.scope),
            };
            let mut lines = vec![format!("seat: {}", scopes.name_of(seat))];
            if !stack.is_empty() {
                lines.push(format!(
                    "stack: {}",
                    stack.iter().map(entry).collect::<Vec<_>>().join(", ")
                ));
            }
            if let Some(next) = row.as_ref().and_then(|row| row.next_stack.as_ref()) {
                lines.push(format!(
                    "from the next prompt: {}",
                    if next.is_empty() {
                        scopes::ROOT_NAME.to_owned()
                    } else {
                        next.iter().map(entry).collect::<Vec<_>>().join(", ")
                    }
                ));
            }
            let held = match &row {
                Some(_) => Held::ByStack(&stack),
                None => Held::Free,
            };
            match scopes::view_of(txn, &self.env, seat, held)? {
                Some(view) => {
                    lines.push("loaded, in order of precedence:".to_owned());
                    for loaded in &view.loaded {
                        lines.push(format!("  {} [{}]", loaded.name, loaded.mode.as_str()));
                    }
                    for lender in &view.lenders {
                        lines.push(format!(
                            "lent to by: {} (presence {:.2})",
                            lender.name, lender.presence
                        ));
                    }
                }
                None => lines.push(format!("loaded: {} [full]", scopes::ROOT_NAME)),
            }
            lines.push("scopes of the store:".to_owned());
            for scope in scopes.all() {
                let mut line = format!("  {} [{}]", scope.name, scope.mode.as_str());
                if scope.is_combined() {
                    line.push_str(" combined");
                } else if !scope.parents.is_empty() {
                    let parents: Vec<String> = scope
                        .parents
                        .iter()
                        .map(|parent| scopes.name_of(*parent))
                        .collect();
                    line.push_str(&format!(" under {}", parents.join(", ")));
                }
                if !scope.about.is_empty() {
                    line.push_str(&format!(": {}", one_line(&scope.about)));
                }
                lines.push(line);
            }
            Ok(lines)
        })
    }

    /// `scope use`: the session's stack from its next prompt. An entry with
    /// no mode takes the one the project's stack gives that scope, or else
    /// the scope's own. A name that is no scope is refused with
    /// `unknown_scope`, and nothing changes.
    pub fn scope_use(
        &self,
        session: &SessionId,
        names: &[Named],
        project: &[Named],
    ) -> MemResult<Vec<String>> {
        let config = self.env.config;
        let most = usize::try_from(config.stack_max).unwrap_or(usize::MAX);
        if names.len() > most {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                format!("a stack names at most {most} scopes"),
            ));
        }
        self.run_as(Who::Session(session), |txn, _| {
            let mut next: Vec<StackEntry> = Vec::new();
            let mut said: Vec<String> = Vec::new();
            for named in names {
                let row = match scopes::ensure(txn, config, &named.name)? {
                    Some(row) => row,
                    None => Scopes::read(txn)?.require(&named.name)?.clone(),
                };
                if row.is_combined() {
                    return Err(MemError::refused(
                        ErrorCode::BadArgument,
                        format!("{:?} is a combined scope: name its members", named.name),
                    ));
                }
                if next.iter().any(|entry| entry.scope == row.id) {
                    continue;
                }
                let mode = named.mode.or_else(|| {
                    project
                        .iter()
                        .find(|entry| entry.name == named.name)
                        .and_then(|entry| entry.mode)
                });
                said.push(match mode {
                    Some(mode) => format!("{}:{}", row.name, mode.as_str()),
                    None => row.name.clone(),
                });
                next.push(StackEntry {
                    scope: row.id,
                    mode,
                });
            }
            let mut row = txn
                .unviewed()
                .session(session)?
                .ok_or_else(super::no_session)?;
            if names.is_empty() {
                // No name: the stack is the client's to give again.
                row.next_stack = None;
                row.own_stack = false;
                txn.unviewed_mut().put_session(&row)?;
                return Ok(vec![
                    "from the next prompt this session's stack is the project's again".to_owned(),
                ]);
            }
            row.next_stack = Some(next);
            txn.unviewed_mut().put_session(&row)?;
            Ok(vec![format!(
                "from the next prompt this session's stack is: {}",
                if said.is_empty() {
                    scopes::ROOT_NAME.to_owned()
                } else {
                    said.join(", ")
                }
            )])
        })
    }

    /// `scope add`: a new plain scope. The vector of its `about` is made
    /// before the transaction.
    pub fn scope_add(
        &self,
        name: &str,
        about: &str,
        parents: &[String],
        mode: Option<ScopeMode>,
    ) -> MemResult<ScopeRow> {
        let new = NewScope {
            name: name.to_owned(),
            about: about.to_owned(),
            about_vector: self.about_vector(about),
            parents: parents.to_vec(),
            mode,
        };
        self.run(|txn, _| scopes::add(txn, self.env.config, &new))
    }

    /// `scope about`: a new line saying what a scope is for.
    pub fn scope_about(&self, name: &str, about: &str) -> MemResult<ScopeRow> {
        let vector = self.about_vector(about);
        self.run(|txn, _| {
            // The root and `global` are described like any other scope.
            scopes::ensure(txn, self.env.config, name)?;
            scopes::set_about(txn, self.env.config, name, about, vector.clone())
        })
    }

    /// `scope mode`: the mode a session holds a scope in when its stack
    /// names none.
    pub fn scope_mode(&self, name: &str, mode: ScopeMode) -> MemResult<ScopeRow> {
        self.run(|txn, _| {
            scopes::ensure(txn, self.env.config, name)?;
            scopes::set_mode(txn, name, mode)
        })
    }

    fn about_vector(&self, about: &str) -> Option<mem_types::MeaningVector> {
        if about.trim().is_empty() {
            None
        } else {
            embed_one(&self.env, about, EmbedUse::Point)
        }
    }
}

impl Engine<'_> {
    /// `mem store join` (section 31.2), in the store joined into: the rows
    /// of the export of a store of its own become the scope named.
    ///
    /// `from` names the store joined. The scope keeps it, in the
    /// transaction that brings the rows, and a store is brought once: a
    /// join of a store this one has joined before changes nothing and is
    /// answered with what the first brought.
    pub fn join(
        &self,
        rows: &[mem_types::Row],
        scope: &str,
        from: &str,
    ) -> MemResult<crate::join::Joined> {
        if from.trim().is_empty() {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                "a join names the store joined",
            ));
        }
        if let Some((_, before)) = self.joined_before(from)? {
            return Ok(before);
        }
        let into = self.run(|txn, _| {
            let row = match scopes::ensure(txn, self.env.config, scope)? {
                Some(row) => row,
                None => Scopes::read(txn)?.require(scope)?.clone(),
            };
            Ok(row.id)
        })?;
        self.run_as(Who::Seat(into, &[]), |txn, ids| {
            // Asked again in this transaction: two joins of one store that
            // run at once bring it once.
            if let Some((_, before)) = crate::join::joined_before(txn, from)? {
                return Ok(before);
            }
            let joined = crate::join::apply(txn, &self.env, ids, rows, into)?;
            let raw = txn.unviewed_mut();
            let mut row = raw.scope(into)?.ok_or_else(|| {
                MemError::refused(ErrorCode::UnknownScope, "the scope joined into is gone")
            })?;
            row.joined.push(joined.note(from));
            raw.put_scope(&row)?;
            Ok(joined)
        })
    }

    /// The join of the store `from` that this store holds, with the name
    /// of the scope it went to.
    pub fn joined_before(&self, from: &str) -> MemResult<Option<(String, crate::join::Joined)>> {
        self.read(|txn| crate::join::joined_before(txn, from))
    }
}
