// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Scopes: their names, how they stand to one another, the seat of a
//! session and the view it reads (SPEC.md sections 31.1, 31.2 and 31.7).
//!
//! Nothing here reads or writes a weight. This module says which scopes a
//! session loads, in which order and mode, which near siblings lend to it
//! and which elements stand in for others; [`crate::view`] reads through
//! that, and [`crate::shared`] writes through it.
//!
//! A scope says where a thing applies. Nothing the model does is refused on
//! its account (section 2, principle 4): the only refusals this module
//! gives are of the memory's own commands (section 31.12, rule 26).

use crate::Env;
use crate::rows;
use mem_types::{
    Config, ElementNode, ErrorCode, Lender, Loaded, MemError, MemResult, NodeId, ScopeId,
    ScopeMode, ScopeRow, StackEntry, StoreResult, Txn, View,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The name of the root.
pub const ROOT_NAME: &str = "root";
/// The name of the scope a project loads once it is told to use what is
/// common (section 31.2).
pub const GLOBAL_NAME: &str = "global";
/// What begins the name of a project's scope.
pub const PROJECT_PREFIX: &str = "project/";
/// The meta key under which the shadows of the store are kept.
const SHADOWS_KEY: &str = "scopes.shadows";
/// How long a chain of shadows is followed.
pub const SHADOW_DEPTH: usize = 16;

/// One entry of a stack as it is given: a name, and a mode where one was
/// written after it (`name:mode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// The scope's name.
    pub name: String,
    /// The mode written with it.
    pub mode: Option<ScopeMode>,
}

impl Named {
    /// An entry with no mode.
    pub fn plain(name: &str) -> Named {
        Named {
            name: name.to_owned(),
            mode: None,
        }
    }

    /// Reads `name` or `name:mode`. A mode that is none of the three is
    /// refused with `bad_argument`.
    pub fn parse(text: &str) -> MemResult<Named> {
        let text = text.trim();
        match text.rsplit_once(':') {
            Some((name, mode)) => match ScopeMode::from_word(mode.trim()) {
                Some(mode) => Ok(Named {
                    name: name.trim().to_owned(),
                    mode: Some(mode),
                }),
                None => Err(MemError::refused(
                    ErrorCode::BadArgument,
                    format!("the mode {mode:?} is not read, weights or full"),
                )),
            },
            None => Ok(Named::plain(text)),
        }
    }
}

impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.mode {
            Some(mode) => write!(f, "{}:{}", self.name, mode.as_str()),
            None => f.write_str(&self.name),
        }
    }
}

/// Refuses a name a scope cannot have (section 31.1): empty, longer than
/// `SCOPE_NAME_MAX`, or with a character other than a letter, a digit, `-`,
/// `_`, `.` and `/`.
pub fn valid_name(name: &str, config: &Config) -> MemResult<()> {
    let longest = usize::try_from(config.scope_name_max).unwrap_or(usize::MAX);
    let length = name.chars().count();
    if length == 0 || length > longest {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            format!("the name of a scope has 1 to {longest} characters"),
        ));
    }
    if let Some(bad) = name
        .chars()
        .find(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/')))
    {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            format!("the name of a scope cannot hold {bad:?}: letters, digits, - _ . and / only"),
        ));
    }
    Ok(())
}

/// The root as a row, where the store holds none for it.
pub fn root_row() -> ScopeRow {
    ScopeRow {
        id: ScopeId::ROOT,
        name: ROOT_NAME.to_owned(),
        ..ScopeRow::default()
    }
}

fn unknown_scope(name: &str) -> MemError {
    MemError::refused(
        ErrorCode::UnknownScope,
        format!("the store has no scope named {name:?}"),
    )
}

/// Every scope of the store, the root among them.
#[derive(Clone, Debug)]
pub struct Scopes {
    by_id: BTreeMap<ScopeId, ScopeRow>,
    stored: usize,
}

