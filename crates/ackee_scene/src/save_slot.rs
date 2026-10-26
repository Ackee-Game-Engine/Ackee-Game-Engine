//! Save slots that can't be half written (Phase 39a).
//!
//! A slot is written to `<slot>.tmp` beside it, flushed to disk, and renamed over the slot;
//! the slot it replaces becomes `<slot>.bak` first, and the new one is read back before the
//! save counts as done. So at every moment one of the slot and its `.bak` is whole: a crash or
//! a power cut while writing leaves the old slot (and a stale `.tmp`, which nothing reads and
//! the next save writes over), and one between the two renames leaves the `.bak`, which
//! loading falls back to.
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
use std::sync::Mutex;

use crate::format::{SceneError, SceneFile};

/// The header's tag.
const MAGIC: &str = "// ackee-save 1";

/// A slot's steps, for tests that stop a save after each one, as a crash or a killed process
/// would.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// `<slot>.tmp` made, nothing in it yet.
    Created,
    /// Half of the slot's bytes in `<slot>.tmp`, not flushed: killed in the middle of writing.
    HalfWritten,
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

/// Where the save slot `slot` is in the save directory `dir`: `<dir>/<slot>.ron`, with every
/// character of the name that is not an ASCII letter, digit or `_` written as `_`.
pub fn slot_path(dir: &Path, slot: &str) -> PathBuf {
    let slot: String = slot
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    dir.join(format!("{slot}.ron"))
}

/// The name a slot's file has in the store's cloud storage: `saves/<file name>`.
pub fn cloud_name(slot: &Path) -> Option<String> {
    Some(format!("saves/{}", slot.file_name()?.to_string_lossy()))
}

/// Deletes a slot, its backup and any temporary file a crashed write left (ABI 1.49's
/// `save_delete`). Whether the slot or its backup was there.
pub fn delete(slot: &Path) -> bool {
    let mut deleted = false;
    for path in [slot.to_path_buf(), backup_path(slot)] {
        deleted |= std::fs::remove_file(path).is_ok();
    }
    let _ = std::fs::remove_file(temp_path(slot));
    deleted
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
    write_text_until(slot, &encode(scene, version), stop)
}

/// Writes a slot (see the module).
pub fn write(slot: &Path, scene: &SceneFile, version: u32) -> Result<(), SceneError> {
    write_until(slot, scene, version, None)
}

/// Writes a slot's text as it is, header and all, the same way [`write()`] writes a scene: a
/// slot fetched from cloud storage is put in place like this.
pub fn write_text(slot: &Path, text: &str) -> Result<(), SceneError> {
    write_text_until(slot, text, None)
}

/// Writes a file that is not a scene the way [`write()`] writes a slot (Phase 87e's typed
/// records): `whole` says whether the file already there reads as whole, which is what may
/// become the backup.
pub fn write_text_checked(
    slot: &Path,
    text: &str,
    whole: &dyn Fn(&str) -> bool,
) -> Result<(), SceneError> {
    write_checked_until(slot, text, None, whole)
}

/// Slots whose next write stops at a step (tests): see [`stop_next_write`].
static STOPS: Mutex<Vec<(PathBuf, Step)>> = Mutex::new(Vec::new());

/// Makes the next write of a slot whose path ends with `slot` stop at `step`, as a process
/// killed there would: nothing after it runs, the files are left as they are, and the write
/// answers an error. Only for tests of what a game finds after such a crash; the one write
/// that stops is the only one affected.
#[doc(hidden)]
pub fn stop_next_write(slot: impl Into<PathBuf>, step: Step) {
    STOPS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((slot.into(), step));
}

/// The step a write of `slot` is to stop at, taken from [`stop_next_write`]'s list.
fn armed_stop(slot: &Path) -> Option<Step> {
    let mut stops = STOPS.lock().unwrap_or_else(|e| e.into_inner());
    let at = stops.iter().position(|(path, _)| slot.ends_with(path))?;
    Some(stops.remove(at).1)
}

fn write_text_until(slot: &Path, text: &str, stop: Option<Step>) -> Result<(), SceneError> {
    write_checked_until(slot, text, stop, &|old| decode(old, slot).is_ok())
}

