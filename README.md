# mem

A memory and reminder system for language models, for both details and
procedures. It calls its own contents to mind: facts, commitments, procedures
and cautions are offered when the work calls for them, and each is weighed by
the attention it is given. What is attended to grows stronger; what is
consistently passed over fades toward pruning.

[SPEC.md](SPEC.md) is the single authority for how it behaves.

## Layout

| Path | What it holds |
| --- | --- |
| `crates/` | The product: eight Rust crates. `mem` is the program (store process, command line, tool server, hook commands); `mem-core` is the engine. |
| `plugin/` | The package that installs the program into Claude Code: tool server and hook registrations. |
| `models/` | The built-in meaning-vector table, `potion-base-8M` (third party, see below). |
| `SPEC.md` | The specification. Tests are named after its sections. |
| `legacy/`, `store-stress/` | Earlier work and the storage measurements behind the specification. Kept as material; not built with the workspace. |
| `livetest/work/` | The small project used for live sessions against a real model. |
| `*.md` at the root | Earlier design documents. Where they differ from `SPEC.md`, `SPEC.md` is right. |

## Build and test

Rust 1.100 or later.

```
cargo build --release -p mem
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Install into Claude Code

Assemble the package in a folder that will stay where it is, since Claude Code
reads a folder marketplace in place:

1. Copy `.claude-plugin/` and `plugin/` to that folder.
2. Copy the release program to `plugin/bin/` and `models/` to `plugin/models/`.
3. Run `claude plugin marketplace add <folder>` and then
   `claude plugin install mem@mem-local --scope user`.

On Linux the steps are the same; the program is `mem`, not `mem.exe`.

## Projects, scopes and stores

What is true in one project may not be true in another, so every project
begins blank. A project is the nearest folder at or above the working folder
that holds `.git`, else the working folder itself. It is a *scope* of one
shared store, named `project/<name>`: a session sees what was written in the
scopes it has loaded and nothing else, and what it learns is shared among
them by how much of its attention each has drawn (SPEC.md section 31).

```
mem scope                              # the stack, the seat and the scopes of the store
mem scope add role/reviewer reviews changes before they merge
mem scope default project/x role/reviewer:weights   # this project's stack
mem scope agent reviewer role/reviewer # what an agent of that name adds
mem scope use role/reviewer            # this session, from its next prompt
mem store common                       # also load `global`, shared by every project told to
mem store project                      # stop loading it
```

`MEM_SCOPES` names scopes for one client. A scope is held `read`, `weights` or
`full`, written `name:mode`. A mode is an arrangement among those who share a
store, not a lock.

A project whose data has to be kept apart is given a store of its own. Nothing
crosses between two stores.

```
mem store                  # which store this project uses
mem store use NAME         # an alternate store, by name or by folder
mem store shared           # back to the shared store
mem store join [own|common]  # bring a store from before scopes into the shared one
```

Which store a project uses is yours to change, at the command line. The model
has `mem_store` to say which is in use and to load `global`, and is told to do
that only when you say so. No store is changed by a move.

A project that already had a store of its own from an earlier version goes on
using it until `mem store join` brings it in as the project's scope; the old
folder is left as it was. The common store of that version comes in as
`global`. `mem store` names any such store that is still to be joined, and
`mem store join own` or `mem store join common` brings the one named. A store
is brought once: a join that was interrupted is finished by running it again.

The stores are kept in `.mem` in the user's profile folder on Windows, and in
`$XDG_DATA_HOME/mem` or `~/.local/share/mem` elsewhere: `shared/` is the
shared store, `alternate/` holds the alternate ones, and `projects/` one entry
for each project. `MEM_STORES` names another folder for them. `MEM_HOME` names
one store outright, for everything.

## Learning from what happened

In an idle pass the memory brings back the turns most worth a second look:
those rated worse, cut in on, failed and then done, faded, or costly in
thought. What is written from one starts with the thinking that the work
itself took and that no element had claimed (SPEC.md section 32).

```
mem merge KEEP DROP        # fold one element into another; no attention is lost
mem why ID [TURN]          # why an element was offered, or was not
mem health                 # warns when a seat's turns go unmeasured
```

Nothing is learned from such a turn until a pass reviews it, and a review
needs a model. To have one made at the end of each session, set this in the
store's `config.json`:

```
"idle_command": "mem idle drive"
```

It runs `claude -p`, allowed the memory's tools and no others, only when a
pass is due, and it spends your own model use; nothing sets it for you. Where
`claude` is not on the search path, or another harness is wanted, name the
program after two dashes: `mem idle drive -- "C:\path to\claude.exe"
--allowedTools mcp__plugin_mem_mem -p`. The prompt is added after the last
word, so an option that takes a list of words, as `--allowedTools` does, must
not be the last one. Without the setting, the end of a session runs the part
of the pass that needs no model.

## Licence

Copyright (C) 2026 Michael Fread

This program is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version.

This program is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A
PARTICULAR PURPOSE. See the GNU General Public License for more details.

You should have received a copy of the GNU General Public License along with
this program, in the file [LICENSE](LICENSE). If not, see
<https://www.gnu.org/licenses/>.

### Third-party material

`models/potion-base-8M` is not part of this work and is not under the licence
above. It is distributed under the MIT licence; see
[models/potion-base-8M/NOTICE.md](models/potion-base-8M/NOTICE.md).

The Rust crates this program depends on are fetched by Cargo and carry their
own licences, all of them compatible with the GNU General Public License,
version 3.
