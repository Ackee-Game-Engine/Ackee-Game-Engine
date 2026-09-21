//! A pose: every joint's local transform and every morph target's weight, and the three
//! ways two of them combine.

use ackee_asset::animation::{AnimationClip, JointMask, JointPose, Skeleton};
use glam::{Quat, Vec3};

/// What a character looks like at one instant: the joints in the skeleton's order, local to
/// their parents, and the morph weights in the model's order. The face rides in the pose so
/// that a smile blends, layers and cross-fades through a graph exactly as an arm does.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pose {
    pub joints: Vec<JointPose>,
    pub morphs: Vec<f32>,
}

impl Pose {
    /// The skeleton at rest, with `morphs` weights at zero.
    pub fn rest(skeleton: &Skeleton, morphs: usize) -> Self {
        Self {
            joints: skeleton.rest_pose(),
            morphs: vec![0.0; morphs],
        }
    }

    /// The rest pose with `clip` sampled over it at `time`.
    pub fn sample(skeleton: &Skeleton, morphs: usize, clip: &AnimationClip, time: f32) -> Self {
        let mut pose = Self::rest(skeleton, morphs);
        clip.sample(time, &mut pose.joints);
        clip.sample_morphs(time, &mut pose.morphs);
        pose
    }

    /// Moves this pose towards `other`: 0 leaves it, 1 replaces it.
    pub fn blend(&mut self, other: &Pose, alpha: f32) {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha == 0.0 {
            return;
        }
        for (joint, target) in self.joints.iter_mut().zip(&other.joints) {
            *joint = if alpha == 1.0 {
                *target
            } else {
                lerp_shortest(joint, target, alpha)
            };
        }
        for (weight, target) in self.morphs.iter_mut().zip(&other.morphs) {
            *weight += (target - *weight) * alpha;
        }
    }

    /// As [`Pose::blend`], with each joint's share scaled by its weight in `mask`. Morph
    /// weights follow the layer whole when the mask reaches the whole skeleton and are left
    /// alone otherwise: a wave of the arm should not drag the face along.
    pub fn blend_masked(&mut self, other: &Pose, alpha: f32, mask: &JointMask) {
        let alpha = alpha.clamp(0.0, 1.0);
        for (index, (joint, target)) in self.joints.iter_mut().zip(&other.joints).enumerate() {
            let share = alpha * mask.weight(index);
            if share > 0.0 {
                *joint = lerp_shortest(joint, target, share);
            }
        }
        if mask.weights.iter().all(|&w| w >= 1.0) {
            for (weight, target) in self.morphs.iter_mut().zip(&other.morphs) {
                *weight += (target - *weight) * alpha;
            }
        }
    }

    /// Adds what `additive` does relative to `reference` (the rest pose, normally) on top of
    /// this pose, scaled by `weight`: a breathing or leaning clip over whatever is playing.
    pub fn add(&mut self, additive: &Pose, reference: &Pose, weight: f32) {
        if weight == 0.0 {
            return;
        }
        let joints = self
            .joints
            .iter_mut()
            .zip(&additive.joints)
            .zip(&reference.joints);
        for ((joint, add), rest) in joints {
            let delta = rest.rotation.inverse() * add.rotation;
            joint.rotation = (joint.rotation * Quat::IDENTITY.slerp(delta, weight)).normalize();
            joint.translation += (add.translation - rest.translation) * weight;
            joint.scale += (add.scale - rest.scale) * weight;
        }
        let morphs = self
            .morphs
            .iter_mut()
            .zip(&additive.morphs)
            .zip(&reference.morphs);
        for ((morph, add), rest) in morphs {
            *morph += (add - rest) * weight;
        }
    }
}

/// Interpolates the short way round: two quaternions on opposite hemispheres are the same
/// rotation, and blending them as they stand would swing the joint the long way.
fn lerp_shortest(a: &JointPose, b: &JointPose, t: f32) -> JointPose {
    let target = if a.rotation.dot(b.rotation) < 0.0 {
        -b.rotation
    } else {
        b.rotation
    };
    JointPose {
        translation: a.translation.lerp(b.translation, t),
        rotation: a.rotation.slerp(target, t).normalize(),
        scale: a.scale.lerp(b.scale, t),
    }
}

/// How far the root travelled in one tick, in the character's space: what root motion hands
/// to the character controller instead of leaving in the pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootMotion {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl Default for RootMotion {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        }
    }
}

impl RootMotion {
    pub fn blend(&mut self, other: &RootMotion, alpha: f32) {
        self.translation = self.translation.lerp(other.translation, alpha);
        self.rotation = self.rotation.slerp(other.rotation, alpha).normalize();
    }

    pub fn scaled(&self, weight: f32) -> Self {
        Self {
            translation: self.translation * weight,
            rotation: Quat::IDENTITY.slerp(self.rotation, weight),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(angle: f32, morph: f32) -> Pose {
        Pose {
            joints: vec![JointPose {
                rotation: Quat::from_rotation_z(angle),
                ..Default::default()
            }],
            morphs: vec![morph],
        }
    }

    #[test]
    fn blends_go_the_short_way_and_take_the_face_along() {
        let mut a = pose(0.2, 0.0);
        let mut b = pose(0.6, 1.0);
        b.joints[0].rotation = -b.joints[0].rotation;
        a.blend(&b, 0.5);
        let (_, angle) = a.joints[0].rotation.to_axis_angle();
        assert!((angle - 0.4).abs() < 1e-5, "{angle}");
        assert_eq!(a.morphs, [0.5]);
    }

    #[test]
    fn a_masked_layer_leaves_the_face_unless_it_covers_everything() {
        let mut base = pose(0.0, 0.0);
        base.blend_masked(&pose(1.0, 1.0), 1.0, &JointMask::none(1));
        assert_eq!(base, pose(0.0, 0.0));
        base.blend_masked(&pose(1.0, 1.0), 1.0, &JointMask::all(1));
        assert!(
            base.joints[0]
                .rotation
                .abs_diff_eq(Quat::from_rotation_z(1.0), 1e-6)
        );
        assert_eq!(base.morphs, [1.0]);
    }

    #[test]
    fn additive_poses_stack_on_whatever_is_playing() {
        let mut base = pose(0.5, 0.25);
        base.add(&pose(0.2, 0.5), &pose(0.0, 0.0), 0.5);
        let (_, angle) = base.joints[0].rotation.to_axis_angle();
        assert!((angle - 0.6).abs() < 1e-5, "{angle}");
        assert_eq!(base.morphs, [0.5]);
    }
}
