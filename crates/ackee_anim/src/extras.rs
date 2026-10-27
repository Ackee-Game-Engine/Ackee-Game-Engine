//! The smaller items of Phase 80f, each a correction or a lookup the pose nodes and the engine
//! build on:
//!
//! - **Distance matching** ([`TravelCurve`]): a start or stop clip played by how far the
//!   character has gone or has left to go rather than by time, so a stop lands its feet where
//!   the character actually stops.
//! - **Orientation warping** ([`orientation_warp`]): the hips turned towards where the
//!   character moves and the spine turned back by as much, so a strafe made of a forward run
//!   has its legs along the movement and its chest on the aim.
//! - **Slope warping** ([`slope_warp`]): the feet put on a slope's plane under them, the
//!   pelvis lowered so the downhill leg reaches, and the feet turned to the slope.
//! - **Warping to targets** ([`warp_step`]): a clip's remaining root travel bent and scaled so
//!   it ends on a target -- a vault on the ledge, a takedown on the victim.
//! - **Corrective shapes driven by poses** ([`CorrectiveShape`]): a morph target whose weight
//!   rises as a joint nears a pose (an elbow bent, a shoulder raised), to fix what skinning
//!   alone collapses.
//! - **Linked layers** ([`LinkedLayers`]): named sets of clip substitutions a game links and
//!   unlinks at run time (a rifle's idle and walk over the unarmed ones), which the engine
//!   applies to the clips a graph asks for.
//! - **Aim offsets** are a pose node ([`crate::PoseExpr::AimOffset`]): single-frame poses
//!   placed by yaw and pitch, blended, and added over the source relative to a centre pose.
//!
//! All plain `f32` in a fixed order, as the rest of the crate is.

use std::collections::BTreeMap;

