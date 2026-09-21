//! Ragdoll authoring: the skeleton of a skinned entity, its ragdoll asset (from its file or
//! generated), edits to that file with undo, a sandbox preview, and simulating the selection.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::animation::Animator;
use ackee_engine::asset::ModelData;
use ackee_engine::core::math::{Mat4, Quat, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::ragdoll::{GenerateOptions, RagdollAsset, RagdollMode, generate};
use ackee_engine::scene::format::{MeshDesc, RagdollModeDesc, TransformDesc};

use crate::Editor;
use crate::gizmos::{GizmoLine, ragdoll_lines, ragdoll_pose_lines};
use crate::history::Edit;
use crate::sandbox::Sandbox;

/// One joint of a skinned entity's skeleton, for the ragdoll panel's skeleton view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkeletonJointView {
    pub index: usize,
    pub name: String,
    /// How many parents the joint has.
    pub depth: usize,
    /// The ragdoll bone on this joint, by number.
    pub bone: Option<usize>,
}

impl Editor {
    /// A model by its path, loaded once per file and kept for the panels that read
    /// skeletons.
    pub fn load_model(&mut self, path: &Path) -> Option<Arc<ModelData>> {
        let path = path.to_path_buf();
        self.models
            .entry(path.clone())
            .or_insert_with(|| match ackee_engine::asset::load_gltf(&path) {
                Ok(model) => Some(Arc::new(model)),
                Err(error) => {
                    ackee_engine::core::log::error!(%error, "cannot load a model for its skeleton");
                    None
                }
            })
            .clone()
    }

    /// The model behind an entity's skinned mesh, loaded once per file.
    pub fn model_of(&mut self, entity: Entity) -> Option<Arc<ModelData>> {
        let path = match self.description(entity)?.mesh? {
            MeshDesc::Gltf(path) => self.asset_root().join(path),
            _ => return None,
        };
        self.load_model(&path)
    }

