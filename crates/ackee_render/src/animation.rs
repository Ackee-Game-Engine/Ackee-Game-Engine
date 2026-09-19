//! Playing skeletal animations on skinned meshes, and sprite sheet animations.

use std::sync::Arc;

use crate::{MAX_JOINTS, MorphWeights, SkinnedMeshRenderer, Sprite};
use ackee_asset::animation::{AnimationClip, JointMask, JointPose, Skeleton};
use ackee_core::math::Mat4;
use ackee_ecs::{Component, WorldView};
use ackee_scene::format::SpriteAnimationDesc;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Playback {
    clip: usize,
    time: f32,
    looping: bool,
}

/// One clip playing (and one fading out) over some joints with some weight.
#[derive(Debug, Clone)]
struct Layer {
    current: Option<Playback>,
    /// The clip being faded out, how long it has been fading, and the fade length.
    fading: Option<(Playback, f32, f32)>,
    weight: f32,
    /// Which joints the layer reaches; none means all of them.
    mask: Option<JointMask>,
}

impl Layer {
    fn new(weight: f32, mask: Option<JointMask>) -> Self {
        Self {
            current: None,
            fading: None,
            weight,
            mask,
        }
    }
}

/// A pose put over a joint's sampled pose by something outside the animation (a ragdoll,
/// a look-at, inverse kinematics): the joint's local pose is blended towards it by `blend`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseOverride {
    pub pose: JointPose,
    /// 0 leaves the animation, 1 replaces it.
    pub blend: f32,
}

/// Plays a skinned model's animation clips, cross-fading between them.
///
/// Playback is layered: [`Animator::play`] uses the base layer, and [`Animator::add_layer`]
/// adds layers that blend their clip over the layers below by a weight and a [`JointMask`]
/// (an upper-body hit reaction over a walk, say). After sampling, per-joint overrides
/// ([`Animator::override_joint`]) replace or blend the local pose before the skinning
/// palette is built.
///
/// [`Animator::update`] samples once per frame. With [`Animator::fixed_step`] set, the
/// animation system samples once per fixed step instead (before physics), so a ragdoll driven
/// from the pose lines up with the physics ticks.
#[derive(Debug, Clone)]
pub struct Animator {
    skeleton: Arc<Skeleton>,
    clips: Arc<Vec<AnimationClip>>,
    /// The base layer first.
    layers: Vec<Layer>,
    /// The last sampled local pose, before overrides.
    pose: Vec<JointPose>,
    overrides: Vec<Option<PoseOverride>>,
    pub speed: f32,
    pub playing: bool,
    /// Sample on fixed simulation steps instead of frames (see the type docs).
    pub fixed_step: bool,
    /// Whether any clip keys morph weights at all, worked out once. The animation system asks
    /// before it touches an entity's [`MorphWeights`], so a model whose clips move joints only
    /// costs nothing per frame for the face it has not got.
    morph_keys: bool,
}

impl Component for Animator {}

impl Animator {
    pub fn new(skeleton: Arc<Skeleton>, clips: Arc<Vec<AnimationClip>>) -> Self {
        let pose = skeleton.rest_pose();
        let overrides = vec![None; skeleton.joints.len()];
        let morph_keys = clips.iter().any(|clip| !clip.morph_channels.is_empty());
        Self {
            skeleton,
            clips,
            layers: vec![Layer::new(1.0, None)],
            pose,
            overrides,
            speed: 1.0,
            playing: true,
            fixed_step: false,
            morph_keys,
        }
    }

    pub fn skeleton(&self) -> &Arc<Skeleton> {
        &self.skeleton
    }

    /// The index of a joint by name.
    pub fn joint_index(&self, name: &str) -> Option<usize> {
        self.skeleton.joint_index(name)
    }

