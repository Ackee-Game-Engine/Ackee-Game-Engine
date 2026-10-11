//! The rig nodes' solvers besides full-body IK (Phase 65b): spline IK for tails and spines,
//! aiming one joint's axis at a point, and the parent, point, orient and copy constraints.
//!
//! Like [`crate::ik`], each takes the pose the graph produced and corrects it in the character's
//! model space, blended in by a weight. Each is closed-form, so the same pose gives the same bits.

use ackee_asset::animation::{JointPose, Skeleton};
use glam::{Mat4, Quat, Vec3};

use crate::ik::{LookAtJoint, ModelPose, look_at, write_rotations};

/// What a constraint makes of its joint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConstraintKind {
    /// Follows the target joint as a child would: position and rotation, keeping the offset
    /// between the two in the rest pose.
    Parent,
    /// Sits where the target joint is.
    Point,
    /// Turns as the target joint is turned, in model space.
    Orient,
    /// Takes the target joint's local rotation and scale: a twist joint copying the wrist.
    Copy,
}

impl ConstraintKind {
    /// Every kind, as the graph node's setting lists them.
    pub const ALL: [ConstraintKind; 4] = [
        ConstraintKind::Parent,
        ConstraintKind::Point,
        ConstraintKind::Orient,
        ConstraintKind::Copy,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ConstraintKind::Parent => "Parent",
            ConstraintKind::Point => "Point",
            ConstraintKind::Orient => "Orient",
            ConstraintKind::Copy => "Copy",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The joints from `root` down to `tip`, parents first, or `None` when `tip` is not below
/// `root`.
pub fn chain_between(skeleton: &Skeleton, root: usize, tip: usize) -> Option<Vec<usize>> {
    let mut chain = vec![tip];
    let mut at = tip;
    while at != root {
        at = skeleton.joints.get(at)?.parent?;
        chain.push(at);
        if chain.len() > skeleton.joints.len() {
            return None;
        }
    }
    chain.reverse();
    Some(chain)
}

fn bezier(p: [Vec3; 4], t: f32) -> Vec3 {
    let u = 1.0 - t;
    p[0] * (u * u * u) + p[1] * (3.0 * u * u * t) + p[2] * (3.0 * u * t * t) + p[3] * (t * t * t)
}

/// How finely the curve is measured.
const SPLINE_STEPS: usize = 64;

/// The most FABRIK passes spline IK makes to put the tip on its target; it stops sooner once
/// the tip is within [`SPLINE_TIP_TOLERANCE`].
const SPLINE_PASSES: usize = 64;

/// How close spline IK puts the tip to a target in reach, metres.
pub const SPLINE_TIP_TOLERANCE: f32 = 1.0e-4;

/// Lays a chain (base first, each the parent of the next) along a curve from its base to
/// `target`: a tail that curls to a point, a spine that bends to a reach. The curve leaves the
/// base the way the first bone points and arrives the way the last bone pointed, turned
/// towards the target, so the chain bends evenly rather than kinking at one joint. Bones keep
/// their lengths; a target beyond the chain's length straightens it towards the target.
pub fn spline_ik(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    chain: &[usize],
    target: Vec3,
    weight: f32,
) {
    if chain.len() < 2 || weight <= 0.0 || !target.is_finite() {
        return;
    }
    let model = ModelPose::new(skeleton, pose);
    let points: Vec<Vec3> = chain.iter().map(|&j| model.positions[j]).collect();
    let lengths: Vec<f32> = points.windows(2).map(|p| p[0].distance(p[1])).collect();
    let total: f32 = lengths.iter().sum();
    if total < 1e-6 {
        return;
    }
    let base = points[0];
    let last = points.len() - 1;
    let to_target = target - base;
    let distance = to_target.length();
    let mut solved = points.clone();
    if distance >= total * 0.999 || distance < 1e-6 {
        let direction = to_target.normalize_or_zero();
        for i in 1..=last {
            solved[i] = solved[i - 1] + direction * lengths[i - 1];
        }
    } else {
        let start = (points[1] - points[0]).normalize_or_zero();
        let swing = match (
            (points[last] - base).try_normalize(),
            to_target.try_normalize(),
        ) {
            (Some(from), Some(to)) => Quat::from_rotation_arc(from, to),
            _ => Quat::IDENTITY,
        };
        let end = swing * (points[last] - points[last - 1]).normalize_or_zero();
        let handle = distance / 3.0;
        let curve = [base, base + start * handle, target - end * handle, target];
        // Measured once, then walked by arc length: each joint at its share of the chain.
        let mut samples = Vec::with_capacity(SPLINE_STEPS + 1);
        let mut along = Vec::with_capacity(SPLINE_STEPS + 1);
        let mut length = 0.0;
        let mut previous = base;
        for step in 0..=SPLINE_STEPS {
            let point = bezier(curve, step as f32 / SPLINE_STEPS as f32);
            length += point.distance(previous);
            previous = point;
            samples.push(point);
            along.push(length);
        }
        let mut walked = 0.0;
        let mut sample = 0;
        for i in 1..=last {
            walked += lengths[i - 1];
            let wanted = walked / total * length;
            while sample + 1 < along.len() && along[sample + 1] < wanted {
                sample += 1;
            }
            let next = (sample + 1).min(along.len() - 1);
            let span = (along[next] - along[sample]).max(1e-9);
            let t = ((wanted - along[sample]) / span).clamp(0.0, 1.0);
            let on_curve = samples[sample].lerp(samples[next], t);
            // The curve is shorter than the chain where it bends, so each bone keeps its
            // length by pointing at its place on the curve.
            let direction = (on_curve - solved[i - 1]).normalize_or_zero();
            solved[i] = solved[i - 1] + direction * lengths[i - 1];
        }
        // The curve is shorter than the chain where it bends, so the tip falls short of the
        // target: passes of FABRIK from the curve's shape close the gap and keep the bend, until
        // the tip is within a tenth of a millimetre.
        for _ in 0..SPLINE_PASSES {
            solved[last] = target;
            for i in (0..last).rev() {
                let direction = (solved[i] - solved[i + 1]).normalize_or_zero();
                solved[i] = solved[i + 1] + direction * lengths[i];
            }
            solved[0] = base;
            for i in 1..=last {
                let direction = (solved[i] - solved[i - 1]).normalize_or_zero();
                solved[i] = solved[i - 1] + direction * lengths[i - 1];
            }
            if solved[last].distance(target) < SPLINE_TIP_TOLERANCE {
                break;
            }
        }
    }
    positions_to_rotations(skeleton, pose, &model, chain, &points, &solved, weight);
}

/// Turns each joint of `chain` so its bone points from its solved position to the next's.
fn positions_to_rotations(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    model: &ModelPose,
    chain: &[usize],
    before: &[Vec3],
    after: &[Vec3],
    weight: f32,
) {
    let mut carried = Quat::IDENTITY;
    let mut solved = Vec::with_capacity(chain.len());
    for i in 0..chain.len() - 1 {
        let old = (before[i + 1] - before[i]).normalize_or_zero();
        let new = (after[i + 1] - after[i]).normalize_or_zero();
        let turn = Quat::from_rotation_arc(carried * old, new);
        carried = turn * carried;
        solved.push((chain[i], (carried * model.rotations[chain[i]]).normalize()));
    }
    write_rotations(skeleton, pose, model, &solved, weight);
}

/// Turns `joint` so its `axis` (in its own space) points at `target`: a turret's barrel, a
/// head's forward, a hand's palm.
pub fn aim(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    joint: usize,
    axis: Vec3,
    target: Vec3,
    weight: f32,
) {
    let Some(axis) = axis.try_normalize() else {
        return;
    };
    if !target.is_finite() {
        return;
    }
    let link = LookAtJoint {
        joint,
        share: 1.0,
        limit: std::f32::consts::PI,
    };
    look_at(skeleton, pose, &[link], axis, target, weight);
}

/// The model-space transform of a joint's parent (the skeleton's root for a root joint).
fn parent_matrix(globals: &[Mat4], skeleton: &Skeleton, joint: usize) -> Mat4 {
    match skeleton.joints[joint].parent {
        Some(parent) => globals[parent],
        None => skeleton.root,
    }
}

/// Moves `joint` to a model-space position, by `weight` of the way.
fn place(skeleton: &Skeleton, pose: &mut [JointPose], joint: usize, position: Vec3, weight: f32) {
    let globals = skeleton.global_poses(pose);
    let parent = parent_matrix(&globals, skeleton, joint);
    let local = parent.inverse().transform_point3(position);
    pose[joint].translation = pose[joint].translation.lerp(local, weight);
}

/// Holds `joint` to `target` (both joint indices) as `kind` says, by `weight` of the way.
pub fn constrain(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    kind: ConstraintKind,
    joint: usize,
    target: usize,
    weight: f32,
) {
    let weight = weight.clamp(0.0, 1.0);
    if weight <= 0.0 || joint == target || joint >= pose.len() || target >= pose.len() {
        return;
    }
    match kind {
        ConstraintKind::Point => {
            let at = ModelPose::new(skeleton, pose).positions[target];
            place(skeleton, pose, joint, at, weight);
        }
        ConstraintKind::Orient => {
            let model = ModelPose::new(skeleton, pose);
            let rotation = model.rotations[target];
            write_rotations(skeleton, pose, &model, &[(joint, rotation)], weight);
        }
        ConstraintKind::Parent => {
            let rest = skeleton.global_poses(&skeleton.rest_pose());
            let offset = rest[target].inverse() * rest[joint];
            let globals = skeleton.global_poses(pose);
            let (_, rotation, position) =
                (globals[target] * offset).to_scale_rotation_translation();
            place(skeleton, pose, joint, position, weight);
            let model = ModelPose::new(skeleton, pose);
            write_rotations(skeleton, pose, &model, &[(joint, rotation)], weight);
        }
        ConstraintKind::Copy => {
            let from = pose[target];
            let mut rotation = from.rotation;
            if pose[joint].rotation.dot(rotation) < 0.0 {
                rotation = -rotation;
            }
            pose[joint].rotation = pose[joint].rotation.slerp(rotation, weight).normalize();
            pose[joint].scale = pose[joint].scale.lerp(from.scale, weight);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    /// A tail: five bones of 0.2 m along +Z from the origin.
    fn tail() -> Skeleton {
        let joints = (0..6usize)
            .map(|index| Joint {
                name: format!("tail{index}"),
                parent: index.checked_sub(1),
                rest: JointPose {
                    translation: if index == 0 {
                        Vec3::ZERO
                    } else {
                        Vec3::new(0.0, 0.0, 0.2)
                    },
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            })
            .collect();
        Skeleton {
            joints,
            inverse_bind: Vec::new(),
            root: Mat4::IDENTITY,
        }
    }

    fn positions(skeleton: &Skeleton, pose: &[JointPose]) -> Vec<Vec3> {
        ModelPose::new(skeleton, pose).positions
    }

    #[test]
    fn a_spline_curls_the_tail_to_its_target_and_keeps_the_bones() {
        let skeleton = tail();
        let mut pose = skeleton.rest_pose();
        let chain = chain_between(&skeleton, 0, 5).unwrap();
        assert_eq!(chain, vec![0, 1, 2, 3, 4, 5]);
        let target = Vec3::new(0.4, 0.0, 0.6);
        spline_ik(&skeleton, &mut pose, &chain, target, 1.0);
        let at = positions(&skeleton, &pose);
        for pair in at.windows(2) {
            assert!(
                (pair[0].distance(pair[1]) - 0.2).abs() < 1e-4,
                "bones keep their length"
            );
        }
        assert!(
            at[5].distance(target) < 1e-3,
            "the tip ends on the target, to a millimetre: {} is {} m off",
            at[5],
            at[5].distance(target)
        );
        // Evenly: no joint takes the whole bend.
        let bends: Vec<f32> = (1..5)
            .map(|i| {
                (at[i] - at[i - 1])
                    .normalize()
                    .angle_between((at[i + 1] - at[i]).normalize())
            })
            .collect();
        let most = bends.iter().cloned().fold(0.0, f32::max);
        let sum: f32 = bends.iter().sum();
        assert!(most < sum * 0.6, "the bend is spread: {bends:?}");
    }

    #[test]
    fn a_spline_out_of_reach_points_the_tail_at_it() {
        let skeleton = tail();
        let mut pose = skeleton.rest_pose();
        let chain = chain_between(&skeleton, 0, 5).unwrap();
        spline_ik(&skeleton, &mut pose, &chain, Vec3::new(5.0, 0.0, 0.0), 1.0);
        let at = positions(&skeleton, &pose);
        assert!(
            (at[5] - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-3,
            "{}",
            at[5]
        );
    }

    #[test]
    fn aim_points_the_axis_at_the_target() {
        let skeleton = tail();
        let mut pose = skeleton.rest_pose();
        let target = Vec3::new(1.0, 1.0, 0.2);
        aim(&skeleton, &mut pose, 1, Vec3::Z, target, 1.0);
        let model = ModelPose::new(&skeleton, &pose);
        let facing = model.rotations[1] * Vec3::Z;
        let wanted = (target - model.positions[1]).normalize();
        assert!(facing.angle_between(wanted) < 1e-3);
    }

    #[test]
    fn constraints_do_what_they_say() {
        let skeleton = tail();
        let mut bent = skeleton.rest_pose();
        bent[1].rotation = Quat::from_rotation_y(0.7);
        bent[3].rotation = Quat::from_rotation_x(-0.4);

        let mut point = bent.clone();
        constrain(&skeleton, &mut point, ConstraintKind::Point, 5, 2, 1.0);
        let at = positions(&skeleton, &point);
        assert!(at[5].distance(at[2]) < 1e-5);

        let mut orient = bent.clone();
        constrain(&skeleton, &mut orient, ConstraintKind::Orient, 4, 1, 1.0);
        let model = ModelPose::new(&skeleton, &orient);
        // The same rotation to within rounding (an angle this small is lost in `acos`).
        assert!(model.rotations[4].dot(model.rotations[1]).abs() > 1.0 - 1e-6);

        let mut parent = bent.clone();
        constrain(&skeleton, &mut parent, ConstraintKind::Parent, 5, 1, 1.0);
        let globals = skeleton.global_poses(&parent);
        let rest = skeleton.global_poses(&skeleton.rest_pose());
        let offset = globals[1].inverse() * globals[5];
        let rest_offset = rest[1].inverse() * rest[5];
        assert!(
            offset.abs_diff_eq(rest_offset, 1e-4),
            "{offset} vs {rest_offset}"
        );

        let mut copy = bent.clone();
        constrain(&skeleton, &mut copy, ConstraintKind::Copy, 2, 3, 1.0);
        assert!(copy[2].rotation.angle_between(bent[3].rotation) < 1e-5);

        let mut none = bent.clone();
        constrain(&skeleton, &mut none, ConstraintKind::Point, 5, 2, 0.0);
        assert_eq!(none, bent);
        for kind in ConstraintKind::ALL {
            assert_eq!(ConstraintKind::parse(kind.name()), Some(kind));
        }
    }
}
