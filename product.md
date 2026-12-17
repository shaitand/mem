# The finished system: scope and acceptance

What "done" means for the memory system as a standalone product. The behaviour is defined by `rules.md`, `live-test.md` section 9 and `semantic-layer.md`, to be merged into one specification before code is written.

Status: scope. Not built.

## 1. Parts

| Part | What it does |
|---|---|
| Engine | Nodes, relationship vectors, calling, rings and order, round close, fade, pruning, traces, idle pass. Pure arithmetic, no input or output |
| Meaning | The replaceable meaning component: built-in static model, configured server, or none; calibration; exact-word index |
| Store | One database file. Transactions, schema versions with migration, safe use by several sessions at once, integrity check, backup, export and import |
| Attention | Reads a model's transcript and attributes thinking to elements. Also accepts attention reported by any other harness |
| Command line | Every operation: write, look, search, respond, revise, fade, list, offer, close a round, idle pass, index documents, statistics, health check, export, import, configuration |
| Server | The same operations as tools over the Model Context Protocol, so a model can use the memory directly |
| Hooks | Commands for Claude Code's hook points: offer at the prompt and before an action, record after it, close the turn and measure attention at the end |
| Package | One unit that installs the program, the server registration and the hooks |

Not in scope: export for training (the records are kept in a shape that allows it later).

## 2. Toolchain

A C compiler is installed beside Rust (WinLibs MinGW-w64 GCC, checked against its published hash). It supplies the standard linker tools, and allows SQLite and the vulnerability scanners to be built. The linker set-up used for release builds is the one the test suite runs against.

## 3. Quality gates

All must pass, from one command.

| Gate | Tool |
|---|---|
| Format | `cargo fmt --check` |
| Lint | `cargo clippy --all-targets -- -D warnings`; unsafe code forbidden in the project's own crates |
| Known vulnerabilities in dependencies | `cargo audit` |
| Licences, banned and duplicate dependencies, sources | `cargo deny` |
| Unused dependencies | `cargo machete` |
| Undefined behaviour in the engine | Miri, on a nightly toolchain kept beside the stable one |
| Hostile input | Property tests on every parser: transcript reader, import, server requests, document indexer |
| Security review | Paths outside allowed folders, stored text treated as data and never as instructions, size limits, file permissions, the configured server address |

## 4. Tests

- **Unit:** one per rule of the specification, named for the behaviour, failing if the rule is broken.
- **Property:** the things that must never happen (showing, time or rarity changes a weight; fade leaves an element worse off or touches another), over random sequences.
- **Functional, complete:** every command and every server tool end to end against a real store; the hook commands against recorded inputs; the protocol exchange with a scripted client; persistence across restarts and after an interrupted write; two sessions at once; migration from an older schema; each form of the meaning component; a large store within a stated time per turn.
- **Scenario:** the test worlds, scripted, as regression checks of wiring.
- **With a real model:** `live-test.md`, against no memory, a flat file, and a flat file with a library. Run separately; its results are reported, not gated.

## 5. Documents

Read-me, the specification, a usage guide, a configuration reference, a change log.

## 6. Open

- Licence for the project: not chosen.
- Where the project lives: it is in a folder the app made for this session.
