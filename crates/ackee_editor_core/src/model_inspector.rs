//! What a model is, and a preview of it playing.
//!
//! Two halves. [`ModelInspection`] is everything a model or a character file says about
//! itself: the same [`ImportReport`] `ackee import` prints, the skeleton tree, the clips with
//! their durations and whether they key morph targets, the morph target names, the primitives
//! with their materials and variants, the levels of detail, and the sockets — the joints no
//! vertex is bound to, which is what a socket joint is, and the ones the character names.
//!
//! [`ModelPreview`] is that model *moving*: a clip, a time, morph overrides, a variant and a
//! level of detail, applied to one entity in the editor's live world. That entity is either a
//! scene entity (the selection) or a preview entity the inspector spawned for a model that is
//! not in the scene. **Either way the document is not touched.** The editor's edit-mode world
//! is a spawned copy of the document, so writing an animator's time or a morph weight into it
//! changes what is drawn and nothing that would be saved — the same division play mode works
//! on. A preview entity is not in the document at all, so it is not in the hierarchy, cannot
//! be picked and disappears when the preview is closed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::JointPose;
use ackee_engine::asset::{ModelData, face};
use ackee_engine::ecs::Entity;
use ackee_engine::import_report::ImportReport;
use ackee_engine::render::MorphWeights;
use ackee_engine::scene::character::{CHARACTER_SUFFIX, CharacterAsset, LODS_SUFFIX, LodsSidecar};
use ackee_engine::scene::format::{EntityDesc, MeshDesc};

use crate::Editor;
use crate::ragdoll::SkeletonJointView;

/// One clip of a model, as the inspector lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipView {
    pub name: String,
    pub duration: f32,
    /// How many joints the clip moves.
    pub channels: usize,
    /// How many morph targets it keys: a face performance rather than a body one.
    pub morph_channels: usize,
}

/// One primitive of a model, with the materials it wears under each variant.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveView {
    /// The glTF mesh's name: what an outfit, a LOD group or a cloth side-car calls it.
    pub name: Option<String>,
    pub vertices: usize,
    pub triangles: usize,
    pub material: Option<String>,
    /// Variant name to the material it puts on this primitive.
    pub variant_materials: BTreeMap<String, String>,
    pub max_influences: usize,
    pub morph_targets: usize,
    /// Whether the mesh carries `_CLOTH` paint, and how many of its vertices are free.
    pub cloth_vertices: usize,
}

/// One level of detail, from the side-car or the character file.
#[derive(Debug, Clone, PartialEq)]
pub struct LodView {
    pub level: u32,
    pub model: String,
    /// The level is used while the character covers less than this fraction of the screen.
    pub screen_height: f32,
}

/// Where something can be attached to the skeleton.
#[derive(Debug, Clone, PartialEq)]
pub struct SocketView {
    /// The character's name for it, or the joint's own name for a weightless joint.
    pub name: String,
    pub joint: String,
    /// Whether the character file names it, as opposed to it being a joint nothing is
    /// skinned to (which is what the importer keeps such joints for).
    pub named: bool,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
}

/// One groom a character wears, with what its file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct GroomView {
    pub file: String,
    pub joint: String,
    pub strands: usize,
    pub points: usize,
    /// Why the file could not be read, when it could not.
    pub error: Option<String>,
}

/// One cloth region a character simulates.
#[derive(Debug, Clone, PartialEq)]
pub struct ClothView {
    pub file: String,
    /// The glTF mesh the region is painted on.
    pub mesh: String,
    /// Whether the model has that mesh at all.
    pub found: bool,
    /// How many of its vertices carry `_CLOTH` paint above zero. Zero with `painted` false
    /// means the whole mesh simulates, which is what an unpainted region means.
    pub painted_vertices: usize,
    pub painted: bool,
}

