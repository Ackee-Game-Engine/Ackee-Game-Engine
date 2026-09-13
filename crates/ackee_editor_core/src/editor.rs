//! The editor state: the open scene document, the live world showing it, the selection,
//! and play-in-editor.
//!
//! The document ([`SceneFile`]) is the source of truth. Every change goes through an
//! [`Edit`], is recorded for undo, and is mirrored into the world entity by entity, so the
//! scene view and inspector always show exactly what will be saved. Play mode spawns a
//! fresh copy of the document and runs gameplay on it; stopping throws that copy away and
//! respawns the document, so nothing done while playing leaks into the scene.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::core::Time;
use ackee_engine::core::math::{Quat, Vec3};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::game::{
    GameAssets, GamePlugin, SceneEnvironment, apply_environment, attach_entity_tree, clear_scene,
    despawn_entity, game_schedule, reload_changed_render_assets,
};
use ackee_engine::platform::Input;
use ackee_engine::reflect::{PropertyType, PropertyValue};
use ackee_engine::render::{Camera, DirectionalLight};
use ackee_engine::scene::format::{
    CameraDesc, ComponentDesc, EntityDesc, EnvironmentDesc, LightDesc, MaterialDesc, MeshDesc,
    PropertyLiteral, SceneFile, TransformDesc,
};
use ackee_engine::scene::{Globals, Name, SceneEntity, Transform};
use ackee_engine::script_host::ScriptHost;
use ackee_project::Project;

use crate::camera::EditorCamera;
use crate::history::{Edit, History};
use crate::picking::{Aabb, MeshBounds, Ray};
use crate::prefab;

/// How to open the editor.
#[derive(Debug, Clone, Default)]
pub struct EditorOptions {
    /// An Ackee project directory (with `ackee.toml`).
    pub project: Option<PathBuf>,
    /// The scene to open; defaults to the project's startup scene, else a new scene.
    pub scene: Option<PathBuf>,
    /// Gameplay modules (C++ or Rust) whose components the scene uses.
    pub modules: Vec<PathBuf>,
    /// Input map for play mode; defaults to the project's.
    pub input_map: Option<PathBuf>,
    /// Play sounds on the audio device in play mode.
    pub audio: bool,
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

#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyRow {
    pub entity: Entity,
    /// Position in the document (edit mode only).
    pub index: Option<usize>,
    pub label: String,
    pub prefab: Option<String>,
    pub kind: EntityKind,
}

/// A reflected property of a gameplay component, as shown in the inspector.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyRow {
    pub name: String,
    pub ty: PropertyType,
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
    Camera,
    Sprite,
    Camera2d,
    Particles,
}

impl Preset {
    pub const ALL: [Self; 11] = [
        Self::Empty,
        Self::Cube,
        Self::Sphere,
        Self::Plane,
        Self::Capsule,
        Self::PhysicsCube,
        Self::DirectionalLight,
        Self::Camera,
        Self::Sprite,
        Self::Camera2d,
        Self::Particles,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Cube => "Cube",
            Self::Sphere => "Sphere",
            Self::Plane => "Plane",
            Self::Capsule => "Capsule",
            Self::PhysicsCube => "Physics Cube",
            Self::DirectionalLight => "Directional Light",
            Self::Camera => "Camera",
            Self::Sprite => "Sprite",
            Self::Camera2d => "2D Camera",
            Self::Particles => "Particle Emitter",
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
        }
    }
}

/// The editor's state. The UI reads it and calls its methods; it has no UI of its own.
pub struct Editor {
    world: World,
    project: Option<Project>,
    document: SceneFile,
    path: Option<PathBuf>,
    asset_root: PathBuf,
    history: History,
    saved_state: u64,
    /// Edit mode: the world entity of each document entity, and its resolved description.
    entities: Vec<Entity>,
    resolved: Vec<EntityDesc>,
    /// Play mode: the entities spawned for the document when play started.
    play_entities: Vec<Entity>,
    selection: Option<Entity>,
    state: PlayState,
    bounds: MeshBounds,
    audio: bool,
    input_map: Option<PathBuf>,
    /// Play mode: the gameplay systems (rebuilt when play starts).
    play_schedule: ackee_engine::Schedule,
    pub camera: EditorCamera,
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
        if world.resource::<Time>().is_none() {
            world.insert_resource(Time::default());
        }
        if world.resource::<Input>().is_none() {
            world.insert_resource(Input::default());
        }
        if world.resource::<ScriptHost>().is_none() {
            world.insert_resource(ScriptHost::new());
        }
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

