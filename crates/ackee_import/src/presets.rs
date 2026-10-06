//! Import presets: named settings for what one tool exports (`*.importpreset.ron`).
//!
//! Studios mostly do not use the engine's own tools to make their assets — they use Maya,
//! 3ds Max, ZBrush, Substance Painter, Marmoset Toolbag and Houdini — and every one of them
//! exports with habits of its own: Maya in centimetres, Max with Z up, Substance's Unreal
//! preset with DirectX normal maps. A preset says once what a tool's files need, so an
//! artist picks "Maya (FBX)" instead of remembering it. The same goes for a source of data
//! rather than a tool: the CMU motion-capture database's BVH files are in a unit of their own.
//! The engine ships one for each tool
//! (compiled in, so they are there however the editor was installed), and a project adds
//! or overrides its own in an `import_presets` folder beside `ackee.toml` or in the asset
//! directory: a text file that goes in version control with everything else.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{ImportError, ImportSettings};

/// The suffix of a preset file.
pub const PRESET_SUFFIX: &str = ".importpreset.ron";

/// The folder, beside `ackee.toml` or in the asset directory, a project keeps its own
/// presets in.
pub const PRESET_DIR: &str = "import_presets";

/// Which way a normal map's green channel points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum NormalConvention {
    /// +Y: Blender, Maya, glTF, the engine.
    #[default]
    OpenGl,
    /// -Y: Unreal, 3ds Max, Substance's Unreal and DirectX presets. Flipped on import.
    DirectX,
}

/// One preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportPreset {
    /// What the editor shows.
    pub name: String,
    /// One sentence on what the preset is for and what it does.
    pub description: String,
    /// The source extensions it is meant for, lower case without the dot; informational.
    pub formats: Vec<String>,
    /// The settings a model imported with it starts from. `source` and `source_hash` are
    /// the import's own and are ignored here.
    pub settings: ImportSettings,
    /// How the tool writes normal maps. A texture set imported with a DirectX preset gets a
    /// side-car that flips them.
    pub normal_maps: NormalConvention,
}

impl Default for ImportPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            formats: Vec::new(),
            settings: ImportSettings::default(),
            normal_maps: NormalConvention::OpenGl,
        }
    }
}

impl ImportPreset {
    pub fn parse(text: &str, path: &Path) -> Result<Self, ImportError> {
        let preset: Self = ron::from_str(text)
            .map_err(|e| ImportError::source(path, format!("not an import preset: {e}")))?;
        let scale = preset.settings.scale;
        if !(scale.is_finite() && scale > 0.0) {
            return Err(ImportError::source(path, "`scale` must be above zero"));
        }
        if let Some(lods) = preset.settings.lods
            && !(lods.ratio > 0.0 && lods.ratio < 1.0 && lods.count > 0)
        {
            return Err(ImportError::source(
                path,
                "`lods` needs a count above zero and a ratio between 0 and 1",
            ));
        }
        Ok(preset)
    }

    /// The settings to import with: the preset's, naming the preset.
    pub fn import_settings(&self, key: &str) -> ImportSettings {
        let mut settings = self.settings.clone();
        settings.source.clear();
        settings.source_hash.clear();
        settings.preset = Some(key.to_owned());
        settings
    }

    /// Whether the preset is meant for a source file of this kind.
    pub fn suits(&self, source: &Path) -> bool {
        let extension = source
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        self.formats.is_empty() || self.formats.contains(&extension)
    }
}

/// A preset and where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundPreset {
    /// The name settings files record: the file's name without [`PRESET_SUFFIX`].
    pub key: String,
    pub preset: ImportPreset,
    /// The file, for a project's own; `None` for one the engine ships.
    pub path: Option<PathBuf>,
}

/// The presets the engine ships, as `(key, text)`.
pub const BUILT_IN: &[(&str, &str)] = &[
    (
        "blender_gltf",
        include_str!("../presets/blender_gltf.importpreset.ron"),
    ),
    (
        "blender_fbx",
        include_str!("../presets/blender_fbx.importpreset.ron"),
    ),
    (
        "maya_fbx",
        include_str!("../presets/maya_fbx.importpreset.ron"),
    ),
    (
        "max_fbx",
        include_str!("../presets/max_fbx.importpreset.ron"),
    ),
    (
        "houdini",
        include_str!("../presets/houdini.importpreset.ron"),
    ),
    ("zbrush", include_str!("../presets/zbrush.importpreset.ron")),
    (
        "substance_gltf",
        include_str!("../presets/substance_gltf.importpreset.ron"),
    ),
    (
        "substance_unreal",
        include_str!("../presets/substance_unreal.importpreset.ron"),
    ),
    (
        "marmoset",
        include_str!("../presets/marmoset.importpreset.ron"),
    ),
    (
        "cmu_bvh",
        include_str!("../presets/cmu_bvh.importpreset.ron"),
    ),
];