/// Everything the Model view shows about one model.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelInspection {
    /// The model, relative to the asset root.
    pub model: String,
    /// The `*.character.ron` this was reached through, when it was.
    pub character: Option<String>,
    pub report: ImportReport,
    pub joints: Vec<SkeletonJointView>,
    pub clips: Vec<ClipView>,
    pub morphs: Vec<String>,
    /// The fifty-two ARKit shapes the model has not got, when it has any of them.
    pub missing_arkit: Vec<String>,
    pub primitives: Vec<PrimitiveView>,
    pub variants: Vec<String>,
    pub lods: Vec<LodView>,
    pub sockets: Vec<SocketView>,
    pub grooms: Vec<GroomView>,
    pub cloth: Vec<ClothView>,
}

/// The skeleton of a model as a tree, parents first, with no ragdoll bones on it.
///
/// [`Editor::skeleton_view`] is the same view for an entity, which knows its ragdoll; this is
/// for a model that is only a file.
pub fn skeleton_tree(model: &ModelData) -> Vec<SkeletonJointView> {
    let Some(skeleton) = &model.skeleton else {
        return Vec::new();
    };
    let depth = |mut joint: usize| {
        let mut depth = 0;
        while let Some(parent) = skeleton.joints[joint].parent {
            depth += 1;
            joint = parent;
            if depth > skeleton.joints.len() {
                break;
            }
        }
        depth
    };
    skeleton
        .depth_order()
        .into_iter()
        .map(|index| SkeletonJointView {
            index,
            name: skeleton.joints[index].name.clone(),
            depth: depth(index),
            bone: None,
        })
        .collect()
}

/// Which joints of a model no vertex is skinned to: the nodes the importer keeps for things
/// to hang on.
pub fn weightless_joints(model: &ModelData) -> Vec<usize> {
    let Some(skeleton) = &model.skeleton else {
        return Vec::new();
    };
    let mut used = vec![false; skeleton.joints.len()];
    for primitive in &model.primitives {
        let mesh = &primitive.mesh;
        for (vertex, joints) in mesh.joints.iter().enumerate() {
            let weights = mesh.weights.get(vertex);
            for (slot, &joint) in joints.iter().enumerate() {
                let weight = weights.map_or(0.0, |w| w[slot]);
                if weight > 0.0
                    && let Some(flag) = used.get_mut(joint as usize)
                {
                    *flag = true;
                }
            }
        }
        let later = mesh.joints1.iter().zip(std::iter::repeat(&mesh.weights1));
        let later = later.enumerate().chain(
            mesh.joints2
                .iter()
                .zip(std::iter::repeat(&mesh.weights2))
                .enumerate(),
        );
        for (vertex, (joints, weights)) in later {
            let weights = weights.get(vertex);
            for (slot, &joint) in joints.iter().enumerate() {
                let weight = weights.map_or(0.0, |w| w[slot]);
                if weight > 0.0
                    && let Some(flag) = used.get_mut(joint as usize)
                {
                    *flag = true;
                }
            }
        }
    }
    (0..skeleton.joints.len()).filter(|&j| !used[j]).collect()
}

