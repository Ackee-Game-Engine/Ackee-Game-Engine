//! The Animator's Desk in the editor (Phase 80): what the Animation panel edits, a change at a
//! time as undo steps, and what it reads from the world being played.
//!
//! - **Clips (80a):** a character file's notify states, events, sync markers and float curves
//!   by clip, and a montage file's sections, read and changed as file steps of the scene's
//!   history ([`Editor::edit_character_file`], [`Editor::edit_montage_file`]);
//!   [`ClipTimeline`] is what the timeline draws for one clip.
//! - **Retargeting (80b):** chain maps proposed from two models' skeletons and saved
//!   ([`Editor::propose_chain_map`], [`Editor::edit_text_asset`]); [`skeleton_lines`] draws a
//!   skeleton for the side-by-side view.
//! - **Motion matching (80c):** databases and chooser tables edited as files; the viewport's
//!   overlay of a motion-matching node's candidates ([`Editor::match_candidate_lines`]).
//! - **Pose and key (80d):** takes edited as files, their onion skins drawn
//!   ([`Editor::onion_skin_lines`]), and a take baked to a clip in a `.glb` of its own that a
//!   character's `animations` list takes ([`Editor::bake_take`]).
//! - **The debugger (80e):** recording the world's graphs, the timeline's range and a tick of
//!   it, or a trace written by a replay run ([`Editor::load_animation_trace`]).

use std::path::Path;

use ackee_engine::anim::chains::ChainMap;
use ackee_engine::anim::ik::ModelPose;
use ackee_engine::anim::{FullBodyRig, Montage, Take};
use ackee_engine::animators::{AnimFrame, AnimationDebugger};
use ackee_engine::asset::ModelData;
use ackee_engine::asset::animation::{AnimationClip, Skeleton};
use ackee_engine::core::math::{Mat4, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::scene::character::CharacterAsset;

use crate::Editor;
use crate::gizmos::{GizmoLine, GizmoShape};
use crate::history::Edit;

/// What the clip timeline shows of one clip of a character.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipTimeline {
    pub clip: String,
    pub duration: f32,
    /// `(time, name)`.
    pub events: Vec<(f32, String)>,
    pub markers: Vec<(f32, String)>,
    /// `(begin, end, name)`.
    pub windows: Vec<(f32, f32, String)>,
    /// Each curve's name and keys as `(time, value)`.
    pub curves: Vec<(String, Vec<(f32, f32)>)>,
}

impl ClipTimeline {
    /// The timeline of `clip` in `asset`, `duration` seconds long.
    pub fn of(asset: &CharacterAsset, clip: &str, duration: f32) -> Self {
        let pairs = |list: Option<&Vec<ackee_engine::scene::character::ClipEvent>>| {
            list.map_or_else(Vec::new, |l| {
                l.iter().map(|e| (e.time, e.name.clone())).collect()
            })
        };
        Self {
            clip: clip.to_owned(),
            duration,
            events: pairs(asset.events.get(clip)),
            markers: pairs(asset.sync_markers.get(clip)),
            windows: asset.notify_states.get(clip).map_or_else(Vec::new, |l| {
                l.iter().map(|s| (s.begin, s.end, s.name.clone())).collect()
            }),
            curves: asset.curves.get(clip).map_or_else(Vec::new, |l| {
                l.iter()
                    .map(|c| {
                        (
                            c.name.clone(),
                            c.keys.iter().map(|k| (k.time, k.value)).collect(),
                        )
                    })
                    .collect()
            }),
        }
    }
}

/// Lines drawing `skeleton` posed by `pose`, placed by `world`: a bone from each joint to its
/// parent. What the retarget editor's two views and the onion skins are made of.
pub fn skeleton_lines(
    skeleton: &Skeleton,
    positions: &[Vec3],
    world: Mat4,
    shape: GizmoShape,
) -> Vec<GizmoLine> {
    skeleton
        .joints
        .iter()
        .enumerate()
        .filter_map(|(joint, j)| {
            let parent = j.parent?;
            Some(GizmoLine {
                from: world.transform_point3(*positions.get(parent)?),
                to: world.transform_point3(*positions.get(joint)?),
                shape,
            })
        })
        .collect()
}

