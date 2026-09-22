//! `ackee.toml` project files, shared by the `ackee` command-line tool and the editor.
//!
//! ```toml
//! [project]
//! name = "demo_rust"
//! language = "rust"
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
//!
//! # Graph modules, loaded after the project's module in this order.
//! [[graphs]]
//! name = "doors"
//! dir = "../demo_assets/graphs"
//!
//! # An OrchestrateLang scripting layer: `ackee build` compiles it into the module
//! # `demo_rust_orch`, loaded after the project's module and before the graph modules.
//! [orchestrate]
//! entry = "scripts/main.orch"
//! ```

pub mod launcher;
pub mod parity;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Cpp,
    Rust,
    /// Gameplay in graphs alone: no module library, just `[[graphs]]`.
    Graph,
    /// Gameplay in OrchestrateLang: `ackee build` compiles the `[orchestrate]` entry into the
    /// project's module.
    Orchestrate,
}

impl Language {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cpp => "C++",
            Self::Rust => "Rust",
            Self::Graph => "Graph",
            Self::Orchestrate => "OrchestrateLang",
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
    #[serde(default)]
    pub engine: EngineSection,
    #[serde(default)]
    pub physics: PhysicsSection,
    #[serde(default)]
    pub net: NetSection,
    #[serde(default)]
    pub cook: CookSection,
    #[serde(default)]
    pub mcp: McpSection,
    /// `[[graphs]]`: directories of graph assets loaded as modules after the project's
    /// module, in order.
    #[serde(default)]
    pub graphs: Vec<GraphModuleSection>,
    /// `[orchestrate]`: the project's OrchestrateLang program. In an `orchestrate` project it
    /// is the project's module (the section may be left out to use the default entry); in any
    /// other project it is a scripting layer built into a second module.
    pub orchestrate: Option<OrchestrateSection>,
}

/// An OrchestrateLang program (`[orchestrate]` in `ackee.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrchestrateSection {
    /// The entry file, relative to the project directory.
    #[serde(default = "OrchestrateSection::default_entry")]
    pub entry: String,
    /// Force Tokio's IO driver on. Off (the default) the module enables it exactly when the
    /// compiled program declares something that starts a child process -- a landline or a
    /// secret serverlet, in the entry file or an imported module -- and leaves it off
    /// otherwise, which is much cheaper per tick.
    #[serde(default = "OrchestrateSection::default_io_driver")]
    pub io_driver: bool,
}

impl OrchestrateSection {
    pub const DEFAULT_ENTRY: &str = "scripts/main.orch";

    fn default_entry() -> String {
        Self::DEFAULT_ENTRY.into()
    }

    fn default_io_driver() -> bool {
        false
    }
}

impl Default for OrchestrateSection {
    fn default() -> Self {
        Self {
            entry: Self::default_entry(),
            io_driver: false,
        }
    }
}

/// The suffix of the module an OrchestrateLang layer builds into (`<project>_orch`).
pub const ORCHESTRATE_LAYER_SUFFIX: &str = "_orch";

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
}