fn write_checked_until(
    slot: &Path,
    text: &str,
    stop: Option<Step>,
    whole: &dyn Fn(&str) -> bool,
) -> Result<(), SceneError> {
    // A stop armed from outside stands for a crash: the caller is told the save didn't happen.
    let (stop, killed) = match armed_stop(slot) {
        Some(step) => (Some(step), true),
        None => (stop, false),
    };
    let stopped = |step: Step| -> Option<Result<(), SceneError>> {
        (stop == Some(step)).then(|| {
            if killed {
                Err(write_error(slot, format!("the save was stopped: {step:?}")))
            } else {
                Ok(())
            }
        })
    };
    if let Some(parent) = slot.parent() {
        std::fs::create_dir_all(parent).map_err(|e| write_error(parent, e))?;
    }
    let temp = temp_path(slot);
    {
        // A `.tmp` a crash left behind is written over.
        let mut file = std::fs::File::create(&temp).map_err(|e| write_error(&temp, e))?;
        if let Some(done) = stopped(Step::Created) {
            return done;
        }
        let bytes = text.as_bytes();
        let half = bytes.len() / 2;
        file.write_all(&bytes[..half])
            .map_err(|e| write_error(&temp, e))?;
        if let Some(done) = stopped(Step::HalfWritten) {
            return done;
        }
        file.write_all(&bytes[half..])
            .map_err(|e| write_error(&temp, e))?;
        file.sync_all().map_err(|e| write_error(&temp, e))?;
    }
    if let Some(done) = stopped(Step::Written) {
        return done;
    }
    let backup = backup_path(slot);
    if slot.exists() {
        // Only a whole slot becomes the backup: a damaged one would replace a good `.bak`.
        let is_whole = std::fs::read_to_string(slot)
            .ok()
            .is_some_and(|old| whole(&old));
        if is_whole {
            std::fs::rename(slot, &backup).map_err(|e| write_error(&backup, e))?;
        }
    }
    if let Some(done) = stopped(Step::BackedUp) {
        return done;
    }
    std::fs::rename(&temp, slot).map_err(|e| write_error(slot, e))?;
    sync_dir(slot);
    if let Some(done) = stopped(Step::Renamed) {
        return done;
    }
    // Read back: the save is done only when the slot reads as what was written.
    let back = std::fs::read_to_string(slot).map_err(|e| write_error(slot, e))?;
    if back != text {
        return Err(write_error(slot, "the save read back differently"));
    }
    Ok(())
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
        let steps = [
            Step::Created,
            Step::HalfWritten,
            Step::Written,
            Step::BackedUp,
            Step::Renamed,
        ];
        for stop in steps {
            let dir = dir(&format!("{stop:?}"));
            let slot = dir.join("slot1.ron");
            let temp = temp_path(&slot);
            write(&slot, &scene(1.0), 2).unwrap();
            write(&slot, &scene(2.0), 2).unwrap();
            assert!(!temp.exists(), "a finished save leaves no `.tmp`");
            write_until(&slot, &scene(3.0), 2, Some(stop)).unwrap();
            // Stopped before the rename, the `.tmp` is still there with as much of the save as
            // was written: nothing, half of it, or all of it.
            let left = std::fs::read_to_string(&temp).ok();
            let whole = encode(&scene(3.0), 2);
            match stop {
                Step::Created => assert_eq!(left.as_deref(), Some("")),
                Step::HalfWritten => {
                    let left = left.expect("a stale `.tmp`");
                    assert!(!left.is_empty() && left.len() < whole.len(), "{stop:?}");
                    assert!(whole.starts_with(&left));
                }
                Step::Written | Step::BackedUp => assert_eq!(left.as_deref(), Some(&*whole)),
                Step::Renamed => assert_eq!(left, None),
            }
            let loaded = load(&slot).unwrap();
            let expected = match stop {
                // The old slot is still in place, or (between the renames) is the backup.
                Step::Created | Step::HalfWritten | Step::Written | Step::BackedUp => 2.0,
                Step::Renamed => 3.0,
            };
            assert_eq!(score(&loaded), expected, "{stop:?}");
            assert_eq!(loaded.version, Some(2));
            // The next save goes over the stale `.tmp` and finishes.
            write(&slot, &scene(4.0), 2).unwrap();
            assert_eq!(score(&load(&slot).unwrap()), 4.0, "{stop:?}");
            assert!(!temp.exists(), "{stop:?}");
        }
    }

    #[test]
    fn a_write_stopped_from_outside_says_so_and_stops_only_once() {
        let dir = dir("armed");
        let slot = dir.join("slot1.ron");
        write(&slot, &scene(1.0), 1).unwrap();
        stop_next_write(Path::new("armed").join("slot1.ron"), Step::HalfWritten);
        let error = write(&slot, &scene(2.0), 1).unwrap_err().to_string();
        assert!(error.contains("stopped"), "{error}");
        assert_eq!(score(&load(&slot).unwrap()), 1.0);
        assert!(temp_path(&slot).exists());
        // The stop is used up.
        write(&slot, &scene(3.0), 1).unwrap();
        assert_eq!(score(&load(&slot).unwrap()), 3.0);
    }

    #[test]
    fn a_slot_written_as_text_is_written_the_same_way() {
        let dir = dir("text");
        let slot = dir.join("slot1.ron");
        let text = encode(&scene(6.0), 2);
        write_text(&slot, &text).unwrap();
        assert_eq!(std::fs::read_to_string(&slot).unwrap(), text);
        assert!(!temp_path(&slot).exists());
        let loaded = load(&slot).unwrap();
        assert_eq!((score(&loaded), loaded.version), (6.0, Some(2)));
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