    /// The joints of an entity's skeleton, parents first, with the ragdoll bones on them (as
    /// the entity's ragdoll asset has them, generated if it has none).
    pub fn skeleton_view(&mut self, entity: Entity) -> Vec<SkeletonJointView> {
        let Some(model) = self.model_of(entity) else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        let asset = self.ragdoll_asset(entity).ok();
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
                bone: asset.as_ref().and_then(|a| {
                    a.bones
                        .iter()
                        .position(|b| b.bone == skeleton.joints[index].name)
                }),
            })
            .collect()
    }

    /// The ragdoll file an entity names, relative to the asset directory.
    pub fn ragdoll_asset_path(&self, entity: Entity) -> Option<PathBuf> {
        self.description(entity)?.ragdoll?.asset.map(PathBuf::from)
    }

    /// An entity's ragdoll asset: its file, or one generated from its skeleton and mesh when
    /// it names none (what the game would use).
    pub fn ragdoll_asset(&mut self, entity: Entity) -> Result<RagdollAsset, String> {
        let desc = self.description(entity).ok_or("no such entity")?;
        let ragdoll = desc.ragdoll.clone().unwrap_or_default();
        let model = self.model_of(entity).ok_or("the entity has no glTF mesh")?;
        let skeleton = model
            .skeleton
            .as_ref()
            .ok_or("the entity's model has no skeleton")?;
        let asset = match &ragdoll.asset {
            Some(path) => {
                RagdollAsset::load(&self.asset_root().join(path)).map_err(|e| e.to_string())?
            }
            None => generate(
                skeleton,
                model.primitives.first().map(|p| &p.mesh),
                &GenerateOptions {
                    total_mass: ragdoll.total_mass.unwrap_or(70.0),
                    ..Default::default()
                },
            )
            .ok_or("no joint of the skeleton gets a body")?,
        };
        asset.validate(skeleton)?;
        Ok(asset)
    }

    /// Generates a ragdoll for an entity from its skeleton and skin weights, saves it next to
    /// the model as `<model>.ragdoll.ron`, and points the entity's `ragdoll` at it (adding the
    /// component if needed). One undo step. Returns the file's path relative to the assets.
    pub fn generate_ragdoll(&mut self, entity: Entity) -> Result<PathBuf, String> {
        self.require_editing()?;
        let desc = self.description(entity).ok_or("no such entity")?;
        let MeshDesc::Gltf(model_path) = desc.mesh.clone().ok_or("the entity has no mesh")? else {
            return Err("only glTF meshes have skeletons".into());
        };
        let model = self
            .model_of(entity)
            .ok_or("the entity's model can't be loaded")?;
        let skeleton = model
            .skeleton
            .as_ref()
            .ok_or("the entity's model has no skeleton")?;
        let settings = desc.ragdoll.clone().unwrap_or_default();
        let asset = generate(
            skeleton,
            model.primitives.first().map(|p| &p.mesh),
            &GenerateOptions {
                total_mass: settings.total_mass.unwrap_or(70.0),
                ..Default::default()
            },
        )
        .ok_or("no joint of the skeleton gets a body")?;
        let relative = ragdoll_file_for(Path::new(&model_path));
        let before = std::fs::read_to_string(self.asset_root().join(&relative)).ok();
        let file = Edit::File {
            path: relative.clone(),
            before,
            after: Some(asset.to_ron()),
        };
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        let entity_edit = self.entity_edit(entity, |d| {
            let mut ragdoll = d.ragdoll.clone().unwrap_or_default();
            ragdoll.asset = Some(relative_text.clone());
            d.ragdoll = Some(ragdoll);
        })?;
        self.perform(
            Edit::Batch(vec![file, entity_edit]),
            "Generate ragdoll",
            None,
        )?;
        Ok(relative)
    }

    /// Changes an entity's ragdoll file (it must name one) with undo: `change` edits the
    /// asset, which is checked against the skeleton before it is written.
    pub fn edit_ragdoll(
        &mut self,
        entity: Entity,
        label: &str,
        change: impl FnOnce(&mut RagdollAsset),
    ) -> Result<(), String> {
        self.edit_ragdoll_merged(entity, label, None, change)
    }

    /// [`Editor::edit_ragdoll`] with a merge key: consecutive edits with the same key (the
    /// frames of one slider drag) make one undo step.
    pub fn edit_ragdoll_merged(
        &mut self,
        entity: Entity,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut RagdollAsset),
    ) -> Result<(), String> {
        self.require_editing()?;
        let relative = self
            .ragdoll_asset_path(entity)
            .ok_or("the entity names no ragdoll file; generate one first")?;
        let full = self.asset_root().join(&relative);
        let before = std::fs::read_to_string(&full)
            .map_err(|e| format!("cannot read `{}`: {e}", full.display()))?;
        let mut asset = RagdollAsset::parse(&before, &full).map_err(|e| e.to_string())?;
        change(&mut asset);
        let model = self
            .model_of(entity)
            .ok_or("the entity's model can't be loaded")?;
        let skeleton = model
            .skeleton
            .as_ref()
            .ok_or("the entity's model has no skeleton")?;
        asset.validate(skeleton)?;
        let after = asset.to_ron();
        self.perform(
            Edit::File {
                path: relative,
                before: Some(before),
                after: Some(after),
            },
            label,
            merge_key,
        )
    }

    /// The bone outlines of [`Editor::ragdoll_preview`] after `seconds`, for the scene view.
    pub fn ragdoll_preview_lines(
        &mut self,
        entity: Entity,
        seconds: f32,
    ) -> Result<Vec<GizmoLine>, String> {
        let asset = self.ragdoll_asset(entity)?;
        let poses = self.ragdoll_preview(entity, seconds)?;
        Ok(ragdoll_pose_lines(&asset, &poses))
    }

    /// The gizmo lines of an entity's ragdoll: its bone shapes and joint limits, at the
    /// animator's pose while playing and at the rest pose while editing.
    pub fn ragdoll_lines(&mut self, entity: Entity) -> Vec<GizmoLine> {
        let (Some(transform), Some(model)) = (self.world_transform(entity), self.model_of(entity))
        else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        let Ok(asset) = self.ragdoll_asset(entity) else {
            return Vec::new();
        };
        let globals = match self.world().get::<Animator>(entity) {
            Some(animator) => animator.skeleton().global_poses(&animator.final_pose()),
            None => skeleton.global_poses(&skeleton.rest_pose()),
        };
        let entity_world = Mat4::from_scale_rotation_translation(
            transform.scale,
            transform.rotation,
            transform.translation,
        );
        ragdoll_lines(entity_world, skeleton, &globals, &asset)
    }

    /// Simulates an entity's ragdoll for `seconds` in a scratch copy of the scene (loose, so
    /// it falls onto whatever is below) and returns each bone's world pose, in bone order.
    pub fn ragdoll_preview(
        &mut self,
        entity: Entity,
        seconds: f32,
    ) -> Result<Vec<(Vec3, Quat)>, String> {
        if !self.is_editing() {
            return Err("stop play mode to preview a ragdoll".into());
        }
        let path = self.path_of(entity).ok_or("no such entity")?;
        let model = self
            .model_of(entity)
            .ok_or("the entity's model can't be loaded")?;
        let asset = self.ragdoll_asset(entity)?;
        let desc = self.description(entity).ok_or("no such entity")?;
        let settings = desc.ragdoll.clone().unwrap_or_default();
        let mut sandbox = Sandbox::new(self, |_| true);
        let target = sandbox
            .entity_at(&path)
            .ok_or("the entity isn't in the sandbox")?;
        let mode = match &settings.mode {
            RagdollModeDesc::Powered => RagdollMode::Powered,
            RagdollModeDesc::Partial { root_bone } => RagdollMode::Partial {
                root_bone: root_bone.clone(),
            },
            _ => RagdollMode::Dynamic,
        };
        sandbox.add_ragdoll(
            target,
            &model,
            asset,
            desc.animator.as_ref().and_then(|a| a.clip.as_deref()),
            mode,
            settings.strength,
            settings.balance,
        )?;
        // At least one step, which builds the bodies.
        let ticks = ((seconds.max(0.0) * 60.0).round() as usize).max(1);
        sandbox.run(ticks);
        let ragdoll = sandbox
            .world
            .get::<ackee_engine::ragdoll::Ragdoll>(target)
            .ok_or("the ragdoll was lost")?;
        Ok((0..ragdoll.bone_names().count())
            .filter_map(|i| ragdoll.bone_transform(i))
            .collect())
    }

    /// Runs physics for `seconds` on the selected entities' bodies (everything else stays
    /// fixed) in a scratch copy of the scene and moves the selected entities where they end
    /// up, as one undo step. Returns how many entities moved. Primitive colliders only.
    pub fn simulate_selection(&mut self, seconds: f32) -> Result<usize, String> {
        self.require_editing()?;
        let selected: Vec<(Entity, Vec<usize>)> = self
            .selected()
            .into_iter()
            .filter_map(|e| Some((e, self.path_of(e)?)))
            .collect();
        if selected.is_empty() {
            return Err("nothing selected".into());
        }
        let paths: Vec<Vec<usize>> = selected.iter().map(|(_, p)| p.clone()).collect();
        let mut sandbox = Sandbox::new(self, |path| paths.iter().any(|p| p == path));
        sandbox.run((seconds.max(0.0) * 60.0).round() as usize);
        let mut steps = Vec::new();
        for (entity, path) in &selected {
            let Some(moved) = sandbox
                .entity_at(path)
                .and_then(|e| sandbox.local_transform(e))
            else {
                continue;
            };
            let current = self.transform(*entity).unwrap_or_default();
            if current.translation.abs_diff_eq(moved.translation, 1e-5)
                && current.rotation.abs_diff_eq(moved.rotation, 1e-5)
            {
                continue;
            }
            steps.push(self.entity_edit(*entity, |d| {
                d.transform = TransformDesc::from_transform(&moved);
            })?);
        }
        let moved = steps.len();
        if moved > 0 {
            self.perform(Edit::Batch(steps), "Simulate selection", None)?;
        }
        Ok(moved)
    }
}

/// Where a model's ragdoll file goes: next to it, with `.ragdoll.ron` for its extension.
pub fn ragdoll_file_for(model: &Path) -> PathBuf {
    let stem = model
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "ragdoll".into());
    model.with_file_name(format!("{stem}.ragdoll.ron"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ragdoll_files_sit_next_to_their_models() {
        assert_eq!(
            ragdoll_file_for(Path::new("models/robot.gltf")),
            PathBuf::from("models/robot.ragdoll.ron")
        );
        assert_eq!(
            ragdoll_file_for(Path::new("hero.glb")),
            PathBuf::from("hero.ragdoll.ron")
        );
    }
}