/// Inspects a model that is already loaded. `character` is the character file it was reached
/// through, parsed, when it was one.
pub fn inspect(
    asset_root: &Path,
    model_path: &str,
    model: &ModelData,
    character: Option<(&str, &CharacterAsset)>,
) -> ModelInspection {
    let full = asset_root.join(model_path);
    let mut report = ImportReport::of_model(&full, Some(asset_root), model);
    report.file = model_path.to_owned();
    report.character = character.map(|(path, _)| path.to_owned());

    let material_name = |index: Option<usize>| {
        let index = index?;
        Some(
            match model.materials.get(index).and_then(|m| m.name.clone()) {
                Some(name) if !name.is_empty() => name,
                _ => format!("material {index}"),
            },
        )
    };

    let clips = model
        .animations
        .iter()
        .map(|clip| ClipView {
            name: clip.name.clone(),
            duration: clip.duration,
            channels: clip.channels.len(),
            morph_channels: clip.morph_channels.len(),
        })
        .collect();

    let primitives = model
        .primitives
        .iter()
        .map(|primitive| {
            let mesh = &primitive.mesh;
            PrimitiveView {
                name: primitive.name.clone(),
                vertices: mesh.vertex_count(),
                triangles: mesh.indices.len() / 3,
                material: material_name(primitive.material),
                variant_materials: primitive
                    .variant_materials
                    .iter()
                    .filter_map(|&(variant, material)| {
                        Some((
                            model.variants.get(variant)?.clone(),
                            material_name(Some(material))?,
                        ))
                    })
                    .collect(),
                max_influences: mesh.max_influences(),
                morph_targets: mesh.morph_targets.len(),
                cloth_vertices: mesh.cloth.iter().filter(|&&w| w > 0.0).count(),
            }
        })
        .collect();

    let mut lods = Vec::new();
    if let Some((_, asset)) = character {
        for (step, lod) in asset.lods.iter().enumerate() {
            lods.push(LodView {
                level: step as u32 + 1,
                model: lod.model.clone(),
                screen_height: lod.screen_height,
            });
        }
    }
    if lods.is_empty() {
        let side_car = replace_suffix(model_path, LODS_SUFFIX);
        if let Ok(sidecar) = LodsSidecar::load(&asset_root.join(&side_car)) {
            for level in &sidecar.levels {
                lods.push(LodView {
                    level: level.level,
                    model: level.meshes.join(", "),
                    screen_height: level.screen_height,
                });
            }
        }
    }

    let mut sockets = Vec::new();
    if let Some((_, asset)) = character {
        for socket in &asset.sockets {
            sockets.push(SocketView {
                name: socket.name.clone(),
                joint: socket.joint.clone(),
                named: true,
                translation: socket.translation,
                rotation: socket.rotation,
            });
        }
    }
    if let Some(skeleton) = &model.skeleton {
        for joint in weightless_joints(model) {
            let name = skeleton.joints[joint].name.clone();
            if sockets.iter().any(|s| s.joint == name) {
                continue;
            }
            sockets.push(SocketView {
                name: name.clone(),
                joint: name,
                named: false,
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            });
        }
    }

    let grooms = character
        .into_iter()
        .flat_map(|(_, asset)| asset.hair.iter())
        .map(|hair| groom_view(asset_root, hair))
        .collect();
    let cloth = character
        .into_iter()
        .flat_map(|(_, asset)| asset.cloth.iter())
        .flat_map(|file| cloth_views(asset_root, file, model))
        .collect();

    ModelInspection {
        model: model_path.to_owned(),
        character: character.map(|(path, _)| path.to_owned()),
        joints: skeleton_tree(model),
        clips,
        morphs: model.morph_names.clone(),
        missing_arkit: report.morphs.missing_arkit.clone(),
        primitives,
        variants: model.variants.clone(),
        lods,
        sockets,
        grooms,
        cloth,
        report,
    }
}

fn groom_view(
    asset_root: &Path,
    hair: &ackee_engine::scene::character::CharacterHair,
) -> GroomView {
    let path = asset_root.join(&hair.groom);
    let (strands, points, error) = match std::fs::read(&path) {
        Err(error) => (0, 0, Some(format!("cannot read `{}`: {error}", hair.groom))),
        Ok(bytes) => match ackee_character::ackhair::decode(&bytes, hair.groom.clone()) {
            Ok(groom) => (groom.strand_count(), groom.positions.len(), None),
            Err(error) => (0, 0, Some(error.to_string())),
        },
    };
    GroomView {
        file: hair.groom.clone(),
        joint: hair.joint.clone(),
        strands,
        points,
        error,
    }
}