    pub fn clip_names(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|c| c.name.as_str())
    }

    /// Starts a clip by name on the base layer, cross-fading from the current one over
    /// `blend` seconds. Playing the clip that is already playing does nothing. Returns false
    /// for unknown clips.
    pub fn play(&mut self, name: &str, blend: f32, looping: bool) -> bool {
        self.play_layer(0, name, blend, looping)
    }

    /// [`Animator::play`] on a layer. Returns false for unknown clips and layers.
    pub fn play_layer(&mut self, layer: usize, name: &str, blend: f32, looping: bool) -> bool {
        let Some(clip) = self.clips.iter().position(|c| c.name == name) else {
            return false;
        };
        let Some(layer) = self.layers.get_mut(layer) else {
            return false;
        };
        if let Some(current) = &mut layer.current
            && current.clip == clip
        {
            current.looping = looping;
            return true;
        }
        let next = Playback {
            clip,
            time: 0.0,
            looping,
        };
        layer.fading = match (layer.current.replace(next), blend > 0.0) {
            (Some(previous), true) => Some((previous, 0.0, blend)),
            _ => None,
        };
        self.playing = true;
        true
    }

    /// Adds a layer over the existing ones, playing nothing yet: `weight` scales its whole
    /// contribution and `mask` limits it to some joints. Returns the layer's index.
    pub fn add_layer(&mut self, weight: f32, mask: Option<JointMask>) -> usize {
        self.layers.push(Layer::new(weight.clamp(0.0, 1.0), mask));
        self.layers.len() - 1
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Stops a layer's clip (and its fade): it contributes nothing until it plays again. The
    /// base layer then shows the rest pose.
    pub fn stop_layer(&mut self, layer: usize) {
        if let Some(layer) = self.layers.get_mut(layer) {
            layer.current = None;
            layer.fading = None;
        }
    }

    pub fn layer_weight(&self, layer: usize) -> f32 {
        self.layers.get(layer).map_or(0.0, |l| l.weight)
    }

    pub fn set_layer_weight(&mut self, layer: usize, weight: f32) {
        if let Some(layer) = self.layers.get_mut(layer) {
            layer.weight = weight.clamp(0.0, 1.0);
        }
    }

    pub fn layer_mask(&self, layer: usize) -> Option<&JointMask> {
        self.layers.get(layer).and_then(|l| l.mask.as_ref())
    }

    pub fn set_layer_mask(&mut self, layer: usize, mask: Option<JointMask>) {
        if let Some(layer) = self.layers.get_mut(layer) {
            layer.mask = mask;
        }
    }

    /// Name of the base layer's clip.
    pub fn current(&self) -> Option<&str> {
        self.layer_current(0)
    }

    /// Name of a layer's clip.
    pub fn layer_current(&self, layer: usize) -> Option<&str> {
        self.layers
            .get(layer)
            .and_then(|l| l.current)
            .map(|p| self.clips[p.clip].name.as_str())
    }

    /// Seconds into the base layer's clip.
    pub fn time(&self) -> f32 {
        self.layer_time(0)
    }

    /// Seconds into a layer's clip.
    pub fn layer_time(&self, layer: usize) -> f32 {
        self.layers
            .get(layer)
            .and_then(|l| l.current)
            .map_or(0.0, |p| p.time)
    }

    /// Whether the base layer's clip loops.
    pub fn looping(&self) -> bool {
        self.layers
            .first()
            .and_then(|l| l.current)
            .is_some_and(|p| p.looping)
    }

    /// The base layer's cross-fade in progress: seconds elapsed and its length.
    pub fn cross_fade(&self) -> Option<(f32, f32)> {
        self.layers
            .first()
            .and_then(|l| l.fading)
            .map(|(_, elapsed, duration)| (elapsed, duration))
    }

    /// Moves the base layer's clip to `seconds` in (networking puts a remote animator where
    /// the server says).
    pub fn set_time(&mut self, seconds: f32) {
        if let Some(layer) = self.layers.first_mut()
            && let Some(current) = &mut layer.current
        {
            current.time = seconds.max(0.0);
        }
    }

    /// Whether the base layer's non-looping clip has reached its end.
    pub fn finished(&self) -> bool {
        self.layer_finished(0)
    }

    /// Whether a layer's non-looping clip has reached its end.
    pub fn layer_finished(&self, layer: usize) -> bool {
        self.layers
            .get(layer)
            .and_then(|l| l.current)
            .is_some_and(|p| !p.looping && p.time >= self.clips[p.clip].duration)
    }

    fn advance_playback(&self, playback: &mut Playback, delta: f32) {
        let duration = self.clips[playback.clip].duration;
        playback.time += delta;
        if duration <= 0.0 {
            playback.time = 0.0;
        } else if playback.looping {
            playback.time = playback.time.rem_euclid(duration);
        } else {
            playback.time = playback.time.min(duration);
        }
    }

    /// Advances every layer's playback by `delta` seconds (scaled by `speed`, and not at all
    /// while paused).
    pub fn advance(&mut self, delta: f32) {
        let delta = if self.playing {
            delta * self.speed
        } else {
            0.0
        };
        for index in 0..self.layers.len() {
            if let Some(mut current) = self.layers[index].current {
                self.advance_playback(&mut current, delta);
                self.layers[index].current = Some(current);
            }
            if let Some((mut previous, elapsed, duration)) = self.layers[index].fading {
                // A fade is dropped on the step *after* it reached its length, so that it is
                // always sampled once at the end of it. For joints that changes nothing (a
                // fade at one is the new clip exactly); for morph weights it is the
                // difference between a shape reaching zero and stopping a frame short of it,
                // because nothing keys a target once the clip that did has gone.
                let finished = elapsed >= duration;
                self.advance_playback(&mut previous, delta);
                let elapsed = elapsed + delta.abs();
                self.layers[index].fading = (!finished).then_some((previous, elapsed, duration));
            }
        }
    }

    /// A layer's pose on its own: its clip over the rest pose, cross-faded from the clip
    /// fading out.
    fn layer_pose(&self, layer: &Layer) -> Option<Vec<JointPose>> {
        let current = layer.current?;
        let mut pose = self.skeleton.rest_pose();
        self.clips[current.clip].sample(current.time, &mut pose);
        if let Some((previous, elapsed, duration)) = layer.fading {
            let mut old: Vec<JointPose> = self.skeleton.rest_pose();
            self.clips[previous.clip].sample(previous.time, &mut old);
            let t = (elapsed / duration).clamp(0.0, 1.0);
            for (joint, from) in pose.iter_mut().zip(&old) {
                *joint = from.lerp(joint, t);
            }
        }
        Some(pose)
    }

    /// Samples the layers at their current times into the local pose ([`Animator::pose`]):
    /// the rest pose, then each layer blended over it by its weight and mask.
    pub fn sample(&mut self) {
        let mut pose = self.skeleton.rest_pose();
        for layer in &self.layers {
            let Some(layer_pose) = self.layer_pose(layer) else {
                continue;
            };
            for (joint, (target, from)) in pose.iter_mut().zip(layer_pose.iter()).enumerate() {
                let weight = layer.weight * layer.mask.as_ref().map_or(1.0, |m| m.weight(joint));
                if weight >= 1.0 {
                    *target = *from;
                } else if weight > 0.0 {
                    *target = target.lerp(from, weight);
                }
            }
        }
        self.pose = pose;
    }

    /// The local pose of every joint (relative to its parent) as last sampled, before
    /// overrides. What a ragdoll's motors track.
    pub fn pose(&self) -> &[JointPose] {
        &self.pose
    }

    /// Whether any of the model's clips keys morph weights at all.
    pub fn has_morph_keys(&self) -> bool {
        self.morph_keys
    }

    /// Writes the playing clips' morph weights over `weights` (indexed like the model's
    /// [`morph_names`](ackee_asset::ModelData::morph_names)).
    ///
    /// The shape of it follows [`Animator::sample`]: each layer's clip, cross-faded with the
    /// clip it is replacing, blended over what is already there by the layer's weight. What
    /// differs is which targets are touched at all, and there are two rules.
    ///
    /// A target no clip in the blend keys is left exactly as it came in. There is no rest
    /// weight to fall back to, and a character's resting expression -- a body shape, a face
    /// set once when it spawned -- has to survive a walk cycle that says nothing about it.
    ///
    /// Within one layer, a target the clip being faded *out* keys counts as keyed to zero by
    /// the clip coming in, so it fades out of the way instead of staying where it was. (glTF
    /// keys morph weights as one vector over every target of a mesh, so a face clip usually
    /// keys all of them; this matters where one hand-made clip touches a shape the next does
    /// not.)
    ///
    /// A joint mask limits joints and does not reach here; naming parts of a face is the face
    /// map's job, in a later milestone.
    ///
    /// Reads only, and allocates nothing, so it is safe to call every frame.
    pub fn sample_morphs(&self, weights: &mut [f32]) {
        for layer in &self.layers {
            let Some(current) = layer.current else {
                continue;
            };
            let weight = layer.weight.clamp(0.0, 1.0);
            if weight <= 0.0 {
                continue;
            }
            let clip = &self.clips[current.clip];
            let fading = layer.fading.map(|(previous, elapsed, duration)| {
                let t = match duration > 0.0 {
                    true => (elapsed / duration).clamp(0.0, 1.0),
                    false => 1.0,
                };
                (&self.clips[previous.clip], previous.time, t)
            });
            let blend = |target: usize, weights: &mut [f32]| {
                let Some(slot) = weights.get_mut(target) else {
                    return;
                };
                let to = morph_weight(clip, target, current.time).unwrap_or(0.0);
                let value = match fading {
                    Some((previous, time, t)) => {
                        let from = morph_weight(previous, target, time).unwrap_or(0.0);
                        from + (to - from) * t
                    }
                    None => to,
                };
                *slot += (value - *slot) * weight;
            };
            for channel in &clip.morph_channels {
                blend(channel.target, weights);
            }
            // Targets only the outgoing clip keys still have to fade out of the way.
            if let Some((previous, ..)) = fading {
                for channel in &previous.morph_channels {
                    if !clip
                        .morph_channels
                        .iter()
                        .any(|c| c.target == channel.target)
                    {
                        blend(channel.target, weights);
                    }
                }
            }
        }
    }

    /// Puts an override on a joint, applied from the next palette on until cleared.
    pub fn override_joint(&mut self, joint: usize, pose: JointPose, blend: f32) {
        if let Some(slot) = self.overrides.get_mut(joint) {
            *slot = Some(PoseOverride {
                pose,
                blend: blend.clamp(0.0, 1.0),
            });
        }
    }

    pub fn clear_override(&mut self, joint: usize) {
        if let Some(slot) = self.overrides.get_mut(joint) {
            *slot = None;
        }
    }

    pub fn clear_overrides(&mut self) {
        self.overrides.iter_mut().for_each(|slot| *slot = None);
    }

    /// One entry per joint.
    pub fn overrides(&self) -> &[Option<PoseOverride>] {
        &self.overrides
    }

    /// The sampled pose with the overrides applied: what the skinning palette is built from.
    pub fn final_pose(&self) -> Vec<JointPose> {
        self.pose
            .iter()
            .zip(&self.overrides)
            .map(|(pose, over)| match over {
                Some(PoseOverride {
                    pose: target,
                    blend,
                }) if *blend >= 1.0 => *target,
                Some(PoseOverride {
                    pose: target,
                    blend,
                }) if *blend > 0.0 => pose.lerp(target, *blend),
                _ => *pose,
            })
            .collect()
    }

    /// Skinning matrices for the final pose.
    pub fn palette(&self) -> Vec<Mat4> {
        let mut palette = self.skeleton.palette(&self.final_pose());
        palette.truncate(MAX_JOINTS);
        palette
    }

    /// Advances playback by `delta` seconds, samples, and returns the skinning matrices.
    pub fn update(&mut self, delta: f32) -> Vec<Mat4> {
        self.advance(delta);
        self.sample();
        self.palette()
    }
}

