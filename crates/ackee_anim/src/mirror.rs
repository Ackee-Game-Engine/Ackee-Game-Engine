//! Mirrored clips (Phase 80c): a turn to the left made into a turn to the right, so a
//! motion-matching database holds both without anyone animating the second.
//!
//! The mirror is the model's YZ plane (x to -x), which is left to right for a character
//! modelled facing along Z, as glTF's are. Each joint takes its counterpart's model-space
//! transform reflected in the plane -- `leftFoot` plays what `rightFoot` did -- found by name
//! ([`mirror_name`]: `Left`/`Right`, `left`/`right`, `L`/`R` and `l`/`r` as a word or a
//! suffix, `.L`/`.R`, `_l`/`_r`); a joint with no counterpart (the spine, the head) mirrors
//! itself. The mirrored clip is baked at a rate, every joint keyed, root travel included (so
//! a step to the left goes to the right). A skeleton whose rest pose is not symmetric
//! mirrors its asymmetry too.

use ackee_asset::animation::{AnimationClip, Channel, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Vec3, Vec4};

/// The name of a joint's counterpart on the other side, if the name says which side it is.
pub fn mirror_name(name: &str) -> Option<String> {
    const WORDS: [(&str, &str); 4] = [
        ("Left", "Right"),
        ("left", "right"),
        ("LEFT", "RIGHT"),
        ("Right", "Left"),
    ];
    for (a, b) in WORDS
        .iter()
        .chain([("right", "left"), ("RIGHT", "LEFT")].iter())
    {
        if name.contains(a) {
            return Some(name.replacen(a, b, 1));
        }
    }
    // A side as a separated letter: a prefix (`L_arm`, `l.arm`) or a suffix (`arm_L`, `arm.l`,
    // `arm L`).
    let swap = |c: char| match c {
        'L' => Some('R'),
        'R' => Some('L'),
        'l' => Some('r'),
        'r' => Some('l'),
        _ => None,
    };
    let separator = |c: char| matches!(c, '_' | '.' | ' ' | '-');
    let chars: Vec<char> = name.chars().collect();
    if chars.len() >= 2 {
        let last = chars[chars.len() - 1];
        if separator(chars[chars.len() - 2])
            && let Some(other) = swap(last)
        {
            let mut out: String = chars[..chars.len() - 1].iter().collect();
            out.push(other);
            return Some(out);
        }
        if separator(chars[1])
            && let Some(other) = swap(chars[0])
        {
            let mut out = String::new();
            out.push(other);
            out.extend(&chars[1..]);
            return Some(out);
        }
    }
    None
}

/// Each joint's counterpart: the joint its mirrored name names, or itself.
pub fn mirror_pairs(skeleton: &Skeleton) -> Vec<usize> {
    (0..skeleton.joints.len())
        .map(|joint| {
            mirror_name(&skeleton.joints[joint].name)
                .and_then(|name| skeleton.joint_index(&name))
                .unwrap_or(joint)
        })
        .collect()
}

/// Reflects a model-space transform in the YZ plane.
fn reflect(matrix: &Mat4) -> Mat4 {
    let m = Mat4::from_cols(Vec4::new(-1.0, 0.0, 0.0, 0.0), Vec4::Y, Vec4::Z, Vec4::W);
    m * *matrix * m
}

/// The pose that mirrors `pose`, as local transforms.
pub fn mirror_pose(skeleton: &Skeleton, pairs: &[usize], pose: &[JointPose]) -> Vec<JointPose> {
    let globals = skeleton.global_poses(pose);
    let mirrored: Vec<Mat4> = (0..skeleton.joints.len())
        .map(|joint| reflect(&globals[pairs[joint]]))
        .collect();
    (0..skeleton.joints.len())
        .map(|joint| {
            let parent = skeleton.joints[joint]
                .parent
                .map_or(skeleton.root, |p| mirrored[p]);
            let (scale, rotation, translation) =
                (parent.inverse() * mirrored[joint]).to_scale_rotation_translation();
            JointPose {
                translation,
                rotation: rotation.normalize(),
                scale: scale.abs().max(Vec3::splat(1e-6)),
            }
        })
        .collect()
}

