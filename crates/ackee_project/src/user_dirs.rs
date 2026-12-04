//! The per-user folders Ackee's programs use, in one place.
//!
//! | What | Windows | macOS, iOS and iPadOS | Android | Elsewhere |
//! |---|---|---|---|---|
//! | a game's saves | `%APPDATA%\<name>\saves` | `~/Library/Application Support/<name>/saves` | `<files>/<name>/saves` | `$XDG_DATA_HOME/<name>/saves` |
//! | rebuildable caches | `%LOCALAPPDATA%\<name>` | `~/Library/Caches/<name>` | `<cache>/<name>` | `$XDG_CACHE_HOME/<name>` |
//! | settings | `%APPDATA%\<name>` | `~/Library/Application Support/<name>` | `<files>/<name>` | `$XDG_CONFIG_HOME/<name>` |
//!
//! Which column a program uses is a [`SaveStore`] (Phase 100A7): [`platform_store`] picks the
//! one the program was built for. On Apple's systems the home folder is the app's own: a Mac
//! user's home, or the sandbox container of an iOS app or a Mac App Store build, so one layout
//! serves all of them, and iOS backs up `Application Support` and leaves `Caches` out, as a
//! save and a cache should be. Android's folders are the app's internal storage, which only the
//! activity knows, so the Android runtime (Phase 100B) builds its [`AppStorage`] from them.
//!
//! Saves are written into these folders by `ackee_scene::save_slot`, crash-safe on every
//! platform; a store only says where.
//!
//! The tools' own settings (the launcher's lists of projects and engines) live in
//! [`ackee_settings_dir`], which `ACKEE_USER_DIR` moves: tests and CI set it, so a run never
//! writes into the developer's own lists.

use std::path::PathBuf;

/// Moves [`ackee_settings_dir`] to a folder of the caller's choosing.
pub const USER_DIR_ENV: &str = "ACKEE_USER_DIR";

/// Under the home folder on Apple's systems: what a game keeps (saves, settings) and what it
/// can rebuild.
const APPLE_APPLICATION_SUPPORT: &str = "Library/Application Support";
const APPLE_CACHES: &str = "Library/Caches";

/// Where a game's saves, settings and caches go on one platform.
pub trait SaveStore {
    /// The folder settings and the player's mods sit in, named for the game.
    fn settings(&self, name: &str) -> Option<PathBuf>;
    /// Rebuildable caches: compiled pipelines, downloads. The system may empty it.
    fn caches(&self, name: &str) -> Option<PathBuf>;
    /// The game's save files: `saves` inside its settings folder.
    fn saves(&self, name: &str) -> Option<PathBuf> {
        self.settings(name).map(|dir| dir.join("saves"))
    }
}

/// macOS, iOS and iPadOS: `Library` in the home folder, which for an iOS app or a sandboxed
/// Mac app is its container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppleLibrary {
    pub home: PathBuf,
}

impl SaveStore for AppleLibrary {
    fn settings(&self, name: &str) -> Option<PathBuf> {
        Some(self.home.join(APPLE_APPLICATION_SUPPORT).join(name))
    }
    fn caches(&self, name: &str) -> Option<PathBuf> {
        Some(self.home.join(APPLE_CACHES).join(name))
    }
}

/// Windows: the roaming `%APPDATA%` for what is kept, the local `%LOCALAPPDATA%` for caches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsAppData {
    pub roaming: Option<PathBuf>,
    pub local: Option<PathBuf>,
}

impl SaveStore for WindowsAppData {
    fn settings(&self, name: &str) -> Option<PathBuf> {
        self.roaming.as_ref().map(|dir| dir.join(name))
    }
    fn caches(&self, name: &str) -> Option<PathBuf> {
        self.local.as_ref().map(|dir| dir.join(name))
    }
}

/// Linux and the other Unix systems: the XDG base directories. Saves are data and go under
/// `$XDG_DATA_HOME`, apart from the settings under `$XDG_CONFIG_HOME`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Xdg {
    pub data: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub cache: Option<PathBuf>,
}

impl SaveStore for Xdg {
    fn settings(&self, name: &str) -> Option<PathBuf> {
        self.config.as_ref().map(|dir| dir.join(name))
    }
    fn caches(&self, name: &str) -> Option<PathBuf> {
        self.cache.as_ref().map(|dir| dir.join(name))
    }
    fn saves(&self, name: &str) -> Option<PathBuf> {
        self.data.as_ref().map(|dir| dir.join(name).join("saves"))
    }
}

/// Android: the app's internal storage, `Context.getFilesDir()` and `getCacheDir()`, which the
/// activity hands the runtime. Nothing outside the app can read it, and no permission is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStorage {
    pub files: PathBuf,
    pub cache: PathBuf,
}