impl Scopes {
    /// Reads the scopes of the store.
    pub fn read(txn: &dyn Txn) -> StoreResult<Scopes> {
        let rows = txn.unviewed().scopes()?;
        let stored = rows.len();
        let mut by_id: BTreeMap<ScopeId, ScopeRow> =
            rows.into_iter().map(|row| (row.id, row)).collect();
        by_id.entry(ScopeId::ROOT).or_insert_with(root_row);
        Ok(Scopes { by_id, stored })
    }

    /// Whether the store holds no scope at all: it is then as a store was
    /// before scopes (section 31.12, rule 21).
    pub fn none_stored(&self) -> bool {
        self.stored == 0
    }

    /// A scope by id.
    pub fn get(&self, id: ScopeId) -> Option<&ScopeRow> {
        self.by_id.get(&id)
    }

    /// A scope by name.
    pub fn named(&self, name: &str) -> Option<&ScopeRow> {
        self.by_id.values().find(|row| row.name == name)
    }

    /// A scope by name, or the refusal `unknown_scope`.
    pub fn require(&self, name: &str) -> MemResult<&ScopeRow> {
        self.named(name).ok_or_else(|| unknown_scope(name))
    }

    /// The name of a scope; its number where the store has no such scope.
    pub fn name_of(&self, id: ScopeId) -> String {
        self.get(id)
            .map_or_else(|| format!("#{}", id.get()), |row| row.name.clone())
    }

    /// Every scope, by id.
    pub fn all(&self) -> impl Iterator<Item = &ScopeRow> {
        self.by_id.values()
    }

    /// The id the next scope takes.
    fn next_id(&self) -> ScopeId {
        ScopeId(
            self.by_id
                .keys()
                .next_back()
                .map_or(1, |id| id.get().saturating_add(1)),
        )
    }

    /// The parents of a plain scope: those it names, or the root where it
    /// names none. The root and a combined scope have none.
    pub fn parents_of(&self, id: ScopeId) -> Vec<ScopeId> {
        match self.get(id) {
            Some(row) if !id.is_root() && !row.is_combined() => {
                if row.parents.is_empty() {
                    vec![ScopeId::ROOT]
                } else {
                    row.parents.clone()
                }
            }
            _ => Vec::new(),
        }
    }

    fn ancestors_into(&self, id: ScopeId, set: &mut BTreeSet<ScopeId>) {
        if !set.insert(id) {
            return;
        }
        for parent in self.parents_of(id) {
            self.ancestors_into(parent, set);
        }
    }

    /// The closure of a scope (section 31.1). Of a plain scope: itself and
    /// its ancestors. Of a combined scope: itself, the closure of each
    /// member, and every combined scope of two or more members all of
    /// which lie in those closures.
    pub fn closure(&self, id: ScopeId) -> BTreeSet<ScopeId> {
        let mut set = BTreeSet::new();
        match self.get(id) {
            Some(row) if row.is_combined() => {
                for member in &row.members {
                    self.ancestors_into(*member, &mut set);
                }
                let met: Vec<ScopeId> = self
                    .by_id
                    .values()
                    .filter(|other| {
                        other.members.len() >= 2
                            && other.members.iter().all(|member| set.contains(member))
                    })
                    .map(|other| other.id)
                    .collect();
                set.extend(met);
                set.insert(id);
            }
            _ => self.ancestors_into(id, &mut set),
        }
        set
    }

    /// Whether `narrow` is under `wide`: `wide` is in its closure and is
    /// not it.
    pub fn is_under(&self, narrow: ScopeId, wide: ScopeId) -> bool {
        narrow != wide && self.closure(narrow).contains(&wide)
    }

    /// The meeting scope of two scopes (section 32.5): the narrowest scope
    /// other than the root that is in the closure of both; the lower name
    /// where two are equally narrow.
    pub fn meeting(&self, a: ScopeId, b: ScopeId) -> Option<ScopeId> {
        let of_a = self.closure(a);
        let of_b = self.closure(b);
        of_a.intersection(&of_b)
            .filter(|id| !id.is_root())
            .map(|id| {
                (
                    std::cmp::Reverse(self.closure(*id).len()),
                    self.name_of(*id),
                    *id,
                )
            })
            .min()
            .map(|(_, _, id)| id)
    }

