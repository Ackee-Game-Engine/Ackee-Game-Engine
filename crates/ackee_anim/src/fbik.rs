//! Full-body inverse kinematics (Phase 65a): a humanoid reaching, bracing and carrying, solved
//! over the whole skeleton rather than one limb at a time.
//!
//! A [`FullBodyRig`] is the humanoid's hips, its torso up to the head, and its arms and legs,
//! found from the joints' humanoid roles. Gameplay (or an animation graph's Full Body IK node)
//! gives it **effectors**: where the hips, head, hands and feet should be, in the character's
//! model space, each with an optional rotation and a weight. An effector can also be a **pin**,
//! which holds that joint where the animation put it, so a character reaching for a shelf
//! keeps its feet planted.
//!
//! The solve corrects the animated pose in three steps:
//!
//! 1. **The body moves.** A hand that cannot reach its target from where the shoulders are
//!    drags the hips towards it (by [`FullBodyRig::body_pull`]), and a hips effector puts the
//!    hips where it says. Feet that are pinned or targeted hold the body back: the hips go no
//!    further than the legs reach.
//! 2. **The torso bends.** The spine and neck turn, joint by joint from the top down, to put the
//!    head on its effector, or to lean the shoulders towards hands still out of reach (by
//!    [`FullBodyRig::lean`]). A shoulder joint shrugs towards a hand that is nearly out of reach.
//! 3. **The limbs reach.** Each arm and leg with an effector is bent onto it by
//!    [`two_bone_ik`], keeping the plane the animation bent it in, so elbows and knees never
//!    flip.
//!
//! Steps 2 and 3 repeat ([`FullBodyRig::iterations`]), since a bending spine moves the
//! shoulders. Every joint the solve turns has [`JointSettings`]:
//!
//! - its **stiffness** (0 to 1), the share of each turn of the spine, neck and shoulders it
//!   declines, so a stiff lower back leaves the bending to the chest;
//! - its **limit**, the furthest it may turn from where the animation left it.
//!
//! Arms and legs are solved exactly, so their stiffness does nothing, but their limits still
//! hold.
//!
//! Everything iterates a fixed number of times over joints in a fixed order. The same pose and
//! effectors give the same bits on every machine.

use std::collections::BTreeMap;
use std::f32::consts::PI;

use ackee_asset::animation::{JointPose, Skeleton};
use glam::{Mat4, Quat, Vec3};

use crate::humanoid::{HumanoidRole, Side};
use crate::ik::{ModelPose, TwoBoneChain, two_bone_ik, write_rotations};
use crate::retarget::RetargetProfile;

/// A joint the full-body solver puts somewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effector {
    Hips,
    Head,
    LeftHand,
    RightHand,
    LeftFoot,
    RightFoot,
}

impl Effector {
    /// Every effector, in the order they are solved and reported.
    pub const ALL: [Effector; 6] = [
        Effector::Hips,
        Effector::Head,
        Effector::LeftHand,
        Effector::RightHand,
        Effector::LeftFoot,
        Effector::RightFoot,
    ];

    /// The name gameplay uses: `hips`, `head`, `left_hand`, `right_hand`, `left_foot` or
    /// `right_foot`.
    pub fn name(self) -> &'static str {
        match self {
            Effector::Hips => "hips",
            Effector::Head => "head",
            Effector::LeftHand => "left_hand",
            Effector::RightHand => "right_hand",
            Effector::LeftFoot => "left_foot",
            Effector::RightFoot => "right_foot",
        }
    }

    /// The effector named `name`, as [`Effector::name`] spells it.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }
}

/// Where an effector should be, in the character's model space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Goal {
    pub position: Vec3,
    /// The joint's model-space rotation as well, or `None` to leave it as it was turned.
    pub rotation: Option<Quat>,
    /// How far from the animation towards the goal: 0 leaves the joint, 1 puts it there.
    pub weight: f32,
}

/// What gameplay asked of one effector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EffectorGoal {
    /// Put the joint at a position.
    Target(Goal),
    /// Hold the joint where the animation put it, with this weight.
    Pin { weight: f32 },
}

