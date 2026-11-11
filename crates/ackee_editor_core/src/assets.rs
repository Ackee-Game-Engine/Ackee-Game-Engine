//! The content browser's view of the asset directory.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AssetKind {
    Folder,
    Scene,
    Prefab,
    Model,
    /// A model marked as virtual geometry by a `<model>.model.ron` beside it: cooked into a
    /// cluster DAG and streamed a page at a time rather than drawn triangle by triangle.
    VirtualMesh,
    /// The settings file that marks one (`<model>.model.ron`).
    ModelSettings,
    Material,
    /// An emitter's settings (`*.particles.ron`): what a sub-emitter names (Phase 41).
    Particles,
    /// An effect (`*.fx.ron`, Phase 76): emitters of module stacks.
    Effect,
    /// A cutscene or a scripted moment (`*.sequence.ron`, Phase 42).
    Sequence,
    PhysicsMaterial,
    /// Everything one character is made of, by name (`*.character.ron`).
    Character,
    Ragdoll,
    Foliage,
    Terrain,
    Texture,
    Sound,
    InputMap,
    InputRecording,
    /// A visual script (`*.graph.ron`).
    Graph,
    /// An animation graph (`*.animgraph.ron`): a character's pose tree, not a component.
    AnimationGraph,
    /// A synth graph (`*.synth.ron`, Phase 64): a sound made of signal nodes.
    SynthGraph,
    /// A material graph (`*.matgraph.ron`, Phase 74): a surface, decal, light function, fog
    /// density, post-process effect, UI draw or material function made of value nodes.
    MaterialGraph,
    /// A `*.rig.ron`: the chains inverse kinematics and look-at work on.
    Rig,
    /// A `*.retarget.ron`: which joint plays which humanoid role.
    Retarget,
    /// A `*.facecap.ron`: a recorded facial performance.
    FaceCapture,
    /// A `*.facemap.ron`: which of a character's shapes each ARKit shape drives.
    FaceMap,
    /// A `*.creator.ron`: the recipe a character was baked from.
    CharacterRecipe,
    /// An `.ackhair` groom: the guide strands of a head of hair.
    Groom,
    Other,
}

