//! Retargeting: a clip made for one humanoid, played on another.
//!
//! Both skeletons are described by a [`RetargetProfile`] -- which joint plays which
//! [`HumanoidRole`] -- and the clip is baked for the target once, at load. For every role
//! both have, the target's bone is turned by what the source's bone turned by, in model
//! space, after lining the two bones up at rest: a skeleton authored in a T-pose and one in
//! an A-pose, with their bones rolled differently and their limbs of different lengths,
//! end up pointing their bones the same way at every sample. The hips' travel is scaled by
//! the ratio of the hips' heights, so a short character takes short steps and its feet stay
//! on the ground. Joints with no role (twist bones, helpers) follow their parents at rest.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::humanoid::HumanoidRole;

/// The suffix of a retarget profile file.
pub const RETARGET_SUFFIX: &str = ".retarget.ron";

/// Which joint plays which role (`*.retarget.ron`). Roles are written by their canonical
/// names (`leftLowerArm`), joints by their names in the skeleton.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RetargetProfile {
    pub roles: BTreeMap<String, String>,
}

impl RetargetProfile {
    /// The profile a skeleton's joint names suggest: the first joint recognised for each
    /// role. What the engine uses when a character names no profile, and what the editor
    /// offers to start a hand-made one from.
    pub fn detect(skeleton: &Skeleton) -> Self {
        let dialect = crate::humanoid::Dialect::of(skeleton);
        let mut roles = BTreeMap::new();
        for joint in &skeleton.joints {
            if let Some(role) = HumanoidRole::from_name_in(&joint.name, dialect) {
                roles
                    .entry(role.to_string())
                    .or_insert_with(|| joint.name.clone());
            }
        }
        Self { roles }
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let profile: Self =
            ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        if let Some(name) = profile
            .roles
            .keys()
            .find(|n| HumanoidRole::parse(n).is_none())
        {
            return Err(format!(
                "`{}`: `{name}` is not a humanoid role (roles are named like `leftLowerArm`)",
                path.display()
            ));
        }
        Ok(profile)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("retarget profiles always serialize")
    }

    /// The joint index of each role this skeleton has.
    fn resolve(&self, skeleton: &Skeleton) -> BTreeMap<HumanoidRole, usize> {
        self.roles
            .iter()
            .filter_map(|(role, joint)| {
                Some((HumanoidRole::parse(role)?, skeleton.joint_index(joint)?))
            })
            .collect()
    }
}

/// Whether a humanoid is recognisable in the profile: hips and at least one limb.
pub fn is_humanoid(profile: &RetargetProfile) -> bool {
    profile.roles.contains_key("hips")
        && profile
            .roles
            .keys()
            .any(|role| role.ends_with("UpperLeg") || role.ends_with("UpperArm"))
}

struct Rest {
    /// Model-space rotation and position of each joint at rest.
    rotations: Vec<Quat>,
    positions: Vec<Vec3>,
}

fn rest_of(skeleton: &Skeleton) -> Rest {
    let globals = skeleton.global_poses(&skeleton.rest_pose());
    Rest {
        rotations: globals.iter().map(rotation_of).collect(),
        positions: globals
            .iter()
            .map(|m| m.transform_point3(Vec3::ZERO))
            .collect(),
    }
}

fn rotation_of(matrix: &Mat4) -> Quat {
    matrix.to_scale_rotation_translation().1
}

