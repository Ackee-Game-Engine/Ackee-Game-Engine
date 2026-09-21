//! Posing a humanoid by role, in model space: what a generated clip is written in.
//!
//! A clip is a local rotation a joint, and a local rotation only means something once you know
//! which way the bone it belongs to is pointing. Write `Quat::from_rotation_x(26°)` on a thigh
//! and, on a rig whose legs run straight down its own Y, the leg swings forward by twenty-six
//! degrees; write the same quaternion on the arm of a rig bound in an A-pose, whose upper arm
//! runs out along X, and the arm does not move at all -- X is the arm's own length, and turning
//! a bone about its length is a twist. That is exactly what happened to Ada when her base
//! became MakeHuman's: the generated walk still swung her legs, and the two arm curves in it
//! rolled her arms in their sockets and left them in the bind pose for the whole replay.
//!
//! [`retarget`](crate::retarget) already solves this between *two* skeletons, by lining a
//! source bone up with a target bone at rest and turning the target by what the source turned
//! by in model space. This is the same idea with the source left out: say what a bone should do
//! **in the model's own space** -- point the upper arm down the body, turn the thigh forward
//! about the character's own right -- and let the joint's rest orientation take care of itself.
//! A pose written this way plays the same on an A-pose rig, a T-pose rig, a rig with its bones
//! rolled and a rig with a twist bone under every limb.
//!
//! Three things fall out of working in model space that are painful without it:
//!
//! * **[`RolePose::aim`]** points a bone at a direction rather than turning it by an angle, so
//!   "her arms hang at her sides" is one line and needs no arithmetic about where the arms
//!   started.
//! * **[`RolePose::twist`]** spreads a roll over the twist bones between one role and the next,
//!   which is what they are there for: a forearm rolled ninety degrees at the wrist alone is the
//!   candy wrapper everyone has seen, and the same roll shared between `lowerarm01` and
//!   `lowerarm02` is an arm.
//! * **[`RolePose::left`] and friends** read the character's own axes off its skeleton, so a
//!   clip does not have to know whether the model faces `-Z`.

use ackee_asset::animation::{AnimationClip, Channel, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

use crate::humanoid::{Finger, HumanoidRole, Side};
use crate::retarget::RetargetProfile;

/// A pose being built on one skeleton, a humanoid role at a time.
///
/// Every joint starts at rest. Each call turns one role's bone, and everything below it in the
/// skeleton comes along -- turning the upper arm carries the forearm and the hand with it, as
/// moving your shoulder does. Roles the skeleton has not got are ignored, so a clip written for
/// a humanoid plays on a humanoid with no fingers.
#[derive(Debug, Clone)]
pub struct RolePose<'a> {
    skeleton: &'a Skeleton,
    /// The joint playing each role, by [`HumanoidRole`]'s own ordering.
    roles: std::collections::BTreeMap<HumanoidRole, usize>,
    /// Joints in parents-before-children order.
    order: Vec<usize>,
    children: Vec<Vec<usize>>,
    /// Where the skeleton's roots hang from.
    root: (Vec3, Quat),
    /// Each joint's model-space orientation as the pose stands.
    model: Vec<Quat>,
    /// Each joint's local pose, which starts at rest and is only read for its translation and
    /// its scale: the rotations are [`RolePose::model`]'s business.
    local: Vec<JointPose>,
}

impl<'a> RolePose<'a> {
    /// A pose on `skeleton`, with the roles its joint names suggest.
    pub fn new(skeleton: &'a Skeleton) -> Self {
        let profile = RetargetProfile::detect(skeleton);
        Self::with_profile(skeleton, &profile)
    }

    /// A pose on `skeleton`, with the roles a profile names.
    pub fn with_profile(skeleton: &'a Skeleton, profile: &RetargetProfile) -> Self {
        let roles = profile
            .roles
            .iter()
            .filter_map(|(role, joint)| {
                Some((HumanoidRole::parse(role)?, skeleton.joint_index(joint)?))
            })
            .collect();
        let mut children = vec![Vec::new(); skeleton.joints.len()];
        for (index, joint) in skeleton.joints.iter().enumerate() {
            if let Some(parent) = joint.parent
                && parent < children.len()
            {
                children[parent].push(index);
            }
        }
        let (_, rotation, translation) = skeleton.root.to_scale_rotation_translation();
        let rest = skeleton.global_poses(&skeleton.rest_pose());
        Self {
            skeleton,
            roles,
            order: skeleton.depth_order(),
            children,
            root: (translation, rotation),
            model: rest
                .iter()
                .map(|matrix| matrix.to_scale_rotation_translation().1)
                .collect(),
            local: skeleton.rest_pose(),
        }
    }