impl AssetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Scene => "Scene",
            Self::Prefab => "Prefab",
            Self::Model => "Model",
            Self::VirtualMesh => "Virtual mesh",
            Self::ModelSettings => "Model settings",
            Self::Material => "Material",
            Self::Particles => "Particles",
            Self::Effect => "Effect",
            Self::Sequence => "Sequence",
            Self::PhysicsMaterial => "Physics material",
            Self::Character => "Character",
            Self::Ragdoll => "Ragdoll",
            Self::Foliage => "Foliage",
            Self::Terrain => "Terrain",
            Self::Texture => "Texture",
            Self::Sound => "Sound",
            Self::InputMap => "Input map",
            Self::InputRecording => "Input recording",
            Self::Graph => "Graph",
            Self::AnimationGraph => "Animation graph",
            Self::SynthGraph => "Synth graph",
            Self::MaterialGraph => "Material graph",
            Self::Rig => "Rig",
            Self::Retarget => "Retarget profile",
            Self::FaceCapture => "Facial performance",
            Self::FaceMap => "Face map",
            Self::CharacterRecipe => "Character recipe",
            Self::Groom => "Groom",
            Self::Other => "File",
        }
    }

    /// Whether the asset can be placed in a scene (dragged into the viewport).
    pub fn is_placeable(self) -> bool {
        matches!(self, Self::Prefab | Self::Model | Self::VirtualMesh)
    }

    /// Whether dropping this asset into a scene makes a
    /// [`MeshDesc::Virtual`](ackee_scene::format::MeshDesc::Virtual) rather than a
    /// [`MeshDesc::Gltf`](ackee_scene::format::MeshDesc::Gltf).
    pub fn is_virtual_mesh(self) -> bool {
        matches!(self, Self::VirtualMesh)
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
        // A model with a settings file that marks it is a different kind of thing in the
        // browser: it is placed as virtual geometry and it is cooked as a cluster DAG.
        "gltf" | "glb" => match is_virtual_model(path) {
            true => AssetKind::VirtualMesh,
            false => AssetKind::Model,
        },
        "ackhair" => AssetKind::Groom,
        e if ackee_engine::asset::TEXTURE_EXTENSIONS.contains(&e) => AssetKind::Texture,
        "wav" | "ogg" | "mp3" | "flac" => AssetKind::Sound,
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::scene::format::MODEL_SETTINGS_SUFFIX) =>
        {
            AssetKind::ModelSettings
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::scene::character::CHARACTER_SUFFIX) =>
        {
            AssetKind::Character
        }
        "ron" if path.to_string_lossy().ends_with(".material.ron") => AssetKind::Material,
        "ron" if path.to_string_lossy().ends_with(".particles.ron") => AssetKind::Particles,
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::fx::EFFECT_EXTENSION) =>
        {
            AssetKind::Effect
        }
        "ron" if path.to_string_lossy().ends_with(".sequence.ron") => AssetKind::Sequence,
        "ron" if path.to_string_lossy().ends_with(".physmat.ron") => AssetKind::PhysicsMaterial,
        "ron" if path.to_string_lossy().ends_with(".ragdoll.ron") => AssetKind::Ragdoll,
        "ron" if path.to_string_lossy().ends_with(".terrain.ron") => AssetKind::Terrain,
        "ron" if path.to_string_lossy().ends_with(".foliage.ron") => AssetKind::Foliage,
        // Before the component-graph arm: `*.animgraph.ron` does not end with `.graph.ron`,
        // but reading the two together is what makes that easy to see.
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::graph::ANIMATION_GRAPH_EXTENSION) =>
        {
            AssetKind::AnimationGraph
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::graph::SYNTH_GRAPH_EXTENSION) =>
        {
            AssetKind::SynthGraph
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::graph::MATERIAL_GRAPH_EXTENSION) =>
        {
            AssetKind::MaterialGraph
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::graph::GRAPH_EXTENSION) =>
        {
            AssetKind::Graph
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::anim::RIG_SUFFIX) =>
        {
            AssetKind::Rig
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::anim::RETARGET_SUFFIX) =>
        {
            AssetKind::Retarget
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::anim::face::FACECAP_SUFFIX) =>
        {
            AssetKind::FaceCapture
        }
        "ron"
            if path
                .to_string_lossy()
                .ends_with(ackee_engine::anim::face::FACEMAP_SUFFIX) =>
        {
            AssetKind::FaceMap
        }
        "ron" if path.to_string_lossy().ends_with(".creator.ron") => AssetKind::CharacterRecipe,
        "ron" => std::fs::read_to_string(path)
            .map(|text| classify_ron(&text))
            .unwrap_or(AssetKind::Other),
        _ => AssetKind::Other,
    }
}

/// Whether a model has a `<model>.model.ron` beside it that marks it virtual.
pub fn is_virtual_model(model: &Path) -> bool {
    let settings = ackee_engine::scene::format::ModelSettings::path_for(model);
    std::fs::read_to_string(&settings)
        .ok()
        .and_then(|text| ackee_engine::scene::format::ModelSettings::parse(&text, &settings).ok())
        .is_some_and(|settings| settings.virtual_geometry)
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
    } else if has("events") || has("pads") {
        // A recording that is only a pad's may leave out the keyboard's events.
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
        "character",
        "socket",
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
            // Hidden files, and the asset database's own (Phase 73a): an asset's `.meta.ron`
            // side-car and the redirects renames leave, which the asset itself and the
            // Problems panel stand for.
            if name.starts_with('.') || ackee_engine::assetdb::meta::is_bookkeeping(&name) {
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
            classify_ron("(version: 2, pads: [])"),
            AssetKind::InputRecording
        );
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
            classify(Path::new("characters/hero.character.ron")),
            AssetKind::Character
        );
        assert_eq!(AssetKind::Character.label(), "Character");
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
