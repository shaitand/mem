// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `mem store join` (SPEC.md section 31.2): a store a project has from
//! before scopes is brought into the shared store as a scope of it. The
//! project's own store becomes the project's scope; the common store of
//! section 30.4 becomes `global`. Ids are given anew. The store joined
//! keeps its files as they were, with a note beside them that says where
//! it went, and is not used again.

use crate::client::{Caller, Client};
use crate::home::{
    COMMON_STORE, Chosen, GLOBAL_SCOPE, Home, JOINED_FILE, Place, SHARED_STORE, has_store,
    named_store,
};
use crate::serve::JOINS_FOLDER;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn connect(home: &Home) -> Result<Client, String> {
    let wait = Duration::from_millis(home.config.serve_wait);
    Client::connect(home, wait, None).map_err(|error| {
        format!(
            "the store process of {} could not be reached: {error}",
            home.folder.display()
        )
    })
}

fn ask(home: &Home, op: &str, args: Value) -> Result<Value, String> {
    let mut client = connect(home)?;
    let outcome = ask_on(&mut client, home, op, args);
    client.bye();
    outcome
}

fn ask_on(client: &mut Client, home: &Home, op: &str, args: Value) -> Result<Value, String> {
    match client.ask(&Caller::default(), op, args) {
        Err(error) => Err(format!(
            "the store process of {} could not be reached: {error}",
            home.folder.display()
        )),
        Ok(Err(refusal)) => Err(format!("{}: {}", refusal.code.as_str(), refusal.message)),
        Ok(Ok(value)) => Ok(value),
    }
}

/// Moves a file, by copying it where the two folders are on different
/// media.
fn carry(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(error) = std::fs::copy(from, to) {
        // Nothing half copied is left where the shared store would read.
        let _ = std::fs::remove_file(to);
        return Err(error);
    }
    std::fs::remove_file(from)
}

/// What names a store among the joins a shared store has made: its
/// folder, in the one form the file system gives for it.
fn name_of(store: &Path) -> String {
    std::fs::canonicalize(store)
        .unwrap_or_else(|_| store.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Which store from before scopes a join brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    /// The project's own, which becomes the project's scope.
    Own,
    /// The common store, which becomes `global`.
    Common,
}

/// The store `mem store join [own|common]` means. With no word it is the
/// store the project uses, where that is one from before scopes; else
/// the project's own where it was never joined. The common store is
/// joined by a project that uses it, or by name: what it holds becomes
/// `global`, which is more than one project's.
fn which(place: &Place, word: Option<&str>) -> Result<Which, String> {
    match word {
        Some("own") => Ok(Which::Own),
        Some("common") => Ok(Which::Common),
        Some(other) => Err(format!(
            "bad_argument: `mem store join {other}` is not known; it takes nothing, `own` or `common`"
        )),
        None => match place.chosen {
            Chosen::Own => Ok(Which::Own),
            Chosen::Common => Ok(Which::Common),
            _ if place.own_unjoined() => Ok(Which::Own),
            _ => Err(format!(
                "this project has no store from before scopes to join\n{}",
                place.described()
            )),
        },
    }
}

/// Brings the export of `source` into the shared store, unless that store
/// holds a join of it already. From the export until this returns, the
/// store joined answers nothing: what the export holds is all it holds.
fn bring(source: &Path, from: &Home, into: &Home, scope: &str) -> Result<Value, String> {
    let named = name_of(source);
    // An earlier run may have got as far as the join and no further.
    let before = ask(into, "join", json!({ "from": named }))?;
    if before["joined"].as_bool() == Some(true) {
        return Ok(before);
    }
    // One connection to the store joined, from its export to the end of
    // the join: the store is closed for this connection, its process
    // stays while the connection does, and it opens again should this
    // command die before it says the join has ended.
    let mut source_side = connect(from)?;
    let outcome = bring_over(&mut source_side, &named, from, into, scope);
    // Said on the connection the store was closed for. Were it lost, the
    // store has opened already: it is closed for no longer than that
    // connection lasts.
    let _ = ask_on(&mut source_side, from, "join-end", json!({}));
    source_side.bye();
    outcome
}

/// The export of the store joined, carried to the shared store and read
/// there.
fn bring_over(
    source_side: &mut Client,
    named: &str,
    from: &Home,
    into: &Home,
    scope: &str,
) -> Result<Value, String> {
    // The store joined writes its export among its own files; it is
    // carried to the shared store's, which reads it from there.
    let written = ask_on(source_side, from, "export", json!({ "own": true }))?;
    let export = PathBuf::from(written["path"].as_str().unwrap_or_default());
    let joins = into.folder.join(JOINS_FOLDER);
    let carried = export
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| "the export has no name".to_owned())
        .and_then(|name| {
            std::fs::create_dir_all(&joins)
                .and_then(|()| carry(&export, &joins.join(&name)))
                .map_err(|error| format!("{}: {error}", joins.display()))
                .map(|()| name)
        });
    let name = match carried {
        Ok(name) => name,
        Err(message) => {
            let _ = std::fs::remove_file(&export);
            return Err(message);
        }
    };
    let asked = ask(
        into,
        "join",
        json!({ "file": name, "scope": scope, "from": named }),
    );
    if asked.is_err() {
        let _ = std::fs::remove_file(joins.join(&name));
    }
    asked
}