    /// The combined scope of some plain scopes, if the store has it.
    fn combined_of(&self, members: &[ScopeId]) -> Option<&ScopeRow> {
        self.by_id
            .values()
            .find(|row| row.is_combined() && row.members == members)
    }
}

/// What `mem scope add` gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewScope {
    /// Its name.
    pub name: String,
    /// What it is for.
    pub about: String,
    /// The meaning vector of `about`, made before the transaction.
    pub about_vector: Option<mem_types::MeaningVector>,
    /// The names of its parents.
    pub parents: Vec<String>,
    /// The mode a session holds it in when its stack names none.
    pub mode: Option<ScopeMode>,
}

fn now_of(txn: &dyn Txn) -> StoreResult<mem_types::RoundNo> {
    Ok(txn
        .unviewed()
        .store_wide()?
        .map_or(mem_types::RoundNo(1), |wide| wide.now()))
}

/// Makes a plain scope (section 31.1). A name the store already has is
/// refused with `bad_argument`, and a parent it does not have with
/// `unknown_scope`.
pub fn add(txn: &mut dyn Txn, config: &Config, new: &NewScope) -> MemResult<ScopeRow> {
    valid_name(&new.name, config)?;
    let longest = usize::try_from(config.gist_max).unwrap_or(usize::MAX);
    if new.about.chars().count() > longest {
        return Err(MemError::refused(
            ErrorCode::TooLarge,
            format!("what a scope is for has at most {longest} characters"),
        ));
    }
    let scopes = Scopes::read(txn)?;
    if scopes.named(&new.name).is_some() {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            format!("the store already has a scope named {:?}", new.name),
        ));
    }
    let mut parents = Vec::new();
    for name in &new.parents {
        let parent = scopes.require(name)?;
        if parent.is_combined() {
            return Err(MemError::refused(
                ErrorCode::BadArgument,
                format!("{name:?} is a combined scope and is no one's parent"),
            ));
        }
        if !parent.id.is_root() && !parents.contains(&parent.id) {
            parents.push(parent.id);
        }
    }
    let row = ScopeRow {
        id: scopes.next_id(),
        name: new.name.clone(),
        about: new.about.clone(),
        about_vector: new.about_vector.clone().filter(|_| !new.about.is_empty()),
        parents,
        members: Vec::new(),
        mode: new.mode.unwrap_or_default(),
        created: now_of(txn)?,
        joined: Vec::new(),
    };
    txn.unviewed_mut().put_scope(&row)?;
    Ok(row)
}

/// Changes what a scope is for, with the vector of the new line.
pub fn set_about(
    txn: &mut dyn Txn,
    config: &Config,
    name: &str,
    about: &str,
    vector: Option<mem_types::MeaningVector>,
) -> MemResult<ScopeRow> {
    let longest = usize::try_from(config.gist_max).unwrap_or(usize::MAX);
    if about.chars().count() > longest {
        return Err(MemError::refused(
            ErrorCode::TooLarge,
            format!("what a scope is for has at most {longest} characters"),
        ));
    }
    let scopes = Scopes::read(txn)?;
    let mut row = scopes.require(name)?.clone();
    if row.is_combined() {
        return Err(MemError::refused(
            ErrorCode::BadArgument,
            "a combined scope has no line of its own",
        ));
    }
    row.about = about.to_owned();
    row.about_vector = vector.filter(|_| !about.is_empty());
    txn.unviewed_mut().put_scope(&row)?;
    Ok(row)
}

/// Changes the mode a session holds a scope in when its stack names none.
pub fn set_mode(txn: &mut dyn Txn, name: &str, mode: ScopeMode) -> MemResult<ScopeRow> {
    let scopes = Scopes::read(txn)?;
    let mut row = scopes.require(name)?.clone();
    row.mode = mode;
    txn.unviewed_mut().put_scope(&row)?;
    Ok(row)
}

