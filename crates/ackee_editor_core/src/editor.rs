//! The editor state: the open scene document, the live world showing it, the selection,
//! and play-in-editor.
//!
//! The document ([`SceneFile`]) is the source of truth. Every change goes through an
//! [`Edit`], is recorded for undo, and is mirrored into the world entity by entity, so the
//! scene view and inspector always show exactly what will be saved. Play mode spawns a
//! fresh copy of the document and runs gameplay on it; stopping throws that copy away and
//! respawns the document, so nothing done while playing leaks into the scene.
//!
//! Scenes are trees: entities have `children`. In edit mode the editor keeps a tree of
//! [`Node`]s that mirrors the resolved document, including the children that prefab
//! instances inherit from their prefab (shown, but not editable on their own).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::core::Time;
use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::game::{
    GameAssets, GamePlugin, SceneEnvironment, apply_environment, attach_entity_tree, clear_scene,
    despawn_entity, finish_entity_refs, game_schedule, reload_changed_render_assets,
    resolve_entity_refs,
};
use ackee_engine::platform::Input;
use ackee_engine::reflect::{FieldMeta, PropertyValue, TypeDesc};
use ackee_engine::render::{Camera, DirectionalLight, PointLight, SpotLight};
use ackee_engine::scene::format::{
    CameraDesc, ColliderDesc, ComponentDesc, EntityDesc, EnvironmentDesc, LightDesc, MaterialDesc,
    MeshDesc, PropertyLiteral, SceneFile, ShapeDesc, TransformDesc, WeatherDesc,
};
use ackee_engine::scene::hierarchy;
use ackee_engine::scene::ids::{self, RUNTIME_IDS_START};
use ackee_engine::scene::{Globals, Name, SceneEntity, Transform};
use ackee_engine::script_host::ScriptHost;
use ackee_engine::weather::Weather;
use ackee_project::Project;

use crate::camera::EditorCamera;
use crate::history::{self, Edit, EntityPath, History};
use crate::picking::{Aabb, MeshBounds, Ray};
use crate::pie::{NetPlay, NetPlayMode, NetPlaySettings, NetPlayStats, PlayClient};
use crate::prefab;

/// How to open the editor.
#[derive(Debug, Clone, Default)]
pub struct EditorOptions {
    /// An Ackee project directory (with `ackee.toml`).
    pub project: Option<PathBuf>,
    /// The scene to open; defaults to the project's startup scene, else a new scene.
    pub scene: Option<PathBuf>,
    /// Gameplay modules (C++ or Rust) whose components the scene uses. The project's graph
    /// modules load after them.
    pub modules: Vec<PathBuf>,
    /// Input map for play mode; defaults to the project's.
    pub input_map: Option<PathBuf>,
    /// Play sounds on the audio device in play mode.
    pub audio: bool,
    /// Editor extensions to load, beside the project's `[editor] extensions` (Phase 47e).
    pub extensions: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Editing,
    Playing,
    Paused,
}

/// What an entity mainly is, for icons in the hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Camera,
    Light,
    Mesh,
    Sprite,
    Particles,
    Physics,
    Script,
    Empty,
}

/// One entity in the hierarchy, listed parents before their children.
#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyRow {
    pub entity: Entity,
    /// Where the entity is in the document (edit mode, and only for entities the scene
    /// authors: children inherited from a prefab have none).
    pub path: Option<EntityPath>,
    /// 0 for top-level entities.
    pub depth: usize,
    pub has_children: bool,
    pub label: String,
    pub prefab: Option<String>,
    pub kind: EntityKind,
    /// The level the entity is saved to (Phase 43b): 0 the scene itself, `k` its `k`th
    /// sub-level. Always 0 while playing.
    pub level: u32,
}

/// Where entities go when they are moved in the hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropTarget {
    /// The last children of an entity, or the last top-level entities with `None`.
    Into(Option<Entity>),
    /// Siblings just before an entity.
    Before(Entity),
    /// Siblings just after an entity.
    After(Entity),
}

/// A reflected property of a gameplay component, as shown in the inspector.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyRow {
    pub name: String,
    pub ty: TypeDesc,
    /// Flags, range, tooltip and category for the inspector.
    pub meta: FieldMeta,
    pub value: PropertyValue,
    /// Set by the scene (or prefab) rather than the component's default.
    pub overridden: bool,
}

/// A gameplay component on an entity, as shown in the inspector.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentView {
    /// The name as written in the scene (`Type` or `module.Type`).
    pub type_name: String,
    /// `module.Type`, when a loaded module defines the type.
    pub qualified: Option<String>,
    /// e.g. "C++23" or "Rust 2024".
    pub language: Option<String>,
    pub properties: Vec<PropertyRow>,
    /// Defined by the entity's prefab (so it can't be removed from the instance).
    pub inherited: bool,
}

/// Ready-made entities for the "Create" menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Empty,
    Cube,
    Sphere,
    Plane,
    Capsule,
    PhysicsCube,
    DirectionalLight,
    PointLight,
    SpotLight,
    Camera,
    Sprite,
    Camera2d,
    Particles,
    RectLight,
    DiscLight,
    SkyAtmosphere,
    FogVolume,
    Decal,
    RenderVolume,
    LightProbes,
    ReflectionProbe,
    WindZone,
    ReverbZone,
    StreamingVolume,
    Room,
    Portal,
    TriggerBox,
    TriggerSphere,
    BlockingVolume,
}

/// The groups the Place Actors panel shows presets in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PresetCategory {
    Basic,
    Lights,
    Cameras,
    VisualEffects,
    Volumes,
    Physics,
    TwoD,
}

impl PresetCategory {
    pub const ALL: [Self; 7] = [
        Self::Basic,
        Self::Lights,
        Self::Cameras,
        Self::VisualEffects,
        Self::Volumes,
        Self::Physics,
        Self::TwoD,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => "Basic",
            Self::Lights => "Lights",
            Self::Cameras => "Cameras",
            Self::VisualEffects => "Visual Effects",
            Self::Volumes => "Volumes",
            Self::Physics => "Physics",
            Self::TwoD => "2D",
        }
    }
}

impl Preset {
    pub const ALL: [Self; 29] = [
        Self::Empty,
        Self::Cube,
        Self::Sphere,
        Self::Plane,
        Self::Capsule,
        Self::PhysicsCube,
        Self::DirectionalLight,
        Self::PointLight,
        Self::SpotLight,
        Self::RectLight,
        Self::DiscLight,
        Self::Camera,
        Self::Sprite,
        Self::Camera2d,
        Self::Particles,
        Self::SkyAtmosphere,
        Self::FogVolume,
        Self::Decal,
        Self::RenderVolume,
        Self::LightProbes,
        Self::ReflectionProbe,
        Self::WindZone,
        Self::ReverbZone,
        Self::StreamingVolume,
        Self::Room,
        Self::Portal,
        Self::TriggerBox,
        Self::TriggerSphere,
        Self::BlockingVolume,
    ];

    /// The Place Actors panel's group for it.
    pub fn category(self) -> PresetCategory {
        match self {
            Self::Empty | Self::Cube | Self::Sphere | Self::Plane | Self::Capsule => {
                PresetCategory::Basic
            }
            Self::DirectionalLight
            | Self::PointLight
            | Self::SpotLight
            | Self::RectLight
            | Self::DiscLight => PresetCategory::Lights,
            Self::Camera => PresetCategory::Cameras,
            Self::Particles | Self::SkyAtmosphere | Self::FogVolume | Self::Decal => {
                PresetCategory::VisualEffects
            }
            Self::RenderVolume
            | Self::LightProbes
            | Self::ReflectionProbe
            | Self::WindZone
            | Self::ReverbZone
            | Self::StreamingVolume
            | Self::Room
            | Self::Portal
            | Self::TriggerBox
            | Self::TriggerSphere
            | Self::BlockingVolume => PresetCategory::Volumes,
            Self::PhysicsCube => PresetCategory::Physics,
            Self::Sprite | Self::Camera2d => PresetCategory::TwoD,
        }
    }

    /// What it is for, in a line (the Place Actors panel's tooltip).
    pub fn description(self) -> &'static str {
        match self {
            Self::Empty => "An entity with only a transform: a parent, a marker, a group",
            Self::Cube | Self::Sphere | Self::Plane | Self::Capsule => {
                "A primitive mesh with the default material"
            }
            Self::PhysicsCube => "A cube with a dynamic rigid body and a box collider",
            Self::DirectionalLight => "The sun: parallel light that casts cascaded shadows",
            Self::PointLight => "Light in every direction from a point",
            Self::SpotLight => "A cone of light",
            Self::RectLight => "An area light: a glowing rectangle, like a window or a panel",
            Self::DiscLight => "An area light: a glowing disc",
            Self::Camera => "A game camera: the first active one is what the player sees",
            Self::Sprite => "A 2D image",
            Self::Camera2d => "An orthographic camera for 2D games",
            Self::Particles => "A particle emitter",
            Self::SkyAtmosphere => "A physically based sky and aerial perspective",
            Self::FogVolume => "Height fog and volumetric fog",
            Self::Decal => "An image projected onto the surfaces inside a box",
            Self::RenderVolume => {
                "A post-process volume: exposure, grading, bloom and more inside a box, or \
                 everywhere"
            }
            Self::LightProbes => "A grid of light probes for baked indirect light",
            Self::ReflectionProbe => "A captured cube map for reflections inside a box",
            Self::WindZone => "Wind for foliage, cloth, hair and particles",
            Self::ReverbZone => "How the world sounds inside a box or a sphere: a tunnel, a hall",
            Self::StreamingVolume => {
                "A box that loads sub-levels while the player or the camera is in it"
            }
            Self::Room => {
                "A room of an interior: what is inside it is drawn only while the camera can see into it"
            }
            Self::Portal => "A doorway, window or stairwell between rooms, open or shut",
            Self::TriggerBox => "A box that reports what enters and leaves it, and blocks nothing",
            Self::TriggerSphere => "A sphere that reports what enters and leaves it",
            Self::BlockingVolume => "An invisible box that stops bodies and characters",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Cube => "Cube",
            Self::Sphere => "Sphere",
            Self::Plane => "Plane",
            Self::Capsule => "Capsule",
            Self::PhysicsCube => "Physics Cube",
            Self::DirectionalLight => "Directional Light",
            Self::PointLight => "Point Light",
            Self::SpotLight => "Spot Light",
            Self::Camera => "Camera",
            Self::Sprite => "Sprite",
            Self::Camera2d => "2D Camera",
            Self::Particles => "Particle Emitter",
            Self::RectLight => "Rect Light",
            Self::DiscLight => "Disc Light",
            Self::SkyAtmosphere => "Sky Atmosphere",
            Self::FogVolume => "Fog Volume",
            Self::Decal => "Decal",
            Self::RenderVolume => "Post Process Volume",
            Self::LightProbes => "Light Probe Volume",
            Self::ReflectionProbe => "Reflection Probe",
            Self::WindZone => "Wind Zone",
            Self::ReverbZone => "Reverb Zone",
            Self::StreamingVolume => "Streaming Volume",
            Self::Room => "Room",
            Self::Portal => "Portal",
            Self::TriggerBox => "Trigger Box",
            Self::TriggerSphere => "Trigger Sphere",
            Self::BlockingVolume => "Blocking Volume",
        }
    }

    pub fn entity(self) -> EntityDesc {
        use ackee_engine::scene::format::{BodyKind, ColliderDesc, RigidBodyDesc, ShapeDesc};
        let named = |name: &str| EntityDesc {
            name: Some(name.to_owned()),
            ..Default::default()
        };
        let mesh = |name: &str, mesh: MeshDesc| EntityDesc {
            mesh: Some(mesh),
            material: Some(MaterialDesc::default()),
            ..named(name)
        };
        match self {
            Self::Empty => named("Entity"),
            Self::Cube => mesh("Cube", MeshDesc::Cube),
            Self::Sphere => mesh("Sphere", MeshDesc::Sphere),
            Self::Plane => EntityDesc {
                transform: TransformDesc {
                    scale: [10.0, 1.0, 10.0],
                    ..Default::default()
                },
                ..mesh("Plane", MeshDesc::Plane { uv_repeat: 1.0 })
            },
            Self::Capsule => mesh(
                "Capsule",
                MeshDesc::Capsule {
                    radius: 0.5,
                    half_height: 0.5,
                },
            ),
            Self::PhysicsCube => EntityDesc {
                rigid_body: Some(RigidBodyDesc {
                    kind: BodyKind::Dynamic,
                    ..Default::default()
                }),
                collider: Some(ColliderDesc {
                    shape: ShapeDesc::Cuboid {
                        half_extents: [0.5; 3],
                    },
                    ..Default::default()
                }),
                ..mesh("Physics Cube", MeshDesc::Cube)
            },
            Self::DirectionalLight => EntityDesc {
                transform: TransformDesc {
                    rotation: [-50.0, 35.0, 0.0],
                    ..Default::default()
                },
                // Tuned for the PBR renderer (like the demo level's sun).
                directional_light: Some(LightDesc {
                    intensity: 1.1,
                    ambient: [0.16, 0.19, 0.25],
                    ..Default::default()
                }),
                ..named("Sun")
            },
            Self::PointLight => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 2.0, 0.0],
                    ..Default::default()
                },
                point_light: Some(ackee_engine::scene::format::PointLightDesc::default()),
                ..named("Point Light")
            },
            Self::SpotLight => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 4.0, 0.0],
                    rotation: [-90.0, 0.0, 0.0],
                    ..Default::default()
                },
                spot_light: Some(ackee_engine::scene::format::SpotLightDesc::default()),
                ..named("Spot Light")
            },
            Self::Camera => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 4.0, 10.0],
                    rotation: [-20.0, 0.0, 0.0],
                    ..Default::default()
                },
                camera: Some(CameraDesc::default()),
                ..named("Camera")
            },
            Self::Sprite => EntityDesc {
                sprite: Some(ackee_engine::scene::format::SpriteDesc::default()),
                ..named("Sprite")
            },
            Self::Camera2d => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 0.0, 10.0],
                    ..Default::default()
                },
                camera_2d: Some(ackee_engine::scene::format::Camera2dDesc::default()),
                ..named("Camera 2D")
            },
            Self::Particles => EntityDesc {
                particles: Some(ackee_engine::scene::format::ParticlesDesc::default()),
                ..named("Particles")
            },
            Self::RectLight => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 3.0, 0.0],
                    rotation: [-90.0, 0.0, 0.0],
                    ..Default::default()
                },
                rect_light: Some(ackee_engine::scene::format::RectLightDesc::default()),
                ..named("Rect Light")
            },
            Self::DiscLight => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 3.0, 0.0],
                    rotation: [-90.0, 0.0, 0.0],
                    ..Default::default()
                },
                disc_light: Some(ackee_engine::scene::format::DiscLightDesc::default()),
                ..named("Disc Light")
            },
            Self::SkyAtmosphere => EntityDesc {
                sky_atmosphere: Some(ackee_engine::scene::format::AtmosphereDesc::default()),
                ..named("Sky Atmosphere")
            },
            Self::FogVolume => EntityDesc {
                fog_volume: Some(ackee_engine::scene::format::FogVolumeDesc::default()),
                ..named("Fog Volume")
            },
            Self::Decal => EntityDesc {
                transform: TransformDesc {
                    rotation: [-90.0, 0.0, 0.0],
                    ..Default::default()
                },
                decal: Some(ackee_engine::scene::format::DecalDesc::default()),
                ..named("Decal")
            },
            Self::RenderVolume => EntityDesc {
                render_volume: Some(ackee_engine::scene::volume::RenderVolumeDesc::default()),
                ..named("Post Process Volume")
            },
            Self::LightProbes => EntityDesc {
                light_probes: Some(ackee_engine::scene::format::LightProbesDesc::default()),
                ..named("Light Probes")
            },
            Self::ReflectionProbe => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 2.0, 0.0],
                    ..Default::default()
                },
                reflection_probe: Some(ackee_engine::scene::format::ReflectionProbeDesc::default()),
                ..named("Reflection Probe")
            },
            Self::WindZone => EntityDesc {
                wind_zone: Some(ackee_engine::scene::format::WindZoneDesc::default()),
                ..named("Wind Zone")
            },
            Self::ReverbZone => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 3.0, 0.0],
                    ..Default::default()
                },
                reverb_zone: Some(ackee_engine::scene::format::ReverbZoneDesc::default()),
                ..named("Reverb Zone")
            },
            Self::StreamingVolume => EntityDesc {
                streaming_volume: Some(ackee_engine::scene::format::StreamingVolumeDesc::default()),
                ..named("Streaming Volume")
            },
            Self::Room => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 1.5, 0.0],
                    ..Default::default()
                },
                room: Some(ackee_engine::scene::format::RoomDesc::default()),
                ..named("Room")
            },
            Self::Portal => EntityDesc {
                transform: TransformDesc {
                    translation: [0.0, 1.05, 0.0],
                    ..Default::default()
                },
                portal: Some(ackee_engine::scene::format::PortalDesc::default()),
                ..named("Portal")
            },
            Self::TriggerBox | Self::TriggerSphere | Self::BlockingVolume => {
                let (name, shape, sensor) = match self {
                    Self::TriggerBox => (
                        "Trigger Box",
                        ShapeDesc::Cuboid {
                            half_extents: [1.0; 3],
                        },
                        true,
                    ),
                    Self::TriggerSphere => {
                        ("Trigger Sphere", ShapeDesc::Ball { radius: 1.0 }, true)
                    }
                    _ => (
                        "Blocking Volume",
                        ShapeDesc::Cuboid {
                            half_extents: [1.0; 3],
                        },
                        false,
                    ),
                };
                EntityDesc {
                    transform: TransformDesc {
                        translation: [0.0, 1.0, 0.0],
                        ..Default::default()
                    },
                    rigid_body: Some(RigidBodyDesc {
                        kind: BodyKind::Fixed,
                        ..Default::default()
                    }),
                    collider: Some(ColliderDesc {
                        shape,
                        sensor,
                        ..Default::default()
                    }),
                    ..named(name)
                }
            }
        }
    }
}

/// Edit mode: an entity of the resolved document and the world entity showing it.
#[derive(Debug, Clone)]
struct Node {
    entity: Entity,
    /// The prefab-resolved description, without children.
    resolved: EntityDesc,
    /// How many of the first children come from this entity's prefab rather than the
    /// document. All children of an inherited child are inherited too.
    inherited_children: usize,
    children: Vec<Node>,
}

