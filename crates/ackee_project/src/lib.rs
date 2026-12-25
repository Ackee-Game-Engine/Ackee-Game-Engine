//! `ackee.toml` project files, shared by the `ackee` command-line tool and the editor.
//!
//! ```toml
//! [project]
//! name = "demo_rust"
//! language = "rust"
//! # The id this game gives NVIDIA's driver for DLSS; `ackee new` writes a fresh one.
//! dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"
//!
//! [game]
//! scene = "../demo_assets/level.ron"
//! input = "../demo_assets/input.ron"
//!
//! [window]
//! title = "Ackee Demo"
//! width = 1280
//! height = 720
//! vsync = true
//! hdr = "off"       # or "auto", to present to an HDR display
//! frame_generation = false   # true presents a generated frame between rendered ones; or "2x"
//!                            # to "6x", or "dynamic", with DLSS on a card that can
//! pipelined_rendering = true # draw on a render thread (the windowed player only)
//! low_latency = "off"  # or "on" or "boost": NVIDIA Reflex where the GPU has it
//! backend = "auto"  # or "vulkan" or "dx12": the GPU backend the window renders with
//! mode = "windowed" # or "borderless_window", "borderless_fullscreen" or "fullscreen"
//! monitor = 1       # the monitor it opens on, from 0; leave it out for the platform's choice
//! # Hold a GPU frame budget by moving the render scale (the windowed player only); `true`
//! # takes the defaults shown, and `false` or leaving it out keeps the scale fixed.
//! dynamic_resolution = { budget_ms = 16.6, min = 0.5, max = 1.0 }
//!
//! [render]
//! pipeline = "forward"   # or "deferred" (ADR 0069): the Full tier's deferred opaque path
//!
//! # Graph modules, loaded after the project's module in this order.
//! [[graphs]]
//! name = "doors"
//! dir = "../demo_assets/graphs"
//! ```

pub mod game_file;
pub mod graphics;
pub mod layers;
pub mod parity;
pub mod samples;
pub mod splash;
pub mod starter;
pub mod texture_groups;
pub mod user_dirs;

pub use splash::{SplashColor, SplashSection};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Cpp,
    Rust,
    /// Gameplay in graphs alone: no module library, just `[[graphs]]`.
    Graph,
}

impl Language {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cpp => "C++",
            Self::Rust => "Rust",
            Self::Graph => "Graph",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    pub project: ProjectSection,
    #[serde(default)]
    pub demo: DemoSection,
    /// A scene-based game: `ackee run` loads this scene instead of the demo cube.
    pub game: Option<GameSection>,
    #[serde(default)]
    pub window: WindowSection,
    /// `[render]`: which pipeline draws the opaque scene (Phase 72, ADR 0069).
    #[serde(default)]
    pub render: RenderSection,
    #[serde(default)]
    pub engine: EngineSection,
    #[serde(default)]
    pub physics: PhysicsSection,
    #[serde(default)]
    pub net: NetSection,
    #[serde(default)]
    pub cook: CookSection,
    /// `[tools]`: where heavy tool tasks run (Phase 57).
    #[serde(default)]
    pub tools: ToolsSection,
    #[serde(default)]
    pub mcp: McpSection,
    #[serde(default)]
    pub crash: CrashSection,
    #[serde(default)]
    pub telemetry: TelemetrySection,
    #[serde(default)]
    pub privacy: PrivacySection,
    /// `[ui]`: the in-game UI's fallback fonts (Phase 31b).
    #[serde(default)]
    pub ui: UiSection,
    /// `[debug]`: gameplay's debug lines and the player's performance overlay (Phase 31).
    #[serde(default)]
    pub debug: DebugSection,
    /// `[audio]`: which sounds stream (Phase 39b).
    #[serde(default)]
    pub audio: AudioSection,
    /// `[[graphs]]`: directories of graph assets loaded as modules after the project's
    /// module, in order.
    #[serde(default)]
    pub graphs: Vec<GraphModuleSection>,
    /// `[package]`: how `ackee package --chunk` splits the content (Phase 44a).
    #[serde(default)]
    pub package: PackageSection,
    /// `[platform]`: the stores the game is on (Phase 44b).
    #[serde(default)]
    pub platform: PlatformSection,
    /// `[macos]`: the application bundle `ackee package --target macos` makes (Phase 100A3).
    #[serde(default)]
    pub macos: MacosSection,
    /// `[ios]`: the iPhone and iPad app `ackee package --target ios` makes (Phase 100A5).
    #[serde(default)]
    pub ios: IosSection,
    /// `[permissions]`: why the game asks for each runtime permission (Phase 100A19).
    #[serde(default)]
    pub permissions: PermissionsSection,
    /// `[steam]`: SteamPipe's build scripts (Phase 69d).
    #[serde(default)]
    pub steam: SteamSection,
    /// `[editor]`: the editor extensions the project loads (Phase 47e).
    #[serde(default)]
    pub editor: EditorSection,
    /// `[assets]`: the asset database's validation rules (Phase 73e).
    #[serde(default)]
    pub assets: AssetsSection,
    /// `[cvars]`: console variables and their profiles (Phase 85b).
    #[serde(default)]
    pub cvars: CvarsSection,
    /// `[source_control]`: what the editor shows status from and checks files out through
    /// (Phase 84b).
    #[serde(default)]
    pub source_control: SourceControlSection,
    /// `[texture_groups]`: groups of textures with sizes, biases and streaming priorities per
    /// graphics preset (Phase 75c).
    #[serde(default)]
    pub texture_groups: texture_groups::TextureGroupsSection,
    /// `[graphics]`: the graphics switches the project lays over every scene.
    #[serde(default)]
    pub graphics: graphics::GraphicsSection,
}

/// `[source_control]` in `ackee.toml` (Phase 84b).
///
/// The editor finds Git or Perforce by itself (`provider = "auto"`) and only reads status
/// from it. Locking or opening a file for edit before the editor writes it is a team's
/// choice, so `checkout_on_edit` is off unless the project turns it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceControlSection {
    /// `auto`, `git`, `perforce` or `none`.
    pub provider: String,
    /// Lock a Git LFS `lockable` file, or `p4 edit` a Perforce one, before the editor writes it.
    pub checkout_on_edit: bool,
    /// The `git` program, when it is not the one on the path.
    pub git: String,
    /// The `p4` program, when it is not the one on the path.
    pub p4: String,
}

impl Default for SourceControlSection {
    fn default() -> Self {
        Self {
            provider: "auto".into(),
            checkout_on_edit: false,
            git: "git".into(),
            p4: "p4".into(),
        }
    }
}

/// `[assets]` in `ackee.toml` (Phase 73e): the rules the asset database checks every asset
/// against, in the cook and when the editor saves or sees a file change.
///
/// ```toml
/// [assets]
/// validation_errors = false   # true fails the cook on a broken rule instead of warning
/// texture_max_size = 8192     # the largest side of any texture, in texels; 0 for no limit
/// lod_triangles = 100000      # a model with more triangles and no levels of detail is
///                             # reported; 0 never
/// require_licence = true      # an asset from outside the project (a Library download)
///                             # must say its licence
///
/// [assets.texture_groups]     # largest sizes by folder, the longest folder deciding; the
/// "ui" = 2048                 # runtime groups are `[texture_groups]` (Phase 75c)
///
/// [assets.naming]
/// lowercase = true
/// no_spaces = true
///
/// [assets.naming.patterns]    # file-name patterns by asset type; `*` matches anything
/// texture = "t_*"
/// material = "m_*"
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AssetsSection {
    pub validation_errors: bool,
    pub texture_max_size: u32,
    pub texture_groups: std::collections::BTreeMap<String, u32>,
    pub lod_triangles: u64,
    pub require_licence: bool,
    pub naming: NamingSection,
}

impl Default for AssetsSection {
    fn default() -> Self {
        Self {
            validation_errors: false,
            texture_max_size: 8192,
            texture_groups: Default::default(),
            lod_triangles: 100_000,
            require_licence: true,
            naming: NamingSection::default(),
        }
    }
}

/// `[assets.naming]`: how asset files are named.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NamingSection {
    /// File names in lower case.
    pub lowercase: bool,
    /// File names without spaces.
    pub no_spaces: bool,
    /// A pattern per asset type (`texture`, `material`, `model`, `scene`, `prefab`, `sound`,
    /// ...: the content browser's type in lower case, spaces as underscores), matched against
    /// the file's name; `*` matches anything.
    pub patterns: std::collections::BTreeMap<String, String>,
}

/// `[editor]` in `ackee.toml` (Phase 47e): editor-only libraries, never packaged.
///
/// ```toml
/// [editor]
/// extensions = ["tools/target/debug/level_tools"]
/// ```
///
/// Each is a library relative to the project, named without the platform's prefix and
/// suffix (`lib…so`, `….dll`), which the editor adds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorSection {
    pub extensions: Vec<String>,
}

impl EditorSection {
    /// The extensions' library files on this platform, under the project directory.
    pub fn extension_paths(&self, project: &Path) -> Vec<PathBuf> {
        self.extensions
            .iter()
            .map(|entry| {
                let path = project.join(entry);
                let stem = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                path.with_file_name(format!(
                    "{}{stem}{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ))
            })
            .collect()
    }
}

/// `[platform]` in `ackee.toml` and `game.toml` (Phase 44b): which store's services the game
/// uses. Without a store, the game runs on the null backend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlatformSection {
    /// The game's Steam app id: with one, the game uses Steam where `ackee_steam` and Steam
    /// are there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<u32>,
    /// `[platform.icloud]`: with one, the player's settings are kept in iCloud on iOS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icloud: Option<IcloudSection>,
}

/// `[platform.icloud]`: the player's settings in iCloud, and how those two devices both changed
/// are merged: the later is kept, but for these. `*` in a name stands for any one part of it
/// between dots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IcloudSection {
    /// The greater value is kept.
    pub most: Vec<String>,
    /// The lesser value is kept.
    pub least: Vec<String>,
    /// Both values' bits are kept.
    pub bits: Vec<String>,
    /// Names starting with one of these come from one device, all together.
    pub together: Vec<String>,
    /// Names starting with one of these stay on the device.
    pub local: Vec<String>,
}

impl PlatformSection {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// `[macos]` in `ackee.toml`: what a macOS application bundle says about the game (Phase
/// 100A3).
///
/// ```toml
/// [macos]
/// bundle_id = "com.studio.blaster"
/// version = "1.2.0"
/// build = "42"
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MacosSection {
    /// `CFBundleIdentifier`, in reverse-DNS form. Without one the bundle gets
    /// `com.example.<name>`, which runs but which no store or notarization accepts.
    pub bundle_id: Option<String>,
    /// `CFBundleShortVersionString`, the version players see: "1.0" when unset.
    pub version: Option<String>,
    /// `CFBundleVersion`, the build number: "1" when unset.
    pub build: Option<String>,
    /// `LSApplicationCategoryType`: "public.app-category.games" when unset; a game can name a
    /// subcategory (`public.app-category.action-games`).
    pub category: Option<String>,
}

/// `[ios]` in `ackee.toml`: what the iPhone and iPad app says about the game (Phase 100A5).
///
/// ```toml
/// [ios]
/// bundle_id = "com.studio.blaster"
/// version = "1.2.0"
/// build = "42"
/// orientation = "landscape"
/// team = "ABCDE12345"
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IosSection {
    /// `CFBundleIdentifier`; `com.example.<name>` when unset, which installs on a device of
    /// the developer's own but which App Store Connect refuses.
    pub bundle_id: Option<String>,
    /// `CFBundleShortVersionString`: "1.0" when unset.
    pub version: Option<String>,
    /// `CFBundleVersion`: "1" when unset.
    pub build: Option<String>,
    /// The oldest iOS and iPadOS the app installs on: [`IOS_MINIMUM`] when unset, and never
    /// lower.
    pub deployment_target: Option<String>,
    /// Which ways up the game may be held.
    pub orientation: IosOrientation,
    /// The Apple developer team that signs the app (`DEVELOPMENT_TEAM`). Without one, Xcode
    /// asks for a team when the project is first built for a device.
    pub team: Option<String>,
    /// Whether the game sells in-app purchases (Phase 100A25): the app is built with the App
    /// Store's shim.
    pub purchases: bool,
    /// Parallel compile jobs on a remote Mac (100A6); chosen from its memory when unset.
    pub remote_jobs: Option<u32>,
}

/// `[ios] orientation`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IosOrientation {
    /// Any way up the device turns to (an iPhone does not turn upside down).
    #[default]
    Any,
    Portrait,
    Landscape,
}