/// `clip` mirrored left to right, baked `rate` times a second, named `name`.
pub fn mirror_clip(
    skeleton: &Skeleton,
    clip: &AnimationClip,
    rate: f32,
    name: &str,
) -> AnimationClip {
    let rate = if rate > 0.0 && rate.is_finite() {
        rate
    } else {
        30.0
    };
    let pairs = mirror_pairs(skeleton);
    let duration = clip.duration.max(0.0);
    let samples = ((duration * rate).ceil() as usize).max(1) + 1;
    let times: Vec<f32> = (0..samples)
        .map(|i| (i as f32 / rate).min(duration))
        .collect();
    let count = skeleton.joints.len();
    let mut rotations = vec![Vec::with_capacity(samples); count];
    let mut translations = vec![Vec::with_capacity(samples); count];
    for &time in &times {
        let mut pose = skeleton.rest_pose();
        clip.sample(time, &mut pose);
        for (joint, local) in mirror_pose(skeleton, &pairs, &pose).into_iter().enumerate() {
            rotations[joint].push(local.rotation);
            translations[joint].push(local.translation);
        }
    }
    let mut channels = Vec::with_capacity(count * 2);
    for joint in 0..count {
        channels.push(Channel {
            joint,
            times: times.clone(),
            values: Keyframes::Rotation(std::mem::take(&mut rotations[joint])),
            step: false,
        });
        channels.push(Channel {
            joint,
            times: times.clone(),
            values: Keyframes::Translation(std::mem::take(&mut translations[joint])),
            step: false,
        });
    }
    AnimationClip {
        name: name.to_owned(),
        duration,
        channels,
        morph_channels: clip.morph_channels.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;
    use glam::Quat;

    #[test]
    fn sides_are_found_in_the_usual_spellings() {
        for (a, b) in [
            ("leftFoot", "rightFoot"),
            ("RightHand", "LeftHand"),
            ("thigh_L", "thigh_R"),
            ("arm.r", "arm.l"),
            ("L_ear", "R_ear"),
            ("mixamorig:LeftArm", "mixamorig:RightArm"),
        ] {
            assert_eq!(mirror_name(a).as_deref(), Some(b), "{a}");
        }
        assert_eq!(mirror_name("spine"), None);
        assert_eq!(mirror_name("Hips"), None);
    }

    fn joint(name: &str, parent: Option<usize>, at: Vec3) -> Joint {
        Joint {
            name: name.into(),
            parent,
            rest: JointPose {
                translation: at,
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_left_arm_raised_mirrors_into_the_right_and_back() {
        let skeleton = Skeleton {
            joints: vec![
                joint("hips", None, Vec3::new(0.0, 1.0, 0.0)),
                joint("arm_L", Some(0), Vec3::new(0.3, 0.4, 0.0)),
                joint("hand_L", Some(1), Vec3::new(0.3, 0.0, 0.0)),
                joint("arm_R", Some(0), Vec3::new(-0.3, 0.4, 0.0)),
                joint("hand_R", Some(3), Vec3::new(-0.3, 0.0, 0.0)),
            ],
            ..Default::default()
        };
        let pairs = mirror_pairs(&skeleton);
        assert_eq!(pairs, [0, 3, 4, 1, 2]);
        let mut pose = skeleton.rest_pose();
        pose[1].rotation = Quat::from_rotation_z(0.8);
        pose[0].translation.x += 0.25;
        let mirrored = mirror_pose(&skeleton, &pairs, &pose);
        let (a, b) = (
            skeleton.global_poses(&pose),
            skeleton.global_poses(&mirrored),
        );
        let at = |m: &Mat4| m.transform_point3(Vec3::ZERO);
        let flip = |v: Vec3| Vec3::new(-v.x, v.y, v.z);
        assert!(
            at(&b[4]).distance(flip(at(&a[2]))) < 1e-5,
            "the right hand is the left's mirror"
        );
        assert!(
            at(&b[0]).distance(flip(at(&a[0]))) < 1e-5,
            "the travel goes the other way"
        );
        let back = mirror_pose(&skeleton, &pairs, &mirrored);
        for (p, q) in back.iter().zip(&pose) {
            assert!(p.translation.distance(q.translation) < 1e-5);
            assert!(p.rotation.dot(q.rotation).abs() > 1.0 - 1e-5);
        }
    }
}