impl Default for CookSection {
    fn default() -> Self {
        Self {
            compress_textures: true,
            quantize_meshes: true,
            compress_animations: false,
        }
    }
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
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetSection {
    pub tick_rate: u32,
    pub snapshot_rate: u32,
    pub port: u16,
    pub max_clients: u32,
}

impl Default for NetSection {
    fn default() -> Self {
        Self {
            tick_rate: 60,
            snapshot_rate: 30,
            port: 7777,
            max_clients: 16,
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
/// the source tree, `build` runs the compiler and the packager, `run` runs the game, and
/// `live` drives an editor someone has open. The default is everything but `live`, so a
/// server never takes hold of a window unless the project says it may. `--allow` on the
/// command line replaces whatever this says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct McpSection {
    pub allow: Vec<String>,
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
        }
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

    /// The OrchestrateLang module to build, if any: its module name and entry file. It is the
    /// project's module in an `orchestrate` project, and `<project>_orch` for a layer.
    pub fn orchestrate_module(&self) -> Option<(String, PathBuf)> {
        let name = &self.manifest.project.name;
        let (module, section) = match (&self.manifest.project.language, &self.manifest.orchestrate)
        {
            (Language::Orchestrate, section) => (name.clone(), section.clone().unwrap_or_default()),
            (_, Some(section)) => (format!("{name}{ORCHESTRATE_LAYER_SUFFIX}"), section.clone()),
            (_, None) => return None,
        };
        Some((module, self.dir.join(section.entry)))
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
        manifest.net.validate()?;
        if manifest.project.language == Language::Graph {
            if manifest.graphs.is_empty() {
                return Err("a graph project lists its graph modules under [[graphs]]".into());
            }
            // No module library claims the project's name, so a graph module may.
            validate_graph_modules(&manifest.graphs, None)?;
        } else {
            validate_graph_modules(&manifest.graphs, Some(&manifest.project.name))?;
        }
        if let Some(section) = &manifest.orchestrate
            && !section.entry.ends_with(".orch")
        {
            return Err(format!(
                "[orchestrate] entry `{}` must name an `.orch` file",
                section.entry
            ));
        }
        if manifest.orchestrate.is_some() && manifest.project.language != Language::Orchestrate {
            let layer = format!("{}{ORCHESTRATE_LAYER_SUFFIX}", manifest.project.name);
            if manifest.graphs.iter().any(|graph| graph.name == layer) {
                return Err(format!(
                    "graph module `{layer}` has the name of the project's OrchestrateLang module; module names must differ"
                ));
            }
        }
        Ok(manifest)
    }
}

/// Rewrites the `[game]`, `[physics.layers]` and `[window]` sections of a manifest's text.
pub fn update_settings(text: &str, manifest: &Manifest) -> Result<String, String> {
    use toml_edit::{DocumentMut, Item, Table, value};

    let mut document: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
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
            }
        );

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
    fn orchestrate_projects_and_layers_parse_and_validate() {
        assert!(!OrchestrateSection::default().io_driver);
        for (section, expected) in [
            ("[orchestrate]", false),
            ("[orchestrate]\nio_driver = true", true),
            ("[orchestrate]\nio_driver = false", false),
        ] {
            let manifest = Manifest::parse(&format!(
                "[project]\nname = \"io_test\"\nlanguage = \"orchestrate\"\n{section}\n"
            ))
            .unwrap();
            assert_eq!(manifest.orchestrate.unwrap().io_driver, expected);
        }
        // An OrchestrateLang project may leave the section out and use the default entry.
        let standalone =
            Manifest::parse("[project]\nname = \"quests\"\nlanguage = \"orchestrate\"\n").unwrap();
        assert_eq!(standalone.project.language, Language::Orchestrate);
        assert_eq!(Language::Orchestrate.display_name(), "OrchestrateLang");
        let project = Project {
            dir: PathBuf::from("/game"),
            manifest: standalone,
        };
        assert_eq!(
            project.orchestrate_module(),
            Some((
                "quests".to_owned(),
                Path::new("/game").join(OrchestrateSection::DEFAULT_ENTRY)
            ))
        );

        // In any other project the section is a layer built into `<project>_orch`.
        let layer = Manifest::parse(
            "[project]\nname = \"arena\"\nlanguage = \"rust\"\n[orchestrate]\nentry = \"logic/game.orch\"\n",
        )
        .unwrap();
        let project = Project {
            dir: PathBuf::from("/game"),
            manifest: layer,
        };
        assert_eq!(
            project.orchestrate_module(),
            Some((
                "arena_orch".to_owned(),
                Path::new("/game").join("logic/game.orch")
            ))
        );
        let plain = Manifest::parse("[project]\nname = \"arena\"\nlanguage = \"cpp\"\n").unwrap();
        let project = Project {
            dir: PathBuf::from("/game"),
            manifest: plain,
        };
        assert_eq!(project.orchestrate_module(), None);

        let base = "[project]\nname = \"arena\"\nlanguage = \"rust\"\n";
        for (bad, needle) in [
            ("[orchestrate]\nentry = \"main.txt\"\n", "`.orch` file"),
            ("[orchestrate]\nfile = \"main.orch\"\n", "unknown field"),
            (
                "[orchestrate]\n[[graphs]]\nname = \"arena_orch\"\ndir = \"graphs\"\n",
                "OrchestrateLang module",
            ),
        ] {
            let error = Manifest::parse(&format!("{base}{bad}")).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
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