/// How one joint takes part in a solve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointSettings {
    /// The share of each turn the joint declines, 0 to 1.
    pub stiffness: f32,
    /// The furthest the joint turns from where the animation left it, radians. π is no limit.
    pub max_angle: f32,
}

impl Default for JointSettings {
    fn default() -> Self {
        Self {
            stiffness: 0.0,
            max_angle: PI,
        }
    }
}

/// An arm or a leg: its root, middle and end joints, and for an arm the shoulder (clavicle)
/// above it if the skeleton has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limb {
    pub shoulder: Option<usize>,
    pub upper: usize,
    pub lower: usize,
    pub end: usize,
}

impl Limb {
    fn chain(&self) -> TwoBoneChain {
        TwoBoneChain {
            root: self.upper,
            mid: self.lower,
            end: self.end,
        }
    }

    /// How far the limb reaches from its root, straightened.
    fn reach(&self, model: &ModelPose) -> f32 {
        model.positions[self.upper].distance(model.positions[self.lower])
            + model.positions[self.lower].distance(model.positions[self.end])
    }
}

/// A target as the solve uses it: where, the rotation, and the weight it was given.
type Target = (Vec3, Option<Quat>, f32);

/// The humanoid a full-body solve works on.
#[derive(Debug, Clone, PartialEq)]
pub struct FullBodyRig {
    pub hips: usize,
    /// From the hips' child up to the head, each the parent of the next.
    pub torso: Vec<usize>,
    /// Left, then right.
    pub arms: [Option<Limb>; 2],
    pub legs: [Option<Limb>; 2],
    /// Joints' stiffness and limits; a joint not listed has the defaults.
    pub joints: BTreeMap<usize, JointSettings>,
    /// Times the torso and limbs are solved in turn.
    pub iterations: usize,
    /// How much of the distance a hand cannot reach the hips move to close, 0 to 1.
    pub body_pull: f32,
    /// How much of the distance the hands still cannot reach the torso leans to close, each
    /// iteration, 0 to 1.
    pub lean: f32,
}

/// The defaults [`FullBodyRig::detect`] gives: a lower back stiffer than the chest, a neck
/// that turns less than the spine, and shoulders that only shrug.
const SPINE: JointSettings = JointSettings {
    stiffness: 0.5,
    max_angle: 0.6,
};
const NECK: JointSettings = JointSettings {
    stiffness: 0.6,
    max_angle: 0.9,
};
const SHOULDER: JointSettings = JointSettings {
    stiffness: 0.7,
    max_angle: 0.45,
};

fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

impl FullBodyRig {
    /// The rig a skeleton's humanoid roles make: hips, a torso from the hips to the head, and
    /// whichever arms and legs have all three joints, each below the one before (directly, or
    /// across a twist bone). `None` for a skeleton without hips and a head above them.
    pub fn detect(skeleton: &Skeleton) -> Option<Self> {
        let profile = RetargetProfile::detect(skeleton);
        let joint = |role: HumanoidRole| {
            profile
                .roles
                .get(&role.to_string())
                .and_then(|name| skeleton.joint_index(name))
        };
        let parent = |joint: usize| skeleton.joints.get(joint).and_then(|j| j.parent);
        // Whether `above` is `joint`'s parent, or its grandparent across a twist bone or two,
        // as MakeHuman's rig puts between a forearm and a wrist.
        let below = |joint: usize, above: usize| {
            let mut at = joint;
            for _ in 0..3 {
                match parent(at) {
                    Some(p) if p == above => return true,
                    Some(p) => at = p,
                    None => return false,
                }
            }
            false
        };
        let hips = joint(HumanoidRole::Hips)?;
        let head = joint(HumanoidRole::Head)?;
        let mut torso = vec![head];
        let mut at = head;
        loop {
            let up = parent(at)?;
            if up == hips {
                break;
            }
            if torso.len() > 16 {
                return None;
            }
            torso.push(up);
            at = up;
        }
        torso.reverse();

        let limb = |upper: HumanoidRole, lower: HumanoidRole, end: HumanoidRole| {
            let (upper, lower, end) = (joint(upper)?, joint(lower)?, joint(end)?);
            (below(lower, upper) && below(end, lower)).then_some(Limb {
                shoulder: None,
                upper,
                lower,
                end,
            })
        };
        let mut rig = Self {
            hips,
            torso,
            arms: [None, None],
            legs: [None, None],
            joints: BTreeMap::new(),
            iterations: 8,
            body_pull: 0.5,
            lean: 0.5,
        };
        for side in [Side::Left, Side::Right] {
            let index = side_index(side);
            rig.arms[index] = limb(
                HumanoidRole::UpperArm(side),
                HumanoidRole::LowerArm(side),
                HumanoidRole::Hand(side),
            )
            .map(|mut arm| {
                arm.shoulder = joint(HumanoidRole::Shoulder(side))
                    .filter(|&shoulder| below(arm.upper, shoulder));
                arm
            });
            rig.legs[index] = limb(
                HumanoidRole::UpperLeg(side),
                HumanoidRole::LowerLeg(side),
                HumanoidRole::Foot(side),
            );
        }
        let count = rig.torso.len();
        for (index, &joint) in rig.torso.iter().enumerate() {
            // The head is the end; the joint below it is the neck when there is one.
            if index + 1 == count {
                continue;
            }
            let neck = index + 2 == count && count > 2;
            rig.joints.insert(joint, if neck { NECK } else { SPINE });
        }
        for arm in rig.arms.iter().flatten() {
            if let Some(shoulder) = arm.shoulder {
                rig.joints.insert(shoulder, SHOULDER);
            }
        }
        Some(rig)
    }