    /// The joint playing `role`, where the skeleton has one.
    pub fn joint(&self, role: HumanoidRole) -> Option<usize> {
        self.roles.get(&role).copied()
    }

    /// Whether the skeleton plays `role`.
    pub fn has(&self, role: HumanoidRole) -> bool {
        self.roles.contains_key(&role)
    }

    // ----- The character's own axes ---------------------------------------------------------

    /// Model space, from the hips towards the head.
    pub fn up(&self) -> Vec3 {
        self.between(HumanoidRole::Hips, HumanoidRole::Head)
            .or_else(|| self.between(HumanoidRole::Hips, HumanoidRole::Neck))
            .unwrap_or(Vec3::Y)
    }

    /// Model space, towards the character's own left: the way its arms lie.
    pub fn left(&self) -> Vec3 {
        self.between(
            HumanoidRole::UpperArm(Side::Right),
            HumanoidRole::UpperArm(Side::Left),
        )
        .or_else(|| {
            self.between(
                HumanoidRole::UpperLeg(Side::Right),
                HumanoidRole::UpperLeg(Side::Left),
            )
        })
        .unwrap_or(Vec3::X)
    }

    /// Model space, away from the body on `side`.
    pub fn out(&self, side: Side) -> Vec3 {
        match side {
            Side::Left => self.left(),
            Side::Right => -self.left(),
        }
    }

    /// Model space, the way the character faces.
    pub fn forward(&self) -> Vec3 {
        self.left().cross(self.up()).normalize_or(Vec3::NEG_Z)
    }

    /// Model space, the axis a limb swings forward about: the character's own right.
    pub fn right(&self) -> Vec3 {
        -self.left()
    }

    /// The direction from one role's joint to another's, as the pose stands.
    fn between(&self, from: HumanoidRole, to: HumanoidRole) -> Option<Vec3> {
        let positions = self.positions();
        let (from, to) = (*self.roles.get(&from)?, *self.roles.get(&to)?);
        (positions[to] - positions[from]).try_normalize()
    }

    // ----- Posing ---------------------------------------------------------------------------

    /// Turns the bone playing `role` by `rotation` in model space, and everything below it with
    /// it. Nothing happens where the skeleton has no such joint.
    ///
    /// Model space means the model's axes and not the bone's: a second turn on a bone whose
    /// parent has already been turned is still about the axes the model was built on, which is
    /// what makes a clip's numbers readable. Where a bone's *own* axis is what is wanted,
    /// [`RolePose::aim`] and [`RolePose::twist`] work it out from where the bone is now.
    pub fn turn(&mut self, role: HumanoidRole, rotation: Quat) -> &mut Self {
        if let Some(&joint) = self.roles.get(&role) {
            self.apply(joint, rotation);
        }
        self
    }

    /// Points the bone playing `role` along `direction` in model space, by the shortest turn
    /// that gets it there, carrying everything below it.
    ///
    /// Which way a bone points is the direction from its own joint to the next joint of its
    /// chain ([`HumanoidRole::points_at`]) -- for an upper arm, the elbow; for a hand, the base
    /// of the middle finger. A role at the end of a chain, or one whose next joint the skeleton
    /// has not got, is left alone.
    pub fn aim(&mut self, role: HumanoidRole, direction: Vec3) -> &mut Self {
        let (Some(current), Some(wanted)) = (self.direction(role), direction.try_normalize())
        else {
            return self;
        };
        let turn = Quat::from_rotation_arc(current, wanted);
        self.turn(role, turn)
    }

