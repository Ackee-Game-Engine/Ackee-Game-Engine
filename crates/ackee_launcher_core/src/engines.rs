//! `engines.toml`: the engines on this machine.
//!
//! An engine is a source checkout and the folder its programs were built in (Phase 93: source
//! checkouts for now). The list says where each one is. What version an engine is, the launcher
//! asks the engine itself through its `ackee` program (93b); nothing here links one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::same_path;

/// The list of known engines, and which one new projects use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineList {
    #[serde(default = "crate::file_version")]
    pub version: u32,
    /// The id of the engine new projects are made with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default, rename = "engine", skip_serializing_if = "Vec::is_empty")]
    pub engines: Vec<EngineEntry>,
    /// Keys a newer launcher wrote, kept for it.
    #[serde(flatten)]
    pub other: toml::Table,
}

impl Default for EngineList {
    fn default() -> Self {
        Self {
            version: crate::FILE_VERSION,
            default: None,
            engines: Vec::new(),
            other: toml::Table::new(),
        }
    }
}

/// One engine: a checkout, and where its programs are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineEntry {
    /// What the other files and the command line call it: letters, digits, `-`, `_` and `.`.
    pub id: String,
    /// The source checkout, as [`crate::stored_path`] writes one.
    pub root: String,
    /// The folder `ackee`, `ackee_player` and `ackee_editor` were built into.
    pub bin: String,
    /// What the developer calls it; empty shows the id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Keys a newer launcher wrote, kept for it.
    #[serde(flatten)]
    pub other: toml::Table,
}

/// What can be said of an engine by looking at its folders, without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    /// The checkout is there and so is its `ackee` program.
    Ready,
    /// The checkout is there but `ackee` is not in the program folder: it needs building.
    NotBuilt,
    /// The folder is gone, or is no longer an engine checkout.
    Missing,
}

impl EngineState {
    /// The word the command line and its JSON use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::NotBuilt => "not_built",
            Self::Missing => "missing",
        }
    }
}

/// Whether `root` is an engine checkout: it has both SDKs where projects look for them.
pub fn is_engine_checkout(root: &Path) -> bool {
    root.join("sdk/rust/ackee/Cargo.toml").is_file()
        && root.join("sdk/cpp/ackeeConfig.cmake").is_file()
}

/// `name` as a program's file name here: with `.exe` on Windows.
pub fn program_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Where a checkout's programs were built, where that can be found by looking: `target/release`
/// before `target/debug`, since a developer who built both wants the fast one.
pub fn find_bin(root: &Path) -> Option<PathBuf> {
    ["target/release", "target/debug"]
        .into_iter()
        .map(|dir| root.join(dir))
        .find(|dir| dir.join(program_name("ackee")).is_file())
}

impl EngineEntry {
    /// The label, or the id where there is none.
    pub fn title(&self) -> &str {
        if self.label.is_empty() {
            &self.id
        } else {
            &self.label
        }
    }

    /// One of this engine's programs (`ackee`, `ackee_player`, `ackee_editor`), whether or not
    /// it has been built.
    pub fn program(&self, name: &str) -> PathBuf {
        Path::new(&self.bin).join(program_name(name))
    }

    pub fn state(&self) -> EngineState {
        if !is_engine_checkout(Path::new(&self.root)) {
            EngineState::Missing
        } else if self.program("ackee").is_file() {
            EngineState::Ready
        } else {
            EngineState::NotBuilt
        }
    }
}

impl EngineList {
    pub fn find(&self, id: &str) -> Option<&EngineEntry> {
        self.engines.iter().find(|engine| engine.id == id)
    }

    /// The engine whose checkout is `root`: the first, where a checkout was built twice.
    pub fn find_by_root(&self, root: &str) -> Option<&EngineEntry> {
        self.engines
            .iter()
            .find(|engine| same_path(&engine.root, root))
    }

    /// The engine new projects are made with: the one named, or the first where the name is
    /// stale, or none in an empty list.
    pub fn default_engine(&self) -> Option<&EngineEntry> {
        self.default
            .as_deref()
            .and_then(|id| self.find(id))
            .or_else(|| self.engines.first())
    }

    /// Adds the engine at `root` with its programs in `bin`, and returns its id. The same
    /// checkout and program folder again is the same engine: its label is updated where one is
    /// given, and its id is returned. The first engine added becomes the default.
    pub fn add(&mut self, root: &str, bin: &str, label: &str) -> String {
        if let Some(engine) = self
            .engines
            .iter_mut()
            .find(|engine| same_path(&engine.root, root) && same_path(&engine.bin, bin))
        {
            if !label.is_empty() {
                label.clone_into(&mut engine.label);
            }
            return engine.id.clone();
        }
        let id = self.free_id(&slug(if label.is_empty() {
            root.rsplit('/').next().unwrap_or(root)
        } else {
            label
        }));
        self.engines.push(EngineEntry {
            id: id.clone(),
            root: root.to_owned(),
            bin: bin.to_owned(),
            label: label.to_owned(),
            other: toml::Table::new(),
        });
        if self
            .default
            .as_deref()
            .and_then(|id| self.find(id))
            .is_none()
        {
            self.default = Some(id.clone());
        }
        id
    }