    /// The joint an effector moves, if the rig has it.
    pub fn joint(&self, effector: Effector) -> Option<usize> {
        match effector {
            Effector::Hips => Some(self.hips),
            Effector::Head => self.torso.last().copied(),
            Effector::LeftHand => self.arms[0].map(|l| l.end),
            Effector::RightHand => self.arms[1].map(|l| l.end),
            Effector::LeftFoot => self.legs[0].map(|l| l.end),
            Effector::RightFoot => self.legs[1].map(|l| l.end),
        }
    }

    /// A joint's stiffness and limit.
    pub fn settings(&self, joint: usize) -> JointSettings {
        self.joints.get(&joint).copied().unwrap_or_default()
    }

    /// Every joint the solve may turn or move, in a fixed order: the hips, the torso, then
    /// each arm (shoulder first) and each leg.
    pub fn solved_joints(&self) -> Vec<usize> {
        let mut joints = vec![self.hips];
        joints.extend(&self.torso);
        for limb in self.arms.iter().chain(&self.legs).flatten() {
            joints.extend(limb.shoulder);
            joints.extend([limb.upper, limb.lower, limb.end]);
        }
        joints
    }

    /// Corrects `pose` towards `goals` (model space). Returns how far each effector that took
    /// part ended from its target, metres: zero where it was reached.
    pub fn solve(
        &self,
        skeleton: &Skeleton,
        pose: &mut [JointPose],
        goals: &BTreeMap<Effector, EffectorGoal>,
    ) -> BTreeMap<Effector, f32> {
        let animated: Vec<JointPose> = pose.to_vec();
        let start = ModelPose::new(skeleton, pose);
        let mut targets: BTreeMap<Effector, Target> = BTreeMap::new();
        for (&effector, goal) in goals {
            let Some(joint) = self.joint(effector) else {
                continue;
            };
            let (position, rotation, weight) = match *goal {
                EffectorGoal::Target(goal) => (goal.position, goal.rotation, goal.weight),
                EffectorGoal::Pin { weight } => {
                    (start.positions[joint], Some(start.rotations[joint]), weight)
                }
            };
            let weight = if weight.is_finite() {
                weight.clamp(0.0, 1.0)
            } else {
                0.0
            };
            if weight <= 0.0 || !position.is_finite() {
                continue;
            }
            let at = start.positions[joint].lerp(position, weight);
            let turned = rotation.filter(|r| r.is_finite()).map(|r| {
                let from = start.rotations[joint];
                let r = if from.dot(r) < 0.0 { -r } else { r };
                from.slerp(r.normalize(), weight).normalize()
            });
            targets.insert(effector, (at, turned, weight));
        }
        if targets.is_empty() {
            return BTreeMap::new();
        }

        self.move_body(skeleton, pose, &start, &targets);
        for _ in 0..self.iterations.max(1) {
            self.bend_torso(skeleton, pose, &animated, &targets);
            self.reach_limbs(skeleton, pose, &animated, &targets);
            if self
                .errors(skeleton, pose, &targets)
                .values()
                .all(|&e| e < 1e-4)
            {
                break;
            }
        }
        self.errors(skeleton, pose, &targets)
    }

