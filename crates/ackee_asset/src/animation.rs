//! Skeletons and keyframe animation clips, and sampling them into joint matrices.

use glam::{Mat4, Quat, Vec3};

/// Local transform of one joint relative to its parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointPose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for JointPose {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl JointPose {
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Interpolates towards `other` (`t` = 0 gives `self`).
    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Joint {
    pub name: String,
    /// Index of the parent joint; `None` for roots.
    pub parent: Option<usize>,
    /// Pose when no animation touches the joint.
    pub rest: JointPose,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    /// In skin order: vertex joint indices and inverse bind matrices refer to this order.
    pub joints: Vec<Joint>,
    /// Model space to each joint's bind space.
    pub inverse_bind: Vec<Mat4>,
    /// Transform of the nodes above the root joints (applied to every joint).
    pub root: Mat4,
}

impl Skeleton {
    /// The rest pose of every joint.
    pub fn rest_pose(&self) -> Vec<JointPose> {
        self.joints.iter().map(|j| j.rest).collect()
    }

    /// Each joint's model-space transform for local joint poses: the parents' transforms
    /// (and [`Skeleton::root`]) composed with the joint's own.
    pub fn global_poses(&self, poses: &[JointPose]) -> Vec<Mat4> {
        let count = self.joints.len();
        let mut globals: Vec<Option<Mat4>> = vec![None; count];
        fn global(
            skeleton: &Skeleton,
            poses: &[JointPose],
            globals: &mut [Option<Mat4>],
            joint: usize,
            depth: usize,
        ) -> Mat4 {
            if let Some(matrix) = globals[joint] {
                return matrix;
            }
            let local = poses
                .get(joint)
                .unwrap_or(&skeleton.joints[joint].rest)
                .matrix();
            let parent = match skeleton.joints[joint].parent {
                // A cycle would be a malformed file; stop climbing instead of overflowing.
                Some(parent) if parent < skeleton.joints.len() && depth < skeleton.joints.len() => {
                    global(skeleton, poses, globals, parent, depth + 1)
                }
                _ => skeleton.root,
            };
            let matrix = parent * local;
            globals[joint] = Some(matrix);
            matrix
        }
        (0..count)
            .map(|joint| global(self, poses, &mut globals, joint, 0))
            .collect()
    }

    /// Skinning matrices (model space) for local joint poses: the global joint transform
    /// times the inverse bind matrix.
    pub fn palette(&self, poses: &[JointPose]) -> Vec<Mat4> {
        self.global_poses(poses)
            .into_iter()
            .enumerate()
            .map(|(joint, global)| {
                let inverse_bind = self
                    .inverse_bind
                    .get(joint)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                global * inverse_bind
            })
            .collect()
    }

    /// Joints ordered parents first (roots, then their children, and so on).
    pub fn depth_order(&self) -> Vec<usize> {
        let depth = |mut joint: usize| {
            let mut depth = 0;
            while let Some(parent) = self.joints.get(joint).and_then(|j| j.parent) {
                depth += 1;
                joint = parent;
                if depth > self.joints.len() {
                    break;
                }
            }
            depth
        };
        let mut order: Vec<(usize, usize)> =
            (0..self.joints.len()).map(|j| (depth(j), j)).collect();
        order.sort();
        order.into_iter().map(|(_, joint)| joint).collect()
    }

    pub fn joint_index(&self, name: &str) -> Option<usize> {
        self.joints.iter().position(|j| j.name == name)
    }

    /// Whether `joint` is `ancestor` or below it.
    pub fn is_below(&self, joint: usize, ancestor: usize) -> bool {
        let mut current = Some(joint);
        // A malformed cycle ends the climb after one pass over the joints.
        for _ in 0..=self.joints.len() {
            match current {
                Some(j) if j == ancestor => return true,
                Some(j) => current = self.joints.get(j).and_then(|joint| joint.parent),
                None => return false,
            }
        }
        false
    }
}

/// Per-joint weights in `[0, 1]`: how much of an animation layer or a pose override reaches
/// each joint. Missing entries count as 0.
#[derive(Debug, Clone, PartialEq)]
pub struct JointMask {
    pub weights: Vec<f32>,
}

impl JointMask {
    /// Every one of `joints` joints, fully.
    pub fn all(joints: usize) -> Self {
        Self {
            weights: vec![1.0; joints],
        }
    }

    pub fn none(joints: usize) -> Self {
        Self {
            weights: vec![0.0; joints],
        }
    }

    /// `root` and every joint below it, fully; the rest not at all. An upper-body mask is
    /// `JointMask::subtree(&skeleton, skeleton.joint_index("spine")?)`.
    pub fn subtree(skeleton: &Skeleton, root: usize) -> Self {
        Self {
            weights: (0..skeleton.joints.len())
                .map(|joint| {
                    if skeleton.is_below(joint, root) {
                        1.0
                    } else {
                        0.0
                    }
                })
                .collect(),
        }
    }

    pub fn weight(&self, joint: usize) -> f32 {
        self.weights.get(joint).copied().unwrap_or(0.0)
    }