/// `[permissions]` in `ackee.toml`: the reason shown to the player for each runtime permission
/// the game asks for (Phase 100A19). iOS ends an app that asks for a permission without one.
///
/// ```toml
/// [permissions]
/// microphone = "Voice chat with your team"
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionsSection {
    pub microphone: Option<String>,
    pub camera: Option<String>,
    pub notifications: Option<String>,
}

impl PermissionsSection {
    /// Each permission given a reason, by its name, in a fixed order.
    pub fn reasons(&self) -> Vec<(&'static str, &str)> {
        [
            ("microphone", &self.microphone),
            ("camera", &self.camera),
            ("notifications", &self.notifications),
        ]
        .into_iter()
        .filter_map(|(name, reason)| Some((name, reason.as_deref()?)))
        .collect()
    }
}

/// `[package]` in `ackee.toml` (Phase 44a).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackageSection {
    /// `[[package.chunk]]`: packs `ackee package --chunk` splits off the base, in order. A
    /// file goes to the first chunk with a pattern that matches it, and stays in the base
    /// when none does.
    pub chunk: Vec<ChunkRule>,
    /// `icon = "art/game.ico"`: the `.ico` `ackee package` writes into the Windows executable,
    /// relative to `ackee.toml`.
    pub icon: Option<String>,
    /// `app_icon = "art/icon.png"`: one square PNG of 1024 pixels or more, from which the app
    /// icons of every size are made: the macOS `.icns` and the iOS and iPadOS icon set (Phase
    /// 100A26). A macOS package uses it ahead of `icon`.
    pub app_icon: Option<String>,
}

/// One chunk of a packaged game's content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkRule {
    /// The chunk's pack is `<project>_<name>.ackpak`.
    pub name: String,
    /// Pack paths it takes: `*` matches within one directory name, `**` across directories
    /// (`music/**`, `textures/*.ktx2`).
    pub files: Vec<String>,
}

/// A directory of `*.graph.ron` files loaded as a module (`[[graphs]]` in `ackee.toml`,
/// `[[game.graphs]]` in `game.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphModuleSection {
    /// Module name; graph component types are addressed as `name.File`.
    pub name: String,
    /// The directory, relative to the file that names it.
    pub dir: String,
}

/// Checks graph module names: identifiers, unique, and not `project` (the name of the
/// project's module library, when it has one).
pub fn validate_graph_modules(
    graphs: &[GraphModuleSection],
    project: Option<&str>,
) -> Result<(), String> {
    for (index, graph) in graphs.iter().enumerate() {
        if !is_identifier(&graph.name) {
            return Err(format!(
                "graph module name `{}` may only use letters, digits and `_`",
                graph.name
            ));
        }
        if project == Some(graph.name.as_str()) {
            return Err(format!(
                "graph module `{}` has the project's name; module names must differ",
                graph.name
            ));
        }
        if graphs[..index].iter().any(|other| other.name == graph.name) {
            return Err(format!("graph module `{}` is listed twice", graph.name));
        }
        if graph.dir.is_empty() {
            return Err(format!("graph module `{}` has no `dir`", graph.name));
        }
    }
    Ok(())
}

/// How `ackee cook` and `ackee package` store assets.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct CookSection {
    /// Block-compress material textures (BC7 for color and data maps, BC5 for normal maps).
    /// Off keeps them uncompressed, so packaged games render exactly like the loose files.
    pub compress_textures: bool,
    /// Snap character meshes -- the ones with morph targets or more than four influences --
    /// onto the sixteen-bit grids the cooked format stores. On by default: it is most of what
    /// makes a character small, and it leaves every other mesh bit for bit as it was.
    pub quantize_meshes: bool,
    /// Drop the animation keys a clip can be rebuilt from within a tolerance nobody can see.
    ///
    /// **Off** by default, unlike the other two, because `ackee parity` compares a packaged
    /// run against a loose-file run byte for byte: a clip with fewer keys samples to a
    /// slightly different pose, which would fail that comparison for every sample that ships.
    /// A project with an hour of animation and a size budget turns it on knowingly.
    pub compress_animations: bool,
    /// Split material textures for streaming (Phase 28i, ADR 0068): the levels above 128
    /// texels a side become side entries a renderer with a texture budget
    /// (`texture_budget_mb`) reads as its frames ask for them. On by default; a renderer
    /// without a budget reads every level as the texture loads and draws what it always drew.
    pub stream_textures: bool,
    /// The smallest texture that streams, on its larger side (256 by default; a texture of
    /// 128 or under is all tail).
    pub stream_min_size: u32,
    /// Keep what each asset cooked to in a derived-data cache keyed by everything the cook
    /// read for it, and cook only what changed (Phase 73d). On by default.
    pub incremental: bool,
    /// A cache directory shared with other machines -- a network drive -- read when the
    /// project's own cache misses and written after a cook. Relative to the project.
    pub shared_cache: Option<String>,
    /// Give every material texture whose settings say `compression: Auto` (or that has none)
    /// the smallest format that holds it (Phase 75a): BC4 for a map read from red alone, BC1
    /// for an opaque colour or data map that BC1 holds within 35 dB, and BC7 or BC5 for the
    /// rest. Off by default, so a project's cooked textures stay what they were until it asks.
    pub small_textures: bool,
}

impl Default for CookSection {
    fn default() -> Self {
        Self {
            compress_textures: true,
            quantize_meshes: true,
            compress_animations: false,
            stream_textures: true,
            stream_min_size: 256,
            incremental: true,
            shared_cache: None,
            small_textures: false,
        }
    }
}

/// `[tools]`: where the heavy tool tasks run (Phase 57).
///
/// ```toml
/// [tools]
/// device = "auto"  # "gpu" or "cpu"
/// ```
///
/// `auto` takes the GPU for a task whose GPU path gives the CPU's bytes (mip chains) and the
/// CPU for the rest, so a default cook is the same on every machine; `gpu` takes it for every
/// task with a GPU path, held to the CPU within that task's stated tolerance; `cpu` never.
/// `--gpu` and `--cpu` on a command override it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ToolsSection {
    pub device: ToolDeviceSetting,
    /// Run the GPU paths and the CPU's both and fail where they differ past a task's
    /// tolerance (`--verify`); what is written is the CPU's.
    pub verify: bool,
}

/// `[tools] device`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolDeviceSetting {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

/// `[engine]`: engine-wide settings that are not about one subsystem.
///
/// ```toml
/// [engine]
/// threads = 8  # worker threads; omitted, the engine uses available parallelism minus one
/// ```
///
/// `ACKEE_THREADS` overrides this, and `threads = 1` runs the engine single-threaded (no
/// pool at all), which is what the parity and determinism tests compare against.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
}

/// Simulation settings.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PhysicsSection {
    /// Cross-platform deterministic physics. The player must be built with the
    /// `deterministic` feature; `ackee run` and `ackee package` check it.
    pub deterministic: bool,
    pub layers: PhysicsLayersSection,
}

/// `[physics.layers]`: the project's collision layers.
///
/// ```toml
/// [physics.layers]
/// names = ["player", "enemy", "pickup", "debris"]
/// ignore = [["player", "pickup"], ["debris", "debris"]]
/// ```
///
/// Layer `default` always exists (listed first unless `names` puts it elsewhere; it is still
/// layer 0). Every pair of layers collides except the pairs in `ignore`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsLayersSection {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<[String; 2]>,
}

impl PhysicsLayersSection {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.ignore.is_empty()
    }
}

/// `[net]`: how the game runs when networked (Phase 9).
///
/// ```toml
/// [net]
/// tick_rate = 60      # server simulation ticks per second (the fixed step)
/// snapshot_rate = 30  # snapshots per second sent to each client, at most tick_rate
/// port = 7777         # the server's UDP port
/// max_clients = 16
/// rejoin_grace = 30   # seconds a dropped client's seat is kept for it to rejoin
/// voice_chat = false  # open players' microphones for voice chat
/// host_migration = false  # a listen server's clients carry on when its host leaves
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetSection {
    pub tick_rate: u32,
    pub snapshot_rate: u32,
    pub port: u16,
    pub max_clients: u32,
    /// Seconds a server keeps a dropped client's seat for it to rejoin (Phase 61a); 0 lets it
    /// go at once.
    pub rejoin_grace: u32,
    /// Whether players' microphones are opened for voice chat (Phase 61c).
    pub voice_chat: bool,
    /// Whether a listen server's clients carry the game on when its host leaves, the one with
    /// the lowest id taking over (Phase 61b).
    pub host_migration: bool,
}

impl Default for NetSection {
    fn default() -> Self {
        Self {
            tick_rate: 60,
            snapshot_rate: 30,
            port: 7777,
            max_clients: 16,
            rejoin_grace: 30,
            voice_chat: false,
            host_migration: false,
        }
    }
}

impl NetSection {
    /// The highest tick rate a project may ask for.
    pub const MAX_TICK_RATE: u32 = 240;
    /// The most clients a server may be set to accept.
    pub const MAX_CLIENTS: u32 = 1024;

    /// Checks the rates and limits, naming the first problem.
    pub fn validate(&self) -> Result<(), String> {
        if self.tick_rate == 0 || self.tick_rate > Self::MAX_TICK_RATE {
            return Err(format!(
                "[net] tick_rate must be between 1 and {}",
                Self::MAX_TICK_RATE
            ));
        }
        if self.snapshot_rate == 0 || self.snapshot_rate > self.tick_rate {
            return Err("[net] snapshot_rate must be between 1 and tick_rate".into());
        }
        if self.max_clients == 0 || self.max_clients > Self::MAX_CLIENTS {
            return Err(format!(
                "[net] max_clients must be between 1 and {}",
                Self::MAX_CLIENTS
            ));
        }
        Ok(())
    }
}

/// `[mcp]`: what an assistant connected through `ackee mcp` may do in this project.
///
/// ```toml
/// [mcp]
/// allow = ["read", "edit", "code", "build", "run"]
/// ```
///
/// `read` looks at the project, `edit` changes scenes and assets, `code` reads and writes
/// the source tree, `build` runs the compiler and the packager, `run` runs the game, `live`
/// drives an editor someone has open, and `network` lets the asset library tools reach the
/// internet. The default is everything but `live` and `network`, so a server never takes hold
/// of a window or contacts anything unless the project says it may. `--allow` on the command
/// line replaces whatever this says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct McpSection {
    pub allow: Vec<String>,
}