    fn errors(
        &self,
        skeleton: &Skeleton,
        pose: &[JointPose],
        targets: &BTreeMap<Effector, Target>,
    ) -> BTreeMap<Effector, f32> {
        let model = ModelPose::new(skeleton, pose);
        targets
            .iter()
            .filter_map(|(&effector, &(target, _, _))| {
                let joint = self.joint(effector)?;
                Some((effector, model.positions[joint].distance(target)))
            })
            .collect()
    }

    /// Step 1: the hips go where a hips effector says, or towards hands that cannot reach,
    /// and no further than planted feet allow.
    fn move_body(
        &self,
        skeleton: &Skeleton,
        pose: &mut [JointPose],
        start: &ModelPose,
        targets: &BTreeMap<Effector, Target>,
    ) {
        let hands = [Effector::LeftHand, Effector::RightHand];
        let mut pull = Vec3::ZERO;
        let mut reaching = 0;
        for (arm, effector) in self.arms.iter().zip(hands) {
            let (Some(arm), Some(&(target, _, _))) = (arm, targets.get(&effector)) else {
                continue;
            };
            reaching += 1;
            pull += beyond(start.positions[arm.upper], arm.reach(start), target);
        }
        let mut offset = if reaching > 0 {
            pull / reaching as f32 * self.body_pull.clamp(0.0, 1.0)
        } else {
            Vec3::ZERO
        };
        if let Some(&(target, _, weight)) = targets.get(&Effector::Hips) {
            offset = offset * (1.0 - weight) + (target - start.positions[self.hips]);
        }
        // A foot with an effector holds the body up: the hips go no further from it than the
        // leg reaches, a little short of straight.
        let feet = [Effector::LeftFoot, Effector::RightFoot];
        for _ in 0..4 {
            for (leg, effector) in self.legs.iter().zip(feet) {
                let (Some(leg), Some(&(target, _, _))) = (leg, targets.get(&effector)) else {
                    continue;
                };
                let root = start.positions[leg.upper] + offset;
                offset += beyond(root, leg.reach(start) * 0.999, target);
            }
        }
        if offset.length_squared() > 0.0 && offset.is_finite() {
            let parent = parent_matrix(skeleton, pose, self.hips);
            pose[self.hips].translation += parent.inverse().transform_vector3(offset);
        }
        if let Some(&(_, Some(rotation), _)) = targets.get(&Effector::Hips) {
            let model = ModelPose::new(skeleton, pose);
            write_rotations(skeleton, pose, &model, &[(self.hips, rotation)], 1.0);
        }
    }

