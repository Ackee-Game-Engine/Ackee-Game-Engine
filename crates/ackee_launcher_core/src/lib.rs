//! What the Ackee Launcher knows that is the developer's and not any one project's: which
//! projects are on this machine, which engines, and the launcher's own settings (Phase 93a).
//!
//! Three programs read and write these lists: the launcher, the `ackee` command-line tool
//! (`ackee new` and `ackee edit` record the project they touch) and the editor. So the lists are
//! plain TOML files in the per-user settings folder
//! ([`ackee_project::user_dirs::ackee_settings_dir`]), and every change goes through
//! [`Registry`], which holds a lock while it reads, edits and replaces a file.
//!
//! ```toml
//! # projects.toml
//! version = 1
//!
//! [[project]]
//! path = "D:/games/my_game"
//! last_opened = 1794000000   # seconds since 1970, UTC
//! pinned = true
//! ```
//!
//! ```toml
//! # engines.toml
//! version = 1
//! default = "ackee-game-engine"
//!
//! [[engine]]
//! id = "ackee-game-engine"
//! root = "D:/ackee-game-engine"            # the source checkout
//! bin = "D:/ackee-game-engine/target/debug" # where its programs were built
//! label = "Main checkout"
//! ```
//!
//! A newer launcher may write keys this one does not know. They are kept: every list carries
//! what it did not understand and writes it back.
//!
//! This crate has no UI and links no engine crate beyond `ackee_project`. What a project *is*
//! is read by [`mod@inspect`], which needs only the `[project]` section of `ackee.toml`, so a
//! project saved by a newer engine still lists.

pub mod actions;
pub mod editor_lock;
pub mod engines;
pub mod inspect;
pub mod job;
pub mod probe;
pub mod projects;
pub mod retarget;
pub mod settings;
mod store;
pub mod tool_path;

pub use engines::{EngineEntry, EngineList, EngineState};
pub use inspect::{ProjectInfo, ProjectState, Space, inspect, scan};
pub use probe::{DoctorReport, EngineInfo, Finding, SampleList, Status, TemplateList};
pub use projects::{ProjectEntry, ProjectList};
pub use settings::{AfterOpen, LauncherSettings};
pub use store::Registry;

use std::path::Path;

/// The version of the list files this crate writes. A file with a higher one is still read,
/// and keeps its number when it is written back.
pub const FILE_VERSION: u32 = 1;

/// Now, as the lists store a time: seconds since 1970, UTC.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// A folder as the lists store it: absolute, without Windows' `\\?\` prefix, and with forward
/// slashes so one file reads the same on every platform. A folder that does not exist is made
/// absolute without being resolved, so a missing project keeps the name it had.
pub fn stored_path(path: &Path) -> String {
    let absolute = ackee_project::normalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace('\\', "/");
    let trimmed = text.trim_end_matches('/');
    // `C:/` and `/` are folders too; only a longer path loses its last slash.
    if trimmed.is_empty() || trimmed.ends_with(':') {
        text
    } else {
        trimmed.to_owned()
    }
}

/// Whether two stored paths name one folder: slashes either way, and letter case ignored on
/// Windows, where the file system ignores it.
pub fn same_path(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}

fn path_key(path: &str) -> String {
    let text = path.replace('\\', "/");
    let trimmed = text.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn file_version() -> u32 {
    FILE_VERSION
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_paths_use_forward_slashes_and_compare_as_folders() {
        let here = stored_path(Path::new("."));
        assert!(!here.contains('\\') && !here.ends_with('/'), "{here}");
        assert!(Path::new(&here).is_absolute(), "{here}");

        // A folder that is not there still gets an absolute name.
        let gone = stored_path(Path::new("no/such/ackee_project"));
        assert!(gone.ends_with("no/such/ackee_project"), "{gone}");
        assert!(Path::new(&gone).is_absolute(), "{gone}");

        assert!(same_path("D:/games/a", "D:\\games\\a\\"));
        assert!(!same_path("D:/games/a", "D:/games/b"));
        assert_eq!(
            same_path("D:/Games/A", "d:/games/a"),
            cfg!(windows),
            "case matters only where the file system says so"
        );
    }
}