impl Node {
    /// Builds the node of an entity spawned from `resolved`; `authored` is the document's
    /// description of it (`None` when it comes from a prefab).
    fn build(
        world: &World,
        entity: Entity,
        resolved: &EntityDesc,
        authored: Option<&EntityDesc>,
    ) -> Self {
        let inherited_children = match authored {
            Some(doc) if doc.prefab.is_some() => {
                resolved.children.len().saturating_sub(doc.children.len())
            }
            Some(_) => 0,
            None => resolved.children.len(),
        };
        let spawned = hierarchy::children(world, entity);
        let children = resolved
            .children
            .iter()
            .zip(spawned)
            .enumerate()
            .map(|(i, (child, &child_entity))| {
                let child_doc = authored
                    .filter(|_| i >= inherited_children)
                    .and_then(|doc| doc.children.get(i - inherited_children));
                Self::build(world, child_entity, child, child_doc)
            })
            .collect();
        Self {
            entity,
            resolved: resolved.without_children(),
            inherited_children,
            children,
        }
    }

    /// The resolved description with its children.
    fn to_desc(&self) -> EntityDesc {
        EntityDesc {
            children: self.children.iter().map(Self::to_desc).collect(),
            ..self.resolved.clone()
        }
    }

    fn visit<'a>(&'a self, path: &mut Vec<usize>, f: &mut impl FnMut(&[usize], &'a Node)) {
        f(path, self);
        for (i, child) in self.children.iter().enumerate() {
            path.push(i);
            child.visit(path, f);
            path.pop();
        }
    }
}

/// Replaces the entities of `old`'s subtree in `selection` with those at the same place in
/// `new`.
fn remap_selection(old: &Node, new: &Node, selection: &mut [Entity]) {
    for selected in selection.iter_mut() {
        if *selected == old.entity {
            *selected = new.entity;
        }
    }
    for (a, b) in old.children.iter().zip(&new.children) {
        remap_selection(a, b, selection);
    }
}

/// One module system as the editor's Systems panel shows it (Phase 26).
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleSystemRow {
    pub summary: ackee_engine::scripting_host::SystemSummary,
    /// The layer of its stage it runs in, and how many layers the stage has.
    pub layer: Option<(usize, usize)>,
}

/// One rule as the editor's Systems panel shows it (ADR 0156): a named system of the game's
/// schedule, and what switches it.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleRow {
    pub name: String,
    pub stage: ackee_engine::schedule::Stage,
    /// The module it came from; none for the engine's own.
    pub module: Option<String>,
    /// The module system that replaces it.
    pub replaced_by: Option<String>,
    /// Whether the project's `[rules]` starts it off.
    pub project_off: bool,
    /// What the scene's `rules` map sets it to, if it names it.
    pub scene: Option<bool>,
    /// Whether it runs: while playing, the live rule's switch; otherwise what the project and
    /// the scene make it.
    pub on: bool,
}

/// One module resource as the editor shows it (Phase 26): its fields with the values the world
/// holds, which the scene's `resources` map set where it names them.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleResourceRow {
    /// `module.Resource`.
    pub name: String,
    pub replicated: bool,
    /// Each field, its value, and whether the scene sets it.
    pub fields: Vec<(ackee_engine::reflect::FieldDesc, PropertyValue, bool)>,
}

/// The editor's state. The UI reads it and calls its methods; it has no UI of its own.
pub struct Editor {
    pub(crate) world: World,
    project: Option<Project>,
    /// The graphics switches of an editor with no project to keep them in ([`Self::graphics`]).
    session_graphics: ackee_project::graphics::GraphicsSection,
    pub(crate) document: SceneFile,
    pub(crate) path: Option<PathBuf>,
    pub(crate) asset_root: PathBuf,
    pub(crate) history: History,
    pub(crate) saved_state: u64,
    /// Edit mode: the resolved document's entities.
    nodes: Vec<Node>,
    /// Edit mode: where each entity is in `nodes`.
    locations: HashMap<Entity, Vec<usize>>,
    /// Play mode: the top-level entities spawned for the document when play started.
    play_entities: Vec<Entity>,
    /// Selected entities, in the order they were selected; the last is the primary one.
    selection: Vec<Entity>,
    state: PlayState,
    pub(crate) bounds: MeshBounds,
    audio: bool,
    input_map: Option<PathBuf>,
    /// Play mode: the gameplay systems (rebuilt when play starts).
    play_schedule: ackee_engine::Schedule,
    /// The game's schedule while editing, built when the Systems panel first asks where the
    /// module systems would run (Phase 26).
    layout_schedule: Option<ackee_engine::Schedule>,
    pub camera: EditorCamera,
    /// The open scene's sub-levels (Phase 43b), their entities in the document.
    pub(crate) sub_level_files: Vec<crate::sub_levels::SubLevelFile>,
    /// The prefab open on its own (Phase 47a), and the scene to go back to.
    pub(crate) prefab_edit: Option<crate::prefab_edit::PrefabEdit>,
    /// Loaded editor extensions (Phase 47e).
    pub(crate) extensions: crate::extensions::Extensions,
    /// The Path Traced view's GPU and image (Phase 48b).
    pub(crate) reference: crate::reference_view::ReferenceState,
    /// The level new top-level entities go to.
    pub(crate) active_level: u32,
    /// Models loaded for their skeletons (ragdoll tools), by path; `None` for failures.
    pub(crate) models: HashMap<PathBuf, Option<std::sync::Arc<ackee_engine::asset::ModelData>>>,
    /// How Play plays the scene: alone, or as a server with client worlds.
    pub net_play: NetPlaySettings,
    /// The client worlds while a networked play session runs.
    net_session: Option<NetPlay>,
    /// The gameplay modules, loaded again into every client world.
    modules: Vec<PathBuf>,
    /// The project's graph modules (name and directory), loaded after `modules`.
    graphs: Vec<(String, PathBuf)>,
    /// Graph breakpoints and which instances to debug.
    graph_debug: crate::graph_debug::GraphDebug,
    /// The graph run the debugger paused play at.
    graph_pause: Option<ackee_engine::script_host::GraphPause>,
    /// Terrains being edited, by manifest path in the asset directory.
    pub(crate) terrains: HashMap<PathBuf, crate::terrain::TerrainDocument>,
    /// The terrain brush stroke in progress.
    pub(crate) terrain_stroke: Option<crate::terrain::TerrainStroke>,
    /// Where the tools' GPU paths run (Phase 57): `Auto` (the default, as `[tools] device`),
    /// `Gpu` or `Cpu`. Terrain height brushes run as compute dabs only for `Gpu`: a dab is a
    /// few thousand vertices, which the CPU does sooner than a GPU's round trip.
    pub tool_device: ackee_gpu_jobs::ToolDevice,
    /// The layer of a terrain's stack that sculpting writes into (Phase 51a).
    pub(crate) terrain_layer: Option<usize>,
    /// Each stacked terrain's files and prepared graphs, by manifest path in the asset
    /// directory, kept between edits so a change rebuilds only the tiles it reaches.
    pub(crate) terrain_contexts: HashMap<PathBuf, ackee_engine::terragen::stack::StackContext>,
    /// The stack files open for editing (generator graphs, scatters, rules, splines), by
    /// full path.
    pub(crate) terrain_files: HashMap<PathBuf, crate::terrain_files::OpenTerrainFile>,
    /// What each procedural volume's last generation made (Phase 79c).
    pub(crate) procedural: crate::procedural::ProceduralCache,
    /// The brush's decal, while it is shown, and the ring image it paints.
    pub(crate) terrain_brush_decal: Option<Entity>,
    pub(crate) terrain_brush_image: Option<u32>,
    /// The model the inspector is previewing, on an entity of its own or on a scene one.
    pub(crate) preview: Option<crate::model_inspector::ModelPreview>,
    /// What the scene view hides and locks in the open scene (see `crate::level_tools`).
    pub(crate) view_state: crate::level_tools::SceneViewState,
    /// Meshes' triangles, for surface and vertex snapping and wireframes.
    pub(crate) geometry: crate::geometry::GeometryCache,
    /// The sources imported models came from, watched for changes (see `crate::import`).
    pub(crate) sources: crate::import::SourceWatch,
    /// The asset database (Phase 73): the registry of the asset directory, refreshed by the
    /// file watcher, and what the content browser asks of it (see `crate::asset_db`).
    pub(crate) asset_db: Option<crate::asset_db::AssetDatabase>,
    /// What the level-design tools have built (Phase 78, see `crate::level_design`).
    pub(crate) level_design: crate::level_design::LevelDesignState,
    /// Git or Perforce, and the content browser's status (Phase 84b, `crate::source_control`).
    pub(crate) source_control: crate::source_control::Workspace,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field("path", &self.path)
            .field("entities", &self.document.entities.len())
            .field("state", &self.state)
            .field("selection", &self.selection)
            .finish_non_exhaustive()
    }
}

const UNTITLED: &str = "untitled.ron";

