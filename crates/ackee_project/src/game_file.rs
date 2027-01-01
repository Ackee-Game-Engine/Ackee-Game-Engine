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
//! dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"   # when the project has one
//!
//! [window]
//! title = "Ackee Blaster"
//! width = 1280
//! height = 720
//! vsync = true
//! hdr = "off"
//! frame_generation = true   # only while on
//! pipelined_rendering = false   # only while off
//! low_latency = "on"        # only where not "off"
//! backend = "dx12"          # only where not "auto"
//! mode = "borderless_fullscreen"   # only where not "windowed"
//! monitor = 1               # only where the project names one
//!
//! [window.splash]          # only where the project has one; the image is a pack name
//! image = "ui/splash.png"
//! background = "#1f2a17"
//! track = "#3b4a2c"
//! fill = "#f2d88b"
//! progress_end = 0.7
//!
//! [render]                 # only where the project says deferred
//! pipeline = "deferred"
//!
//! [window.dynamic_resolution]   # only while on, or off with numbers of its own
//! budget_ms = 16.6
//! min = 0.5
//! max = 1.0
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

pub const GAME_FILE: &str = "game.toml";
/// The dedicated server's game file, beside the server executable.
pub const SERVER_FILE: &str = "server.toml";

/// Where a packaged executable's game file `name` ([`GAME_FILE`] or [`SERVER_FILE`]) is: beside
/// the executable, or, for one inside a macOS app bundle (`<Game>.app/Contents/MacOS/`), in the
/// bundle's `Contents/Resources/`, where `ackee package` puts everything that is not code.
pub fn beside_executable(executable: &Path, name: &str) -> PathBuf {
    if let Some(contents) = bundle_contents(executable) {
        return contents.join("Resources").join(name);
    }
    executable.with_file_name(name)
}

/// The `Contents` folder of the app bundle `executable` is the program of, if it is in one.
fn bundle_contents(executable: &Path) -> Option<&Path> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension().is_some_and(|ext| ext == "app");
    is_bundle.then_some(contents)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameFile {
    pub game: GameFileGame,
    #[serde(default)]
    pub window: GameFileWindow,
    /// The project's `[render]` (ADR 0069); left out while it is the default.
    #[serde(default, skip_serializing_if = "crate::RenderSection::is_default")]
    pub render: crate::RenderSection,
    #[serde(default, skip_serializing_if = "GameFilePhysics::is_empty")]
    pub physics: GameFilePhysics,
    /// The project's `[net]` settings; left out when they are the defaults.
    #[serde(default, skip_serializing_if = "is_default_net")]
    pub net: crate::NetSection,
    /// The project's `[ui]` settings (its fallback fonts); left out when there are none.
    #[serde(default, skip_serializing_if = "crate::UiSection::is_empty")]
    pub ui: crate::UiSection,
    /// The project's `[debug]` settings; left out when they are the defaults.
    #[serde(default, skip_serializing_if = "crate::DebugSection::is_default")]
    pub debug: crate::DebugSection,
    /// For the dedicated server only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<GameFileServer>,
    /// The project's `[platform]` (Phase 44b); left out without a store.
    #[serde(default, skip_serializing_if = "crate::PlatformSection::is_default")]
    pub platform: crate::PlatformSection,
    /// The project's `[cvars]` (Phase 85b); left out without any.
    #[serde(default, skip_serializing_if = "crate::CvarsSection::is_empty")]
    pub cvars: crate::CvarsSection,
    /// The project's `[texture_groups]` (Phase 75c); left out without any.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub texture_groups: crate::texture_groups::TextureGroupsSection,
    /// The project's `[graphics]` switches; left out without any.
    #[serde(
        default,
        skip_serializing_if = "crate::graphics::GraphicsSection::is_empty"
    )]
    pub graphics: crate::graphics::GraphicsSection,
    /// The project's `[rules]` (ADR 0156); left out without any.
    #[serde(default, skip_serializing_if = "crate::RulesSection::is_empty")]
    pub rules: crate::RulesSection,
    /// The project's `[streaming]` (ADR 0166); left out while it is the default.
    #[serde(default, skip_serializing_if = "crate::StreamingSection::is_default")]
    pub streaming: crate::StreamingSection,
}

fn is_default_net(net: &crate::NetSection) -> bool {
    *net == crate::NetSection::default()
}