use ackee_asset::animation::{AnimationClip, JointPose, Skeleton};
use glam::{EulerRot, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::ik::{ModelPose, TwoBoneChain, write_rotations};

/// How far a clip's root has travelled on the ground, sampled through the clip.
#[derive(Debug, Clone, PartialEq)]
pub struct TravelCurve {
    times: Vec<f32>,
    /// Ground distance from the clip's start, never decreasing.
    distances: Vec<f32>,
}

impl TravelCurve {
    /// The root's travel through `clip`, `rate` samples a second.
    pub fn of(skeleton: &Skeleton, clip: &AnimationClip, root: usize, rate: f32) -> Self {
        let rate = rate.max(1.0);
        let duration = clip.duration.max(0.0);
        let samples = ((duration * rate).ceil() as usize).max(1) + 1;
        let mut times = Vec::with_capacity(samples);
        let mut distances = Vec::with_capacity(samples);
        let mut last: Option<Vec2> = None;
        let mut total = 0.0f32;
        for i in 0..samples {
            let time = (i as f32 / rate).min(duration);
            let mut pose = skeleton.rest_pose();
            clip.sample(time, &mut pose);
            let at = pose
                .get(root)
                .map_or(Vec2::ZERO, |j| Vec2::new(j.translation.x, j.translation.z));
            if let Some(last) = last {
                total += at.distance(last);
            }
            last = Some(at);
            times.push(time);
            distances.push(total);
        }
        Self { times, distances }
    }

    /// How far the root goes over the whole clip.
    pub fn total(&self) -> f32 {
        self.distances.last().copied().unwrap_or(0.0)
    }

    /// The time at which the root has travelled `distance` (a start clip: how far the
    /// character has come), clamped to the clip.
    pub fn time_at_distance(&self, distance: f32) -> f32 {
        let d = &self.distances;
        if d.is_empty() {
            return 0.0;
        }
        if distance <= d[0] {
            return self.times[0];
        }
        let i = d.partition_point(|&x| x < distance);
        if i >= d.len() {
            return *self.times.last().unwrap_or(&0.0);
        }
        let (d0, d1) = (d[i - 1], d[i]);
        let (t0, t1) = (self.times[i - 1], self.times[i]);
        if d1 - d0 <= 1e-7 {
            return t0;
        }
        t0 + (t1 - t0) * (distance - d0) / (d1 - d0)
    }

    /// The time at which the root has `remaining` left to travel (a stop clip: how far the
    /// character is from where it will stand).
    pub fn time_with_remaining(&self, remaining: f32) -> f32 {
        self.time_at_distance(self.total() - remaining.max(0.0))
    }
}

/// Turns the hips about the model's up axis by `angle` (radians) and the joints of `spine`
/// (parents first, from the hips' child up) back by as much between them, so what is below
/// the hips faces `angle` away and the top of the spine faces where it did. Blended in by
/// `weight`.
pub fn orientation_warp(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    hips: usize,
    spine: &[usize],
    angle: f32,
    weight: f32,
) {
    if weight <= 0.0 || angle == 0.0 || hips >= pose.len() {
        return;
    }
    let model = ModelPose::new(skeleton, pose);
    let mut joints = Vec::with_capacity(spine.len() + 1);
    joints.push((
        hips,
        (Quat::from_rotation_y(angle) * model.rotations[hips]).normalize(),
    ));
    let n = spine.len().max(1) as f32;
    for (k, &joint) in spine.iter().enumerate() {
        // What is still turned at this joint: all of it at the hips, none at the top.
        let left = angle * (1.0 - (k + 1) as f32 / n);
        joints.push((
            joint,
            (Quat::from_rotation_y(left) * model.rotations[joint]).normalize(),
        ));
    }
    write_rotations(skeleton, pose, &model, &joints, weight);
}

/// Puts each leg's foot on the plane through the model's origin with `normal` (model space,
/// up-ish), keeping its height above the ground; lowers `pelvis` so the leg that has to reach
/// furthest down can; and turns the feet to the slope. Blended in by `weight`.
pub fn slope_warp(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    pelvis: usize,
    legs: &[TwoBoneChain],
    normal: Vec3,
    weight: f32,
) {
    let Some(normal) = normal.try_normalize().filter(|n| n.y > 0.1) else {
        return;
    };
    if weight <= 0.0 || pelvis >= pose.len() || legs.is_empty() {
        return;
    }
    let weight = weight.min(1.0);
    let model = ModelPose::new(skeleton, pose);
    let height = |p: Vec3| -(normal.x * p.x + normal.z * p.z) / normal.y;
    let offsets: Vec<f32> = legs
        .iter()
        .map(|leg| height(model.positions[leg.end]) * weight)
        .collect();
    let drop = offsets.iter().copied().fold(0.0f32, f32::min);
    if drop < 0.0 {
        // Lowered in the pelvis's parent space, so the whole body goes down with it.
        let parent = skeleton.joints[pelvis]
            .parent
            .map_or(skeleton.root, |p| skeleton.global_poses(pose)[p]);
        let local = parent
            .inverse()
            .transform_vector3(Vec3::new(0.0, drop, 0.0));
        pose[pelvis].translation += local;
    }
    let tilt = Quat::IDENTITY.slerp(Quat::from_rotation_arc(Vec3::Y, normal), weight);
    for (leg, offset) in legs.iter().zip(offsets) {
        let foot = model.positions[leg.end];
        let target = foot + Vec3::new(0.0, offset, 0.0);
        let rotation = (tilt * model.rotations[leg.end]).normalize();
        limb_ik(skeleton, pose, *leg, target, Some(rotation));
    }
}

/// Two-bone IK that stays exact for a limb standing straight: [`crate::ik::two_bone_ik`]
/// takes its bend plane from the limb's own bend, which for a straight leg is rounding noise
/// and bends it short. Here a limb straighter than a hundredth of a degree bends in the plane
/// its end's own forward (its local Z) makes with it, so a straight leg folds forwards or back
/// as it would. `end_rotation` sets the end joint's model rotation.
pub(crate) fn limb_ik(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    chain: TwoBoneChain,
    target: Vec3,
    end_rotation: Option<Quat>,
) {
    let model = ModelPose::new(skeleton, pose);
    let (a, b, c) = (
        model.positions[chain.root],
        model.positions[chain.mid],
        model.positions[chain.end],
    );
    let (upper, lower) = ((b - a).length(), (c - b).length());
    let span = c - a;
    if upper < 1e-6 || lower < 1e-6 || span.length() < 1e-6 {
        return;
    }
    let reach = (target - a)
        .length()
        .clamp((upper - lower).abs() + 1e-5, upper + lower - 1e-5);
    let cross = span.cross(b - a);
    let axis = if cross.length() > 2e-4 * span.length() * upper {
        cross.normalize()
    } else {
        let forward = model.rotations[chain.end] * Vec3::Z;
        span.cross(forward)
            .try_normalize()
            .unwrap_or_else(|| span.any_orthonormal_vector())
    };
    let angle = |u: Vec3, v: Vec3| {
        u.normalize_or_zero()
            .dot(v.normalize_or_zero())
            .clamp(-1.0, 1.0)
            .acos()
    };
    let cosine_rule = |opposite: f32, s1: f32, s2: f32| {
        ((s1 * s1 + s2 * s2 - opposite * opposite) / (2.0 * s1 * s2))
            .clamp(-1.0, 1.0)
            .acos()
    };
    let root_bend =
        Quat::from_axis_angle(axis, cosine_rule(lower, upper, reach) - angle(span, b - a));
    let mid_bend =
        Quat::from_axis_angle(axis, cosine_rule(reach, upper, lower) - angle(a - b, c - b));
    let swing = match (span.try_normalize(), (target - a).try_normalize()) {
        (Some(from), Some(to)) => Quat::from_rotation_arc(from, to),
        _ => Quat::IDENTITY,
    };
    let root_turn = swing * root_bend;
    let root = root_turn * model.rotations[chain.root];
    let mid = root_turn * mid_bend * model.rotations[chain.mid];
    let end = end_rotation.unwrap_or(model.rotations[chain.end]);
    write_rotations(
        skeleton,
        pose,
        &model,
        &[(chain.root, root), (chain.mid, mid), (chain.end, end)],
        1.0,
    );
}

/// One tick's root step of a clip being warped to a target: the clip still means to travel
/// `remaining` (on the ground, the character's space) before the warp ends, and the target is
/// `wanted` away. The step is turned and scaled on the ground by what turns and scales
/// `remaining` onto `wanted`, and its rise by the ratio of their rises; so the steps left add
/// up to `wanted` exactly, and a warp to where the clip was going anyway changes nothing.
pub fn warp_step(step: Vec3, remaining: Vec3, wanted: Vec3) -> Vec3 {
    let (r, w) = (
        Vec2::new(remaining.x, remaining.z),
        Vec2::new(wanted.x, wanted.z),
    );
    let flat = Vec2::new(step.x, step.z);
    let ground = if r.length_squared() > 1e-10 {
        // As complex numbers: w / r turns and scales r onto w.
        let denominator = r.length_squared();
        let factor = Vec2::new(r.dot(w), r.x * w.y - r.y * w.x) / denominator;
        Vec2::new(
            flat.x * factor.x - flat.y * factor.y,
            flat.x * factor.y + flat.y * factor.x,
        )
    } else {
        // The clip goes nowhere: the step is a share of the way, by its time share.
        flat
    };
    let rise = if remaining.y.abs() > 1e-6 {
        step.y * wanted.y / remaining.y
    } else {
        step.y
    };
    Vec3::new(ground.x, rise, ground.y)
}

/// A morph target driven by how near a joint is to a pose (`*.character.ron`'s
/// `correctives`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectiveShape {
    /// The morph target, by name.
    pub morph: String,
    pub joint: String,
    /// The pose: the joint's local rotation from rest, degrees about X, then Y, then Z.
    pub pose: [f32; 3],
    /// Degrees away from the pose at which the shape is gone; it is full at the pose.
    pub radius: f32,
}