        let mut editor = Self {
            world,
            project,
            document: SceneFile::default(),
            path: None,
            asset_root: fallback_root,
            history: History::default(),
            saved_state: 0,
            entities: Vec::new(),
            resolved: Vec::new(),
            play_entities: Vec::new(),
            selection: None,
            state: PlayState::Editing,
            bounds: MeshBounds::default(),
            audio: options.audio,
            input_map,
            play_schedule: ackee_engine::Schedule::new(),
            camera: EditorCamera::default(),
        };
        match scene_path {
            Some(path) => editor.open_scene(&path)?,
            None => editor.new_scene(),
        }
        Ok(editor)
    }

    // ----- Accessors ---------------------------------------------------------------------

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

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn project_mut(&mut self) -> Option<&mut Project> {
        self.project.as_mut()
    }

    /// Writes the project's `[game]` and `[window]` settings to `ackee.toml`.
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

    pub fn selection(&self) -> Option<Entity> {
        self.selection.filter(|&e| self.world.is_alive(e))
    }

    pub fn select(&mut self, entity: Option<Entity>) {
        self.selection = entity;
    }

    /// The document index of an entity (edit mode).
    pub fn index_of(&self, entity: Entity) -> Option<usize> {
        match self.state {
            PlayState::Editing => self.entities.iter().position(|&e| e == entity),
            _ => None,
        }
    }

    /// The edit-mode entity of a document index.
    pub fn entity_at(&self, index: usize) -> Option<Entity> {
        match self.state {
            PlayState::Editing => self.entities.get(index).copied(),
            _ => None,
        }
    }

    /// The prefab-resolved description of an entity: in edit mode what the document says,
    /// in play mode what the entity was spawned from.
    pub fn description(&self, entity: Entity) -> Option<EntityDesc> {
        match self.index_of(entity) {
            Some(index) => Some(self.resolved[index].clone()),
            None => self
                .world
                .get::<SceneEntity>(entity)
                .map(|s| s.source.clone()),
        }
    }

    /// The document's (unresolved) description of an entity, with prefab overrides only.
    pub fn instance(&self, entity: Entity) -> Option<&EntityDesc> {
        self.index_of(entity).map(|i| &self.document.entities[i])
    }

    /// The resolved prefab of an entity that is a prefab instance (edit mode): what it
    /// inherits and cannot remove.
    pub fn prefab_template(&self, entity: Entity) -> Option<EntityDesc> {
        let instance = self.instance(entity)?;
        prefab::template(instance, &self.asset_root).ok().flatten()
    }

    pub fn transform(&self, entity: Entity) -> Option<Transform> {
        self.world.get::<Transform>(entity).copied()
    }

    // ----- Scene files -------------------------------------------------------------------

    /// Starts a new, unsaved scene with a light, a camera and a floor.
    pub fn new_scene(&mut self) {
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
        self.after_document_replaced();
    }

    pub fn open_scene(&mut self, path: &Path) -> Result<(), String> {
        let path =
            ackee_project::normalize(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let scene = SceneFile::load(&path).map_err(|e| e.to_string())?;
        self.stop();
        self.document = scene;
        self.asset_root = path.parent().map(Path::to_path_buf).unwrap_or_default();
        self.path = Some(path);
        self.after_document_replaced();
        ackee_engine::core::log::info!(scene = %self.scene_title(), "opened scene");
        Ok(())
    }

    fn after_document_replaced(&mut self) {
        self.history.clear();
        self.saved_state = self.history.state_id();
        self.selection = None;
        self.bounds.clear();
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
        }
        .insert_resources(&mut self.world);
    }

    /// Saves to the current path. Fails for a scene that has never been saved.
    pub fn save(&mut self) -> Result<PathBuf, String> {
        let path = self
            .path
            .clone()
            .ok_or("this scene has no file yet; use Save As")?;
        self.document.save(&path).map_err(|e| e.to_string())?;
        self.saved_state = self.history.state_id();
        ackee_engine::core::log::info!(path = %path.display(), "saved scene");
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
        self.document.save(&path).map_err(|e| e.to_string())?;
        self.path = Some(path.clone());
        self.saved_state = self.history.state_id();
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

    fn spawn(&mut self, resolved: &EntityDesc) -> Entity {
        let entity = self.world.spawn();
        attach_entity_tree(&mut self.world, entity, resolved, &self.asset_root);
        entity
    }

    /// Despawns whatever is in the world and spawns the document.
    fn spawn_document(&mut self) -> (Vec<Entity>, Vec<EntityDesc>) {
        clear_scene(&mut self.world);
        apply_environment(&mut self.world, self.document.environment);
        if let Some(globals) = self.world.resource_mut::<Globals>() {
            globals.0.clone_from(&self.document.globals);
        }
        let descriptions = self.document.entities.clone();
        descriptions
            .iter()
            .map(|desc| {
                let resolved = self.resolve(desc);
                (self.spawn(&resolved), resolved)
            })
            .unzip()
    }

    /// Respawns the edit-mode world from the document, keeping the selection.
    fn rebuild(&mut self) {
        let selected = self
            .selection
            .and_then(|e| self.entities.iter().position(|&x| x == e));
        (self.entities, self.resolved) = self.spawn_document();
        self.selection = selected.and_then(|i| self.entities.get(i).copied());
    }

    fn apply_to_world(&mut self, edit: &Edit) {
        match edit {
            Edit::Entity { index, .. } => self.sync_entity(*index),
            Edit::Insert { index, entity } => {
                let resolved = self.resolve(entity);
                let spawned = self.spawn(&resolved);
                self.entities.insert(*index, spawned);
                self.resolved.insert(*index, resolved);
            }
            Edit::Remove { index, .. } => {
                let entity = self.entities.remove(*index);
                self.resolved.remove(*index);
                despawn_entity(&mut self.world, entity);
                if self.selection == Some(entity) {
                    self.selection = None;
                }
            }
            Edit::Move { from, to } => {
                let entity = self.entities.remove(*from);
                let resolved = self.resolved.remove(*from);
                self.entities.insert(*to, entity);
                self.resolved.insert(*to, resolved);
            }
            Edit::Environment { after, .. } => apply_environment(&mut self.world, *after),
            Edit::Globals { after, .. } => {
                if let Some(globals) = self.world.resource_mut::<Globals>() {
                    globals.0.clone_from(after);
                }
            }
        }
    }

    /// Updates one entity in the world after its description changed: transforms and script
    /// properties in place, anything else by respawning it.
    fn sync_entity(&mut self, index: usize) {
        let desc = self.document.entities[index].clone();
        let new = self.resolve(&desc);
        let old = &self.resolved[index];
        let entity = self.entities[index];

        let mut transform_only = old.clone();
        transform_only.transform = new.transform;
        if transform_only == new {
            let _ = self.world.insert(entity, new.transform.to_transform());
            if let Some(scene_entity) = self.world.get_mut::<SceneEntity>(entity) {
                scene_entity.source.transform = new.transform;
            }
            self.resolved[index] = new;
            return;
        }

        if let Some(changes) = property_changes(old, &new)
            && self.set_live_properties(entity, &changes)
        {
            if let Some(scene_entity) = self.world.get_mut::<SceneEntity>(entity) {
                scene_entity.source.components.clone_from(&new.components);
            }
            self.resolved[index] = new;
            return;
        }

        despawn_entity(&mut self.world, entity);
        let spawned = self.spawn(&new);
        self.entities[index] = spawned;
        if self.selection == Some(entity) {
            self.selection = Some(spawned);
        }
        self.resolved[index] = new;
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
                literal.to_value(ty).is_some_and(|value| {
                    host.set_property(world, entity, &qualified, property, value)
                        .is_ok()
                })
            })
        })
    }

    // ----- Editing -----------------------------------------------------------------------

    fn require_editing(&self) -> Result<(), String> {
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
        if edit.is_noop() {
            return Ok(());
        }
        edit.apply(&mut self.document)?;
        self.apply_to_world(&edit);
        self.history.push(edit, label, merge_key);
        Ok(())
    }

    /// Ends the current interaction (such as a drag): later edits start a new undo step.
    pub fn end_interaction(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) -> Result<(), String> {
        self.require_editing()?;
        if let Some(edit) = self.history.undo() {
            edit.apply(&mut self.document)?;
            self.apply_to_world(&edit);
        }
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), String> {
        self.require_editing()?;
        if let Some(edit) = self.history.redo() {
            edit.apply(&mut self.document)?;
            self.apply_to_world(&edit);
        }
        Ok(())
    }

    /// Changes an entity through its resolved description. For prefab instances the change
    /// is stored as overrides on the instance.
    pub fn modify(
        &mut self,
        entity: Entity,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut EntityDesc),
    ) -> Result<(), String> {
        self.require_editing()?;
        let index = self
            .index_of(entity)
            .ok_or("the entity is not part of the scene")?;
        let mut edited = self.resolved[index].clone();
        change(&mut edited);
        if edited == self.resolved[index] {
            return Ok(());
        }
        let before = self.document.entities[index].clone();
        let after = match &before.prefab {
            Some(path) => {
                let template = prefab::template(&before, &self.asset_root)
                    .map_err(|e| e.to_string())?
                    .expect("instance has a prefab");
                prefab::instance_overrides(&template, path, &edited)
            }
            None => edited,
        };
        self.perform(
            Edit::Entity {
                index,
                before,
                after,
            },
            label,
            merge_key,
        )
    }

    /// Moves an entity. In play mode this changes only the running game.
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

    pub fn create(&mut self, desc: EntityDesc, label: &str) -> Result<Entity, String> {
        let index = self.document.entities.len();
        let desc = EntityDesc {
            name: desc.name.as_deref().map(|n| self.unique_name(n)),
            ..desc
        };
        self.perform(
            Edit::Insert {
                index,
                entity: desc,
            },
            label,
            None,
        )?;
        let entity = self.entities[index];
        self.selection = Some(entity);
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
            crate::assets::AssetKind::Model => EntityDesc {
                name: Some(stem),
                mesh: Some(MeshDesc::Gltf(relative)),
                transform,
                ..Default::default()
            },
            kind => {
                return Err(format!(
                    "a {} can't be placed in the scene",
                    kind.label().to_lowercase()
                ));
            }
        };
        self.create(desc, "Place asset")
    }

    pub fn duplicate(&mut self, entity: Entity) -> Result<Entity, String> {
        self.require_editing()?;
        let index = self
            .index_of(entity)
            .ok_or("the entity is not part of the scene")?;
        let mut copy = self.document.entities[index].clone();
        let base = self.resolved[index]
            .name
            .clone()
            .unwrap_or_else(|| "Entity".into());
        copy.name = Some(self.unique_name(&base));
        self.perform(
            Edit::Insert {
                index: index + 1,
                entity: copy,
            },
            "Duplicate",
            None,
        )?;
        let copy = self.entities[index + 1];
        self.selection = Some(copy);
        Ok(copy)
    }

    pub fn delete(&mut self, entity: Entity) -> Result<(), String> {
        self.require_editing()?;
        let index = self
            .index_of(entity)
            .ok_or("the entity is not part of the scene")?;
        let desc = self.document.entities[index].clone();
        self.perform(
            Edit::Remove {
                index,
                entity: desc,
            },
            "Delete",
            None,
        )
    }

    pub fn rename(&mut self, entity: Entity, name: &str) -> Result<(), String> {
        let name = name.trim().to_owned();
        self.modify(entity, "Rename", None, |desc| {
            desc.name = (!name.is_empty()).then_some(name);
        })
    }

    /// Moves an entity within the document's list (the hierarchy order).
    pub fn reorder(&mut self, from: usize, to: usize) -> Result<(), String> {
        let count = self.document.entities.len();
        if from >= count || to >= count {
            return Err("index out of range".into());
        }
        self.perform(Edit::Move { from, to }, "Reorder", None)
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
        let before = self.document.environment;
        self.perform(
            Edit::Environment {
                before,
                after: environment,
            },
            "Environment",
            merge_key,
        )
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
        let taken = |name: &str| {
            self.resolved
                .iter()
                .chain(self.document.entities.iter())
                .any(|d| d.name.as_deref() == Some(name))
        };
        if !taken(base) {
            return base.to_owned();
        }
        let stem = match base.rsplit_once(" (") {
            Some((stem, rest)) if rest.trim_end_matches(')').parse::<u32>().is_ok() => stem,
            _ => base,
        };
        (2..)
            .map(|n| format!("{stem} ({n})"))
            .find(|name| !taken(name))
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
            let types = host.property_types(qualified);
            host.properties(&self.world, entity, qualified)
                .into_iter()
                .filter_map(|(name, value)| {
                    let ty = types.iter().find(|(n, _)| *n == name)?.1;
                    Some(PropertyRow {
                        overridden: overrides.contains_key(&name),
                        name,
                        ty,
                        value,
                    })
                })
                .collect()
        };

        match self.index_of(entity) {
            Some(index) => {
                let template = self.document.entities[index].prefab.as_ref().and_then(|_| {
                    prefab::template(&self.document.entities[index], &self.asset_root)
                        .ok()
                        .flatten()
                });
                self.resolved[index]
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
            None => host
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
        let literal = PropertyLiteral::from_value(&value);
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

    /// Removes a property's scene value so the component's default applies.
    pub fn reset_property(
        &mut self,
        entity: Entity,
        component: &str,
        property: &str,
    ) -> Result<(), String> {
        let index = self
            .index_of(entity)
            .ok_or("the entity is not part of the scene")?;
        let before = self.document.entities[index].clone();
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
                index,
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

    pub fn hierarchy(&self) -> Vec<HierarchyRow> {
        match self.state {
            PlayState::Editing => self
                .entities
                .iter()
                .enumerate()
                .map(|(index, &entity)| {
                    let instance = &self.document.entities[index];
                    row(
                        entity,
                        Some(index),
                        &self.resolved[index],
                        instance.prefab.clone(),
                    )
                })
                .collect(),
            _ => {
                let mut rows: Vec<HierarchyRow> = self
                    .world
                    .query_ref::<(Entity, &SceneEntity)>()
                    .map(|(entity, scene)| {
                        let mut row = row(entity, None, &scene.source, None);
                        if let Some(name) = self.world.get::<Name>(entity) {
                            row.label.clone_from(&name.0);
                        }
                        row
                    })
                    .collect();
                // Scene order first, then entities spawned while playing.
                rows.sort_by_key(|r| {
                    let position = self.play_entities.iter().position(|&e| e == r.entity);
                    (position.unwrap_or(usize::MAX), r.entity.index())
                });
                rows
            }
        }
    }

    /// Clickable boxes of an entity, in world space (via each box's matrix).
    pub fn shapes(&mut self, entity: Entity) -> Vec<(Aabb, ackee_engine::core::math::Mat4)> {
        let (Some(desc), Some(transform)) = (self.description(entity), self.transform(entity))
        else {
            return Vec::new();
        };
        self.bounds.shapes(&desc, &transform, &self.asset_root)
    }

    /// The closest entity under a ray from the scene view.
    pub fn pick(&mut self, ray: &Ray) -> Option<Entity> {
        let candidates: Vec<Entity> = self.hierarchy().iter().map(|r| r.entity).collect();
        let shapes: Vec<_> = candidates
            .into_iter()
            .map(|e| (e, self.shapes(e)))
            .collect();
        crate::picking::pick(ray, shapes).map(|(entity, _)| entity)
    }

    /// Points the scene camera at the selection.
    pub fn frame_selection(&mut self) {
        if let Some(entity) = self.selection() {
            let shapes = self.shapes(entity);
            if let Some((center, radius)) = crate::picking::bounding_sphere(&shapes) {
                self.camera.frame(center, radius);
            }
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

    /// The first active game camera, for the game view.
    pub fn game_camera(&self) -> Option<(Transform, Camera)> {
        self.world
            .query_ref::<(&Transform, &Camera)>()
            .find(|(_, camera)| camera.active)
            .map(|(t, c)| (*t, *c))
    }

    /// Whether the scene has an active 3D or 2D camera to show in the game view.
    pub fn has_game_camera(&self) -> bool {
        self.game_camera().is_some()
            || self
                .world
                .query_ref::<&ackee_engine::render::Camera2d>()
                .any(|camera| camera.active)
    }

    /// Entities with cameras or lights, for drawing their markers in the scene view.
    pub fn markers(&self) -> Vec<(Entity, Transform, EntityKind)> {
        let mut markers: Vec<_> = self
            .world
            .query_ref::<(Entity, &Transform, &Camera)>()
            .map(|(e, t, _)| (e, *t, EntityKind::Camera))
            .collect();
        markers.extend(
            self.world
                .query_ref::<(Entity, &Transform, &DirectionalLight)>()
                .map(|(e, t, _)| (e, *t, EntityKind::Light)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &Transform, &ackee_engine::render::Camera2d)>()
                .map(|(e, t, _)| (e, *t, EntityKind::Camera)),
        );
        markers.extend(
            self.world
                .query_ref::<(Entity, &Transform, &ackee_engine::render::ParticleEmitter)>()
                .map(|(e, t, _)| (e, *t, EntityKind::Particles)),
        );
        markers
    }

    // ----- Play mode ---------------------------------------------------------------------

    /// Starts playing a copy of the scene, or resumes from pause.
    pub fn play(&mut self) {
        match self.state {
            PlayState::Paused => self.state = PlayState::Playing,
            PlayState::Playing => {}
            PlayState::Editing => {
                self.history.seal();
                let selected = self
                    .selection
                    .and_then(|e| self.entities.iter().position(|&x| x == e));
                self.world.insert_resource(Time::default());
                self.world
                    .insert_resource(ackee_engine::core::FixedTime::default());
                self.world.insert_resource(Input::default());
                self.world
                    .remove_resource::<ackee_engine::physics::Physics>();
                self.play_schedule = game_schedule(true);
                self.install_game_resources();
                let (entities, _) = self.spawn_document();
                self.play_entities = entities;
                self.entities.clear();
                self.resolved.clear();
                self.selection = selected.and_then(|i| self.play_entities.get(i).copied());
                self.state = PlayState::Playing;
                ackee_engine::core::log::info!("play");
            }
        }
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
        let selected = self
            .selection
            .and_then(|e| self.play_entities.iter().position(|&x| x == e));
        self.play_entities.clear();
        self.state = PlayState::Editing;
        self.world.insert_resource(Input::default());
        self.entities.clear();
        self.rebuild();
        self.selection = selected.and_then(|i| self.entities.get(i).copied());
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
        self.play_schedule.run(&mut self.world);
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
                let reports = self
                    .world
                    .resource_scope::<ScriptHost, _>(|world, host| host.poll_hot_reload(world));
                let mut types_changed = false;
                for report in reports {
                    match report {
                        Ok(report) => {
                            ackee_engine::core::log::info!(module = %report.module, "reloaded gameplay module");
                            types_changed |=
                                !report.types_added.is_empty() || !report.types_removed.is_empty();
                        }
                        Err(error) => {
                            ackee_engine::core::log::error!(%error, "module reload failed")
                        }
                    }
                }
                if types_changed {
                    self.rebuild();
                }
                reload_changed_render_assets(&mut self.world);
                ackee_engine::scene::hierarchy::propagate_transforms(&mut self.world);
            }
        }
    }

    /// Call after rendering each frame: clears per-frame input.
    pub fn end_frame(&mut self) {
        if let Some(input) = self.world.resource_mut::<Input>() {
            input.end_frame();
        }
        ackee_engine::game::end_ui_frame(&mut self.world);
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
            .map_or(self.document.environment, |e| e.0)
    }
}

fn row(
    entity: Entity,
    index: Option<usize>,
    desc: &EntityDesc,
    prefab: Option<String>,
) -> HierarchyRow {
    let kind = if desc.camera.is_some() || desc.camera_2d.is_some() {
        EntityKind::Camera
    } else if desc.directional_light.is_some() {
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
            .unwrap_or_else(|| format!("Entity {}", index.map_or(entity.index(), |i| i as u32)))
    });
    HierarchyRow {
        entity,
        index,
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