/// One clip's weight for one morph target at `time`, or `None` where the clip does not key it.
fn morph_weight(clip: &AnimationClip, target: usize, time: f32) -> Option<f32> {
    let time = time.clamp(0.0, clip.duration.max(0.0));
    clip.morph_channels
        .iter()
        .find(|channel| channel.target == target)
        .and_then(|channel| channel.sample(time))
}

/// Rows per chunk when a walk is split across the pool. Sampling a skeleton is a few hundred
/// nanoseconds, so chunks are large enough that the split costs less than the work.
const ANIMATOR_CHUNK: usize = 128;
/// Sprite frames are much cheaper per entity than a skeleton, so the chunks are larger.
const SPRITE_CHUNK: usize = 512;

/// Advances and samples every frame-driven animator (fixed-step ones were sampled by
/// [`update_animations_fixed`]), and writes every animator's joint matrices into its skinned
/// mesh and its morph weights into its [`MorphWeights`].
///
/// Both writes happen here for every animator, fixed-step or not, so that what the renderer
/// draws is one consistent pose per frame however the animator is stepped.
pub fn update_animations(world: &mut impl WorldView, delta: f32) {
    world
        .query::<&mut Animator>()
        .par_for_each(ANIMATOR_CHUNK, |chunk| {
            for animator in chunk {
                if !animator.fixed_step {
                    animator.advance(delta);
                    animator.sample();
                }
            }
        });
    world
        .query::<(&Animator, &mut SkinnedMeshRenderer)>()
        .par_for_each(ANIMATOR_CHUNK, |chunk| {
            for (animator, renderer) in chunk {
                renderer.joints = animator.palette();
            }
        });
    world
        .query::<(&Animator, &mut MorphWeights)>()
        .par_for_each(ANIMATOR_CHUNK, |chunk| {
            for (animator, morphs) in chunk {
                if animator.has_morph_keys() {
                    animator.sample_morphs(&mut morphs.weights);
                }
            }
        });
}

