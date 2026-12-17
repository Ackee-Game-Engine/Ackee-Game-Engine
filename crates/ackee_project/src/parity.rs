//! The parity table (`samples/parity.toml`): every sample that exists in both languages, and
//! how to check that the C++ and Rust versions behave identically.
//!
//! ```toml
//! [[sample]]
//! name = "blaster"          # samples/blaster_cpp and samples/blaster_rust
//! frames = 600              # frames to run for screenshots and reports
//! replay = "blaster_assets/replays/play.ron"   # recorded input, relative to samples/
//! simulate_frames = 900     # headless simulation in the engine's tests (needs a replay)
//! package = true            # also package both and compare the packaged runs
//! static = true             # also package both with the module linked in, and compare
//! graph = true              # also samples/blaster_graph, a graph-only project
//!
//! [[sample]]
//! name = "villa_fsr"        # a row of its own, in the output's file names
//! sample = "villa"          # ...running samples/villa_cpp and samples/villa_rust
//! frames = 420
//! graphics = { anti_aliasing = 3, upscaler_quality = 1 }   # set by name before frame one
//! ```
//!
//! `ackee parity` (and `scripts/ci-local.sh parity`) runs each sample in the player for both
//! languages and requires byte-identical screenshots and reports; the engine's tests simulate
//! the samples that have a replay. Adding a sample to the table adds it to both.
//!
//! A row with `graphics` runs the projects of the sample it names with `sample`, with those
//! graphics settings in force from the first frame: the settings gameplay reads and writes by
//! name (ABI 1.11), handed to every run in [`GRAPHICS_ENV`] and laid in by the engine where an
//! options menu's choices go. That is how a renderer mode the scenes do not ask for themselves
//! -- an upscaler, most of all -- is held to the same byte-for-byte parity.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The languages every parity sample is written in, as project directory suffixes.
pub const LANGUAGES: [&str; 2] = ["cpp", "rust"];
/// The suffix of a sample's graph-only project (`graph = true`).
pub const GRAPH: &str = "graph";

/// The environment variable a parity row's `graphics` reach a run in, as
/// `name=value,name=value`. `ackee_engine::render_volumes` reads it (under the same name) and
/// lays the settings over the scene before the first frame is drawn.
pub const GRAPHICS_ENV: &str = "ACKEE_GRAPHICS";

/// The graphics settings a parity row may set, and the values each takes: the names gameplay
/// sets by name that are blended over the scene (`GraphicsOverrides`), and `render_scale` and
/// `dlss_model`, which go to the renderer. `dynamic_gi` is left out because by name it also
/// switches the voxel clipmap, which only gameplay's own call does.
pub const GRAPHICS_SETTINGS: [(&str, GraphicsRange); 17] = [
    ("anti_aliasing", GraphicsRange::Index(4)),
    ("upscaler_quality", GraphicsRange::Index(4)),
    ("sharpness", GraphicsRange::Between(0.0, 1.0)),
    ("ray_reconstruction", GraphicsRange::Switch),
    ("reflections", GraphicsRange::Switch),
    ("ray_traced_reflections", GraphicsRange::Switch),
    ("reflection_resolution", GraphicsRange::Switch),
    ("ambient_occlusion", GraphicsRange::Switch),
    ("bloom", GraphicsRange::Between(0.0, f32::MAX)),
    ("tonemapping", GraphicsRange::Switch),
    ("exposure", GraphicsRange::Between(0.0, f32::MAX)),
    ("toon", GraphicsRange::Switch),
    ("outline", GraphicsRange::Switch),
    ("render_scale", GraphicsRange::Between(0.25, 2.0)),
    ("dlss_model", GraphicsRange::Index(2)),
    // Texture streaming's budget in MiB (Phase 28i), in force before the first scene loads.
    (
        "texture_budget_mb",
        GraphicsRange::Between(0.0, 1_048_576.0),
    ),
    // How far out terrains keep their finer levels, in force from the first frame.
    ("terrain_detail", GraphicsRange::Between(2.0, 16.0)),
];

/// What a graphics setting by name accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GraphicsRange {
    /// 0 or 1.
    Switch,
    /// A whole number from 0 to this.
    Index(u8),
    /// A number in this range, ends included.
    Between(f32, f32),
}

impl GraphicsRange {
    /// Whether `value` is one this setting takes.
    pub fn accepts(self, value: f32) -> bool {
        match self {
            Self::Switch => value == 0.0 || value == 1.0,
            Self::Index(last) => value.fract() == 0.0 && (0.0..=f32::from(last)).contains(&value),
            Self::Between(low, high) => (low..=high).contains(&value),
        }
    }
}