/// `[crash]`: where a game's crash reports go (Phase 29, ADR 0074).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CrashSection {
    /// A Sentry DSN (`https://<key>@<host>/<project>`): sentry.io, a self-hosted Sentry or
    /// GlitchTip. Reports are sent there on the next start, and only with the player's
    /// consent; without a DSN they stay on the player's disk.
    pub dsn: Option<String>,
    /// Where `ackee package --upload-symbols` sends debug symbols (Phase 69d): the service's
    /// address (`https://sentry.io`, a self-hosted Sentry's or GlitchTip's), with the
    /// organization and project slugs. The auth token comes from `SENTRY_AUTH_TOKEN`, never a
    /// file.
    pub symbols_url: Option<String>,
    pub symbols_org: Option<String>,
    pub symbols_project: Option<String>,
}

/// `[steam]`: how `ackee package --steam` writes SteamPipe's build scripts (Phase 69d). The app
/// id is `[platform] steam_app_id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SteamSection {
    /// The depot the game's files go into; Steam's first depot of an app is the app id plus one,
    /// which is the default.
    pub depot_id: Option<u32>,
    /// The beta branch a build is set live on; none leaves it for the partner site.
    pub branch: Option<String>,
}

/// `[telemetry]`: where a game's opt-in telemetry goes (Phase 29d, ADR 0074).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetrySection {
    /// An HTTPS URL that takes a POSTed JSON batch of events (the schema is in the book's
    /// "Logs and crash reports"). Sent on the next start, and only with the player's consent.
    pub endpoint: Option<String>,
}

/// `[ui]`: the in-game UI (Phase 31b), and fonts by locale (Phase 70b).
///
/// ```toml
/// [ui]
/// fonts = ["fonts/NotoSansJP-Regular.otf", "fonts/NotoSansSC-Regular.otf"]
///
/// [ui.locale_fonts]
/// ja = ["fonts/NotoSansJP-Regular.otf"]
/// "zh-Hans" = ["fonts/NotoSansSC-Regular.otf"]
/// "zh-Hant" = ["fonts/NotoSansTC-Regular.otf"]
/// ko = ["fonts/NotoSansKR-Regular.otf"]
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiSection {
    /// Font files, relative to the asset directory, that text falls back to in order for the
    /// characters the font it asked for lacks (after it, before Hack). Text never depends on
    /// the fonts installed on the machine.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
    /// Fonts by locale or language (Phase 70b), tried before `fonts` while the game runs in
    /// that locale: Han characters drawn the Japanese, Chinese or Korean way. `zh-Hant` serves
    /// Taiwan, Hong Kong and Macau, `zh-Hans` the other Chinese locales.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub locale_fonts: std::collections::BTreeMap<String, Vec<String>>,
}

impl UiSection {
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty() && self.locale_fonts.is_empty()
    }
}

/// `[debug]`: what a game shows for debugging (Phase 31).
///
/// ```toml
/// [debug]
/// lines = false          # gameplay's debug lines dropped (they are drawn by default)
/// overlay_key = "F10"    # the performance overlay's key, or "none"
/// console_key = "Backquote"  # the drop-down console's key, or "none" (Phase 85c)
/// development = false    # a packaged test build: the console and development cvars work
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DebugSection {
    /// Draw the debug lines gameplay asks for (ABI 1.22's `debug_line`).
    pub lines: bool,
    /// The key that opens the player's performance overlay: a key code's name (`F10`, `KeyP`,
    /// `Backquote`), or `none`.
    pub overlay_key: String,
    /// Whether a packaged build may serve the profiler's stream on localhost when started with
    /// `--profile-port` (Phase 47d). Off, a packaged game refuses the connection: the switch
    /// is for a test build, not the one players get. A run from `ackee run` always may.
    pub profile_stream: bool,
    /// The key that opens the drop-down console in a development build (Phase 85c): a key
    /// code's name, or `none`.
    pub console_key: String,
    /// Whether a packaged build is a test build (Phase 85b): its console opens and it takes
    /// development console variables. Off, a packaged game is a shipping build and refuses
    /// them. A run from `ackee run` is always a development build.
    pub development: bool,
}

impl Default for DebugSection {
    fn default() -> Self {
        Self {
            lines: true,
            overlay_key: "F10".to_owned(),
            profile_stream: false,
            console_key: "Backquote".to_owned(),
            development: false,
        }
    }
}

/// `[cvars]` (Phase 85b, ADR 0106): console variables set by the project, and named profiles
/// of them.
///
/// ```toml
/// [cvars]
/// profile = "low"            # the profile applied unless `--cvar-profile` names another
/// r.ray_tracing = "off"      # applied always; a dotted name is the variable's name
///
/// [cvars.profiles.low]
/// r.voxel_settle = "off"
/// a.max_voices = 32
/// ```
///
/// Values are a variable's text, a number or a flag. The profile's values are applied over the
/// section's own; the environment, the command line and the console all beat both. An iPhone
/// or iPad, which is started with no command line, takes the profile named `ios` if there is
/// one ([`CvarsSection::profile_on`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CvarsSection {
    /// The profile applied unless the command line names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Named sets of values.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub profiles: std::collections::BTreeMap<String, toml::Table>,
    /// Values applied whichever profile is chosen.
    #[serde(flatten)]
    pub values: toml::Table,
}

impl CvarsSection {
    pub fn is_empty(&self) -> bool {
        self.profile.is_none() && self.profiles.is_empty() && self.values.is_empty()
    }

    /// The profile a player on `os` (`std::env::consts::OS`) applies: the one asked for, or on
    /// iOS the one named `ios`, if there is one. `None` is the section's own `profile`.
    pub fn profile_on<'a>(&self, os: &'a str, asked: Option<&'a str>) -> Option<&'a str> {
        asked.or_else(|| (os == "ios" && self.profiles.contains_key(os)).then_some(os))
    }

    /// The `(name, value)` pairs to apply: the section's own, then `profile`'s (or the
    /// section's `profile` when `None`) over them. An unknown profile is an error.
    pub fn assignments(&self, profile: Option<&str>) -> Result<Vec<(String, String)>, String> {
        let mut values = std::collections::BTreeMap::new();
        flatten("", &self.values, &mut values)?;
        if let Some(name) = profile.or(self.profile.as_deref()) {
            let table = self.profiles.get(name).ok_or_else(|| {
                format!(
                    "[cvars] has no profile `{name}` (it has {})",
                    if self.profiles.is_empty() {
                        "none".to_owned()
                    } else {
                        self.profiles.keys().cloned().collect::<Vec<_>>().join(", ")
                    }
                )
            })?;
            flatten("", table, &mut values)?;
        }
        Ok(values.into_iter().collect())
    }
}

/// `r.ray_tracing = "off"` and `"r.ray_tracing" = "off"` both name `r.ray_tracing`.
fn flatten(
    prefix: &str,
    table: &toml::Table,
    out: &mut std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    for (key, value) in table {
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let text = match value {
            toml::Value::Table(inner) => {
                flatten(&name, inner, out)?;
                continue;
            }
            toml::Value::String(text) => text.clone(),
            toml::Value::Integer(n) => n.to_string(),
            toml::Value::Float(x) => x.to_string(),
            toml::Value::Boolean(b) => b.to_string(),
            other => {
                return Err(format!(
                    "[cvars] `{name}` is {}, not text, a number or a flag",
                    other.type_str()
                ));
            }
        };
        out.insert(name, text);
    }
    Ok(())
}

impl DebugSection {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// `[privacy]`: who asks the player for consent to crash reports and telemetry (Phase 29e).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacySection {
    pub prompt: PrivacyPrompt,
}

/// Who asks for consent: the engine's own first-launch prompt, or the game's screens through
/// the consent calls (ABI 1.21).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrivacyPrompt {
    #[default]
    Engine,
    Game,
}

impl Default for McpSection {
    fn default() -> Self {
        Self {
            allow: ["read", "edit", "code", "build", "run"]
                .map(str::to_string)
                .to_vec(),
        }
    }
}

impl McpSection {
    /// The permissions as written, as one comma-separated list.
    pub fn allow_list(&self) -> String {
        self.allow.join(",")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProjectSection {
    /// Module name; component types are addressed as `name.Type`.
    pub name: String,
    pub language: Language,
    /// The id the game gives NVIDIA's driver when it upscales with DLSS: GUID-like, 8-4-4-4-12
    /// hexadecimal digits (see [`is_dlss_project_id`]). The driver keeps its per-application
    /// DLSS settings under it, so each game has its own; `ackee new` writes one, and
    /// [`new_dlss_project_id`] makes one for an older project. Without it the game uses the id
    /// Ackee was built with, the same for every game that has none.
    #[serde(default)]
    pub dlss_project_id: Option<String>,
    /// What the project is called where people read it (the launcher's list, Phase 93a). The
    /// name stays the module's identifier; this may be any text. Without one the window's
    /// title stands in, and then the name.
    #[serde(default)]
    pub title: Option<String>,
    /// A line or two on what the project is, for the launcher's list.
    #[serde(default)]
    pub description: Option<String>,
    /// The version of the engine that last saved the project ([`ENGINE_VERSION`] when it did).
    /// `ackee new` writes it. It is a note for the launcher, which says so before an older
    /// engine opens a newer project; nothing refuses a project by it.
    #[serde(default)]
    pub engine: Option<String>,
}

/// This engine's version, as `[project] engine` records it and `ackee --version` prints it.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The oldest macOS a build of Ackee or of a game runs on (the owner, 2026-12-03). Every Mac
/// build is made with `MACOSX_DEPLOYMENT_TARGET` set to it: the engine's own through
/// `.cargo/config.toml`, the C++ SDK's through its `CMakeLists.txt`, and a game's through the
/// `ackee` tool, which also writes it into a packaged `.app`'s `LSMinimumSystemVersion`.
pub const MACOS_MINIMUM: &str = "26.0";

/// The oldest iOS and iPadOS a packaged game installs on (`[ios] deployment_target`'s default
/// and floor).
pub const IOS_MINIMUM: &str = "16.0";

/// The lines `ackee new` adds to a new project's `[project]` section for the launcher: the
/// title (the name, until the developer writes a better one), a description and the engine
/// that made it.
pub fn launcher_lines(name: &str, description: &str) -> String {
    let quoted = |text: &str| toml::Value::String(text.to_owned()).to_string();
    format!(
        "# How the Ackee Launcher lists this project, and the engine that last saved it.\n\
         title = {}\ndescription = {}\nengine = {}\n",
        quoted(name),
        quoted(description),
        quoted(ENGINE_VERSION)
    )
}

/// Whether `text` is a DLSS project id as NVIDIA's driver checks it: 8-4-4-4-12 hexadecimal
/// digits, like `a0f57b54-1daf-4934-90ae-c4035c19df04`.
pub fn is_dlss_project_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// A new random project id for `[project] dlss_project_id`, in the form of a version-4 UUID.
///
/// The bits come from the standard library's hasher keys, which it seeds from the operating
/// system's random number generator, mixed with the time: an identifier, not a secret, so this
/// avoids a dependency for it.
pub fn new_dlss_project_id() -> String {
    use std::hash::{BuildHasher, Hasher};

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let half = |salt: u64| {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(now);
        hasher.write_u64(salt);
        hasher.write_u32(std::process::id());
        hasher.finish()
    };
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&half(0).to_le_bytes());
    bytes[8..].copy_from_slice(&half(1).to_le_bytes());
    // Version 4, RFC 4122 variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Phase 2 stand-in for scenes: components the player attaches to its demo cube.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct DemoSection {
    #[serde(default)]
    pub components: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct GameSection {
    /// Startup scene, relative to the project directory.
    pub scene: String,
    /// Input map, relative to the project directory.
    pub input: Option<String>,
    /// Written into every save slot; `save_peek(slot, "@version")` reads it back, so a game
    /// can migrate or refuse a slot from an older version (Phase 39a).
    #[serde(default)]
    pub save_version: u32,
}

/// `[audio]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSection {
    /// Sounds whose files are larger than this many kilobytes stream (decode as they play)
    /// instead of being decoded whole; a sound beside a `<sound>.stream` file always streams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_over_kb: Option<u32>,
    /// `[[audio.bus]]`: buses beyond `master`, `ambience`, `sfx` and `music`, each playing into
    /// a parent defined before it (Phase 40a).
    #[serde(rename = "bus", skip_serializing_if = "Vec::is_empty")]
    pub buses: Vec<AudioBusSection>,
    /// `[[audio.duck]]`: a bus that ducks while another is loud.
    #[serde(rename = "duck", skip_serializing_if = "Vec::is_empty")]
    pub ducks: Vec<AudioDuckSection>,
    /// `[audio.snapshots.<name>]`: per bus, what the snapshot does to it.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub snapshots:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, AudioSnapshotBus>>,
    /// `[audio.master]`: the master bus's compressor and limiter.
    #[serde(skip_serializing_if = "AudioMasterSection::is_empty")]
    pub master: AudioMasterSection,
    /// `[audio.occlusion]`: walls between the listener and a sound (Phase 40b).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occlusion: Option<AudioOcclusionSection>,
    /// How much of the physical Doppler shift positional sounds get: 1 when left out, 0 for
    /// none (Phase 40c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doppler: Option<f32>,
    /// `[[audio.impact]]`: a sound container per pair of physics materials (Phase 40f).
    #[serde(rename = "impact", skip_serializing_if = "Vec::is_empty")]
    pub impacts: Vec<AudioImpactSection>,
    /// `[audio.cook]`: WAV and FLAC sources encoded to Ogg Vorbis at cook, their loudness
    /// measured (Phase 83b). Left out, sounds ship as authored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cook: Option<AudioCookSection>,
    /// `[[audio.attenuation]]`: attenuation curves sounds name (Phase 83c).
    #[serde(rename = "attenuation", skip_serializing_if = "Vec::is_empty")]
    pub attenuations: Vec<AudioAttenuationSection>,
    /// How much the air darkens far sounds: 0 or left out for none, 1 for the physical amount
    /// (Phase 83c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_absorption: Option<f32>,
    /// Binaural sound for headphones unless the player's settings say otherwise (Phase 83c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hrtf: Option<bool>,
    /// `[[audio.convolution]]`: a bus heard through a room's impulse response (Phase 83c).
    #[serde(rename = "convolution", skip_serializing_if = "Vec::is_empty")]
    pub convolutions: Vec<AudioConvolutionSection>,
    /// `[[audio.control]]`: control buses driven by LFOs and envelopes (Phase 83e).
    #[serde(rename = "control", skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<AudioControlSection>,
    /// `[audio.middleware]`: FMOD or Wwise, loaded at run time (Phase 83d).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub middleware: Option<AudioMiddlewareSection>,
}

/// `[audio.cook]` (Phase 83b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioCookSection {
    /// `vorbis`, or `none` to ship sounds as authored.
    pub encode: String,
    /// Vorbis's `-q`, -1 to 10.
    pub quality: f32,
    /// Bring every encoded sound to this integrated loudness (LUFS).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_lufs: Option<f32>,
    /// The sample peak normalising may reach, dBFS.
    pub ceiling_db: f32,
}