/// Advances and samples every fixed-step animator by one fixed step of `step` seconds. Runs
/// in the fixed update before physics, so [`Animator::pose`] is this step's pose there.
pub fn update_animations_fixed(world: &mut impl WorldView, step: f32) {
    world
        .query::<&mut Animator>()
        .par_for_each(ANIMATOR_CHUNK, |chunk| {
            for animator in chunk {
                if animator.fixed_step {
                    animator.advance(step);
                    animator.sample();
                }
            }
        });
}

/// Plays named runs of frames from a sprite sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteAnimator {
    /// Columns and rows of the sheet.
    pub sheet: [u32; 2],
    pub animations: Vec<SpriteAnimationDesc>,
    current: Option<usize>,
    time: f32,
    /// The frame shown.
    pub frame: u32,
}

impl Component for SpriteAnimator {}

impl SpriteAnimator {
    pub fn new(sheet: [u32; 2], frame: u32, animations: Vec<SpriteAnimationDesc>) -> Self {
        Self {
            sheet: [sheet[0].max(1), sheet[1].max(1)],
            animations,
            current: None,
            time: 0.0,
            frame,
        }
    }

    /// Starts an animation by name (restarting only if it isn't already playing).
    pub fn play(&mut self, name: &str) -> bool {
        let Some(index) = self.animations.iter().position(|a| a.name == name) else {
            return false;
        };
        if self.current != Some(index) {
            self.current = Some(index);
            self.time = 0.0;
            self.frame = self.animations[index].first;
        }
        true
    }

