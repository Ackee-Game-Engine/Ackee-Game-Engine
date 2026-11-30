//! Reading and replacing the list files, safely for several programs at once.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::engines::EngineList;
use crate::projects::ProjectList;
use crate::settings::LauncherSettings;

const PROJECTS_FILE: &str = "projects.toml";
const ENGINES_FILE: &str = "engines.toml";
const SETTINGS_FILE: &str = "launcher.toml";
/// Held, exclusively, from before a file is read until after it is replaced.
const LOCK_FILE: &str = "registry.lock";

const HEADER: &str = "# Kept by the Ackee Launcher, the `ackee` command-line tool and the editor.\n\
                      # Written by programs: comments here are not kept.\n";

/// The per-user settings folder and the lists in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registry {
    dir: PathBuf,
}

impl Registry {
    /// The developer's own lists: `ACKEE_USER_DIR`, or the platform's settings folder.
    pub fn open() -> Result<Self, String> {
        ackee_project::user_dirs::ackee_settings_dir()
            .map(Self::at)
            .ok_or_else(|| {
                format!(
                    "this machine names no per-user settings folder; set {}",
                    ackee_project::user_dirs::USER_DIR_ENV
                )
            })
    }

    /// Lists kept in `dir`, wherever that is.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The projects, as they are on disk now. No file is an empty list.
    pub fn projects(&self) -> Result<ProjectList, String> {
        self.read(PROJECTS_FILE)
    }

    /// Changes the projects. `edit` sees the list as it is on disk at that moment, under a lock
    /// no other program's change can slip into, and what it leaves is written.
    pub fn update_projects<R>(
        &self,
        edit: impl FnOnce(&mut ProjectList) -> R,
    ) -> Result<R, String> {
        self.update(PROJECTS_FILE, |list: &mut ProjectList| {
            let result = edit(list);
            list.version = list.version.max(crate::FILE_VERSION);
            result
        })
    }

    /// The engines, as they are on disk now. No file is an empty list.
    pub fn engines(&self) -> Result<EngineList, String> {
        self.read(ENGINES_FILE)
    }

    /// Changes the engines, as [`Registry::update_projects`] changes the projects.
    pub fn update_engines<R>(&self, edit: impl FnOnce(&mut EngineList) -> R) -> Result<R, String> {
        self.update(ENGINES_FILE, |list: &mut EngineList| {
            let result = edit(list);
            list.version = list.version.max(crate::FILE_VERSION);
            result
        })
    }

    /// The launcher's own settings. No file is the defaults.
    pub fn settings(&self) -> Result<LauncherSettings, String> {
        self.read(SETTINGS_FILE)
    }

    /// Changes the launcher's settings, as [`Registry::update_projects`] changes the projects.
    pub fn update_settings<R>(
        &self,
        edit: impl FnOnce(&mut LauncherSettings) -> R,
    ) -> Result<R, String> {
        self.update(SETTINGS_FILE, |settings: &mut LauncherSettings| {
            let result = edit(settings);
            settings.version = settings.version.max(crate::FILE_VERSION);
            result
        })
    }

    /// A file's contents, or the default where there is no file. A file is only ever replaced
    /// whole (see [`Registry::update`]), so a reader needs no lock to see a complete one.
    fn read<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T, String> {
        let path = self.dir.join(name);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|e| format!("invalid `{}`: {e}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(format!("cannot read `{}`: {e}", path.display())),
        }
    }