/// The scope with a name, made if the store has none and the name is one
/// the program makes itself: `global`, and a project's scope. Both are
/// children of the root, held `full`. Any other missing name gives nothing.
pub fn ensure(txn: &mut dyn Txn, config: &Config, name: &str) -> MemResult<Option<ScopeRow>> {
    let scopes = Scopes::read(txn)?;
    if let Some(row) = scopes.named(name) {
        return Ok(Some(row.clone()));
    }
    if name != GLOBAL_NAME && !name.starts_with(PROJECT_PREFIX) {
        return Ok(None);
    }
    if valid_name(name, config).is_err() {
        return Ok(None);
    }
    let row = ScopeRow {
        id: scopes.next_id(),
        name: name.to_owned(),
        created: now_of(txn)?,
        ..ScopeRow::default()
    };
    txn.unviewed_mut().put_scope(&row)?;
    Ok(Some(row))
}

/// The seat a stack gives, with what was kept of the stack and what was
/// left out of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seating {
    /// The seat.
    pub seat: ScopeId,
    /// The scopes named, in order, each with the mode it was named with.
    pub stack: Vec<StackEntry>,
    /// The names left out, each with why. The hook log says so; nothing
    /// fails (section 31.2).
    pub left_out: Vec<String>,
}

/// Works out the seat of a stack (section 31.2), making the scopes the
/// program makes itself: `global`, a project's scope, and the combined
/// scope the session sits in.
pub fn seat_of(txn: &mut dyn Txn, config: &Config, names: &[Named]) -> MemResult<Seating> {
    let most = usize::try_from(config.stack_max).unwrap_or(usize::MAX);
    let mut seating = Seating::default();
    let mut rows: Vec<ScopeRow> = Vec::new();
    for named in names {
        let found = if named.name == ROOT_NAME {
            Some(Scopes::read(txn)?.require(ROOT_NAME)?.clone())
        } else {
            ensure(txn, config, &named.name)?
        };
        let Some(row) = found else {
            // A name with a colon in it is an entry whose mode could not
            // be read: no scope's name holds one.
            let why = if named.name.contains(':') {
                "the mode is not read, weights or full"
            } else if valid_name(&named.name, config).is_err() {
                "that is no name of a scope"
            } else {
                "the store has no such scope"
            };
            seating.left_out.push(format!("{}: {why}", named.name));
            continue;
        };
        if row.is_combined() {
            seating
                .left_out
                .push(format!("{}: a combined scope is not named", named.name));
            continue;
        }
        if rows.iter().any(|other| other.id == row.id) {
            continue;
        }
        if rows.len() >= most {
            seating.left_out.push(format!(
                "{}: a stack names at most {most} scopes",
                named.name
            ));
            continue;
        }
        seating.stack.push(StackEntry {
            scope: row.id,
            mode: named.mode,
        });
        rows.push(row);
    }
    let scopes = Scopes::read(txn)?;
    // A named scope in the closure of another named scope is loaded anyway.
    let closures: Vec<BTreeSet<ScopeId>> = rows.iter().map(|row| scopes.closure(row.id)).collect();
    let mut left: Vec<(&ScopeRow, ScopeMode)> = Vec::new();
    for (place, row) in rows.iter().enumerate() {
        let inside_another = closures
            .iter()
            .enumerate()
            .any(|(other, closure)| other != place && closure.contains(&row.id));
        if !inside_another {
            let mode = seating.stack[place].mode.unwrap_or(row.mode);
            left.push((row, mode));
        }
    }
    seating.seat = match left.as_slice() {
        [] => ScopeId::ROOT,
        [(only, ScopeMode::Full)] => only.id,
        _ => {
            left.sort_by(|a, b| a.0.name.cmp(&b.0.name));
            let members: Vec<ScopeId> = left.iter().map(|(row, _)| row.id).collect();
            match scopes.combined_of(&members) {
                Some(row) => row.id,
                None => {
                    let names: Vec<&str> = left.iter().map(|(row, _)| row.name.as_str()).collect();
                    let name = if names.len() == 1 {
                        format!("{}+", names[0])
                    } else {
                        names.join("+")
                    };
                    let row = ScopeRow {
                        id: scopes.next_id(),
                        name,
                        members,
                        created: now_of(txn)?,
                        ..ScopeRow::default()
                    };
                    txn.unviewed_mut().put_scope(&row)?;
                    row.id
                }
            }
        }
    };
    Ok(seating)
}