impl Default for AudioCookSection {
    fn default() -> Self {
        Self {
            encode: "vorbis".into(),
            quality: 5.0,
            target_lufs: None,
            ceiling_db: -1.0,
        }
    }
}

/// One `[[audio.attenuation]]`: `points` are `[fraction of the way from minimum to maximum
/// distance, gain]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioAttenuationSection {
    pub name: String,
    pub points: Vec<[f32; 2]>,
}

/// One `[[audio.convolution]]`: a bus's room, from a sound file under the asset root or
/// generated `seconds` long, mixed in by `mix`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioConvolutionSection {
    pub bus: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f32>,
    #[serde(default = "convolution_mix")]
    pub mix: f32,
}

fn convolution_mix() -> f32 {
    0.3
}

/// One `[[audio.control]]`: `source` is `lfo`, `envelope` or `value`; the fields each takes;
/// and `[[audio.control.route]]`s, each a `target` (`<bus>.volume`, `<bus>.low_pass`,
/// `<bus>.high_pass`) the value moves from `from` (at 0) to `to` (at 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioControlSection {
    pub name: String,
    pub source: String,
    pub shape: String,
    pub rate: f32,
    pub depth: f32,
    pub offset: f32,
    pub phase: f32,
    pub seed: u64,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub initial: f32,
    #[serde(rename = "route", skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<AudioRouteSection>,
}

impl Default for AudioControlSection {
    fn default() -> Self {
        Self {
            name: String::new(),
            source: "lfo".into(),
            shape: "sine".into(),
            rate: 1.0,
            depth: 0.5,
            offset: 0.5,
            phase: 0.0,
            seed: 0,
            attack: 0.1,
            decay: 0.1,
            sustain: 1.0,
            release: 0.5,
            initial: 0.0,
            routes: Vec::new(),
        }
    }
}

/// One `[[audio.control.route]]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioRouteSection {
    pub target: String,
    pub from: f32,
    pub to: f32,
}

/// `[audio.middleware]` (Phase 83d): `backend` is `fmod` or `wwise`; banks are found under
/// `banks` (relative to the asset root) and `load` lists those loaded at start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioMiddlewareSection {
    pub backend: String,
    #[serde(default)]
    pub banks: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load: Vec<String>,
}

/// One `[[audio.impact]]`: what two physics materials sound like hitting each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioImpactSection {
    /// The two materials (`*.physmat.ron` paths, as colliders name them), either way round;
    /// `default` for a collider that names none, `*` for any.
    pub materials: [String; 2],
    /// The `*.sound.ron` container played.
    pub container: String,
    /// The force in newtons a contact must pass to make a sound.
    #[serde(default = "impact_threshold")]
    pub threshold: f32,
    /// Seconds a body waits before it makes another impact sound.
    #[serde(default = "impact_interval")]
    pub min_interval: f32,
}

fn impact_threshold() -> f32 {
    50.0
}
fn impact_interval() -> f32 {
    0.15
}

/// `[audio.occlusion]`: a ray from the listener to each positional sound every fixed tick,
/// against `layer`; a sound behind a wall is quieter by `attenuation_db` and low-passed at
/// `low_pass` Hz, eased over `seconds`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioOcclusionSection {
    /// The collision layer walls are on.
    pub layer: String,
    #[serde(default = "occlusion_db")]
    pub attenuation_db: f32,
    #[serde(default = "occlusion_low_pass")]
    pub low_pass: f32,
    #[serde(default = "occlusion_seconds")]
    pub seconds: f32,
}

fn occlusion_db() -> f32 {
    -12.0
}
fn occlusion_low_pass() -> f32 {
    1_200.0
}
fn occlusion_seconds() -> f32 {
    0.25
}

/// One `[[audio.bus]]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioBusSection {
    pub name: String,
    /// The bus it plays into; `master` when left out.
    #[serde(default = "master_bus")]
    pub parent: String,
}

fn master_bus() -> String {
    "master".into()
}

/// One `[[audio.duck]]`: `bus` goes down by `amount_db` while `by` is louder than
/// `threshold_db`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioDuckSection {
    pub bus: String,
    pub by: String,
    #[serde(default = "duck_amount")]
    pub amount_db: f32,
    #[serde(default = "duck_threshold")]
    pub threshold_db: f32,
    #[serde(default = "duck_attack")]
    pub attack: f32,
    #[serde(default = "duck_release")]
    pub release: f32,
}

fn duck_amount() -> f32 {
    -12.0
}
fn duck_threshold() -> f32 {
    -40.0
}
fn duck_attack() -> f32 {
    0.05
}
fn duck_release() -> f32 {
    0.6
}

/// What a snapshot does to one bus; what it leaves out it leaves alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSnapshotBus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_pass: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub high_pass: Option<f32>,
    /// The bus's three EQ bands (a low shelf, a peak and a high shelf), each blended in by the
    /// snapshot's weight.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_shelf: Option<AudioEqBand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak: Option<AudioEqBand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub high_shelf: Option<AudioEqBand>,
}

/// One band of EQ in a snapshot: `{ freq = 250, gain_db = -6 }`, with a Q of 0.707 when left
/// out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioEqBand {
    pub freq: f32,
    pub gain_db: f32,
    #[serde(default = "eq_q")]
    pub q: f32,
}

fn eq_q() -> f32 {
    std::f32::consts::FRAC_1_SQRT_2
}

/// `[audio.master]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioMasterSection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressor: Option<AudioCompressorSection>,
    /// The limiter's ceiling in dBFS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter_db: Option<f32>,
}

impl AudioMasterSection {
    pub fn is_empty(&self) -> bool {
        self.compressor.is_none() && self.limiter_db.is_none()
    }
}

/// `[audio.master.compressor]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioCompressorSection {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack: f32,
    pub release: f32,
    pub makeup_db: f32,
}

impl Default for AudioCompressorSection {
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 4.0,
            knee_db: 6.0,
            attack: 0.01,
            release: 0.2,
            makeup_db: 0.0,
        }
    }
}

impl AudioSection {
    /// Whether it says nothing about the mix (only, perhaps, about streaming).
    pub fn mix_is_default(&self) -> bool {
        self.buses.is_empty()
            && self.ducks.is_empty()
            && self.snapshots.is_empty()
            && self.master.is_empty()
            && self.occlusion.is_none()
            && self.doppler.is_none()
            && self.impacts.is_empty()
            && self.attenuations.is_empty()
            && self.air_absorption.is_none()
            && self.hrtf.is_none()
            && self.convolutions.is_empty()
            && self.controls.is_empty()
            && self.middleware.is_none()
    }
}

/// `[render]`: how the renderer draws, beside the window it draws into.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderSection {
    /// Which pipeline draws the opaque scene: `forward`, the default, or `deferred` (ADR 0069),
    /// which the Full tier draws and the Downlevel one draws as forward. A camera or the
    /// `render_pipeline` graphics setting chooses over it, and `ACKEE_RENDER_PIPELINE` over it
    /// for one run.
    pub pipeline: RenderPipelineSetting,
}

impl RenderSection {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// `[render] pipeline`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderPipelineSetting {
    #[default]
    Forward,
    Deferred,
}

impl RenderPipelineSetting {
    /// The name the file and the player's `--render-pipeline` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Deferred => "deferred",
        }
    }

    pub fn is_forward(&self) -> bool {
        *self == Self::Forward
    }
}