/// Bakes `clip`, made for `source`, into a clip for `target`, sampled `rate` times a second.
/// Morph channels carry over as they are (shapes are matched by name elsewhere). Returns
/// `None` when the two skeletons share no roles at all.
pub fn retarget_clip(
    clip: &AnimationClip,
    source: (&Skeleton, &RetargetProfile),
    target: (&Skeleton, &RetargetProfile),
    rate: f32,
) -> Option<AnimationClip> {
    let (source_skeleton, target_skeleton) = (source.0, target.0);
    let source_roles = source.1.resolve(source_skeleton);
    let target_roles = target.1.resolve(target_skeleton);
    // Target joint -> (source joint, the rotation that lines the two bones up at rest).
    let (source_rest, target_rest) = (rest_of(source_skeleton), rest_of(target_skeleton));
    let direction = |rest: &Rest, roles: &BTreeMap<HumanoidRole, usize>, role: HumanoidRole| {
        let from = rest.positions[*roles.get(&role)?];
        let to = rest.positions[*roles.get(&role.points_at()?)?];
        (to - from).try_normalize()
    };
    let mut pairs: BTreeMap<usize, (usize, Quat)> = BTreeMap::new();
    for (&role, &target_joint) in &target_roles {
        let Some(&source_joint) = source_roles.get(&role) else {
            continue;
        };
        let align = match (
            direction(&source_rest, &source_roles, role),
            direction(&target_rest, &target_roles, role),
        ) {
            (Some(source_dir), Some(target_dir)) => Quat::from_rotation_arc(target_dir, source_dir),
            _ => Quat::IDENTITY,
        };
        pairs.insert(target_joint, (source_joint, align));
    }
    if pairs.is_empty() {
        return None;
    }

    let hips = target_roles
        .get(&HumanoidRole::Hips)
        .zip(source_roles.get(&HumanoidRole::Hips));
    let stride = hips.map_or(1.0, |(&t, &s)| {
        let (t, s) = (target_rest.positions[t].y, source_rest.positions[s].y);
        if s.abs() > 1e-4 { t / s } else { 1.0 }
    });

    let samples = ((clip.duration * rate).ceil() as usize).max(1);
    let times: Vec<f32> = (0..=samples)
        .map(|i| (i as f32 / rate).min(clip.duration))
        .collect();
    let order = target_skeleton.depth_order();
    let target_rest_pose = target_skeleton.rest_pose();
    let mut rotations: Vec<Vec<Quat>> = vec![Vec::with_capacity(times.len()); order.len()];
    let mut hips_travel: Vec<Vec3> = Vec::with_capacity(times.len());

    for &time in &times {
        let mut pose = source_skeleton.rest_pose();
        clip.sample(time, &mut pose);
        let source_globals = source_skeleton.global_poses(&pose);
        let mut globals = vec![Quat::IDENTITY; order.len()];
        let root = rotation_of(&target_skeleton.root);
        for &joint in &order {
            let parent = target_skeleton.joints[joint]
                .parent
                .map_or(root, |parent| globals[parent]);
            let global = match pairs.get(&joint) {
                Some(&(source_joint, align)) => {
                    let turned = rotation_of(&source_globals[source_joint])
                        * source_rest.rotations[source_joint].inverse();
                    turned * align * target_rest.rotations[joint]
                }
                None => parent * target_rest_pose[joint].rotation,
            };
            globals[joint] = global.normalize();
            rotations[joint].push((parent.inverse() * global).normalize());
        }
        if let Some((_, &source_hips)) = hips {
            let moved = source_globals[source_hips].transform_point3(Vec3::ZERO)
                - source_rest.positions[source_hips];
            hips_travel.push(moved * stride);
        }
    }

    let mut channels = Vec::new();
    for &joint in &order {
        let rest = target_rest_pose[joint].rotation;
        // A joint that never leaves its rest needs no channel.
        if rotations[joint]
            .iter()
            .all(|q| q.abs_diff_eq(rest, 1e-6) || q.abs_diff_eq(-rest, 1e-6))
        {
            continue;
        }
        channels.push(Channel {
            joint,
            times: times.clone(),
            values: Keyframes::Rotation(std::mem::take(&mut rotations[joint])),
            step: false,
        });
    }
    if let Some((&target_hips, _)) = hips {
        // Model-space travel into the hips' parent's space.
        let parent = target_skeleton.joints[target_hips]
            .parent
            .map_or(rotation_of(&target_skeleton.root), |parent| {
                target_rest.rotations[parent]
            });
        let rest = target_rest_pose[target_hips].translation;
        channels.push(Channel {
            joint: target_hips,
            times: times.clone(),
            values: Keyframes::Translation(
                hips_travel
                    .iter()
                    .map(|&moved| rest + parent.inverse() * moved)
                    .collect(),
            ),
            step: false,
        });
    }
    Some(AnimationClip {
        name: clip.name.clone(),
        duration: clip.duration,
        channels,
        morph_channels: clip.morph_channels.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::{Joint, JointPose};

    /// A humanoid from the hips to the hands and feet. `names` picks the convention, `roll`
    /// turns every bone about its own length (a different rig's bone axes), `arms_down`
    /// makes it an A-pose, `scale` its size.
    fn humanoid(names: &[&str; 9], roll: f32, arms_down: f32, scale: f32) -> Skeleton {
        let bones: [(Option<usize>, Vec3); 9] = [
            (None, Vec3::new(0.0, 1.0, 0.0)),
            (Some(0), Vec3::new(0.0, 0.3, 0.0)),
            (Some(1), Vec3::new(0.0, 0.3, 0.0)),
            (Some(1), Vec3::new(-0.2, 0.2, 0.0)),
            (Some(3), Vec3::new(-0.3, 0.0, 0.0)),
            (Some(4), Vec3::new(-0.3, 0.0, 0.0)),
            (Some(0), Vec3::new(-0.1, 0.0, 0.0)),
            (Some(6), Vec3::new(0.0, -0.5, 0.0)),
            (Some(7), Vec3::new(0.0, -0.5, 0.0)),
        ];
        // Model-space placement first, then local poses with the rolled bone frames.
        let arm = Quat::from_rotation_z(arms_down);
        let mut positions = Vec::new();
        for (index, (parent, offset)) in bones.iter().enumerate() {
            let offset = if (4..=5).contains(&index) {
                arm * *offset
            } else {
                *offset
            };
            positions.push(parent.map_or(Vec3::ZERO, |p: usize| positions[p]) + offset * scale);
        }
        let frames: Vec<Quat> = (0..bones.len())
            .map(|index| Quat::from_rotation_y(roll * (index as f32 + 1.0)))
            .collect();
        let joints = bones
            .iter()
            .enumerate()
            .map(|(index, (parent, _))| {
                let (parent_frame, parent_position) =
                    parent.map_or((Quat::IDENTITY, Vec3::ZERO), |p| (frames[p], positions[p]));
                Joint {
                    name: names[index].into(),
                    parent: *parent,
                    rest: JointPose {
                        translation: parent_frame.inverse() * (positions[index] - parent_position),
                        rotation: parent_frame.inverse() * frames[index],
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

    const MIXAMO: [&str; 9] = [
        "mixamorig:Hips",
        "mixamorig:Spine",
        "mixamorig:Head",
        "mixamorig:LeftShoulder",
        "mixamorig:LeftArm",
        "mixamorig:LeftForeArm",
        "mixamorig:LeftUpLeg",
        "mixamorig:LeftLeg",
        "mixamorig:LeftFoot",
    ];
    const BLENDER: [&str; 9] = [
        "pelvis",
        "spine",
        "head",
        "shoulder.L",
        "upper_arm.L",
        "forearm.L",
        "thigh.L",
        "shin.L",
        "foot.L",
    ];

    fn bone_directions(skeleton: &Skeleton, clip: &AnimationClip, time: f32) -> Vec<Vec3> {
        let mut pose = skeleton.rest_pose();
        clip.sample(time, &mut pose);
        let globals = skeleton.global_poses(&pose);
        let at = |joint: usize| globals[joint].transform_point3(Vec3::ZERO);
        // Upper arm, forearm (shoulder to elbow is 3->4, elbow to wrist 4->5), thigh, shin.
        [(3, 4), (4, 5), (6, 7), (7, 8)]
            .iter()
            .map(|&(from, to)| (at(to) - at(from)).normalize())
            .collect()
    }

    #[test]
    fn a_mixamo_named_and_a_blender_named_skeleton_play_one_clip_within_a_degree() {
        // The source stands in a T-pose; the target in an A-pose, with every bone rolled
        // about its length, and four fifths the size.
        let source = humanoid(&MIXAMO, 0.0, 0.0, 1.0);
        let target = humanoid(&BLENDER, 0.37, 0.6, 0.8);
        let (source_profile, target_profile) = (
            RetargetProfile::detect(&source),
            RetargetProfile::detect(&target),
        );
        assert!(is_humanoid(&source_profile) && is_humanoid(&target_profile));
        assert_eq!(target_profile.roles["leftLowerArm"], "forearm.L");

        let key = |joint: usize, a: Quat, b: Quat| Channel {
            joint,
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![a, b]),
            step: false,
        };
        let walk = AnimationClip {
            name: "Walk".into(),
            duration: 1.0,
            channels: vec![
                key(4, Quat::IDENTITY, Quat::from_rotation_y(1.0)),
                key(5, Quat::IDENTITY, Quat::from_rotation_z(-0.7)),
                key(6, Quat::from_rotation_x(0.6), Quat::from_rotation_x(-0.6)),
                key(7, Quat::IDENTITY, Quat::from_rotation_x(0.9)),
                Channel {
                    joint: 0,
                    times: vec![0.0, 1.0],
                    values: Keyframes::Translation(vec![
                        Vec3::new(0.0, 1.0, 0.0),
                        Vec3::new(0.0, 0.9, -1.0),
                    ]),
                    step: false,
                },
            ],
            morph_channels: Vec::new(),
        };
        let baked = retarget_clip(
            &walk,
            (&source, &source_profile),
            (&target, &target_profile),
            30.0,
        )
        .expect("the skeletons share roles");

        for step in 0..=10 {
            let time = step as f32 / 10.0;
            let expected = bone_directions(&source, &walk, time);
            let actual = bone_directions(&target, &baked, time);
            for (a, b) in expected.iter().zip(&actual) {
                let degrees = a.angle_between(*b).to_degrees();
                assert!(degrees < 1.0, "{degrees} degrees apart at {time}");
            }
        }
        // The hips travel four fifths as far, and sink four fifths as much.
        let mut pose = target.rest_pose();
        baked.sample(1.0, &mut pose);
        assert!(
            pose[0]
                .translation
                .abs_diff_eq(Vec3::new(0.0, 0.72, -0.8), 1e-4),
            "{}",
            pose[0].translation
        );
        assert!(
            retarget_clip(
                &walk,
                (&source, &source_profile),
                (&target, &RetargetProfile::default()),
                30.0
            )
            .is_none()
        );
    }

    #[test]
    fn profiles_round_trip_and_reject_unknown_roles() {
        let profile = RetargetProfile::detect(&humanoid(&BLENDER, 0.0, 0.0, 1.0));
        let path = Path::new("hero.retarget.ron");
        assert_eq!(
            RetargetProfile::parse(&profile.to_ron(), path).unwrap(),
            profile
        );
        let error = RetargetProfile::parse("(roles: {\"tail\": \"tail_01\"})", path).unwrap_err();
        assert!(error.contains("`tail` is not a humanoid role"), "{error}");
    }
}