/// One element that stands in for another (section 31.3, "Shadowing").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shadow {
    /// The element that stands in.
    pub by: NodeId,
    /// The one it shadows.
    pub of: NodeId,
    /// The scope the one that stands in lives in.
    pub scope: ScopeId,
}

/// The shadows of the store.
pub fn shadows(txn: &dyn Txn) -> MemResult<Vec<Shadow>> {
    match txn.unviewed().meta(SHADOWS_KEY)? {
        Some(text) => serde_json::from_str(&text).map_err(|e| {
            MemError::Store(mem_types::StoreError::Corrupt(format!(
                "the stored shadows cannot be read: {e}"
            )))
        }),
        None => Ok(Vec::new()),
    }
}

/// Notes where an element lives and what it shadows, so that a view finds
/// the shadows it sees without reading every element. An element that
/// shadows nothing is taken off the list.
pub fn note_shadow(txn: &mut dyn Txn, node: &ElementNode) -> MemResult<()> {
    let mut all = shadows(txn)?;
    let before = all.clone();
    all.retain(|shadow| shadow.by != node.node);
    if let Some(of) = node.shadows
        && node.state.is_live()
    {
        all.push(Shadow {
            by: node.node,
            of,
            scope: node.scope,
        });
        all.sort_by_key(|shadow| shadow.by);
    }
    if all != before {
        let text = serde_json::to_string(&all).map_err(|e| {
            MemError::Store(mem_types::StoreError::Engine(format!(
                "the shadows cannot be written: {e}"
            )))
        })?;
        txn.unviewed_mut().put_meta(SHADOWS_KEY, &text)?;
    }
    Ok(())
}

/// Takes a deleted element off the list of shadows, whether it stood in
/// for another or another stood in for it.
pub fn forget(txn: &mut dyn Txn, node: NodeId) -> MemResult<()> {
    let all = shadows(txn)?;
    let kept: Vec<Shadow> = all
        .iter()
        .copied()
        .filter(|shadow| shadow.by != node && shadow.of != node)
        .collect();
    if kept != all {
        let text = serde_json::to_string(&kept).map_err(|e| {
            MemError::Store(mem_types::StoreError::Engine(format!(
                "the shadows cannot be written: {e}"
            )))
        })?;
        txn.unviewed_mut().put_meta(SHADOWS_KEY, &text)?;
    }
    Ok(())
}

/// How a view holds the scopes it loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held<'a> {
    /// As the session's stack and the scopes themselves say.
    ByStack(&'a [StackEntry]),
    /// A command of the user's given outside any session: held to no mode
    /// (section 31.2).
    Free,
}