    /// Rolls the bone playing `role` about its own length by `radians`, spread evenly over it
    /// and every joint between it and the next role of its chain.
    ///
    /// Those in-between joints are the rig's twist bones, and this is the whole of what they are
    /// for. A forearm turned ninety degrees at one joint pinches the skin around it into the
    /// candy wrapper; the same ninety degrees shared between `lowerarm01` and `lowerarm02`
    /// arrives at the wrist in two even steps and the arm keeps its volume. A rig with no twist
    /// bones rolls the one joint, which is all it can do and exactly what it did before.
    pub fn twist(&mut self, role: HumanoidRole, radians: f32) -> &mut Self {
        let Some(axis) = self.direction(role) else {
            return self;
        };
        let chain = self.twist_chain(role);
        if chain.is_empty() {
            return self;
        }
        let step = Quat::from_axis_angle(axis, radians / chain.len() as f32);
        for joint in chain {
            self.apply(joint, step);
        }
        self
    }

    /// Curls every finger of one hand towards its palm by `radians` at each segment: what an
    /// idle hand does instead of splaying.
    ///
    /// A knuckle turns about the axis that runs across the hand, which is read off the hand
    /// itself -- from the little finger's knuckle to the index finger's -- and squared up
    /// against each segment as it goes, so no naming convention and no assumption about the
    /// rig's axes comes into it. Of the two ways round that axis, the one taken is the one that
    /// brings the middle fingertip nearer the wrist, because that is what curling is.
    pub fn curl_fingers(&mut self, side: Side, radians: f32) -> &mut Self {
        let Some(across) = self.between(
            HumanoidRole::Finger(side, Finger::Little, 0),
            HumanoidRole::Finger(side, Finger::Index, 0),
        ) else {
            return self;
        };
        let sign = self.curl_sign(side, across);
        for finger in [
            Finger::Thumb,
            Finger::Index,
            Finger::Middle,
            Finger::Ring,
            Finger::Little,
        ] {
            // The thumb folds across the palm rather than into it, and folds less.
            let share = match finger {
                Finger::Thumb => 0.55,
                _ => 1.0,
            };
            for segment in 0..3 {
                self.curl_one(
                    HumanoidRole::Finger(side, finger, segment),
                    across,
                    sign * radians * share,
                );
            }
        }
        self
    }

    /// Bends one finger segment about the hand's own knuckle axis.
    fn curl_one(&mut self, role: HumanoidRole, across: Vec3, radians: f32) {
        let Some(along) = self.direction_or_parent(role) else {
            return;
        };
        let Some(axis) = (across - along * along.dot(across)).try_normalize() else {
            return;
        };
        self.turn(role, Quat::from_axis_angle(axis, radians));
    }

    /// Which way round [`RolePose::curl_fingers`] turns: the sign that shortens the middle
    /// finger's reach from the wrist.
    fn curl_sign(&self, side: Side, across: Vec3) -> f32 {
        let (Some(&wrist), Some(&tip)) = (
            self.roles.get(&HumanoidRole::Hand(side)),
            self.roles
                .get(&HumanoidRole::Finger(side, Finger::Middle, 2)),
        ) else {
            return 1.0;
        };
        let reach = |sign: f32| {
            let mut trial = self.clone();
            for segment in 0..3 {
                trial.curl_one(
                    HumanoidRole::Finger(side, Finger::Middle, segment),
                    across,
                    sign * 0.4,
                );
            }
            let positions = trial.positions();
            positions[tip].distance(positions[wrist])
        };
        match reach(1.0) <= reach(-1.0) {
            true => 1.0,
            false => -1.0,
        }
    }

    /// Moves the joint playing `role` by `offset`, in the space its parent's rest pose puts it
    /// in: what a hips curve is, and the only translation a humanoid pose has any business
    /// carrying.
    pub fn shift(&mut self, role: HumanoidRole, offset: Vec3) -> &mut Self {
        if let Some(&joint) = self.roles.get(&role) {
            self.local[joint].translation += offset;
        }
        self
    }

    /// The local pose this adds up to: every joint's transform relative to its parent.
    pub fn pose(&self) -> Vec<JointPose> {
        let mut out = self.local.clone();
        for &joint in &self.order {
            let parent = self.skeleton.joints[joint]
                .parent
                .map_or(self.root.1, |parent| self.model[parent]);
            out[joint].rotation = (parent.inverse() * self.model[joint]).normalize();
        }
        out
    }