/// The game window.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct WindowSection {
    /// Defaults to the project name.
    pub title: Option<String>,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
    /// `auto` presents to an HDR surface where the display offers one, `off` keeps the sRGB
    /// surface. Off by default: HDR output is a decision about the picture, not a free win.
    pub hdr: HdrOutput,
    /// Whether Escape closes the player. A game with a pause menu of its own wants Escape,
    /// so it turns this off and handles the key itself.
    pub close_on_escape: bool,
    /// Present a generated frame between every two rendered ones (Phase 22): FSR 3's frame
    /// generation, or DLSS's where DLSS draws. Only the windowed player generates; headless
    /// runs, replays, screenshots and the editor never see a generated frame. Off by default:
    /// it adds a frame of latency. `true` is `"2x"`; `"3x"` to `"6x"` and `"dynamic"` show more
    /// frames for each rendered one on a card that can (Phase 117), and the most it can on others.
    pub frame_generation: FrameGenerationSetting,
    /// Move the render scale between two bounds to hold a GPU frame budget (Phase 22). Only
    /// the windowed player does, outside a replay; headless runs, replays, screenshots, parity
    /// and the editor keep the fixed scale. Off by default.
    pub dynamic_resolution: DynamicResolutionSetting,
    /// Draw each frame on a render thread while the next is simulated (Phase 23): the frame
    /// is on screen a frame later (two with frame generation) and the main thread stops
    /// waiting for the draw. Only the windowed player does; headless runs, replays' reports,
    /// screenshots, parity and the editor are unchanged by it. On by default.
    pub pipelined_rendering: bool,
    /// The GPU driver's low latency mode in the windowed player: `off` (the default), `on` or
    /// `boost`. NVIDIA Reflex where the GPU and its driver have it, on Vulkan and D3D12;
    /// nothing, and no error, everywhere else. A game's own options change it while it runs
    /// (`low_latency` by name).
    #[serde(default)]
    pub low_latency: LowLatencySetting,
    /// The GPU backend the windowed player renders with (Phase 28c): `auto` (the default: the
    /// backend measured as the better one on Windows, and wgpu's choice elsewhere), `vulkan`
    /// or `dx12` (`d3d12` too). A player's choice in the game's options overrides it from the
    /// next start, and `WGPU_BACKEND` overrides both. Headless runs, parity and the editor keep
    /// what `WGPU_BACKEND` gives them.
    pub backend: GraphicsBackend,
    /// How the window covers the screen (ABI 1.20): `windowed` (the default), a
    /// `borderless_window` at the size above, `borderless_fullscreen` over its monitor at the
    /// desktop's display mode, or exclusive `fullscreen`, which starts at the desktop's display
    /// mode and is changed by gameplay. Only the windowed player has a window to set; a game's
    /// own display options change it while it runs.
    pub mode: WindowModeSetting,
    /// The monitor the window opens on, as a place in the platform's list from 0. Left out, or
    /// a monitor that is not there, is wherever the platform puts a new window.
    pub monitor: Option<u32>,
    /// `[window.splash]`: a picture and a progress bar on the window while the renderer builds
    /// its pipelines, until the game's first frame. Left out, the window shows nothing until
    /// then. Only the windowed player shows it.
    pub splash: Option<SplashSection>,
}

impl Default for WindowSection {
    fn default() -> Self {
        Self {
            title: None,
            width: 1280,
            height: 720,
            vsync: true,
            hdr: HdrOutput::Off,
            close_on_escape: true,
            frame_generation: FrameGenerationSetting::Off,
            dynamic_resolution: DynamicResolutionSetting::default(),
            pipelined_rendering: true,
            low_latency: LowLatencySetting::Off,
            backend: GraphicsBackend::Auto,
            mode: WindowModeSetting::Windowed,
            monitor: None,
            splash: None,
        }
    }
}

/// `[window] frame_generation`: how many frames the windowed player shows for each one it draws.
/// `true` and `false` are twice the frames and none, as the file always said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FrameGenerationSetting {
    #[default]
    Off,
    X2,
    X3,
    X4,
    X5,
    X6,
    /// As many as hold the display's refresh rate.
    Dynamic,
}

impl FrameGenerationSetting {
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::X2,
        Self::X3,
        Self::X4,
        Self::X5,
        Self::X6,
        Self::Dynamic,
    ];

    /// The name the file and the player's `--frame-generation-mode` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::X2 => "2x",
            Self::X3 => "3x",
            Self::X4 => "4x",
            Self::X5 => "5x",
            Self::X6 => "6x",
            Self::Dynamic => "dynamic",
        }
    }

    /// The setting [`FrameGenerationSetting::name`] calls `name`; `on` is `2x`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "on" => Some(Self::X2),
            _ => Self::ALL.into_iter().find(|setting| setting.name() == name),
        }
    }

    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }

    /// The switch this setting is written as, where it is one.
    fn as_switch(self) -> Option<bool> {
        match self {
            Self::Off => Some(false),
            Self::X2 => Some(true),
            _ => None,
        }
    }
}

impl From<bool> for FrameGenerationSetting {
    fn from(on: bool) -> Self {
        if on { Self::X2 } else { Self::Off }
    }
}

impl Serialize for FrameGenerationSetting {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.as_switch() {
            Some(on) => serializer.serialize_bool(on),
            None => serializer.serialize_str(self.name()),
        }
    }
}

impl<'de> Deserialize<'de> for FrameGenerationSetting {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = FrameGenerationSetting;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("true, false, \"off\", \"2x\" to \"6x\" or \"dynamic\"")
            }

            fn visit_bool<E: serde::de::Error>(self, on: bool) -> Result<Self::Value, E> {
                Ok(on.into())
            }

            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self::Value, E> {
                FrameGenerationSetting::named(name)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(name), &self))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// `[window] low_latency`: what the windowed player asks of the GPU driver's low latency
/// mode (NVIDIA Reflex).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LowLatencySetting {
    #[default]
    Off,
    On,
    /// On, with the GPU's clocks kept up while it waits for the CPU.
    Boost,
}

impl LowLatencySetting {
    /// The name the file and the player's `--low-latency` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Boost => "boost",
        }
    }

    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

/// `[window] mode` (ABI 1.20): how the window covers the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowModeSetting {
    /// A window with a title bar and borders.
    #[default]
    Windowed,
    /// No title bar or borders, at the window's size, centred on its monitor.
    BorderlessWindow,
    /// A borderless window over its whole monitor, at the desktop's display mode.
    BorderlessFullscreen,
    /// The monitor's display mode the game's to choose; `exclusive_fullscreen` reads as the
    /// same.
    #[serde(alias = "exclusive_fullscreen")]
    Fullscreen,
}

impl WindowModeSetting {
    /// The name the file and the player's `--window-mode` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::BorderlessWindow => "borderless_window",
            Self::BorderlessFullscreen => "borderless_fullscreen",
            Self::Fullscreen => "fullscreen",
        }
    }

    pub fn is_windowed(&self) -> bool {
        *self == Self::Windowed
    }
}

/// `[window] backend` (Phase 28c).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphicsBackend {
    /// The backend ADR 0066 measured as the better one on Windows; wgpu's choice elsewhere.
    #[default]
    Auto,
    Vulkan,
    /// Direct3D 12; `d3d12` reads as the same.
    #[serde(alias = "d3d12")]
    Dx12,
}

impl GraphicsBackend {
    /// The name the file and the player's `--backend` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vulkan => "vulkan",
            Self::Dx12 => "dx12",
        }
    }

    pub fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/// `[window] dynamic_resolution`: `false` (the default), `true` for the default budget and
/// bounds, or a table of them, `{ budget_ms = 16.6, min = 0.5, max = 1.0 }`, which turns it on
/// unless the table says `enabled = false`. The numbers are kept while it is off, so a project
/// that turns it off and on again keeps its budget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicResolutionSetting {
    pub enabled: bool,
    /// The GPU time a frame may take, in milliseconds.
    pub budget_ms: f32,
    /// The lowest render scale (render size over output size), from 0.25.
    pub min: f32,
    /// The highest render scale, up to 2; where the window starts.
    pub max: f32,
}

impl Default for DynamicResolutionSetting {
    fn default() -> Self {
        Self {
            enabled: false,
            budget_ms: 16.6,
            min: 0.5,
            max: 1.0,
        }
    }
}

impl DynamicResolutionSetting {
    /// Whether the numbers are the defaults, whether or not it is on.
    pub fn default_numbers(&self) -> bool {
        let defaults = Self::default();
        (self.budget_ms, self.min, self.max) == (defaults.budget_ms, defaults.min, defaults.max)
    }

    /// Whether it is off with the default numbers: what a file that never mentions it holds.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Checks the numbers: a positive budget, and bounds from 0.25 to 2 with `min` at most
    /// `max`.
    pub fn validate(&self) -> Result<(), String> {
        if !(self.budget_ms.is_finite() && self.budget_ms > 0.0) {
            return Err(format!(
                "dynamic_resolution: budget_ms must be a positive number of milliseconds, not {}",
                self.budget_ms
            ));
        }
        for (name, scale) in [("min", self.min), ("max", self.max)] {
            if !(0.25..=2.0).contains(&scale) {
                return Err(format!(
                    "dynamic_resolution: {name} must be a render scale from 0.25 to 2, not {scale}"
                ));
            }
        }
        if self.min > self.max {
            return Err(format!(
                "dynamic_resolution: min ({}) is above max ({})",
                self.min, self.max
            ));
        }
        Ok(())
    }

    /// A number as TOML writes it: the shortest decimal that reads back as the same `f32`,
    /// so `16.6` is written as `16.6` rather than as the `f64` nearest the `f32`.
    fn decimal(value: f32) -> f64 {
        format!("{value}").parse().unwrap_or(f64::from(value))
    }

    /// The value `update_settings` writes: `false` while off with the default numbers, the
    /// numbers while on, and the numbers with `enabled = false` while off with others.
    fn to_item(self) -> toml_edit::Item {
        if self.is_default() {
            return toml_edit::value(false);
        }
        let mut table = toml_edit::InlineTable::new();
        if !self.enabled {
            table.insert("enabled", false.into());
        }
        table.insert("budget_ms", Self::decimal(self.budget_ms).into());
        table.insert("min", Self::decimal(self.min).into());
        table.insert("max", Self::decimal(self.max).into());
        toml_edit::value(table)
    }
}

/// `dynamic_resolution` as a file may write it.
#[derive(Deserialize)]
#[serde(untagged)]
enum DynamicResolutionFile {
    Switch(bool),
    Table(DynamicResolutionTable),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicResolutionTable {
    enabled: Option<bool>,
    budget_ms: Option<f32>,
    min: Option<f32>,
    max: Option<f32>,
}

impl<'de> Deserialize<'de> for DynamicResolutionSetting {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let defaults = Self::default();
        let setting = match DynamicResolutionFile::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "dynamic_resolution is true, false, or a table of budget_ms, min, max and \
                 enabled",
            )
        })? {
            DynamicResolutionFile::Switch(enabled) => Self {
                enabled,
                ..defaults
            },
            DynamicResolutionFile::Table(table) => Self {
                enabled: table.enabled.unwrap_or(true),
                budget_ms: table.budget_ms.unwrap_or(defaults.budget_ms),
                min: table.min.unwrap_or(defaults.min),
                max: table.max.unwrap_or(defaults.max),
            },
        };
        setting.validate().map_err(serde::de::Error::custom)?;
        Ok(setting)
    }
}

impl serde::Serialize for DynamicResolutionSetting {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        if self.is_default() {
            return serializer.serialize_bool(false);
        }
        let mut map = serializer.serialize_map(None)?;
        if !self.enabled {
            map.serialize_entry("enabled", &false)?;
        }
        map.serialize_entry("budget_ms", &Self::decimal(self.budget_ms))?;
        map.serialize_entry("min", &Self::decimal(self.min))?;
        map.serialize_entry("max", &Self::decimal(self.max))?;
        map.end()
    }
}

/// `[window] hdr`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HdrOutput {
    /// Present to an HDR surface where the display offers one.
    Auto,
    /// Always the sRGB surface.
    #[default]
    Off,
}