/// The view of a seat (section 31.2), or nothing where the seat is the
/// root and the store holds no scope: the store is then read as it stands,
/// bit for bit as before scopes (section 31.12, rule 21).
pub fn view_of(
    txn: &dyn Txn,
    env: &Env<'_>,
    seat: ScopeId,
    held: Held<'_>,
) -> MemResult<Option<View>> {
    let scopes = Scopes::read(txn)?;
    if seat.is_root() && scopes.none_stored() {
        return Ok(None);
    }
    let stack: &[StackEntry] = match held {
        Held::ByStack(stack) => stack,
        Held::Free => &[],
    };
    let own_mode = |id: ScopeId| scopes.get(id).map_or(ScopeMode::Full, |row| row.mode);
    let plain_mode = |id: ScopeId| {
        stack.iter().find(|entry| entry.scope == id).map_or_else(
            || own_mode(id),
            |entry| entry.mode.unwrap_or_else(|| own_mode(id)),
        )
    };
    let mode_of = |id: ScopeId| -> ScopeMode {
        if id == seat || held == Held::Free {
            return ScopeMode::Full;
        }
        match scopes.get(id) {
            Some(row) if row.is_combined() => row
                .members
                .iter()
                .map(|member| plain_mode(*member))
                .min()
                .unwrap_or(ScopeMode::Full),
            _ => plain_mode(id),
        }
    };
    let closure = scopes.closure(seat);
    let stack_closures: Vec<BTreeSet<ScopeId>> = stack
        .iter()
        .map(|entry| scopes.closure(entry.scope))
        .collect();
    let mut loaded: Vec<Loaded> = closure
        .iter()
        .map(|id| Loaded {
            scope: *id,
            name: scopes.name_of(*id),
            mode: mode_of(*id),
            closure: scopes.closure(*id),
        })
        .collect();
    // Precedence (section 31.2): the narrower; the earlier place in the
    // stack of the first named scope that has it in its closure; the name.
    loaded.sort_by(|a, b| {
        let place = |of: &Loaded| {
            stack_closures
                .iter()
                .position(|closure| closure.contains(&of.scope))
                .unwrap_or(usize::MAX)
        };
        (b.scope == seat)
            .cmp(&(a.scope == seat))
            .then(b.closure.len().cmp(&a.closure.len()))
            .then(place(a).cmp(&place(b)))
            .then(a.name.cmp(&b.name))
    });

    let wide = txn.unviewed().store_wide()?;
    let lenders = match &wide {
        Some(wide) => lenders_of(txn, env, &scopes, &closure, stack, wide)?,
        None => Vec::new(),
    };
    let drawn = if seat.is_root() {
        BTreeMap::new()
    } else {
        txn.unviewed()
            .view_wide(seat)?
            .map(|wide| wide.drawn)
            .unwrap_or_default()
    };

    // The shadows this view sees: the one that stands in is visible, and
    // where two stand in for the same element the narrower is taken.
    let rank = |scope: ScopeId| loaded.iter().position(|l| l.scope == scope);
    let mut shadow_of = BTreeMap::new();
    let mut shadowed_by: BTreeMap<NodeId, (usize, NodeId)> = BTreeMap::new();
    for shadow in shadows(txn)? {
        let Some(place) = rank(shadow.scope) else {
            continue;
        };
        shadow_of.insert(shadow.by, shadow.of);
        match shadowed_by.get(&shadow.of) {
            Some((held, _)) if *held <= place => {}
            _ => {
                shadowed_by.insert(shadow.of, (place, shadow.by));
            }
        }
    }
    Ok(Some(View {
        seat,
        loaded,
        lenders,
        drawn,
        shadow_of,
        shadowed_by: shadowed_by
            .into_iter()
            .map(|(of, (_, by))| (of, by))
            .collect(),
        all: false,
    }))
}

/// What a listing says of an element besides its state (section 31.3): the
/// scope of one outside the view, shown because the command asked for all,
/// and the element that stands in for one that is shadowed.
pub fn marks_of(txn: &dyn Txn, node: &ElementNode) -> MemResult<Vec<String>> {
    let Some(view) = txn.view() else {
        return Ok(Vec::new());
    };
    let mut marks = Vec::new();
    if !view.loads(node.scope) {
        marks.push(format!("scope {}", Scopes::read(txn)?.name_of(node.scope)));
    }
    if let Some(by) = view.shadowed_by.get(&node.node)
        && let Some(by) = txn.unviewed().element_node(*by)?
    {
        marks.push(format!("shadowed by e{}", by.current.get()));
    }
    Ok(marks)
}

/// Whether an element is outside the view the transaction is read through
/// and shown only because the command asked for all. Such an element is
/// read and nothing more: no occasion is opened for it.
pub fn outside(txn: &dyn Txn, node: &ElementNode) -> bool {
    txn.view().is_some_and(|view| !view.loads(node.scope))
}