/// How a dedicated server started from `server.toml` listens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameFileServer {
    /// The local address and port to listen on, such as `0.0.0.0:7777`.
    pub listen: String,
    /// Where its status endpoint listens (Phase 88b), such as `0.0.0.0:7778`; none serves none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The fleet manager it reports to (Phase 88b): `agones`, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet: Option<String>,
}

/// The project's `[physics]` settings the player needs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameFilePhysics {
    #[serde(skip_serializing_if = "crate::PhysicsLayersSection::is_empty")]
    pub layers: crate::PhysicsLayersSection,
}

impl GameFilePhysics {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameFileGame {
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
    /// More packs mounted over `pack`, in order (Phase 44a): chunks `ackee package --chunk`
    /// split off and patches `ackee package --patch` wrote. See [`crate::layers`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<String>,
    pub scene: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// The project's `[project] dlss_project_id`: the id the game gives NVIDIA's driver when it
    /// upscales with DLSS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlss_project_id: Option<String>,
    /// The project's `[crash] dsn`: where crash reports are sent, with the player's consent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_dsn: Option<String>,
    /// The build id `ackee package` stamped into this package (Phase 69d), which crash reports
    /// carry and a Steam build's description names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    /// The project's `[telemetry] endpoint`: where opt-in telemetry is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_endpoint: Option<String>,
    /// The project's `[privacy] prompt` when the game asks for consent itself; left out when
    /// the engine asks, the default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub game_asks_consent: bool,
    /// The project's `[game] save_version`, written into every save slot.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub save_version: u32,
    /// The project's `[game] save_world_edits`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub save_world_edits: bool,
    /// The project's `[audio] stream_over_kb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_over_kb: Option<u32>,
    /// The project's mix: `[[audio.bus]]`, `[[audio.duck]]`, `[audio.snapshots]` and
    /// `[audio.master]` (Phase 40a). `stream_over_kb` stays above, where older players read it.
    #[serde(default, skip_serializing_if = "crate::AudioSection::mix_is_default")]
    pub audio: crate::AudioSection,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameFileWindow {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
    /// Present to an HDR surface where the display offers one (`[window] hdr = "auto"`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hdr: bool,
    /// Whether Escape closes the player; a game with its own pause menu turns this off.
    pub close_on_escape: bool,
    /// Present a generated frame between every two rendered ones (`[window]
    /// frame_generation`); left out of the file while off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub frame_generation: bool,
    /// Hold a GPU frame budget by moving the render scale (`[window] dynamic_resolution`);
    /// left out of the file while off with the default numbers.
    #[serde(
        default,
        skip_serializing_if = "crate::DynamicResolutionSetting::is_default"
    )]
    pub dynamic_resolution: crate::DynamicResolutionSetting,
    /// Draw on a render thread (`[window] pipelined_rendering`, Phase 23); left out of the file
    /// while on, the default.
    #[serde(
        default = "crate::game_file::on",
        skip_serializing_if = "crate::game_file::is_on"
    )]
    pub pipelined_rendering: bool,
    /// The GPU driver's low latency mode (`[window] low_latency`: NVIDIA Reflex); left out of
    /// the file while `off`.
    #[serde(default, skip_serializing_if = "crate::LowLatencySetting::is_off")]
    pub low_latency: crate::LowLatencySetting,
    /// The GPU backend the window renders with (`[window] backend`, Phase 28c); left out of the
    /// file while `auto`.
    #[serde(default, skip_serializing_if = "crate::GraphicsBackend::is_auto")]
    pub backend: crate::GraphicsBackend,
    /// How the window covers the screen (`[window] mode`, ABI 1.20); left out of the file while
    /// `windowed`.
    #[serde(default, skip_serializing_if = "crate::WindowModeSetting::is_windowed")]
    pub mode: crate::WindowModeSetting,
    /// The monitor the window opens on (`[window] monitor`); left out of the file where the
    /// project names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<u32>,
    /// What the window shows while the renderer builds (`[window.splash]`), its image a name
    /// inside the pack; left out of the file where the project has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<crate::SplashSection>,
}