    pub fn set(&mut self, joint: usize, weight: f32) {
        if joint >= self.weights.len() {
            self.weights.resize(joint + 1, 0.0);
        }
        self.weights[joint] = weight.clamp(0.0, 1.0);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Keyframes {
    Translation(Vec<Vec3>),
    Rotation(Vec<Quat>),
    Scale(Vec<Vec3>),
}

/// Keyframes for one property of one joint.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub joint: usize,
    /// Increasing times in seconds.
    pub times: Vec<f32>,
    pub values: Keyframes,
    /// Hold each value until the next key instead of interpolating.
    pub step: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationClip {
    pub name: String,
    /// Time of the last keyframe.
    pub duration: f32,
    pub channels: Vec<Channel>,
}

impl AnimationClip {
    /// Writes the clip's pose at `time` (seconds, clamped to the clip) over `poses`.
    /// Joints without channels keep their values.
    pub fn sample(&self, time: f32, poses: &mut [JointPose]) {
        let time = time.clamp(0.0, self.duration.max(0.0));
        for channel in &self.channels {
            let Some(pose) = poses.get_mut(channel.joint) else {
                continue;
            };
            let Some((i, t)) = key_position(&channel.times, time, channel.step) else {
                continue;
            };
            match &channel.values {
                Keyframes::Translation(values) => {
                    if let Some(v) = interpolate(values, i, t, Vec3::lerp) {
                        pose.translation = v;
                    }
                }
                Keyframes::Rotation(values) => {
                    if let Some(q) = interpolate(values, i, t, Quat::slerp) {
                        pose.rotation = q.normalize();
                    }
                }
                Keyframes::Scale(values) => {
                    if let Some(v) = interpolate(values, i, t, Vec3::lerp) {
                        pose.scale = v;
                    }
                }
            }
        }
    }
}

/// The key before `time` and how far towards the next one it is.
fn key_position(times: &[f32], time: f32, step: bool) -> Option<(usize, f32)> {
    let last = times.len().checked_sub(1)?;
    if time <= times[0] {
        return Some((0, 0.0));
    }
    if time >= times[last] {
        return Some((last, 0.0));
    }
    let next = times.partition_point(|&t| t <= time);
    let i = next - 1;
    if step {
        return Some((i, 0.0));
    }
    let span = times[next] - times[i];
    Some((
        i,
        if span > 0.0 {
            (time - times[i]) / span
        } else {
            0.0
        },
    ))
}

fn interpolate<T: Copy>(values: &[T], i: usize, t: f32, mix: impl Fn(T, T, f32) -> T) -> Option<T> {
    let a = *values.get(i)?;
    match values.get(i + 1) {
        Some(&b) if t > 0.0 => Some(mix(a, b, t)),
        _ => Some(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_joint_arm() -> Skeleton {
        Skeleton {
            joints: vec![
                Joint {
                    name: "shoulder".into(),
                    parent: None,
                    rest: JointPose::default(),
                },
                Joint {
                    name: "elbow".into(),
                    parent: Some(0),
                    rest: JointPose {
                        translation: Vec3::new(1.0, 0.0, 0.0),
                        ..Default::default()
                    },
                },
            ],
            inverse_bind: vec![
                Mat4::IDENTITY,
                Mat4::from_translation(Vec3::new(-1.0, 0.0, 0.0)),
            ],
            root: Mat4::IDENTITY,
        }
    }

    #[test]
    fn rest_pose_gives_identity_skinning() {
        let arm = two_joint_arm();
        for matrix in arm.palette(&arm.rest_pose()) {
            assert!(matrix.abs_diff_eq(Mat4::IDENTITY, 1e-6), "{matrix}");
        }
        assert_eq!(arm.joint_index("elbow"), Some(1));
    }

    #[test]
    fn rotating_the_parent_moves_the_child() {
        let arm = two_joint_arm();
        let clip = AnimationClip {
            name: "raise".into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 0,
                times: vec![0.0, 1.0],
                values: Keyframes::Rotation(vec![
                    Quat::IDENTITY,
                    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                ]),
                step: false,
            }],
        };
        let mut pose = arm.rest_pose();
        clip.sample(1.0, &mut pose);
        let palette = arm.palette(&pose);
        // A vertex at the elbow's bind position (1, 0, 0) ends up straight above the shoulder.
        let moved = palette[1].transform_point3(Vec3::new(1.0, 0.0, 0.0));
        assert!(moved.abs_diff_eq(Vec3::new(0.0, 1.0, 0.0), 1e-5), "{moved}");

        let mut half = arm.rest_pose();
        clip.sample(0.5, &mut half);
        let angle = half[0].rotation.to_axis_angle().1;
        assert!((angle - std::f32::consts::FRAC_PI_4).abs() < 1e-4);
        let mut late = arm.rest_pose();
        clip.sample(5.0, &mut late);
        assert!(
            late[0].rotation.abs_diff_eq(pose[0].rotation, 1e-6),
            "clamped to the end"
        );
    }

    #[test]
    fn masks_follow_the_hierarchy() {
        let arm = two_joint_arm();
        assert!(arm.is_below(1, 0) && arm.is_below(0, 0) && !arm.is_below(0, 1));
        assert_eq!(JointMask::subtree(&arm, 1).weights, [0.0, 1.0]);
        assert_eq!(JointMask::subtree(&arm, 0).weights, [1.0, 1.0]);
        let mut mask = JointMask::none(2);
        mask.set(3, 2.0);
        assert_eq!(mask.weights, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(mask.weight(7), 0.0);
        assert_eq!(JointMask::all(2).weight(1), 1.0);
    }

    #[test]
    fn keys_step_and_blend() {
        assert_eq!(key_position(&[0.0, 1.0, 2.0], 1.5, false), Some((1, 0.5)));
        assert_eq!(key_position(&[0.0, 1.0, 2.0], 1.5, true), Some((1, 0.0)));
        assert_eq!(key_position(&[0.5], 0.0, false), Some((0, 0.0)));
        assert_eq!(key_position(&[], 0.0, false), None);
        let a = JointPose::default();
        let b = JointPose {
            translation: Vec3::new(2.0, 0.0, 0.0),
            ..Default::default()
        };
        assert_eq!(a.lerp(&b, 0.25).translation.x, 0.5);
    }
}
