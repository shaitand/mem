// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Where the store lives, and its configuration (SPEC.md sections 22.2 and
//! 30.4): one folder that holds the shards, the configuration file beside
//! them, the state of the transcript reader and the backups. Each project
//! is a scope of the shared store unless it was given an alternate store,
//! or still has a store from before scopes (section 31.2).

use mem_types::Config;
use std::path::{Path, PathBuf};

/// The environment variable that names the store's folder.
pub const HOME_ENV: &str = "MEM_HOME";
/// The environment variable that names the folder holding every store:
/// one for each project, and the common one.
pub const STORES_ENV: &str = "MEM_STORES";
/// The environment variable that names the project's folder.
pub const PROJECT_ENV: &str = "MEM_PROJECT";
/// The harness's own name for the project's folder, read where
/// `MEM_PROJECT` is not set.
pub const HARNESS_PROJECT_ENV: &str = "CLAUDE_PROJECT_DIR";
/// The file in a project's folder among the stores that says which
/// project it is and which store it uses.
pub const PROJECT_FILE: &str = "project.json";
/// The environment variable that names the folder of the built-in table.
pub const MODELS_ENV: &str = "MEM_MODELS";
/// The environment variable the command line reads the session from
/// (section 30.2).
pub const SESSION_ENV: &str = "MEM_SESSION";
/// The variable that names scopes for a session to load before any other
/// (section 31.2).
pub const SCOPES_ENV: &str = "MEM_SCOPES";
/// The variable that names the agent, where no hook reports one.
pub const AGENT_ENV: &str = "MEM_AGENT";
/// The configuration file, beside the store.
pub const CONFIG_FILE: &str = "config.json";

/// The store's folder and the configuration in effect.
#[derive(Clone, Debug)]
pub struct Home {
    /// The folder.
    pub folder: PathBuf,
    /// The configuration: the file's keys over the defaults.
    pub config: Config,
}

/// The folder that holds every store when `MEM_STORES` is not set.
///
/// On Windows it is `.mem` in the user's profile folder, not a folder
/// under `%LOCALAPPDATA%`: a packaged app is given a private copy of that
/// folder, so a store there would be seen by that app alone and deleted
/// with it. Elsewhere it is `mem` in the user's data folder.
pub fn default_folder() -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(windows) {
        if let Some(profile) = var("USERPROFILE") {
            return PathBuf::from(profile).join(".mem");
        }
    } else if let Some(data) = var("XDG_DATA_HOME") {
        return PathBuf::from(data).join("mem");
    }
    match var("HOME").or_else(|| var("USERPROFILE")) {
        Some(home) => PathBuf::from(home).join(".local").join("share").join("mem"),
        None => PathBuf::from(".mem"),
    }
}

impl Home {
    /// The home of the project the program is run in: see
    /// [`Home::for_folder`].
    pub fn from_env() -> Result<Home, String> {
        Home::for_folder(None)
    }

    /// The home for a folder. `MEM_HOME`, where it is set, names the
    /// store and nothing else is looked at. Otherwise it is the store of
    /// the project the folder lies in, or the common store where that
    /// project was told to use it ([`Place`]). With no folder given, the
    /// folder the program is run in.
    pub fn for_folder(folder: Option<&Path>) -> Result<Home, String> {
        if let Some(named) = named_store() {
            return Home::at(named);
        }
        let mut place = Place::of(folder);
        // A project whose settings cannot be read is given no store: the
        // settings may be what keeps its data apart.
        if let Some(problem) = place.problem() {
            return Err(problem);
        }
        place.note();
        Home::at(place.store())
    }