impl Editor {
    /// Opens the editor on `world`. Insert a `Renderer` into the world first to see the
    /// scene; without one the editor works headless (for tests and tools).
    pub fn new(mut world: World, options: EditorOptions) -> Result<Self, String> {
        let project = options.project.as_deref().map(Project::load).transpose()?;
        let mut extension_paths = options.extensions.clone();
        if let Some(project) = &project {
            extension_paths.extend(project.manifest.editor.extension_paths(&project.dir));
        }
        if world.resource::<Time>().is_none() {
            world.insert_resource(Time::default());
        }
        if world.resource::<Input>().is_none() {
            world.insert_resource(Input::default());
        }
        // The game's host: the engine's calls and query terms (`CrowdAgent`, Phase 67a) are
        // there, so a module that names them loads here as it does in the player.
        ackee_engine::character_api::ensure_script_host(&mut world);
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for module in &options.modules {
                match host.load_module(world, module) {
                    Ok(_) => {}
                    Err(error) => {
                        ackee_engine::core::log::error!(%error, "cannot load gameplay module")
                    }
                }
            }
        });
        let graphs = project
            .as_ref()
            .map(Project::graph_modules)
            .unwrap_or_default();
        for (name, dir) in &graphs {
            if let Err(error) = ackee_engine::load_graph_module(&mut world, name, dir) {
                ackee_engine::core::log::error!(%error, module = %name, "cannot load graph module");
            }
        }

        let scene_path = options
            .scene
            .clone()
            .or_else(|| project.as_ref().and_then(Project::scene_path));
        let input_map = options
            .input_map
            .clone()
            .or_else(|| project.as_ref().and_then(Project::input_path));
        let fallback_root = project
            .as_ref()
            .map(|p| p.dir.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());

        let user_file = project
            .as_ref()
            .map(|p| crate::graph_debug::UserFile::load(&p.dir))
            .unwrap_or_default();
        let mut editor = Self {
            world,
            project,
            session_graphics: Default::default(),
            document: SceneFile::default(),
            path: None,
            asset_root: fallback_root,
            history: History::default(),
            saved_state: 0,
            nodes: Vec::new(),
            locations: HashMap::new(),
            play_entities: Vec::new(),
            selection: Vec::new(),
            state: PlayState::Editing,
            sub_level_files: Vec::new(),
            prefab_edit: None,
            extensions: Default::default(),
            reference: Default::default(),
            active_level: 0,
            bounds: MeshBounds::default(),
            audio: options.audio,
            input_map,
            play_schedule: ackee_engine::Schedule::new(),
            layout_schedule: None,
            models: HashMap::new(),
            camera: EditorCamera::default(),
            net_play: NetPlaySettings::default(),
            net_session: None,
            modules: options.modules.clone(),
            graphs,
            graph_debug: crate::graph_debug::GraphDebug {
                breakpoints: user_file.graph_breakpoints.into_iter().collect(),
                options: user_file.graph_breakpoint_options.into_iter().collect(),
                data: user_file.graph_data_breakpoints.into_iter().collect(),
                ..Default::default()
            },
            graph_pause: None,
            terrains: HashMap::new(),
            terrain_stroke: None,
            tool_device: ackee_gpu_jobs::ToolDevice::Auto,
            terrain_layer: None,
            terrain_contexts: HashMap::new(),
            terrain_files: HashMap::new(),
            procedural: Default::default(),
            terrain_brush_decal: None,
            terrain_brush_image: None,
            preview: None,
            view_state: Default::default(),
            geometry: Default::default(),
            sources: Default::default(),
            asset_db: None,
            level_design: Default::default(),
            source_control: Default::default(),
        };
        match scene_path {
            Some(path) => editor.open_scene(&path)?,
            None => editor.new_scene(),
        }
        // An extension that does not load is reported, not a reason to stay closed.
        for path in extension_paths {
            if let Err(error) = editor.load_extension(&path) {
                editor.extensions.report(error);
            }
        }
        // The project's graphics switches, over whatever scene is opened.
        let graphics = editor.graphics().overrides();
        ackee_engine::render_volumes::set_project_graphics(&mut editor.world, &graphics);
        editor.refresh_graphics();
        Ok(editor)
    }

    // ----- Accessors ---------------------------------------------------------------------

    /// The game's schedule as text (every stage, its layers, each system's declaration), as it
    /// runs while playing and as it would run otherwise.
    pub fn describe_schedule(&mut self) -> String {
        let schedule = match self.state {
            PlayState::Editing => self
                .layout_schedule
                .get_or_insert_with(|| ackee_engine::game::game_schedule(false)),
            _ => &mut self.play_schedule,
        };
        schedule.describe(&mut self.world)
    }

    /// The loaded modules' systems (Phase 26), each with the layer of its stage it runs in: the
    /// play schedule's while playing, the game's schedule as it would be otherwise.
    pub fn module_systems(&mut self) -> Vec<ModuleSystemRow> {
        let summaries = self
            .world
            .resource::<ScriptHost>()
            .map(ScriptHost::systems)
            .unwrap_or_default();
        if summaries.is_empty() {
            return Vec::new();
        }
        let schedule = match self.state {
            PlayState::Editing => self
                .layout_schedule
                .get_or_insert_with(|| ackee_engine::game::game_schedule(false)),
            _ => &mut self.play_schedule,
        };
        let mut layers: std::collections::HashMap<String, (usize, usize)> = Default::default();
        for stage in ackee_engine::schedule::Stage::ALL {
            let order = schedule.run_order(stage, &mut self.world);
            let count = order.len();
            for (layer, systems) in order.into_iter().enumerate() {
                for label in systems {
                    layers.insert(label, (layer, count));
                }
            }
        }
        let stage_index = |stage: &str| {
            ["PreUpdate", "FixedUpdate", "Update", "PostUpdate"]
                .iter()
                .position(|s| *s == stage)
                .unwrap_or(4)
        };
        let mut rows: Vec<ModuleSystemRow> = summaries
            .into_iter()
            .map(|summary| {
                let layer = layers.get(&summary.label).copied();
                ModuleSystemRow { summary, layer }
            })
            .collect();
        // In the order they run: by stage, then by layer, then by label.
        rows.sort_by(|a, b| {
            (
                stage_index(a.summary.stage),
                a.layer.map(|l| l.0),
                &a.summary.label,
            )
                .cmp(&(
                    stage_index(b.summary.stage),
                    b.layer.map(|l| l.0),
                    &b.summary.label,
                ))
        });
        rows
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    pub fn document(&self) -> &SceneFile {
        &self.document
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// The gameplay modules the editor loaded (C++ or Rust libraries).
    pub fn modules(&self) -> &[PathBuf] {
        &self.modules
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn project_mut(&mut self) -> Option<&mut Project> {
        self.project.as_mut()
    }

    /// The graphics switches laid over every scene: the project's `[graphics]`, or with no
    /// project open, the ones this session set. A switch that is absent is each scene's own.
    pub fn graphics(&self) -> &ackee_project::graphics::GraphicsSection {
        match &self.project {
            Some(project) => &project.manifest.graphics,
            None => &self.session_graphics,
        }
    }

    /// Sets the graphics switches: they are in force in the view from the next frame, and
    /// written to the project's `ackee.toml`, where the game starts from them too. With no
    /// project open they last as long as the editor does.
    pub fn set_graphics(
        &mut self,
        graphics: ackee_project::graphics::GraphicsSection,
    ) -> Result<(), String> {
        ackee_engine::render_volumes::set_project_graphics(&mut self.world, &graphics.overrides());
        let saved = match self.project.as_mut() {
            Some(project) => {
                project.manifest.graphics = graphics;
                project.save_settings()
            }
            None => {
                self.session_graphics = graphics;
                Ok(())
            }
        };
        // While nothing plays no schedule blends the settings, so the view is given the
        // scene's own again and then the switches over it. A game blends every frame.
        if self.is_editing() {
            apply_environment(&mut self.world, self.document.environment.clone());
            self.refresh_graphics();
        }
        saved
    }

    /// Lays the graphics switches over the environment just applied. An editor that is not
    /// playing applies a scene's environment as it is; the switches are the layer over it.
    fn refresh_graphics(&mut self) {
        if !self.graphics().is_empty() {
            ackee_engine::render_volumes::apply_scene_with_overrides(&mut self.world);
        }
    }

    /// The id an entity is saved under in the scene, when it has a lasting one (entities
    /// inherited from prefabs get runtime ids that don't).
    pub fn saved_scene_id(&self, entity: Entity) -> Option<u64> {
        ids::scene_id_of(&self.world, entity).filter(|&id| id < RUNTIME_IDS_START)
    }

    /// The id an entity is addressed by, including the runtime ids entities inherited from
    /// prefabs are given. [`Editor::saved_scene_id`] is the one that lasts.
    pub fn scene_id(&self, entity: Entity) -> Option<u64> {
        ids::scene_id_of(&self.world, entity)
    }

    /// The live entity with a scene id.
    pub fn entity_with_scene_id(&self, id: u64) -> Option<Entity> {
        ids::entity_for_id(&self.world, id)
    }

    /// The project's collision layers, or just `default` without a project. Invalid settings
    /// (a duplicate name, an unknown layer in `ignore`) are an error.
    pub fn collision_layers(&self) -> Result<ackee_engine::physics::CollisionLayers, String> {
        match &self.project {
            Some(project) => {
                let layers = &project.manifest.physics.layers;
                ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
            }
            None => Ok(Default::default()),
        }
    }

    /// Sets the project's collision layers from a table and applies them to the scene's
    /// physics (and play mode's) right away.
    pub fn set_collision_layers(
        &mut self,
        layers: &ackee_engine::physics::CollisionLayers,
    ) -> Result<(), String> {
        let project = self.project.as_mut().ok_or("no project is open")?;
        project.manifest.physics.layers = ackee_project::PhysicsLayersSection {
            // `default` is always layer 0; it isn't listed.
            names: layers.names()[1..].to_vec(),
            ignore: layers.ignored_pairs(),
        };
        self.apply_collision_layers();
        Ok(())
    }

    /// Gives the world's physics the project's collision layers.
    fn apply_collision_layers(&mut self) {
        let layers = match self.collision_layers() {
            Ok(layers) => layers,
            Err(error) => {
                ackee_engine::core::log::error!(%error, "invalid [physics.layers]; using `default` only");
                Default::default()
            }
        };
        if self
            .world
            .resource::<ackee_engine::physics::Physics>()
            .is_some()
        {
            self.world
                .resource_scope::<ackee_engine::physics::Physics, _>(|world, physics| {
                    physics.set_collision_layers(world, layers);
                });
        }
    }

    /// Writes the project's `[game]`, `[physics.layers]` and `[window]` settings to
    /// `ackee.toml`.
    pub fn save_project_settings(&self) -> Result<(), String> {
        self.project
            .as_ref()
            .ok_or("no project is open")?
            .save_settings()
    }

    pub fn scene_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Directory that asset paths in the scene are relative to (the scene's directory).
    pub fn asset_root(&self) -> &Path {
        &self.asset_root
    }

    pub fn scene_title(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(|| UNTITLED.to_owned(), |n| n.to_string_lossy().into_owned());
        if self.is_dirty() {
            format!("{name}*")
        } else {
            name
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.history.state_id() != self.saved_state
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn is_editing(&self) -> bool {
        self.state == PlayState::Editing
    }

    // ----- Selection ---------------------------------------------------------------------

    /// The primary selected entity: the one selected last.
    pub fn selection(&self) -> Option<Entity> {
        self.selection
            .iter()
            .rev()
            .copied()
            .find(|&e| self.world.is_alive(e))
    }

    /// Every selected entity, in the order they were selected.
    pub fn selected(&self) -> Vec<Entity> {
        self.selection
            .iter()
            .copied()
            .filter(|&e| self.world.is_alive(e))
            .collect()
    }

    pub fn is_selected(&self, entity: Entity) -> bool {
        self.world.is_alive(entity) && self.selection.contains(&entity)
    }

    /// Selects just `entity`, or nothing.
    pub fn select(&mut self, entity: Option<Entity>) {
        self.selection = entity.into_iter().collect();
    }

    /// Selects `entities`; the last becomes the primary selection.
    pub fn set_selection(&mut self, entities: Vec<Entity>) {
        let mut unique = Vec::with_capacity(entities.len());
        for entity in entities {
            if !unique.contains(&entity) {
                unique.push(entity);
            }
        }
        self.selection = unique;
    }

    /// Adds `entity` to the selection (as the primary one), or removes it if it was
    /// selected.
    pub fn toggle_selected(&mut self, entity: Entity) {
        if let Some(position) = self.selection.iter().position(|&e| e == entity) {
            self.selection.remove(position);
        } else {
            self.selection.push(entity);
        }
    }

    /// Selects the hierarchy rows from the primary selection to `entity` (inclusive), with
    /// `entity` as the new primary selection.
    pub fn select_range(&mut self, entity: Entity) {
        let rows: Vec<Entity> = self.hierarchy().into_iter().map(|r| r.entity).collect();
        let (Some(anchor), Some(end)) = (
            self.selection()
                .and_then(|a| rows.iter().position(|&e| e == a)),
            rows.iter().position(|&e| e == entity),
        ) else {
            self.select(Some(entity));
            return;
        };
        let mut range: Vec<Entity> = if anchor <= end {
            rows[anchor..=end].to_vec()
        } else {
            rows[end..=anchor].iter().rev().copied().collect()
        };
        // Keep `entity` last, so it is the primary selection.
        range.retain(|&e| e != entity);
        range.push(entity);
        self.selection = range;
    }

    // ----- Entities ----------------------------------------------------------------------

    /// The top-level document index of an entity (edit mode; `None` for children).
    pub fn index_of(&self, entity: Entity) -> Option<usize> {
        match self.locations.get(&entity)?.as_slice() {
            [index] if self.is_editing() => Some(*index),
            _ => None,
        }
    }

    /// Where an entity is in the document (edit mode). `None` for entities that aren't in
    /// the scene and for children inherited from a prefab.
    pub fn path_of(&self, entity: Entity) -> Option<EntityPath> {
        if !self.is_editing() {
            return None;
        }
        self.tree_to_doc(self.locations.get(&entity)?)
    }

    /// The edit-mode entity of a top-level document index.
    pub fn entity_at(&self, index: usize) -> Option<Entity> {
        self.entity_at_path(&[index])
    }

    /// The edit-mode entity at a document path.
    pub fn entity_at_path(&self, path: &[usize]) -> Option<Entity> {
        if !self.is_editing() {
            return None;
        }
        self.doc_to_tree(path)
            .and_then(|tree| self.node(&tree))
            .map(|n| n.entity)
    }

    /// The entity's parent.
    pub fn parent_of(&self, entity: Entity) -> Option<Entity> {
        match self.state {
            PlayState::Editing => {
                let location = self.locations.get(&entity)?;
                let (_, parent) = location.split_last()?;
                if parent.is_empty() {
                    None
                } else {
                    self.node(parent).map(|n| n.entity)
                }
            }
            _ => hierarchy::parent(&self.world, entity),
        }
    }

    /// The entity's children, in order.
    pub fn children_of(&self, entity: Entity) -> Vec<Entity> {
        match self.state {
            PlayState::Editing => self
                .locations
                .get(&entity)
                .and_then(|location| self.node(location))
                .map(|n| n.children.iter().map(|c| c.entity).collect())
                .unwrap_or_default(),
            _ => hierarchy::children(&self.world, entity).to_vec(),
        }
    }

    /// The prefab-resolved description of an entity, without its children: in edit mode
    /// what the document says, in play mode what the entity was spawned from.
    pub fn description(&self, entity: Entity) -> Option<EntityDesc> {
        match self.state {
            PlayState::Editing => self
                .locations
                .get(&entity)
                .and_then(|location| self.node(location))
                .map(|n| n.resolved.clone()),
            _ => self
                .world
                .get::<SceneEntity>(entity)
                .map(|s| s.source.clone()),
        }
    }

    /// The document's (unresolved) description of an entity, with prefab overrides only.
    pub fn instance(&self, entity: Entity) -> Option<&EntityDesc> {
        history::entity_at(&self.document, &self.path_of(entity)?)
    }

    /// The resolved prefab of an entity that is a prefab instance (edit mode): what it
    /// inherits and cannot remove.
    pub fn prefab_template(&self, entity: Entity) -> Option<EntityDesc> {
        let instance = self.instance(entity)?;
        prefab::template(instance, &self.asset_root).ok().flatten()
    }

    /// The entity's transform, relative to its parent.
    pub fn transform(&self, entity: Entity) -> Option<Transform> {
        self.world.get::<Transform>(entity).copied()
    }

    /// The entity's transform in world space.
    pub fn world_transform(&self, entity: Entity) -> Option<Transform> {
        hierarchy::world_transform(&self.world, entity)
    }

    fn node(&self, tree_path: &[usize]) -> Option<&Node> {
        let (&first, rest) = tree_path.split_first()?;
        let mut node = self.nodes.get(first)?;
        for &index in rest {
            node = node.children.get(index)?;
        }
        Some(node)
    }

    /// The children list holding the node at `tree_path`, and its index there.
    fn node_slot(&mut self, tree_path: &[usize]) -> Option<(&mut Vec<Node>, usize)> {
        let (&last, parents) = tree_path.split_last()?;
        let mut list = &mut self.nodes;
        for &index in parents {
            list = &mut list.get_mut(index)?.children;
        }
        Some((list, last))
    }

    /// The path in `nodes` of a document path.
    fn doc_to_tree(&self, path: &[usize]) -> Option<Vec<usize>> {
        let (&first, rest) = path.split_first()?;
        let mut tree = vec![first];
        let mut node = self.nodes.get(first);
        for &index in rest {
            let parent = node?;
            let tree_index = parent.inherited_children + index;
            tree.push(tree_index);
            node = parent.children.get(tree_index);
        }
        Some(tree)
    }

    /// The document path of a path in `nodes`: `None` inside inherited prefab children.
    fn tree_to_doc(&self, tree_path: &[usize]) -> Option<EntityPath> {
        let (&first, rest) = tree_path.split_first()?;
        let mut path = vec![first];
        let mut node = self.nodes.get(first)?;
        for &index in rest {
            path.push(index.checked_sub(node.inherited_children)?);
            node = node.children.get(index)?;
        }
        Some(path)
    }

    fn reindex(&mut self) {
        let mut locations = HashMap::new();
        for (i, node) in self.nodes.iter().enumerate() {
            node.visit(&mut vec![i], &mut |path, node| {
                locations.insert(node.entity, path.to_vec());
            });
        }
        self.locations = locations;
    }

    /// The document paths of `entities`, sorted, leaving out entities whose ancestor is
    /// among them (moving or deleting the ancestor takes them along).
    pub(crate) fn topmost_paths(&self, entities: &[Entity]) -> Result<Vec<EntityPath>, String> {
        let mut paths = entities
            .iter()
            .map(|&e| self.authored_path(e))
            .collect::<Result<Vec<_>, _>>()?;
        paths.sort();
        paths.dedup();
        let all = paths.clone();
        paths.retain(|p| !all.iter().any(|q| q.len() < p.len() && p.starts_with(q)));
        Ok(paths)
    }

    pub(crate) fn authored_path(&self, entity: Entity) -> Result<EntityPath, String> {
        self.require_editing()?;
        match self.locations.get(&entity) {
            None => Err("the entity is not part of the scene".into()),
            Some(location) => self.tree_to_doc(location).ok_or_else(|| {
                "the entity comes from its parent's prefab and can't be changed on its own".into()
            }),
        }
    }

    // ----- Scene files -------------------------------------------------------------------

    /// Starts a new, unsaved scene with a light, a camera and a floor.
    pub fn new_scene(&mut self) {
        self.prefab_edit = None;
        self.stop();
        let floor = EntityDesc {
            name: Some("Floor".into()),
            ..Preset::Plane.entity()
        };
        self.document = SceneFile {
            entities: vec![
                Preset::DirectionalLight.entity(),
                Preset::Camera.entity(),
                floor,
            ],
            ..Default::default()
        };
        self.path = None;
        self.sub_level_files.clear();
        self.active_level = 0;
        self.after_document_replaced();
    }

    pub fn open_scene(&mut self, path: &Path) -> Result<(), String> {
        let path =
            ackee_project::normalize(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let scene = SceneFile::load(&path).map_err(|e| e.to_string())?;
        self.stop();
        self.prefab_edit = None;
        self.document = scene;
        self.asset_root = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.path = Some(path);
        self.merge_sub_levels()?;
        self.after_document_replaced();
        ackee_engine::core::log::info!(scene = %self.scene_title(), "opened scene");
        Ok(())
    }

    /// Replaces the document (keeping its file) with contents that count as unsaved.
    pub(crate) fn replace_document_unsaved(&mut self, scene: SceneFile) {
        self.stop();
        self.document = scene;
        self.after_document_replaced();
        // Nothing the history holds is the saved state now.
        self.saved_state = u64::MAX;
    }

    pub(crate) fn after_document_replaced(&mut self) {
        // Every authored entity gets an id, so properties can refer to it. Older scenes
        // gain them on their next save.
        self.document.assign_missing_ids();
        // Unsaved terrain edits go with the document.
        self.terrain_stroke = None;
        self.terrains.clear();
        self.history.clear();
        self.saved_state = self.history.state_id();
        self.selection.clear();
        self.bounds.clear();
        self.geometry.clear();
        self.load_view_state();
        self.install_game_resources();
        self.rebuild();
        self.frame_all();
    }

    /// (Re)creates physics, audio, globals and asset locations for the current scene.
    fn install_game_resources(&mut self) {
        let scene = self
            .path
            .clone()
            .unwrap_or_else(|| self.asset_root.join(UNTITLED));
        let save_dir = self.asset_root.join("saves");
        GamePlugin {
            assets: GameAssets {
                root: self.asset_root.clone(),
                scene,
                save_dir,
            },
            input_map: self.input_map.clone(),
            audio_output: self.audio,
            hot_reload: true,
            physics_layers: Default::default(),
            net: self.net_config(),
        }
        .insert_resources(&mut self.world);
        // The project's `[game] save_version`, as a packaged game writes it.
        let game = (self.project.as_ref()).and_then(|p| p.manifest.game.as_ref());
        let saves = ackee_engine::game::SaveSettings {
            version: game.map_or(0, |game| game.save_version),
            world_edits: game.is_some_and(|game| game.save_world_edits),
        };
        self.world.insert_resource(saves);
        let streaming = (self.project.as_ref()).map(|p| p.manifest.streaming.look_ahead);
        self.world
            .insert_resource(ackee_engine::look_ahead::LookAhead::new(
                streaming.unwrap_or_default(),
            ));
        let stream_over = self
            .project
            .as_ref()
            .and_then(|p| p.manifest.audio.stream_over_kb);
        ackee_engine::audio::set_stream_over_kb(&mut self.world, stream_over);
        if let Some(audio) = self.project.as_ref().map(|p| p.manifest.audio.clone())
            && let Err(error) = ackee_engine::audio::configure_mix(&mut self.world, &audio)
        {
            ackee_engine::core::log::warn!(%error, "the project's [audio] mix is not used");
        }
        self.apply_collision_layers();
    }

    /// The project's `[net]` settings (the defaults without a project).
    fn net_config(&self) -> ackee_engine::net::NetConfig {
        let section = self
            .project
            .as_ref()
            .map(|p| p.manifest.net.clone())
            .unwrap_or_default();
        ackee_engine::net::NetConfig {
            tick_rate: section.tick_rate,
            snapshot_rate: section.snapshot_rate,
            port: section.port,
            max_clients: section.max_clients,
            rejoin_grace: std::time::Duration::from_secs(u64::from(section.rejoin_grace)),
            voice_chat: section.voice_chat,
            host_migration: section.host_migration,
        }
    }

    /// A client world for networked play: the scene's resolved entities, the game's
    /// resources, its own script host with the editor's modules, and (when the editor renders)
    /// its own renderer on the same GPU.
    fn new_play_world(&self, descriptions: &[EntityDesc]) -> Result<World, String> {
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(ackee_engine::core::FixedTime::default());
        world.insert_resource(Input::default());
        if let Some(renderer) = self.world.resource::<ackee_engine::render::Renderer>() {
            ackee_engine::render::insert_renderer(&mut world, renderer.offscreen_sharing(640, 360));
        }
        let mut host = ScriptHost::new();
        ackee_engine::character_api::install(&mut host);
        host.set_despawn_cleanup(Some(ackee_engine::game::release_entity));
        for module in &self.modules {
            host.load_module(&mut world, module)
                .map_err(|e| format!("a client cannot load `{}`: {e}", module.display()))?;
        }
        world.insert_resource(host);
        for (name, dir) in &self.graphs {
            ackee_engine::load_graph_module(&mut world, name, dir)
                .map_err(|e| format!("a client cannot load graph module `{name}`: {e}"))?;
        }
        let scene = self
            .path
            .clone()
            .unwrap_or_else(|| self.asset_root.join(UNTITLED));
        GamePlugin {
            assets: GameAssets {
                root: self.asset_root.clone(),
                scene,
                save_dir: self.asset_root.join("saves"),
            },
            input_map: self.input_map.clone(),
            audio_output: false,
            hot_reload: false,
            physics_layers: self.collision_layers().unwrap_or_default(),
            net: self.net_config(),
        }
        .insert_resources(&mut world);
        apply_environment(&mut world, self.document.environment.clone());
        if let Some(globals) = world.resource_mut::<Globals>() {
            globals.0.clone_from(&self.document.globals);
        }
        for desc in descriptions {
            let entity = world.spawn();
            attach_entity_tree(&mut world, entity, desc, &self.asset_root);
        }
        crate::terrain::override_edited_tiles(&self.terrains, &self.asset_root, &mut world);
        finish_entity_refs(&mut world);
        let registry = ackee_engine::replication::build_registry(&world);
        world.insert_resource(registry);
        Ok(world)
    }

    /// Makes the play world a server and starts the client worlds (`net_play`).
    fn start_net_play(&mut self) -> Result<(), String> {
        let settings = self.net_play.clone();
        if settings.mode == NetPlayMode::Standalone {
            return Ok(());
        }
        // The game plugin builds the registry at startup; play mode builds it here.
        let registry = ackee_engine::replication::build_registry(&self.world);
        self.world.insert_resource(registry);
        let hub = ackee_engine::net::LoopbackHub::new();
        let server = hub
            .server()
            .ok_or("the loopback hub already has a server")?;
        ackee_engine::netplay::start_server(&mut self.world, server, settings.mode.role())?;
        let descriptions: Vec<EntityDesc> = self
            .document
            .entities
            .iter()
            .map(|desc| self.resolve(desc))
            .collect();
        let mut clients = Vec::new();
        for index in 0..settings.clients.clamp(1, crate::pie::MAX_CLIENTS) {
            let mut world = self.new_play_world(&descriptions)?;
            ackee_engine::netplay::start_client(
                &mut world,
                hub.client_with_conditions(settings.conditions),
            )?;
            clients.push(PlayClient {
                world,
                schedule: game_schedule(true),
                label: format!("Client {}", index + 1),
            });
        }
        ackee_engine::core::log::info!(
            mode = settings.mode.label(),
            clients = clients.len(),
            "networked play"
        );
        self.net_session = Some(NetPlay {
            _hub: hub,
            clients,
            focus: None,
        });
        Ok(())
    }

    /// Ends a networked play session: clients leave, then the server stops.
    fn stop_net_play(&mut self) {
        if let Some(mut session) = self.net_session.take() {
            for client in &mut session.clients {
                ackee_engine::netplay::stop(&mut client.world);
            }
            ackee_engine::netplay::stop(&mut self.world);
        }
    }

    // ----- Networked play ------------------------------------------------------------------

    /// The client worlds of the running networked play session (none otherwise).
    pub fn play_clients(&self) -> usize {
        self.net_session.as_ref().map_or(0, |s| s.clients.len())
    }

    /// A client world of the running networked play session.
    pub fn play_client_world(&self, index: usize) -> Option<&World> {
        Some(&self.net_session.as_ref()?.clients.get(index)?.world)
    }

    pub fn play_client_world_mut(&mut self, index: usize) -> Option<&mut World> {
        Some(&mut self.net_session.as_mut()?.clients.get_mut(index)?.world)
    }

    /// A client world's name ("Client 1").
    pub fn play_client_label(&self, index: usize) -> Option<&str> {
        Some(&self.net_session.as_ref()?.clients.get(index)?.label)
    }

    /// Sends keyboard and mouse input to a client world (`None`: the editor's own world).
    pub fn focus_play_client(&mut self, index: Option<usize>) {
        if let Some(session) = &mut self.net_session {
            session.focus = index.filter(|&i| i < session.clients.len());
        }
    }

    /// The client world that gets input, if one does.
    pub fn focused_play_client(&self) -> Option<usize> {
        self.net_session.as_ref()?.focus
    }

    /// The input of the world that has the keyboard and mouse: the focused client's, or the
    /// editor's own.
    pub fn game_input_mut(&mut self) -> Option<&mut Input> {
        match self.focused_play_client() {
            Some(index) => self.play_client_world_mut(index)?.resource_mut::<Input>(),
            None => self.world.resource_mut::<Input>(),
        }
    }

    /// What every world of the networked play session sees: the server first, then the
    /// clients. Empty while not playing networked.
    pub fn net_stats(&self) -> Vec<NetPlayStats> {
        let Some(session) = &self.net_session else {
            return Vec::new();
        };
        let mut stats: Vec<NetPlayStats> = crate::pie::server_stats(&self.world, "Server")
            .into_iter()
            .collect();
        stats.extend(
            session
                .clients
                .iter()
                .filter_map(|c| crate::pie::client_stats(&c.world, &c.label)),
        );
        stats
    }

    /// Saves to the current path. Fails for a scene that has never been saved.
    pub fn save(&mut self) -> Result<PathBuf, String> {
        if self.prefab_edit.is_some() {
            return self.save_prefab();
        }
        let path = self
            .path
            .clone()
            .ok_or("this scene has no file yet; use Save As")?;
        self.finish_terrain_stroke();
        self.save_terrains()?;
        let existed = path.exists();
        self.check_out_for_write(&path)?;
        self.save_levels(&path)?;
        self.after_write(&path, existed);
        self.saved_state = self.history.state_id();
        ackee_engine::core::log::info!(path = %path.display(), "saved scene");
        // The asset database's rules run on save (Phase 73e), not only at the next poll.
        if self.asset_db.is_some() {
            let _ = self.refresh_asset_db();
        }
        Ok(path)
    }

    /// Saves under a new file name in the asset directory (asset paths in the scene are
    /// relative to it, so scenes can't move elsewhere).
    pub fn save_as(&mut self, file_name: &str) -> Result<PathBuf, String> {
        let file_name = file_name.trim();
        if file_name.is_empty() || file_name.contains(['/', '\\']) || file_name.starts_with('.') {
            return Err(format!("`{file_name}` is not a valid file name"));
        }
        let file_name = if file_name.ends_with(".ron") {
            file_name.to_owned()
        } else {
            format!("{file_name}.ron")
        };
        let path = self.asset_root.join(file_name);
        self.finish_terrain_stroke();
        self.save_terrains()?;
        self.save_levels(&path)?;
        self.path = Some(path.clone());
        self.saved_state = self.history.state_id();
        // Hidden and locked entities follow the scene to its new name.
        self.save_view_state();
        self.install_game_resources();
        Ok(path)
    }

    // ----- Keeping the world in sync with the document -----------------------------------

    fn resolve(&self, desc: &EntityDesc) -> EntityDesc {
        prefab::resolve(desc, &self.asset_root).unwrap_or_else(|error| {
            ackee_engine::core::log::error!(%error, "cannot resolve prefab; showing the instance alone");
            EntityDesc {
                prefab: None,
                ..desc.clone()
            }
        })
    }

    /// Spawns a resolved entity tree, as child `index` of `parent` when given.
    fn spawn_resolved(
        &mut self,
        resolved: &EntityDesc,
        authored: &EntityDesc,
        parent: Option<(Entity, usize)>,
    ) -> Node {
        let entity = self.world.spawn();
        attach_entity_tree(&mut self.world, entity, resolved, &self.asset_root);
        if resolved.terrain.is_some() {
            crate::terrain::override_edited_tiles(
                &self.terrains,
                &self.asset_root,
                &mut self.world,
            );
        }
        // References to this entity (or from it) that were waiting can be set now.
        resolve_entity_refs(&mut self.world);
        if let Some((parent, index)) = parent
            && let Err(error) =
                hierarchy::set_parent_at(&mut self.world, entity, Some(parent), index, false)
        {
            ackee_engine::core::log::error!(%error, "cannot parent a scene entity");
        }
        Node::build(&self.world, entity, resolved, Some(authored))
    }

    /// Despawns whatever is in the world and spawns the document, returning its top-level
    /// entities and their resolved descriptions.
    fn spawn_document(&mut self) -> Vec<(Entity, EntityDesc)> {
        clear_scene(&mut self.world);
        apply_environment(&mut self.world, self.document.environment.clone());
        self.refresh_graphics();
        if let Some(globals) = self.world.resource_mut::<Globals>() {
            globals.0.clone_from(&self.document.globals);
        }
        let descriptions = self.document.entities.clone();
        let spawned = descriptions
            .iter()
            .map(|desc| {
                let resolved = self.resolve(desc);
                let entity = self.world.spawn();
                attach_entity_tree(&mut self.world, entity, &resolved, &self.asset_root);
                (entity, resolved)
            })
            .collect();
        crate::terrain::override_edited_tiles(&self.terrains, &self.asset_root, &mut self.world);
        finish_entity_refs(&mut self.world);
        spawned
    }

    /// The resolved top-level entities with their children (edit mode), or the play world's
    /// sources.
    pub(crate) fn resolved_entities(&self) -> Vec<EntityDesc> {
        match self.state {
            PlayState::Editing => self.nodes.iter().map(Node::to_desc).collect(),
            _ => self
                .document
                .entities
                .iter()
                .map(|d| self.resolve(d))
                .collect(),
        }
    }

    /// Respawns the edit-mode world from the document, keeping the selection.
    pub(crate) fn rebuild(&mut self) {
        let selected: Vec<Vec<usize>> = self
            .selection
            .iter()
            .filter_map(|e| self.locations.get(e).cloned())
            .collect();
        let spawned = self.spawn_document();
        self.nodes = spawned
            .iter()
            .zip(&self.document.entities)
            .map(|((entity, resolved), doc)| Node::build(&self.world, *entity, resolved, Some(doc)))
            .collect();
        self.reindex();
        self.selection = selected
            .iter()
            .filter_map(|path| self.node(path).map(|n| n.entity))
            .collect();
    }

    /// Applies an edit to the document and the world. Batches apply edit by edit, and a
    /// failure undoes what the batch already applied.
    pub(crate) fn apply_edit(&mut self, edit: &Edit) -> Result<(), String> {
        if matches!(
            edit,
            Edit::File { .. } | Edit::Rename { .. } | Edit::Import { .. }
        ) && let Some(db) = &mut self.asset_db
        {
            // Files changed: the asset database looks again before its next answer.
            db.dirty = true;
        }
        if let Edit::Batch(edits) = edit {
            for (done, part) in edits.iter().enumerate() {
                if let Err(error) = self.apply_edit(part) {
                    for applied in edits[..done].iter().rev() {
                        self.apply_edit(&applied.inverse())
                            .expect("undoing an edit that was just applied");
                    }
                    return Err(error);
                }
            }
            return Ok(());
        }
        if let Edit::Graph { .. } = edit {
            return Err("graph edits belong to a graph document".into());
        }
        if let Edit::Recipe { .. } = edit {
            return Err("recipe edits belong to a character creator session".into());
        }
        if let Edit::TerrainPatch {
            terrain,
            tile,
            rect,
            after,
            ..
        } = edit
        {
            return self.apply_terrain_patch(terrain, *tile, *rect, after);
        }
        if let Edit::TerrainStack { terrain, after, .. } = edit {
            return self.apply_terrain_stack(terrain, after);
        }
        if let Edit::Import { record, present } = edit {
            return self.apply_import(record, *present);
        }
        if let Edit::Rename { from, to } = edit {
            self.check_out_for_write(&self.asset_root.join(from))?;
            let name = |path: &Path| path.to_string_lossy().replace('\\', "/");
            return ackee_engine::assetdb::ops::move_file(&self.asset_root, &name(from), &name(to));
        }
        if let Edit::File { path, after, .. } = edit {
            let full = self.asset_root.join(path);
            let existed = full.exists();
            if existed {
                self.check_out_for_write(&full)?;
            }
            match after {
                Some(text) => {
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
                    }
                    std::fs::write(&full, text)
                        .map_err(|e| format!("cannot write `{}`: {e}", full.display()))?;
                    self.after_write(&full, existed);
                }
                None => {
                    if full.exists() {
                        std::fs::remove_file(&full)
                            .map_err(|e| format!("cannot remove `{}`: {e}", full.display()))?;
                    }
                }
            }
            if path.to_string_lossy().ends_with(".water.ron") {
                self.refresh_water(path);
            }
            // A sky asset the scene draws is drawn again from what the file now says
            // (Phase 50g): an edit of it, or the undo of one.
            let relative = path.to_string_lossy().replace('\\', "/");
            if relative.ends_with(".sky.ron")
                && self.environment().skybox.as_deref() == Some(relative.as_str())
            {
                self.reload_sky();
            }
            return Ok(());
        }
        self.ensure_level_files(edit);
        edit.apply(&mut self.document)?;
        self.apply_to_world(edit);
        self.reindex();
        Ok(())
    }

    fn apply_to_world(&mut self, edit: &Edit) {
        match edit {
            Edit::Entity { path, .. } => self.sync_entity(path),
            Edit::Insert { path, entity } => {
                let resolved = self.resolve(entity);
                let (parent, index) = self.parent_slot(path);
                let node = self.spawn_resolved(&resolved, entity, parent);
                let tree_parent = self
                    .doc_to_tree(&path[..path.len() - 1])
                    .unwrap_or_default();
                self.children_list(&tree_parent).insert(index, node);
            }
            Edit::Remove { path, .. } => {
                let tree = self.doc_to_tree(path).expect("the document had the entity");
                let (list, index) = self.node_slot(&tree).expect("a node for every entity");
                let node = list.remove(index);
                despawn_entity(&mut self.world, node.entity);
            }
            Edit::Move { from, to } => {
                let tree = self.doc_to_tree(from).expect("the document had the entity");
                let (list, index) = self.node_slot(&tree).expect("a node for every entity");
                let node = list.remove(index);
                let (parent, index) = self.parent_slot(to);
                if let Err(error) = hierarchy::set_parent_at(
                    &mut self.world,
                    node.entity,
                    parent.map(|(p, _)| p),
                    index,
                    false,
                ) {
                    ackee_engine::core::log::error!(%error, "cannot move a scene entity");
                }
                let tree_parent = self.doc_to_tree(&to[..to.len() - 1]).unwrap_or_default();
                self.children_list(&tree_parent).insert(index, node);
            }
            Edit::Environment { after, .. } => {
                apply_environment(&mut self.world, after.clone());
                self.refresh_graphics();
            }
            Edit::Globals { after, .. } => {
                if let Some(globals) = self.world.resource_mut::<Globals>() {
                    globals.0.clone_from(after);
                }
            }
            // The scene's switches take effect when it is played.
            Edit::Rules { .. } | Edit::RulesFile { .. } => {}
            Edit::Resources { after, .. } => {
                ackee_engine::data_systems::apply_resources(&mut self.world, after);
            }
            Edit::Batch(_) => unreachable!("batches are applied edit by edit"),
            Edit::File { .. }
            | Edit::Import { .. }
            | Edit::Rename { .. }
            | Edit::Graph { .. }
            | Edit::Recipe { .. }
            | Edit::TerrainPatch { .. }
            | Edit::TerrainStack { .. } => {
                unreachable!("file, graph, recipe and terrain edits don't reach the world here")
            }
        }
    }

    /// For a document path: the parent entity and the index among its world children (or
    /// no parent and the top-level index).
    fn parent_slot(&self, path: &[usize]) -> (Option<(Entity, usize)>, usize) {
        let (&last, parent_path) = path.split_last().expect("paths are not empty");
        if parent_path.is_empty() {
            return (None, last);
        }
        let parent = self
            .doc_to_tree(parent_path)
            .and_then(|tree| self.node(&tree))
            .expect("the parent exists");
        let index = parent.inherited_children + last;
        (Some((parent.entity, index)), index)
    }

    /// The node list of the children at `tree_path` (the top level for an empty path).
    fn children_list(&mut self, tree_path: &[usize]) -> &mut Vec<Node> {
        let mut list = &mut self.nodes;
        for &index in tree_path {
            list = &mut list[index].children;
        }
        list
    }

    /// Updates one entity in the world after its description changed: transforms and script
    /// properties in place, anything else by respawning it with its children.
    fn sync_entity(&mut self, path: &[usize]) {
        let tree = self.doc_to_tree(path).expect("the document has the entity");
        let authored = history::entity_at(&self.document, path)
            .expect("the document has the entity")
            .clone();
        let new = self.resolve(&authored);
        let old_node = self.node(&tree).expect("a node for every entity").clone();
        let old = old_node.to_desc();
        let entity = old_node.entity;

        let mut transform_only = old.clone();
        transform_only.transform = new.transform;
        if transform_only == new {
            let _ = self.world.insert(entity, new.transform.to_transform());
            if let Some(scene_entity) = self.world.get_mut::<SceneEntity>(entity) {
                scene_entity.source.transform = new.transform;
            }
            let (list, index) = self.node_slot(&tree).expect("a node for every entity");
            list[index].resolved.transform = new.transform;
            return;
        }

        if let Some(changes) = property_changes(&old, &new)
            && self.set_live_properties(entity, &changes)
        {
            if let Some(scene_entity) = self.world.get_mut::<SceneEntity>(entity) {
                scene_entity.source.components.clone_from(&new.components);
            }
            let (list, index) = self.node_slot(&tree).expect("a node for every entity");
            list[index].resolved = new.without_children();
            return;
        }

        // Only the tiles changed (Phase 58a's painter): the live map takes the new cells and
        // is drawn again through its chunk cache, so a dab redraws the chunks it touched
        // rather than the entity being spawned again from scratch.
        if self.retile_in_place(entity, &old, &new) {
            if let Some(scene_entity) = self.world.get_mut::<SceneEntity>(entity) {
                scene_entity.source.tilemap.clone_from(&new.tilemap);
            }
            let (list, index) = self.node_slot(&tree).expect("a node for every entity");
            list[index].resolved = new.without_children();
            return;
        }

        let (parent, index) = self.parent_slot(path);
        despawn_entity(&mut self.world, entity);
        let node = self.spawn_resolved(&new, &authored, parent);
        remap_selection(&old_node, &node, &mut self.selection);
        let (list, _) = self.node_slot(&tree).expect("a node for every entity");
        list[index] = node;
    }

    /// When `old` and `new` differ only in their tilemap's cells, layers or cell size (not its
    /// tile set), gives the live [`Tilemap2d`](ackee_engine::two_d::Tilemap2d) the new map and
    /// draws it again through its chunk cache; false when the entity must be spawned again.
    fn retile_in_place(&mut self, entity: Entity, old: &EntityDesc, new: &EntityDesc) -> bool {
        let (Some(before), Some(after)) = (&old.tilemap, &new.tilemap) else {
            return false;
        };
        let mut tiles_only = old.clone();
        tiles_only.tilemap.clone_from(&new.tilemap);
        if tiles_only != *new || before.tileset != after.tileset {
            return false;
        }
        let Some(state) = self.world.get_mut::<ackee_engine::two_d::Tilemap2d>(entity) else {
            return false;
        };
        state.map = after.clone();
        state.dirty = true;
        // Edit mode shows the tiles' first frames, as the spawn draws them.
        if let Some(redraw) = ackee_engine::two_d::redraw_tilemap(&mut self.world, entity, 0.0) {
            self.world
                .insert_resource(crate::tile_painter::TileRedraw { entity, redraw });
        }
        true
    }

    /// Writes changed script properties into live objects. Returns false if any could not
    /// be written (the caller respawns the entity instead).
    fn set_live_properties(
        &mut self,
        entity: Entity,
        changes: &[(String, String, PropertyLiteral)],
    ) -> bool {
        if self.world.resource::<ScriptHost>().is_none() {
            return false;
        }
        self.world.resource_scope::<ScriptHost, _>(|world, host| {
            changes.iter().all(|(component, property, literal)| {
                let Ok(qualified) = host.resolve_type(component) else {
                    return false;
                };
                let Some((_, ty)) = host
                    .property_types(&qualified)
                    .into_iter()
                    .find(|(name, _)| name == property)
                else {
                    return false;
                };
                literal
                    .to_value_resolving(&ty, &|id| {
                        ids::entity_for_id(world, id).map(Entity::to_bits)
                    })
                    .is_some_and(|value| {
                        host.set_property(world, entity, &qualified, property, value)
                            .is_ok()
                    })
            })
        })
    }

    // ----- Editing -----------------------------------------------------------------------

    pub(crate) fn require_editing(&self) -> Result<(), String> {
        match self.state {
            PlayState::Editing => Ok(()),
            _ => Err("stop play mode to change the scene".into()),
        }
    }

    /// Applies an edit, records it for undo, and updates the world.
    pub fn perform(
        &mut self,
        edit: Edit,
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        self.require_editing()?;
        let edit = edit.keeping_headers();
        if edit.is_noop() {
            return Ok(());
        }
        // Blockouts, splines and paint build their meshes into the edit (Phase 78).
        let edit = self.derive_level_design(edit)?;
        if edit.is_noop() {
            return Ok(());
        }
        self.apply_edit(&edit)?;
        self.history.push(edit, label, merge_key);
        Ok(())
    }

    /// Applies `edit` as one step of a larger change. On failure, undoes the steps so far.
    pub(crate) fn apply_step(&mut self, steps: &mut Vec<Edit>, edit: Edit) -> Result<(), String> {
        let edit = self.derive_level_design(edit.keeping_headers())?;
        if edit.is_noop() {
            return Ok(());
        }
        if let Err(error) = self.apply_edit(&edit) {
            for applied in steps.drain(..).rev() {
                self.apply_edit(&applied.inverse())
                    .expect("undoing an edit that was just applied");
            }
            return Err(error);
        }
        steps.push(edit);
        Ok(())
    }

    /// Records steps applied with [`Self::apply_step`] as one undo step.
    pub(crate) fn commit(&mut self, mut steps: Vec<Edit>, label: &str) {
        match steps.len() {
            0 => {}
            1 => self
                .history
                .push(steps.pop().expect("one step"), label, None),
            _ => self.history.push(Edit::Batch(steps), label, None),
        }
    }

    /// Ends the current interaction (such as a drag): later edits start a new undo step.
    pub fn end_interaction(&mut self) {
        self.finish_terrain_stroke();
        self.history.seal();
        self.sweep_level_files();
    }

    pub fn undo(&mut self) -> Result<(), String> {
        self.require_editing()?;
        self.finish_terrain_stroke();
        if let Some(edit) = self.history.undo() {
            self.apply_edit(&edit)?;
        }
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), String> {
        self.require_editing()?;
        self.finish_terrain_stroke();
        if let Some(edit) = self.history.redo() {
            self.apply_edit(&edit)?;
        }
        Ok(())
    }

    /// The edit that changes an entity through its resolved description (without children).
    /// For prefab instances the change is stored as overrides on the instance.
    pub(crate) fn entity_edit(
        &self,
        entity: Entity,
        change: impl FnOnce(&mut EntityDesc),
    ) -> Result<Edit, String> {
        let path = self.authored_path(entity)?;
        let tree = &self.locations[&entity];
        let current = &self.node(tree).expect("a node for every entity").resolved;
        let mut edited = current.clone();
        change(&mut edited);
        edited.children.clear();
        let before = history::entity_at(&self.document, &path)
            .expect("the document has the entity")
            .clone();
        if edited == *current {
            return Ok(Edit::Entity {
                path,
                after: before.clone(),
                before,
            });
        }
        let after = match &before.prefab {
            Some(prefab_path) => {
                let template = prefab::template(&before, &self.asset_root)
                    .map_err(|e| e.to_string())?
                    .expect("instance has a prefab");
                EntityDesc {
                    children: before.children.clone(),
                    ..prefab::instance_overrides(&template.without_children(), prefab_path, &edited)
                }
            }
            None => EntityDesc {
                children: before.children.clone(),
                ..edited
            },
        };
        Ok(Edit::Entity {
            path,
            before,
            after,
        })
    }

    /// Changes an entity through its resolved description (without its children). For
    /// prefab instances the change is stored as overrides on the instance.
    pub fn modify(
        &mut self,
        entity: Entity,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut EntityDesc),
    ) -> Result<(), String> {
        let edit = self.entity_edit(entity, change)?;
        self.perform(edit, label, merge_key)
    }

    /// Moves an entity relative to its parent. In play mode this changes only the running
    /// game.
    pub fn set_transform(
        &mut self,
        entity: Entity,
        transform: Transform,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let transform = Transform {
            rotation: crate::picking::sanitize_rotation(transform.rotation),
            ..transform
        };
        if !self.is_editing() {
            let _ = self.world.insert(entity, transform);
            return Ok(());
        }
        self.modify(entity, "Transform", merge_key, |desc| {
            desc.transform = transform_desc(&desc.transform, &transform);
        })
    }

    /// Moves an entity to a transform in world space (as the scene view's gizmo does).
    pub fn set_world_transform(
        &mut self,
        entity: Entity,
        transform: Transform,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let local = match self
            .parent_of(entity)
            .and_then(|parent| self.world_transform(parent))
        {
            Some(parent) => parent.relative(&transform),
            None => transform,
        };
        self.set_transform(entity, local, merge_key)
    }

    /// Adds an entity at the end of the scene and selects it.
    pub fn create(&mut self, desc: EntityDesc, label: &str) -> Result<Entity, String> {
        self.create_in(None, desc, label)
    }

    /// Adds an entity as the last child of `parent` (or at the end of the scene) and
    /// selects it. Its transform is relative to the parent.
    pub fn create_in(
        &mut self,
        parent: Option<Entity>,
        desc: EntityDesc,
        label: &str,
    ) -> Result<Entity, String> {
        self.require_editing()?;
        let path = match parent {
            None => vec![self.document.entities.len()],
            Some(parent) => {
                let parent_path = self.authored_path(parent)?;
                let count = history::entity_at(&self.document, &parent_path)
                    .expect("the document has the entity")
                    .children
                    .len();
                [parent_path, vec![count]].concat()
            }
        };
        let mut desc = EntityDesc {
            name: desc.name.as_deref().map(|n| self.unique_name(n)),
            level: if parent.is_none() {
                self.active_level
            } else {
                0
            },
            ..desc
        };
        self.give_fresh_ids(&mut desc);
        self.perform(
            Edit::Insert {
                path: path.clone(),
                entity: desc,
            },
            label,
            None,
        )?;
        let entity = self.entity_at_path(&path).expect("just inserted");
        self.select(Some(entity));
        Ok(entity)
    }

    /// Places a prefab or glTF model (a path inside the asset directory) at `position`.
    pub fn instantiate(&mut self, asset: &Path, position: Vec3) -> Result<Entity, String> {
        let relative = ackee_project::relative_to(asset, &self.asset_root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", asset.display()))?;
        let stem = asset
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Entity".into());
        let transform = TransformDesc {
            translation: position.to_array(),
            ..Default::default()
        };
        let desc = match crate::assets::classify(asset) {
            crate::assets::AssetKind::Prefab => {
                let instance = EntityDesc {
                    prefab: Some(relative),
                    transform,
                    ..Default::default()
                };
                let template =
                    prefab::template(&instance, &self.asset_root).map_err(|e| e.to_string())?;
                let base = template.and_then(|t| t.name).unwrap_or(stem);
                EntityDesc {
                    name: Some(base),
                    ..instance
                }
            }
            // A model marked virtual is placed as virtual geometry: that is what the mark is
            // for, and placing it the ordinary way would put millions of triangles on the
            // vertex path.
            //
            // The colliders its settings file lists come with it, one child entity each: a
            // scene describes one shape per entity, and a child collider joins the body of the
            // nearest ancestor that has one (or stands fixed without), so a rock dragged in is
            // solid, and stays solid when someone gives it a rigid body later.
            kind @ (crate::assets::AssetKind::Model | crate::assets::AssetKind::VirtualMesh) => {
                EntityDesc {
                    name: Some(stem),
                    mesh: Some(match kind.is_virtual_mesh() {
                        true => MeshDesc::Virtual(relative),
                        false => MeshDesc::Gltf(relative),
                    }),
                    transform,
                    children: collider_children(asset),
                    ..Default::default()
                }
            }
            kind => {
                return Err(format!(
                    "a {} can't be placed in the scene",
                    kind.label().to_lowercase()
                ));
            }
        };
        self.create(desc, "Place asset")
    }

    /// Duplicates an entity (with its children) next to itself and selects the copy.
    pub fn duplicate(&mut self, entity: Entity) -> Result<Entity, String> {
        let copies = self.duplicate_all(&[entity])?;
        Ok(copies[0])
    }

    /// Duplicates the selected entities as one undo step and selects the copies.
    pub fn duplicate_selection(&mut self) -> Result<Vec<Entity>, String> {
        let selected = self.selected();
        self.duplicate_all(&selected)
    }

    fn duplicate_all(&mut self, entities: &[Entity]) -> Result<Vec<Entity>, String> {
        let paths = self.topmost_paths(entities)?;
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut steps = Vec::new();
        let mut copies = Vec::new();
        // Last first, so inserting a copy doesn't move the entities still to copy.
        for path in paths.iter().rev() {
            let mut copy = history::entity_at(&self.document, path)
                .expect("the document has the entity")
                .clone();
            let base = self
                .entity_at_path(path)
                .and_then(|e| self.description(e))
                .and_then(|d| d.name)
                .unwrap_or_else(|| "Entity".into());
            copy.name = Some(self.unique_name(&base));
            self.give_fresh_ids(&mut copy);
            let mut copy_path = path.clone();
            *copy_path.last_mut().expect("paths are not empty") += 1;
            self.apply_step(
                &mut steps,
                Edit::Insert {
                    path: copy_path.clone(),
                    entity: copy,
                },
            )?;
            copies.push(self.entity_at_path(&copy_path).expect("just inserted"));
        }
        self.commit(steps, "Duplicate");
        copies.reverse();
        self.set_selection(copies.clone());
        Ok(copies)
    }

    /// Gives an entity tree about to be added new authored ids, moving references between
    /// its entities along (so a copied door still points at its copied switch).
    pub(crate) fn give_fresh_ids(&self, desc: &mut EntityDesc) {
        // Free in every level's file, so the entity can go to any of them (Phase 43b).
        let mut next = self.next_local_id();
        let mut renamed = HashMap::new();
        desc.visit_mut(&mut |e| {
            if let Some(old) = e.id {
                renamed.insert(old, next);
            }
            e.id = Some(next);
            next += 1;
        });
        self.map_entity_refs(desc, &mut |id| renamed.get(&id).copied().unwrap_or(id));
    }

    /// Rewrites the ids the entity references in a tree's script properties hold.
    pub(crate) fn map_entity_refs(&self, desc: &mut EntityDesc, f: &mut dyn FnMut(u64) -> u64) {
        let Some(host) = self.world.resource::<ScriptHost>() else {
            return;
        };
        desc.visit_mut(&mut |e| {
            for component in &mut e.components {
                let Ok(qualified) = host.resolve_type(&component.type_name) else {
                    continue;
                };
                let types = host.property_types(&qualified);
                for (property, literal) in &mut component.properties {
                    if let Some((_, ty)) = types.iter().find(|(n, _)| n == property) {
                        literal.map_entity_ids(ty, f);
                    }
                }
            }
        });
    }

    /// Deletes an entity with its children.
    pub fn delete(&mut self, entity: Entity) -> Result<(), String> {
        self.delete_all(&[entity], "Delete")
    }

    /// Deletes the selected entities (with their children) as one undo step.
    pub fn delete_selection(&mut self) -> Result<(), String> {
        let selected = self.selected();
        self.delete_all(&selected, "Delete")
    }

    pub(crate) fn delete_all(&mut self, entities: &[Entity], label: &str) -> Result<(), String> {
        let paths = self.topmost_paths(entities)?;
        let mut steps = Vec::new();
        for path in paths.into_iter().rev() {
            let entity = history::entity_at(&self.document, &path)
                .expect("the document has the entity")
                .clone();
            self.apply_step(&mut steps, Edit::Remove { path, entity })?;
        }
        self.commit(steps, label);
        self.selection.retain(|e| self.world.is_alive(*e));
        Ok(())
    }

    pub fn rename(&mut self, entity: Entity, name: &str) -> Result<(), String> {
        let name = name.trim().to_owned();
        self.modify(entity, "Rename", None, |desc| {
            desc.name = (!name.is_empty()).then_some(name);
        })
    }

    /// Moves a top-level entity within the document's list (the hierarchy order).
    pub fn reorder(&mut self, from: usize, to: usize) -> Result<(), String> {
        let count = self.document.entities.len();
        if from >= count || to >= count {
            return Err("index out of range".into());
        }
        self.perform(
            Edit::Move {
                from: vec![from],
                to: vec![to],
            },
            "Reorder",
            None,
        )
    }

    /// Moves entities (with their children) to `target` as one undo step, keeping their
    /// world transforms and their order.
    pub fn reparent(&mut self, entities: &[Entity], target: DropTarget) -> Result<(), String> {
        let moving: Vec<Entity> = self
            .topmost_paths(entities)?
            .iter()
            .map(|p| self.entity_at_path(p).expect("the entity exists"))
            .collect();
        let anchor = match target {
            DropTarget::Into(Some(e)) | DropTarget::Before(e) | DropTarget::After(e) => Some(e),
            DropTarget::Into(None) => None,
        };
        if let Some(anchor) = anchor {
            let anchor_path = self.authored_path(anchor)?;
            let inside_moving = moving.iter().any(|&m| {
                self.path_of(m)
                    .is_some_and(|p| anchor_path.starts_with(&p) && anchor_path != p)
            });
            if moving.contains(&anchor) {
                if matches!(target, DropTarget::Into(_)) {
                    return Err("an entity cannot become its own child".into());
                }
                return Ok(());
            }
            if inside_moving {
                return Err("an entity cannot move into its own children".into());
            }
        }

        let worlds: Vec<Transform> = moving
            .iter()
            .map(|&e| self.world_transform(e).unwrap_or_default())
            .collect();
        let mut steps = Vec::new();
        let mut target = target;
        for (&entity, world) in moving.iter().zip(worlds) {
            let from = self.authored_path(entity)?;
            let (parent_path, mut index) = match target {
                DropTarget::Into(None) => (Vec::new(), self.document.entities.len()),
                DropTarget::Into(Some(parent)) => {
                    let parent_path = self.authored_path(parent)?;
                    let count = history::entity_at(&self.document, &parent_path)
                        .expect("the document has the entity")
                        .children
                        .len();
                    (parent_path, count)
                }
                DropTarget::Before(sibling) | DropTarget::After(sibling) => {
                    let mut path = self.authored_path(sibling)?;
                    let last = path.pop().expect("paths are not empty");
                    let after = usize::from(matches!(target, DropTarget::After(_)));
                    (path, last + after)
                }
            };
            // `to` is a path in the scene without the moved entity.
            let parent_after = if parent_path.is_empty() {
                Vec::new()
            } else {
                history::path_after_removal(&parent_path, &from)
                    .ok_or("an entity cannot move into its own children")?
            };
            if from[..from.len() - 1] == parent_path[..] && from[from.len() - 1] < index {
                index -= 1;
            }
            let to = [parent_after, vec![index]].concat();
            self.apply_step(&mut steps, Edit::Move { from, to })?;

            let parent_world = self
                .parent_of(entity)
                .and_then(|parent| self.world_transform(parent));
            let local = match parent_world {
                Some(parent) => parent.relative(&world),
                None => world,
            };
            let local = Transform {
                rotation: crate::picking::sanitize_rotation(local.rotation),
                ..local
            };
            let keep_place = self.entity_edit(entity, |desc| {
                desc.transform = transform_desc(&desc.transform, &local);
            });
            match keep_place {
                Ok(edit) => self.apply_step(&mut steps, edit)?,
                Err(error) => {
                    for applied in steps.drain(..).rev() {
                        self.apply_edit(&applied.inverse())
                            .expect("undoing an edit that was just applied");
                    }
                    return Err(error);
                }
            }
            // The next entity goes right after this one, keeping their order.
            target = DropTarget::After(entity);
        }
        self.commit(steps, "Reparent");
        Ok(())
    }

    /// Draws the entity with a material file (inside the asset directory).
    pub fn assign_material(&mut self, entity: Entity, material: &Path) -> Result<(), String> {
        let relative = ackee_project::relative_to(material, &self.asset_root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", material.display()))?;
        self.modify(entity, "Assign material", None, |desc| {
            desc.material = Some(MaterialDesc {
                asset: Some(relative),
                ..Default::default()
            });
        })
    }

    /// The VAT tool (Phase 63b): writes a `crowds/<name>.vat.ron` that bakes `clips` of
    /// `model` (every clip it has when empty), bakes it once to check it and to say what it
    /// makes, and makes the entity a crowd of it. One undoable edit.
    pub fn bake_vat(
        &mut self,
        entity: Entity,
        model: &str,
        clips: Vec<ackee_engine::scene::render_extras::VatClipDesc>,
    ) -> Result<VatPreview, String> {
        use ackee_engine::scene::render_extras::{VatCrowdDesc, VatSourceDesc};
        let desc = self
            .description(entity)
            .ok_or("the entity has no scene description")?;
        let stem: String = desc
            .name
            .clone()
            .unwrap_or_else(|| "crowd".into())
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let relative = format!("crowds/{stem}.vat.ron");
        let source = VatSourceDesc {
            model: model.to_owned(),
            primitive: None,
            clips,
        };
        let path = self.asset_root.join(&relative);
        std::fs::create_dir_all(path.parent().expect("under the asset root"))
            .map_err(|e| format!("cannot write `{relative}`: {e}"))?;
        let text = ron::ser::to_string_pretty(&source, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("cannot write `{relative}`: {e}"))?;
        let (asset, _, _) = match ackee_engine::render_extras::bake_vat(&self.asset_root, &relative)
        {
            Ok(baked) => baked,
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                return Err(error);
            }
        };
        let vat = relative.clone();
        self.modify(entity, "Bake VAT", None, move |desc| {
            let mut section = desc.vat_crowd.clone().unwrap_or_default();
            section.vat = vat;
            if section.instances.is_empty() && section.grid.is_none() {
                section.instances = vec![Default::default()];
            }
            desc.vat_crowd = Some(VatCrowdDesc { ..section });
        })?;
        let (width, height) = asset.texture_size();
        Ok(VatPreview {
            asset: relative,
            vertices: asset.vertex_count,
            frames: asset.frame_count,
            clips: asset
                .clips
                .iter()
                .map(|c| (c.name.clone(), c.frames))
                .collect(),
            texture: (width, height),
            bytes: u64::from(width) * u64::from(height) * 32,
        })
    }

    /// The fracture tool (Phase 62a): writes a `fractures/<name>.fracture.ron` for the entity's
    /// shape (its box collider, its cube, or its glTF model) with `settings`, breaks it once to
    /// check it and to say what it makes, and makes the entity destructible with it (an anchored
    /// wall if its body is fixed). One undoable edit.
    pub fn fracture(
        &mut self,
        entity: Entity,
        settings: ackee_engine::scene::destruction::FractureSettings,
    ) -> Result<FracturePreview, String> {
        use ackee_engine::scene::destruction::{DestructibleDesc, FractureAsset, FractureMesh};
        let desc = self
            .description(entity)
            .ok_or("the entity has no scene description")?;
        let mesh = match (&desc.collider, &desc.mesh) {
            (
                Some(ColliderDesc {
                    shape: ShapeDesc::Cuboid { half_extents },
                    ..
                }),
                _,
            ) => FractureMesh::Box {
                half_extents: *half_extents,
            },
            (_, Some(MeshDesc::Cube)) => FractureMesh::Box {
                half_extents: [0.5, 0.5, 0.5],
            },
            (_, Some(MeshDesc::Gltf(path))) => FractureMesh::Gltf(path.clone()),
            _ => return Err("only a box collider, a cube or a glTF model can be fractured".into()),
        };
        let stem: String = desc
            .name
            .clone()
            .unwrap_or_else(|| "entity".into())
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let relative = format!("fractures/{stem}.fracture.ron");
        let asset = FractureAsset {
            mesh,
            settings,
            interior_color: Some([0.55, 0.5, 0.45, 1.0]),
        };
        let path = self.asset_root.join(&relative);
        std::fs::create_dir_all(path.parent().expect("under the asset root"))
            .map_err(|e| format!("cannot write `{relative}`: {e}"))?;
        let text = ron::ser::to_string_pretty(&asset, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("cannot write `{relative}`: {e}"))?;
        let (_, collection) =
            ackee_engine::destruction::build_collection(&self.asset_root, &relative)?;
        let anchored = desc
            .rigid_body
            .is_some_and(|b| b.kind == ackee_engine::scene::format::BodyKind::Fixed);
        let fracture = relative.clone();
        self.modify(entity, "Fracture", None, move |desc| {
            let mut section = desc.destructible.clone().unwrap_or_default();
            section.fracture = fracture;
            section.anchored = anchored;
            section.broken.clear();
            desc.destructible = Some(DestructibleDesc { ..section });
        })?;
        Ok(FracturePreview {
            asset: relative,
            pieces: collection.pieces.len(),
            connections: collection.connections.len(),
            clusters: collection.clusters,
            volume: collection.source_volume,
            pieces_volume: collection.pieces_volume(),
        })
    }

    /// Uses a texture file (inside the asset directory) as the entity's base color.
    pub fn assign_texture(&mut self, entity: Entity, texture: &Path) -> Result<(), String> {
        let relative = ackee_project::relative_to(texture, &self.asset_root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", texture.display()))?;
        self.modify(entity, "Assign texture", None, |desc| {
            desc.material
                .get_or_insert_with(MaterialDesc::default)
                .texture = Some(relative);
        })
    }

    pub fn set_environment(
        &mut self,
        environment: EnvironmentDesc,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let before = self.document.environment.clone();
        self.perform(
            Edit::Environment {
                before,
                after: environment,
            },
            "Environment",
            merge_key,
        )
    }

    /// Starts baking the scene's light probe volumes (the document as it is now) on the CPU
    /// in the background. Call [`Editor::reload_light_probes`] when it has finished.
    pub fn bake_lighting(&self) -> crate::bake::BakeJob {
        self.bake_lighting_on(crate::bake::BakeDevice::Cpu)
    }

    /// [`Editor::bake_lighting`] on `device`; a GPU that cannot be opened bakes on the CPU,
    /// and the job's first line says why.
    pub fn bake_lighting_on(&self, device: crate::bake::BakeDevice) -> crate::bake::BakeJob {
        crate::bake::BakeJob::spawn_on(self.document.clone(), self.asset_root().to_owned(), device)
    }

    /// Bakes the scene's light probe volumes from the dynamic probes as they stand, instead
    /// of tracing the scene on the CPU: milliseconds rather than seconds, and it captures the
    /// light that is actually in the room. The files it writes are the ones `ackee bake`
    /// writes, so the Downlevel tier -- which has no clipmap and no probes -- reads them
    /// without knowing the difference.
    ///
    /// Returns what it wrote, or why it could not: the viewport has to be tracing the probes
    /// (the scene's `dynamic_gi`, on a GPU with the Full tier) and the scene has to have a
    /// light probe volume to fill.
    pub fn bake_from_dynamic_gi(&mut self) -> Result<Vec<PathBuf>, String> {
        let Some(renderer) = self.world.resource::<ackee_engine::render::Renderer>() else {
            return Err("no renderer".into());
        };
        let Some(probes) = renderer.read_probes(0) else {
            return Err(
                "the dynamic probes are not running: turn on Dynamic GI, on a GPU that has the full tier"
                    .into(),
            );
        };
        let root = self.asset_root().to_owned();
        let volumes: Vec<_> = self
            .document
            .entities
            .iter()
            .filter_map(|entity| {
                let desc = entity.light_probes.as_ref()?;
                let centre = Vec3::from(entity.transform.translation);
                let half = Vec3::from(desc.size) * 0.5;
                let counts = ackee_engine::asset::probes::ProbeVolumeData::counts_for(
                    desc.size,
                    desc.spacing,
                );
                Some((root.join(&desc.file), centre - half, centre + half, counts))
            })
            .collect();
        if volumes.is_empty() {
            return Err("the scene has no light probe volume to bake into".into());
        }
        let mut written = Vec::new();
        for (path, min, max, counts) in volumes {
            let data = probes.bake_volume(min, max, counts);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
            }
            std::fs::write(
                &path,
                ackee_engine::asset::cooked::encode_light_probes(&data),
            )
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
            written.push(path);
        }
        self.reload_light_probes();
        Ok(written)
    }

    /// Loads freshly baked light probe files into the renderer.
    pub fn reload_light_probes(&mut self) {
        ackee_engine::game::reload_light_probes(&mut self.world);
    }

    /// Every module resource, by name, with its fields' current values (Phase 26).
    pub fn module_resources(&self) -> Vec<ModuleResourceRow> {
        let Some(host) = self.world.resource::<ScriptHost>() else {
            return Vec::new();
        };
        host.resource_names()
            .into_iter()
            .map(|name| {
                let values = host.resource_properties(&self.world, &name);
                let scene = self.document.resources.get(&name);
                let fields = host
                    .resource_fields(&name)
                    .into_iter()
                    .filter_map(|field| {
                        let value = values.iter().find(|(n, _)| *n == field.name)?.1.clone();
                        let set = scene.is_some_and(|s| s.contains_key(&field.name));
                        Some((field, value, set))
                    })
                    .collect();
                ModuleResourceRow {
                    replicated: host.resource_replicated(&name),
                    name,
                    fields,
                }
            })
            .collect()
    }

    /// Sets the value the scene starts the module resource `resource` (Phase 26) at, for one
    /// field, as an undoable edit. Refused for a resource no module declares and a field it
    /// lacks.
    pub fn set_scene_resource(
        &mut self,
        resource: &str,
        field: &str,
        value: ackee_engine::scene::format::PropertyLiteral,
    ) -> Result<(), String> {
        let host = self
            .world
            .resource::<ScriptHost>()
            .ok_or("no gameplay modules are loaded")?;
        if !host.resource_names().iter().any(|n| n == resource) {
            return Err(format!("no module declares the resource `{resource}`"));
        }
        if !host
            .resource_fields(resource)
            .iter()
            .any(|f| f.name == field)
        {
            return Err(format!("`{resource}` has no field `{field}`"));
        }
        let before = self.document.resources.clone();
        let mut after = before.clone();
        after
            .entry(resource.to_owned())
            .or_default()
            .insert(field.to_owned(), value);
        self.perform(Edit::Resources { before, after }, "Resources", None)
    }

    /// The game's rules (ADR 0156), stage by stage: the play schedule's while playing, the
    /// game's schedule as it would be otherwise.
    pub fn rules(&mut self) -> Vec<RuleRow> {
        let playing = self.state != PlayState::Editing;
        let schedule = match self.state {
            PlayState::Editing => self
                .layout_schedule
                .get_or_insert_with(|| ackee_engine::game::game_schedule(false)),
            _ => &mut self.play_schedule,
        };
        let list = schedule.rule_list(&mut self.world);
        let project_off = self.project_rules_off();
        list.into_iter()
            .map(|rule| {
                let off = project_off.contains(&rule.name);
                let scene = self.document.rules.get(&rule.name).copied();
                let live = playing
                    .then(|| ackee_engine::ecs::rule(&self.world, &rule.name).map(|r| r.runs()))
                    .flatten();
                let on = live.unwrap_or(rule.replaced_by.is_none() && scene.unwrap_or(!off));
                RuleRow {
                    name: rule.name,
                    stage: rule.stage,
                    module: rule.module,
                    replaced_by: rule.replaced_by,
                    project_off: off,
                    scene,
                    on,
                }
            })
            .collect()
    }

    /// Switches a rule (ADR 0156). While editing it is the scene's switch, one undo step: on or
    /// off, or `None` to leave it as the project starts it. While playing it switches the
    /// running game's rule only, as gameplay would, and the scene is not changed.
    pub fn set_rule(&mut self, name: &str, on: Option<bool>) -> Result<(), String> {
        if self.state != PlayState::Editing {
            let on = on.unwrap_or(true);
            return ackee_engine::ecs::set_rule_enabled(&mut self.world, name, on)
                .map_err(|e| format!("`{name}`: {e}"));
        }
        let before = self.document.rules.clone();
        let mut after = before.clone();
        match on {
            Some(on) => after.insert(name.to_owned(), on),
            None => after.remove(name),
        };
        self.perform(Edit::Rules { before, after }, "Rule", None)
    }

    pub fn set_globals(&mut self, globals: BTreeMap<String, f64>) -> Result<(), String> {
        let before = self.document.globals.clone();
        self.perform(
            Edit::Globals {
                before,
                after: globals,
            },
            "Globals",
            None,
        )
    }

    /// `base`, or `base (2)`, `base (3)`, ... whichever no entity uses yet.
    pub fn unique_name(&self, base: &str) -> String {
        let mut names = std::collections::HashSet::new();
        fn collect<'a>(entities: &'a [EntityDesc], names: &mut std::collections::HashSet<&'a str>) {
            for entity in entities {
                if let Some(name) = &entity.name {
                    names.insert(name.as_str());
                }
                collect(&entity.children, names);
            }
        }
        collect(&self.document.entities, &mut names);
        for (i, node) in self.nodes.iter().enumerate() {
            node.visit(&mut vec![i], &mut |_, node| {
                if let Some(name) = &node.resolved.name {
                    names.insert(name.as_str());
                }
            });
        }
        if !names.contains(base) {
            return base.to_owned();
        }
        let stem = match base.rsplit_once(" (") {
            Some((stem, rest)) if rest.trim_end_matches(')').parse::<u32>().is_ok() => stem,
            _ => base,
        };
        (2..)
            .map(|n| format!("{stem} ({n})"))
            .find(|name| !names.contains(name.as_str()))
            .expect("some number is free")
    }

    // ----- Gameplay components -----------------------------------------------------------

    /// Component types from loaded modules, as `(name to show and write, qualified name)`.
    /// Names are unqualified unless two modules define the same type.
    pub fn component_types(&self) -> Vec<(String, String)> {
        let Some(host) = self.world.resource::<ScriptHost>() else {
            return Vec::new();
        };
        host.type_names()
            .into_iter()
            .map(|qualified| {
                let short = qualified
                    .rsplit('.')
                    .next()
                    .unwrap_or(&qualified)
                    .to_owned();
                let display = if host.resolve_type(&short).is_ok() {
                    short
                } else {
                    qualified.clone()
                };
                (display, qualified)
            })
            .collect()
    }

    /// The gameplay components of an entity with their reflected properties.
    pub fn components(&self, entity: Entity) -> Vec<ComponentView> {
        let Some(host) = self.world.resource::<ScriptHost>() else {
            return Vec::new();
        };
        let language_of = |qualified: &str| {
            let module = qualified.split('.').next()?;
            host.modules()
                .find(|(_, info)| info.name == module)
                .map(|(_, info)| info.language_label())
        };
        let live = |qualified: &str, overrides: &BTreeMap<String, PropertyLiteral>| {
            let fields = host.fields(qualified);
            host.properties(&self.world, entity, qualified)
                .into_iter()
                .filter_map(|(name, value)| {
                    let field = fields.iter().find(|f| f.name == name)?;
                    Some(PropertyRow {
                        overridden: overrides.contains_key(&name),
                        name,
                        ty: field.ty.clone(),
                        meta: field.meta.clone(),
                        value,
                    })
                })
                .collect()
        };

        match (self.is_editing(), self.description(entity)) {
            (true, Some(resolved)) => {
                let template = self.prefab_template(entity);
                resolved
                    .components
                    .iter()
                    .map(|component| {
                        let qualified = host.resolve_type(&component.type_name).ok();
                        ComponentView {
                            properties: qualified
                                .as_deref()
                                .map(|q| live(q, &component.properties))
                                .unwrap_or_default(),
                            language: qualified.as_deref().and_then(language_of),
                            qualified,
                            type_name: component.type_name.clone(),
                            inherited: template.as_ref().is_some_and(|t| {
                                t.components
                                    .iter()
                                    .any(|c| c.type_name == component.type_name)
                            }),
                        }
                    })
                    .collect()
            }
            (true, None) => Vec::new(),
            (false, _) => host
                .scripts_on(&self.world, entity)
                .into_iter()
                .map(|qualified| ComponentView {
                    type_name: qualified
                        .rsplit('.')
                        .next()
                        .unwrap_or(&qualified)
                        .to_owned(),
                    properties: live(&qualified, &BTreeMap::new()),
                    language: language_of(&qualified),
                    qualified: Some(qualified),
                    inherited: false,
                })
                .collect(),
        }
    }

    /// Sets a gameplay component property. In play mode this changes only the running game.
    pub fn set_property(
        &mut self,
        entity: Entity,
        component: &str,
        property: &str,
        value: PropertyValue,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        if !self.is_editing() {
            let qualified = self
                .world
                .resource::<ScriptHost>()
                .ok_or("no script host")?
                .resolve_type(component)
                .map_err(|e| e.to_string())?;
            return self
                .world
                .resource_scope::<ScriptHost, _>(|world, host| {
                    host.set_property(world, entity, &qualified, property, value)
                })
                .map_err(|e| e.to_string());
        }
        let literal = self.property_literal(component, property, &value)?;
        self.modify(entity, &format!("Set {property}"), merge_key, |desc| {
            if let Some(c) = desc
                .components
                .iter_mut()
                .find(|c| c.type_name == component)
            {
                c.properties.insert(property.to_owned(), literal);
            }
        })
    }

    /// How a property's value is written in the scene (entity references become scene ids).
    pub(crate) fn property_literal(
        &self,
        component: &str,
        property: &str,
        value: &PropertyValue,
    ) -> Result<PropertyLiteral, String> {
        let host = self
            .world
            .resource::<ScriptHost>()
            .ok_or("no script host")?;
        let qualified = host.resolve_type(component).map_err(|e| e.to_string())?;
        let ty = host
            .fields(&qualified)
            .into_iter()
            .find(|f| f.name == property)
            .map(|f| f.ty)
            .ok_or_else(|| format!("`{component}` has no property `{property}`"))?;
        let world = &self.world;
        PropertyLiteral::from_value_resolving(value, &ty, &|bits| {
            let target = Entity::from_bits(bits);
            world
                .is_alive(target)
                .then(|| ids::scene_id_of(world, target))
                .flatten()
                // Runtime ids (entities inherited from prefabs) don't last.
                .filter(|&id| id < RUNTIME_IDS_START)
        })
        .ok_or_else(|| {
            if ty.contains_entities() {
                format!("`{property}` can only refer to entities saved in this scene")
            } else {
                format!("`{property}` can't be stored in a scene")
            }
        })
    }

    /// Removes a property's scene value so the component's default applies.
    pub fn reset_property(
        &mut self,
        entity: Entity,
        component: &str,
        property: &str,
    ) -> Result<(), String> {
        let path = self.authored_path(entity)?;
        let before = history::entity_at(&self.document, &path)
            .expect("the document has the entity")
            .clone();
        let mut after = before.clone();
        let mut changed = false;
        if let Some(c) = after
            .components
            .iter_mut()
            .find(|c| c.type_name == component)
        {
            changed = c.properties.remove(property).is_some();
        }
        if !changed {
            return Err(format!("`{property}` has no value in this scene to reset"));
        }
        // Prefab instances keep an empty override entry out of the file.
        if after.prefab.is_some() {
            after.components.retain(|c| !c.properties.is_empty());
        }
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            &format!("Reset {property}"),
            None,
        )
    }

    pub fn add_component(&mut self, entity: Entity, type_name: &str) -> Result<(), String> {
        let type_name = type_name.to_owned();
        let mut exists = false;
        self.modify(entity, &format!("Add {type_name}"), None, |desc| {
            exists = desc.components.iter().any(|c| c.type_name == type_name);
            if !exists {
                desc.components.push(ComponentDesc {
                    type_name: type_name.clone(),
                    ..Default::default()
                });
            }
        })?;
        if exists {
            return Err(format!("the entity already has a {type_name}"));
        }
        Ok(())
    }

    pub fn remove_component(&mut self, entity: Entity, type_name: &str) -> Result<(), String> {
        if self
            .components(entity)
            .iter()
            .any(|c| c.type_name == type_name && c.inherited)
        {
            return Err(format!(
                "{type_name} comes from the prefab and can't be removed here"
            ));
        }
        self.modify(entity, &format!("Remove {type_name}"), None, |desc| {
            desc.components.retain(|c| c.type_name != type_name);
        })
    }

    // ----- Hierarchy, picking and framing ------------------------------------------------

    /// Every entity of the scene, parents before their children.
    pub fn hierarchy(&self) -> Vec<HierarchyRow> {
        let mut rows = Vec::new();
        match self.state {
            PlayState::Editing => {
                for (i, node) in self.nodes.iter().enumerate() {
                    node.visit(&mut vec![i], &mut |tree_path, node| {
                        let path = self.tree_to_doc(tree_path);
                        let prefab = path
                            .as_ref()
                            .and_then(|p| history::entity_at(&self.document, p))
                            .and_then(|d| d.prefab.clone());
                        let fallback = match tree_path {
                            [index] => *index as u32,
                            _ => node.entity.index(),
                        };
                        let level = self
                            .document
                            .entities
                            .get(tree_path[0])
                            .map_or(0, |d| d.level);
                        rows.push(HierarchyRow {
                            depth: tree_path.len() - 1,
                            has_children: !node.children.is_empty(),
                            level,
                            ..row(node.entity, path, fallback, &node.resolved, prefab)
                        });
                    });
                }
            }
            _ => {
                let mut roots: Vec<Entity> = self
                    .world
                    .query_ref::<(Entity, &SceneEntity)>()
                    .map(|(entity, _)| entity)
                    .filter(|&e| hierarchy::parent(&self.world, e).is_none())
                    .collect();
                // Scene order first, then entities spawned while playing.
                roots.sort_by_key(|&e| {
                    let position = self.play_entities.iter().position(|&p| p == e);
                    (position.unwrap_or(usize::MAX), e.index())
                });
                let mut stack: Vec<(Entity, usize)> =
                    roots.into_iter().rev().map(|e| (e, 0)).collect();
                while let Some((entity, depth)) = stack.pop() {
                    let Some(scene) = self.world.get::<SceneEntity>(entity) else {
                        continue;
                    };
                    let children = hierarchy::children(&self.world, entity);
                    let mut row = row(entity, None, entity.index(), &scene.source, None);
                    if let Some(name) = self.world.get::<Name>(entity) {
                        row.label.clone_from(&name.0);
                    }
                    rows.push(HierarchyRow {
                        depth,
                        has_children: !children.is_empty(),
                        ..row
                    });
                    stack.extend(children.iter().rev().map(|&c| (c, depth + 1)));
                }
            }
        }
        rows
    }

    /// Clickable boxes of an entity, in world space (via each box's matrix).
    pub fn shapes(&mut self, entity: Entity) -> Vec<(Aabb, ackee_engine::core::math::Mat4)> {
        let (Some(desc), Some(transform)) =
            (self.description(entity), self.world_transform(entity))
        else {
            return Vec::new();
        };
        self.bounds.shapes(&desc, &transform, &self.asset_root)
    }

    /// The closest entity under a ray from the scene view. Hidden and locked entities can't
    /// be picked.
    pub fn pick(&mut self, ray: &Ray) -> Option<Entity> {
        let candidates: Vec<Entity> = self
            .hierarchy()
            .iter()
            .map(|r| r.entity)
            .filter(|&e| !self.is_hidden(e) && !self.is_locked(e))
            .collect();
        let shapes: Vec<_> = candidates
            .into_iter()
            .map(|e| (e, self.shapes(e)))
            .collect();
        crate::picking::pick(ray, shapes).map(|(entity, _)| entity)
    }

    /// Points the scene camera at the selection.
    pub fn frame_selection(&mut self) {
        let mut shapes = Vec::new();
        for entity in self.selected() {
            shapes.extend(self.shapes(entity));
        }
        if let Some((center, radius)) = crate::picking::bounding_sphere(&shapes) {
            self.camera.frame(center, radius);
        }
    }

    /// Points the scene camera at the whole scene (ignoring very large objects like floors).
    pub fn frame_all(&mut self) {
        let entities: Vec<Entity> = self.hierarchy().iter().map(|r| r.entity).collect();
        let mut shapes = Vec::new();
        for entity in entities {
            let entity_shapes = self.shapes(entity);
            if crate::picking::bounding_sphere(&entity_shapes).is_some_and(|(_, r)| r < 15.0) {
                shapes.extend(entity_shapes);
            }
        }
        if let Some((center, radius)) = crate::picking::bounding_sphere(&shapes) {
            self.camera.frame(center, radius * 0.6);
        }
    }

    /// A point in front of the scene camera to place new objects at.
    pub fn placement_point(&self) -> Vec3 {
        let ray = Ray {
            origin: self.camera.transform().translation,
            direction: self.camera.transform().forward(),
        };
        ray.intersect_plane_y(0.0)
            .filter(|p| p.distance(self.camera.focus) < self.camera.distance * 2.0)
            .unwrap_or(self.camera.focus)
    }

    /// The first active game camera, for the game view, with its world transform.
    pub fn game_camera(&self) -> Option<(Transform, Camera)> {
        self.world
            .query_ref::<(Entity, &Camera)>()
            .find(|(_, camera)| camera.active)
            .and_then(|(e, c)| Some((self.world_transform(e)?, *c)))
    }

    /// Whether the scene has an active 3D or 2D camera to show in the game view.
    pub fn has_game_camera(&self) -> bool {
        self.game_camera().is_some()
            || self
                .world
                .query_ref::<&ackee_engine::render::Camera2d>()
                .any(|camera| camera.active)
    }

    /// Entities with cameras or lights, with their world transforms, for drawing their
    /// markers in the scene view.
    pub fn markers(&self) -> Vec<(Entity, Transform, EntityKind)> {
        let mut markers: Vec<(Entity, EntityKind)> = self
            .world
            .query_ref::<(Entity, &Camera)>()
            .map(|(e, _)| (e, EntityKind::Camera))
            .collect();
        markers.extend(
            self.world
                .query_ref::<(Entity, &DirectionalLight)>()
                .map(|(e, _)| (e, EntityKind::Light)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &PointLight)>()
                .map(|(e, _)| (e, EntityKind::Light)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &SpotLight)>()
                .map(|(e, _)| (e, EntityKind::Light)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &ackee_engine::render::Camera2d)>()
                .map(|(e, _)| (e, EntityKind::Camera)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &ackee_engine::render::ParticleEmitter)>()
                .map(|(e, _)| (e, EntityKind::Particles)),
        );
        markers
            .into_iter()
            .filter_map(|(e, kind)| Some((e, self.world_transform(e)?, kind)))
            .collect()
    }

    // ----- Play mode ---------------------------------------------------------------------

    /// Where `entity` is in the play world, as child indices from a top-level entity.
    fn play_path(&self, entity: Entity) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        let mut current = entity;
        while let Some(parent) = hierarchy::parent(&self.world, current) {
            path.push(
                hierarchy::children(&self.world, parent)
                    .iter()
                    .position(|&c| c == current)?,
            );
            current = parent;
        }
        path.push(self.play_entities.iter().position(|&e| e == current)?);
        path.reverse();
        Some(path)
    }

    fn play_entity(&self, path: &[usize]) -> Option<Entity> {
        let (&first, rest) = path.split_first()?;
        let mut entity = *self.play_entities.get(first)?;
        for &index in rest {
            entity = *hierarchy::children(&self.world, entity).get(index)?;
        }
        Some(entity)
    }

    /// Starts playing a copy of the scene, or resumes from pause.
    pub fn play(&mut self) {
        match self.state {
            PlayState::Paused if self.graph_pause.is_some() => {
                self.graph_step(ackee_engine::graph::vm::StepMode::Continue);
            }
            PlayState::Paused => self.state = PlayState::Playing,
            PlayState::Playing => {}
            PlayState::Editing => {
                self.finish_terrain_stroke();
                self.history.seal();
                let selected: Vec<Vec<usize>> = self
                    .selection
                    .iter()
                    .filter_map(|e| self.locations.get(e).cloned())
                    .collect();
                self.world.insert_resource(Time::default());
                self.world
                    .insert_resource(ackee_engine::core::FixedTime::default());
                self.world.insert_resource(Input::default());
                self.world
                    .remove_resource::<ackee_engine::physics::Physics>();
                self.play_schedule = game_schedule(true);
                self.install_game_resources();
                self.play_entities = self.spawn_document().into_iter().map(|(e, _)| e).collect();
                self.start_scene_state();
                self.graph_pause = None;
                self.graph_debug.apply(&mut self.world);
                self.nodes.clear();
                self.locations.clear();
                self.state = PlayState::Playing;
                self.selection = selected
                    .iter()
                    .filter_map(|path| self.play_entity(path))
                    .collect();
                if let Err(error) = self.start_net_play() {
                    ackee_engine::core::log::error!(%error, "networked play did not start");
                    self.stop_net_play();
                }
                ackee_engine::core::log::info!("play");
            }
        }
    }

    /// What a game starts a scene with besides its entities: the project's and the scene's rule
    /// switches (ADR 0156) and the values it gives module resources.
    fn start_scene_state(&mut self) {
        let off = self.project_rules_off();
        ackee_engine::rules::start_off(&mut self.world, &off);
        let resources =
            ackee_engine::data_systems::scene_resources(&self.world, &self.document.resources);
        ackee_engine::data_systems::apply_resources(&mut self.world, &resources);
        if let Some(path) = self.document.rules_file.clone() {
            let root = self.asset_root.clone();
            ackee_engine::data_rules::load_scene_file(&mut self.world, &path, &root);
        }
        ackee_engine::rules::apply_scene(&mut self.world, &self.document.rules);
    }

    /// The rules the project's `[rules] disabled` starts off.
    fn project_rules_off(&self) -> Vec<String> {
        self.project
            .as_ref()
            .map(|p| p.manifest.rules.disabled.clone())
            .unwrap_or_default()
    }

    pub fn pause(&mut self) {
        if self.state == PlayState::Playing {
            self.state = PlayState::Paused;
        }
    }

    /// Stops playing and restores the scene as it was before play started.
    pub fn stop(&mut self) {
        if self.state == PlayState::Editing {
            return;
        }
        let selected: Vec<Vec<usize>> = self
            .selection
            .iter()
            .filter_map(|&e| self.play_path(e))
            .collect();
        self.stop_net_play();
        self.play_entities.clear();
        self.graph_pause = None;
        self.state = PlayState::Editing;
        // The next play reads the project's switches afresh; the scene's go with the scene.
        let off = self.project_rules_off();
        ackee_engine::rules::start_on(&mut self.world, &off);
        self.world.insert_resource(Input::default());
        self.selection.clear();
        self.rebuild();
        self.selection = selected
            .iter()
            .filter_map(|path| self.node(path).map(|n| n.entity))
            .collect();
        ackee_engine::core::log::info!("stopped; scene restored");
    }

    /// Runs one frame of gameplay (while paused).
    pub fn step(&mut self) {
        if self.state == PlayState::Paused {
            self.run_game_frame(Duration::from_secs_f64(1.0 / 60.0));
        }
    }

    fn run_game_frame(&mut self, delta: Duration) {
        if let Some(time) = self.world.resource_mut::<Time>() {
            time.update_with_delta(delta);
        }
        // Play in the editor is played in real time: the game reads the machine's clock.
        ackee_engine::wall_clock::advance(&mut self.world, false);
        // Graph components spawned since the last frame get their breakpoints before they run.
        if self.graph_debug.is_active() {
            self.graph_debug.apply(&mut self.world);
        }
        self.play_schedule.run(&mut self.world);
        self.check_graph_pause();
        if let Some(session) = &mut self.net_session {
            for client in &mut session.clients {
                if let Some(time) = client.world.resource_mut::<Time>() {
                    time.update_with_delta(delta);
                }
                client.schedule.run(&mut client.world);
            }
        }
    }

    // ----- Graph editing -----------------------------------------------------------------

    /// The graph node registry of everything loaded (engine functions and components, every
    /// module's components, and graph modules' assets).
    /// The directory graph searches cover: the project's, or the scene's without one.
    pub fn graph_search_root(&self) -> PathBuf {
        self.project
            .as_ref()
            .map_or_else(|| self.asset_root.clone(), |p| p.dir.clone())
    }

    /// Every graph under [`Editor::graph_search_root`] searched for `query`, open or not.
    pub fn search_graphs(&self, query: &str) -> Vec<crate::graph_search::GraphHit> {
        let registry = self.graph_registry();
        crate::graph_search::search_project(&self.graph_search_root(), Some(&registry), query)
    }

    /// The project's user file (bookmarks, favourites, open graphs, breakpoints); an empty
    /// one without a project.
    pub fn user_file(&self) -> crate::graph_debug::UserFile {
        self.project
            .as_ref()
            .map(|p| crate::graph_debug::UserFile::load(&p.dir))
            .unwrap_or_default()
    }

    /// Changes the project's user file; without a project there is nowhere to keep it.
    pub fn update_user_file(
        &self,
        change: impl FnOnce(&mut crate::graph_debug::UserFile),
    ) -> Result<(), String> {
        let project = self.project.as_ref().ok_or("open a project to keep this")?;
        crate::graph_debug::UserFile::update(&project.dir, change)
    }

    pub fn graph_registry(&self) -> ackee_engine::graph::NodeRegistry {
        self.world
            .resource::<ScriptHost>()
            .map(|host| host.graph_registry(&self.world))
            .unwrap_or_else(ackee_engine::graph::NodeRegistry::with_builtins)
    }

    /// The project's graph files, with the graph module each belongs to, sorted by path.
    pub fn graph_files(&self) -> Vec<(String, PathBuf)> {
        fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path
                    .to_string_lossy()
                    .ends_with(ackee_engine::graph::GRAPH_EXTENSION)
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        for (module, dir) in &self.graphs {
            let mut paths = Vec::new();
            collect(dir, &mut paths);
            files.extend(paths.into_iter().map(|p| (module.clone(), p)));
        }
        files.sort_by(|a, b| a.1.cmp(&b.1));
        files
    }

    /// The project's animation graphs, sorted by path.
    ///
    /// Unlike [`Editor::graph_files`], these come out of the **asset** directory rather than
    /// the graph modules: an animation graph is one of a character's assets, not a component
    /// type, so it is not in a module, has no `module.File` type name, and ships inside the
    /// content pack.
    pub fn animation_graph_files(&self) -> Vec<PathBuf> {
        fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path
                    .to_string_lossy()
                    .ends_with(ackee_engine::graph::ANIMATION_GRAPH_EXTENSION)
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        collect(&self.asset_root, &mut files);
        files.sort();
        files
    }

    /// The component type a graph file defines (`module.File`), when it is in one of the
    /// project's graph modules.
    pub fn graph_type_name(&self, path: &Path) -> Option<String> {
        let path = ackee_project::normalize(path).ok()?;
        let stem = path
            .file_name()?
            .to_str()?
            .strip_suffix(ackee_engine::graph::GRAPH_EXTENSION)?
            .to_owned();
        self.graphs.iter().find_map(|(module, dir)| {
            let dir = ackee_project::normalize(dir).ok()?;
            path.starts_with(&dir).then(|| format!("{module}.{stem}"))
        })
    }

    // ----- Graph debugger ----------------------------------------------------------------

    /// Breakpoints on graph nodes, from the project's user file.
    pub fn graph_breakpoints(&self) -> impl Iterator<Item = &crate::graph_debug::GraphBreakpoint> {
        self.graph_debug.breakpoints.iter()
    }

    /// Adds or removes a breakpoint, saving the user file and applying it to a running game.
    pub fn set_graph_breakpoint(
        &mut self,
        breakpoint: crate::graph_debug::GraphBreakpoint,
        on: bool,
    ) {
        let changed = if on {
            self.graph_debug.breakpoints.insert(breakpoint)
        } else {
            self.graph_debug.breakpoints.remove(&breakpoint)
        };
        if !changed {
            return;
        }
        self.graph_debug_changed();
    }

    /// Saves the debugger's settings that last (breakpoints, their options, data
    /// breakpoints) to the user file, and applies them to a running game.
    fn graph_debug_changed(&mut self) {
        if let Some(project) = &self.project {
            let debug = &self.graph_debug;
            let result = crate::graph_debug::UserFile::update(&project.dir, |file| {
                file.graph_breakpoints = debug.breakpoints.iter().cloned().collect();
                file.graph_breakpoint_options = debug
                    .options
                    .iter()
                    .filter(|(b, o)| debug.breakpoints.contains(b) && !o.is_empty())
                    .map(|(b, o)| (b.clone(), o.clone()))
                    .collect();
                file.graph_data_breakpoints = debug.data.iter().cloned().collect();
            });
            if let Err(error) = result {
                ackee_engine::core::log::error!(%error, "cannot save graph breakpoints");
            }
        }
        if self.state != PlayState::Editing {
            self.graph_debug.apply(&mut self.world);
        }
    }

    /// A breakpoint's condition and hit count.
    pub fn graph_breakpoint_options(
        &self,
        breakpoint: &crate::graph_debug::GraphBreakpoint,
    ) -> crate::graph_debug::BreakpointOptions {
        self.graph_debug
            .options
            .get(breakpoint)
            .cloned()
            .unwrap_or_default()
    }

    /// Gives a breakpoint (adding it if needed) a condition and hit count; a condition that
    /// doesn't parse is refused.
    pub fn set_graph_breakpoint_options(
        &mut self,
        breakpoint: crate::graph_debug::GraphBreakpoint,
        options: crate::graph_debug::BreakpointOptions,
    ) -> Result<(), String> {
        options.to_breakpoint()?;
        self.graph_debug.breakpoints.insert(breakpoint.clone());
        if options.is_empty() {
            self.graph_debug.options.remove(&breakpoint);
        } else {
            self.graph_debug.options.insert(breakpoint, options);
        }
        self.graph_debug_changed();
        Ok(())
    }

    /// How often a breakpoint was reached with its condition holding, over every debugged
    /// instance of its graph.
    pub fn graph_breakpoint_hits(
        &mut self,
        breakpoint: &crate::graph_debug::GraphBreakpoint,
    ) -> u64 {
        let section = breakpoint.section.to_section();
        let node = ackee_engine::graph::NodeId(breakpoint.node);
        self.world.resource_scope::<ScriptHost, _>(|world, host| {
            host.graph_components(world)
                .into_iter()
                .filter(|(_, ty)| *ty == breakpoint.graph)
                .filter_map(|(entity, ty)| {
                    host.with_graph_instance(world, entity, &ty, |_, instance| {
                        instance
                            .debugger()
                            .and_then(|d| d.breakpoint(&section, node))
                            .map_or(0, |b| b.hits)
                    })
                })
                .sum::<u64>()
        })
    }

    pub fn graph_data_breakpoints(
        &self,
    ) -> impl Iterator<Item = &crate::graph_debug::GraphDataBreakpoint> {
        self.graph_debug.data.iter()
    }

    /// Stops graph runs right after they write a variable (or no longer).
    pub fn set_graph_data_breakpoint(
        &mut self,
        breakpoint: crate::graph_debug::GraphDataBreakpoint,
        on: bool,
    ) {
        let changed = if on {
            self.graph_debug.data.insert(breakpoint)
        } else {
            self.graph_debug.data.remove(&breakpoint)
        };
        if changed {
            self.graph_debug_changed();
        }
    }

    /// Why the paused graph run stopped.
    pub fn graph_stop_reason(&mut self) -> Option<ackee_engine::graph::vm::StopReason> {
        let pause = self.graph_pause.clone()?;
        self.world
            .resource_scope::<ScriptHost, _>(|world, host| {
                host.with_graph_instance(world, pause.entity, &pause.type_name, |_, instance| {
                    instance.debugger().and_then(|d| d.stop_reason().cloned())
                })
            })
            .flatten()
    }

    /// The watch expressions, from the user file.
    pub fn graph_watches(&self) -> Vec<String> {
        self.user_file().graph_watches
    }

    pub fn set_graph_watches(&self, watches: Vec<String>) -> Result<(), String> {
        self.update_user_file(|file| file.graph_watches = watches)
    }

    /// Each watch expression's value in the paused graph run, as text.
    pub fn graph_watch_values(&mut self) -> Vec<(String, Result<String, String>)> {
        let watches = self.graph_watches();
        let Some(pause) = self.graph_pause.clone() else {
            return watches
                .into_iter()
                .map(|w| (w, Err("play is not stopped in a graph".to_owned())))
                .collect();
        };
        let section = pause.stack.first().map(|s| s.section.clone());
        self.world
            .resource_scope::<ScriptHost, _>(|world, host| {
                host.with_graph_instance(
                    world,
                    pause.entity,
                    &pause.type_name,
                    |program, instance| {
                        watches
                            .iter()
                            .map(|w| {
                                let value = ackee_engine::graph::vm::watch(
                                    program,
                                    instance,
                                    section.as_ref(),
                                    w,
                                )
                                .map(|v| v.to_string());
                                (w.clone(), value)
                            })
                            .collect::<Vec<_>>()
                    },
                )
            })
            .unwrap_or_default()
    }

    /// Adds up each graph node's time while on (the Profiler tab); turning it on starts over.
    pub fn set_graph_profiling(&mut self, on: bool) {
        self.graph_debug.profiling = on;
        if self.state != PlayState::Editing {
            self.graph_debug.apply(&mut self.world);
        }
    }

    pub fn graph_profiling(&self) -> bool {
        self.graph_debug.profiling
    }

    /// Each graph node's runs and time since profiling started, summed over the instances
    /// of its graph, slowest first.
    pub fn graph_node_times(
        &mut self,
    ) -> Vec<(
        String,
        ackee_engine::graph::Section,
        ackee_engine::graph::NodeId,
        ackee_engine::graph::vm::NodeTime,
    )> {
        let mut sums: std::collections::BTreeMap<
            (
                String,
                ackee_engine::graph::Section,
                ackee_engine::graph::NodeId,
            ),
            ackee_engine::graph::vm::NodeTime,
        > = std::collections::BTreeMap::new();
        self.world.resource_scope::<ScriptHost, _>(|world, host| {
            for (entity, ty) in host.graph_components(world) {
                host.with_graph_instance(world, entity, &ty, |_, instance| {
                    let Some(debugger) = instance.debugger() else {
                        return;
                    };
                    for ((section, node), time) in debugger.node_times() {
                        let sum = sums
                            .entry((ty.clone(), section.clone(), *node))
                            .or_default();
                        sum.runs += time.runs;
                        sum.seconds += time.seconds;
                    }
                });
            }
        });
        let mut out: Vec<_> = sums
            .into_iter()
            .map(|((ty, section, node), time)| (ty, section, node, time))
            .collect();
        out.sort_by(|a, b| b.3.seconds.total_cmp(&a.3.seconds));
        out
    }

    /// Stops in graph runs whose caller waited (graph functions called from C++ or Rust),
    /// oldest first.
    pub fn graph_held_stops(&self) -> Vec<crate::graph_debug::HeldStop> {
        self.graph_debug
            .held
            .lock()
            .map(|held| held.clone())
            .unwrap_or_default()
    }

    pub fn clear_graph_held_stops(&self) {
        if let Ok(mut held) = self.graph_debug.held.lock() {
            held.clear();
        }
    }

    /// Debugs only this entity's graph components (all when `None`).
    pub fn set_graph_debug_instance(&mut self, entity: Option<Entity>) {
        self.graph_debug.instance = entity;
        if self.state != PlayState::Editing {
            self.graph_debug.apply(&mut self.world);
        }
    }

    /// The graph run play is paused at, with its call stack.
    pub fn graph_pause(&self) -> Option<&ackee_engine::script_host::GraphPause> {
        self.graph_pause.as_ref()
    }

    /// Continues the paused graph run: to the next breakpoint (play resumes) or by a step
    /// (play stays paused).
    pub fn graph_step(&mut self, mode: ackee_engine::graph::vm::StepMode) {
        let Some(pause) = self.graph_pause.take() else {
            return;
        };
        let result = self.world.resource_scope::<ScriptHost, _>(|world, host| {
            host.resume_graph(world, pause.entity, &pause.type_name, mode)
        });
        if let Err(error) = result {
            ackee_engine::core::log::error!(%error, "cannot resume the graph");
        }
        self.check_graph_pause();
        if self.graph_pause.is_none() && mode == ackee_engine::graph::vm::StepMode::Continue {
            self.state = PlayState::Playing;
        }
    }

    /// A pin's last value in the paused graph instance.
    pub fn graph_pin_value(
        &mut self,
        section: &ackee_engine::graph::Section,
        node: ackee_engine::graph::NodeId,
        pin: &str,
    ) -> Option<ackee_engine::reflect::PropertyValue> {
        let pause = self.graph_pause.clone()?;
        self.world.resource_scope::<ScriptHost, _>(|world, host| {
            host.graph_pin_value(world, pause.entity, &pause.type_name, section, node, pin)
        })
    }

    /// The nodes a debugged graph instance ran recently, oldest first.
    pub fn graph_trace(
        &mut self,
        entity: Entity,
        type_name: &str,
    ) -> Vec<ackee_engine::graph::vm::TraceEntry> {
        self.world
            .resource_scope::<ScriptHost, _>(|world, host| {
                host.with_graph_instance(world, entity, type_name, |_, instance| {
                    instance
                        .debugger()
                        .map(|d| d.trace().cloned().collect())
                        .unwrap_or_default()
                })
            })
            .unwrap_or_default()
    }

    /// Pauses play when a graph run stopped.
    fn check_graph_pause(&mut self) {
        if self.state == PlayState::Editing {
            return;
        }
        self.graph_pause = self
            .world
            .resource_scope::<ScriptHost, _>(|world, host| host.paused_graphs(world))
            .into_iter()
            .next();
        if let Some(pause) = &self.graph_pause {
            if self.state == PlayState::Playing {
                ackee_engine::core::log::info!(graph = %pause.type_name, "paused at a graph breakpoint");
            }
            self.state = PlayState::Paused;
        }
    }

    /// Hot-reloads gameplay modules whose libraries (or graph directories) have changed,
    /// rebuilding the scene when the set of component types changed. Returns one report per
    /// module that was reloaded, and the error for one that could not be.
    ///
    /// [`Editor::update`] calls this every frame in edit mode; tools call it after a build.
    pub fn reload_modules(&mut self) -> Vec<Result<ackee_engine::ReloadReport, String>> {
        let reports = self
            .world
            .resource_scope::<ScriptHost, _>(|world, host| host.poll_hot_reload(world));
        let mut types_changed = false;
        let reports: Vec<Result<ackee_engine::ReloadReport, String>> = reports
            .into_iter()
            .map(|report| match report {
                Ok(report) => {
                    ackee_engine::core::log::info!(module = %report.module, "reloaded gameplay module");
                    types_changed |=
                        !report.types_added.is_empty() || !report.types_removed.is_empty();
                    Ok(report)
                }
                Err(error) => {
                    ackee_engine::core::log::error!(%error, "module reload failed");
                    Err(error.to_string())
                }
            })
            .collect();
        if types_changed {
            self.rebuild();
        }
        reports
    }

    /// Advances the editor by `delta`: gameplay while playing; in edit mode, reloading
    /// rebuilt gameplay modules and changed textures and models.
    pub fn update(&mut self, delta: Duration) {
        match self.state {
            PlayState::Playing => self.run_game_frame(delta),
            PlayState::Paused => {}
            PlayState::Editing => {
                if let Some(time) = self.world.resource_mut::<Time>() {
                    time.update_with_delta(delta);
                }
                let _ = self.reload_modules();
                reload_changed_render_assets(&mut self.world);
                hierarchy::propagate_transforms(&mut self.world);
            }
        }
    }

    /// Call after rendering each frame: clears per-frame input.
    pub fn end_frame(&mut self) {
        if let Some(input) = self.world.resource_mut::<Input>() {
            input.end_frame();
        }
        ackee_engine::game::end_ui_frame(&mut self.world);
        if let Some(session) = &mut self.net_session {
            for client in &mut session.clients {
                if let Some(input) = client.world.resource_mut::<Input>() {
                    input.end_frame();
                }
                ackee_engine::game::end_ui_frame(&mut client.world);
            }
        }
    }

    /// Live globals (play mode) or the document's (edit mode).
    pub fn globals(&self) -> BTreeMap<String, f64> {
        match self.state {
            PlayState::Editing => self.document.globals.clone(),
            _ => self
                .world
                .resource::<Globals>()
                .map(|g| g.0.clone())
                .unwrap_or_default(),
        }
    }

    pub fn environment(&self) -> EnvironmentDesc {
        self.world
            .resource::<SceneEnvironment>()
            .map_or_else(|| self.document.environment.clone(), |e| e.0.clone())
    }

    // ----- Weather ---------------------------------------------------------------------

    /// The weather the scene is running, while it is running one.
    ///
    /// Present whenever the world has the resource, which is whenever the scene's
    /// `environment.weather` asked for it — in play mode *and* in edit mode, because
    /// [`apply_environment`] puts it in either way so the sun follows the scrubber without
    /// pressing Play. What the two modes differ in is who owns the state: editing, the
    /// document does and the resource is rebuilt from it; playing, the resource does and the
    /// document is not to be touched.
    pub fn weather(&self) -> Option<&Weather> {
        self.world.resource::<Weather>()
    }

    pub fn weather_mut(&mut self) -> Option<&mut Weather> {
        self.world.resource_mut::<Weather>()
    }

    /// The running weather as a scene would write it: what the editor's panel edits in play
    /// mode.
    pub fn live_weather(&self) -> Option<WeatherDesc> {
        self.weather().map(Weather::to_desc)
    }

    /// Every `*.weather.ron` preset this project can name, in the order the panel lists them.
    ///
    /// Two kinds of answer, and the difference matters because it is what
    /// [`ackee_scene::weather::preset_candidates`] will do with the string afterwards: a bare
    /// `storm` is one of the presets found in a `content/weather` directory beside the assets
    /// or above them (the engine's own six, or a project's copies of them), and anything else
    /// is a path relative to the asset root, suffix and all, which is how a one-off preset
    /// kept beside the scene that uses it is named.
    pub fn weather_presets(&self) -> Vec<String> {
        use ackee_scene::weather::PRESET_DIR;

        let root = self.asset_root();
        let mut named: Vec<String> = Vec::new();
        for dir in std::iter::once(root)
            .chain(root.ancestors().skip(1))
            .map(|base| base.join(PRESET_DIR))
        {
            for name in preset_names_in(&dir) {
                if !named.contains(&name) {
                    named.push(name);
                }
            }
        }
        named.sort();
        // And the loose ones: a preset written beside the scene rather than in a directory
        // the bare-name search walks, which has to be named by its path or it cannot be found
        // again.
        let mut loose = Vec::new();
        loose_presets(root, root, 0, &mut loose);
        loose.sort();
        named.extend(loose);
        named
    }

    /// Applies a named preset to the running weather over `seconds`.
    ///
    /// Play mode only in spirit: it writes the resource and leaves the document alone, so a
    /// storm tried out in the viewport is not a change to the scene file.
    pub fn apply_weather_preset(&mut self, name: &str, seconds: f32) -> Result<(), String> {
        ackee_engine::weather::apply_preset_named(&mut self.world, name, seconds)
    }

    /// Pushes a described weather into the running world: every field that differs from what
    /// is in force becomes a target over `seconds`.
    ///
    /// Targets rather than values, because that is what gameplay does and what the network
    /// sends, and a second way to move the weather is a second thing that can disagree with
    /// the first. The clock and the switches are set outright — there is nothing to ease
    /// between two dates, or between rain and snow — and the time of day snaps, because a
    /// scrubber that eased would fight the hand dragging it.
    pub fn set_live_weather(&mut self, after: &WeatherDesc, seconds: f32) -> Result<(), String> {
        use ackee_engine::weather::{WEATHER_FIELDS, WeatherField};

        let Some(before) = self.live_weather() else {
            return Err("this scene has no weather to set".to_owned());
        };
        let targets: [(WeatherField, f32, f32); WEATHER_FIELDS.len()] = [
            (
                WeatherField::CloudCover,
                before.cloud_cover,
                after.cloud_cover,
            ),
            (
                WeatherField::PrecipitationIntensity,
                before.precipitation.intensity,
                after.precipitation.intensity,
            ),
            (WeatherField::Wetness, before.wetness, after.wetness),
            (WeatherField::SnowCover, before.snow_cover, after.snow_cover),
            (
                WeatherField::FogDensity,
                before.fog_density,
                after.fog_density,
            ),
            (
                WeatherField::WindDirection,
                before.wind.direction,
                after.wind.direction,
            ),
            (WeatherField::WindSpeed, before.wind.speed, after.wind.speed),
            (
                WeatherField::WindGustiness,
                before.wind.gustiness,
                after.wind.gustiness,
            ),
            (
                WeatherField::LightningRate,
                before.storm.lightning_rate,
                after.storm.lightning_rate,
            ),
            (
                WeatherField::Temperature,
                before.temperature,
                after.temperature,
            ),
        ];
        let Some(weather) = self.weather_mut() else {
            return Err("this scene has no weather to set".to_owned());
        };
        for (field, was, now) in targets {
            if was != now {
                weather.set_target(field, now, seconds);
            }
        }
        if before.time_of_day != after.time_of_day {
            weather.set_time_of_day(after.time_of_day);
        }
        weather.day_length = after.day_length;
        weather.advance_time = after.advance_time;
        weather.latitude = after.latitude;
        weather.date = after.date;
        weather.precipitation_kind = after.precipitation.kind;
        weather.cloud_base = after.cloud_base;
        weather.bolt_frames = after.bolt_frames;
        weather.flash_frames = after.flash_frames;
        weather.thunder = after.thunder.clone();
        Ok(())
    }
}

/// The bare names of the presets in one `content/weather` directory.
fn preset_names_in(dir: &Path) -> Vec<String> {
    use ackee_scene::weather::PRESET_SUFFIX;

    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.strip_suffix(PRESET_SUFFIX).map(str::to_owned)
        })
        .collect()
}

