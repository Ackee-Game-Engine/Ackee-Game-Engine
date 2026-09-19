//! The clips the base human does not have: two get-ups and a breath.
//!
//! The base ships a walk and an idle, which is enough to stand and to stroll and nothing like
//! enough to fall over and stand up again. These three are generated on the baked skeleton and
//! added to the same model, so the character still has one file and no clip in the sample came
//! from anywhere but this function.
//!
//! `GetUpFront` and `GetUpBack` are the names `ackee_ragdoll` looks for when a knockdown ends
//! — a get-up with no clip of that name blends to whatever is playing and says so in the log —
//! so they are named for the ragdoll rather than for the graph, and the graph's `GetUp` state
//! plays `GetUpFront`.

use ackee_asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use ackee_core::math::{Quat, Vec3};

/// The get-ups and the breath, in the order they are added to the model.
pub fn extra(skeleton: &Skeleton) -> Vec<AnimationClip> {
    vec![
        get_up("GetUpFront", -1.0),
        get_up("GetUpBack", 1.0),
        breath(),
    ]
    .into_iter()
    .map(|clip| resolve(clip, skeleton))
    .collect()
}

/// A clip described by joint name, before the names are looked up.
struct Draft {
    name: &'static str,
    duration: f32,
    channels: Vec<(&'static str, Vec<f32>, Keyframes)>,
}

/// Looks every joint name up on the skeleton, dropping channels for joints it has not got.
fn resolve(draft: Draft, skeleton: &Skeleton) -> AnimationClip {
    AnimationClip {
        name: draft.name.to_owned(),
        duration: draft.duration,
        channels: draft
            .channels
            .into_iter()
            .filter_map(|(joint, times, values)| {
                Some(Channel {
                    joint: skeleton.joint_index(joint)?,
                    times,
                    values,
                    step: false,
                })
            })
            .collect(),
        morph_channels: Vec::new(),
    }
}

/// Degrees about X as a rotation, which is the only axis any of this needs.
fn pitch(degrees: f32) -> Quat {
    Quat::from_rotation_x(degrees.to_radians())
}

/// Rising from the floor to standing in one and a half seconds.
///
/// `lying` is which way up the character is: -1 face down (the hips pitched forward onto the
/// front), +1 face up. Both end in the rest pose, because the state that follows a get-up is
/// the idle and a get-up that ends anywhere else pops into it.
fn get_up(name: &'static str, lying: f32) -> Draft {
    let times = vec![0.0, 0.45, 0.95, 1.5];
    let hips_pitch = 84.0 * lying;
    Draft {
        name,
        duration: 1.5,
        channels: vec![
            (
                "hips",
                times.clone(),
                Keyframes::Translation(vec![
                    // Flat on the floor, then up onto one knee, then standing.
                    Vec3::new(0.0, 0.180, 0.0),
                    Vec3::new(0.0, 0.430, 0.020),
                    Vec3::new(0.0, 0.840, 0.010),
                    Vec3::new(0.0, 0.982, 0.0),
                ]),
            ),
            (
                "hips",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(hips_pitch),
                    pitch(hips_pitch * 0.45),
                    pitch(-14.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "spine",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-18.0 * lying),
                    pitch(22.0),
                    pitch(10.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "chest",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-12.0 * lying),
                    pitch(14.0),
                    pitch(6.0),
                    Quat::IDENTITY,
                ]),
            ),
            // The legs fold under the body and then push it up.
            (
                "leftUpperLeg",
                times.clone(),
                Keyframes::Rotation(vec![pitch(18.0), pitch(74.0), pitch(36.0), Quat::IDENTITY]),
            ),
            (
                "leftLowerLeg",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-24.0),
                    pitch(-96.0),
                    pitch(-42.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "rightUpperLeg",
                times.clone(),
                Keyframes::Rotation(vec![pitch(12.0), pitch(52.0), pitch(22.0), Quat::IDENTITY]),
            ),
            (
                "rightLowerLeg",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-20.0),
                    pitch(-70.0),
                    pitch(-28.0),
                    Quat::IDENTITY,
                ]),
            ),
            // The arms take the weight at the start and fall to the sides by the end.
            (
                "leftUpperArm",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-52.0),
                    pitch(-34.0),
                    pitch(-12.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "rightUpperArm",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-52.0),
                    pitch(-34.0),
                    pitch(-12.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "leftLowerArm",
                times.clone(),
                Keyframes::Rotation(vec![
                    pitch(-64.0),
                    pitch(-40.0),
                    pitch(-14.0),
                    Quat::IDENTITY,
                ]),
            ),
            (
                "rightLowerArm",
                times,
                Keyframes::Rotation(vec![
                    pitch(-64.0),
                    pitch(-40.0),
                    pitch(-14.0),
                    Quat::IDENTITY,
                ]),
            ),
        ],
    }
}

/// A four-second breath, played as an additive layer over whatever the body is doing.
///
/// An additive pose is measured against the rest pose, so this clip is exactly the deviation
/// from rest the layer adds: a chest that rises and falls and shoulders that follow it a
/// little, and nothing else, whether she is standing still or walking.
fn breath() -> Draft {
    let times = vec![0.0, 1.6, 2.4, 4.0];
    Draft {
        name: "Breathe",
        duration: 4.0,
        channels: vec![
            (
                "chest",
                times.clone(),
                Keyframes::Rotation(vec![pitch(0.0), pitch(-2.1), pitch(-1.5), pitch(0.0)]),
            ),
            (
                "upperChest",
                times.clone(),
                Keyframes::Rotation(vec![pitch(0.0), pitch(-1.4), pitch(-1.0), pitch(0.0)]),
            ),
            (
                "leftShoulder",
                times.clone(),
                Keyframes::Rotation(vec![pitch(0.0), pitch(-0.9), pitch(-0.6), pitch(0.0)]),
            ),
            (
                "rightShoulder",
                times,
                Keyframes::Rotation(vec![pitch(0.0), pitch(-0.9), pitch(-0.6), pitch(0.0)]),
            ),
        ],
    }
}