impl SaveStore for AppStorage {
    fn settings(&self, name: &str) -> Option<PathBuf> {
        Some(self.files.join(name))
    }
    fn caches(&self, name: &str) -> Option<PathBuf> {
        Some(self.cache.join(name))
    }
}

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

/// The store of the platform this program was built for, read from the environment now.
///
/// Android's is not here: its folders come from the activity, so its runtime makes an
/// [`AppStorage`] and passes it where a store is asked for. Built for Android, this answers
/// the XDG store, whose folders are unset, so nothing is written to a wrong place.
pub fn platform_store() -> Box<dyn SaveStore> {
    if cfg!(target_vendor = "apple") {
        match env_dir("HOME") {
            Some(home) => Box::new(AppleLibrary { home }),
            None => Box::new(Xdg::default()),
        }
    } else if cfg!(windows) {
        Box::new(WindowsAppData {
            roaming: env_dir("APPDATA"),
            local: env_dir("LOCALAPPDATA"),
        })
    } else if cfg!(target_os = "android") {
        Box::new(Xdg::default())
    } else {
        Box::new(Xdg {
            data: env_dir("XDG_DATA_HOME").or_else(|| home(".local/share")),
            config: env_dir("XDG_CONFIG_HOME").or_else(|| home(".config")),
            cache: env_dir("XDG_CACHE_HOME").or_else(|| home(".cache")),
        })
    }
}

/// Where a game keeps its save files: `%APPDATA%\<name>\saves` on Windows,
/// `~/Library/Application Support/<name>/saves` on macOS, iOS and iPadOS, and
/// `$XDG_DATA_HOME/<name>/saves` (or `~/.local/share/<name>/saves`) elsewhere.
pub fn user_save_dir(name: &str) -> Option<PathBuf> {
    platform_store().saves(name)
}

/// Where the engine keeps rebuildable caches (compiled pipelines, downloads):
/// `%LOCALAPPDATA%\<name>` on Windows, `~/Library/Caches/<name>` on Apple's systems, and
/// `$XDG_CACHE_HOME/<name>` (or `~/.cache/<name>`) elsewhere.
pub fn user_cache_dir(name: &str) -> Option<PathBuf> {
    platform_store().caches(name)
}

/// Where a program keeps settings the user chose: `%APPDATA%\<name>` on Windows,
/// `~/Library/Application Support/<name>` on Apple's systems, and `$XDG_CONFIG_HOME/<name>`
/// (or `~/.config/<name>`) elsewhere.
pub fn user_config_dir(name: &str) -> Option<PathBuf> {
    platform_store().settings(name)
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
    fn an_ios_app_keeps_saves_in_its_container_and_caches_where_backups_skip_them() {
        let container = PathBuf::from("/var/mobile/Containers/Data/Application/ABCD");
        let store = AppleLibrary {
            home: container.clone(),
        };
        assert_eq!(
            store.saves("my_game").unwrap(),
            container.join("Library/Application Support/my_game/saves")
        );
        assert_eq!(
            store.caches("my_game").unwrap(),
            container.join("Library/Caches/my_game")
        );
    }

    #[test]
    fn each_store_lays_out_its_platforms_folders() {
        let windows = WindowsAppData {
            roaming: Some(PathBuf::from("C:/Users/p/AppData/Roaming")),
            local: Some(PathBuf::from("C:/Users/p/AppData/Local")),
        };
        assert_eq!(
            windows.saves("g").unwrap(),
            Path::new("C:/Users/p/AppData/Roaming/g/saves")
        );
        assert_eq!(
            windows.caches("g").unwrap(),
            Path::new("C:/Users/p/AppData/Local/g")
        );
        let xdg = Xdg {
            data: Some(PathBuf::from("/h/.local/share")),
            config: Some(PathBuf::from("/h/.config")),
            cache: Some(PathBuf::from("/h/.cache")),
        };
        assert_eq!(
            xdg.saves("g").unwrap(),
            Path::new("/h/.local/share/g/saves")
        );
        assert_eq!(xdg.settings("g").unwrap(), Path::new("/h/.config/g"));
        assert_eq!(xdg.caches("g").unwrap(), Path::new("/h/.cache/g"));
        let android = AppStorage {
            files: PathBuf::from("/data/user/0/com.example.g/files"),
            cache: PathBuf::from("/data/user/0/com.example.g/cache"),
        };
        assert_eq!(
            android.saves("g").unwrap(),
            Path::new("/data/user/0/com.example.g/files/g/saves")
        );
        assert_eq!(
            android.caches("g").unwrap(),
            Path::new("/data/user/0/com.example.g/cache/g")
        );
    }

    #[test]
    fn a_store_with_no_folders_says_so_rather_than_guessing() {
        assert_eq!(Xdg::default().saves("g"), None);
        assert_eq!(WindowsAppData::default().caches("g"), None);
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