    /// Shows a frame and stops animating.
    pub fn set_frame(&mut self, frame: u32) {
        self.current = None;
        self.frame = frame;
    }

    pub fn current(&self) -> Option<&str> {
        self.current.map(|i| self.animations[i].name.as_str())
    }

    pub fn update(&mut self, delta: f32) {
        let Some(animation) = self.current.map(|i| &self.animations[i]) else {
            return;
        };
        self.time += delta;
        let count = animation.last.saturating_sub(animation.first) + 1;
        let step = (self.time * animation.fps.max(0.0)) as u32;
        self.frame = animation.first
            + if animation.looping {
                step % count
            } else {
                step.min(count - 1)
            };
    }

    /// The texture region of the current frame.
    pub fn uv_rect(&self) -> [f32; 4] {
        frame_uv(self.sheet, self.frame)
    }
}

/// Texture coordinates of a frame in a sheet of `[columns, rows]` (left to right, top to bottom).
pub fn frame_uv(sheet: [u32; 2], frame: u32) -> [f32; 4] {
    let [columns, rows] = [sheet[0].max(1), sheet[1].max(1)];
    let frame = frame % (columns * rows);
    let (x, y) = (frame % columns, frame / columns);
    let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
    [
        x as f32 * w,
        y as f32 * h,
        (x + 1) as f32 * w,
        (y + 1) as f32 * h,
    ]
}