/// Every `*.weather.ron` under the asset root that is not in a `content/weather` directory,
/// as a path relative to the root with forward slashes.
///
/// Bounded in depth because it runs while the panel is drawing: a project deep enough for the
/// limit to bite keeps its presets where the bare-name search looks.
fn loose_presets(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    use ackee_scene::weather::{PRESET_DIR, PRESET_SUFFIX};

    const MAX_DEPTH: usize = 6;
    if depth > MAX_DEPTH || dir.ends_with(PRESET_DIR) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            loose_presets(root, &path, depth + 1, out);
        } else if path.to_string_lossy().ends_with(PRESET_SUFFIX)
            && let Ok(relative) = path.strip_prefix(root)
        {
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn row(
    entity: Entity,
    path: Option<EntityPath>,
    fallback_number: u32,
    desc: &EntityDesc,
    prefab: Option<String>,
) -> HierarchyRow {
    let kind = if desc.camera.is_some() || desc.camera_2d.is_some() {
        EntityKind::Camera
    } else if desc.directional_light.is_some()
        || desc.point_light.is_some()
        || desc.spot_light.is_some()
        || desc.rect_light.is_some()
        || desc.disc_light.is_some()
    {
        EntityKind::Light
    } else if desc.mesh.is_some() {
        EntityKind::Mesh
    } else if desc.sprite.is_some() {
        EntityKind::Sprite
    } else if desc.particles.is_some() {
        EntityKind::Particles
    } else if desc.collider.is_some() || desc.rigid_body.is_some() {
        EntityKind::Physics
    } else if !desc.components.is_empty() {
        EntityKind::Script
    } else {
        EntityKind::Empty
    };
    let label = desc.name.clone().unwrap_or_else(|| {
        prefab
            .as_deref()
            .and_then(|p| Path::new(p).file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("Entity {fallback_number}"))
    });
    HierarchyRow {
        entity,
        path,
        depth: 0,
        has_children: false,
        level: 0,
        label,
        prefab,
        kind,
    }
}

/// Property values that changed between two descriptions that are otherwise identical, as
/// `(component, property, new value)`. `None` if anything else changed or a value was removed.
fn property_changes(
    old: &EntityDesc,
    new: &EntityDesc,
) -> Option<Vec<(String, String, PropertyLiteral)>> {
    let mut same_otherwise = old.clone();
    same_otherwise.components.clone_from(&new.components);
    if same_otherwise != *new || old.components.len() != new.components.len() {
        return None;
    }
    let mut changes = Vec::new();
    for (before, after) in old.components.iter().zip(&new.components) {
        if before.type_name != after.type_name
            || before
                .properties
                .keys()
                .any(|k| !after.properties.contains_key(k))
        {
            return None;
        }
        for (name, value) in &after.properties {
            if before.properties.get(name) != Some(value) {
                changes.push((after.type_name.clone(), name.clone(), value.clone()));
            }
        }
    }
    Some(changes)
}

/// The scene description of `transform`, keeping `previous`'s rotation angles (and
/// `look_at`) when the rotation didn't change, so moving an entity doesn't rewrite them.
/// What the VAT tool baked (see [`Editor::bake_vat`]).
#[derive(Debug, Clone, PartialEq)]
pub struct VatPreview {
    /// The VAT source, relative to the asset root.
    pub asset: String,
    pub vertices: u32,
    pub frames: u32,
    /// Each clip and its frames.
    pub clips: Vec<(String, u32)>,
    /// The two textures' size in texels, and what they take on the GPU together.
    pub texture: (u32, u32),
    pub bytes: u64,
}

/// What the fracture tool made (see [`Editor::fracture`]).
#[derive(Debug, Clone, PartialEq)]
pub struct FracturePreview {
    /// The fracture asset, relative to the asset root.
    pub asset: String,
    pub pieces: usize,
    pub connections: usize,
    pub clusters: u32,
    /// The whole mesh's volume and its pieces' added up (they agree).
    pub volume: f32,
    pub pieces_volume: f32,
}

pub fn transform_desc(previous: &TransformDesc, transform: &Transform) -> TransformDesc {
    let round = |v: Vec3| v.to_array().map(|x| (x * 10_000.0).round() / 10_000.0);
    let old_rotation: Quat = previous.to_transform().rotation;
    let rotation_unchanged = old_rotation.abs_diff_eq(transform.rotation, 1e-5)
        || old_rotation.abs_diff_eq(-transform.rotation, 1e-5);
    // `look_at` aims from the translation, so a moved entity keeps its explicit rotation.
    let aim_unchanged = previous.look_at.is_none()
        || Vec3::from(previous.translation).abs_diff_eq(transform.translation, 1e-5);
    let mut desc = TransformDesc {
        translation: round(transform.translation),
        scale: round(transform.scale),
        ..*previous
    };
    if !(rotation_unchanged && aim_unchanged) {
        let fresh = TransformDesc::from_transform(transform);
        desc.rotation = fresh.rotation.map(|x| (x * 1000.0).round() / 1000.0);
        desc.look_at = None;
    }
    desc
}

/// The child entities that give a placed model the colliders its `<model>.model.ron` lists
/// ([`ackee_engine::scene::format::ModelSettings::colliders`]), each at its place in the
/// model's frame. None for a model without a settings file or without colliders.
pub fn collider_children(model: &Path) -> Vec<EntityDesc> {
    use ackee_engine::scene::format::{ColliderDesc, ModelSettings, ShapeDesc};
    let path = ModelSettings::path_for(model);
    let Some(settings) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| ModelSettings::parse(&text, &path).ok())
    else {
        return Vec::new();
    };
    settings
        .colliders
        .into_iter()
        .map(|collider| {
            let name = match &collider.shape {
                ShapeDesc::ConvexHull { .. } => "Convex Collider",
                ShapeDesc::TriMesh { .. } => "Mesh Collider",
                ShapeDesc::Cuboid { .. } | ShapeDesc::RoundCuboid { .. } => "Box Collider",
                ShapeDesc::Ball { .. } => "Sphere Collider",
                _ => "Collider",
            };
            let placement = Transform {
                translation: Vec3::from(collider.translation),
                rotation: Quat::from_array(collider.rotation).normalize(),
                scale: Vec3::ONE,
            };
            EntityDesc {
                name: Some(name.to_owned()),
                transform: TransformDesc::from_transform(&placement),
                collider: Some(ColliderDesc {
                    shape: collider.shape,
                    ..Default::default()
                }),
                ..Default::default()
            }
        })
        .collect()
}