/// `mem store join [own|common]`: joins a store from before scopes into
/// the shared store. Gives what to tell the user.
pub fn run(folder: Option<&Path>, word: Option<&str>) -> Result<String, String> {
    if named_store().is_some() {
        return Err(
            "MEM_HOME names the store, so there is no project whose store could be joined"
                .to_owned(),
        );
    }
    let mut place = Place::of(folder);
    if let Some(problem) = place.problem() {
        return Err(problem);
    }
    let which = which(&place, word)?;
    let (source, scope) = match which {
        Which::Own => (place.entry.clone(), place.scope.clone()),
        Which::Common => (place.stores.join(COMMON_STORE), GLOBAL_SCOPE.to_owned()),
    };
    let marker = source.join(JOINED_FILE);
    if marker.exists() {
        return Err(format!(
            "{} was joined before: {}",
            source.display(),
            marker.display()
        ));
    }
    if !has_store(&source) {
        return Err(match which {
            Which::Own => format!(
                "this project has no store of its own from before scopes to join\n{}",
                place.described()
            ),
            Which::Common => format!(
                "there is no common store from before scopes to join\n{}",
                place.described()
            ),
        });
    }
    let target = place.stores.join(SHARED_STORE);
    let from = Home::at(source.clone())?;
    let into = Home::at(target.clone())?;
    let joined = bring(&source, &from, &into, &scope)?;
    let scope = joined["scope"].as_str().unwrap_or(&scope).to_owned();

    // From here the join has happened, and the shared store holds that it
    // has. Say so beside the store joined, so that its projects follow it.
    let note = json!({
        "into": target.to_string_lossy(),
        "scope": scope,
        "elements": joined["elements"],
    });
    std::fs::write(&marker, format!("{note:#}\n")).map_err(|error| {
        format!(
            "joined, but {}: {error}. Run `mem store join` again to write the note; nothing is brought twice",
            marker.display()
        )
    })?;
    // The project moves only where the store joined is the one it used.
    let used = match which {
        Which::Own => place.chosen == Chosen::Own,
        Which::Common => place.chosen == Chosen::Common,
    };
    if used {
        place
            .choose(Chosen::Shared)
            .and_then(|()| {
                if which == Which::Common {
                    let stack = vec![place.scope.clone(), GLOBAL_SCOPE.to_owned()];
                    place.set_stack(Some(stack))
                } else {
                    Ok(())
                }
            })
            .map_err(|error| format!("joined, but {}: {error}", place.entry.display()))?;
    }

    let brought = format!(
        "{} elements, {} triggers, {} situations, {} entries of relationship vectors",
        joined["elements"], joined["triggers"], joined["situations"], joined["weights"],
    );
    let mut lines = vec![if joined["again"].as_bool() == Some(true) {
        format!(
            "{} had been joined into the shared store as the scope {scope} ({brought}); nothing was brought again, and the note beside it is written now",
            source.display()
        )
    } else {
        format!(
            "joined {} into the shared store as the scope {scope}: {brought}",
            source.display()
        )
    }];
    if joined["recompute_owed"].as_bool() == Some(true) {
        lines.push(
            "The two stores were made with different meaning components, so the meaning vectors were not brought: run `mem recompute` in this project."
                .to_owned(),
        );
    }
    lines.push(format!(
        "The files of {} are as they were and are not used again; its history of turns stays there.",
        source.display()
    ));
    // Read again: what the project uses and loads may follow from the
    // join without its file having changed.
    let now = Place::at(&place.stores, &place.root);
    if which == Which::Common && !now.chosen.before_scopes() && !now.loads_global() {
        lines.push(format!(
            "This project does not load `{GLOBAL_SCOPE}`: `mem store common` has it do so."
        ));
    }
    lines.push(now.described());
    lines.push("A session that is under way moves at its next prompt.".to_owned());
    Ok(lines.join("\n"))
}
