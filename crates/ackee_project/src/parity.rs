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
//! orchestrate = true        # also samples/blaster_orch; requires the Orchestrate compiler
//! ```
//!
//! `ackee parity` (and `scripts/ci-local.sh parity`) runs each sample in the player for both
//! languages and requires byte-identical screenshots and reports; the engine's tests simulate
//! the samples that have a replay. Adding a sample to the table adds it to both.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The languages every parity sample is written in, as project directory suffixes.
pub const LANGUAGES: [&str; 2] = ["cpp", "rust"];
/// The suffix of a sample's graph-only project (`graph = true`).
pub const GRAPH: &str = "graph";
/// The suffix of a sample's Orchestrate project (`orchestrate = true`).
pub const ORCHESTRATE: &str = "orch";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParityTable {
    #[serde(rename = "sample")]
    pub samples: Vec<ParitySample>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParitySample {
    /// `samples/<name>_cpp` and `samples/<name>_rust`.
    pub name: String,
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
    /// Also compare `samples/<name>_orch`. Requires the Orchestrate compiler;
    /// dynamic packaging is supported, static linking is not.
    #[serde(default)]
    pub orchestrate: bool,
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
    /// Project suffixes to compare, including optional graph/Orchestrate versions.
    /// The first is the reference the others must match.
    pub fn languages(&self) -> Vec<&'static str> {
        let mut languages = LANGUAGES.to_vec();
        if self.graph {
            languages.push(GRAPH);
        }
        if self.orchestrate {
            languages.push(ORCHESTRATE);
        }
        languages
    }

    /// The project directory for one language.
    pub fn project_dir(&self, samples: &Path, language: &str) -> PathBuf {
        samples.join(format!("{}_{language}", self.name))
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
        let all = ParityTable::parse(
            "[[sample]]\nname = \"spinner\"\nframes = 45\ngraph = true\norchestrate = true\n",
        )
        .unwrap();
        assert_eq!(all.samples[0].languages(), ["cpp", "rust", "graph", "orch"]);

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