/// A model's skeleton and clips, read from `path`.
pub fn load_rig(path: &Path) -> Result<(Skeleton, Vec<AnimationClip>), String> {
    let model: ModelData =
        ackee_engine::asset::load_gltf(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let skeleton = model
        .skeleton
        .ok_or_else(|| format!("{} has no skeleton", path.display()))?;
    Ok((skeleton, model.animations))
}

impl Editor {
    /// Writes `text` to `path` (under the asset directory) as one undo step, merged into the
    /// last step when that had the same `merge_key`: a drag's changes, one step.
    pub fn write_text_asset(
        &mut self,
        path: &Path,
        text: String,
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| format!("{} is outside the asset directory", path.display()))?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(text),
            },
            label,
            merge_key,
        )
    }

    /// Reads a text asset, changes it as `parse` and `print` see it, and writes it back as one
    /// undo step; a file that is not there yet starts from `T::default()`.
    pub fn edit_text_asset<T: Default>(
        &mut self,
        path: &Path,
        label: &str,
        merge_key: Option<String>,
        parse: impl FnOnce(&str) -> Result<T, String>,
        print: impl FnOnce(&T) -> String,
        change: impl FnOnce(&mut T) -> Result<(), String>,
    ) -> Result<T, String> {
        let mut value = match std::fs::read_to_string(path) {
            Ok(text) => parse(&text)?,
            Err(_) => T::default(),
        };
        change(&mut value)?;
        self.write_text_asset(path, print(&value), label, merge_key)?;
        Ok(value)
    }

    /// Changes a character file (its notify states, events, sync markers, curves, layers...)
    /// as one undo step, refusing a change the file would not load with.
    pub fn edit_character_file(
        &mut self,
        path: &Path,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut CharacterAsset) -> Result<(), String>,
    ) -> Result<CharacterAsset, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut asset = CharacterAsset::parse(&text, path).map_err(|e| e.to_string())?;
        change(&mut asset)?;
        asset.validate()?;
        self.write_text_asset(path, asset.to_ron(), label, merge_key)?;
        Ok(asset)
    }

    /// Changes a montage file's sections, blends or speed as one undo step.
    pub fn edit_montage_file(
        &mut self,
        path: &Path,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut Montage) -> Result<(), String>,
    ) -> Result<Montage, String> {
        let mut montage = match std::fs::read_to_string(path) {
            Ok(text) => Montage::parse(&text, path)?,
            Err(_) => Montage::default(),
        };
        change(&mut montage)?;
        montage.sections.sort_by(|a, b| a.time.total_cmp(&b.time));
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        let text = ron::ser::to_string_pretty(&montage, config).map_err(|e| e.to_string())?;
        self.write_text_asset(path, text, label, merge_key)?;
        Ok(montage)
    }

    /// A chain map from one model's skeleton onto another's, proposed from their shapes.
    pub fn propose_chain_map(&self, source: &Path, target: &Path) -> Result<ChainMap, String> {
        let (source, _) = load_rig(source)?;
        let (target, _) = load_rig(target)?;
        Ok(ChainMap::detect(&source, &target))
    }

    /// Bakes the take at `take` for the model at `model` (its skeleton, and its clip `base`
    /// names if any) into a clip called `clip`, written as `out` -- a `.glb` of the skeleton
    /// and the clip, which a character's `animations` list plays. Returns the clip's keys'
    /// count. The `.glb` is written as it is, not as an undo step: a binary file is not one.
    pub fn bake_take(
        &mut self,
        take: &Path,
        model: &Path,
        clip: &str,
        out: &Path,
    ) -> Result<usize, String> {
        let text = std::fs::read_to_string(take)
            .map_err(|e| format!("cannot read {}: {e}", take.display()))?;
        let take = Take::parse(&text, take)?;
        let (skeleton, clips) = load_rig(model)?;
        let base = take
            .base
            .as_deref()
            .and_then(|name| clips.iter().find(|c| c.name == name));
        let rig = FullBodyRig::detect(&skeleton);
        let baked = take.bake(&skeleton, base, rig.as_ref(), clip);
        let keys = baked.channels.iter().map(|c| c.times.len()).sum();
        let data = ModelData {
            skeleton: Some(skeleton),
            animations: vec![baked],
            ..Default::default()
        };
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
        }
        std::fs::write(out, ackee_engine::asset::export_glb(&data))
            .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
        Ok(keys)
    }

    /// The take's ghosts around `time`, posed on `entity`'s skeleton and placed where the
    /// entity is: `count` frames before and after.
    pub fn onion_skin_lines(
        &self,
        entity: Entity,
        take: &Take,
        time: f32,
        count: usize,
    ) -> Vec<GizmoLine> {
        let Some(animator) = self
            .world()
            .get::<ackee_engine::animation::Animator>(entity)
        else {
            return Vec::new();
        };
        let skeleton = animator.skeleton().clone();
        let base = take
            .base
            .as_deref()
            .and_then(|name| animator.clips().iter().find(|c| c.name == name));
        let rig = FullBodyRig::detect(&skeleton);
        let Some(world) = self.entity_matrix(entity) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for (at, positions) in take.onion_skins(&skeleton, base, rig.as_ref(), time, count) {
            let shape = if at < time {
                GizmoShape::RigBefore
            } else {
                GizmoShape::RigAfter
            };
            lines.extend(skeleton_lines(&skeleton, &positions, world, shape));
        }
        let now = ModelPose::new(
            &skeleton,
            &take.pose_at(&skeleton, base, rig.as_ref(), time),
        );
        lines.extend(skeleton_lines(
            &skeleton,
            &now.positions,
            world,
            GizmoShape::JointSelected,
        ));
        lines
    }

    /// Where an entity is, as a matrix.
    fn entity_matrix(&self, entity: Entity) -> Option<Mat4> {
        let transform = self.world_transform(entity)?;
        Some(Mat4::from_scale_rotation_translation(
            transform.scale,
            transform.rotation,
            transform.translation,
        ))
    }

    // ----- The animation debugger (80e) -----------------------------------------------

    /// Starts or stops recording the world's animation graphs.
    pub fn set_animation_recording(&mut self, on: bool) {
        ackee_engine::animators::set_recording(self.world_mut(), on);
    }

    pub fn animation_recording(&self) -> bool {
        ackee_engine::animators::recording(self.world())
    }

    /// The first and last ticks the world's debugger holds.
    pub fn animation_timeline_range(&self) -> Option<(u64, u64)> {
        self.world()
            .resource::<AnimationDebugger>()
            .and_then(AnimationDebugger::range)
    }

    /// A tick the world's debugger holds (the latest for `None`).
    pub fn animation_frame(&self, tick: Option<u64>) -> Option<AnimFrame> {
        let debugger = self.world().resource::<AnimationDebugger>()?;
        match tick {
            Some(tick) => debugger.frame(tick).cloned(),
            None => debugger.latest().cloned(),
        }
    }

    /// A trace a replay run wrote (`ackee run --simulate --replay r.ron --anim-trace t`), to
    /// scrub in the panel.
    pub fn load_animation_trace(&self, path: &Path) -> Result<AnimationDebugger, String> {
        ackee_engine::animators::load_trace(path)
    }

    /// The viewport's overlay for a character's motion-matching node on a tick the debugger
    /// holds: where each candidate's frame would put the character's root over the next
    /// moments, as a fan of rays from the character, longest for the cheapest, and the chosen
    /// clip's ray drawn as selected.
    pub fn match_candidate_lines(&self, entity: Entity, frame: &AnimFrame) -> Vec<GizmoLine> {
        let Some(world) = self.entity_matrix(entity) else {
            return Vec::new();
        };
        let Some(character) = frame
            .characters
            .iter()
            .find(|c| c.entity == entity.to_bits())
        else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for matched in &character.matches {
            let worst = matched
                .candidates
                .iter()
                .map(|c| c.cost)
                .fold(0.0f32, f32::max)
                .max(1e-6);
            let count = matched.candidates.len().max(1) as f32;
            for (rank, candidate) in matched.candidates.iter().enumerate() {
                // Fanned left to right by rank; as long as it is cheap.
                let spread = (rank as f32 / count - 0.5) * 1.2;
                let length = 0.3 + 0.9 * (1.0 - candidate.cost / worst);
                let direction = Vec3::new(spread.sin(), 0.0, -spread.cos());
                let from = Vec3::new(0.0, 0.05, 0.0);
                let shape = if candidate.clip == matched.clip {
                    GizmoShape::JointSelected
                } else if rank == 0 {
                    GizmoShape::IkTarget
                } else {
                    GizmoShape::IkChain
                };
                lines.push(GizmoLine {
                    from: world.transform_point3(from),
                    to: world.transform_point3(from + direction * length),
                    shape,
                });
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::scene::character::{CharacterAsset, NotifyStateDesc};

    #[test]
    fn a_timeline_lists_what_the_file_says_of_a_clip() {
        let mut asset = CharacterAsset::parse(
            r#"(model: "m.glb", events: {"Swing": [(time: 0.3, name: "Whoosh")]},
                sync_markers: {"Swing": [(time: 0.1, name: "LeftFoot")]},
                curves: {"Swing": [(name: "Glow", keys: [(time: 0.0, value: 1.0)])]})"#,
            Path::new("x.character.ron"),
        )
        .unwrap();
        asset.notify_states.insert(
            "Swing".into(),
            vec![NotifyStateDesc {
                name: "Hit".into(),
                begin: 0.2,
                end: 0.4,
            }],
        );
        let timeline = ClipTimeline::of(&asset, "Swing", 1.0);
        assert_eq!(timeline.events, [(0.3, "Whoosh".to_owned())]);
        assert_eq!(timeline.markers, [(0.1, "LeftFoot".to_owned())]);
        assert_eq!(timeline.windows, [(0.2, 0.4, "Hit".to_owned())]);
        assert_eq!(timeline.curves[0].1, [(0.0, 1.0)]);
        assert_eq!(ClipTimeline::of(&asset, "Other", 1.0).windows, []);
    }
}