/// Advances sprite animations and updates the sprites' texture regions.
pub fn update_sprite_animations(world: &mut impl WorldView, delta: f32) {
    world
        .query::<(&mut SpriteAnimator, &mut Sprite)>()
        .par_for_each(SPRITE_CHUNK, |chunk| {
            for (animator, sprite) in chunk {
                animator.update(delta);
                sprite.uv_rect = animator.uv_rect();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::{Channel, Joint, Keyframes, MorphChannel};
    use ackee_core::math::{Quat, Vec3};
    use ackee_ecs::World;

    fn animator() -> Animator {
        // A root with a child at (0, 1, 0): the child follows the root's slides and spins.
        let skeleton = Skeleton {
            joints: vec![
                Joint {
                    name: "root".into(),
                    parent: None,
                    rest: JointPose::default(),
                },
                Joint {
                    name: "head".into(),
                    parent: Some(0),
                    rest: JointPose {
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        ..Default::default()
                    },
                },
            ],
            inverse_bind: vec![
                Mat4::IDENTITY,
                Mat4::from_translation(Vec3::new(0.0, -1.0, 0.0)),
            ],
            root: Mat4::IDENTITY,
        };
        let slide = |name: &str, x: f32| AnimationClip {
            name: name.into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 0,
                times: vec![0.0, 1.0],
                values: Keyframes::Translation(vec![Vec3::ZERO, Vec3::new(x, 0.0, 0.0)]),
                step: false,
            }],
            morph_channels: Vec::new(),
        };
        // Spin turns both joints by 1 rad about Y.
        let spin = AnimationClip {
            name: "Spin".into(),
            duration: 1.0,
            channels: (0..2)
                .map(|joint| Channel {
                    joint,
                    times: vec![0.0],
                    values: Keyframes::Rotation(vec![Quat::from_rotation_y(1.0)]),
                    step: true,
                })
                .collect(),
            morph_channels: Vec::new(),
        };
        Animator::new(
            Arc::new(skeleton),
            Arc::new(vec![slide("Left", -2.0), slide("Right", 2.0), spin]),
        )
    }

    fn x(palette: &[Mat4]) -> f32 {
        palette[0].w_axis.x
    }

    #[test]
    fn plays_loops_and_stops_clips() {
        let mut a = animator();
        assert!(!a.play("Missing", 0.0, true));
        assert!(a.play("Right", 0.0, true));
        assert!((x(&a.update(0.5)) - 1.0).abs() < 1e-5);
        assert!((x(&a.update(0.75)) - 0.5).abs() < 1e-5, "looped to 0.25");
        a.play("Right", 0.0, false);
        assert!(
            (a.time() - 0.25).abs() < 1e-5,
            "replaying the current clip continues it"
        );
        a.update(5.0);
        assert!(a.finished());
        assert!(
            (x(&a.update(0.1)) - 2.0).abs() < 1e-5,
            "held on the last frame"
        );
        a.playing = false;
        a.play("Left", 0.0, true);
        assert_eq!(a.current(), Some("Left"));
        a.speed = 2.0;
        assert!((x(&a.update(0.25)) + 1.0).abs() < 1e-5, "double speed");
    }

    #[test]
    fn cross_fades_between_clips() {
        let mut a = animator();
        a.play("Right", 0.0, true);
        a.update(0.5); // Right at +1.0
        a.play("Left", 1.0, true);
        let palette = a.update(0.25);
        // Right: 0.75 -> +1.5; Left: 0.25 -> -0.5; 25% faded towards Left.
        assert!(
            (x(&palette) - (1.5 * 0.75 + -0.5 * 0.25)).abs() < 1e-4,
            "{}",
            x(&palette)
        );
        let palette = a.update(1.0);
        assert!(
            (x(&palette) - (-0.5)).abs() < 1e-4,
            "fade finished: {}",
            x(&palette)
        );
    }

    /// The base layer slides the root while an upper layer nods the head; the head's local
    /// rotation follows the layer's weight and mask, and the root ignores it.
    #[test]
    fn layers_blend_by_weight_and_mask() {
        let mut a = animator();
        let nod = a.play_layer(0, "Right", 0.0, true);
        assert!(nod);
        let head = a.joint_index("head").unwrap();
        let mask = JointMask::subtree(a.skeleton(), head);
        let layer = a.add_layer(0.5, Some(mask));
        assert_eq!(layer, 1);
        assert!(!a.play_layer(2, "Spin", 0.0, true), "no such layer");
        assert!(a.play_layer(layer, "Spin", 0.0, true));
        a.update(0.5);
        // The mask keeps the spin off the root.
        let pose = a.pose();
        assert!(
            pose[0].rotation.abs_diff_eq(Quat::IDENTITY, 1e-6),
            "{:?}",
            pose[0]
        );
        assert!(
            (pose[0].translation.x - 1.0).abs() < 1e-5,
            "the slide still plays"
        );
        let half = Quat::IDENTITY.slerp(Quat::from_rotation_y(1.0), 0.5);
        assert!(
            pose[head].rotation.abs_diff_eq(half, 1e-5),
            "{:?}",
            pose[head]
        );
        a.set_layer_weight(layer, 1.0);
        a.update(0.0);
        assert!(
            a.pose()[head]
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(1.0), 1e-5)
        );
        assert_eq!(a.layer_current(layer), Some("Spin"));
        assert_eq!(a.current(), Some("Right"));

        // Without a mask the layer reaches the root too; stopped, it contributes nothing.
        a.set_layer_mask(layer, None);
        a.update(0.0);
        assert!(
            a.pose()[0]
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(1.0), 1e-5)
        );
        a.stop_layer(layer);
        a.update(0.0);
        assert!(a.pose()[0].rotation.abs_diff_eq(Quat::IDENTITY, 1e-6));
        assert_eq!(a.layer_current(layer), None);
        // A weight below one on the base layer blends it from the rest pose.
        a.set_layer_weight(0, 0.5);
        a.update(0.0);
        assert!((a.pose()[0].translation.x - 0.5).abs() < 1e-5);
    }

    /// Overrides replace or blend a joint's sampled pose before the palette, and the sampled
    /// pose itself stays untouched.
    #[test]
    fn overrides_reach_the_palette_not_the_pose() {
        let mut a = animator();
        a.play("Right", 0.0, true);
        a.update(0.5); // root at x = 1
        let head = a.joint_index("head").unwrap();
        let bent = JointPose {
            translation: Vec3::new(0.0, 2.0, 0.0),
            ..Default::default()
        };
        a.override_joint(head, bent, 1.0);
        assert_eq!(a.overrides()[head].map(|o| o.blend), Some(1.0));
        assert!(
            (a.pose()[head].translation.y - 1.0).abs() < 1e-6,
            "sampled pose kept"
        );
        assert!((a.final_pose()[head].translation.y - 2.0).abs() < 1e-6);
        // The head's skinning matrix moves its bind point (0, 1, 0) up by one and right by
        // one (the root's slide).
        let moved = a.palette()[head].transform_point3(Vec3::new(0.0, 1.0, 0.0));
        assert!(moved.abs_diff_eq(Vec3::new(1.0, 2.0, 0.0), 1e-5), "{moved}");

        a.override_joint(head, bent, 0.25);
        assert!(
            (a.final_pose()[head].translation.y - 1.25).abs() < 1e-6,
            "blended"
        );
        a.override_joint(head, bent, 0.0);
        assert!(
            (a.final_pose()[head].translation.y - 1.0).abs() < 1e-6,
            "zero leaves it"
        );
        a.override_joint(99, bent, 1.0);
        a.clear_override(head);
        assert!(a.overrides().iter().all(Option::is_none));
        a.override_joint(0, bent, 1.0);
        a.clear_overrides();
        assert!(a.overrides().iter().all(Option::is_none));
        // The override survives the next update until cleared.
        a.override_joint(head, bent, 1.0);
        a.update(0.1);
        assert!((a.final_pose()[head].translation.y - 2.0).abs() < 1e-6);
    }

    /// Frame updates leave fixed-step animators alone; fixed updates only touch them.
    #[test]
    fn fixed_step_animators_sample_on_fixed_updates() {
        let mut world = World::new();
        let mut frame = animator();
        frame.play("Right", 0.0, true);
        let mut fixed = animator();
        fixed.play("Right", 0.0, true);
        fixed.fixed_step = true;
        let frame = world.spawn_bundle(frame);
        let fixed = world.spawn_bundle(fixed);
        let x = |world: &World, e| world.get::<Animator>(e).unwrap().pose()[0].translation.x;

        update_animations(&mut world, 0.5);
        assert!((x(&world, frame) - 1.0).abs() < 1e-5);
        assert_eq!(x(&world, fixed), 0.0, "not sampled by the frame update");
        update_animations_fixed(&mut world, 0.25);
        assert!((x(&world, fixed) - 0.5).abs() < 1e-5);
        assert!(
            (x(&world, frame) - 1.0).abs() < 1e-5,
            "not advanced by the fixed update"
        );
    }

    /// An animator with a face: the clip's targets follow its curves, the ones it says
    /// nothing about keep the expression the character spawned with, and a cross-fade moves
    /// between two faces without either of them jumping.
    #[test]
    fn morph_weights_follow_the_clips_and_leave_the_rest_alone() {
        let skeleton = Skeleton {
            joints: vec![Joint {
                name: "head".into(),
                parent: None,
                rest: JointPose::default(),
            }],
            inverse_bind: vec![Mat4::IDENTITY],
            root: Mat4::IDENTITY,
        };
        let channel = |target: usize, peak: f32| MorphChannel {
            target,
            times: vec![0.0, 1.0],
            values: vec![0.0, peak],
            tangents: Vec::new(),
            step: false,
        };
        let face = |name: &str, channels: Vec<MorphChannel>| AnimationClip {
            name: name.into(),
            duration: 1.0,
            channels: Vec::new(),
            morph_channels: channels,
        };
        let clips = vec![
            face("Talk", vec![channel(0, 1.0)]),
            face("Smile", vec![channel(1, 0.8)]),
            face("Still", Vec::new()),
        ];
        let mut a = Animator::new(Arc::new(skeleton), Arc::new(clips));
        assert!(a.has_morph_keys());

        // Three targets: the third is the resting shape nothing keys.
        let mut weights = vec![0.0, 0.0, 0.25];
        a.play("Talk", 0.0, false);
        a.update(0.5);
        a.sample_morphs(&mut weights);
        assert!((weights[0] - 0.5).abs() < 1e-6, "{weights:?}");
        assert_eq!(weights[1], 0.0);
        assert_eq!(weights[2], 0.25, "a target no clip keys is left alone");

        // Sampling again at the same time gives the same answer: it reads the animator only.
        let repeated = {
            let mut copy = weights.clone();
            a.sample_morphs(&mut copy);
            copy
        };
        assert_eq!(repeated, weights);

        // A quarter of the way into a one-second fade to Smile: Talk is at 0.75 on its way
        // out and Smile at 0.25 on its way in, and each target is a quarter of the way from
        // where the outgoing clip puts it to where the incoming one does -- which for a
        // target the incoming clip says nothing about is zero, not where it was left.
        a.play("Smile", 1.0, false);
        a.update(0.25);
        a.sample_morphs(&mut weights);
        assert!((weights[0] - 0.75 * 0.75).abs() < 1e-5, "{weights:?}");
        assert!((weights[1] - 0.8 * 0.25 * 0.25).abs() < 1e-5, "{weights:?}");
        assert_eq!(weights[2], 0.25);
        a.update(1.0);
        a.sample_morphs(&mut weights);
        assert!(weights[0].abs() < 1e-5, "Talk faded out: {weights:?}");
        assert!((weights[1] - 0.8).abs() < 1e-5, "{weights:?}");
        assert_eq!(
            weights[2], 0.25,
            "still nobody's business but the character's"
        );

        // A layer's weight scales what it puts there, as it does for joints: the base layer
        // holds the smile and the one over it opens the jaw half way.
        let layer = a.add_layer(0.5, None);
        a.play_layer(layer, "Talk", 0.0, false);
        a.update(1.0);
        let mut weights = vec![0.0; 3];
        a.sample_morphs(&mut weights);
        assert!((weights[0] - 0.5).abs() < 1e-5, "{weights:?}");
        assert!(
            (weights[1] - 0.8).abs() < 1e-5,
            "the layer says nothing about the smile, so the base layer's stands: {weights:?}"
        );

        // And a model whose clips move joints only never asks for any of this.
        let mut slider = animator();
        slider.play("Right", 0.0, true);
        assert!(!slider.has_morph_keys());
    }

    /// The animation system writes the sampled weights into the entity's `MorphWeights`,
    /// and an entity without clips that key any keeps the weights it was given.
    #[test]
    fn the_animation_system_drives_morph_weights() {
        let skeleton = Arc::new(Skeleton {
            joints: vec![Joint {
                name: "head".into(),
                parent: None,
                rest: JointPose::default(),
            }],
            inverse_bind: vec![Mat4::IDENTITY],
            root: Mat4::IDENTITY,
        });
        let talk = AnimationClip {
            name: "Talk".into(),
            duration: 1.0,
            channels: Vec::new(),
            morph_channels: vec![MorphChannel {
                target: 0,
                times: vec![0.0, 1.0],
                values: vec![0.0, 1.0],
                tangents: Vec::new(),
                step: false,
            }],
        };
        let mut face = Animator::new(skeleton.clone(), Arc::new(vec![talk]));
        face.play("Talk", 0.0, false);
        let mut quiet = animator();
        quiet.play("Right", 0.0, true);

        let mut world = World::new();
        let face = world.spawn_bundle((
            face,
            MorphWeights {
                weights: vec![0.0, 0.4],
            },
        ));
        let quiet = world.spawn_bundle((
            quiet,
            MorphWeights {
                weights: vec![0.4, 0.4],
            },
        ));
        update_animations(&mut world, 0.5);
        let weights = |world: &World, e| world.get::<MorphWeights>(e).unwrap().weights.clone();
        let driven = weights(&world, face);
        assert!((driven[0] - 0.5).abs() < 1e-6, "{driven:?}");
        assert_eq!(driven[1], 0.4, "the shape the clip says nothing about");
        assert_eq!(weights(&world, quiet), vec![0.4, 0.4]);
    }

    #[test]
    fn sprite_sheets_animate_frames() {
        assert_eq!(frame_uv([4, 2], 5), [0.25, 0.5, 0.5, 1.0]);
        let mut sprite = SpriteAnimator::new(
            [4, 2],
            0,
            vec![
                SpriteAnimationDesc {
                    name: "Run".into(),
                    first: 4,
                    last: 7,
                    fps: 10.0,
                    looping: true,
                },
                SpriteAnimationDesc {
                    name: "Die".into(),
                    first: 1,
                    last: 3,
                    fps: 10.0,
                    looping: false,
                },
            ],
        );
        assert!(sprite.play("Run"));
        sprite.update(0.25);
        assert_eq!(sprite.frame, 6);
        sprite.update(0.2);
        assert_eq!(sprite.frame, 4, "looped");
        sprite.play("Die");
        sprite.update(10.0);
        assert_eq!(sprite.frame, 3, "held on the last frame");
        sprite.set_frame(2);
        sprite.update(1.0);
        assert_eq!((sprite.frame, sprite.current()), (2, None));
    }
}