impl Default for GameFileWindow {
    fn default() -> Self {
        Self {
            title: String::new(),
            width: 1280,
            height: 720,
            vsync: true,
            hdr: false,
            close_on_escape: true,
            frame_generation: false,
            dynamic_resolution: crate::DynamicResolutionSetting::default(),
            pipelined_rendering: true,
            low_latency: crate::LowLatencySetting::Off,
            backend: crate::GraphicsBackend::Auto,
            mode: crate::WindowModeSetting::Windowed,
            monitor: None,
            splash: None,
        }
    }
}

/// What `[window] pipelined_rendering` is where a file leaves it out.
fn on() -> bool {
    true
}

fn is_on(value: &bool) -> bool {
    *value
}

impl GameFile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if config.game.modules.is_empty()
            && config.game.linked.is_empty()
            && config.game.graphs.is_empty()
        {
            return Err("`game.modules` lists no gameplay modules".into());
        }
        crate::validate_graph_modules(&config.game.graphs, None)?;
        if let Some(id) = &config.game.dlss_project_id
            && !crate::is_dlss_project_id(id)
        {
            return Err(format!(
                "`game.dlss_project_id` is `{id}`, which is not 8-4-4-4-12 hexadecimal digits"
            ));
        }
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
            toml::to_string_pretty(self).expect("game file serializes")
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