impl HdrOutput {
    pub fn wanted(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// A loaded project: its (normalized) directory and manifest.
#[derive(Debug, Clone)]
pub struct Project {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Project {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let dir =
            normalize(dir).map_err(|e| format!("project directory `{}`: {e}", dir.display()))?;
        let path = dir.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "cannot read `{}`: {e} (is this an Ackee project?)",
                path.display()
            )
        })?;
        let manifest =
            Manifest::parse(&text).map_err(|e| format!("invalid `{}`: {e}", path.display()))?;
        Ok(Self { dir, manifest })
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join(MANIFEST_FILE)
    }

    /// The startup scene, if this is a scene-based game.
    pub fn scene_path(&self) -> Option<PathBuf> {
        self.manifest
            .game
            .as_ref()
            .map(|game| self.dir.join(&game.scene))
    }

    pub fn input_path(&self) -> Option<PathBuf> {
        self.manifest
            .game
            .as_ref()
            .and_then(|game| game.input.as_ref())
            .map(|input| self.dir.join(input))
    }

    /// The graph modules to load, by name, with their directories.
    pub fn graph_modules(&self) -> Vec<(String, PathBuf)> {
        self.manifest
            .graphs
            .iter()
            .map(|graph| (graph.name.clone(), self.dir.join(&graph.dir)))
            .collect()
    }

    pub fn window_title(&self) -> String {
        self.manifest
            .window
            .title
            .clone()
            .unwrap_or_else(|| self.manifest.project.name.clone())
    }

    /// Writes the editable settings (`[game]` and `[window]`) back to `ackee.toml`,
    /// keeping the file's comments, key order and other sections.
    pub fn save_settings(&self) -> Result<(), String> {
        let path = self.manifest_path();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let updated = update_settings(&text, &self.manifest)
            .map_err(|e| format!("cannot update `{}`: {e}", path.display()))?;
        std::fs::write(&path, updated)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }
}

pub const MANIFEST_FILE: &str = "ackee.toml";

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let manifest: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if !is_identifier(&manifest.project.name) {
            return Err(format!(
                "project name `{}` may only use letters, digits and `_`",
                manifest.project.name
            ));
        }
        if manifest.window.width == 0 || manifest.window.height == 0 {
            return Err("window width and height must be positive".into());
        }
        if let Some(id) = &manifest.project.dlss_project_id
            && !is_dlss_project_id(id)
        {
            return Err(format!(
                "`project.dlss_project_id` is `{id}`, which is not 8-4-4-4-12 hexadecimal \
                 digits; a new one would be `{}`",
                new_dlss_project_id()
            ));
        }
        if let Some(splash) = &manifest.window.splash {
            splash.validate()?;
        }
        manifest.net.validate()?;
        texture_groups::validate(&manifest.texture_groups)?;
        if manifest.project.language == Language::Graph {
            if manifest.graphs.is_empty() {
                return Err("a graph project lists its graph modules under [[graphs]]".into());
            }
            // No module library claims the project's name, so a graph module may.
            validate_graph_modules(&manifest.graphs, None)?;
        } else {
            validate_graph_modules(&manifest.graphs, Some(&manifest.project.name))?;
        }
        Ok(manifest)
    }
}

/// Rewrites the `[game]`, `[physics.layers]`, `[window]` and `[graphics]` sections of a
/// manifest's text.
pub fn update_settings(text: &str, manifest: &Manifest) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table, value};

    let mut document: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    manifest.graphics.write(&mut document);
    match &manifest.game {
        Some(game) => {
            let table = section(&mut document, "game");
            table["scene"] = value(game.scene.as_str());
            match &game.input {
                Some(input) => table["input"] = value(input.as_str()),
                None => {
                    table.remove("input");
                }
            }
        }
        None => {
            document.remove("game");
        }
    }

    let layers = &manifest.physics.layers;
    if layers.is_empty() {
        if let Some(physics) = document.get_mut("physics").and_then(Item::as_table_mut) {
            physics.remove("layers");
            if physics.is_empty() {
                document.remove("physics");
            }
        }
    } else {
        let physics = section(&mut document, "physics");
        if !physics.get("layers").is_some_and(Item::is_table) {
            physics["layers"] = Item::Table(Table::new());
        }
        let table = physics["layers"].as_table_mut().expect("just ensured");
        let names: toml_edit::Array = layers.names.iter().map(String::as_str).collect();
        table["names"] = value(names);
        let mut ignore = toml_edit::Array::new();
        for [a, b] in &layers.ignore {
            ignore.push(toml_edit::Array::from_iter([a.as_str(), b.as_str()]));
        }
        table["ignore"] = value(ignore);
    }

    // What the file said before, to leave a value alone that is not changing: a setting
    // written in a way of its own (`true`, a table spread over lines) keeps its spelling.
    let before = Manifest::parse(text).ok().map(|before| before.window);
    let window = &manifest.window;
    let defaults = WindowSection::default();
    if *window == defaults && !document.contains_key("window") {
        return Ok(document.to_string());
    }
    let table = section(&mut document, "window");
    match &window.title {
        Some(title) => table["title"] = value(title.as_str()),
        None => {
            table.remove("title");
        }
    }
    table["width"] = value(i64::from(window.width));
    table["height"] = value(i64::from(window.height));
    table["vsync"] = value(window.vsync);
    table["hdr"] = value(match window.hdr {
        HdrOutput::Auto => "auto",
        HdrOutput::Off => "off",
    });
    // Written where it is on or was already written, so a project that never asked for it
    // keeps the file it had.
    if !window.frame_generation.is_off() || table.contains_key("frame_generation") {
        table["frame_generation"] = match window.frame_generation.as_switch() {
            Some(on) => value(on),
            None => value(window.frame_generation.name()),
        };
    }
    // The render thread likewise, where it is off or was already written.
    if !window.pipelined_rendering || table.contains_key("pipelined_rendering") {
        table["pipelined_rendering"] = value(window.pipelined_rendering);
    }
    // The low latency mode, where it is not off or was already written.
    if !window.low_latency.is_off() || table.contains_key("low_latency") {
        table["low_latency"] = value(window.low_latency.name());
    }
    // Likewise dynamic resolution, which is also left as written while it says the same.
    let dynamic = window.dynamic_resolution;
    let unchanged = table.contains_key("dynamic_resolution")
        && before.is_some_and(|before| before.dynamic_resolution == dynamic);
    if !unchanged && (!dynamic.is_default() || table.contains_key("dynamic_resolution")) {
        table["dynamic_resolution"] = dynamic.to_item();
    }
    // The backend, where it is not `auto` or was already written.
    if !window.backend.is_auto() || table.contains_key("backend") {
        table["backend"] = value(window.backend.name());
    }
    // The window mode and its monitor likewise: written where they are not the defaults or
    // were already written, and a monitor taken back out of the file where it is left out.
    if !window.mode.is_windowed() || table.contains_key("mode") {
        table["mode"] = value(window.mode.name());
    }
    match window.monitor {
        Some(monitor) => table["monitor"] = value(i64::from(monitor)),
        None => {
            table.remove("monitor");
        }
    }

    fn section<'a>(document: &'a mut DocumentMut, name: &str) -> &'a mut Table {
        if !document.get(name).is_some_and(Item::is_table) {
            document[name] = Item::Table(Table::new());
        }
        document[name].as_table_mut().expect("just ensured")
    }
    Ok(document.to_string())
}

pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Canonicalizes a path without Windows' `\\?\` prefix (which MSBuild and cmd.exe reject).
pub fn normalize(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    Ok(
        match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            Some(stripped) => PathBuf::from(stripped),
            None => canonical,
        },
    )
}