/// Why a graphics setting by name cannot be handed to a run, or `None` when it can.
pub fn graphics_setting_error(name: &str, value: f32) -> Option<String> {
    match GRAPHICS_SETTINGS.iter().find(|(known, _)| *known == name) {
        None => Some(format!(
            "`{name}` is not a graphics setting a run can be given; the names are {}",
            GRAPHICS_SETTINGS
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(", ")
        )),
        Some((_, range)) if !range.accepts(value) => {
            Some(format!("`{name}` cannot be {value} ({range:?})"))
        }
        Some(_) => None,
    }
}

/// `graphics` as [`GRAPHICS_ENV`] carries it: `name=value` pairs, comma-separated, in name
/// order. Rust writes the shortest text that reads back as the same `f32`, so the engine gets
/// exactly the number the table has.
pub fn graphics_env_value(graphics: &BTreeMap<String, f32>) -> String {
    graphics
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParityTable {
    #[serde(rename = "sample")]
    pub samples: Vec<ParitySample>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParitySample {
    /// The row's name: what `ackee parity <name>` selects and what the files it writes are
    /// called. Also the projects it runs, `samples/<name>_cpp` and `samples/<name>_rust`,
    /// unless `sample` names others.
    pub name: String,
    /// The projects to run, `samples/<sample>_cpp` and so on, when they are not the row's
    /// name: a second row over the same sample, with other `graphics`.
    pub sample: Option<String>,
    /// Frames the player runs before taking the screenshot and writing the report.
    pub frames: u64,
    /// Recorded input, relative to the samples directory.
    pub replay: Option<String>,
    /// Frames the engine tests simulate headless. Needs `replay`.
    pub simulate_frames: Option<u64>,
    /// Also package both languages and compare packaged runs with the dynamic ones.
    #[serde(default)]
    pub package: bool,
    /// Also package both languages with the module linked into the player
    /// (`ackee package --static`) and compare those runs too.
    #[serde(default, rename = "static")]
    pub static_link: bool,
    /// The sample also exists as `samples/<name>_graph`, written in graphs alone, and must
    /// match too (dynamic and packaged; graphs are never linked in).
    #[serde(default)]
    pub graph: bool,
    /// Graphics settings by name, in force from the first frame of every run of the row (see
    /// [`GRAPHICS_SETTINGS`] for the names). Empty leaves the scene's own.
    #[serde(default)]
    pub graphics: BTreeMap<String, f32>,
}

impl ParityTable {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let table: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        for sample in &table.samples {
            if !crate::is_identifier(&sample.name) {
                return Err(format!("`{}` is not a valid sample name", sample.name));
            }
            if let Some(projects) = &sample.sample
                && !crate::is_identifier(projects)
            {
                return Err(format!(
                    "`{}`: `{projects}` is not a valid sample name",
                    sample.name
                ));
            }
            for (name, value) in &sample.graphics {
                if let Some(error) = graphics_setting_error(name, *value) {
                    return Err(format!("`{}`: {error}", sample.name));
                }
            }
            if sample.simulate_frames.is_some() && sample.replay.is_none() {
                return Err(format!("`{}`: simulate_frames needs a replay", sample.name));
            }
            if table
                .samples
                .iter()
                .filter(|s| s.name == sample.name)
                .count()
                > 1
            {
                return Err(format!("`{}` is listed twice", sample.name));
            }
        }
        Ok(table)
    }
}

impl ParitySample {
    /// The project directory suffixes to compare: `cpp`, `rust`, and `graph` when the sample
    /// has a graph version. The first is the reference the others must match.
    pub fn languages(&self) -> Vec<&'static str> {
        let mut languages = LANGUAGES.to_vec();
        if self.graph {
            languages.push(GRAPH);
        }
        languages
    }

    /// The name the row's projects go by: `sample`, or the row's own name.
    pub fn project_name(&self) -> &str {
        self.sample.as_deref().unwrap_or(&self.name)
    }

    /// The project directory for one language.
    pub fn project_dir(&self, samples: &Path, language: &str) -> PathBuf {
        samples.join(format!("{}_{language}", self.project_name()))
    }

    /// The row's graphics settings as [`GRAPHICS_ENV`] carries them, or `None` without any.
    pub fn graphics_env(&self) -> Option<String> {
        (!self.graphics.is_empty()).then(|| graphics_env_value(&self.graphics))
    }

    pub fn replay_path(&self, samples: &Path) -> Option<PathBuf> {
        self.replay.as_ref().map(|replay| samples.join(replay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_the_table() {
        let table = ParityTable::parse(
            "[[sample]]\nname = \"spinner\"\nframes = 45\n\n[[sample]]\nname = \"blaster\"\nframes = 600\nreplay = \"blaster_assets/replays/play.ron\"\nsimulate_frames = 900\npackage = true\n",
        )
        .unwrap();
        assert_eq!(table.samples.len(), 2);
        assert!(!table.samples[0].package && table.samples[0].replay.is_none());
        let blaster = &table.samples[1];
        assert_eq!(
            blaster.project_dir(Path::new("samples"), "cpp"),
            Path::new("samples").join("blaster_cpp")
        );
        assert_eq!(blaster.simulate_frames, Some(900));
        assert_eq!(blaster.languages(), ["cpp", "rust"]);
        let graph = ParityTable::parse(
            "[[sample]]
name = \"demo\"
frames = 1
graph = true
",
        )
        .unwrap();
        assert_eq!(graph.samples[0].languages(), ["cpp", "rust", "graph"]);

        let error = |text| ParityTable::parse(text).unwrap_err();
        assert!(
            error("[[sample]]\nname = \"x\"\nframes = 1\nsimulate_frames = 2\n")
                .contains("needs a replay")
        );
        assert!(
            error("[[sample]]\nname = \"x\"\nframes = 1\n[[sample]]\nname = \"x\"\nframes = 1\n")
                .contains("twice")
        );
        assert!(
            error("[[sample]]\nname = \"x\"\nframes = 1\nspeed = 2\n").contains("unknown field")
        );
        assert!(error("[[sample]]\nname = \"bad-name\"\nframes = 1\n").contains("not a valid"));
    }

    /// A row over another row's projects, with graphics settings: its own name, the other's
    /// directories, and settings checked against what the engine takes by name.
    #[test]
    fn rows_with_graphics_run_another_rows_projects() {
        let table = ParityTable::parse(
            "[[sample]]
name = \"villa\"
frames = 1

[[sample]]
name = \"villa_fsr\"
sample = \"villa\"
frames = 1
graphics = { upscaler_quality = 1, anti_aliasing = 3, sharpness = 0.25 }
",
        )
        .unwrap();
        let [plain, fsr] = table.samples.as_slice() else {
            panic!("two rows");
        };
        assert_eq!(plain.project_name(), "villa");
        assert_eq!(plain.graphics_env(), None);
        assert_eq!(fsr.project_name(), "villa");
        assert_eq!(
            fsr.project_dir(Path::new("samples"), "rust"),
            Path::new("samples").join("villa_rust")
        );
        assert_eq!(
            fsr.graphics_env().as_deref(),
            Some("anti_aliasing=3,sharpness=0.25,upscaler_quality=1"),
            "in name order, whatever order the table wrote them in"
        );

        let error = |graphics: &str| {
            ParityTable::parse(&format!(
                "[[sample]]\nname = \"x\"\nframes = 1\ngraphics = {{ {graphics} }}\n"
            ))
            .unwrap_err()
        };
        assert!(error("anti_aliasng = 3").contains("not a graphics setting"));
        assert!(error("anti_aliasing = 5").contains("cannot be 5"));
        assert!(error("anti_aliasing = 2.5").contains("cannot be 2.5"));
        assert!(error("sharpness = 1.5").contains("cannot be 1.5"));
        assert!(error("reflections = 2").contains("cannot be 2"));
        assert!(error("dynamic_gi = 1").contains("not a graphics setting"));
        assert!(
            ParityTable::parse("[[sample]]\nname = \"x\"\nsample = \"a-b\"\nframes = 1\n")
                .unwrap_err()
                .contains("not a valid sample name")
        );
    }

    #[test]
    fn the_repository_table_lists_existing_samples() {
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        let table = ParityTable::load(&samples.join("parity.toml")).unwrap();
        assert!(!table.samples.is_empty());
        for sample in &table.samples {
            for language in sample.languages() {
                let dir = sample.project_dir(&samples, language);
                assert!(
                    dir.join("ackee.toml").is_file(),
                    "missing {}",
                    dir.display()
                );
            }
            if let Some(replay) = sample.replay_path(&samples) {
                assert!(replay.is_file(), "missing {}", replay.display());
            }
        }
    }
}
