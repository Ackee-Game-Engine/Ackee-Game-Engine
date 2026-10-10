//! Inverse kinematics and procedural motion, as operations on a pose.
//!
//! Each solver takes the pose an animation produced and corrects it: a leg bent so the foot
//! meets the ground that is actually there, a head turned to what the character is looking
//! at, an arm reaching a handle, a ponytail lagging behind the head. They work in the
//! character's model space and write local rotations back, so they compose with everything
//! else that edits a pose, and they run after animation and before the ragdoll's drive.
//!
//! The solvers assume the chain's joints are not scaled (a scaled parent above the chain is
//! fine). All of them are closed-form or iterate a fixed number of times, and the springs
//! step by the tick alone, so replays repeat.

use ackee_asset::animation::{JointPose, Skeleton};
use glam::{Mat4, Quat, Vec3};

/// Model-space rotation and position of every joint for `pose`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPose {
    pub rotations: Vec<Quat>,
    pub positions: Vec<Vec3>,
}

impl ModelPose {
    pub fn new(skeleton: &Skeleton, pose: &[JointPose]) -> Self {
        let globals = skeleton.global_poses(pose);
        Self {
            rotations: globals
                .iter()
                .map(|m| m.to_scale_rotation_translation().1)
                .collect(),
            positions: globals
                .iter()
                .map(|m| m.transform_point3(Vec3::ZERO))
                .collect(),
        }
    }
}

fn rotation_of(matrix: &Mat4) -> Quat {
    matrix.to_scale_rotation_translation().1
}

/// Sets the model-space rotations of `joints` (listed parents first), writing the local
/// rotations that produce them, blended in by `weight`.
pub(crate) fn write_rotations(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    model: &ModelPose,
    joints: &[(usize, Quat)],
    weight: f32,
) {
    let mut solved = model.rotations.clone();
    for &(joint, rotation) in joints {
        solved[joint] = rotation;
    }
    for &(joint, rotation) in joints {
        let parent = skeleton.joints[joint]
            .parent
            .map_or_else(|| rotation_of(&skeleton.root), |p| solved[p]);
        let local = (parent.inverse() * rotation).normalize();
        let current = pose[joint].rotation;
        let local = if current.dot(local) < 0.0 {
            -local
        } else {
            local
        };
        pose[joint].rotation = current.slerp(local, weight.clamp(0.0, 1.0)).normalize();
    }
}

/// A two-bone chain: a shoulder, elbow and wrist, or a hip, knee and ankle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneChain {
    pub root: usize,
    pub mid: usize,
    pub end: usize,
}

/// Bends a two-bone chain so its end reaches `target` (model space). `pole` is a point the
/// middle joint bends towards -- in front of a knee, behind an elbow; without one the limb
/// keeps the plane it was animated in. `end_rotation` sets the end joint's model-space
/// rotation (a foot flat on a slope); `None` keeps the one it had. A target out of reach
/// straightens the limb towards it.
pub fn two_bone_ik(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    chain: TwoBoneChain,
    target: Vec3,
    pole: Option<Vec3>,
    end_rotation: Option<Quat>,
    weight: f32,
) {
    if weight <= 0.0 {
        return;
    }
    let model = ModelPose::new(skeleton, pose);
    let (a, b, c) = (
        model.positions[chain.root],
        model.positions[chain.mid],
        model.positions[chain.end],
    );
    let (upper, lower) = ((b - a).length(), (c - b).length());
    if upper < 1e-6 || lower < 1e-6 {
        return;
    }
    let reach = (target - a)
        .length()
        .clamp((upper - lower).abs() + 1e-5, upper + lower - 1e-5);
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
    // The plane the limb bends in: its own, or towards the pole when it is straight.
    let bend_axis = (c - a)
        .cross(b - a)
        .try_normalize()
        .or_else(|| pole.and_then(|p| (c - a).cross(p - a).try_normalize()))
        .unwrap_or_else(|| (c - a).any_orthonormal_vector());
    let root_bend = Quat::from_axis_angle(
        bend_axis,
        cosine_rule(lower, upper, reach) - angle(c - a, b - a),
    );
    let mid_bend = Quat::from_axis_angle(
        bend_axis,
        cosine_rule(reach, upper, lower) - angle(a - b, c - b),
    );
    // After the bend the end sits at distance `reach` along the old root-to-end line.
    let swing = match ((c - a).try_normalize(), (target - a).try_normalize()) {
        (Some(from), Some(to)) => Quat::from_rotation_arc(from, to),
        _ => Quat::IDENTITY,
    };
    let mut root_turn = swing * root_bend;
    if let (Some(pole), Some(axis)) = (pole, (target - a).try_normalize()) {
        // Roll about the root-to-target line until the middle joint faces the pole.
        let knee = a + root_turn * (b - a);
        let flat = |v: Vec3| (v - axis * v.dot(axis)).try_normalize();
        if let (Some(from), Some(to)) = (flat(knee - a), flat(pole - a)) {
            let roll = from.cross(to).dot(axis).atan2(from.dot(to));
            root_turn = Quat::from_axis_angle(axis, roll) * root_turn;
        }
    }
    let root = root_turn * model.rotations[chain.root];
    let mid = root_turn * mid_bend * model.rotations[chain.mid];
    let end = end_rotation.unwrap_or(model.rotations[chain.end]);
    write_rotations(
        skeleton,
        pose,
        &model,
        &[(chain.root, root), (chain.mid, mid), (chain.end, end)],
        weight,
    );
}