fn cloth_views(asset_root: &Path, file: &str, model: &ModelData) -> Vec<ClothView> {
    let Ok(sidecar) = ackee_engine::scene::character::ClothSidecar::load(&asset_root.join(file))
    else {
        return vec![ClothView {
            file: file.to_owned(),
            mesh: String::new(),
            found: false,
            painted_vertices: 0,
            painted: false,
        }];
    };
    sidecar
        .regions
        .iter()
        .map(|region| {
            let primitive = model
                .primitives
                .iter()
                .find(|p| p.name.as_deref() == Some(region.mesh.as_str()));
            let painted = primitive
                .map(|p| p.mesh.cloth.iter().filter(|&&w| w > 0.0).count())
                .unwrap_or_default();
            ClothView {
                file: file.to_owned(),
                mesh: region.mesh.clone(),
                found: primitive.is_some(),
                painted_vertices: painted,
                painted: painted > 0,
            }
        })
        .collect()
}

/// `models/guard.glb` with its extension swapped for a side-car's suffix.
fn replace_suffix(model: &str, suffix: &str) -> String {
    let stem = Path::new(model)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| model.to_owned());
    match Path::new(model).parent().map(Path::to_path_buf) {
        Some(parent) if !parent.as_os_str().is_empty() => parent
            .join(format!("{stem}{suffix}"))
            .to_string_lossy()
            .replace('\\', "/"),
        _ => format!("{stem}{suffix}"),
    }
}

/// What the preview is doing: what a panel draws and a tool reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreviewState {
    /// The model the preview entity draws, relative to the asset root.
    pub model: String,
    /// The character file, when the preview is of one.
    pub character: Option<String>,
    pub clip: Option<String>,
    pub time: f32,
    pub duration: f32,
    pub playing: bool,
    pub looping: bool,
    /// Morph overrides by target name, over whatever the clip does.
    pub morphs: BTreeMap<String, f32>,
    pub variant: Option<String>,
    /// Which level of detail is drawn; none is the full model.
    pub lod: Option<u32>,
    /// Whether the preview entity was spawned for this preview (rather than being a scene
    /// entity the preview is playing on).
    pub spawned: bool,
}

/// A model playing in the editor's live world.
#[derive(Debug)]
pub struct ModelPreview {
    pub entity: Entity,
    /// The preview entity was spawned by the inspector and is despawned with it. False for a
    /// scene entity, which the preview only borrows.
    pub spawned: bool,
    pub model: String,
    pub character: Option<String>,
    pub state: PreviewState,
}

impl Editor {
    /// The model a character file names, loaded, with the file parsed beside it.
    fn character_model(&mut self, relative: &str) -> Result<(CharacterAsset, String), String> {
        let asset = CharacterAsset::load(&self.asset_root().join(relative))
            .map_err(|error| error.to_string())?;
        asset.validate()?;
        let model = asset.model.clone();
        Ok((asset, model))
    }

    /// Inspects a model or a character by its path under the asset root. A
    /// `*.character.ron` is followed to its model and reported with it.
    pub fn inspect_model(&mut self, relative: &str) -> Result<ModelInspection, String> {
        let (character, model_path) = if relative.ends_with(CHARACTER_SUFFIX) {
            let (asset, model) = self.character_model(relative)?;
            (Some((relative.to_owned(), asset)), model)
        } else {
            (None, relative.to_owned())
        };
        let full = self.asset_root().join(&model_path);
        let model = ackee_engine::asset::load_gltf(&full).map_err(|e| e.to_string())?;
        let asset_root = self.asset_root().to_path_buf();
        Ok(inspect(
            &asset_root,
            &model_path,
            &model,
            character
                .as_ref()
                .map(|(path, asset)| (path.as_str(), asset)),
        ))
    }

