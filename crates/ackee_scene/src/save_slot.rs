//! Save slots that can't be half written (Phase 39a).
//!
//! A slot is written to `<slot>.tmp` beside it, flushed to disk, and renamed over the slot;
//! the slot it replaces becomes `<slot>.bak` first, and the new one is read back before the
//! save counts as done. So at every moment one of the slot and its `.bak` is whole: a crash or
//! a power cut while writing leaves the old slot, and one between the two renames leaves the
//! `.bak`, which loading falls back to.
//!
//! The slot's first line is a RON comment, so older loaders still read it:
//!
//! ```text
//! // ackee-save 1 version=3 fnv=9c1f5ab2d64e0f18
//! ```
//!
//! `version` is the game's `save_version` (from `ackee.toml`), which [`peek_version`] reports
//! so a game can migrate an old slot or refuse it; `fnv` is a 64-bit FNV-1a checksum of
//! everything after the line. Loading checks it: a slot that fails (or doesn't parse) is
//! replaced by its `.bak` when that one is whole, and the error says why either way. A slot
//! without the line (written before Phase 39a) loads as before, unchecked.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::format::{SceneError, SceneFile};

/// The header's tag.
const MAGIC: &str = "// ackee-save 1";

/// A slot's steps, for tests that stop a save after each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// `<slot>.tmp` written and flushed.
    Written,
    /// The old slot moved to `<slot>.bak`.
    BackedUp,
    /// `<slot>.tmp` renamed over the slot.
    Renamed,
}

/// 64-bit FNV-1a.
pub fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `<slot>.bak`.
pub fn backup_path(slot: &Path) -> PathBuf {
    with_suffix(slot, "bak")
}

fn temp_path(slot: &Path) -> PathBuf {
    with_suffix(slot, "tmp")
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

/// A slot's text: the header line, then the scene.
pub fn encode(scene: &SceneFile, version: u32) -> String {
    let body = scene.to_ron();
    format!(
        "{MAGIC} version={version} fnv={:016x}\n{body}",
        checksum(body.as_bytes())
    )
}

/// What a slot's header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    pub checksum: u64,
}

/// The header and the scene text after it; `None` for a slot without one.
fn split(text: &str) -> Option<(Header, &str)> {
    let (first, body) = text.split_once('\n')?;
    let rest = first.trim_end_matches('\r').strip_prefix(MAGIC)?;
    let mut version = None;
    let mut sum = None;
    for field in rest.split_whitespace() {
        if let Some(v) = field.strip_prefix("version=") {
            version = v.parse().ok();
        } else if let Some(v) = field.strip_prefix("fnv=") {
            sum = u64::from_str_radix(v, 16).ok();
        }
    }
    Some((
        Header {
            version: version?,
            checksum: sum?,
        },
        body,
    ))
}

/// Reads a slot's text into a scene, checking its checksum.
pub fn decode(text: &str, path: &Path) -> Result<(SceneFile, Option<Header>), SceneError> {
    match split(text) {
        Some((header, body)) => {
            let found = checksum(body.as_bytes());
            if found != header.checksum {
                return Err(SceneError::Parse {
                    path: path.into(),
                    message: format!(
                        "the save is damaged: its checksum is {found:016x}, not the {:016x} it was written with",
                        header.checksum
                    ),
                });
            }
            Ok((SceneFile::parse(body, path)?, Some(header)))
        }
        None if text.starts_with(MAGIC) => Err(SceneError::Parse {
            path: path.into(),
            message: "the save's first line is damaged".into(),
        }),
        None => Ok((SceneFile::parse(text, path)?, None)),
    }
}

fn write_error(path: &Path, error: impl std::fmt::Display) -> SceneError {
    SceneError::Write {
        path: path.into(),
        message: error.to_string(),
    }
}

/// Writes a slot so it can't be left half written (see the module), stopping after `stop`
/// when given (tests).
pub fn write_until(
    slot: &Path,
    scene: &SceneFile,
    version: u32,
    stop: Option<Step>,
) -> Result<(), SceneError> {
    if let Some(parent) = slot.parent() {
        std::fs::create_dir_all(parent).map_err(|e| write_error(parent, e))?;
    }
    let text = encode(scene, version);
    let temp = temp_path(slot);
    {
        let mut file = std::fs::File::create(&temp).map_err(|e| write_error(&temp, e))?;
        file.write_all(text.as_bytes())
            .map_err(|e| write_error(&temp, e))?;
        file.sync_all().map_err(|e| write_error(&temp, e))?;
    }
    if stop == Some(Step::Written) {
        return Ok(());
    }
    let backup = backup_path(slot);
    if slot.exists() {
        // Only a whole slot becomes the backup: a damaged one would replace a good `.bak`.
        let whole = std::fs::read_to_string(slot)
            .ok()
            .is_some_and(|old| decode(&old, slot).is_ok());
        if whole {
            std::fs::rename(slot, &backup).map_err(|e| write_error(&backup, e))?;
        }
    }
    if stop == Some(Step::BackedUp) {
        return Ok(());
    }
    std::fs::rename(&temp, slot).map_err(|e| write_error(slot, e))?;
    sync_dir(slot);
    if stop == Some(Step::Renamed) {
        return Ok(());
    }
    // Read back: the save is done only when the slot reads as what was written.
    let back = std::fs::read_to_string(slot).map_err(|e| write_error(slot, e))?;
    if back != text {
        return Err(write_error(slot, "the save read back differently"));
    }
    Ok(())
}