    /// Reads `name`, lets `edit` change it and replaces the file, all under the folder's lock.
    ///
    /// The new text goes to a temporary file that is then renamed over the old one, so a
    /// program that stops half-way leaves the old list and never half a new one. A file that
    /// cannot be parsed is an error and is left as it is: a list is never replaced by a guess.
    fn update<T, R>(&self, name: &str, edit: impl FnOnce(&mut T) -> R) -> Result<R, String>
    where
        T: DeserializeOwned + Default + Serialize,
    {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("cannot create `{}`: {e}", self.dir.display()))?;
        let lock_path = self.dir.join(LOCK_FILE);
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|e| format!("cannot open `{}`: {e}", lock_path.display()))?;
        // Released when `lock` closes, and by the system if this program dies holding it.
        lock.lock()
            .map_err(|e| format!("cannot lock `{}`: {e}", lock_path.display()))?;

        let path = self.dir.join(name);
        let before = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read `{}`: {e}", path.display())),
        };
        let mut value: T = match &before {
            Some(text) => {
                toml::from_str(text).map_err(|e| format!("invalid `{}`: {e}", path.display()))?
            }
            None => T::default(),
        };
        let result = edit(&mut value);
        let body = toml::to_string_pretty(&value)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
        let text = format!("{HEADER}{body}");
        if before.as_deref() != Some(text.as_str()) {
            replace(&path, &text)?;
        }
        Ok(result)
    }
}

/// Writes `text` beside `path` and renames it into place.
fn replace(path: &Path, text: &str) -> Result<(), String> {
    let temporary = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    std::fs::write(&temporary, text)
        .map_err(|e| format!("cannot write `{}`: {e}", temporary.display()))?;
    // On Windows a rename over a file another program has open for reading can be refused for
    // a moment; a reader holds a list for no longer than it takes to read it.
    let mut attempt = 0;
    loop {
        match std::fs::rename(&temporary, path) {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 20 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&temporary);
                return Err(format!("cannot replace `{}`: {e}", path.display()));
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_launcher_core_{name}_{}_{}",
        std::process::id(),
        crate::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_file_is_an_empty_list_and_a_change_makes_one() {
        let dir = temp_dir("store_empty");
        let registry = Registry::at(dir.join("settings"));
        assert!(registry.projects().unwrap().projects.is_empty());
        assert!(registry.engines().unwrap().engines.is_empty());
        assert_eq!(registry.settings().unwrap(), LauncherSettings::default());
        assert!(!registry.dir().exists(), "reading makes nothing");

        let added = registry
            .update_projects(|list| list.record("D:/games/one", 100))
            .unwrap();
        assert!(added);
        let text = std::fs::read_to_string(registry.dir().join(PROJECTS_FILE)).unwrap();
        assert!(text.starts_with("# Kept by"), "{text}");
        assert!(text.contains("version = 1"), "{text}");
        assert_eq!(registry.projects().unwrap().projects.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_change_that_changes_nothing_does_not_rewrite_the_file() {
        let dir = temp_dir("store_same");
        let registry = Registry::at(&dir);
        registry
            .update_projects(|list| list.record("D:/games/one", 100))
            .unwrap();
        let path = dir.join(PROJECTS_FILE);
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        registry.update_projects(|_| ()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            written
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary file is left behind");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        let dir = temp_dir("store_bad");
        let registry = Registry::at(&dir);
        let path = dir.join(PROJECTS_FILE);
        std::fs::write(&path, "this is = = not toml").unwrap();
        let error = registry
            .update_projects(|list| list.record("D:/games/one", 100))
            .unwrap_err();
        assert!(error.contains("invalid"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "this is = = not toml",
            "a list is never replaced by a guess"
        );
        assert!(registry.projects().is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_newer_file_keeps_its_version_and_its_unknown_keys() {
        let dir = temp_dir("store_newer");
        let registry = Registry::at(&dir);
        std::fs::write(
            dir.join(PROJECTS_FILE),
            "version = 7\nsort = \"name\"\n\n[view]\ngrid = true\n\n[[project]]\n\
             path = \"D:/games/one\"\ncolor = \"teal\"\n\n[project.cloud]\nsynced = true\n",
        )
        .unwrap();
        registry
            .update_projects(|list| list.record("D:/games/two", 200))
            .unwrap();
        let text = std::fs::read_to_string(dir.join(PROJECTS_FILE)).unwrap();
        for kept in [
            "version = 7",
            "sort = \"name\"",
            "grid = true",
            "color = \"teal\"",
            "synced = true",
            "D:/games/two",
        ] {
            assert!(text.contains(kept), "`{kept}` is kept: {text}");
        }
        let list = registry.projects().unwrap();
        assert_eq!(list.version, 7);
        assert_eq!(list.projects.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
