//! Where a game's saves live.
//!
//! Mounted sources are read-only and a browser has no save directory, so saves go through a
//! [`SaveStore`] instead of the file system: a slot name in, bytes out. The player uses
//! [`DirectorySaveStore`] on native targets and the web player an IndexedDB store; tests and
//! headless runs use [`MemorySaveStore`], which keeps saves in the process.
//!
//! Slot names come from gameplay code, so [`slot_file_name`] reduces them to the characters
//! that are safe everywhere before they reach a file system or a database key.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

/// The named save slots of one game. Implementations are cheap to clone through an [`Arc`].
pub trait SaveStore: Send + Sync + std::fmt::Debug {
    /// Reads a slot, or [`io::ErrorKind::NotFound`] if it was never written.
    fn read(&self, slot: &str) -> io::Result<Vec<u8>>;

    /// Writes a slot, replacing what was there.
    fn write(&self, slot: &str, bytes: &[u8]) -> io::Result<()>;

    /// Removes a slot. Removing one that does not exist succeeds.
    fn remove(&self, slot: &str) -> io::Result<()>;

    /// Every slot with something in it, sorted.
    fn slots(&self) -> io::Result<Vec<String>>;

    /// Whether a slot has been written.
    fn contains(&self, slot: &str) -> bool {
        !matches!(
            self.read(slot).map_err(|e| e.kind()),
            Err(io::ErrorKind::NotFound)
        )
    }
}

/// The file name a slot is stored under: its ASCII letters, digits and underscores, with
/// everything else replaced by `_`, plus `extension`.
///
/// This is deliberately blunt. A save slot is a name gameplay code chose ("autosave",
/// "slot 1"), not a path, and mapping it this way keeps it from reaching outside the store on
/// any platform.
pub fn slot_file_name(slot: &str, extension: &str) -> String {
    let stem: String = slot
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{stem}{extension}")
}

/// Saves in memory, for tests, headless runs and replays that must not touch the disk.
#[derive(Debug, Default)]
pub struct MemorySaveStore {
    slots: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemorySaveStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SaveStore for MemorySaveStore {
    fn read(&self, slot: &str) -> io::Result<Vec<u8>> {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(slot)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, slot.to_owned()))
    }

    fn write(&self, slot: &str, bytes: &[u8]) -> io::Result<()> {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(slot.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn remove(&self, slot: &str) -> io::Result<()> {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(slot);
        Ok(())
    }

    fn slots(&self) -> io::Result<Vec<String>> {
        Ok(self
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect())
    }
}

/// Saves as files in a directory, one file per slot. The directory is created on the first
/// write, so a game that never saves leaves nothing behind.
#[cfg(feature = "disk")]
#[derive(Debug, Clone)]
pub struct DirectorySaveStore {
    dir: std::path::PathBuf,
    extension: String,
}

#[cfg(feature = "disk")]
impl DirectorySaveStore {
    /// A store writing `<dir>/<slot>.ron`.
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self::with_extension(dir, ".ron")
    }

    pub fn with_extension(dir: impl Into<std::path::PathBuf>, extension: &str) -> Self {
        Self {
            dir: dir.into(),
            extension: extension.to_owned(),
        }
    }

    pub fn directory(&self) -> &std::path::Path {
        &self.dir
    }

    /// The file a slot is stored in.
    pub fn path(&self, slot: &str) -> std::path::PathBuf {
        self.dir.join(slot_file_name(slot, &self.extension))
    }
}

#[cfg(feature = "disk")]
impl SaveStore for DirectorySaveStore {
    fn read(&self, slot: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.path(slot))
    }

    fn write(&self, slot: &str, bytes: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.path(slot), bytes)
    }

    fn remove(&self, slot: &str) -> io::Result<()> {
        match std::fs::remove_file(self.path(slot)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn slots(&self) -> io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(&self.dir) {
            // A game that has never saved has no directory, and so no slots.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other?,
        };
        let mut slots = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if let Some(stem) = name.strip_suffix(&self.extension) {
                slots.push(stem.to_owned());
            }
        }
        slots.sort();
        Ok(slots)
    }
}

/// The store a game uses, shared between the engine and gameplay code.
pub type SharedSaveStore = Arc<dyn SaveStore>;

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(store: &dyn SaveStore) {
        assert!(!store.contains("slot 1"));
        assert_eq!(
            store.read("slot 1").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        store.write("slot 1", b"first").unwrap();
        store.write("auto", b"second").unwrap();
        assert_eq!(store.read("slot 1").unwrap(), b"first");
        assert!(store.contains("slot 1"));
        store.write("slot 1", b"again").unwrap();
        assert_eq!(store.read("slot 1").unwrap(), b"again");
        assert_eq!(store.slots().unwrap(), ["auto", "slot_1"]);
        store.remove("slot 1").unwrap();
        store.remove("slot 1").unwrap();
        assert_eq!(store.slots().unwrap(), ["auto"]);
    }

    #[test]
    fn memory_store_round_trips() {
        let store = MemorySaveStore::new();
        // Memory keeps the name as given; the on-disk store maps it to a file name.
        store.write("slot_1", b"first").unwrap();
        assert_eq!(store.read("slot_1").unwrap(), b"first");
        assert_eq!(store.slots().unwrap(), ["slot_1"]);
        store.remove("slot_1").unwrap();
        assert!(store.slots().unwrap().is_empty());
    }

    #[cfg(feature = "disk")]
    #[test]
    fn directory_store_round_trips() {
        let dir = std::env::temp_dir().join(format!("ackee-saves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = DirectorySaveStore::new(&dir);
        // Nothing exists until the first write.
        assert!(store.slots().unwrap().is_empty());
        assert!(!dir.exists());
        round_trip(&store);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slot_names_lose_everything_that_is_not_a_file_name() {
        assert_eq!(slot_file_name("slot 1", ".ron"), "slot_1.ron");
        assert_eq!(
            slot_file_name("../../etc/passwd", ".ron"),
            "______etc_passwd.ron"
        );
        assert_eq!(slot_file_name("auto", ""), "auto");
    }
}