    /// Step 2: the spine and neck put the head on its effector, or lean towards hands still
    /// out of reach; then the shoulders shrug towards them.
    fn bend_torso(
        &self,
        skeleton: &Skeleton,
        pose: &mut [JointPose],
        animated: &[JointPose],
        targets: &BTreeMap<Effector, Target>,
    ) {
        let Some(&head) = self.torso.last() else {
            return;
        };
        let model = ModelPose::new(skeleton, pose);
        let hands = [Effector::LeftHand, Effector::RightHand];
        let goal = match targets.get(&Effector::Head) {
            Some(&(target, _, _)) => Some(target),
            None => {
                let mut lean = Vec3::ZERO;
                let mut reaching = 0;
                for (arm, effector) in self.arms.iter().zip(hands) {
                    let (Some(arm), Some(&(target, _, _))) = (arm, targets.get(&effector)) else {
                        continue;
                    };
                    reaching += 1;
                    lean += beyond(model.positions[arm.upper], arm.reach(&model), target);
                }
                (reaching > 0 && lean.length_squared() > 1e-10).then(|| {
                    model.positions[head] + lean / reaching as f32 * self.lean.clamp(0.0, 1.0)
                })
            }
        };
        if let Some(goal) = goal {
            let count = self.torso.len();
            for &joint in self.torso[..count - 1].iter().rev() {
                let model = ModelPose::new(skeleton, pose);
                let at = model.positions[joint];
                let (Some(from), Some(to)) = (
                    (model.positions[head] - at).try_normalize(),
                    (goal - at).try_normalize(),
                ) else {
                    continue;
                };
                let (axis, angle) = Quat::from_rotation_arc(from, to).to_axis_angle();
                let angle = angle * (1.0 - self.settings(joint).stiffness.clamp(0.0, 1.0));
                if angle.abs() < 1e-7 || !axis.is_finite() {
                    continue;
                }
                let turned = Quat::from_axis_angle(axis, angle) * model.rotations[joint];
                write_rotations(skeleton, pose, &model, &[(joint, turned)], 1.0);
                self.limit(pose, animated, joint);
            }
        }
        if let Some(&(_, Some(rotation), _)) = targets.get(&Effector::Head) {
            let model = ModelPose::new(skeleton, pose);
            write_rotations(skeleton, pose, &model, &[(head, rotation)], 1.0);
            self.limit(pose, animated, head);
        }
        for (arm, effector) in self.arms.iter().zip(hands) {
            let (Some(arm), Some(&(target, _, _))) = (arm, targets.get(&effector)) else {
                continue;
            };
            let Some(shoulder) = arm.shoulder else {
                continue;
            };
            let model = ModelPose::new(skeleton, pose);
            let root = model.positions[arm.upper];
            if root.distance(target) < arm.reach(&model) * 0.95 {
                continue;
            }
            let at = model.positions[shoulder];
            let (Some(from), Some(to)) =
                ((root - at).try_normalize(), (target - at).try_normalize())
            else {
                continue;
            };
            let (axis, angle) = Quat::from_rotation_arc(from, to).to_axis_angle();
            let angle = angle * (1.0 - self.settings(shoulder).stiffness.clamp(0.0, 1.0));
            if angle.abs() < 1e-7 || !axis.is_finite() {
                continue;
            }
            let turned = Quat::from_axis_angle(axis, angle) * model.rotations[shoulder];
            write_rotations(skeleton, pose, &model, &[(shoulder, turned)], 1.0);
            self.limit(pose, animated, shoulder);
        }
    }

    /// Step 3: every arm and leg with an effector is bent onto it.
    fn reach_limbs(
        &self,
        skeleton: &Skeleton,
        pose: &mut [JointPose],
        animated: &[JointPose],
        targets: &BTreeMap<Effector, Target>,
    ) {
        let limbs = [
            (self.arms[0], Effector::LeftHand),
            (self.arms[1], Effector::RightHand),
            (self.legs[0], Effector::LeftFoot),
            (self.legs[1], Effector::RightFoot),
        ];
        for (limb, effector) in limbs {
            let (Some(limb), Some(&(target, rotation, _))) = (limb, targets.get(&effector)) else {
                continue;
            };
            two_bone_ik(skeleton, pose, limb.chain(), target, None, rotation, 1.0);
            self.limit(pose, animated, limb.upper);
            self.limit(pose, animated, limb.lower);
        }
    }

    /// Holds a joint within its limit of where the animation left it.
    fn limit(&self, pose: &mut [JointPose], animated: &[JointPose], joint: usize) {
        let max = self.settings(joint).max_angle;
        if !(0.0..PI).contains(&max) {
            return;
        }
        let from = animated[joint].rotation;
        let mut to = pose[joint].rotation;
        if from.dot(to) < 0.0 {
            to = -to;
        }
        let angle = from.angle_between(to);
        if angle > max && angle > 0.0 {
            pose[joint].rotation = from.slerp(to, max / angle).normalize();
        }
    }
}

/// How far, and which way, `target` lies beyond a limb's reach from `root`; zero within it.
fn beyond(root: Vec3, reach: f32, target: Vec3) -> Vec3 {
    let to = target - root;
    let distance = to.length();
    if distance > reach && distance > 1e-6 {
        to * ((distance - reach) / distance)
    } else {
        Vec3::ZERO
    }
}

