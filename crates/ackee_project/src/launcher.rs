//! `game.toml`: how a packaged game starts. `ackee package` writes it next to the player,
//! and the player reads it when started without arguments.
//!
//! ```toml
//! [game]
//! name = "blaster_rust"
//! modules = ["blaster_rust.dll"]
//! pack = "blaster_rust.ackpak"
//! scene = "level.ron"
//! input = "input.ron"
//!
//! [window]
//! title = "Ackee Blaster"
//! width = 1280
//! height = 720
//! vsync = true
//! ```
//!
//! `modules` and `pack` are relative to the file; `scene` and `input` are names inside the pack.
//!
//! A game with network settings also carries its `[net]` section, and `ackee package --server`
//! writes `server.toml` beside it for the dedicated server: the same `[game]` and `[net]`
//! sections, no `[window]`, and a `[server]` section with the address to listen on.
//!
//! ```toml
//! [server]
//! listen = "0.0.0.0:7777"
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const LAUNCHER_FILE: &str = "game.toml";
/// The dedicated server's launcher file, beside the server executable.
pub const SERVER_LAUNCHER_FILE: &str = "server.toml";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub game: LauncherGame,
    #[serde(default)]
    pub window: LauncherWindow,
    #[serde(default, skip_serializing_if = "LauncherPhysics::is_empty")]
    pub physics: LauncherPhysics,
    /// The project's `[net]` settings; left out when they are the defaults.
    #[serde(default, skip_serializing_if = "is_default_net")]
    pub net: crate::NetSection,
    /// For the dedicated server only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<LauncherServer>,
}

fn is_default_net(net: &crate::NetSection) -> bool {
    *net == crate::NetSection::default()
}

/// How a dedicated server started from `server.toml` listens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LauncherServer {
    /// The local address and port to listen on, such as `0.0.0.0:7777`.
    pub listen: String,
}

/// The project's `[physics]` settings the player needs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherPhysics {
    #[serde(skip_serializing_if = "crate::PhysicsLayersSection::is_empty")]
    pub layers: crate::PhysicsLayersSection,
}

impl LauncherPhysics {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LauncherGame {
    /// Also names the save-game directory.
    pub name: String,
    /// Module libraries, relative to the file.
    #[serde(default)]
    pub modules: Vec<String>,
    /// Names of modules linked into the player executable (`ackee package --static`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
    /// Graph modules, loaded after `modules` and `linked`; directories relative to the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphs: Vec<crate::GraphModuleSection>,
    /// Content pack; without one, `scene` and `input` are files relative to `game.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    pub scene: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherWindow {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
}

impl Default for LauncherWindow {
    fn default() -> Self {
        Self {
            title: String::new(),
            width: 1280,
            height: 720,
            vsync: true,
        }
    }
}

impl LauncherConfig {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.game.modules.is_empty()
            && config.game.linked.is_empty()
            && config.game.graphs.is_empty()
        {
            return Err("`game.modules` lists no gameplay modules".into());
        }
        crate::validate_graph_modules(&config.game.graphs, None)?;
        if config.window.width == 0 || config.window.height == 0 {
            return Err("window width and height must be positive".into());
        }
        config.net.validate()?;
        if let Some(server) = &config.server {
            server
                .listen
                .parse::<std::net::SocketAddr>()
                .map_err(|_| format!("`server.listen` is not an address: `{}`", server.listen))?;
        }
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("invalid `{}`: {e}", path.display()))
    }

    pub fn to_toml(&self) -> String {
        format!(
            "# Written by `ackee package`: how this game starts.\n{}",
            toml::to_string_pretty(self).expect("launcher config serializes")
        )
    }

    /// The window title, defaulting to the game name.
    pub fn title(&self) -> &str {
        if self.window.title.is_empty() {
            &self.game.name
        } else {
            &self.window.title
        }
    }
}

/// Where a player finds its `game.toml`: beside the executable, or, for a player inside a
/// macOS `.app`, in `Contents/Resources` (the executable is in `Contents/MacOS`, and a bundle
/// keeps everything that is not the executable in `Resources`).
///
/// Returns the first of those that exists.
pub fn launcher_beside(executable: &Path) -> Option<PathBuf> {
    let beside = executable.with_file_name(LAUNCHER_FILE);
    if beside.is_file() {
        return Some(beside);
    }
    let bundled = bundle_resources(executable)?.join(LAUNCHER_FILE);
    bundled.is_file().then_some(bundled)
}

/// `Contents/Resources` for an executable at `<app>/Contents/MacOS/<name>`.
pub fn bundle_resources(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    Some(contents.join("Resources"))
}

/// Parses a `--graph name=dir` command-line value.
pub fn parse_graph_argument(text: &str) -> Result<(String, PathBuf), String> {
    let (name, dir) = text
        .split_once('=')
        .filter(|(name, dir)| crate::is_identifier(name) && !dir.is_empty())
        .ok_or_else(|| format!("--graph expects name=directory, got `{text}`"))?;
    Ok((name.to_owned(), PathBuf::from(dir)))
}

/// Where a game keeps its save files: `%APPDATA%\<name>\saves` on Windows,
/// `~/Library/Application Support/<name>/saves` on macOS, and `$XDG_DATA_HOME/<name>/saves`
/// (or `~/.local/share/<name>/saves`) elsewhere.
///
/// The web player has no save directory; it stores saves in IndexedDB instead (ADR 0022).
pub fn user_save_dir(name: &str) -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        // Mac apps keep per-user data here, not under an XDG directory.
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
    }?;
    Some(base.join(name).join("saves"))
}