    /// Takes the engine `id` off the list; its files are not touched. Where it was the default,
    /// the first engine left becomes it. Returns whether it was on the list.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.engines.len();
        self.engines.retain(|engine| engine.id != id);
        if self.default.as_deref() == Some(id) {
            self.default = self.engines.first().map(|engine| engine.id.clone());
        }
        self.engines.len() != before
    }

    /// Makes `id` the engine new projects use.
    pub fn set_default(&mut self, id: &str) -> Result<(), String> {
        if self.find(id).is_none() {
            return Err(format!(
                "no engine `{id}` (known: {})",
                self.ids().join(", ")
            ));
        }
        self.default = Some(id.to_owned());
        Ok(())
    }

    /// Every engine's id, in the list's order.
    pub fn ids(&self) -> Vec<&str> {
        self.engines
            .iter()
            .map(|engine| engine.id.as_str())
            .collect()
    }

    /// `base`, or `base-2`, `base-3` and so on where it is taken.
    fn free_id(&self, base: &str) -> String {
        if self.find(base).is_none() {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|id| self.find(id).is_none())
            .expect("an unbounded range has a free number")
    }
}

/// `text` as an id: lower case, with every run of other characters as one `-`.
fn slug(text: &str) -> String {
    let mut slug = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "engine".to_owned()
    } else {
        slug.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_dir;

    #[test]
    fn ids_come_from_the_label_or_the_folder_and_never_repeat() {
        let mut list = EngineList::default();
        let first = list.add(
            "D:/ackee-game-engine",
            "D:/ackee-game-engine/target/debug",
            "",
        );
        assert_eq!(first, "ackee-game-engine");
        assert_eq!(list.default.as_deref(), Some("ackee-game-engine"));

        // The same checkout built a second way is a second engine.
        let release = list.add(
            "D:/ackee-game-engine",
            "D:/ackee-game-engine/target/release",
            "",
        );
        assert_eq!(release, "ackee-game-engine-2");
        let labelled = list.add("E:/work/engine", "G:/targets/engine", "Phase 93 (work)");
        assert_eq!(labelled, "phase-93-work");
        assert_eq!(list.find(&labelled).unwrap().title(), "Phase 93 (work)");
        assert_eq!(list.find(&first).unwrap().title(), "ackee-game-engine");

        // The same engine again is the same row, relabelled.
        let again = list.add(
            "d:\\ackee-game-engine\\",
            "D:/ackee-game-engine/target/debug/",
            "Main",
        );
        if cfg!(windows) {
            assert_eq!(again, first);
            assert_eq!(list.engines.len(), 3);
            assert_eq!(list.find(&first).unwrap().label, "Main");
        }
        assert_eq!(
            list.default.as_deref(),
            Some("ackee-game-engine"),
            "adding more does not move the default"
        );
        assert_eq!(slug("!!!"), "engine");
    }

    #[test]
    fn the_default_follows_removal_and_refuses_unknown_ids() {
        let mut list = EngineList::default();
        assert!(list.default_engine().is_none());
        let a = list.add("D:/a", "D:/a/target/debug", "");
        let b = list.add("D:/b", "D:/b/target/debug", "");
        assert_eq!(list.default_engine().unwrap().id, a);
        list.set_default(&b).unwrap();
        assert_eq!(list.default_engine().unwrap().id, b);
        let error = list.set_default("nowhere").unwrap_err();
        assert!(error.contains("nowhere") && error.contains(&a), "{error}");

        assert!(list.remove(&b));
        assert!(!list.remove(&b));
        assert_eq!(list.default.as_deref(), Some(a.as_str()));
        assert!(list.remove(&a));
        assert_eq!(list.default, None);

        // A default naming an engine that is gone falls back to the first.
        let mut stale = EngineList::default();
        stale.add("D:/a", "D:/a/target/debug", "");
        stale.default = Some("gone".into());
        assert_eq!(stale.default_engine().unwrap().id, "a");
        assert_eq!(stale.find_by_root("D:/a/").unwrap().id, "a");
    }

    #[test]
    fn an_engines_state_is_read_from_its_folders() {
        let dir = temp_dir("engine_state");
        let root = dir.join("engine");
        let mut list = EngineList::default();
        let id = list.add(
            &crate::stored_path(&root),
            &crate::stored_path(&root.join("target/debug")),
            "",
        );
        let engine = list.find(&id).unwrap().clone();
        assert_eq!(engine.state(), EngineState::Missing);
        assert_eq!(find_bin(&root), None);

        std::fs::create_dir_all(root.join("sdk/rust/ackee")).unwrap();
        std::fs::create_dir_all(root.join("sdk/cpp")).unwrap();
        std::fs::write(root.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
        std::fs::write(root.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
        assert!(is_engine_checkout(&root));
        assert_eq!(engine.state(), EngineState::NotBuilt);

        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::write(root.join("target/debug").join(program_name("ackee")), "").unwrap();
        assert_eq!(engine.state(), EngineState::Ready);
        assert_eq!(find_bin(&root), Some(root.join("target/debug")));
        assert!(
            engine
                .program("ackee_editor")
                .ends_with(program_name("ackee_editor"))
        );

        // A release build is preferred where both are there.
        std::fs::create_dir_all(root.join("target/release")).unwrap();
        std::fs::write(root.join("target/release").join(program_name("ackee")), "").unwrap();
        assert_eq!(find_bin(&root), Some(root.join("target/release")));
        assert_eq!(EngineState::NotBuilt.name(), "not_built");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_file_round_trips() {
        let mut list = EngineList::default();
        list.add("D:/a", "D:/a/target/debug", "Main");
        let text = toml::to_string_pretty(&list).unwrap();
        assert!(
            text.contains("[[engine]]") && text.contains("default = \"main\""),
            "{text}"
        );
        assert_eq!(toml::from_str::<EngineList>(&text).unwrap(), list);
        assert_eq!(
            toml::from_str::<EngineList>("").unwrap(),
            EngineList::default()
        );
    }
}