/// Reaches `target` with a chain of any length (FABRIK): a spine and arm leaning to a
/// handle. `chain` lists joints from the base to the tip, each the parent of the next.
pub fn reach(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    chain: &[usize],
    target: Vec3,
    iterations: usize,
    weight: f32,
) {
    if chain.len() < 2 || weight <= 0.0 {
        return;
    }
    let model = ModelPose::new(skeleton, pose);
    let mut points: Vec<Vec3> = chain.iter().map(|&j| model.positions[j]).collect();
    let lengths: Vec<f32> = points.windows(2).map(|p| p[0].distance(p[1])).collect();
    let base = points[0];
    let total: f32 = lengths.iter().sum();
    let last = points.len() - 1;
    if base.distance(target) >= total {
        // Out of reach: a straight line towards the target.
        let direction = (target - base).normalize_or_zero();
        for i in 1..=last {
            points[i] = points[i - 1] + direction * lengths[i - 1];
        }
    } else {
        for _ in 0..iterations.max(1) {
            points[last] = target;
            for i in (0..last).rev() {
                let direction = (points[i] - points[i + 1]).normalize_or_zero();
                points[i] = points[i + 1] + direction * lengths[i];
            }
            points[0] = base;
            for i in 1..=last {
                let direction = (points[i] - points[i - 1]).normalize_or_zero();
                points[i] = points[i - 1] + direction * lengths[i - 1];
            }
            if points[last].distance_squared(target) < 1e-10 {
                break;
            }
        }
    }
    // Positions back to rotations: each joint turns its bone from where it pointed to where
    // it now points, carrying the joints after it along.
    let mut carried = Quat::IDENTITY;
    let mut solved = Vec::with_capacity(last);
    for i in 0..last {
        let old = (model.positions[chain[i + 1]] - model.positions[chain[i]]).normalize_or_zero();
        let new = (points[i + 1] - points[i]).normalize_or_zero();
        let turn = Quat::from_rotation_arc(carried * old, new);
        carried = turn * carried;
        solved.push((chain[i], (carried * model.rotations[chain[i]]).normalize()));
    }
    write_rotations(skeleton, pose, &model, &solved, weight);
}

/// One joint of a look-at chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LookAtJoint {
    pub joint: usize,
    /// How much of the remaining turn this joint takes: 0.2 for a chest, 1 for the head.
    pub share: f32,
    /// The furthest this joint turns from where the animation left it, in radians.
    pub limit: f32,
}