/// Parses a `--graph name=dir` command-line value.
pub fn parse_graph_argument(text: &str) -> Result<(String, PathBuf), String> {
    let (name, dir) = text
        .split_once('=')
        .filter(|(name, dir)| crate::is_identifier(name) && !dir.is_empty())
        .ok_or_else(|| format!("--graph expects name=directory, got `{text}`"))?;
    Ok((name.to_owned(), PathBuf::from(dir)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_validates() {
        let config = GameFile {
            game: GameFileGame {
                name: "blaster".into(),
                modules: vec!["blaster.dll".into()],
                linked: Vec::new(),
                graphs: Vec::new(),
                pack: Some("blaster.ackpak".into()),
                packs: Vec::new(),
                scene: "level.ron".into(),
                input: None,
                dlss_project_id: None,
                crash_dsn: None,
                build_id: Some("blaster-20261026T120000".into()),
                telemetry_endpoint: None,
                game_asks_consent: false,
                save_version: 3,
                save_world_edits: true,
                stream_over_kb: Some(512),
                audio: Default::default(),
            },
            window: GameFileWindow {
                title: "Ackee \"Blaster\"".into(),
                ..Default::default()
            },
            physics: GameFilePhysics::default(),
            net: crate::NetSection::default(),
            ui: crate::UiSection::default(),
            debug: crate::DebugSection::default(),
            render: crate::RenderSection::default(),
            server: None,
            platform: Default::default(),
            cvars: Default::default(),
            texture_groups: Default::default(),
            graphics: Default::default(),
            rules: Default::default(),
            streaming: crate::StreamingSection { look_ahead: 2.5 },
        };
        let text = config.to_toml();
        assert!(text.starts_with("# Written by"));
        assert!(
            !text.contains("physics")
                && !text.contains("[net]")
                && !text.contains("[server]")
                && !text.contains("[ui]")
                && !text.contains("[debug]"),
            "empty sections are left out: {text}"
        );
        assert_eq!(GameFile::parse(&text).unwrap(), config);
        assert!(!text.contains("[cvars]"), "no cvars, no section");

        // The project's console variables and profiles travel with the game (Phase 85b).
        let mut tuned = config.clone();
        tuned.cvars = crate::Manifest::parse(
            "[project]
name = \"blaster\"
language = \"rust\"
[cvars]
profile = \"low\"
r.ray_tracing = \"off\"
             [cvars.profiles.low]
\"a.max_voices\" = 32
",
        )
        .unwrap()
        .cvars;
        let text = tuned.to_toml();
        let back = GameFile::parse(&text).unwrap();
        assert_eq!(back, tuned, "{text}");
        assert_eq!(
            back.cvars.assignments(None).unwrap(),
            [
                ("a.max_voices".to_owned(), "32".to_owned()),
                ("r.ray_tracing".to_owned(), "off".to_owned())
            ]
        );

        // A packaged game with its debug lines switched off and fallback fonts says so.
        let mut shipped = config.clone();
        shipped.debug.lines = false;
        shipped.ui.fonts = vec!["fonts/NotoSansJP.otf".into()];
        let text = shipped.to_toml();
        assert!(
            text.contains("[debug]") && text.contains("lines = false"),
            "{text}"
        );
        assert!(text.contains("[ui]"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), shipped);

        let mut layered = config.clone();
        layered.physics.layers = crate::PhysicsLayersSection {
            names: vec!["ship".into(), "rock".into()],
            ignore: vec![["rock".into(), "rock".into()]],
        };
        let text = layered.to_toml();
        assert!(text.contains("[physics.layers]"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), layered);
        assert_eq!(config.title(), "Ackee \"Blaster\"");
        assert!(!config.to_toml().contains("dlss_project_id"));

        let mut named = config.clone();
        named.game.dlss_project_id = Some("a0f57b54-1daf-4934-90ae-c4035c19df04".into());
        let text = named.to_toml();
        assert!(text.contains("dlss_project_id"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), named);
        assert!(
            GameFile::parse(&text.replace("c19df04", "c19df0")).is_err(),
            "the project id is checked"
        );

        let mut server = config.clone();
        server.net.tick_rate = 30;
        server.net.snapshot_rate = 15;
        server.server = Some(GameFileServer {
            listen: "0.0.0.0:7777".into(),
            status: Some("0.0.0.0:7778".into()),
            fleet: None,
        });
        let text = server.to_toml();
        assert!(
            text.contains("[net]") && text.contains("[server]"),
            "{text}"
        );
        assert_eq!(GameFile::parse(&text).unwrap(), server);
        assert!(
            GameFile::parse(&text.replace("0.0.0.0:7777", "somewhere")).is_err(),
            "the listen address must parse"
        );
        assert!(
            GameFile::parse(&text.replace("snapshot_rate = 15", "snapshot_rate = 90")).is_err(),
            "the net settings are validated"
        );

        let minimal =
            GameFile::parse("[game]\nname = \"g\"\nmodules = [\"g.so\"]\nscene = \"level.ron\"\n")
                .unwrap();
        assert_eq!(minimal.window, GameFileWindow::default());
        assert_eq!(minimal.title(), "g");
        assert!(minimal.game.pack.is_none());

        assert!(
            GameFile::parse("[game]\nname = \"g\"\nmodules = []\nscene = \"a.ron\"\n").is_err()
        );
        assert!(GameFile::parse("[game]\nname = \"g\"\n").is_err());

        // Frame generation is left out while off, and read back where on.
        assert!(!config.to_toml().contains("frame_generation"));
        let mut generating = config.clone();
        generating.window.frame_generation = true;
        let text = generating.to_toml();
        assert!(text.contains("frame_generation = true"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), generating);

        // The window mode and its monitor are left out while windowed on no monitor in
        // particular, and read back where set (ABI 1.20).
        assert!(!config.to_toml().contains("mode") && !config.to_toml().contains("monitor"));
        let mut fullscreen = config.clone();
        fullscreen.window.mode = crate::WindowModeSetting::BorderlessFullscreen;
        fullscreen.window.monitor = Some(1);
        let text = fullscreen.to_toml();
        assert!(text.contains("mode = \"borderless_fullscreen\""), "{text}");
        assert!(text.contains("monitor = 1"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), fullscreen);

        // The startup splash is left out without one, and read back with its image's pack name.
        assert!(!config.to_toml().contains("splash"));
        let mut splashed = config.clone();
        splashed.window.splash = Some(crate::SplashSection {
            image: Some("ui/splash.png".into()),
            background: crate::SplashColor([0x1f, 0x2a, 0x17]),
            progress_end: 0.6,
            text: Some("Preparing shaders...".into()),
            font: Some("fonts/Title.ttf".into()),
            ..crate::SplashSection::default()
        });
        let text = splashed.to_toml();
        assert!(text.contains("[window.splash]"), "{text}");
        assert!(text.contains("background = \"#1f2a17\""), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), splashed);

        // The render thread is left out while on, the default, and read back where off.
        assert!(config.window.pipelined_rendering);
        assert!(!config.to_toml().contains("pipelined_rendering"));
        let mut synchronous = config.clone();
        synchronous.window.pipelined_rendering = false;
        let text = synchronous.to_toml();
        assert!(text.contains("pipelined_rendering = false"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), synchronous);

        // Dynamic resolution likewise, with its numbers written as they were given.
        assert!(!config.to_toml().contains("dynamic_resolution"));
        let mut dynamic = config.clone();
        dynamic.window.dynamic_resolution = crate::DynamicResolutionSetting {
            enabled: true,
            budget_ms: 8.3,
            min: 0.6,
            max: 0.9,
        };
        let text = dynamic.to_toml();
        assert!(text.contains("budget_ms = 8.3"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), dynamic);

        let mut graphs = config.clone();
        graphs.game.graphs = vec![crate::GraphModuleSection {
            name: "doors".into(),
            dir: "graphs/doors".into(),
        }];
        let text = graphs.to_toml();
        assert!(text.contains("[[game.graphs]]"), "{text}");
        assert_eq!(GameFile::parse(&text).unwrap(), graphs);
        let graph_only = GameFile::parse(
            "[game]\nname = \"g\"\nscene = \"a.ron\"\n[[game.graphs]]\nname = \"g\"\ndir = \"graphs/g\"\n",
        )
        .unwrap();
        assert_eq!(
            graph_only.game.graphs.len(),
            1,
            "graphs alone are gameplay modules"
        );
        assert!(
            GameFile::parse(&text.replace("name = \"doors\"", "name = \"do-ors\"")).is_err(),
            "graph module names are validated"
        );
    }

    /// Phase 93a renamed this module from `launcher` (and `LauncherConfig` to [`GameFile`]) so
    /// that "launcher" could mean the Ackee Launcher. `game.toml` did not change by a byte:
    /// this is the text the module wrote before the rename for a game that uses every section,
    /// and what it must go on writing.
    #[test]
    fn the_file_is_written_as_it_was_before_the_rename() {
        const BEFORE: &str = r#"# Written by `ackee package`: how this game starts.
[game]
name = "blaster"
modules = ["blaster.dll"]
linked = ["extras"]
pack = "blaster.ackpak"
packs = [
    "chunk1.ackpak",
    "patch1.ackpak",
]
scene = "level.ron"
input = "input.ron"
dlss_project_id = "a0f57b54-1daf-4934-90ae-c4035c19df04"
crash_dsn = "https://key@example.invalid/1"
build_id = "blaster-20261026T120000"
telemetry_endpoint = "https://example.invalid/t"
game_asks_consent = true
save_version = 3
save_world_edits = true
stream_over_kb = 512

[[game.graphs]]
name = "doors"
dir = "graphs/doors"

[window]
title = 'Ackee "Blaster"'
width = 1920
height = 1080
vsync = false
hdr = true
close_on_escape = false
frame_generation = true
pipelined_rendering = false
low_latency = "boost"
backend = "dx12"
mode = "borderless_fullscreen"
monitor = 1

[window.dynamic_resolution]
budget_ms = 8.3
min = 0.6
max = 0.9

[render]
pipeline = "deferred"

[physics.layers]
names = [
    "ship",
    "rock",
]
ignore = [[
    "rock",
    "rock",
]]

[net]
tick_rate = 30
snapshot_rate = 15
port = 7777
max_clients = 16
rejoin_grace = 30
voice_chat = false
host_migration = false

[ui]
fonts = ["fonts/NotoSansJP.otf"]

[debug]
lines = false
overlay_key = "F10"
profile_stream = false
console_key = "Backquote"
development = false

[server]
listen = "0.0.0.0:7777"
status = "0.0.0.0:7778"

[cvars]
profile = "low"
"r.ray_tracing" = "off"

[cvars.profiles.low]
"a.max_voices" = 32
"#;
        let game = GameFile::parse(BEFORE).unwrap();
        assert_eq!(game.to_toml(), BEFORE);
        assert_eq!(GAME_FILE, "game.toml");
        assert_eq!(SERVER_FILE, "server.toml");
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
    fn game_files_are_found_beside_the_executable_or_in_the_bundle() {
        assert_eq!(
            beside_executable(Path::new("/games/demo/demo"), GAME_FILE),
            Path::new("/games/demo/game.toml")
        );
        assert_eq!(
            beside_executable(
                Path::new("/Applications/Demo.app/Contents/MacOS/demo"),
                GAME_FILE
            ),
            Path::new("/Applications/Demo.app/Contents/Resources/game.toml")
        );
        // A folder called MacOS that is not in a bundle is just a folder.
        assert_eq!(
            beside_executable(Path::new("/x/Contents/MacOS/demo"), SERVER_FILE),
            Path::new("/x/Contents/MacOS/server.toml")
        );
    }
}
