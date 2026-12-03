//! The per-user folders Ackee's programs use, in one place.
//!
//! | What | Windows | macOS | Elsewhere |
//! |---|---|---|---|
//! | a game's saves | `%APPDATA%\<name>\saves` | `~/Library/Application Support/<name>/saves` | `$XDG_DATA_HOME/<name>/saves` |
//! | rebuildable caches | `%LOCALAPPDATA%\<name>` | `~/Library/Caches/<name>` | `$XDG_CACHE_HOME/<name>` |
//! | settings | `%APPDATA%\<name>` | `~/Library/Application Support/<name>` | `$XDG_CONFIG_HOME/<name>` |
//!
//! A Mac uses the folders Apple's guidelines give (Phase 100A3), which a sandboxed Mac App
//! Store build is redirected into its own container without a change here.
//!
//! The tools' own settings (the launcher's lists of projects and engines) live in
//! [`ackee_settings_dir`], which `ACKEE_USER_DIR` moves: tests and CI set it, so a run never
//! writes into the developer's own lists.

use std::path::PathBuf;

/// Moves [`ackee_settings_dir`] to a folder of the caller's choosing.
pub const USER_DIR_ENV: &str = "ACKEE_USER_DIR";

/// Under the home folder on macOS: what a game keeps (saves, settings) and what it can rebuild.
const MAC_APPLICATION_SUPPORT: &str = "Library/Application Support";
const MAC_CACHES: &str = "Library/Caches";

/// An environment variable as a folder, where it is set and not empty.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// The user's home folder joined with `rest`, on the platforms that say where home is.
fn home(rest: &str) -> Option<PathBuf> {
    env_dir("HOME").map(|home| home.join(rest))
}

/// Where a game keeps its save files: `%APPDATA%\<name>\saves` on Windows,
/// `~/Library/Application Support/<name>/saves` on macOS, and
/// `$XDG_DATA_HOME/<name>/saves` (or `~/.local/share/<name>/saves`) elsewhere.
pub fn user_save_dir(name: &str) -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home(MAC_APPLICATION_SUPPORT)
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        env_dir("XDG_DATA_HOME").or_else(|| home(".local/share"))
    }?;
    Some(base.join(name).join("saves"))
}

/// Where the engine keeps rebuildable caches (compiled pipelines, downloads):
/// `%LOCALAPPDATA%\<name>` on Windows, `~/Library/Caches/<name>` on macOS, and
/// `$XDG_CACHE_HOME/<name>` (or `~/.cache/<name>`) elsewhere.
pub fn user_cache_dir(name: &str) -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home(MAC_CACHES)
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        env_dir("XDG_CACHE_HOME").or_else(|| home(".cache"))
    }?;
    Some(base.join(name))
}

/// Where a program keeps settings the user chose: `%APPDATA%\<name>` on Windows,
/// `~/Library/Application Support/<name>` on macOS, and `$XDG_CONFIG_HOME/<name>` (or
/// `~/.config/<name>`) elsewhere.
pub fn user_config_dir(name: &str) -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home(MAC_APPLICATION_SUPPORT)
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        env_dir("XDG_CONFIG_HOME").or_else(|| home(".config"))
    }?;
    Some(base.join(name))
}

/// Where Ackee's own tools keep what is the user's and not a project's: the launcher's lists of
/// projects and engines, and its settings. `ACKEE_USER_DIR` where that is set, and otherwise
/// `%APPDATA%\Ackee` on Windows and `$XDG_CONFIG_HOME/ackee` (or `~/.config/ackee`) elsewhere.
pub fn ackee_settings_dir() -> Option<PathBuf> {
    env_dir(USER_DIR_ENV).or_else(|| user_config_dir(if cfg!(windows) { "Ackee" } else { "ackee" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn save_dirs_are_per_game() {
        if let Some(dir) = user_save_dir("my_game") {
            assert!(dir.ends_with(Path::new("my_game").join("saves")));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_keeps_them_under_library() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(
            user_save_dir("my_game").unwrap(),
            home.join("Library/Application Support/my_game/saves")
        );
        assert_eq!(
            user_config_dir("my_game").unwrap(),
            home.join("Library/Application Support/my_game")
        );
        assert_eq!(
            user_cache_dir("my_game").unwrap(),
            home.join("Library/Caches/my_game")
        );
    }

    #[test]
    fn each_kind_of_folder_ends_in_the_name() {
        for dir in [user_cache_dir("my_game"), user_config_dir("my_game")]
            .into_iter()
            .flatten()
        {
            assert!(dir.ends_with("my_game"), "{}", dir.display());
        }
    }
}