    // ----- The arithmetic -------------------------------------------------------------------

    /// Turns `joint` and everything below it by `rotation`, in model space.
    fn apply(&mut self, joint: usize, rotation: Quat) {
        let mut stack = vec![joint];
        while let Some(at) = stack.pop() {
            self.model[at] = (rotation * self.model[at]).normalize();
            stack.extend(self.children[at].iter().copied());
        }
    }

    /// Every joint's model-space position as the pose stands.
    fn positions(&self) -> Vec<Vec3> {
        let mut out = vec![Vec3::ZERO; self.skeleton.joints.len()];
        for &joint in &self.order {
            let (origin, rotation) = match self.skeleton.joints[joint].parent {
                Some(parent) => (out[parent], self.model[parent]),
                None => self.root,
            };
            out[joint] =
                origin + rotation * (self.local[joint].translation * self.local[joint].scale);
        }
        out
    }

    /// Which way the bone playing `role` points, as the pose stands.
    fn direction(&self, role: HumanoidRole) -> Option<Vec3> {
        self.between(role, role.points_at()?)
    }

    /// The same, falling back to the direction from the joint's parent for a bone at the end of
    /// a chain (a fingertip segment, a toe).
    fn direction_or_parent(&self, role: HumanoidRole) -> Option<Vec3> {
        if let Some(found) = self.direction(role) {
            return Some(found);
        }
        let joint = *self.roles.get(&role)?;
        let parent = self.skeleton.joints[joint].parent?;
        let positions = self.positions();
        (positions[joint] - positions[parent]).try_normalize()
    }

    /// The role's own joint, and every joint between it and the next role of its chain: the
    /// twist bones a roll is spread over.
    fn twist_chain(&self, role: HumanoidRole) -> Vec<usize> {
        let Some(&from) = self.roles.get(&role) else {
            return Vec::new();
        };
        let Some(to) = role.points_at().and_then(|next| self.roles.get(&next)) else {
            return vec![from];
        };
        // Up from the next role's joint to this one, which is the only way round that cannot
        // take a wrong branch.
        let mut chain = Vec::new();
        let mut at = self.skeleton.joints[*to].parent;
        while let Some(joint) = at {
            if joint == from {
                chain.push(from);
                chain.reverse();
                return chain;
            }
            chain.push(joint);
            at = self.skeleton.joints[joint].parent;
        }
        vec![from]
    }
}

/// A clip from poses at times, on one skeleton.
///
/// A joint gets a rotation channel where any of the poses turns it off its rest, and a
/// translation channel where any of them moves it, and nothing otherwise: a generated clip
/// carries the curves it needs and not one per joint of a 163-bone rig.
pub fn clip_from_poses(
    name: &str,
    skeleton: &Skeleton,
    keys: &[(f32, Vec<JointPose>)],
) -> AnimationClip {
    let times: Vec<f32> = keys.iter().map(|(time, _)| *time).collect();
    let duration = times.last().copied().unwrap_or(0.0);
    let rest = skeleton.rest_pose();
    let mut channels = Vec::new();
    for joint in 0..skeleton.joints.len() {
        let rotations: Vec<Quat> = keys.iter().map(|(_, pose)| pose[joint].rotation).collect();
        let turns = rotations.iter().any(|rotation| {
            !rotation.abs_diff_eq(rest[joint].rotation, 1e-6)
                && !rotation.abs_diff_eq(-rest[joint].rotation, 1e-6)
        });
        if turns {
            channels.push(Channel {
                joint,
                times: times.clone(),
                values: Keyframes::Rotation(shortest_way(rotations)),
                step: false,
            });
        }
        let translations: Vec<Vec3> = keys
            .iter()
            .map(|(_, pose)| pose[joint].translation)
            .collect();
        if translations
            .iter()
            .any(|t| !t.abs_diff_eq(rest[joint].translation, 1e-6))
        {
            channels.push(Channel {
                joint,
                times: times.clone(),
                values: Keyframes::Translation(translations),
                step: false,
            });
        }
    }
    AnimationClip {
        name: name.to_owned(),
        duration,
        channels,
        morph_channels: Vec::new(),
    }
}