/// Turns a chain (chest, neck, head -- or one eye) so that the last joint's `forward` axis
/// (in that joint's own space) points at `target`. Each joint takes its share and no joint
/// passes its limit, so a target behind the character turns the head as far as a neck goes
/// and no further.
pub fn look_at(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    chain: &[LookAtJoint],
    forward: Vec3,
    target: Vec3,
    weight: f32,
) {
    let Some(last) = chain.last() else { return };
    if weight <= 0.0 {
        return;
    }
    for link in chain {
        // Recomputed per joint: each turn moves everything after it.
        let model = ModelPose::new(skeleton, pose);
        let eye = model.positions[last.joint];
        let facing = model.rotations[last.joint] * forward;
        let (Some(from), Some(to)) = (facing.try_normalize(), (target - eye).try_normalize())
        else {
            return;
        };
        let (axis, angle) = Quat::from_rotation_arc(from, to).to_axis_angle();
        let angle = (angle * link.share.clamp(0.0, 1.0)).min(link.limit.max(0.0));
        let turned = Quat::from_axis_angle(axis, angle) * model.rotations[link.joint];
        write_rotations(skeleton, pose, &model, &[(link.joint, turned)], weight);
    }
}

/// The model-space rotation that lays a foot on ground with `normal`, given the rotation
/// the animation gave it: the smallest turn that takes the character's up to the normal,
/// held to `max_angle` so a foot on a cliff edge does not fold over.
pub fn align_to_ground(animated: Quat, normal: Vec3, max_angle: f32) -> Quat {
    let Some(normal) = normal.try_normalize() else {
        return animated;
    };
    let (axis, angle) = Quat::from_rotation_arc(Vec3::Y, normal).to_axis_angle();
    Quat::from_axis_angle(axis, angle.min(max_angle.max(0.0))) * animated
}

/// The ground a foot's ball rests on, for [`toe_roll`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToePlane {
    /// A point of the ground under the ball, in model space.
    pub point: Vec3,
    /// The ground's normal, in model space.
    pub normal: Vec3,
    /// How far the ball joint sits above the sole when the foot is flat, metres.
    pub ball_height: f32,
}

/// Rolls a foot onto its ball: where the ball joint (`toes`) is above its ground — the heel is
/// higher than the ground under the toes, on the edge of a step or with the heel lifted — the
/// foot pivots down about the ankle the leg has placed until the ball meets its ground, and the
/// toes bend back by as much so that they keep the rotation they had, lying flat. The roll is
/// at most `max_angle` and scaled by `weight`; the angle rolled is returned.
///
/// Nothing happens where the ball is already at or below its ground: the ankle's own alignment
/// to the ground handles a foot whose toes would sink. Joints between the ankle and the ball
/// turn with the foot.
pub fn toe_roll(
    skeleton: &Skeleton,
    pose: &mut [JointPose],
    ankle: usize,
    toes: usize,
    ground: ToePlane,
    max_angle: f32,
    weight: f32,
) -> f32 {
    if weight <= 0.0 || max_angle <= 0.0 {
        return 0.0;
    }
    let Some(normal) = ground.normal.try_normalize() else {
        return 0.0;
    };
    let model = ModelPose::new(skeleton, pose);
    let (a, b) = (model.positions[ankle], model.positions[toes]);
    let foot = b - a;
    let length = foot.length();
    let along = foot.dot(normal);
    let flat = foot - normal * along;
    let reach = flat.length();
    if length < 1e-6 || reach < 1e-6 {
        return 0.0;
    }
    // The ball's height above the ground's plane, measured from the ankle, now and wanted.
    let ankle_height = (a - ground.point).dot(normal);
    let wanted = ground.ball_height - ankle_height;
    if along <= wanted {
        return 0.0;
    }
    let now = along.atan2(reach);
    let then = (wanted / length).clamp(-1.0, 1.0).asin();
    let angle = (now - then).clamp(0.0, max_angle) * weight.min(1.0);
    if angle <= 0.0 {
        return 0.0;
    }
    // About the axis that takes the foot's forward towards the ground.
    let axis = normal.cross(flat / reach).normalize();
    let turn = Quat::from_axis_angle(axis, angle);
    // The joints from the ankle down to the ball turn with the foot; the ball keeps its
    // rotation, which is the toes bending back by the roll.
    let mut chain = vec![(toes, model.rotations[toes])];
    let mut joint = skeleton.joints[toes].parent;
    while let Some(j) = joint {
        chain.push((j, (turn * model.rotations[j]).normalize()));
        if j == ankle {
            break;
        }
        joint = skeleton.joints[j].parent;
    }
    if chain.last().map(|(j, _)| *j) != Some(ankle) {
        return 0.0;
    }
    chain.reverse();
    write_rotations(skeleton, pose, &model, &chain, 1.0);
    angle
}