    /// Inspects what an entity draws: its character where it is one, else its glTF mesh.
    pub fn inspect_entity(&mut self, entity: Entity) -> Result<ModelInspection, String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        let relative = match (&desc.character, &desc.mesh) {
            (Some(character), _) => character.asset.clone(),
            (None, Some(MeshDesc::Gltf(path))) => path.clone(),
            _ => return Err("the entity draws neither a character nor a glTF mesh".into()),
        };
        self.inspect_model(&relative)
    }

    /// What the preview is showing, if anything.
    pub fn preview_state(&self) -> Option<PreviewState> {
        self.preview.as_ref().map(|preview| preview.state.clone())
    }

    /// The entity the preview plays on.
    pub fn preview_entity(&self) -> Option<Entity> {
        self.preview
            .as_ref()
            .map(|preview| preview.entity)
            .filter(|&entity| self.world().is_alive(entity))
    }

    /// Opens a preview of a model or character file on an entity of its own, spawned into
    /// the live world beside the scene and left out of the document.
    pub fn open_preview(&mut self, relative: &str) -> Result<Entity, String> {
        self.close_preview();
        let (character, model) = if relative.ends_with(CHARACTER_SUFFIX) {
            let (_, model) = self.character_model(relative)?;
            (Some(relative.to_owned()), model)
        } else {
            (None, relative.to_owned())
        };
        let entity = self.spawn_preview(&preview_desc(character.as_deref(), &model))?;
        let state = self.read_preview_state(entity, &model, character.as_deref(), true);
        self.preview = Some(ModelPreview {
            entity,
            spawned: true,
            model,
            character,
            state,
        });
        Ok(entity)
    }

    /// Previews on an entity that is already in the scene: the live world's copy of it is
    /// posed, and the document is left alone.
    pub fn preview_on(&mut self, entity: Entity) -> Result<(), String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        let (character, model) = match (&desc.character, &desc.mesh) {
            (Some(character), _) => {
                let (_, model) = self.character_model(&character.asset)?;
                (Some(character.asset.clone()), model)
            }
            (None, Some(MeshDesc::Gltf(path))) => (None, path.clone()),
            _ => return Err("the entity draws neither a character nor a glTF mesh".into()),
        };
        self.close_preview();
        let state = self.read_preview_state(entity, &model, character.as_deref(), false);
        self.preview = Some(ModelPreview {
            entity,
            spawned: false,
            model,
            character,
            state,
        });
        Ok(())
    }

    /// Takes the preview down. A spawned preview entity is despawned; a scene entity is left
    /// where it is, and the next rebuild of the world puts its pose back.
    pub fn close_preview(&mut self) {
        if let Some(preview) = self.preview.take()
            && preview.spawned
            && self.world.is_alive(preview.entity)
        {
            ackee_engine::game::despawn_entity(&mut self.world, preview.entity);
        }
    }

    /// Plays a clip on the preview at a time, which is what the scrub bar does.
    ///
    /// The pose is the clip's own at that time: the animator is put at `seconds` and sampled
    /// without advancing, so scrubbing backwards and forwards lands on the same pose.
    pub fn scrub_preview(
        &mut self,
        clip: Option<&str>,
        seconds: Option<f32>,
        playing: Option<bool>,
    ) -> Result<PreviewState, String> {
        let preview = self.preview.as_ref().ok_or("no preview is open")?;
        let entity = preview.entity;
        let clip = clip
            .map(str::to_owned)
            .or_else(|| preview.state.clip.clone());
        let playing = playing.unwrap_or(preview.state.playing);
        let seconds = seconds.unwrap_or(preview.state.time);
        {
            let animator = self
                .world
                .get_mut::<Animator>(entity)
                .ok_or("the preview has no skeleton to pose")?;
            if let Some(clip) = &clip
                && animator.current() != Some(clip.as_str())
                && !animator.play(clip, 0.0, true)
            {
                return Err(format!("the model has no clip called `{clip}`"));
            }
            animator.playing = playing;
            animator.set_time(seconds.max(0.0));
            animator.update(0.0);
        }
        self.reapply_preview_morphs();
        self.refresh_preview_state();
        Ok(self.preview.as_ref().expect("still open").state.clone())
    }

    /// Advances a playing preview, which is what the panel does once a frame.
    pub fn advance_preview(&mut self, delta: f32) {
        let Some(preview) = &self.preview else {
            return;
        };
        if !preview.state.playing {
            return;
        }
        let entity = preview.entity;
        if let Some(animator) = self.world.get_mut::<Animator>(entity) {
            animator.update(delta);
        }
        self.reapply_preview_morphs();
        self.refresh_preview_state();
    }

    /// Holds a morph target at a weight over whatever the clip does. `None` releases it.
    pub fn set_preview_morph(&mut self, name: &str, weight: Option<f32>) -> Result<(), String> {
        let preview = self.preview.as_mut().ok_or("no preview is open")?;
        match weight {
            Some(weight) => {
                preview.state.morphs.insert(name.to_owned(), weight);
            }
            None => {
                preview.state.morphs.remove(name);
            }
        }
        let entity = preview.entity;
        let known = self
            .world
            .get::<ackee_engine::characters::MorphNames>(entity)
            .map(|names| names.index(name).is_some())
            .unwrap_or(false);
        if !known && weight.is_some() {
            self.preview
                .as_mut()
                .expect("open")
                .state
                .morphs
                .remove(name);
            return Err(format!("the model has no morph target called `{name}`"));
        }
        self.reapply_preview_morphs();
        Ok(())
    }

    /// Puts the preview in a `KHR_materials_variants` variant: the outfit.
    pub fn set_preview_variant(&mut self, variant: Option<&str>) -> Result<(), String> {
        let preview = self.preview.as_ref().ok_or("no preview is open")?;
        let entity = preview.entity;
        if let Some(name) = variant
            && !ackee_engine::game::set_character_variant(&mut self.world, entity, name)
        {
            return Err(format!(
                "the preview has no variant called `{name}` (a variant needs a character and \
                 a model with `KHR_materials_variants`)"
            ));
        }
        let preview = self.preview.as_mut().expect("open");
        preview.state.variant = variant.map(str::to_owned);
        Ok(())
    }

    /// Draws the preview at one of the character's levels of detail. `None` goes back to the
    /// full model. Only a preview of its own can change level: a scene entity's level is the
    /// renderer's business and belongs to the scene.
    pub fn set_preview_lod(&mut self, level: Option<u32>) -> Result<(), String> {
        let preview = self.preview.as_ref().ok_or("no preview is open")?;
        if !preview.spawned {
            return Err(
                "the level of detail can only be previewed on a model opened in the Model \
                 view, not on a scene entity"
                    .into(),
            );
        }
        let (character, model) = (preview.character.clone(), preview.model.clone());
        let state = preview.state.clone();
        let character_file = character
            .clone()
            .ok_or("levels of detail come from a character file, and this preview is of a model")?;
        let (asset, _) = self.character_model(&character_file)?;
        let drawn = match level {
            None => model.clone(),
            Some(level) => {
                let index = (level as usize)
                    .checked_sub(1)
                    .ok_or("levels of detail are numbered from 1")?;
                asset
                    .lods
                    .get(index)
                    .ok_or_else(|| {
                        format!(
                            "the character has {} level(s) of detail, so there is no level {level}",
                            asset.lods.len()
                        )
                    })?
                    .model
                    .clone()
            }
        };
        // The level is a different model, so the preview entity is spawned again on it. Its
        // clip, time and shapes come back afterwards.
        self.close_preview();
        let entity = self.spawn_preview(&preview_desc(None, &drawn))?;
        let mut new_state = self.read_preview_state(entity, &drawn, Some(&character_file), true);
        new_state.morphs = state.morphs.clone();
        new_state.variant = state.variant.clone();
        new_state.lod = level;
        self.preview = Some(ModelPreview {
            entity,
            spawned: true,
            model: drawn,
            character,
            state: new_state,
        });
        let _ = self.scrub_preview(state.clip.as_deref(), Some(state.time), Some(state.playing));
        Ok(())
    }

    /// The preview's pose, joint by joint, in the skeleton's order: what a test compares
    /// against [`ackee_engine::asset::animation::AnimationClip::sample`].
    pub fn preview_pose(&self) -> Vec<JointPose> {
        self.preview
            .as_ref()
            .and_then(|preview| self.world().get::<Animator>(preview.entity))
            .map(|animator| animator.final_pose())
            .unwrap_or_default()
    }

    /// The preview's morph weights, by target name.
    pub fn preview_morph_weights(&self) -> BTreeMap<String, f32> {
        let Some(entity) = self.preview.as_ref().map(|preview| preview.entity) else {
            return BTreeMap::new();
        };
        let (Some(names), Some(weights)) = (
            self.world()
                .get::<ackee_engine::characters::MorphNames>(entity),
            self.world().get::<MorphWeights>(entity),
        ) else {
            return BTreeMap::new();
        };
        names
            .0
            .iter()
            .zip(&weights.weights)
            .map(|(name, &weight)| (name.clone(), weight))
            .collect()
    }

    fn spawn_preview(&mut self, desc: &EntityDesc) -> Result<Entity, String> {
        let entity = self.world.spawn();
        let asset_root = self.asset_root().to_path_buf();
        ackee_engine::game::attach_entity_tree(&mut self.world, entity, desc, &asset_root);
        ackee_engine::game::finish_entity_refs(&mut self.world);
        Ok(entity)
    }

    /// Writes the held morph overrides into the preview's weights, over whatever the clip
    /// left there. Run after every pose, because sampling a clip with morph channels puts
    /// the clip's own weights back.
    fn reapply_preview_morphs(&mut self) {
        let Some(preview) = &self.preview else {
            return;
        };
        let entity = preview.entity;
        let overrides = preview.state.morphs.clone();
        let Some(names) = self
            .world
            .get::<ackee_engine::characters::MorphNames>(entity)
            .map(|names| names.0.clone())
        else {
            return;
        };
        if let Some(weights) = self.world.get_mut::<MorphWeights>(entity) {
            for (name, value) in &overrides {
                if let Some(index) = names.iter().position(|target| target == name)
                    && let Some(slot) = weights.weights.get_mut(index)
                {
                    *slot = *value;
                }
            }
        }
    }

    fn read_preview_state(
        &self,
        entity: Entity,
        model: &str,
        character: Option<&str>,
        spawned: bool,
    ) -> PreviewState {
        let animator = self.world().get::<Animator>(entity);
        PreviewState {
            model: model.to_owned(),
            character: character.map(str::to_owned),
            clip: animator.and_then(|a| a.current().map(str::to_owned)),
            time: animator.map_or(0.0, Animator::time),
            duration: animator
                .and_then(|a| {
                    let current = a.current()?;
                    a.clips()
                        .iter()
                        .find(|c| c.name == current)
                        .map(|c| c.duration)
                })
                .unwrap_or_default(),
            playing: animator.is_some_and(|a| a.playing),
            looping: animator.is_some_and(Animator::looping),
            morphs: BTreeMap::new(),
            variant: None,
            lod: None,
            spawned,
        }
    }

    fn refresh_preview_state(&mut self) {
        let Some(preview) = &self.preview else {
            return;
        };
        let entity = preview.entity;
        let read = self.world().get::<Animator>(entity).map(|animator| {
            let clip = animator.current().map(str::to_owned);
            let duration = clip
                .as_ref()
                .and_then(|name| animator.clips().iter().find(|c| &c.name == name))
                .map_or(0.0, |c| c.duration);
            (clip, animator.time(), animator.playing, duration)
        });
        if let (Some((clip, time, playing, duration)), Some(preview)) =
            (read, self.preview.as_mut())
        {
            preview.state.clip = clip;
            preview.state.time = time;
            preview.state.playing = playing;
            preview.state.duration = duration;
        }
    }
}

