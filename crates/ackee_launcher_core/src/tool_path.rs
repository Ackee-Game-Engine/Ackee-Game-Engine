//! Where the launcher's programs look for the tools a build needs: `cargo`, `cmake`, Ninja.
//!
//! A terminal's `PATH` comes from the shell's profile, which is where rustup and Homebrew add
//! `~/.cargo/bin` and `/opt/homebrew/bin`. An app started from the Finder, the Dock or
//! Spotlight on macOS gets only `/usr/bin:/bin:/usr/sbin:/sbin`, and a Linux desktop's launcher
//! often lacks `~/.cargo/bin` too. `ackee` would then fail with "failed to run cargo". Windows
//! gives every program the user's whole `PATH`, so it needs nothing.
//!
//! [`tool_path`] is the launcher's `PATH` with the usual places for these tools added at its
//! end, those that exist and are missing. The launcher sets it on what it starts, and what
//! those start (the build, the editor, the player) inherits it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The `PATH` to start the engine's programs with: this process's own, followed by the
/// usual folders for `cargo`, `cmake` and Ninja that exist and it lacks. `None` where nothing
/// is missing, or on Windows.
#[must_use]
pub fn tool_path() -> Option<OsString> {
    if cfg!(windows) {
        return None;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    with_tool_dirs(&current, &tool_dirs(home.as_deref(), cargo_home.as_deref()))
}

/// Where rustup, Homebrew and the CMake app put their programs, most likely first.
fn tool_dirs(home: Option<&Path>, cargo_home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(cargo_home) = cargo_home {
        dirs.push(cargo_home.join("bin"));
    }
    if let Some(home) = home {
        dirs.push(home.join(".cargo/bin"));
    }
    dirs.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Applications/CMake.app/Contents/bin",
        ]
        .map(PathBuf::from),
    );
    dirs
}

/// `current` with each of `dirs` that is a folder and not already in it added at the end, or
/// `None` when none is.
fn with_tool_dirs(current: &OsString, dirs: &[PathBuf]) -> Option<OsString> {
    let mut paths: Vec<PathBuf> = std::env::split_paths(current).collect();
    let before = paths.len();
    for dir in dirs {
        if dir.is_dir() && !paths.contains(dir) {
            paths.push(dir.clone());
        }
    }
    if paths.len() == before {
        return None;
    }
    std::env::join_paths(paths).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Finder-started app's `PATH` gets the tool folders that exist, after its own, once.
    #[test]
    fn a_bare_path_gains_the_tool_folders_that_exist() {
        let temp = std::env::temp_dir().join(format!("ackee_tool_path_{}", std::process::id()));
        let cargo_bin = temp.join(".cargo/bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        let bare = OsString::from("/usr/bin:/bin");
        let dirs = [cargo_bin.clone(), temp.join("missing")];

        let path = with_tool_dirs(&bare, &dirs).expect("cargo's folder is missing from it");
        let paths: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            paths,
            [PathBuf::from("/usr/bin"), PathBuf::from("/bin"), cargo_bin]
        );
        // Already there: nothing to change.
        assert_eq!(with_tool_dirs(&path, &dirs), None);
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn rustup_and_homebrew_folders_are_looked_for() {
        let dirs = tool_dirs(Some(Path::new("/Users/me")), None);
        assert_eq!(dirs[0], PathBuf::from("/Users/me/.cargo/bin"));
        assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
    }
}
