// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Where the store lives, and its configuration (SPEC.md sections 22.2 and
//! 30.4): one folder that holds the shards, the configuration file beside
//! them, the state of the transcript reader and the backups. Each project
//! has a store of its own unless it was told to use the common one.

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
        let place = Place::of(folder);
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

/// Which store a project uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chosen {
    /// Its own: what it has until it is told otherwise.
    Project,
    /// The one shared by every project that was told to use it.
    Common,
}

impl Chosen {
    /// The word for it, as `mem store` takes it and `project.json` holds it.
    pub fn as_str(self) -> &'static str {
        match self {
            Chosen::Project => "project",
            Chosen::Common => "common",
        }
    }

    /// The choice a word names.
    pub fn from_name(word: &str) -> Option<Chosen> {
        match word {
            "project" => Some(Chosen::Project),
            "common" => Some(Chosen::Common),
            _ => None,
        }
    }
}

/// A project among the stores: its folder, its entry under `projects`, and
/// the store it uses.
///
/// What is true in one project may not be true in another, so each
/// project begins with a store of its own and nothing in it. A project is
/// moved to the common store only by being told to (`mem store common`),
/// and back by `mem store project`; its own store is kept meanwhile.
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
        let entry = stores.join("projects").join(project_key(&root));
        let chosen = std::fs::read_to_string(entry.join(PROJECT_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|file| file["store"].as_str().and_then(Chosen::from_name))
            .unwrap_or(Chosen::Project);
        Place {
            stores: stores.to_path_buf(),
            root,
            entry,
            chosen,
        }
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
        match self.chosen {
            Chosen::Project => self.entry.clone(),
            Chosen::Common => self.stores.join("common"),
        }
    }

    fn write(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.entry)?;
        let text = serde_json::json!({ "root": self.root, "store": self.chosen.as_str() });
        let file = self.entry.join(PROJECT_FILE);
        let draft = self
            .entry
            .join(format!("{PROJECT_FILE}.{}", std::process::id()));
        std::fs::write(&draft, format!("{text:#}\n"))?;
        std::fs::rename(&draft, &file).inspect_err(|_| {
            let _ = std::fs::remove_file(&draft);
        })
    }

    /// Writes which project the entry is, where that is not yet written,
    /// so that a person who looks among the stores can tell them apart.
    pub fn note(&self) {
        if !self.entry.join(PROJECT_FILE).exists() {
            let _ = self.write();
        }
    }

    /// Records which store the project uses from now on.
    pub fn choose(&mut self, chosen: Chosen) -> std::io::Result<()> {
        self.chosen = chosen;
        self.write()
    }

    /// The project and its store, in words.
    pub fn described(&self) -> String {
        let which = match self.chosen {
            Chosen::Project => "its own store",
            Chosen::Common => "the common store",
        };
        format!(
            "project: {}\nuses: {which}\nfolder: {}",
            self.root,
            self.store().display()
        )
    }
}

/// `mem store` and the tool of that name: says which store the project
/// uses, or with `project` or `common` changes it. `folder` is as in
/// [`Place::of`].
pub fn store_command(choice: Option<&str>, folder: Option<&Path>) -> Result<String, String> {
    if let Some(named) = named_store() {
        return match choice {
            None => Ok(format!(
                "uses: the store {HOME_ENV} names\nfolder: {}",
                named.display()
            )),
            Some(_) => Err(format!(
                "{HOME_ENV} names the store ({}), so there is nothing to choose; unset it to have a store for each project",
                named.display()
            )),
        };
    }
    let mut place = Place::of(folder);
    let Some(word) = choice else {
        return Ok(place.described());
    };
    let chosen = Chosen::from_name(word)
        .ok_or_else(|| format!("bad_argument: `{word}` is not `project` or `common`"))?;
    if chosen == place.chosen {
        return Ok(format!("{}\n(unchanged)", place.described()));
    }
    place
        .choose(chosen)
        .map_err(|error| format!("{}: {error}", place.entry.display()))?;
    let kept = match chosen {
        Chosen::Common => "Its own store is kept, and is used again after `mem store project`.",
        Chosen::Project => "The common store is as it was.",
    };
    Ok(format!(
        "{}\nA session that is under way moves at its next prompt. {kept}",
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

    #[test]
    fn r30_4_two_projects_have_two_stores_and_one_project_has_one() {
        let top = scratch("stores");
        let stores = top.join("stores");
        let (a, b) = (top.join("a"), top.join("b"));
        for project in [&a, &b] {
            std::fs::create_dir_all(project.join(".git")).expect("a repository");
            std::fs::create_dir_all(project.join("src")).expect("folders");
        }
        let in_a = Place::at(&stores, &text(&a));
        let deep_in_a = Place::at(&stores, &text(&a.join("src")));
        let in_b = Place::at(&stores, &text(&b));
        assert_eq!(in_a.chosen, Chosen::Project);
        assert_eq!(in_a.store(), deep_in_a.store());
        assert_ne!(in_a.store(), in_b.store());
        assert!(in_a.store().starts_with(stores.join("projects")));
        // The same folder written another way is the same project.
        let other_way = format!("{}/src/../", text(&a));
        assert_eq!(Place::at(&stores, &other_way).store(), in_a.store());
        if cfg!(windows) {
            assert_eq!(
                Place::at(&stores, &text(&a).to_uppercase()).store(),
                in_a.store()
            );
        }
        let _ = std::fs::remove_dir_all(top);
    }

    #[test]
    fn r30_4_a_project_uses_the_common_store_only_once_it_is_told_to() {
        let top = scratch("common");
        let stores = top.join("stores");
        let (a, b) = (top.join("a"), top.join("b"));
        for project in [&a, &b] {
            std::fs::create_dir_all(project.join(".git")).expect("a repository");
        }
        let mut in_a = Place::at(&stores, &text(&a));
        let own = in_a.store();
        in_a.note();
        assert!(in_a.entry.join(PROJECT_FILE).exists());
        in_a.choose(Chosen::Common).expect("the choice is written");
        // Read again, as another process would: A is in the common store,
        // B is where it was.
        let again = Place::at(&stores, &text(&a));
        assert_eq!(again.chosen, Chosen::Common);
        assert_eq!(again.store(), stores.join("common"));
        assert_eq!(Place::at(&stores, &text(&b)).chosen, Chosen::Project);
        // Told to go back, it has the store it had.
        let mut back = again;
        back.choose(Chosen::Project).expect("the choice is written");
        assert_eq!(Place::at(&stores, &text(&a)).store(), own);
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
}