/// How far the pelvis drops so that the lower foot's leg can reach its ground: the largest
/// of the feet's drops below the animated height, never upwards and never below the limit.
pub fn pelvis_offset(foot_offsets: &[f32], max_drop: f32) -> f32 {
    foot_offsets
        .iter()
        .fold(0.0f32, |lowest, &offset| lowest.min(offset))
        .max(-max_drop.abs())
}

/// A chain of joints that lags and swings: a ponytail, an antenna, a pouch on a belt.
#[derive(Debug, Clone, PartialEq)]
pub struct SpringChain {
    /// From the first swinging joint to the last; each the parent of the next.
    pub joints: Vec<usize>,
    /// How hard a bone is pulled back to its animated direction (0 to 1 per tick at 60 Hz).
    pub stiffness: f32,
    /// How much of its velocity a bone loses per tick at 60 Hz (0 to 1).
    pub damping: f32,
    /// World-space acceleration, metres per second squared.
    pub gravity: Vec3,
    /// The world-space tip of each bone, now and a tick ago.
    tips: Vec<(Vec3, Vec3)>,
}

impl SpringChain {
    pub fn new(joints: Vec<usize>, stiffness: f32, damping: f32, gravity: Vec3) -> Self {
        Self {
            joints,
            stiffness,
            damping,
            gravity,
            tips: Vec::new(),
        }
    }

    /// Forgets the motion, so the chain starts from the animated pose (after a teleport).
    pub fn reset(&mut self) {
        self.tips.clear();
    }

