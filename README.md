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

## A store for each project

What is true in one project may not be true in another, so every project
begins with a store of its own and nothing in it. A project is the nearest
folder at or above the working folder that holds `.git`, else the working
folder itself.

```
mem store            # which store this project uses
mem store common     # use the store shared by every project told to
mem store project    # go back to the project's own store
```

The model has the same switch as the tool `mem_store`, and is told to use it
only when you say so. Neither store is changed by a move.

The stores are kept in `.mem` in the user's profile folder on Windows, and in
`$XDG_DATA_HOME/mem` or `~/.local/share/mem` elsewhere: `projects/` holds one
folder for each project and `common/` the common store. `MEM_STORES` names
another folder for them. `MEM_HOME` names one store outright, for everything.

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
