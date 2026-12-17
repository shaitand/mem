// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Where the store lives, and its configuration (SPEC.md sections 22.2 and
//! 30.4): one folder that holds the shards, the configuration file beside
//! them, the state of the transcript reader and the backups.

use mem_types::Config;
use std::path::{Path, PathBuf};

/// The environment variable that names the store's folder.
pub const HOME_ENV: &str = "MEM_HOME";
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

/// The folder used when `MEM_HOME` is not set.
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
    /// The home the environment names, or the default one.
    pub fn from_env() -> Result<Home, String> {
        let folder = std::env::var_os(HOME_ENV)
            .filter(|value| !value.is_empty())
            .map_or_else(default_folder, PathBuf::from);
        Home::at(folder)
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