    /// Steps the chain by `delta` seconds and writes the swung rotations into `pose`.
    /// `world` places the character; the springs live in world space so that walking,
    /// turning and falling all move them. A bone's tip is its child's joint; the last
    /// joint of the chain swings nothing and only follows.
    pub fn step(&mut self, skeleton: &Skeleton, pose: &mut [JointPose], world: Mat4, delta: f32) {
        if self.joints.len() < 2 || delta <= 0.0 {
            return;
        }
        let bones = self.joints.len() - 1;
        let world_rotation = rotation_of(&world);
        // Per-tick factors are given at 60 Hz; scale them to this tick.
        let ticks = delta * 60.0;
        let keep = (1.0 - self.damping.clamp(0.0, 1.0)).powf(ticks);
        let pull = 1.0 - (1.0 - self.stiffness.clamp(0.0, 1.0)).powf(ticks);
        for bone in 0..bones {
            let model = ModelPose::new(skeleton, pose);
            let (joint, child) = (self.joints[bone], self.joints[bone + 1]);
            let origin = world.transform_point3(model.positions[joint]);
            let animated = world.transform_point3(model.positions[child]);
            let length = origin.distance(animated);
            if length < 1e-6 {
                continue;
            }
            if self.tips.len() <= bone {
                self.tips.push((animated, animated));
            }
            let (current, previous) = self.tips[bone];
            let mut next = current + (current - previous) * keep + self.gravity * delta * delta;
            next += (animated - next) * pull;
            // The bone does not stretch.
            let direction = (next - origin).try_normalize().unwrap_or(Vec3::NEG_Y);
            next = origin + direction * length;
            self.tips[bone] = (next, current);

            let from = (animated - origin) / length;
            let turn = Quat::from_rotation_arc(from, direction);
            // World-space turn into model space.
            let turn = world_rotation.inverse() * turn * world_rotation;
            let swung = (turn * model.rotations[joint]).normalize();
            write_rotations(skeleton, pose, &model, &[(joint, swung)], 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    /// A straight chain of `count` joints along +X, 0.4 m apart, hanging off a root at
    /// (0, 1, 0).
    fn chain(count: usize) -> Skeleton {
        let joints = (0..count)
            .map(|i| Joint {
                name: format!("j{i}"),
                parent: i.checked_sub(1),
                rest: JointPose {
                    translation: if i == 0 {
                        Vec3::new(0.0, 1.0, 0.0)
                    } else {
                        Vec3::new(0.4, 0.0, 0.0)
                    },
                    // Bone frames that are not the model's axes, as real rigs have.
                    rotation: if i == 0 {
                        Quat::from_rotation_x(0.7)
                    } else {
                        Quat::IDENTITY
                    },
                    scale: Vec3::ONE,
                },
            })
            .collect();
        Skeleton {
            joints,
            inverse_bind: vec![Mat4::IDENTITY; count],
            root: Mat4::from_rotation_y(0.3),
        }
    }

    fn tip(skeleton: &Skeleton, pose: &[JointPose], joint: usize) -> Vec3 {
        ModelPose::new(skeleton, pose).positions[joint]
    }

    #[test]
    fn two_bone_ik_reaches_its_target_within_a_millimetre_and_bends_to_the_pole() {
        let skeleton = chain(3);
        let limb = TwoBoneChain {
            root: 0,
            mid: 1,
            end: 2,
        };
        let shoulder = tip(&skeleton, &skeleton.rest_pose(), 0);
        for target in [
            Vec3::new(0.3, 0.2, 0.1),
            Vec3::new(-0.2, 0.5, -0.4),
            Vec3::new(0.0, -0.6, 0.2),
            Vec3::new(0.1, 0.1, 0.05),
        ] {
            for pole in [None, Some(shoulder + Vec3::new(0.0, 0.0, 5.0))] {
                let mut pose = skeleton.rest_pose();
                let target = shoulder + target;
                two_bone_ik(&skeleton, &mut pose, limb, target, pole, None, 1.0);
                let reached = tip(&skeleton, &pose, 2);
                assert!(reached.distance(target) < 1e-3, "{reached} vs {target}");
                // Bones keep their lengths.
                let elbow = tip(&skeleton, &pose, 1);
                assert!((elbow.distance(shoulder) - 0.4).abs() < 1e-4);
                if let Some(pole) = pole {
                    let line = (target - shoulder).normalize();
                    let flat = |v: Vec3| v - line * v.dot(line);
                    let side = flat(elbow - shoulder).normalize();
                    assert!(
                        side.dot(flat(pole - shoulder).normalize()) > 0.999,
                        "bent to the pole"
                    );
                }
            }
        }
        // Out of reach: straight at it, and no NaNs.
        let mut pose = skeleton.rest_pose();
        let far = shoulder + Vec3::new(0.0, 3.0, 0.0);
        two_bone_ik(&skeleton, &mut pose, limb, far, None, None, 1.0);
        let reached = tip(&skeleton, &pose, 2);
        assert!((reached - shoulder).normalize().dot(Vec3::Y) > 0.999);
        assert!((reached.distance(shoulder) - 0.8).abs() < 1e-3);
        // Half weight goes part of the way; zero weight changes nothing.
        let mut half = skeleton.rest_pose();
        let target = shoulder + Vec3::new(0.3, 0.2, 0.1);
        two_bone_ik(&skeleton, &mut half, limb, target, None, None, 0.5);
        let rest_distance = tip(&skeleton, &skeleton.rest_pose(), 2).distance(target);
        let half_distance = tip(&skeleton, &half, 2).distance(target);
        assert!(half_distance > 1e-3 && half_distance < rest_distance);
    }

    #[test]
    fn a_long_chain_reaches_and_a_foot_lies_on_a_slope() {
        let skeleton = chain(6);
        let mut pose = skeleton.rest_pose();
        let base = tip(&skeleton, &pose, 0);
        let target = base + Vec3::new(0.9, 0.8, -0.5);
        reach(&skeleton, &mut pose, &[0, 1, 2, 3, 4, 5], target, 24, 1.0);
        assert!(tip(&skeleton, &pose, 5).distance(target) < 1e-3);
        for joint in 1..6 {
            let length = tip(&skeleton, &pose, joint).distance(tip(&skeleton, &pose, joint - 1));
            assert!((length - 0.4).abs() < 1e-4, "bone {joint} is {length}");
        }

        let slope = Vec3::new(0.0, 1.0, 0.5).normalize();
        let foot = align_to_ground(Quat::from_rotation_y(0.4), slope, 1.0);
        assert!((foot * Quat::from_rotation_y(0.4).inverse() * Vec3::Y).dot(slope) > 0.9999);
        let steep = align_to_ground(Quat::IDENTITY, Vec3::X, 0.5);
        assert!(
            ((steep * Vec3::Y).angle_between(Vec3::Y) - 0.5).abs() < 1e-5,
            "held to the limit"
        );
        assert_eq!(pelvis_offset(&[-0.05, -0.2, 0.1], 0.15), -0.15);
        assert_eq!(pelvis_offset(&[0.05], 0.15), 0.0);
    }

    #[test]
    fn a_look_at_shares_the_turn_and_stays_within_its_limits() {
        let skeleton = chain(3);
        let links = [
            LookAtJoint {
                joint: 1,
                share: 0.3,
                limit: 0.3,
            },
            LookAtJoint {
                joint: 2,
                share: 1.0,
                limit: 0.6,
            },
        ];
        let rest = ModelPose::new(&skeleton, &skeleton.rest_pose());
        let head = rest.positions[2];
        let facing = |pose: &[JointPose]| ModelPose::new(&skeleton, pose).rotations[2] * Vec3::X;

        // A target a little to the side: the head ends up facing it.
        let near = head + rest.rotations[2] * Vec3::new(1.0, 0.3, 0.0);
        let mut pose = skeleton.rest_pose();
        look_at(&skeleton, &mut pose, &links, Vec3::X, near, 1.0);
        let head_now = ModelPose::new(&skeleton, &pose).positions[2];
        assert!(facing(&pose).angle_between(near - head_now) < 0.02);

        // A target straight behind: every joint stops at its limit.
        let behind = head - rest.rotations[2] * Vec3::X * 3.0 + Vec3::new(0.0, 0.01, 0.0);
        let mut pose = skeleton.rest_pose();
        look_at(&skeleton, &mut pose, &links, Vec3::X, behind, 1.0);
        let turned = ModelPose::new(&skeleton, &pose);
        let neck_turn = (turned.rotations[1] * rest.rotations[1].inverse())
            .to_axis_angle()
            .1;
        assert!(neck_turn <= 0.3 + 1e-4, "{neck_turn}");
        let total = facing(&pose).angle_between(rest.rotations[2] * Vec3::X);
        assert!(total <= 0.9 + 1e-3 && total > 0.8, "{total}");
    }

    /// A leg standing straight down from (0, 1, 0): hip, knee, ankle at y = 0.1, and the ball of
    /// the foot 5 cm under the ankle and 12 cm in front of it (-Z).
    fn leg() -> Skeleton {
        let joint = |name: &str, parent: Option<usize>, translation: Vec3| Joint {
            name: name.into(),
            parent,
            rest: JointPose {
                translation,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        };
        Skeleton {
            joints: vec![
                joint("hip", None, Vec3::new(0.0, 1.0, 0.0)),
                joint("knee", Some(0), Vec3::new(0.0, -0.45, 0.0)),
                joint("ankle", Some(1), Vec3::new(0.0, -0.45, 0.0)),
                joint("ball", Some(2), Vec3::new(0.0, -0.05, -0.12)),
            ],
            inverse_bind: vec![Mat4::IDENTITY; 4],
            root: Mat4::IDENTITY,
        }
    }

    #[test]
    fn a_foot_rolls_onto_its_ball_off_a_step_and_no_further_than_its_limit() {
        let skeleton = leg();
        let rest = ModelPose::new(&skeleton, &skeleton.rest_pose());
        // The sole is 8 cm under the ankle, so the ball sits 3 cm above it.
        let ball_height = rest.positions[3].y - (rest.positions[2].y - 0.08);
        assert!((ball_height - 0.03).abs() < 1e-6);
        let sole = rest.positions[2].y - 0.08;
        let plane = |drop: f32| ToePlane {
            point: Vec3::new(0.0, sole - drop, -0.12),
            normal: Vec3::Y,
            ball_height,
        };
        let height_above = |pose: &[JointPose], drop: f32| {
            ModelPose::new(&skeleton, pose).positions[3].y - (sole - drop)
        };

        // Flat ground: the ball is on it already, and nothing moves.
        let mut pose = skeleton.rest_pose();
        assert_eq!(
            toe_roll(&skeleton, &mut pose, 2, 3, plane(0.0), 0.6, 1.0),
            0.0
        );
        assert_eq!(pose, skeleton.rest_pose());
        // Ground that rises under the toes is not a roll either.
        assert_eq!(
            toe_roll(&skeleton, &mut pose, 2, 3, plane(-0.02), 0.6, 1.0),
            0.0
        );
        assert_eq!(pose, skeleton.rest_pose());

        // The heel on a step and the ball over a 3 cm drop: the foot pivots about the ankle
        // until the ball is on the lower ground, and the toes stay as they were, flat.
        let mut pose = skeleton.rest_pose();
        let angle = toe_roll(&skeleton, &mut pose, 2, 3, plane(0.03), 0.6, 1.0);
        assert!(angle > 0.1 && angle < 0.6, "{angle}");
        let rolled = ModelPose::new(&skeleton, &pose);
        assert!(
            (height_above(&pose, 0.03) - ball_height).abs() < 1e-4,
            "the ball is on its ground: {}",
            height_above(&pose, 0.03)
        );
        assert!(rolled.positions[2].distance(rest.positions[2]) < 1e-6);
        assert!(
            rolled.rotations[3].angle_between(rest.rotations[3]) < 1e-4,
            "the toes keep their rotation"
        );
        let foot_turn = rolled.rotations[2].angle_between(rest.rotations[2]);
        assert!(
            (foot_turn - angle).abs() < 1e-4,
            "{foot_turn} against {angle}"
        );
        // Pitched toes-down: the ball went down and stayed in front of the ankle.
        assert!(rolled.positions[3].y < rest.positions[3].y);
        assert!(rolled.positions[3].z < rest.positions[2].z);

        // A 30 cm drop would fold the foot over: it stops at its limit.
        let mut pose = skeleton.rest_pose();
        let angle = toe_roll(&skeleton, &mut pose, 2, 3, plane(0.3), 0.6, 1.0);
        assert!((angle - 0.6).abs() < 1e-6, "{angle}");
        let rolled = ModelPose::new(&skeleton, &pose);
        let bend = (rolled.rotations[2].inverse() * rolled.rotations[3])
            .angle_between(rest.rotations[2].inverse() * rest.rotations[3]);
        assert!(bend <= 0.6 + 1e-4, "the toes bend {bend}");
        assert!(
            height_above(&pose, 0.3) > ball_height,
            "short of the ground"
        );

        // Half weight, half the roll; no weight, none.
        let mut pose = skeleton.rest_pose();
        let half = toe_roll(&skeleton, &mut pose, 2, 3, plane(0.3), 0.6, 0.5);
        assert!((half - 0.3).abs() < 1e-6, "{half}");
        let mut pose = skeleton.rest_pose();
        assert_eq!(
            toe_roll(&skeleton, &mut pose, 2, 3, plane(0.3), 0.6, 0.0),
            0.0
        );
        assert_eq!(pose, skeleton.rest_pose());
    }

    #[test]
    fn springs_lag_settle_hang_and_repeat() {
        let skeleton = chain(4);
        let run = |steps: usize| {
            let mut spring = SpringChain::new(vec![1, 2, 3], 0.08, 0.1, Vec3::new(0.0, -9.81, 0.0));
            let mut poses = Vec::new();
            for step in 0..steps {
                let mut pose = skeleton.rest_pose();
                // The character slides along +Z for the first half second.
                let z = (step.min(30) as f32) * 0.05;
                let world = Mat4::from_translation(Vec3::new(0.0, 0.0, z));
                spring.step(&skeleton, &mut pose, world, 1.0 / 60.0);
                poses.push(pose);
            }
            poses
        };
        let poses = run(600);
        let rest_tip = tip(&skeleton, &skeleton.rest_pose(), 3);
        let moving = tip(&skeleton, &poses[20], 3);
        assert!(
            moving.z < rest_tip.z - 0.01,
            "the tail trails behind: {moving}"
        );
        let settled = tip(&skeleton, &poses[599], 3);
        assert!(
            settled.y < rest_tip.y - 0.01,
            "and hangs under gravity: {settled}"
        );
        assert!(
            settled.distance(tip(&skeleton, &poses[598], 3)) < 1e-4,
            "stable after 600 ticks"
        );
        assert!(poses.iter().flatten().all(|j| j.rotation.is_finite()));
        assert_eq!(run(600), poses, "bit for bit");
    }
}