/// The near siblings that lend to a view (section 31.7).
fn lenders_of(
    txn: &dyn Txn,
    env: &Env<'_>,
    scopes: &Scopes,
    loaded: &BTreeSet<ScopeId>,
    stack: &[StackEntry],
    wide: &mem_types::StoreWide,
) -> MemResult<Vec<Lender>> {
    let most = usize::try_from(env.config.scope_k).unwrap_or(usize::MAX);
    if most == 0 || stack.is_empty() {
        return Ok(Vec::new());
    }
    let Some(calibration) = rows::calibration_in_use(txn.unviewed(), env, wide)? else {
        return Ok(Vec::new());
    };
    let usable = |row: &ScopeRow| {
        row.about_vector
            .as_ref()
            .filter(|vector| vector.by == calibration.component && !row.about.is_empty())
            .cloned()
    };
    let mut best: BTreeMap<ScopeId, f64> = BTreeMap::new();
    for entry in stack {
        let Some(named) = scopes.get(entry.scope) else {
            continue;
        };
        let Some(vector) = usable(named) else {
            continue;
        };
        let parents = scopes.parents_of(named.id);
        let mut near: Vec<(f64, &ScopeRow)> = Vec::new();
        for other in scopes.all() {
            if other.id == named.id
                || other.id.is_root()
                || other.is_combined()
                || loaded.contains(&other.id)
                || !scopes
                    .parents_of(other.id)
                    .iter()
                    .any(|parent| parents.contains(parent))
            {
                continue;
            }
            let Some(theirs) = usable(other) else {
                continue;
            };
            let presence = env.meaning.near(&calibration, &vector, &theirs);
            if presence >= env.config.near_call {
                near.push((presence, other));
            }
        }
        near.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
        for (presence, sibling) in near.into_iter().take(most) {
            let held = best.entry(sibling.id).or_insert(presence);
            *held = held.max(presence);
        }
    }
    let mut lenders: Vec<Lender> = best
        .into_iter()
        .map(|(sibling, presence)| {
            // Its own records, and those of every combined scope that has
            // it as a member and whose other members are loaded.
            let mut lent = vec![sibling];
            lent.extend(
                scopes
                    .all()
                    .filter(|row| {
                        row.is_combined()
                            && row.members.contains(&sibling)
                            && row
                                .members
                                .iter()
                                .all(|member| *member == sibling || loaded.contains(member))
                    })
                    .map(|row| row.id),
            );
            Lender {
                sibling,
                name: scopes.name_of(sibling),
                presence,
                scopes: lent,
            }
        })
        .collect();
    lenders.sort_by(|a, b| b.presence.total_cmp(&a.presence).then(a.name.cmp(&b.name)));
    Ok(lenders)
}

/// The refusal for an element outside the view (section 31.3).
pub fn out_of_scope(scopes: &Scopes, node: &ElementNode) -> MemError {
    MemError::refused(
        ErrorCode::OutOfScope,
        format!(
            "that element lives in the scope {:?}, which this session does not load",
            scopes.name_of(node.scope)
        ),
    )
}

/// Refuses a command that needs a scope held `full` where the view holds
/// it in less (section 31.3). With no view there is nothing to refuse.
pub fn require_full(txn: &dyn Txn, scope: ScopeId) -> MemResult<()> {
    let Some(view) = txn.view() else {
        return Ok(());
    };
    match view.loaded.iter().find(|loaded| loaded.scope == scope) {
        Some(loaded) if loaded.mode == ScopeMode::Full => Ok(()),
        Some(loaded) => Err(MemError::refused(
            ErrorCode::ScopeMode,
            format!(
                "the scope {:?} is held {}, and this needs it held full",
                loaded.name,
                loaded.mode.as_str()
            ),
        )),
        None => Err(MemError::refused(
            ErrorCode::OutOfScope,
            format!(
                "this session does not load the scope {:?}",
                Scopes::read(txn)?.name_of(scope)
            ),
        )),
    }
}

/// The scope a name given with a command stands for, in the view of the
/// transaction: a loaded scope, or with no view any scope of the store.
pub fn named_in_view(txn: &dyn Txn, name: &str) -> MemResult<ScopeId> {
    let scopes = Scopes::read(txn)?;
    let row = scopes.require(name)?;
    match txn.view() {
        Some(view) if !view.loads(row.id) => Err(MemError::refused(
            ErrorCode::OutOfScope,
            format!("this session does not load the scope {name:?}"),
        )),
        _ => Ok(row.id),
    }
}