/// Flips keys onto the hemisphere of the one before, so that a clip sampled between two of them
/// goes the short way round.
fn shortest_way(mut rotations: Vec<Quat>) -> Vec<Quat> {
    for index in 1..rotations.len() {
        if rotations[index].dot(rotations[index - 1]) < 0.0 {
            rotations[index] = -rotations[index];
        }
    }
    rotations
}

/// The model-space rest transform of every joint: what a caller measuring a rig needs before it
/// can say where it wants a bone to point.
pub fn rest_globals(skeleton: &Skeleton) -> Vec<Mat4> {
    skeleton.global_poses(&skeleton.rest_pose())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    /// A humanoid from the hips to the hands and feet, bound in an A-pose, with a twist bone in
    /// the middle of each upper arm and every bone's frame rolled about its own length -- which
    /// is the shape of the problem this module exists for.
    fn rig(arms_down: f32, roll: f32) -> Skeleton {
        // (name, parent, model-space offset from the parent)
        let mut bones: Vec<(String, Option<usize>, Vec3)> = vec![
            ("root".into(), None, Vec3::new(0.0, 1.0, 0.0)),
            ("spine05".into(), Some(0), Vec3::new(0.0, 0.3, 0.0)),
            ("spine01".into(), Some(1), Vec3::new(0.0, 0.3, 0.0)),
            ("neck01".into(), Some(2), Vec3::new(0.0, 0.1, 0.0)),
            ("head".into(), Some(3), Vec3::new(0.0, 0.15, 0.0)),
        ];
        // Both sides, so that the rig has a left to tell from a right.
        let arm = |side: f32| Quat::from_rotation_z(arms_down * side);
        let mut arms = Vec::new();
        for (suffix, side) in [("L", 1.0f32), ("R", -1.0f32)] {
            let clavicle = bones.len();
            bones.push((
                format!("clavicle.{suffix}"),
                Some(2),
                Vec3::new(-0.05 * side, 0.05, 0.0),
            ));
            bones.push((
                format!("upperarm01.{suffix}"),
                Some(clavicle),
                Vec3::new(-0.1 * side, 0.0, 0.0),
            ));
            let out = arm(side) * Vec3::new(-0.13 * side, 0.0, 0.0);
            bones.push((format!("upperarm02.{suffix}"), Some(clavicle + 1), out));
            bones.push((format!("lowerarm01.{suffix}"), Some(clavicle + 2), out));
            bones.push((format!("wrist.{suffix}"), Some(clavicle + 3), out));
            arms.push(clavicle);
            let leg = bones.len();
            bones.push((
                format!("upperleg01.{suffix}"),
                Some(0),
                Vec3::new(-0.1 * side, 0.0, 0.0),
            ));
            bones.push((
                format!("lowerleg01.{suffix}"),
                Some(leg),
                Vec3::new(0.0, -0.45, 0.0),
            ));
        }
        let mut positions: Vec<Vec3> = Vec::new();
        for (_, parent, offset) in &bones {
            positions.push(parent.map_or(Vec3::ZERO, |p: usize| positions[p]) + *offset);
        }
        let frames: Vec<Quat> = (0..bones.len())
            .map(|index| Quat::from_rotation_y(roll * (index as f32 + 1.0)))
            .collect();
        let joints = bones
            .iter()
            .enumerate()
            .map(|(index, (name, parent, _))| {
                let (frame, origin) =
                    parent.map_or((Quat::IDENTITY, Vec3::ZERO), |p| (frames[p], positions[p]));
                Joint {
                    name: name.clone(),
                    parent: *parent,
                    rest: JointPose {
                        translation: frame.inverse() * (positions[index] - origin),
                        rotation: frame.inverse() * frames[index],
                        scale: Vec3::ONE,
                    },
                }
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

    fn at(skeleton: &Skeleton, pose: &[JointPose], name: &str) -> Vec3 {
        let joint = skeleton.joint_index(name).expect(name);
        skeleton.global_poses(pose)[joint].transform_point3(Vec3::ZERO)
    }

    /// The A-pose is the point: the same two lines put the arms down on a rig bound with them
    /// out, whatever its bones are rolled by, where a rotation about a fixed axis would only
    /// twist them.
    #[test]
    fn an_arm_can_be_aimed_down_the_body_whatever_the_rig_was_bound_in() {
        for &(arms_down, roll) in &[(0.0f32, 0.0f32), (0.9, 0.0), (0.9, 0.4), (1.2, -0.7)] {
            let skeleton = rig(arms_down, roll);
            let mut pose = RolePose::new(&skeleton);
            let down = -pose.up();
            pose.aim(HumanoidRole::UpperArm(Side::Left), down)
                .aim(HumanoidRole::LowerArm(Side::Left), down);
            let posed = pose.pose();
            let shoulder = at(&skeleton, &posed, "upperarm01.L");
            let wrist = at(&skeleton, &posed, "wrist.L");
            assert!(
                wrist.y < shoulder.y - 0.2,
                "the wrist hangs below the shoulder ({arms_down}, {roll}): {wrist} under {shoulder}",
            );
            let sideways = (wrist - shoulder).with_y(0.0).length();
            assert!(
                sideways < 0.02,
                "and straight down ({arms_down}, {roll}): {sideways} m out",
            );
            // The rest of the skeleton is where it was: aiming an arm is not a full-body pose.
            let rest = skeleton.rest_pose();
            assert!(
                at(&skeleton, &posed, "lowerleg01.L")
                    .abs_diff_eq(at(&skeleton, &rest, "lowerleg01.L"), 1e-5),
                "the legs stay put",
            );
        }
    }

    /// A roll is shared between the bone and its twist bones, so it arrives in even steps
    /// instead of all at one joint.
    #[test]
    fn a_twist_is_spread_over_the_twist_bones_between_two_roles() {
        let skeleton = rig(0.9, 0.3);
        let mut pose = RolePose::new(&skeleton);
        pose.twist(HumanoidRole::UpperArm(Side::Left), 1.0);
        let posed = pose.pose();
        let of = |name: &str| {
            let joint = skeleton.joint_index(name).expect(name);
            let rest = skeleton.joints[joint].rest.rotation;
            (rest.inverse() * posed[joint].rotation).to_axis_angle().1
        };
        // Two joints between the upper arm and the forearm, so half the roll at each.
        let (upper, twist) = (of("upperarm01.L"), of("upperarm02.L"));
        assert!((upper - 0.5).abs() < 1e-3, "upper arm rolled {upper}");
        assert!((twist - 0.5).abs() < 1e-3, "twist bone rolled {twist}");
        // And the whole of it arrives: the forearm's frame has turned by one radian in model
        // space, which is what the caller asked for.
        let globals = skeleton.global_poses(&posed);
        let rest = skeleton.global_poses(&skeleton.rest_pose());
        let elbow = skeleton.joint_index("lowerarm01.L").unwrap();
        let turned = globals[elbow].to_scale_rotation_translation().1
            * rest[elbow].to_scale_rotation_translation().1.inverse();
        let (_, angle) = turned.to_axis_angle();
        assert!(
            (angle - 1.0).abs() < 1e-3,
            "the forearm ended up rolled {angle}"
        );
        // Nothing moved: a roll about the bone's own length leaves the chain where it is.
        assert!(
            at(&skeleton, &posed, "wrist.L")
                .abs_diff_eq(at(&skeleton, &skeleton.rest_pose(), "wrist.L"), 1e-4),
            "a twist does not move the wrist",
        );
    }

    /// The axes come off the skeleton rather than out of a constant, so a clip written in them
    /// plays on a model built facing either way.
    #[test]
    fn the_characters_own_axes_are_read_off_its_arms_and_its_spine() {
        let skeleton = rig(0.9, 0.0);
        let pose = RolePose::new(&skeleton);
        assert!(pose.up().abs_diff_eq(Vec3::Y, 1e-5), "{}", pose.up());
        assert!(
            pose.left().abs_diff_eq(Vec3::NEG_X, 1e-5),
            "{}",
            pose.left()
        );
        assert!(
            pose.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5),
            "{}",
            pose.forward()
        );
        assert!(pose.out(Side::Right).abs_diff_eq(Vec3::X, 1e-5));
    }

    /// A clip carries a curve for the joints the poses moved and for no others.
    #[test]
    fn a_clip_carries_only_the_joints_the_poses_moved() {
        let skeleton = rig(0.9, 0.2);
        let rest = RolePose::new(&skeleton).pose();
        let mut swung = RolePose::new(&skeleton);
        let right = swung.right();
        swung
            .turn(
                HumanoidRole::UpperLeg(Side::Left),
                Quat::from_axis_angle(right, 0.4),
            )
            .shift(HumanoidRole::Hips, Vec3::new(0.0, 0.01, 0.0));
        let clip = clip_from_poses(
            "Walk",
            &skeleton,
            &[(0.0, rest.clone()), (0.5, swung.pose()), (1.0, rest)],
        );
        assert_eq!(clip.duration, 1.0);
        let named: Vec<&str> = clip
            .channels
            .iter()
            .map(|channel| skeleton.joints[channel.joint].name.as_str())
            .collect();
        // The thigh turned and everything under it followed, and the hips moved.
        assert!(named.contains(&"upperleg01.L"), "{named:?}");
        assert!(named.contains(&"root"), "{named:?}");
        assert!(!named.contains(&"head"), "{named:?}");
        // Sampled at the key, it is the pose that was written.
        let mut sampled = skeleton.rest_pose();
        clip.sample(0.5, &mut sampled);
        let thigh = skeleton.joint_index("upperleg01.L").unwrap();
        let mut expected = RolePose::new(&skeleton);
        let right = expected.right();
        expected.turn(
            HumanoidRole::UpperLeg(Side::Left),
            Quat::from_axis_angle(right, 0.4),
        );
        assert!(
            sampled[thigh]
                .rotation
                .abs_diff_eq(expected.pose()[thigh].rotation, 1e-5)
        );
    }

    /// Curling reaches for the palm without being told which way it faces.
    #[test]
    fn fingers_curl_towards_the_palm() {
        // The test rig above has no fingers, so this one is the hand alone: a wrist with three
        // fingers of three segments running out along -X, with the slight rest curve towards
        // the palm (-Y here) that a hand has, and no name or axis to say which way that is.
        let mut joints = vec![Joint {
            name: "leftHand".into(),
            parent: None,
            rest: JointPose::default(),
        }];
        for (finger, across) in [("Index", -0.02f32), ("Middle", 0.0), ("Little", 0.02)] {
            for (segment, name) in ["Proximal", "Intermediate", "Distal"].iter().enumerate() {
                let parent = match segment {
                    0 => 0,
                    _ => joints.len() - 1,
                };
                joints.push(Joint {
                    name: format!("left{finger}{name}"),
                    parent: Some(parent),
                    rest: JointPose {
                        translation: Vec3::new(
                            -0.03,
                            -0.004 * segment as f32,
                            across * f32::from(segment == 0),
                        ),
                        ..Default::default()
                    },
                });
            }
        }
        let skeleton = Skeleton {
            joints,
            inverse_bind: Vec::new(),
            root: Mat4::IDENTITY,
        };
        let mut pose = RolePose::new(&skeleton);
        pose.curl_fingers(Side::Left, 0.9);
        let posed = pose.pose();
        let wrist = at(&skeleton, &posed, "leftHand");
        let tip = at(&skeleton, &posed, "leftMiddleDistal");
        let rest_tip = at(&skeleton, &skeleton.rest_pose(), "leftMiddleDistal");
        assert!(
            tip.distance(wrist) < rest_tip.distance(wrist) - 0.02,
            "the fingertip comes in towards the wrist: {} against {}",
            tip.distance(wrist),
            rest_tip.distance(wrist),
        );
        assert!(
            tip.y < rest_tip.y - 0.02,
            "and it went round the way the hand already curves: {tip}",
        );
        // Every segment took a share rather than one knuckle taking all of it.
        for name in [
            "leftMiddleProximal",
            "leftMiddleIntermediate",
            "leftMiddleDistal",
        ] {
            let joint = skeleton.joint_index(name).unwrap();
            let rest = skeleton.joints[joint].rest.rotation;
            let (_, angle) = (rest.inverse() * posed[joint].rotation).to_axis_angle();
            assert!((angle - 0.9).abs() < 0.05, "{name} turned {angle}");
        }
    }
}