/// Where the engine keeps rebuildable caches (compiled pipelines): `%LOCALAPPDATA%\<name>` on
/// Windows, `~/Library/Caches/<name>` on macOS, and `$XDG_CACHE_HOME/<name>` (or
/// `~/.cache/<name>`) elsewhere.
pub fn user_cache_dir(name: &str) -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Caches"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
    }?;
    Some(base.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_validates() {
        let config = LauncherConfig {
            game: LauncherGame {
                name: "blaster".into(),
                modules: vec!["blaster.dll".into()],
                linked: Vec::new(),
                graphs: Vec::new(),
                pack: Some("blaster.ackpak".into()),
                scene: "level.ron".into(),
                input: None,
            },
            window: LauncherWindow {
                title: "Ackee \"Blaster\"".into(),
                ..Default::default()
            },
            physics: LauncherPhysics::default(),
            net: crate::NetSection::default(),
            server: None,
        };
        let text = config.to_toml();
        assert!(text.starts_with("# Written by"));
        assert!(
            !text.contains("physics") && !text.contains("[net]") && !text.contains("[server]"),
            "empty sections are left out: {text}"
        );
        assert_eq!(LauncherConfig::parse(&text).unwrap(), config);

        let mut layered = config.clone();
        layered.physics.layers = crate::PhysicsLayersSection {
            names: vec!["ship".into(), "rock".into()],
            ignore: vec![["rock".into(), "rock".into()]],
        };
        let text = layered.to_toml();
        assert!(text.contains("[physics.layers]"), "{text}");
        assert_eq!(LauncherConfig::parse(&text).unwrap(), layered);
        assert_eq!(config.title(), "Ackee \"Blaster\"");

        let mut server = config.clone();
        server.net.tick_rate = 30;
        server.net.snapshot_rate = 15;
        server.server = Some(LauncherServer {
            listen: "0.0.0.0:7777".into(),
        });
        let text = server.to_toml();
        assert!(
            text.contains("[net]") && text.contains("[server]"),
            "{text}"
        );
        assert_eq!(LauncherConfig::parse(&text).unwrap(), server);
        assert!(
            LauncherConfig::parse(&text.replace("0.0.0.0:7777", "somewhere")).is_err(),
            "the listen address must parse"
        );
        assert!(
            LauncherConfig::parse(&text.replace("snapshot_rate = 15", "snapshot_rate = 90"))
                .is_err(),
            "the net settings are validated"
        );

        let minimal = LauncherConfig::parse(
            "[game]\nname = \"g\"\nmodules = [\"g.so\"]\nscene = \"level.ron\"\n",
        )
        .unwrap();
        assert_eq!(minimal.window, LauncherWindow::default());
        assert_eq!(minimal.title(), "g");
        assert!(minimal.game.pack.is_none());

        assert!(
            LauncherConfig::parse("[game]\nname = \"g\"\nmodules = []\nscene = \"a.ron\"\n")
                .is_err()
        );
        assert!(LauncherConfig::parse("[game]\nname = \"g\"\n").is_err());

        let mut graphs = config.clone();
        graphs.game.graphs = vec![crate::GraphModuleSection {
            name: "doors".into(),
            dir: "graphs/doors".into(),
        }];
        let text = graphs.to_toml();
        assert!(text.contains("[[game.graphs]]"), "{text}");
        assert_eq!(LauncherConfig::parse(&text).unwrap(), graphs);
        let graph_only = LauncherConfig::parse(
            "[game]\nname = \"g\"\nscene = \"a.ron\"\n[[game.graphs]]\nname = \"g\"\ndir = \"graphs/g\"\n",
        )
        .unwrap();
        assert_eq!(
            graph_only.game.graphs.len(),
            1,
            "graphs alone are gameplay modules"
        );
        assert!(
            LauncherConfig::parse(&text.replace("name = \"doors\"", "name = \"do-ors\"")).is_err(),
            "graph module names are validated"
        );
    }

    #[test]
    fn graph_arguments() {
        assert_eq!(
            parse_graph_argument("doors=assets/graphs").unwrap(),
            ("doors".to_owned(), PathBuf::from("assets/graphs"))
        );
        assert_eq!(
            parse_graph_argument("d=C:/x=y").unwrap().1,
            PathBuf::from("C:/x=y")
        );
        for bad in ["doors", "doors=", "=dir", "bad-name=dir"] {
            assert!(parse_graph_argument(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bundled_player_finds_its_config_in_resources() {
        let app = Path::new("/Applications/Blaster.app");
        assert_eq!(
            bundle_resources(&app.join("Contents/MacOS/blaster")),
            Some(app.join("Contents/Resources"))
        );
        // Anything that is not a bundle layout has no Resources directory.
        assert_eq!(bundle_resources(Path::new("/games/blaster/blaster")), None);
        assert_eq!(bundle_resources(Path::new("blaster")), None);
    }

    #[test]
    fn save_dirs_are_per_game() {
        if let Some(dir) = user_save_dir("my_game") {
            assert!(dir.ends_with(Path::new("my_game").join("saves")));
            if cfg!(target_os = "macos") {
                assert!(
                    dir.starts_with(
                        PathBuf::from(std::env::var_os("HOME").expect("a Mac has a HOME"))
                            .join("Library/Application Support")
                    ),
                    "{}",
                    dir.display()
                );
            }
        }
    }
}