/// `path` relative to `base` with forward slashes, when it lies inside `base`.
pub fn relative_to(path: &Path, base: &Path) -> Option<String> {
    let relative = path.strip_prefix(base).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[cvars]` (Phase 85b): dotted names quoted or not, a profile over the section's own
    /// values, and an unknown profile named.
    #[test]
    fn cvars_and_their_profiles_read_from_the_manifest() {
        let manifest = Manifest::parse(
            "[project]
name = \"x\"
language = \"rust\"
[cvars]
profile = \"high\"
r.ray_tracing = \"off\"
             \"a.master_volume\" = 0.5
trace.record = true
             [cvars.profiles.high]
r.ray_tracing = \"on\"
[cvars.profiles.low]
a.max_voices = 16
",
        )
        .unwrap();
        let pairs = |profile| manifest.cvars.assignments(profile).unwrap();
        assert_eq!(
            pairs(None),
            [
                ("a.master_volume".to_owned(), "0.5".to_owned()),
                ("r.ray_tracing".to_owned(), "on".to_owned()),
                ("trace.record".to_owned(), "true".to_owned()),
            ],
            "the section's own profile over its values"
        );
        assert!(pairs(Some("low")).contains(&("a.max_voices".to_owned(), "16".to_owned())));
        assert!(pairs(Some("low")).contains(&("r.ray_tracing".to_owned(), "off".to_owned())));
        let error = manifest.cvars.assignments(Some("ultra")).unwrap_err();
        assert!(error.contains("high, low"), "{error}");
        assert_eq!(manifest.cvars.profile_on("ios", None), None, "no `ios`");
        let phone = Manifest::parse(
            "[project]\nname = \"x\"\nlanguage = \"rust\"\n\
             [cvars.profiles.ios]\nr.render_tier = \"downlevel\"\n",
        )
        .unwrap()
        .cvars;
        assert_eq!(phone.profile_on("ios", None), Some("ios"));
        assert_eq!(phone.profile_on("ios", Some("low")), Some("low"));
        assert_eq!(phone.profile_on("windows", None), None);
        assert!(
            phone.assignments(None).unwrap().is_empty(),
            "nothing changes on a desktop"
        );
        assert!(
            Manifest::parse(
                "[project]
name = \"x\"
language = \"rust\"
"
            )
            .unwrap()
            .cvars
            .is_empty()
        );
        let debug = Manifest::parse(
            "[project]
name = \"x\"
language = \"rust\"
[debug]
development = true
",
        )
        .unwrap()
        .debug;
        assert!(debug.development);
        assert_eq!(debug.console_key, "Backquote");
    }

    #[test]
    fn the_tool_device_is_auto_unless_a_project_says() {
        let plain = Manifest::parse("[project]\nname = \"x\"\nlanguage = \"rust\"\n").unwrap();
        assert_eq!(plain.tools, ToolsSection::default());
        assert_eq!(plain.tools.device, ToolDeviceSetting::Auto);
        let gpu = Manifest::parse(
            "[project]\nname = \"x\"\nlanguage = \"rust\"\n[tools]\ndevice = \"gpu\"\nverify = true\n",
        )
        .unwrap();
        assert_eq!(gpu.tools.device, ToolDeviceSetting::Gpu);
        assert!(gpu.tools.verify);
        assert!(
            Manifest::parse(
                "[project]\nname = \"x\"\nlanguage = \"rust\"\n[tools]\ndevice = \"tpu\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn an_audio_mix_parses_and_survives_a_game_file_round_trip() {
        let manifest = Manifest::parse(
            r#"
[project]
name = "x"
language = "rust"

[audio]
stream_over_kb = 256

[[audio.bus]]
name = "dialogue"

[[audio.bus]]
name = "radio"
parent = "dialogue"

[[audio.duck]]
bus = "music"
by = "dialogue"
amount_db = -9

[audio.snapshots.underwater]
sfx = { volume = 0.6, low_pass = 600 }
ambience = { low_pass = 400, low_shelf = { freq = 150, gain_db = 4 }, peak = { freq = 2500, gain_db = -6, q = 2 } }

[audio.master]
limiter_db = -1
compressor = { ratio = 3 }
"#,
        )
        .unwrap();
        let audio = &manifest.audio;
        assert_eq!(audio.stream_over_kb, Some(256));
        assert_eq!(audio.buses[0].parent, "master", "the default parent");
        assert_eq!(audio.buses[1].parent, "dialogue");
        assert_eq!(audio.ducks[0].amount_db, -9.0);
        assert_eq!(audio.ducks[0].release, 0.6, "a default");
        assert_eq!(audio.snapshots["underwater"]["sfx"].low_pass, Some(600.0));
        let ambience = audio.snapshots["underwater"]["ambience"];
        assert_eq!(
            ambience.low_shelf,
            Some(AudioEqBand {
                freq: 150.0,
                gain_db: 4.0,
                q: std::f32::consts::FRAC_1_SQRT_2
            })
        );
        assert_eq!(ambience.peak.map(|band| band.q), Some(2.0));
        assert_eq!(ambience.high_shelf, None);
        assert_eq!(audio.master.limiter_db, Some(-1.0));
        assert_eq!(audio.master.compressor.unwrap().ratio, 3.0);
        assert_eq!(audio.master.compressor.unwrap().threshold_db, -18.0);
        assert!(!audio.mix_is_default());
        // A packaged game carries it in game.toml.
        let text = toml::to_string(audio).unwrap();
        let back: AudioSection = toml::from_str(&text).unwrap();
        assert_eq!(&back, audio);
    }

    #[test]
    fn parses_manifest() {
        let manifest = Manifest::parse(
            "[project]\nname = \"spinner_cpp\"\nlanguage = \"cpp\"\n[demo]\ncomponents = [\"Spinner\"]\n",
        )
        .unwrap();
        assert_eq!(manifest.project.language, Language::Cpp);
        assert_eq!(manifest.demo.components, ["Spinner"]);
        assert_eq!(manifest.window, WindowSection::default());

        let minimal = Manifest::parse("[project]\nname = \"x\"\nlanguage = \"rust\"\n").unwrap();
        assert!(minimal.demo.components.is_empty());
        assert!(minimal.game.is_none());

        let game = Manifest::parse(
            "[project]\nname = \"g\"\nlanguage = \"rust\"\n[game]\nscene = \"assets/level.ron\"\n[window]\nwidth = 800\n",
        )
        .unwrap();
        assert_eq!(game.game.unwrap().scene, "assets/level.ron");
        assert_eq!(game.window.width, 800);
        assert_eq!(game.window.height, 720, "unset keys use defaults");
        assert!(!game.physics.deterministic);
        let deterministic = Manifest::parse(
            "[project]\nname = \"g\"\nlanguage = \"rust\"\n[physics]\ndeterministic = true\n",
        )
        .unwrap();
        assert!(deterministic.physics.deterministic);

        assert!(Manifest::parse("[project]\nname = \"bad-name\"\nlanguage = \"rust\"\n").is_err());
        assert!(
            Manifest::parse("[project]\nname = \"x\"\nlanguage = \"rust\"\n[window]\nwidth = 0\n")
                .is_err()
        );
    }

    #[test]
    fn ui_and_debug_sections_parse() {
        let minimal = Manifest::parse("[project]\nname = \"x\"\nlanguage = \"rust\"\n").unwrap();
        assert!(minimal.ui.fonts.is_empty());
        assert!(
            minimal.debug.lines,
            "gameplay's debug lines are drawn unless switched off"
        );
        assert_eq!(minimal.debug.overlay_key, "F10");
        let set = Manifest::parse(
            "[project]\nname = \"x\"\nlanguage = \"rust\"\n\n[ui]\nfonts = [\"fonts/NotoSansJP.otf\", \"fonts/NotoSansSC.otf\"]\n\n[debug]\nlines = false\noverlay_key = \"Backquote\"\n",
        )
        .unwrap();
        assert_eq!(
            set.ui.fonts,
            ["fonts/NotoSansJP.otf", "fonts/NotoSansSC.otf"]
        );
        assert!(!set.debug.lines);
        assert_eq!(set.debug.overlay_key, "Backquote");
        // Fonts by locale (Phase 70b).
        let by_locale = Manifest::parse(
            "[project]\nname = \"x\"\nlanguage = \"rust\"\n\n[ui.locale_fonts]\nja = [\"fonts/JP.otf\"]\n\"zh-Hant\" = [\"fonts/TC.otf\"]\n",
        )
        .unwrap();
        assert_eq!(by_locale.ui.locale_fonts["ja"], ["fonts/JP.otf"]);
        assert_eq!(by_locale.ui.locale_fonts["zh-Hant"], ["fonts/TC.otf"]);
        assert!(!by_locale.ui.is_empty());
        assert!(
            Manifest::parse(
                "[project]\nname = \"x\"\nlanguage = \"rust\"\n[debug]\nline = false\n"
            )
            .is_err(),
            "a misspelt key is an error"
        );
    }

    #[test]
    fn net_section_parses_and_validates() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";
        let manifest = Manifest::parse(base).unwrap();
        assert_eq!(manifest.net, NetSection::default());
        assert_eq!(manifest.net.tick_rate, 60);
        assert_eq!(manifest.net.snapshot_rate, 30);
        assert_eq!(manifest.net.port, 7777);
        assert_eq!(manifest.net.max_clients, 16);

        let custom = Manifest::parse(&format!(
            "{base}[net]\ntick_rate = 30\nsnapshot_rate = 15\nport = 9000\nmax_clients = 4\n"
        ))
        .unwrap();
        assert_eq!(
            custom.net,
            NetSection {
                tick_rate: 30,
                snapshot_rate: 15,
                port: 9000,
                max_clients: 4,
                rejoin_grace: 30,
                voice_chat: false,
                host_migration: false,
            }
        );
        let migrating = Manifest::parse(&format!("{base}[net]\nhost_migration = true\n")).unwrap();
        assert!(migrating.net.host_migration);

        let error = Manifest::parse(&format!("{base}[net]\nsnapshot_rate = 90\n")).unwrap_err();
        assert!(error.contains("snapshot_rate"), "{error}");
        let error = Manifest::parse(&format!("{base}[net]\ntick_rate = 0\n")).unwrap_err();
        assert!(error.contains("tick_rate"), "{error}");
        let error = Manifest::parse(&format!("{base}[net]\nmax_clients = 0\n")).unwrap_err();
        assert!(error.contains("max_clients"), "{error}");
    }

    #[test]
    fn physics_layers_parse_and_save() {
        let text = "[project]\nname = \"g\"\nlanguage = \"rust\"\n\n[physics]\ndeterministic = true\n\n[physics.layers]\nnames = [\"player\", \"pickup\"]\nignore = [[\"player\", \"pickup\"]]\n";
        let mut manifest = Manifest::parse(text).unwrap();
        assert!(manifest.physics.deterministic);
        assert_eq!(manifest.physics.layers.names, ["player", "pickup"]);
        assert_eq!(
            manifest.physics.layers.ignore,
            [["player".to_owned(), "pickup".to_owned()]]
        );

        manifest.physics.layers.names.push("debris".into());
        manifest
            .physics
            .layers
            .ignore
            .push(["debris".into(), "debris".into()]);
        let saved = update_settings(text, &manifest).unwrap();
        assert_eq!(Manifest::parse(&saved).unwrap(), manifest);
        assert!(saved.contains("deterministic = true"), "{saved}");

        manifest.physics.layers = PhysicsLayersSection::default();
        let cleared = update_settings(&saved, &manifest).unwrap();
        assert!(!cleared.contains("layers"), "{cleared}");
        assert!(cleared.contains("deterministic = true"), "{cleared}");
        manifest.physics.deterministic = false;
        let plain = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";
        assert!(
            !update_settings(plain, &manifest)
                .unwrap()
                .contains("physics")
        );
    }

    #[test]
    fn saving_settings_keeps_comments_and_other_sections() {
        let text = "# My game\n[project]\nname = \"g\" # module name\nlanguage = \"cpp\"\n\n[game]\n# where to start\nscene = \"a.ron\"\ninput = \"input.ron\"\n";
        let mut manifest = Manifest::parse(text).unwrap();
        let game = manifest.game.as_mut().unwrap();
        game.scene = "levels/b.ron".into();
        game.input = None;
        manifest.window.title = Some("Great Game".into());
        manifest.window.vsync = false;

        let updated = update_settings(text, &manifest).unwrap();
        assert!(updated.contains("# My game"), "{updated}");
        assert!(updated.contains("# module name"), "{updated}");
        assert!(updated.contains("# where to start"), "{updated}");
        let reparsed = Manifest::parse(&updated).unwrap();
        assert_eq!(reparsed, manifest);

        // Default window settings don't add a section that wasn't there.
        let plain = Manifest::parse(text).unwrap();
        assert!(!update_settings(text, &plain).unwrap().contains("[window]"));
    }

    /// `[window] frame_generation` (Phase 22): off in files that never mention it, read where
    /// they do, and kept by the settings writer without being added to files that never
    /// asked for it.
    #[test]
    fn frame_generation_parses_and_round_trips() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n[window]\nwidth = 800\n";
        let manifest = Manifest::parse(base).unwrap();
        assert!(manifest.window.frame_generation.is_off(), "off by default");
        let saved = update_settings(base, &manifest).unwrap();
        assert!(!saved.contains("frame_generation"), "{saved}");

        let mut on = manifest.clone();
        on.window.frame_generation = FrameGenerationSetting::X2;
        let saved = update_settings(base, &on).unwrap();
        assert!(saved.contains("frame_generation = true"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), on);

        // Turned off again, the line stays and says so.
        let saved = update_settings(&saved, &manifest).unwrap();
        assert!(saved.contains("frame_generation = false"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), manifest);

        // More frames than two are named, and every name is read.
        for setting in FrameGenerationSetting::ALL {
            let source = format!("{base}frame_generation = \"{}\"\n", setting.name());
            let read = Manifest::parse(&source).unwrap();
            assert_eq!(read.window.frame_generation, setting);
            let saved = update_settings(base, &read).unwrap();
            assert_eq!(Manifest::parse(&saved).unwrap(), read, "{saved}");
        }
        let error = Manifest::parse(&format!("{base}frame_generation = \"7x\"\n")).unwrap_err();
        assert!(error.to_string().contains("dynamic"), "{error}");
    }

    /// `[window] low_latency`: off in files that never mention it, read where it is written,
    /// and written back only where it is not off or was already there.
    #[test]
    fn low_latency_parses_and_round_trips() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n[window]\nwidth = 800\n";
        let manifest = Manifest::parse(base).unwrap();
        assert_eq!(manifest.window.low_latency, LowLatencySetting::Off);
        let saved = update_settings(base, &manifest).unwrap();
        assert!(!saved.contains("low_latency"), "{saved}");

        for (text, setting) in [
            ("off", LowLatencySetting::Off),
            ("on", LowLatencySetting::On),
            ("boost", LowLatencySetting::Boost),
        ] {
            let source = format!("{base}low_latency = \"{text}\"\n");
            let read = Manifest::parse(&source).unwrap();
            assert_eq!(read.window.low_latency, setting);
            assert_eq!(setting.name(), text);
            let saved = update_settings(&source, &read).unwrap();
            assert!(
                saved.contains(&format!("low_latency = \"{text}\"")),
                "{saved}"
            );
        }
        assert!(Manifest::parse(&format!("{base}low_latency = \"ultra\"\n")).is_err());

        let mut boost = manifest.clone();
        boost.window.low_latency = LowLatencySetting::Boost;
        let saved = update_settings(base, &boost).unwrap();
        assert!(saved.contains("low_latency = \"boost\""), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), boost);
        // Turned off again, the line stays and says so.
        let saved = update_settings(&saved, &manifest).unwrap();
        assert!(saved.contains("low_latency = \"off\""), "{saved}");
    }

    /// `[window] pipelined_rendering` (Phase 23): on in files that never mention it, read where
    /// they do, and written back only where it is off or was there.
    #[test]
    fn pipelined_rendering_parses_and_round_trips() {
        let base = "[project]
name = \"g\"
language = \"rust\"
[window]
width = 800
";
        let manifest = Manifest::parse(base).unwrap();
        assert!(manifest.window.pipelined_rendering, "on by default");
        let saved = update_settings(base, &manifest).unwrap();
        assert!(!saved.contains("pipelined_rendering"), "{saved}");

        let mut off = manifest.clone();
        off.window.pipelined_rendering = false;
        let saved = update_settings(base, &off).unwrap();
        assert!(saved.contains("pipelined_rendering = false"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), off);

        // Turned on again, the line stays and says so.
        let saved = update_settings(&saved, &manifest).unwrap();
        assert!(saved.contains("pipelined_rendering = true"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), manifest);
    }

    /// `[window] backend` (Phase 28c): `auto` unless a file says otherwise, `d3d12` read as
    /// `dx12`, anything else refused, and written back only where it is not `auto` or was there.
    #[test]
    fn backend_parses_and_round_trips() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n[window]\nwidth = 800\n";
        let manifest = Manifest::parse(base).unwrap();
        assert_eq!(manifest.window.backend, GraphicsBackend::Auto);
        assert!(
            !update_settings(base, &manifest)
                .unwrap()
                .contains("backend")
        );
        for (text, backend) in [
            ("vulkan", GraphicsBackend::Vulkan),
            ("dx12", GraphicsBackend::Dx12),
            ("d3d12", GraphicsBackend::Dx12),
            ("auto", GraphicsBackend::Auto),
        ] {
            let file = format!("{base}backend = \"{text}\"\n");
            assert_eq!(
                Manifest::parse(&file).unwrap().window.backend,
                backend,
                "{text}"
            );
        }
        assert!(Manifest::parse(&format!("{base}backend = \"metal\"\n")).is_err());
        let mut d3d12 = manifest.clone();
        d3d12.window.backend = GraphicsBackend::Dx12;
        let saved = update_settings(base, &d3d12).unwrap();
        assert!(saved.contains("backend = \"dx12\""), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), d3d12);
        let saved = update_settings(&saved, &manifest).unwrap();
        assert!(saved.contains("backend = \"auto\""), "{saved}");
    }

    /// `[window] mode` and `monitor` (ABI 1.20): windowed on no monitor in particular unless a
    /// file says otherwise, `exclusive_fullscreen` read as `fullscreen`, anything else refused,
    /// and written back only where it is not the default or was there.
    #[test]
    fn window_mode_parses_and_round_trips() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n[window]\nwidth = 800\n";
        let manifest = Manifest::parse(base).unwrap();
        assert_eq!(manifest.window.mode, WindowModeSetting::Windowed);
        assert_eq!(manifest.window.monitor, None);
        let saved = update_settings(base, &manifest).unwrap();
        assert!(
            !saved.contains("mode") && !saved.contains("monitor"),
            "{saved}"
        );
        for (text, mode) in [
            ("windowed", WindowModeSetting::Windowed),
            ("borderless_window", WindowModeSetting::BorderlessWindow),
            (
                "borderless_fullscreen",
                WindowModeSetting::BorderlessFullscreen,
            ),
            ("fullscreen", WindowModeSetting::Fullscreen),
            ("exclusive_fullscreen", WindowModeSetting::Fullscreen),
        ] {
            let file = format!("{base}mode = \"{text}\"\nmonitor = 1\n");
            let parsed = Manifest::parse(&file).unwrap();
            assert_eq!(parsed.window.mode, mode, "{text}");
            assert_eq!(parsed.window.monitor, Some(1), "{text}");
        }
        assert!(Manifest::parse(&format!("{base}mode = \"borderless\"\n")).is_err());
        assert!(Manifest::parse(&format!("{base}monitor = -1\n")).is_err());
        let mut borderless = manifest.clone();
        borderless.window.mode = WindowModeSetting::BorderlessFullscreen;
        borderless.window.monitor = Some(2);
        let saved = update_settings(base, &borderless).unwrap();
        assert!(
            saved.contains("mode = \"borderless_fullscreen\""),
            "{saved}"
        );
        assert!(saved.contains("monitor = 2"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), borderless);
        let saved = update_settings(&saved, &manifest).unwrap();
        assert!(saved.contains("mode = \"windowed\""), "{saved}");
        assert!(!saved.contains("monitor"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), manifest);
    }

    /// `[project] dlss_project_id`: optional, GUID-like when present, and every id
    /// [`new_dlss_project_id`] makes is one, different each time.
    #[test]
    fn dlss_project_id_parses_and_is_checked() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";
        assert_eq!(Manifest::parse(base).unwrap().project.dlss_project_id, None);

        let id = "a0f57b54-1daf-4934-90ae-c4035c19df04";
        let named =
            format!("[project]\nname = \"g\"\nlanguage = \"rust\"\ndlss_project_id = \"{id}\"\n");
        assert_eq!(
            Manifest::parse(&named)
                .unwrap()
                .project
                .dlss_project_id
                .as_deref(),
            Some(id)
        );

        for bad in [
            "",
            "a0f57b54",
            "a0f57b54-1daf-4934-90ae-c4035c19df0g",
            "{a0f57b54-1daf-4934-90ae-c4035c19df04}",
        ] {
            let text = format!(
                "[project]\nname = \"g\"\nlanguage = \"rust\"\ndlss_project_id = \"{bad}\"\n"
            );
            let error = Manifest::parse(&text).unwrap_err();
            assert!(error.contains("dlss_project_id"), "{bad}: {error}");
        }

        let first = new_dlss_project_id();
        let second = new_dlss_project_id();
        assert!(is_dlss_project_id(&first), "{first}");
        assert!(is_dlss_project_id(&second), "{second}");
        assert_ne!(first, second);
        assert_eq!(&first[14..15], "4", "a version-4 UUID: {first}");
    }

    /// `[window] dynamic_resolution` (Phase 22h): off in files that never mention it, `true`
    /// or a table where they do, bad numbers refused, and the settings writer adds it only
    /// where it is on and leaves a spelling alone that still says the same.
    #[test]
    fn dynamic_resolution_parses_and_round_trips() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n[window]\nwidth = 800\n";
        let manifest = Manifest::parse(base).unwrap();
        assert!(
            manifest.window.dynamic_resolution.is_default(),
            "off by default"
        );
        let saved = update_settings(base, &manifest).unwrap();
        assert!(!saved.contains("dynamic_resolution"), "{saved}");

        let with = |value: &str| format!("{base}dynamic_resolution = {value}\n");
        let on = Manifest::parse(&with("true"))
            .unwrap()
            .window
            .dynamic_resolution;
        assert_eq!(
            on,
            DynamicResolutionSetting {
                enabled: true,
                ..Default::default()
            }
        );
        assert!(
            !Manifest::parse(&with("false"))
                .unwrap()
                .window
                .dynamic_resolution
                .enabled
        );
        let table = Manifest::parse(&with("{ budget_ms = 8.3, min = 0.7 }"))
            .unwrap()
            .window
            .dynamic_resolution;
        assert_eq!(
            (table.enabled, table.budget_ms, table.min, table.max),
            (true, 8.3, 0.7, 1.0)
        );
        let off = Manifest::parse(&with("{ enabled = false, budget_ms = 8.3 }"))
            .unwrap()
            .window
            .dynamic_resolution;
        assert!(!off.enabled && off.budget_ms == 8.3);
        for bad in [
            "{ budget_ms = 0.0 }",
            "{ min = 0.1 }",
            "{ min = 0.9, max = 0.8 }",
            "{ budget = 16.6 }",
            "\"yes\"",
        ] {
            assert!(Manifest::parse(&with(bad)).is_err(), "{bad} was taken");
        }

        // Untouched where it says the same, spelling and all.
        let spelled = with("true");
        let manifest = Manifest::parse(&spelled).unwrap();
        let saved = update_settings(&spelled, &manifest).unwrap();
        assert!(
            saved.contains(
                "dynamic_resolution = true
"
            ),
            "{saved}"
        );

        // Changed: the numbers, shortest spelling; off again with other numbers keeps them.
        let mut changed = manifest.clone();
        changed.window.dynamic_resolution.budget_ms = 8.3;
        let saved = update_settings(&spelled, &changed).unwrap();
        assert!(
            saved.contains("dynamic_resolution = { budget_ms = 8.3, min = 0.5, max = 1.0 }"),
            "{saved}"
        );
        assert_eq!(Manifest::parse(&saved).unwrap(), changed);
        changed.window.dynamic_resolution.enabled = false;
        let saved = update_settings(&saved, &changed).unwrap();
        assert!(saved.contains("enabled = false"), "{saved}");
        assert_eq!(Manifest::parse(&saved).unwrap(), changed);
        // Off with the default numbers is written as false.
        let saved = update_settings(&saved, &Manifest::parse(base).unwrap()).unwrap();
        assert!(saved.contains("dynamic_resolution = false"), "{saved}");
    }

    #[test]
    fn graph_modules_parse_and_validate() {
        let base = "[project]\nname = \"g\"\nlanguage = \"rust\"\n";
        assert!(Manifest::parse(base).unwrap().graphs.is_empty());

        let text = format!(
            "{base}[[graphs]]\nname = \"doors\"\ndir = \"../assets/graphs\"\n[[graphs]]\nname = \"ai\"\ndir = \"ai\"\n"
        );
        let manifest = Manifest::parse(&text).unwrap();
        assert_eq!(
            manifest.graphs,
            [
                GraphModuleSection {
                    name: "doors".into(),
                    dir: "../assets/graphs".into(),
                },
                GraphModuleSection {
                    name: "ai".into(),
                    dir: "ai".into(),
                },
            ]
        );
        let project = Project {
            dir: PathBuf::from("/game"),
            manifest: manifest.clone(),
        };
        assert_eq!(
            project.graph_modules(),
            [
                (
                    "doors".to_owned(),
                    Path::new("/game").join("../assets/graphs")
                ),
                ("ai".to_owned(), Path::new("/game").join("ai")),
            ]
        );
        // Saving settings keeps them.
        let saved = update_settings(&text, &manifest).unwrap();
        assert_eq!(Manifest::parse(&saved).unwrap(), manifest);

        for (bad, needle) in [
            ("[[graphs]]\nname = \"a-b\"\ndir = \"x\"\n", "letters"),
            ("[[graphs]]\nname = \"g\"\ndir = \"x\"\n", "project's name"),
            (
                "[[graphs]]\nname = \"a\"\ndir = \"x\"\n[[graphs]]\nname = \"a\"\ndir = \"y\"\n",
                "twice",
            ),
            ("[[graphs]]\nname = \"a\"\ndir = \"\"\n", "no `dir`"),
        ] {
            let error = Manifest::parse(&format!("{base}{bad}")).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
        assert!(
            Manifest::parse(&format!("{base}[[graphs]]\nname = \"a\"\n")).is_err(),
            "the directory is required"
        );

        // A graph project has no library: its graph module may take the project's name, and
        // it needs at least one.
        let graph = "[project]\nname = \"g\"\nlanguage = \"graph\"\n";
        let only = Manifest::parse(&format!(
            "{graph}[[graphs]]\nname = \"g\"\ndir = \"graphs\"\n"
        ))
        .unwrap();
        assert_eq!(only.project.language, Language::Graph);
        let error = Manifest::parse(graph).unwrap_err();
        assert!(error.contains("[[graphs]]"), "{error}");
    }

    #[test]
    fn identifiers() {
        assert!(is_identifier("my_game2"));
        assert!(!is_identifier("2game"));
        assert!(!is_identifier("my-game"));
        assert!(!is_identifier(""));
    }

    #[test]
    fn relative_paths_use_forward_slashes() {
        let base = Path::new("/game");
        assert_eq!(
            relative_to(&base.join("textures").join("grid.png"), base).as_deref(),
            Some("textures/grid.png")
        );
        assert_eq!(relative_to(Path::new("/elsewhere/x.png"), base), None);
    }
}