impl CorrectiveShape {
    /// The shape's weight for `pose`: 1 at the pose, falling smoothly to 0 at `radius`
    /// degrees from it. Zero for a joint the skeleton has not got.
    pub fn weight(&self, skeleton: &Skeleton, pose: &[JointPose]) -> f32 {
        let Some(joint) = skeleton.joint_index(&self.joint) else {
            return 0.0;
        };
        let (Some(local), rest) = (pose.get(joint), skeleton.joints[joint].rest) else {
            return 0.0;
        };
        let [x, y, z] = self.pose.map(f32::to_radians);
        let wanted = (rest.rotation * Quat::from_euler(EulerRot::XYZ, x, y, z)).normalize();
        let dot = wanted.dot(local.rotation).abs().min(1.0);
        let angle = 2.0 * dot.acos();
        let radius = self.radius.to_radians().max(1e-4);
        let t = (1.0 - angle / radius).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Weights for a model's morph targets from its corrective shapes: each shape's weight on the
/// morph it names, the largest where two drive one. `morph_names` is the model's list.
pub fn corrective_weights(
    shapes: &[CorrectiveShape],
    skeleton: &Skeleton,
    pose: &[JointPose],
    morph_names: &[String],
) -> Vec<(usize, f32)> {
    let mut out: BTreeMap<usize, f32> = BTreeMap::new();
    for shape in shapes {
        let Some(index) = morph_names.iter().position(|n| *n == shape.morph) else {
            continue;
        };
        let weight = shape.weight(skeleton, pose);
        let slot = out.entry(index).or_insert(0.0);
        *slot = slot.max(weight);
    }
    out.into_iter().collect()
}

/// Named sets of clip substitutions, linked and unlinked at run time; the last linked that
/// names a clip wins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LinkedLayers {
    layers: Vec<(String, BTreeMap<String, String>)>,
}

impl LinkedLayers {
    /// Links a layer, replacing one of the same name (which then counts as linked last).
    pub fn link(&mut self, name: &str, clips: BTreeMap<String, String>) {
        self.unlink(name);
        self.layers.push((name.to_owned(), clips));
    }