/// Every preset a project can use: the engine's, then the project's own from
/// `<project>/import_presets` and `<asset root>/import_presets`, a project's preset replacing
/// the engine's of the same name. Sorted by key, so a list in the editor does not move. A
/// preset file that does not parse is skipped and reported in the second list.
pub fn list(
    project: Option<&Path>,
    asset_root: Option<&Path>,
) -> (Vec<FoundPreset>, Vec<ImportError>) {
    let mut found: Vec<FoundPreset> = BUILT_IN
        .iter()
        .map(|(key, text)| FoundPreset {
            key: (*key).to_owned(),
            preset: ImportPreset::parse(text, Path::new(key)).expect("the engine's presets parse"),
            path: None,
        })
        .collect();
    let mut errors = Vec::new();
    for dir in [project, asset_root]
        .into_iter()
        .flatten()
        .map(|d| d.join(PRESET_DIR))
    {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for path in paths {
            let Some(key) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(PRESET_SUFFIX))
            else {
                continue;
            };
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) => {
                    errors.push(ImportError::io(&path, e));
                    continue;
                }
            };
            match ImportPreset::parse(&text, &path) {
                Ok(preset) => {
                    let entry = FoundPreset {
                        key: key.to_owned(),
                        preset,
                        path: Some(path.clone()),
                    };
                    match found.iter_mut().find(|f| f.key == key) {
                        Some(existing) => *existing = entry,
                        None => found.push(entry),
                    }
                }
                Err(error) => errors.push(error),
            }
        }
    }
    found.sort_by(|a, b| a.key.cmp(&b.key));
    (found, errors)
}

/// The preset called `key`, looked up as [`list`] does.
pub fn find(key: &str, project: Option<&Path>, asset_root: Option<&Path>) -> Option<FoundPreset> {
    list(project, asset_root)
        .0
        .into_iter()
        .find(|p| p.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TangentImport, UpAxis};

    #[test]
    fn every_built_in_preset_parses_and_has_words() {
        let (found, errors) = list(None, None);
        assert!(errors.is_empty());
        assert_eq!(found.len(), BUILT_IN.len());
        for preset in &found {
            assert!(!preset.preset.name.is_empty(), "{}", preset.key);
            assert!(!preset.preset.description.is_empty(), "{}", preset.key);
            assert!(!preset.preset.formats.is_empty(), "{}", preset.key);
        }
    }

    #[test]
    fn tool_habits_are_what_the_presets_say() {
        let get = |key| find(key, None, None).unwrap().preset;
        assert_eq!(
            get("substance_unreal").normal_maps,
            NormalConvention::DirectX
        );
        assert_eq!(get("substance_gltf").normal_maps, NormalConvention::OpenGl);
        assert_eq!(get("marmoset").settings.tangents, TangentImport::Regenerate);
        assert_eq!(get("zbrush").settings.lods.unwrap().count, 4);
        assert!(get("houdini").settings.merge_meshes);
        // The CMU database's BVH unit, 1/0.45 inch, over the centimetre a BVH is read in.
        assert_eq!(get("cmu_bvh").settings.scale, 5.644);
        assert!(get("cmu_bvh").suits(Path::new("02_01.bvh")));
        // The file's own units and axes are honoured: no preset overrides them.
        assert!(
            list(None, None)
                .0
                .iter()
                .all(|p| p.preset.settings.up_axis == UpAxis::Auto)
        );
        // A glTF from Blender with nothing to change is copied as it is.
        assert!(get("blender_gltf").settings.is_identity());
    }

    #[test]
    fn a_project_preset_adds_to_and_replaces_the_engines() {
        let dir = std::env::temp_dir().join(format!("ackee-presets-{}", std::process::id()));
        let presets = dir.join(PRESET_DIR);
        std::fs::create_dir_all(&presets).unwrap();
        std::fs::write(
            presets.join("maya_fbx.importpreset.ron"),
            "(name: \"Our Maya\", description: \"House rules.\", formats: [\"fbx\"], settings: (scale: 2.0))",
        )
        .unwrap();
        std::fs::write(
            presets.join("studio.importpreset.ron"),
            "(name: \"Studio\", description: \"x\", settings: (merge_meshes: true))",
        )
        .unwrap();
        std::fs::write(presets.join("broken.importpreset.ron"), "(scale: ").unwrap();
        let (found, errors) = list(Some(&dir), None);
        assert_eq!(errors.len(), 1);
        let maya = found.iter().find(|p| p.key == "maya_fbx").unwrap();
        assert_eq!(maya.preset.name, "Our Maya");
        assert!(maya.path.is_some());
        assert!(found.iter().any(|p| p.key == "studio"));
        let settings = maya.preset.import_settings("maya_fbx");
        assert_eq!(settings.scale, 2.0);
        assert_eq!(settings.preset.as_deref(), Some("maya_fbx"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_preset_suits_its_formats() {
        let maya = find("maya_fbx", None, None).unwrap().preset;
        assert!(maya.suits(Path::new("hero.FBX")));
        assert!(!maya.suits(Path::new("hero.obj")));
    }
}
