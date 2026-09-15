//! The content browser's view of the asset directory.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AssetKind {
    Folder,
    Scene,
    Prefab,
    Model,
    Material,
    PhysicsMaterial,
    Ragdoll,
    Foliage,
    Terrain,
    Texture,
    Sound,
    InputMap,
    InputRecording,
    /// A visual script (`*.graph.ron`).
    Graph,
    Other,
}

impl AssetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Scene => "Scene",
            Self::Prefab => "Prefab",
            Self::Model => "Model",
            Self::Material => "Material",
            Self::PhysicsMaterial => "Physics material",
            Self::Ragdoll => "Ragdoll",
            Self::Foliage => "Foliage",
            Self::Terrain => "Terrain",
            Self::Texture => "Texture",
            Self::Sound => "Sound",
            Self::InputMap => "Input map",
            Self::InputRecording => "Input recording",
            Self::Graph => "Graph",
            Self::Other => "File",
        }
    }

    /// Whether the asset can be placed in a scene (dragged into the viewport).
    pub fn is_placeable(self) -> bool {
        matches!(self, Self::Prefab | Self::Model)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: AssetKind,
}

/// Decides what kind of asset a file is, from its extension and, for RON files, its
/// top-level fields.
pub fn classify(path: &Path) -> AssetKind {
    if path.is_dir() {
        return AssetKind::Folder;
    }
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "gltf" | "glb" => AssetKind::Model,
        "png" | "jpg" | "jpeg" => AssetKind::Texture,
        "wav" | "ogg" | "mp3" | "flac" => AssetKind::Sound,
        "ron" if path.to_string_lossy().ends_with(".material.ron") => AssetKind::Material,
        "ron" if path.to_string_lossy().ends_with(".physmat.ron") => AssetKind::PhysicsMaterial,
        "ron" if path.to_string_lossy().ends_with(".ragdoll.ron") => AssetKind::Ragdoll,
        "ron" if path.to_string_lossy().ends_with(".terrain.ron") => AssetKind::Terrain,
        "ron" if path.to_string_lossy().ends_with(".foliage.ron") => AssetKind::Foliage,
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::graph::GRAPH_EXTENSION) =>
        {
            AssetKind::Graph
        }
        "ron" => std::fs::read_to_string(path)
            .map(|text| classify_ron(&text))
            .unwrap_or(AssetKind::Other),
        _ => AssetKind::Other,
    }
}

/// Classifies RON text by its top-level struct fields.
pub fn classify_ron(text: &str) -> AssetKind {
    let Ok(ron::Value::Map(map)) = ron::from_str::<ron::Value>(text) else {
        return AssetKind::Other;
    };
    let has = |key: &str| {
        map.iter()
            .any(|(k, _)| matches!(k, ron::Value::String(s) if s == key))
    };
    if has("entities") {
        AssetKind::Scene
    } else if has("actions") || has("axes") {
        AssetKind::InputMap
    } else if has("events") {
        AssetKind::InputRecording
    } else if [
        "name",
        "prefab",
        "mesh",
        "components",
        "collider",
        "rigid_body",
        "camera",
        "directional_light",
        "point_light",
        "spot_light",
        "light_probes",
        "terrain",
        "material",
        "transform",
        "character_controller",
        "sprite",
        "camera_2d",
        "particles",
        "animator",
    ]
    .iter()
    .any(|key| has(key))
    {
        AssetKind::Prefab
    } else {
        AssetKind::Other
    }
}

/// The entries of a directory: folders first, then files, each sorted by name. Hidden
/// entries (starting with `.`) are skipped.
pub fn list_directory(dir: &Path) -> std::io::Result<Vec<AssetEntry>> {
    let mut entries: Vec<AssetEntry> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = entry.path();
            Some(AssetEntry {
                kind: classify(&path),
                path,
                name,
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        (a.kind != AssetKind::Folder)
            .cmp(&(b.kind != AssetKind::Folder))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_ron_files_by_content() {
        assert_eq!(classify_ron("(entities: [])"), AssetKind::Scene);
        assert_eq!(
            classify_ron("(globals: {}, entities: [(name: Some(\"A\"))])"),
            AssetKind::Scene
        );
        assert_eq!(
            classify_ron("(name: Some(\"Pickup\"), mesh: Some(Sphere))"),
            AssetKind::Prefab
        );
        assert_eq!(classify_ron("(actions: {}, axes: {})"), AssetKind::InputMap);
        assert_eq!(classify_ron("(events: [])"), AssetKind::InputRecording);
        assert_eq!(
            classify_ron("(particles: Some((burst: 10)))"),
            AssetKind::Prefab
        );
        assert_eq!(
            classify_ron("(sprite: Some((size: (1.0, 1.0))))"),
            AssetKind::Prefab
        );
        assert_eq!(classify_ron("(unrelated: 1)"), AssetKind::Other);
        assert_eq!(classify_ron("not ron"), AssetKind::Other);
    }

    #[test]
    fn classifies_material_files_by_name() {
        assert_eq!(
            classify(Path::new("surfaces/ice.physmat.ron")),
            AssetKind::PhysicsMaterial
        );
        assert_eq!(
            classify(Path::new("materials/gold.material.ron")),
            AssetKind::Material
        );
        assert_eq!(AssetKind::PhysicsMaterial.label(), "Physics material");
        assert_eq!(
            classify(Path::new("characters/robot.ragdoll.ron")),
            AssetKind::Ragdoll
        );
        assert!(!AssetKind::Ragdoll.is_placeable());
        assert_eq!(
            classify(Path::new("terrain/island.terrain.ron")),
            AssetKind::Terrain
        );
        assert_eq!(
            classify(Path::new("foliage/grass.foliage.ron")),
            AssetKind::Foliage
        );
        assert!(!AssetKind::PhysicsMaterial.is_placeable());
    }

    #[test]
    fn lists_the_demo_assets() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/demo_assets");
        let entries = list_directory(&root).unwrap();
        let summary: Vec<(&str, AssetKind)> =
            entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        // Folders first, in name order, then files. Play-in-editor may have left a
        // `saves` folder behind, so look for the ones the sample ships rather than
        // taking the first few.
        let folders: Vec<&str> = summary
            .iter()
            .take_while(|(_, kind)| *kind == AssetKind::Folder)
            .map(|(name, _)| *name)
            .collect();
        for expected in [
            "materials",
            "models",
            "prefabs",
            "replays",
            "sounds",
            "textures",
        ] {
            assert!(folders.contains(&expected), "{expected} in {folders:?}");
        }
        assert!(folders.is_sorted(), "{folders:?}");
        assert_eq!(
            folders.len(),
            summary
                .iter()
                .filter(|(_, k)| *k == AssetKind::Folder)
                .count()
        );
        assert!(summary.contains(&("level.ron", AssetKind::Scene)));
        assert!(summary.contains(&("input.ron", AssetKind::InputMap)));

        let prefabs = list_directory(&root.join("prefabs")).unwrap();
        assert!(
            prefabs.iter().all(|e| e.kind == AssetKind::Prefab),
            "{prefabs:?}"
        );
        assert_eq!(
            classify(&root.join("replays/collect.ron")),
            AssetKind::InputRecording
        );
        assert_eq!(
            classify(&root.join("textures/grid.png")),
            AssetKind::Texture
        );
        assert_eq!(classify(&root.join("sounds/jump.wav")), AssetKind::Sound);
        assert_eq!(
            classify(&root.join("materials/gold.material.ron")),
            AssetKind::Material
        );
        assert!(AssetKind::Prefab.is_placeable() && !AssetKind::Scene.is_placeable());
    }
}