    /// Unlinks a layer; whether it was linked.
    pub fn unlink(&mut self, name: &str) -> bool {
        let before = self.layers.len();
        self.layers.retain(|(n, _)| n != name);
        self.layers.len() != before
    }

    /// The layers linked, oldest first.
    pub fn names(&self) -> Vec<&str> {
        self.layers.iter().map(|(n, _)| n.as_str()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// The clip to play for `clip`.
    pub fn resolve<'a>(&'a self, clip: &'a str) -> &'a str {
        self.layers
            .iter()
            .rev()
            .find_map(|(_, map)| map.get(clip).map(String::as_str))
            .unwrap_or(clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::{Channel, Joint, Keyframes};

    #[test]
    fn distance_matching_finds_the_time_for_a_distance() {
        let skeleton = Skeleton {
            joints: vec![Joint {
                name: "root".into(),
                parent: None,
                rest: JointPose::default(),
            }],
            ..Default::default()
        };
        // Decelerating to a stop: 2 m over a second, most of it early.
        let times: Vec<f32> = (0..=10).map(|i| i as f32 / 10.0).collect();
        let values = times
            .iter()
            .map(|t| Vec3::new(0.0, 0.0, 2.0 * (1.0 - (1.0 - t) * (1.0 - t))))
            .collect();
        let clip = AnimationClip {
            name: "Stop".into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 0,
                times,
                values: Keyframes::Translation(values),
                step: false,
            }],
            morph_channels: Vec::new(),
        };
        let curve = TravelCurve::of(&skeleton, &clip, 0, 60.0);
        assert!((curve.total() - 2.0).abs() < 1e-4);
        assert!(curve.time_with_remaining(0.0) > 0.999);
        assert!(curve.time_with_remaining(5.0) == 0.0);
        let half = curve.time_at_distance(1.0);
        assert!((half - 0.2929).abs() < 0.01, "{half}");
        assert!((curve.time_with_remaining(1.0) - half).abs() < 1e-5);
    }

    #[test]
    fn a_warped_path_ends_on_the_target() {
        // A clip that would go 2 m straight ahead in 10 steps, warped to a point 1 m to the
        // side and 3 m ahead.
        let step = Vec3::new(0.0, 0.0, 0.2);
        let wanted = Vec3::new(1.0, 0.0, 3.0);
        let mut at = Vec3::ZERO;
        for i in 0..10 {
            let remaining = Vec3::new(0.0, 0.0, 2.0 - 0.2 * i as f32);
            at += warp_step(step, remaining, wanted - at);
        }
        assert!(at.distance(wanted) < 1e-4, "{at}");
        // Warping to where it was going anyway changes nothing.
        let same = warp_step(step, Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, 2.0));
        assert!(same.distance(step) < 1e-6);
    }

    #[test]
    fn linked_layers_substitute_the_last_linked_first() {
        let mut layers = LinkedLayers::default();
        assert_eq!(layers.resolve("Idle"), "Idle");
        layers.link("Rifle", [("Idle".into(), "RifleIdle".into())].into());
        layers.link(
            "Wounded",
            [
                ("Idle".into(), "HurtIdle".into()),
                ("Walk".into(), "Limp".into()),
            ]
            .into(),
        );
        assert_eq!(layers.resolve("Idle"), "HurtIdle");
        assert_eq!(layers.resolve("Walk"), "Limp");
        assert!(layers.unlink("Wounded"));
        assert_eq!(layers.resolve("Idle"), "RifleIdle");
        assert!(!layers.unlink("Wounded"));
        assert_eq!(layers.names(), ["Rifle"]);
    }
}