/// The model-space transform of a joint's parent (the skeleton's root for a root joint).
fn parent_matrix(skeleton: &Skeleton, pose: &[JointPose], joint: usize) -> Mat4 {
    match skeleton.joints[joint].parent {
        Some(parent) => skeleton.global_poses(pose)[parent],
        None => skeleton.root,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    /// A humanoid standing at the origin facing +Z, arms out along ±X, in Mixamo's names.
    pub(crate) fn mannequin() -> Skeleton {
        let bones: &[(&str, Option<usize>, Vec3)] = &[
            ("mixamorig:Hips", None, Vec3::new(0.0, 1.0, 0.0)),
            ("mixamorig:Spine", Some(0), Vec3::new(0.0, 0.1, 0.0)),
            ("mixamorig:Spine1", Some(1), Vec3::new(0.0, 0.15, 0.0)),
            ("mixamorig:Spine2", Some(2), Vec3::new(0.0, 0.15, 0.0)),
            ("mixamorig:Neck", Some(3), Vec3::new(0.0, 0.15, 0.0)),
            ("mixamorig:Head", Some(4), Vec3::new(0.0, 0.1, 0.0)),
            ("mixamorig:LeftShoulder", Some(3), Vec3::new(0.05, 0.1, 0.0)),
            ("mixamorig:LeftArm", Some(6), Vec3::new(0.12, 0.0, 0.0)),
            ("mixamorig:LeftForeArm", Some(7), Vec3::new(0.28, 0.0, 0.0)),
            ("mixamorig:LeftHand", Some(8), Vec3::new(0.25, 0.0, 0.0)),
            (
                "mixamorig:RightShoulder",
                Some(3),
                Vec3::new(-0.05, 0.1, 0.0),
            ),
            ("mixamorig:RightArm", Some(10), Vec3::new(-0.12, 0.0, 0.0)),
            (
                "mixamorig:RightForeArm",
                Some(11),
                Vec3::new(-0.28, 0.0, 0.0),
            ),
            ("mixamorig:RightHand", Some(12), Vec3::new(-0.25, 0.0, 0.0)),
            ("mixamorig:LeftUpLeg", Some(0), Vec3::new(0.1, -0.05, 0.0)),
            // A slight bend at the knee, forwards, as a standing pose has.
            ("mixamorig:LeftLeg", Some(14), Vec3::new(0.0, -0.44, 0.03)),
            ("mixamorig:LeftFoot", Some(15), Vec3::new(0.0, -0.43, -0.03)),
            ("mixamorig:RightUpLeg", Some(0), Vec3::new(-0.1, -0.05, 0.0)),
            ("mixamorig:RightLeg", Some(17), Vec3::new(0.0, -0.44, 0.03)),
            (
                "mixamorig:RightFoot",
                Some(18),
                Vec3::new(0.0, -0.43, -0.03),
            ),
        ];
        let joints = bones
            .iter()
            .map(|&(name, parent, offset)| Joint {
                name: name.into(),
                parent,
                rest: JointPose {
                    translation: offset,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            })
            .collect();
        let mut skeleton = Skeleton {
            joints,
            inverse_bind: Vec::new(),
            root: Mat4::IDENTITY,
        };
        skeleton.inverse_bind = skeleton
            .global_poses(&skeleton.rest_pose())
            .iter()
            .map(Mat4::inverse)
            .collect();
        skeleton
    }

    fn at(skeleton: &Skeleton, pose: &[JointPose], joint: usize) -> Vec3 {
        ModelPose::new(skeleton, pose).positions[joint]
    }

    fn target(position: Vec3) -> EffectorGoal {
        EffectorGoal::Target(Goal {
            position,
            rotation: None,
            weight: 1.0,
        })
    }

    #[test]
    fn a_mannequin_is_detected_whole() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).expect("a humanoid");
        assert_eq!(rig.hips, 0);
        assert_eq!(rig.torso, vec![1, 2, 3, 4, 5]);
        assert_eq!(rig.arms[0].unwrap().shoulder, Some(6));
        assert_eq!(rig.arms[1].unwrap().end, 13);
        assert_eq!(rig.legs[0].unwrap().end, 16);
        assert_eq!(rig.joint(Effector::Head), Some(5));
        for effector in Effector::ALL {
            assert_eq!(Effector::parse(effector.name()), Some(effector));
        }
    }

    #[test]
    fn reachable_effectors_are_reached_with_the_feet_pinned() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let mut pose = skeleton.rest_pose();
        let feet = (at(&skeleton, &pose, 16), at(&skeleton, &pose, 19));
        let goals = BTreeMap::from([
            (Effector::LeftHand, target(Vec3::new(0.4, 1.2, 0.35))),
            (Effector::RightHand, target(Vec3::new(-0.3, 1.0, 0.3))),
            (Effector::LeftFoot, EffectorGoal::Pin { weight: 1.0 }),
            (Effector::RightFoot, EffectorGoal::Pin { weight: 1.0 }),
        ]);
        let errors = rig.solve(&skeleton, &mut pose, &goals);
        for (effector, error) in &errors {
            assert!(*error < 1e-3, "{effector:?} missed by {error}");
        }
        assert!(at(&skeleton, &pose, 16).distance(feet.0) < 1e-3);
        assert!(at(&skeleton, &pose, 19).distance(feet.1) < 1e-3);
        assert!(
            pose.iter()
                .all(|j| j.rotation.is_finite() && j.translation.is_finite())
        );
    }

    #[test]
    fn a_hand_out_of_reach_drags_the_body_and_bends_the_spine() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let rest = skeleton.rest_pose();
        let mut pose = rest.clone();
        let far = Vec3::new(0.2, 1.0, 1.1);
        let goals = BTreeMap::from([(Effector::LeftHand, target(far))]);
        let errors = rig.solve(&skeleton, &mut pose, &goals);
        let hips = at(&skeleton, &pose, 0);
        assert!(hips.z > 0.05, "the hips moved towards it: {hips}");
        let chest = at(&skeleton, &pose, 3);
        assert!(
            chest.z - hips.z > 0.02,
            "the chest leans past the hips: {chest} over {hips}"
        );
        let hand = at(&skeleton, &pose, 9);
        let before = at(&skeleton, &rest, 9).distance(far);
        assert!(errors[&Effector::LeftHand] < before * 0.5, "{errors:?}");
        assert!(
            hand.distance(far) < 0.05,
            "the hand nearly gets there: {hand}"
        );
    }

    #[test]
    fn pinned_feet_hold_the_body_back() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let mut free = skeleton.rest_pose();
        let mut pinned = skeleton.rest_pose();
        let far = Vec3::new(0.2, 1.0, 2.5);
        let hand = BTreeMap::from([(Effector::LeftHand, target(far))]);
        let mut feet = hand.clone();
        feet.insert(Effector::LeftFoot, EffectorGoal::Pin { weight: 1.0 });
        feet.insert(Effector::RightFoot, EffectorGoal::Pin { weight: 1.0 });
        rig.solve(&skeleton, &mut free, &hand);
        let errors = rig.solve(&skeleton, &mut pinned, &feet);
        let leg = rig.legs[0].unwrap();
        let reach = leg.reach(&ModelPose::new(&skeleton, &skeleton.rest_pose()));
        let root = at(&skeleton, &pinned, leg.upper);
        let foot = at(&skeleton, &skeleton.rest_pose(), leg.end);
        assert!(
            root.distance(foot) <= reach + 1e-3,
            "the leg still reaches the foot"
        );
        assert!(errors[&Effector::LeftFoot] < 1e-3, "{errors:?}");
        assert!(at(&skeleton, &free, 0).z > at(&skeleton, &pinned, 0).z);
    }

    #[test]
    fn a_hips_effector_moves_the_hips_and_the_feet_stay() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let mut pose = skeleton.rest_pose();
        let crouch = Vec3::new(0.0, 0.8, -0.05);
        let goals = BTreeMap::from([
            (Effector::Hips, target(crouch)),
            (Effector::LeftFoot, EffectorGoal::Pin { weight: 1.0 }),
            (Effector::RightFoot, EffectorGoal::Pin { weight: 1.0 }),
        ]);
        let errors = rig.solve(&skeleton, &mut pose, &goals);
        assert!(errors.values().all(|e| *e < 1e-3), "{errors:?}");
        let knee = at(&skeleton, &pose, 15);
        assert!(
            knee.z > 0.05,
            "the knees bend forwards as they were: {knee}"
        );
    }

    #[test]
    fn limits_and_stiffness_hold() {
        let skeleton = mannequin();
        let mut rig = FullBodyRig::detect(&skeleton).unwrap();
        let rest = skeleton.rest_pose();
        let head = Vec3::new(0.0, 1.2, 0.6);
        let goals = BTreeMap::from([(Effector::Head, target(head))]);
        let mut pose = rest.clone();
        rig.solve(&skeleton, &mut pose, &goals);
        for &joint in &rig.torso[..rig.torso.len() - 1] {
            let turned = rest[joint].rotation.angle_between(pose[joint].rotation);
            assert!(
                turned <= rig.settings(joint).max_angle + 1e-4,
                "{joint} turned {turned}"
            );
        }
        // A rigid lower back leaves the bending to the joints above it.
        rig.joints.insert(
            1,
            JointSettings {
                stiffness: 1.0,
                max_angle: PI,
            },
        );
        let mut stiff = rest.clone();
        rig.solve(&skeleton, &mut stiff, &goals);
        assert!(rest[1].rotation.angle_between(stiff[1].rotation) < 1e-5);
        assert!(rest[2].rotation.angle_between(stiff[2].rotation) > 0.05);
    }

    #[test]
    fn a_rotation_and_a_weight_are_honoured() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let rest = skeleton.rest_pose();
        let mut pose = rest.clone();
        let palm_down = Quat::from_rotation_x(-1.2);
        let goals = BTreeMap::from([(
            Effector::RightHand,
            EffectorGoal::Target(Goal {
                position: Vec3::new(-0.35, 1.1, 0.3),
                rotation: Some(palm_down),
                weight: 1.0,
            }),
        )]);
        rig.solve(&skeleton, &mut pose, &goals);
        let rotation = ModelPose::new(&skeleton, &pose).rotations[13];
        assert!(rotation.angle_between(palm_down) < 1e-3);

        let mut half = rest.clone();
        let goals = BTreeMap::from([(
            Effector::RightHand,
            EffectorGoal::Target(Goal {
                position: Vec3::new(-0.35, 1.1, 0.3),
                rotation: None,
                weight: 0.5,
            }),
        )]);
        let errors = rig.solve(&skeleton, &mut half, &goals);
        assert!(errors[&Effector::RightHand] < 1e-3, "half way is reached");
        let from = at(&skeleton, &rest, 13);
        let midway = from.lerp(Vec3::new(-0.35, 1.1, 0.3), 0.5);
        assert!(at(&skeleton, &half, 13).distance(midway) < 1e-3);
    }

    #[test]
    fn a_solve_repeats_to_the_bit() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let goals = BTreeMap::from([
            (Effector::LeftHand, target(Vec3::new(0.3, 1.6, 0.9))),
            (Effector::RightHand, target(Vec3::new(-0.6, 0.6, 0.4))),
            (Effector::Head, target(Vec3::new(0.05, 1.5, 0.25))),
            (Effector::LeftFoot, EffectorGoal::Pin { weight: 1.0 }),
        ]);
        let run = || {
            let mut pose = skeleton.rest_pose();
            rig.solve(&skeleton, &mut pose, &goals);
            pose.iter()
                .flat_map(|j| {
                    j.rotation
                        .to_array()
                        .into_iter()
                        .chain(j.translation.to_array())
                        .map(f32::to_bits)
                })
                .collect::<Vec<u32>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn nothing_asked_changes_nothing() {
        let skeleton = mannequin();
        let rig = FullBodyRig::detect(&skeleton).unwrap();
        let rest = skeleton.rest_pose();
        let mut pose = rest.clone();
        let goals = BTreeMap::from([(
            Effector::LeftHand,
            EffectorGoal::Target(Goal {
                position: Vec3::new(5.0, 5.0, 5.0),
                rotation: None,
                weight: 0.0,
            }),
        )]);
        assert!(rig.solve(&skeleton, &mut pose, &goals).is_empty());
        assert_eq!(pose, rest);
    }
}