/// The entity a preview is: a character or a bare model, with an animator so it moves.
fn preview_desc(character: Option<&str>, model: &str) -> EntityDesc {
    EntityDesc {
        name: Some("Model preview".into()),
        mesh: character
            .is_none()
            .then(|| MeshDesc::Gltf(model.to_owned())),
        character: character.map(|asset| ackee_engine::scene::format::CharacterDesc {
            asset: asset.to_owned(),
            variant: None,
            foot_placement: false,
        }),
        animator: Some(ackee_engine::scene::format::AnimatorDesc {
            playing: false,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// One moment of a facial performance on the preview.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FacePreview {
    /// The `*.facecap.ron`, relative to the asset root.
    pub path: String,
    pub duration: f32,
    pub time: f32,
    /// The ARKit weights at that moment, by name.
    pub weights: BTreeMap<String, f32>,
    /// The ARKit shapes this character cannot make, as the face map resolves them.
    pub missing: Vec<String>,
}

impl Editor {
    /// Plays a `*.facecap.ron` on the preview at `seconds` and reports what it produced.
    ///
    /// The performance goes through the character's own face map — the `*.facemap.ron` it
    /// names, else the identity map that drives each shape by its ARKit name — so what comes
    /// back is what the character would really do, missing shapes and all.
    pub fn play_face_performance(
        &mut self,
        relative: &str,
        seconds: f32,
    ) -> Result<FacePreview, String> {
        use ackee_engine::anim::face::{FacePerformance, ResolvedFaceMap};
        use ackee_engine::asset::face::ARKIT_SHAPES;

        let entity = self
            .preview
            .as_ref()
            .map(|preview| preview.entity)
            .ok_or("no preview is open: open one in the Model view first")?;
        let path = self.asset_root().join(relative);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read `{relative}`: {error}"))?;
        let performance = FacePerformance::parse(&text, &path)?;
        let frame = performance.sample(seconds.max(0.0));

        let names: Vec<String> = self
            .world()
            .get::<ackee_engine::characters::MorphNames>(entity)
            .map(|names| names.0.to_vec())
            .unwrap_or_default();
        let map_file = self
            .preview
            .as_ref()
            .and_then(|preview| preview.character.clone())
            .and_then(|character| CharacterAsset::load(&self.asset_root().join(&character)).ok())
            .and_then(|asset| asset.face.and_then(|face| face.map))
            .map(|map| self.asset_root().join(map));
        let resolved: ResolvedFaceMap =
            ackee_engine::faces::resolve_face_map(map_file.as_deref(), &names);

        let mut morphs = vec![0.0f32; names.len()];
        resolved.apply(&frame.weights, &mut morphs, 1.0);
        if let Some(weights) = self.world.get_mut::<MorphWeights>(entity) {
            for (slot, value) in weights.weights.iter_mut().zip(&morphs) {
                *slot = *value;
            }
        }
        Ok(FacePreview {
            path: relative.to_owned(),
            duration: performance.duration(),
            time: seconds.max(0.0),
            weights: ARKIT_SHAPES
                .iter()
                .zip(&frame.weights)
                .map(|(name, &weight)| ((*name).to_owned(), weight))
                .collect(),
            missing: resolved
                .missing()
                .into_iter()
                .map(|name| name.to_owned())
                .collect(),
        })
    }
}

/// The ARKit shapes a list of morph names does not hold, in the ARKit order.
pub fn missing_arkit(names: &[String]) -> Vec<String> {
    face::ARKIT_SHAPES
        .iter()
        .filter(|shape| !names.iter().any(|name| name == *shape))
        .map(|shape| (*shape).to_owned())
        .collect()
}

/// The recipe a character was baked from, for "open this in the creator".
pub fn recipe_of(asset_root: &Path, character: &str) -> Option<PathBuf> {
    let asset = CharacterAsset::load(&asset_root.join(character)).ok()?;
    asset.recipe.map(|recipe| asset_root.join(recipe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_cars_name_follows_its_models() {
        assert_eq!(
            replace_suffix("models/guard.glb", LODS_SUFFIX),
            "models/guard.lods.ron"
        );
        assert_eq!(replace_suffix("guard.glb", LODS_SUFFIX), "guard.lods.ron");
    }

    #[test]
    fn a_model_with_no_shapes_is_missing_all_fifty_two() {
        assert_eq!(missing_arkit(&[]).len(), face::ARKIT_SHAPES.len());
        let one = vec![face::ARKIT_SHAPES[0].to_owned()];
        assert_eq!(missing_arkit(&one).len(), face::ARKIT_SHAPES.len() - 1);
    }
}