    /// The home in a folder. A configuration file that is absent gives the
    /// defaults; one that does not parse, or holds a value out of its
    /// range, is an error that names what is wrong (section 24).
    pub fn at(folder: PathBuf) -> Result<Home, String> {
        let file = folder.join(CONFIG_FILE);
        let config = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str::<Config>(&text)
                .map_err(|error| format!("{}: {error}", file.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(error) => return Err(format!("{}: {error}", file.display())),
        };
        if let Err(issues) = config.validate() {
            let all: Vec<String> = issues.iter().map(ToString::to_string).collect();
            return Err(format!("{}: {}", file.display(), all.join("; ")));
        }
        Ok(Home { folder, config })
    }

    /// The path of each shard, in order. `store_paths` where it is given.
    /// Otherwise the files `shard-0.db`, `shard-1.db` and so on in the
    /// folder: as many as are there when the store has been made (a store
    /// keeps its number), and `store_shards` of them when it has not.
    pub fn shard_paths(&self) -> Vec<PathBuf> {
        if !self.config.store_paths.is_empty() {
            return self.config.store_paths.iter().map(PathBuf::from).collect();
        }
        let configured = usize::try_from(self.config.store_shards)
            .unwrap_or(1)
            .max(1);
        let made = mem_store_sql::shard_paths(&self.folder, 4096)
            .iter()
            .take_while(|path| path.exists())
            .count();
        let count = if made == 0 { configured } else { made };
        mem_store_sql::shard_paths(&self.folder, count)
    }

    /// Where the transcript reader keeps what it has read.
    pub fn state_folder(&self) -> PathBuf {
        self.folder.join("transcripts")
    }

    /// Where backups are written when no path is given.
    pub fn backups(&self) -> PathBuf {
        self.folder.join("backups")
    }

    /// The folder of the built-in table: `MEM_MODELS` where it is set,
    /// else `models/<table>` beside the program or one folder above it.
    pub fn models() -> PathBuf {
        let table = mem_types::config::BUILTIN_TABLE;
        if let Some(named) = std::env::var_os(MODELS_ENV).filter(|value| !value.is_empty()) {
            return PathBuf::from(named);
        }
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        if let Some(folder) = beside {
            for base in [Some(folder.as_path()), folder.parent()]
                .into_iter()
                .flatten()
            {
                let candidate = base.join("models").join(table);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
        PathBuf::from("models").join(table)
    }
}

/// The store `MEM_HOME` names, where it names one. A store named this way
/// is used whatever the project.
pub fn named_store() -> Option<PathBuf> {
    std::env::var_os(HOME_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The folder that holds every store: `MEM_STORES`, or the default one.
pub fn stores_folder() -> PathBuf {
    std::env::var_os(STORES_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(default_folder, PathBuf::from)
}

/// The folder of the shared store among the stores (section 31.2).
pub const SHARED_STORE: &str = "shared";
/// The folder of the common store of section 30.4, where there is one.
pub const COMMON_STORE: &str = "common";
/// The folder that holds the alternate stores that are named.
pub const ALTERNATE_STORES: &str = "alternate";
/// The scope every project can be told to load.
pub const GLOBAL_SCOPE: &str = "global";
/// The file a store that was joined into another keeps, saying where to.
pub const JOINED_FILE: &str = "joined.json";

/// Which store a project uses (section 31.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chosen {
    /// The shared store, in which the project is a scope: what a project
    /// met for the first time uses.
    Shared,
    /// A store of its own from before scopes (section 30.4), in its entry.
    /// The project goes on using it until it is joined or moved.
    Own,
    /// The common store from before scopes, which the project was told to
    /// use. The projects told so go on using it together.
    Common,
    /// An alternate store by name, `alternate/<name>` among the stores:
    /// for a project whose data has to be kept apart.
    Alternate(String),
    /// An alternate store at a folder, which may be on other media.
    At(PathBuf),
}

impl Chosen {
    /// The text for it, as `project.json` holds it.
    pub fn as_text(&self) -> String {
        match self {
            Chosen::Shared => "shared".to_owned(),
            Chosen::Own => "project".to_owned(),
            Chosen::Common => "common".to_owned(),
            Chosen::Alternate(name) => format!("alternate:{name}"),
            Chosen::At(folder) => format!("path:{}", folder.to_string_lossy()),
        }
    }

    /// The choice a text of `project.json` names.
    pub fn from_text(text: &str) -> Option<Chosen> {
        match text {
            "shared" => Some(Chosen::Shared),
            "project" => Some(Chosen::Own),
            "common" => Some(Chosen::Common),
            _ => match text.split_once(':') {
                Some(("alternate", name)) if valid_store_name(name) => {
                    Some(Chosen::Alternate(name.to_owned()))
                }
                Some(("path", folder)) if !folder.is_empty() => {
                    Some(Chosen::At(PathBuf::from(folder)))
                }
                _ => None,
            },
        }
    }

    /// Whether the store is one from before scopes, in which the project
    /// is no scope: its sessions sit in the root.
    pub fn before_scopes(&self) -> bool {
        matches!(self, Chosen::Own | Chosen::Common)
    }
}

/// Whether a word can name an alternate store: letters, digits, `-`, `_`
/// and `.`, and no more than 64 of them. It is a folder's name and nothing
/// else.
pub fn valid_store_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Whether a folder holds a store that has been made.
pub fn has_store(folder: &Path) -> bool {
    mem_store_sql::shard_paths(folder, 1)
        .first()
        .is_some_and(|shard| shard.exists())
}

/// A project among the stores: its folder, its entry under `projects`, the
/// store it uses, and what its sessions load there.
///
/// What is true in one project may not be true in another. A project is a
/// scope of the shared store, and its sessions see that scope and the
/// root: it begins with nothing of any other project's. It loads `global`
/// only once it is told to (`mem store common`). A project whose data has
/// to be kept apart is given an alternate store (`mem store use`).
#[derive(Clone, Debug)]
pub struct Place {
    /// The folder that holds every store.
    pub stores: PathBuf,
    /// The project's folder, as it is written.
    pub root: String,
    /// The project's folder among the stores: `projects/<name>-<hash>`.
    pub entry: PathBuf,
    /// The store the project uses.
    pub chosen: Chosen,
    /// The project's scope in a store with scopes: `project/<name>`.
    pub scope: String,
    /// The project's default stack where one was set; else it is the
    /// project's scope alone.
    pub stack: Option<Vec<String>>,
    /// The scope new elements go to, where the project names one.
    pub write_scope: Option<String>,
    /// The scopes to load before the default stack, by the agent name the
    /// harness reports.
    pub stack_by_agent: std::collections::BTreeMap<String, Vec<String>>,
    /// Whether the entry's file says what this holds.
    written: bool,
    /// Why the entry's file could not be read, where it is there and
    /// could not: it is left as it is, and nothing is written over it.
    pub unreadable: Option<String>,
}

/// Whether a folder holds a store from before scopes that has not been
/// joined into the shared store.
fn unjoined(folder: &Path) -> bool {
    has_store(folder) && !folder.join(JOINED_FILE).exists()
}

/// What a project's file holds: nothing where there is none, and why
/// where it is there and cannot be read. A file is an object; a `store` it
/// names is one of the texts of [`Chosen::as_text`]. A mark some editors
/// put before the first character is passed over.
fn read_project_file(file: &Path) -> Result<Option<serde_json::Value>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if !value.is_object() {
        return Err("it does not hold an object".to_owned());
    }
    match &value["store"] {
        serde_json::Value::Null => {}
        serde_json::Value::String(store) if Chosen::from_text(store).is_some() => {}
        other => return Err(format!("its `store` is {other}, which names no store")),
    }
    Ok(Some(value))
}

/// The folder of the main checkout, where `git_file` is the `.git` file of
/// one of its linked worktrees.
fn main_checkout(git_file: &Path, folder: &str) -> Option<String> {
    let text = std::fs::read_to_string(git_file).ok()?;
    let named = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let named = named.trim().replace('\\', "/");
    let (main, _) = named.rsplit_once("/.git/worktrees/")?;
    Some(crate::files::as_written(main, Some(folder)))
}

/// The folder of the project a folder lies in: the nearest folder at or
/// above it that holds `.git`, else the folder itself. A linked worktree
/// belongs to the project of its main checkout, so that every worktree of
/// a project shares the project's memory.
pub fn project_root(folder: &str) -> String {
    let start = crate::files::as_written(folder, None);
    let mut at = Some(Path::new(&start));
    while let Some(here) = at {
        let git = here.join(".git");
        if git.is_dir() {
            return crate::files::as_written(&here.to_string_lossy(), None);
        }
        if git.is_file() {
            let here = crate::files::as_written(&here.to_string_lossy(), None);
            return main_checkout(&git, &here).unwrap_or(here);
        }
        at = here.parent();
    }
    start
}

/// The name of a project's entry among the stores: the last part of its
/// folder, for the person who looks, and a hash of the whole folder in
/// normal form, which is what tells two projects apart.
pub fn project_key(root: &str) -> String {
    use sha2::{Digest, Sha256};
    let normal = crate::files::normal(root, None);
    let digest = Sha256::digest(normal.trim_end_matches('/').as_bytes());
    let hash: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let last = normal
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let name: String = last
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(32)
        .collect();
    if name.is_empty() {
        hash
    } else {
        format!("{name}-{hash}")
    }
}

impl Place {
    /// The place of the project a folder lies in, among the stores of
    /// `stores`.
    pub fn at(stores: &Path, folder: &str) -> Place {
        let root = project_root(folder);
        let key = project_key(&root);
        let entry = stores.join("projects").join(&key);
        let (file, unreadable) = match read_project_file(&entry.join(PROJECT_FILE)) {
            Ok(file) => (file, None),
            Err(error) => (None, Some(error)),
        };
        let names = |value: &serde_json::Value| -> Option<Vec<String>> {
            Some(
                value
                    .as_array()?
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect(),
            )
        };
        let held = file
            .as_ref()
            .and_then(|file| file["store"].as_str())
            .and_then(Chosen::from_text);
        // A store from before scopes is used for as long as it is there. A
        // project that has none, and one met for the first time, uses the
        // shared store.
        let common = stores.join(COMMON_STORE);
        let chosen = match held.clone() {
            Some(Chosen::Own) | None if unjoined(&entry) => Chosen::Own,
            Some(Chosen::Common) if unjoined(&common) => Chosen::Common,
            Some(Chosen::Own | Chosen::Common) | None => Chosen::Shared,
            Some(other) => other,
        };
        let mut stack = file.as_ref().and_then(|file| names(&file["stack"]));
        let scope = file
            .as_ref()
            .and_then(|file| file["scope"].as_str())
            .map(str::to_owned);
        let written = held.as_ref() == Some(&chosen) && scope.is_some();
        let scope = scope.unwrap_or_else(|| scope_for(stores, &key));
        // A project that was told to use the common store, where that
        // store is no longer used, loads `global`: what that now means.
        if held == Some(Chosen::Common) && chosen == Chosen::Shared && stack.is_none() {
            stack = Some(vec![scope.clone(), GLOBAL_SCOPE.to_owned()]);
        }
        let write_scope = file
            .as_ref()
            .and_then(|file| file["write_scope"].as_str())
            .map(str::to_owned);
        let mut stack_by_agent = std::collections::BTreeMap::new();
        if let Some(by_agent) = file
            .as_ref()
            .and_then(|file| file["stack_by_agent"].as_object())
        {
            for (agent, value) in by_agent {
                if let Some(scopes) = names(value) {
                    stack_by_agent.insert(agent.clone(), scopes);
                }
            }
        }
        Place {
            stores: stores.to_path_buf(),
            root,
            entry,
            chosen,
            scope,
            stack,
            write_scope,
            stack_by_agent,
            written,
            unreadable,
        }
    }

    /// The project's file, which says what store it uses and what its
    /// sessions load.
    pub fn file(&self) -> PathBuf {
        self.entry.join(PROJECT_FILE)
    }

    /// What is wrong with the project's file, where it could not be read,
    /// and what to do about it.
    pub fn problem(&self) -> Option<String> {
        self.unreadable.as_ref().map(|error| {
            format!(
                "{}: {error}. The file is left as it is and nothing is done for this project until it is put right; remove it to have the project start again from what its stores hold",
                self.file().display()
            )
        })
    }

    /// Whether the project has a store of its own from before scopes that
    /// has not been joined into the shared store.
    pub fn own_unjoined(&self) -> bool {
        unjoined(&self.entry)
    }

    /// Whether there is a common store from before scopes that has not
    /// been joined into the shared store.
    pub fn common_unjoined(&self) -> bool {
        unjoined(&self.stores.join(COMMON_STORE))
    }

    /// The place of the project in effect: the folder `MEM_PROJECT` names,
    /// else the one the harness names, else the folder given, else the
    /// folder the program is run in.
    pub fn of(folder: Option<&Path>) -> Place {
        let named = [PROJECT_ENV, HARNESS_PROJECT_ENV]
            .into_iter()
            .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
            .map(PathBuf::from);
        let folder = named
            .or_else(|| folder.map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        Place::at(&stores_folder(), &folder.to_string_lossy())
    }

    /// The folder of the store the project uses.
    pub fn store(&self) -> PathBuf {
        match &self.chosen {
            Chosen::Shared => self.stores.join(SHARED_STORE),
            Chosen::Own => self.entry.clone(),
            Chosen::Common => self.stores.join(COMMON_STORE),
            Chosen::Alternate(name) => self.stores.join(ALTERNATE_STORES).join(name),
            Chosen::At(folder) => folder.clone(),
        }
    }

    /// The project's default stack (section 31.2): what was set for it;
    /// else its own scope in a store with scopes, and nothing in a store
    /// from before scopes, whose sessions sit in the root.
    pub fn default_stack(&self) -> Vec<String> {
        match &self.stack {
            Some(stack) => stack.clone(),
            None if self.chosen.before_scopes() => Vec::new(),
            None => vec![self.scope.clone()],
        }
    }

    /// The stack a session of this project names when its turn opens: the
    /// scopes of `MEM_SCOPES`, then what `stack_by_agent` gives for the
    /// agent the harness reports, then the default stack. A name given
    /// twice counts at its first place.
    pub fn session_stack(&self, from_env: Option<&str>, agent: Option<&str>) -> Vec<String> {
        let mut stack: Vec<String> = Vec::new();
        let named = from_env
            .into_iter()
            .flat_map(|names| names.split([',', ' ', ';']))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let of_agent = agent
            .and_then(|agent| self.stack_by_agent.get(agent))
            .into_iter()
            .flatten()
            .cloned();
        for name in named.chain(of_agent).chain(self.default_stack()) {
            let plain = name.split(':').next().unwrap_or_default().to_owned();
            if !stack
                .iter()
                .any(|held| held.split(':').next() == Some(plain.as_str()))
            {
                stack.push(name);
            }
        }
        stack
    }

    fn write(&mut self) -> std::io::Result<()> {
        // A file that could not be read is never written over.
        if let Some(error) = &self.unreadable {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("project.json could not be read ({error}) and is left as it is"),
            ));
        }
        std::fs::create_dir_all(&self.entry)?;
        let mut text = serde_json::json!({
            "root": self.root,
            "store": self.chosen.as_text(),
            "scope": self.scope,
        });
        if let Some(stack) = &self.stack {
            text["stack"] = serde_json::json!(stack);
        }
        if let Some(scope) = &self.write_scope {
            text["write_scope"] = serde_json::json!(scope);
        }
        if !self.stack_by_agent.is_empty() {
            text["stack_by_agent"] = serde_json::json!(self.stack_by_agent);
        }
        self.written = true;
        let file = self.file();
        let draft = self
            .entry
            .join(format!("{PROJECT_FILE}.{}", std::process::id()));
        std::fs::write(&draft, format!("{text:#}\n"))?;
        std::fs::rename(&draft, &file).inspect_err(|_| {
            let _ = std::fs::remove_file(&draft);
        })
    }

    /// Writes which project the entry is, its store and its scope, where
    /// that is not yet written: a person who looks among the stores can
    /// tell the entries apart, and the project keeps the scope name it
    /// was first given.
    pub fn note(&mut self) {
        if !self.written && self.unreadable.is_none() {
            let _ = self.write();
        }
    }

    /// Records which store the project uses from now on.
    pub fn choose(&mut self, chosen: Chosen) -> std::io::Result<()> {
        // The default stack of a store from before scopes is none; in a
        // store with scopes it starts again from the project's own scope.
        if chosen.before_scopes() != self.chosen.before_scopes() {
            self.stack = None;
        }
        self.chosen = chosen;
        self.write()
    }

    /// Sets the project's default stack; none given, it is the project's
    /// scope alone again.
    pub fn set_stack(&mut self, stack: Option<Vec<String>>) -> std::io::Result<()> {
        self.stack = stack;
        self.write()
    }

    /// Sets the scope new elements go to; none given, it is the seat.
    pub fn set_write_scope(&mut self, scope: Option<String>) -> std::io::Result<()> {
        self.write_scope = scope;
        self.write()
    }

    /// Sets what an agent's sessions load before the default stack; an
    /// empty list takes the agent's entry away.
    pub fn set_agent_stack(&mut self, agent: &str, stack: Vec<String>) -> std::io::Result<()> {
        if stack.is_empty() {
            self.stack_by_agent.remove(agent);
        } else {
            self.stack_by_agent.insert(agent.to_owned(), stack);
        }
        self.write()
    }

    /// Where a session with this stack writes a new element that names no
    /// scope, where that is not its seat: the project's `write_scope`
    /// where one is set. Otherwise, for a session that names the
    /// project's scope and `global` and nothing else, the project's
    /// scope: loading `global` lets a project read what is shared, and
    /// does not move what the project learns out of the project. An
    /// element goes to `global` when the write names it.
    pub fn write_scope_for(&self, stack: &[String]) -> Option<String> {
        if let Some(scope) = &self.write_scope {
            return Some(scope.clone());
        }
        let plain = |name: &String| name.split(':').next().unwrap_or_default().to_owned();
        let names: Vec<String> = stack.iter().map(plain).collect();
        let others: Vec<&String> = names.iter().filter(|name| *name != GLOBAL_SCOPE).collect();
        (others.len() < names.len() && others == [&self.scope]).then(|| self.scope.clone())
    }

    /// Whether the project's sessions load `global`.
    pub fn loads_global(&self) -> bool {
        self.default_stack()
            .iter()
            .any(|name| name.split(':').next() == Some(GLOBAL_SCOPE))
    }

    /// The project and its store, in words.
    pub fn described(&self) -> String {
        let which = match &self.chosen {
            Chosen::Shared => "the shared store".to_owned(),
            Chosen::Own => "a store of its own, from before scopes (`mem store join` brings it into the shared store)".to_owned(),
            Chosen::Common => "the common store, from before scopes (`mem store join` brings it into the shared store as `global`)".to_owned(),
            Chosen::Alternate(name) => format!("the alternate store {name}"),
            Chosen::At(_) => "an alternate store at a folder".to_owned(),
        };
        let mut lines = vec![
            format!("project: {}", self.root),
            format!("uses: {which}"),
            format!("folder: {}", self.store().display()),
        ];
        if !self.chosen.before_scopes() {
            lines.push(format!("scope: {}", self.scope));
        }
        let stack = self.default_stack();
        lines.push(format!(
            "default stack: {}",
            if stack.is_empty() {
                "root".to_owned()
            } else {
                stack.join(", ")
            }
        ));
        match (&self.write_scope, self.write_scope_for(&stack)) {
            (Some(scope), _) => lines.push(format!("write scope: {scope}")),
            (None, Some(scope)) => lines.push(format!(
                "new elements go to: {scope} (a write that names `global` puts one there)"
            )),
            (None, None) => {}
        }
        for (agent, stack) in &self.stack_by_agent {
            lines.push(format!("agent {agent} loads first: {}", stack.join(", ")));
        }
        // A store from before scopes that the project does not use and
        // that was never joined: what it holds is in no scope yet.
        if self.chosen != Chosen::Own && self.own_unjoined() {
            lines.push(format!(
                "not joined: a store of this project's own from before scopes, at {} (`mem store join own` brings it into the shared store as {})",
                self.entry.display(),
                self.scope
            ));
        }
        if self.chosen != Chosen::Common && self.common_unjoined() {
            lines.push(format!(
                "not joined: the common store from before scopes, at {} (`mem store join common` brings it into the shared store as `{GLOBAL_SCOPE}`)",
                self.stores.join(COMMON_STORE).display()
            ));
        }
        lines.join("\n")
    }
}

/// The scope name of a project met for the first time: `project/<name>`,
/// with the hash of its folder added where another project among the
/// stores already has that name (section 31.2).
fn scope_for(stores: &Path, key: &str) -> String {
    let (name, hash) = key.rsplit_once('-').unwrap_or(("", key));
    let plain = if name.is_empty() {
        format!("project/{hash}")
    } else {
        format!("project/{name}")
    };
    let taken = std::fs::read_dir(stores.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy() != key)
        // A byte-order mark is passed over, as in a project's own file.
        // A file with something else wrong with it still says which name
        // is taken, where it can be read that far.
        .filter_map(|entry| std::fs::read_to_string(entry.path().join(PROJECT_FILE)).ok())
        .filter_map(|text| {
            serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')).ok()
        })
        .any(|file| file["scope"].as_str() == Some(plain.as_str()));
    if taken {
        format!("project/{key}")
    } else {
        plain
    }
}

/// What a client adds to a request, so that the engine knows where the
/// session sits (section 31.2): `stack`, the scopes the session names;
/// with `write`, the project's `write_scope`; with `scope`, the project's
/// default stack, whose modes `scope use` takes. `agent` is the agent
/// name the harness reports, or else what `MEM_AGENT` says.
///
/// Where `MEM_HOME` names the store there is no project: the stack is
/// what `MEM_SCOPES` names, and nothing is added where it names nothing.
pub fn seat_args(
    args: &mut serde_json::Value,
    op: &str,
    folder: Option<&Path>,
    agent: Option<&str>,
) {
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    };
    if !args.is_object() {
        return;
    }
    let from_env = env(SCOPES_ENV);
    let agent = agent.map(str::to_owned).or_else(|| env(AGENT_ENV));
    if named_store().is_some() {
        if let Some(names) = &from_env
            && args.get("stack").is_none()
        {
            let stack: Vec<&str> = names
                .split([',', ' ', ';'])
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .collect();
            args["stack"] = serde_json::json!(stack);
        }
        return;
    }
    let place = Place::of(folder);
    let stack = place.session_stack(from_env.as_deref(), agent.as_deref());
    // What the project says of writing. Where the element goes is decided
    // in the store, which knows the stack the session really has: this
    // program knows only what the project and the environment name.
    if op == "write" && !given(args, "scope") {
        if !given(args, "write_scope")
            && let Some(scope) = &place.write_scope
        {
            args["write_scope"] = serde_json::json!(scope);
        }
        if !given(args, "project_scope") && !place.chosen.before_scopes() {
            args["project_scope"] = serde_json::json!(place.scope);
        }
    }
    if !given(args, "stack") {
        args["stack"] = serde_json::json!(stack);
    }
    if op == "scope" && !given(args, "project_stack") {
        args["project_stack"] = serde_json::json!(place.default_stack());
    }
}

/// Whether a request has a value under a key. A null is no value: the
/// store reads it as left out.
fn given(args: &serde_json::Value, key: &str) -> bool {
    args.get(key).is_some_and(|value| !value.is_null())
}

/// A command of the model's that belongs to no session is read and
/// written in the project's own place, unless it says where: a command
/// from a project never falls to the root for want of a session (section
/// 31.2). The request is given, as `sits`, the scopes of the project's
/// default stack in order, and the store sits it in the first that is a
/// scope it has. What `MEM_SCOPES` or an agent adds is no part of this:
/// those name what a session loads, and this is where the project writes.
/// Where `MEM_HOME` names the store there is no project, and the names
/// are those of the stack the request carries.
pub fn seat_outside_session(args: &mut serde_json::Value, folder: Option<&Path>) {
    if !args.is_object() || given(args, "seat") {
        return;
    }
    let entries: Vec<String> = if named_store().is_some() {
        args["stack"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect()
    } else {
        Place::of(folder).default_stack()
    };
    set_sits(args, &entries);
}

/// Writes `sits` from the entries of a stack: their names, in order,
/// without the modes.
fn set_sits(args: &mut serde_json::Value, entries: &[String]) {
    let sits: Vec<&str> = entries
        .iter()
        .map(|entry| entry.split(':').next().unwrap_or(entry).trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !sits.is_empty() {
        args["sits"] = serde_json::json!(sits);
    }
}

/// Who asks for a change of store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    /// The model, through the tool: it may say which store is in use and
    /// load or unload `global`, and nothing else.
    Model,
    /// The user, at the command line.
    User,
}

/// `mem store` and the tool of that name (section 31.2). With no word it
/// says which store the project uses. `common` has the project load
/// `global` and `project` has it stop. For the user, `shared` puts the
/// project in the shared store and `use NAME` or `use PATH` in an
/// alternate store. No store is changed by a move. `folder` is as in
/// [`Place::of`].
pub fn store_command(
    words: &[&str],
    folder: Option<&Path>,
    asker: Asker,
) -> Result<String, String> {
    if let Some(named) = named_store() {
        return match words.first() {
            None => Ok(format!(
                "uses: the store {HOME_ENV} names\nfolder: {}",
                named.display()
            )),
            Some(_) => Err(format!(
                "{HOME_ENV} names the store ({}), so there is nothing to choose; unset it to have each project choose its store",
                named.display()
            )),
        };
    }
    store_words(&mut Place::of(folder), words, asker)
}

/// [`store_command`] for a project whose place is known.
pub fn store_words(place: &mut Place, words: &[&str], asker: Asker) -> Result<String, String> {
    let written =
        |place: &Place, error: std::io::Error| format!("{}: {error}", place.entry.display());
    let moved = "A session that is under way moves at its next prompt. Neither store is changed by the move.";
    if let Some(problem) = place.problem() {
        return Err(problem);
    }
    match (words, asker) {
        ([], _) => {
            place.note();
            Ok(place.described())
        }
        (["common"], _) => {
            match place.chosen {
                Chosen::Common => return Ok(format!("{}\n(unchanged)", place.described())),
                Chosen::Own => {
                    return Err(
                        "this project has a store of its own from before scopes. `mem store join` brings it into the shared store, and `mem store shared` starts in the shared store without it; then `mem store common` loads `global`"
                            .to_owned(),
                    );
                }
                _ => {}
            }
            if place.loads_global() {
                return Ok(format!("{}\n(unchanged)", place.described()));
            }
            let mut stack = place.default_stack();
            stack.push(GLOBAL_SCOPE.to_owned());
            place
                .set_stack(Some(stack))
                .map_err(|error| written(place, error))?;
            Ok(format!(
                "{}\nIts sessions load `global` from their next prompt. What either scope holds is unchanged.",
                place.described()
            ))
        }
        (["project"], _) => {
            if place.chosen == Chosen::Common {
                // Back to what it had before it was told to use the
                // common store.
                let back = if place.own_unjoined() {
                    Chosen::Own
                } else {
                    Chosen::Shared
                };
                place.choose(back).map_err(|error| written(place, error))?;
                return Ok(format!("{}\n{moved}", place.described()));
            }
            if !place.loads_global() {
                return Ok(format!("{}\n(unchanged)", place.described()));
            }
            let stack: Vec<String> = place
                .default_stack()
                .into_iter()
                .filter(|name| name.split(':').next() != Some(GLOBAL_SCOPE))
                .collect();
            let own = vec![place.scope.clone()];
            place
                .set_stack((stack != own).then_some(stack))
                .map_err(|error| written(place, error))?;
            Ok(format!(
                "{}\nIts sessions stop loading `global` at their next prompt. What either scope holds is unchanged.",
                place.described()
            ))
        }
        (["shared"], Asker::User) => {
            if place.chosen == Chosen::Shared {
                return Ok(format!("{}\n(unchanged)", place.described()));
            }
            place
                .choose(Chosen::Shared)
                .map_err(|error| written(place, error))?;
            Ok(format!("{}\n{moved}", place.described()))
        }
        (["use", named], Asker::User) => {
            let looks_like_a_path = named.contains(['/', '\\']) || Path::new(named).is_absolute();
            let chosen = if looks_like_a_path {
                let given = Path::new(named);
                let whole = if given.is_absolute() {
                    given.to_path_buf()
                } else {
                    std::env::current_dir()
                        .map_err(|error| format!("the folder this is run in: {error}"))?
                        .join(given)
                };
                Chosen::At(whole)
            } else if valid_store_name(named) {
                Chosen::Alternate((*named).to_owned())
            } else {
                return Err(format!(
                    "bad_argument: `{named}` is neither a folder nor a name of letters, digits, `-`, `_` and `.`"
                ));
            };
            if chosen == place.chosen {
                return Ok(format!("{}\n(unchanged)", place.described()));
            }
            place
                .choose(chosen)
                .map_err(|error| written(place, error))?;
            Ok(format!(
                "{}\n{moved} Nothing crosses between two stores: a role or identity named here begins with nothing.",
                place.described()
            ))
        }
        (["shared" | "use" | "join", ..], Asker::Model) => Err(
            "bad_argument: which store a project uses is the user's to change, at the command line: mem store shared | use NAME|PATH | join [own|common]"
                .to_owned(),
        ),
        _ => Err(format!(
            "bad_argument: `mem store {}` is not known; it takes nothing, `common`, `project`, `shared`, `use NAME|PATH` or `join [own|common]`",
            words.join(" ")
        )),
    }
}

/// `mem scope default|write|agent`: the project's own settings (section
/// 31.10), which are kept with the project and not in a store.
pub fn project_command(words: &[&str], folder: Option<&Path>) -> Result<String, String> {
    if named_store().is_some() {
        return Err(format!(
            "{HOME_ENV} names the store, so there is no project to set this for"
        ));
    }
    project_words(&mut Place::of(folder), words)
}

/// [`project_command`] for a project whose place is known.
pub fn project_words(place: &mut Place, words: &[&str]) -> Result<String, String> {
    let written =
        |place: &Place, error: std::io::Error| format!("{}: {error}", place.entry.display());
    let names = |given: &[&str]| -> Vec<String> {
        given
            .iter()
            .flat_map(|word| word.split(','))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    };
    if let Some(problem) = place.problem() {
        return Err(problem);
    }
    // What is kept here is read at every prompt from now on: an entry
    // that cannot be read is refused now, when the person who wrote it is
    // there to see why. Whether the store has a scope of that name is
    // known only when a session names it (section 31.2).
    let entries = |given: &[&str], modes: bool| -> Result<Vec<String>, String> {
        let entries = names(given);
        for entry in &entries {
            let named = mem_core::scopes::Named::parse(entry)
                .map_err(|error| format!("{error}, in `{entry}`"))?;
            mem_core::scopes::valid_name(&named.name, &mem_types::Config::default())
                .map_err(|error| format!("{error}, in `{entry}`"))?;
            if named.mode.is_some() && !modes {
                return Err(format!(
                    "bad_argument: `{entry}` names a mode, and the scope new elements go to takes none"
                ));
            }
        }
        Ok(entries)
    };
    match words {
        ["default", given @ ..] => {
            let stack = entries(given, true)?;
            place
                .set_stack((!stack.is_empty()).then_some(stack))
                .map_err(|error| written(place, error))?;
        }
        ["write"] => place
            .set_write_scope(None)
            .map_err(|error| written(place, error))?,
        ["write", scope] => {
            let scope = entries(&[scope], false)?.pop();
            place
                .set_write_scope(scope)
                .map_err(|error| written(place, error))?;
        }
        ["agent", agent, given @ ..] => {
            let stack = entries(given, true)?;
            place
                .set_agent_stack(agent, stack)
                .map_err(|error| written(place, error))?;
        }
        _ => {
            return Err(
                "bad_argument: the project's settings are `scope default [NAME...]`, `scope write [NAME]` and `scope agent AGENT [NAME...]`"
                    .to_owned(),
            );
        }
    }
    Ok(format!(
        "{}\nSessions take this up at their next prompt.",
        place.described()
    ))
}

fn binding(stores: &Path, session: &str) -> PathBuf {
    let name: String = session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    stores.join("sessions").join(format!("{name}.json"))
}

/// The store a session's turn was opened in, where one is recorded: the
/// rest of that turn goes to the same store, whatever the project was told
/// since.
pub fn bound(stores: &Path, session: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(binding(stores, session)).ok()?;
    let file = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    file["store"].as_str().map(PathBuf::from)
}

/// Records the store a session's turn is opened in.
pub fn bind(stores: &Path, session: &str, store: &Path) {
    let file = binding(stores, session);
    if let Some(folder) = file.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let text = serde_json::json!({ "store": store.to_string_lossy() });
    let _ = std::fs::write(file, text.to_string());
}

/// Forgets a session's store: the session has ended.
pub fn unbind(stores: &Path, session: &str) {
    let _ = std::fs::remove_file(binding(stores, session));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNT: AtomicU64 = AtomicU64::new(0);

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "mem-home-{}-{}-{name}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&folder).expect("a scratch folder");
        folder
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn r30_4_a_project_is_the_nearest_folder_with_git_or_the_folder_itself() {
        let top = scratch("root");
        let plain = top.join("plain").join("deeper");
        std::fs::create_dir_all(&plain).expect("folders");
        // No `.git` anywhere up to the scratch folder: the folder itself.
        // (A `.git` above the temporary folder would be found first; the
        // test is about the folders it made.)
        let repo = top.join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("a repository");
        std::fs::create_dir_all(repo.join("src").join("deep")).expect("folders");
        let root = project_root(&text(&repo));
        assert_eq!(project_root(&text(&repo.join("src").join("deep"))), root);
        assert!(root.ends_with("/repo"), "{root}");
        // A linked worktree belongs to its main checkout.
        let tree = top.join("tree");
        std::fs::create_dir_all(tree.join("src")).expect("folders");
        std::fs::write(
            tree.join(".git"),
            format!("gitdir: {}/.git/worktrees/tree\n", root),
        )
        .expect("the worktree's file");
        assert_eq!(project_root(&text(&tree.join("src"))), root);
        // A `.git` file that is not a worktree's (a submodule) is a
        // project of its own.
        let sub = repo.join("sub");
        std::fs::create_dir_all(&sub).expect("folders");
        std::fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").expect("the file");
        assert!(project_root(&text(&sub)).ends_with("/repo/sub"));
        let _ = std::fs::remove_dir_all(top);
    }

    /// Two project folders under one top folder, each a repository.
    fn two_projects(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let top = scratch(name);
        let stores = top.join("stores");
        let (a, b) = (top.join("a"), top.join("b"));
        for project in [&a, &b] {
            std::fs::create_dir_all(project.join(".git")).expect("a repository");
            std::fs::create_dir_all(project.join("src")).expect("folders");
        }
        (top, stores, a, b)
    }

    /// Makes a folder look like a store that has been made.
    fn make_store(folder: &Path) {
        std::fs::create_dir_all(folder).expect("the store's folder");
        let shard = mem_store_sql::shard_paths(folder, 1).remove(0);
        std::fs::write(shard, b"").expect("a shard");
    }

    #[test]
    fn r31_2_a_project_met_for_the_first_time_is_a_scope_of_the_shared_store() {
        let (top, stores, a, b) = two_projects("shared");
        let mut in_a = Place::at(&stores, &text(&a));
        let deep_in_a = Place::at(&stores, &text(&a.join("src")));
        let in_b = Place::at(&stores, &text(&b));
        // One store holds them all, and each is a scope of it.
        assert_eq!(in_a.chosen, Chosen::Shared);
        assert_eq!(in_a.store(), stores.join(SHARED_STORE));
        assert_eq!(in_a.store(), in_b.store());
        assert_eq!(in_a.scope, "project/a");
        assert_eq!(in_b.scope, "project/b");
        assert_eq!(deep_in_a.scope, in_a.scope);
        // It begins blank: its default stack is its own scope and nothing
        // else.
        assert_eq!(in_a.default_stack(), vec!["project/a".to_owned()]);
        assert!(!in_a.loads_global());
        // Each project keeps an entry of its own, which says so.
        assert_ne!(in_a.entry, in_b.entry);
        in_a.note();
        let file = std::fs::read_to_string(in_a.entry.join(PROJECT_FILE)).expect("the entry");
        let file: serde_json::Value = serde_json::from_str(&file).expect("JSON");
        assert_eq!(file["store"], "shared");
        assert_eq!(file["scope"], "project/a");
        // The same folder written another way is the same project.
        let other_way = format!("{}/src/../", text(&a));
        assert_eq!(Place::at(&stores, &other_way).scope, in_a.scope);
        if cfg!(windows) {
            assert_eq!(
                Place::at(&stores, &text(&a).to_uppercase()).entry,
                in_a.entry
            );
        }
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_second_project_of_the_same_name_has_the_hash_in_its_scope() {
        let top = scratch("same-name");
        let stores = top.join("stores");
        let (first, second) = (top.join("one").join("app"), top.join("two").join("app"));
        for project in [&first, &second] {
            std::fs::create_dir_all(project.join(".git")).expect("a repository");
        }
        let mut in_first = Place::at(&stores, &text(&first));
        in_first.note();
        let mut in_second = Place::at(&stores, &text(&second));
        in_second.note();
        assert_eq!(in_first.scope, "project/app");
        assert_eq!(
            in_second.scope,
            format!("project/{}", project_key(&in_second.root))
        );
        // Each keeps the name it was first given, whichever is read first.
        assert_eq!(Place::at(&stores, &text(&second)).scope, in_second.scope);
        assert_eq!(Place::at(&stores, &text(&first)).scope, "project/app");
        // A file an editor saved with a byte-order mark is read as any
        // other, by its own project and by one that looks for the name.
        let file = in_first.file();
        let saved = std::fs::read_to_string(&file).expect("the first project's file");
        std::fs::write(&file, format!("\u{feff}{saved}")).expect("the file with a mark");
        let third = top.join("three").join("app");
        std::fs::create_dir_all(third.join(".git")).expect("a repository");
        let in_third = Place::at(&stores, &text(&third));
        assert_eq!(
            in_third.scope,
            format!("project/{}", project_key(&in_third.root))
        );
        assert_eq!(Place::at(&stores, &text(&first)).scope, "project/app");
        // A file that cannot be used as it is, because its `store` names
        // none, still says its name is taken.
        let mut spoiled: serde_json::Value =
            serde_json::from_str(&saved).expect("the file as it was saved");
        spoiled["store"] = serde_json::json!("no such kind of store");
        std::fs::write(&file, spoiled.to_string()).expect("the file, spoiled");
        assert!(Place::at(&stores, &text(&first)).problem().is_some());
        let fourth = top.join("four").join("app");
        std::fs::create_dir_all(fourth.join(".git")).expect("a repository");
        let in_fourth = Place::at(&stores, &text(&fourth));
        assert_eq!(
            in_fourth.scope,
            format!("project/{}", project_key(&in_fourth.root))
        );
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_store_from_before_scopes_goes_on_being_used() {
        let (top, stores, a, b) = two_projects("legacy");
        // A's entry holds a store and says `project`, as section 30.4
        // wrote it. B's holds a store and says nothing.
        let entry_a = Place::at(&stores, &text(&a)).entry;
        make_store(&entry_a);
        std::fs::write(
            entry_a.join(PROJECT_FILE),
            serde_json::json!({ "root": text(&a), "store": "project" }).to_string(),
        )
        .expect("the entry");
        let entry_b = Place::at(&stores, &text(&b)).entry;
        make_store(&entry_b);
        for (project, entry) in [(&a, &entry_a), (&b, &entry_b)] {
            let place = Place::at(&stores, &text(project));
            assert_eq!(place.chosen, Chosen::Own);
            assert_eq!(&place.store(), entry);
            // Its sessions sit in the root, as they did.
            assert!(place.default_stack().is_empty());
            assert!(place.session_stack(None, None).is_empty());
        }
        // An entry that says `project` and holds no store is a project
        // met for the first time.
        let top_c = top.join("c");
        std::fs::create_dir_all(top_c.join(".git")).expect("a repository");
        let entry_c = Place::at(&stores, &text(&top_c)).entry;
        std::fs::create_dir_all(&entry_c).expect("the entry");
        std::fs::write(
            entry_c.join(PROJECT_FILE),
            serde_json::json!({ "root": text(&top_c), "store": "project" }).to_string(),
        )
        .expect("the entry");
        assert_eq!(Place::at(&stores, &text(&top_c)).chosen, Chosen::Shared);
        // Once joined, the store is not used again.
        std::fs::write(entry_a.join(JOINED_FILE), "{}").expect("the note");
        let joined = Place::at(&stores, &text(&a));
        assert_eq!(joined.chosen, Chosen::Shared);
        assert_eq!(joined.default_stack(), vec!["project/a".to_owned()]);
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_the_common_store_from_before_scopes_becomes_global_once_joined() {
        let (top, stores, a, b) = two_projects("common");
        let common = stores.join(COMMON_STORE);
        make_store(&common);
        for project in [&a, &b] {
            let entry = Place::at(&stores, &text(project)).entry;
            std::fs::create_dir_all(&entry).expect("the entry");
            std::fs::write(
                entry.join(PROJECT_FILE),
                serde_json::json!({ "root": text(project), "store": "common" }).to_string(),
            )
            .expect("the entry");
        }
        let in_a = Place::at(&stores, &text(&a));
        assert_eq!(in_a.chosen, Chosen::Common);
        assert_eq!(in_a.store(), common);
        assert!(in_a.default_stack().is_empty());
        // One project joins it; the other follows without being told.
        std::fs::write(common.join(JOINED_FILE), "{}").expect("the note");
        let in_b = Place::at(&stores, &text(&b));
        assert_eq!(in_b.chosen, Chosen::Shared);
        assert_eq!(
            in_b.default_stack(),
            vec!["project/b".to_owned(), GLOBAL_SCOPE.to_owned()]
        );
        assert!(in_b.loads_global());
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_common_loads_global_and_project_stops_and_no_store_changes() {
        let (top, stores, a, b) = two_projects("global");
        let mut in_a = Place::at(&stores, &text(&a));
        let said = store_words(&mut in_a, &["common"], Asker::Model).expect("common");
        assert!(said.contains("default stack: project/a, global"), "{said}");
        // Read again, as another process would.
        let again = Place::at(&stores, &text(&a));
        assert_eq!(again.chosen, Chosen::Shared);
        assert!(again.loads_global());
        assert!(!Place::at(&stores, &text(&b)).loads_global());
        // Told twice, nothing changes.
        let mut again = again;
        let twice = store_words(&mut again, &["common"], Asker::Model).expect("common");
        assert!(twice.ends_with("(unchanged)"), "{twice}");
        // `project` takes it out again, and the stack is the scope alone.
        store_words(&mut again, &["project"], Asker::Model).expect("project");
        let back = Place::at(&stores, &text(&a));
        assert!(!back.loads_global());
        assert_eq!(back.default_stack(), vec!["project/a".to_owned()]);
        // A stack the user set keeps its other entries.
        let mut set = back;
        project_words(&mut set, &["default", "role/reviewer:read", "project/a"]).expect("set");
        store_words(&mut set, &["common"], Asker::User).expect("common");
        store_words(&mut set, &["project"], Asker::User).expect("project");
        assert_eq!(
            Place::at(&stores, &text(&a)).default_stack(),
            vec!["role/reviewer:read".to_owned(), "project/a".to_owned()]
        );
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_an_alternate_store_keeps_a_project_apart_and_shared_brings_it_back() {
        let (top, stores, a, b) = two_projects("alternate");
        let mut in_a = Place::at(&stores, &text(&a));
        let said = store_words(&mut in_a, &["use", "client-x"], Asker::User).expect("use");
        assert!(said.contains("the alternate store client-x"), "{said}");
        let again = Place::at(&stores, &text(&a));
        assert_eq!(again.chosen, Chosen::Alternate("client-x".to_owned()));
        assert_eq!(
            again.store(),
            stores.join(ALTERNATE_STORES).join("client-x")
        );
        // It is a scope there as it would be of the shared store.
        assert_eq!(again.default_stack(), vec!["project/a".to_owned()]);
        // B is where it was.
        assert_eq!(
            Place::at(&stores, &text(&b)).store(),
            stores.join(SHARED_STORE)
        );
        // A folder, which may be on other media.
        let elsewhere = top.join("elsewhere").join("kept apart");
        let mut again = again;
        store_words(&mut again, &["use", &text(&elsewhere)], Asker::User).expect("use");
        let at = Place::at(&stores, &text(&a));
        assert_eq!(at.chosen, Chosen::At(elsewhere.clone()));
        assert_eq!(at.store(), elsewhere);
        // And back.
        let mut at = at;
        store_words(&mut at, &["shared"], Asker::User).expect("shared");
        assert_eq!(
            Place::at(&stores, &text(&a)).store(),
            stores.join(SHARED_STORE)
        );
        // A name is a folder's name and nothing else.
        for bad in ["..", ".", "", "a b", "a:b"] {
            assert!(!valid_store_name(bad), "{bad:?}");
        }
        assert!(store_words(&mut at, &["use", "a b"], Asker::User).is_err());
        assert_eq!(Chosen::from_text("alternate:../x"), None);
        for chosen in [
            Chosen::Shared,
            Chosen::Own,
            Chosen::Common,
            Chosen::Alternate("x.1".to_owned()),
            Chosen::At(elsewhere),
        ] {
            assert_eq!(Chosen::from_text(&chosen.as_text()), Some(chosen));
        }
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_which_store_a_project_uses_is_the_users_to_change() {
        let (top, stores, a, _) = two_projects("asker");
        let mut in_a = Place::at(&stores, &text(&a));
        for words in [&["shared"][..], &["use", "x"], &["join"]] {
            let refused = store_words(&mut in_a, words, Asker::Model).expect_err("refused");
            assert!(refused.contains("the user's to change"), "{refused}");
        }
        assert!(store_words(&mut in_a, &["elsewhere"], Asker::User).is_err());
        assert_eq!(Place::at(&stores, &text(&a)).chosen, Chosen::Shared);
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_stack_is_the_environments_then_the_agents_then_the_projects() {
        let (top, stores, a, _) = two_projects("stack");
        let mut in_a = Place::at(&stores, &text(&a));
        project_words(
            &mut in_a,
            &["agent", "reviewer", "role/reviewer", "identity/k:read"],
        )
        .expect("agent");
        project_words(&mut in_a, &["write", "role/reviewer"]).expect("write");
        let read = Place::at(&stores, &text(&a));
        assert_eq!(read.write_scope.as_deref(), Some("role/reviewer"));
        assert_eq!(
            read.session_stack(Some("identity/k, extra"), Some("reviewer")),
            vec!["identity/k", "extra", "role/reviewer", "project/a"]
        );
        // A name given twice counts at its first place, with the mode it
        // has there.
        assert_eq!(
            read.session_stack(None, Some("reviewer")),
            vec!["role/reviewer", "identity/k:read", "project/a"]
        );
        // An agent the project says nothing of, and none at all.
        assert_eq!(read.session_stack(None, Some("other")), vec!["project/a"]);
        assert_eq!(read.session_stack(None, None), vec!["project/a"]);
        // An empty list takes the agent's entry away; no name, the write
        // scope.
        let mut read = read;
        project_words(&mut read, &["agent", "reviewer"]).expect("agent");
        project_words(&mut read, &["write"]).expect("write");
        let cleared = Place::at(&stores, &text(&a));
        assert!(cleared.stack_by_agent.is_empty());
        assert_eq!(cleared.write_scope, None);
        assert!(project_words(&mut read, &["nothing"]).is_err());
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r30_4_a_session_keeps_the_store_its_turn_was_opened_in() {
        let top = scratch("bound");
        assert_eq!(bound(&top, "s-1"), None);
        bind(&top, "s-1", &top.join("projects").join("a"));
        assert_eq!(bound(&top, "s-1"), Some(top.join("projects").join("a")));
        // A session's name is never a path out of the folder.
        bind(&top, "../../s", &top.join("x"));
        assert!(top.join("sessions").join("______s.json").exists());
        unbind(&top, "s-1");
        assert_eq!(bound(&top, "s-1"), None);
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_project_file_that_cannot_be_read_is_left_as_it_is_and_nothing_is_done() {
        let (top, stores, a, _) = two_projects("unreadable");
        let mut in_a = Place::at(&stores, &text(&a));
        store_words(&mut in_a, &["use", "kept-apart"], Asker::User).expect("an alternate store");
        let file = in_a.file();
        let good = std::fs::read_to_string(&file).expect("the entry");

        // A mark some editors put before the first character is passed
        // over: the file reads as it did.
        std::fs::write(&file, format!("\u{feff}{good}")).expect("written with a mark");
        let marked = Place::at(&stores, &text(&a));
        assert_eq!(marked.problem(), None);
        assert_eq!(marked.chosen, Chosen::Alternate("kept-apart".to_owned()));

        // A file that does not parse, one that is no object, and one
        // whose store is none of the texts a store has.
        let no_store = good.replace("alternate:kept-apart", "somewhere else");
        for broken in [
            good.replacen('}', ",}", 1),
            "[]".to_owned(),
            no_store,
            String::new(),
        ] {
            std::fs::write(&file, &broken).expect("the entry is spoiled");
            let mut place = Place::at(&stores, &text(&a));
            let problem = place.problem().expect("a problem");
            assert!(problem.contains(PROJECT_FILE), "{problem}");
            assert!(problem.contains("left as it is"), "{problem}");
            // Nothing is written over it, by a note or by a command, and
            // nothing is answered as if the project had no settings: the
            // settings may be what keeps its data apart.
            place.note();
            assert_eq!(std::fs::read_to_string(&file).expect("the entry"), broken);
            for words in [&[][..], &["shared"], &["common"], &["use", "other"]] {
                let refused = store_words(&mut place, words, Asker::User).expect_err("refused");
                assert!(refused.contains(PROJECT_FILE), "{refused}");
            }
            assert!(project_words(&mut place, &["default", "role/x"]).is_err());
            assert!(place.choose(Chosen::Shared).is_err());
            assert_eq!(std::fs::read_to_string(&file).expect("the entry"), broken);
        }
        // Put right, it is read again.
        std::fs::write(&file, &good).expect("the entry is put right");
        let read = Place::at(&stores, &text(&a));
        assert_eq!(read.problem(), None);
        assert_eq!(read.chosen, Chosen::Alternate("kept-apart".to_owned()));
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_stack_entry_that_cannot_be_read_is_refused_when_it_is_set() {
        let (top, stores, a, _) = two_projects("entries");
        let mut in_a = Place::at(&stores, &text(&a));
        project_words(&mut in_a, &["default", "project/a", "role/law:read"]).expect("a stack");
        let before = std::fs::read_to_string(in_a.file()).expect("the entry");
        for words in [
            &["default", "project/a", "role/law:sometimes"][..],
            &["default", "not a name!"],
            &["agent", "reviewer", "role/reviewer:all"],
            &["agent", "reviewer", "role/re viewer"],
            // The scope new elements go to takes no mode.
            &["write", "role/law:read"],
            &["write", "no:such:thing"],
        ] {
            let refused = project_words(&mut in_a, words).expect_err("refused");
            assert!(refused.contains("bad_argument"), "{words:?}: {refused}");
        }
        assert_eq!(
            std::fs::read_to_string(in_a.file()).expect("the entry"),
            before
        );
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_store_from_before_scopes_that_is_not_joined_is_said_and_can_be_named() {
        let (top, stores, a, b) = two_projects("leftover");
        // A's own store and the common store are there; A was told to
        // use the common one.
        let mut in_a = Place::at(&stores, &text(&a));
        make_store(&in_a.entry);
        make_store(&stores.join(COMMON_STORE));
        std::fs::write(
            in_a.file(),
            serde_json::json!({ "root": in_a.root, "store": "common" }).to_string(),
        )
        .expect("the entry");
        in_a = Place::at(&stores, &text(&a));
        assert_eq!(in_a.chosen, Chosen::Common);
        assert!(in_a.own_unjoined() && in_a.common_unjoined());
        let said = in_a.described();
        assert!(said.contains("mem store join own"), "{said}");
        assert!(!said.contains("mem store join common"), "{said}");
        // A project that uses neither is told of the common store only.
        let in_b = Place::at(&stores, &text(&b));
        assert_eq!(in_b.chosen, Chosen::Shared);
        assert!(!in_b.own_unjoined() && in_b.common_unjoined());
        let said = in_b.described();
        assert!(said.contains("mem store join common"), "{said}");
        assert!(!said.contains("mem store join own"), "{said}");
        // Joined, neither is said any more.
        for store in [&in_a.entry, &stores.join(COMMON_STORE)] {
            std::fs::write(store.join(JOINED_FILE), "{}").expect("the note");
        }
        let after = Place::at(&stores, &text(&a));
        assert_eq!(after.chosen, Chosen::Shared);
        assert!(!after.described().contains("not joined"));
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r31_2_a_command_of_no_session_is_given_the_places_of_the_projects_stack_in_order() {
        let sits = |entries: &[&str]| {
            let entries: Vec<String> = entries.iter().map(|entry| (*entry).to_owned()).collect();
            let mut args = serde_json::json!({});
            set_sits(&mut args, &entries);
            args["sits"].clone()
        };
        // The names, in order, without their modes: the store takes the
        // first that is a scope it has.
        assert_eq!(
            sits(&["role/law:read", "project/a", "global:weights"]),
            serde_json::json!(["role/law", "project/a", "global"])
        );
        // No stack, as in a store from before scopes: nothing is said and
        // the command sits in the root.
        assert!(sits(&[]).is_null());
        // A null is no value: the store reads it as left out, and so does
        // this program.
        let args = serde_json::json!({ "scope": null, "seat": "global" });
        assert!(!given(&args, "scope") && given(&args, "seat") && !given(&args, "stack"));
    }
}
