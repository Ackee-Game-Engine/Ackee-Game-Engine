//! `ackee.toml` project files.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Cpp,
    Rust,
}

impl Language {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cpp => "C++",
            Self::Rust => "Rust",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub project: ProjectSection,
    #[serde(default)]
    pub demo: DemoSection,
    /// A scene-based game (Phase 3): `ackee run` loads this scene instead of the demo cube.
    pub game: Option<GameSection>,
}

#[derive(Debug, Deserialize)]
pub struct GameSection {
    /// Startup scene, relative to the project directory.
    pub scene: String,
    /// Input map, relative to the project directory.
    pub input: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectSection {
    /// Module name; component types are addressed as `name.Type`.
    pub name: String,
    pub language: Language,
}

/// Phase 2 stand-in for scenes: components the player attaches to its demo cube.
#[derive(Debug, Default, Deserialize)]
pub struct DemoSection {
    #[serde(default)]
    pub components: Vec<String>,
}

#[derive(Debug)]
pub struct Project {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Project {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let dir = crate::paths::normalize(dir)
            .map_err(|e| format!("project directory `{}`: {e}", dir.display()))?;
        let path = dir.join("ackee.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "cannot read `{}`: {e} (is this an Ackee project?)",
                path.display()
            )
        })?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| format!("invalid `{}`: {e}", path.display()))?;
        if !is_identifier(&manifest.project.name) {
            return Err(format!(
                "project name `{}` in `{}` may only use letters, digits and `_`",
                manifest.project.name,
                path.display()
            ));
        }
        Ok(Self { dir, manifest })
    }
}

pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest() {
        let manifest: Manifest = toml::from_str(
            "[project]\nname = \"spinner_cpp\"\nlanguage = \"cpp\"\n[demo]\ncomponents = [\"Spinner\"]\n",
        )
        .unwrap();
        assert_eq!(manifest.project.language, Language::Cpp);
        assert_eq!(manifest.demo.components, ["Spinner"]);
        let minimal: Manifest =
            toml::from_str("[project]\nname = \"x\"\nlanguage = \"rust\"\n").unwrap();
        assert!(minimal.demo.components.is_empty());
        assert!(minimal.game.is_none());
        let game: Manifest = toml::from_str(
            "[project]
name = \"g\"
language = \"rust\"
[game]
scene = \"assets/level.ron\"
",
        )
        .unwrap();
        assert_eq!(game.game.unwrap().scene, "assets/level.ron");
    }

    #[test]
    fn identifiers() {
        assert!(is_identifier("my_game2"));
        assert!(!is_identifier("2game"));
        assert!(!is_identifier("my-game"));
        assert!(!is_identifier(""));
    }
}