/// Writes a slot (see the module).
pub fn write(slot: &Path, scene: &SceneFile, version: u32) -> Result<(), SceneError> {
    write_until(slot, scene, version, None)
}

/// Makes the renames last through a power cut, where the platform can (Unix).
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(dir) = std::fs::File::open(dir)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// A loaded slot.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub scene: SceneFile,
    /// The game's `save_version` it was written with (`None` before Phase 39a).
    pub version: Option<u32>,
    /// Why the slot itself couldn't be used, when this came from its `.bak`.
    pub fell_back: Option<String>,
}

fn read(path: &Path) -> Result<(SceneFile, Option<Header>), SceneError> {
    let text = std::fs::read_to_string(path).map_err(|source| SceneError::Io {
        path: path.into(),
        source,
    })?;
    decode(&text, path)
}

/// Loads a slot, falling back to its `.bak` when the slot is missing, damaged or doesn't
/// parse.
pub fn load(slot: &Path) -> Result<Loaded, SceneError> {
    let first = match read(slot) {
        Ok((scene, header)) => {
            return Ok(Loaded {
                scene,
                version: header.map(|h| h.version),
                fell_back: None,
            });
        }
        Err(error) => error,
    };
    match read(&backup_path(slot)) {
        Ok((scene, header)) => Ok(Loaded {
            scene,
            version: header.map(|h| h.version),
            fell_back: Some(first.to_string()),
        }),
        Err(_) => Err(first),
    }
}

/// The `save_version` a slot was written with, without loading it: `None` for an empty slot,
/// `Some(0)` for one written before Phase 39a.
pub fn peek_version(slot: &Path) -> Option<u32> {
    let read_first = |path: &Path| -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        Some(text.lines().next().unwrap_or_default().to_owned())
    };
    let line = read_first(slot).or_else(|| read_first(&backup_path(slot)))?;
    Some(split(&format!("{line}\n")).map_or(0, |(h, _)| h.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ackee_save_slot_tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn scene(score: f64) -> SceneFile {
        let mut scene = SceneFile::default();
        scene.globals.insert("score".into(), score);
        scene
    }

    fn score(loaded: &Loaded) -> f64 {
        loaded.scene.globals["score"]
    }

    #[test]
    fn a_save_stopped_at_any_step_leaves_a_slot_that_loads() {
        for stop in [Step::Written, Step::BackedUp, Step::Renamed] {
            let dir = dir(&format!("{stop:?}"));
            let slot = dir.join("slot1.ron");
            write(&slot, &scene(1.0), 2).unwrap();
            write(&slot, &scene(2.0), 2).unwrap();
            write_until(&slot, &scene(3.0), 2, Some(stop)).unwrap();
            let loaded = load(&slot).unwrap();
            let expected: &[f64] = match stop {
                // The old slot is still in place.
                Step::Written => &[2.0],
                // Between the renames there is no slot: the backup is the old one.
                Step::BackedUp => &[2.0],
                Step::Renamed => &[3.0],
            };
            assert!(
                expected.contains(&score(&loaded)),
                "{stop:?}: {}",
                score(&loaded)
            );
            assert_eq!(loaded.version, Some(2));
        }
    }

    #[test]
    fn a_flipped_byte_is_caught_and_the_backup_loads() {
        let dir = dir("flipped");
        let slot = dir.join("slot1.ron");
        write(&slot, &scene(1.0), 1).unwrap();
        write(&slot, &scene(2.0), 1).unwrap();
        let mut bytes = std::fs::read(&slot).unwrap();
        let at = bytes.len() - 10;
        bytes[at] ^= 0x01;
        std::fs::write(&slot, &bytes).unwrap();
        let loaded = load(&slot).unwrap();
        assert_eq!(score(&loaded), 1.0, "the backup holds the save before");
        assert!(loaded.fell_back.unwrap().contains("damaged"));
        // Without a backup the damage is an error that says so.
        std::fs::remove_file(backup_path(&slot)).unwrap();
        let error = load(&slot).unwrap_err().to_string();
        assert!(error.contains("damaged"), "{error}");
        // Saving over a damaged slot keeps it from becoming the backup.
        write(&slot, &scene(5.0), 1).unwrap();
        assert!(!backup_path(&slot).exists());
    }

    #[test]
    fn versions_are_peeked_and_old_slots_still_load() {
        let dir = dir("versions");
        let slot = dir.join("slot1.ron");
        assert_eq!(peek_version(&slot), None);
        write(&slot, &scene(1.0), 7).unwrap();
        assert_eq!(peek_version(&slot), Some(7));
        // A slot from before Phase 39a: no header, version 0, loads unchecked.
        std::fs::write(&slot, scene(4.0).to_ron()).unwrap();
        assert_eq!(peek_version(&slot), Some(0));
        let loaded = load(&slot).unwrap();
        assert_eq!((score(&loaded), loaded.version), (4.0, None));
        assert!(
            SceneFile::parse(&encode(&scene(1.0), 3), &slot).is_ok(),
            "the header is a comment"
        );
    }
}
