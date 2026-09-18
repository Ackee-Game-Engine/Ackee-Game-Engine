//! The animation clips: a breathing idle with blinks, a walk cycle and a greeting.
//!
//! Every clip loops — the last key repeats the first. Angles are degrees about the bone's own
//! axes in the bind pose, so X nods, Y turns and Z leans.

use ackee_engine::core::math::{EulerRot, Quat, Vec3};

use crate::figure::{
    CHEST, FOOT_L, FOOT_R, FOREARM_L, FOREARM_R, HAND_R, HEAD, HIPS, LID_L, LID_R, NECK, SHIN_L,
    SHIN_R, SPINE, THIGH_L, THIGH_R, UPPERARM_L, UPPERARM_R,
};
use crate::gltf::{Channel, Clip};
use crate::mesh::Bone;

/// How long the walk cycle takes and how far it carries the character, which the sample's
/// gameplay code matches so that the feet do not slide.
pub const WALK_CYCLE: f32 = 1.2;

/// A rotation track from (time, degrees about X, Y and Z) keys.
fn turn(joint: usize, keys: &[(f32, f32, f32, f32)]) -> Channel {
    Channel::Rotation(
        joint,
        keys.iter()
            .map(|&(time, x, y, z)| {
                (
                    time,
                    Quat::from_euler(
                        EulerRot::YXZ,
                        y.to_radians(),
                        x.to_radians(),
                        z.to_radians(),
                    ),
                )
            })
            .collect(),
    )
}

/// A translation track for the hips, from (time, offset from the bind pose) keys.
fn shift(skeleton: &[Bone], keys: &[(f32, Vec3)]) -> Channel {
    let rest = skeleton[HIPS].head;
    Channel::Translation(
        HIPS,
        keys.iter()
            .map(|&(time, offset)| (time, rest + offset))
            .collect(),
    )
}

/// Repeats the first key at the end of the clip and the last one at its start, so that a cycle
/// whose keys are spread around the loop still joins up.
fn wrap(keys: &mut Vec<(f32, f32, f32, f32)>, length: f32) {
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let first = keys[0];
    let last = *keys.last().expect("a track has keys");
    keys.insert(0, (0.0, last.1, last.2, last.3));
    keys.push((length, first.1, first.2, first.3));
}

/// Both eyelids closing and opening again at each of `times`, over a blink of about 0.2 s.
fn blinks(length: f32, times: &[f32]) -> Vec<Channel> {
    let mut keys = vec![(0.0f32, 0.0f32, 0.0f32, 0.0f32)];
    for &at in times {
        keys.push((at - 0.02, 0.0, 0.0, 0.0));
        keys.push((at + 0.05, -47.0, 0.0, 0.0));
        keys.push((at + 0.16, 0.0, 0.0, 0.0));
    }
    keys.push((length, 0.0, 0.0, 0.0));
    [LID_L, LID_R]
        .into_iter()
        .map(|lid| turn(lid, &keys))
        .collect()
}

/// Standing still: the chest rises and falls, the weight drifts from one leg to the other and
/// the head makes small corrections, on periods that do not line up, so the loop does not read
/// as a loop.
fn idle(skeleton: &[Bone]) -> Clip {
    const LENGTH: f32 = 6.0;
    let mut channels = vec![
        // Breathing: the chest opens on the in-breath, about every three seconds.
        turn(
            CHEST,
            &[
                (0.0, 0.0, 0.0, 0.0),
                (1.2, -1.15, 0.0, 0.0),
                (3.0, 0.15, 0.0, 0.0),
                (4.2, -1.05, 0.0, 0.0),
                (6.0, 0.0, 0.0, 0.0),
            ],
        ),
        // The weight drifts onto one leg and back.
        turn(
            HIPS,
            &[
                (0.0, 0.0, 0.0, 0.6),
                (2.4, 0.0, -0.8, 1.5),
                (4.6, 0.0, 0.5, -0.4),
                (6.0, 0.0, 0.0, 0.6),
            ],
        ),
        shift(
            skeleton,
            &[
                (0.0, Vec3::new(0.004, 0.0, 0.0)),
                (2.4, Vec3::new(0.013, -0.004, 0.0)),
                (4.6, Vec3::new(-0.006, -0.001, 0.0)),
                (6.0, Vec3::new(0.004, 0.0, 0.0)),
            ],
        ),
        turn(
            SPINE,
            &[
                (0.0, 0.0, 0.0, -0.3),
                (2.4, 0.3, 0.4, -0.9),
                (4.6, -0.2, -0.3, 0.2),
                (6.0, 0.0, 0.0, -0.3),
            ],
        ),
        // The head: a slow look around with a couple of quicker settles.
        turn(
            NECK,
            &[
                (0.0, 0.5, 0.0, 0.0),
                (1.5, 0.9, 2.6, -0.4),
                (2.6, 0.2, 2.2, -0.3),
                (3.8, -0.6, -3.4, 0.5),
                (5.0, 0.4, -1.0, 0.2),
                (6.0, 0.5, 0.0, 0.0),
            ],
        ),
        turn(
            HEAD,
            &[
                (0.0, 0.0, 0.0, 0.0),
                (1.5, 0.6, 1.8, -0.3),
                (2.6, -0.4, 1.5, -0.2),
                (3.8, 0.3, -2.2, 0.4),
                (5.0, -0.2, -0.6, 0.1),
                (6.0, 0.0, 0.0, 0.0),
            ],
        ),
    ];
    for (arm, forearm, sign) in [
        (UPPERARM_L, FOREARM_L, 1.0f32),
        (UPPERARM_R, FOREARM_R, -1.0),
    ] {
        channels.push(turn(
            arm,
            &[
                (0.0, 0.0, 0.0, -1.2 * sign),
                (2.4, -1.4, 0.0, -2.6 * sign),
                (4.6, 0.8, 0.0, -0.4 * sign),
                (6.0, 0.0, 0.0, -1.2 * sign),
            ],
        ));
        channels.push(turn(
            forearm,
            &[
                (0.0, -2.0, 0.0, 0.0),
                (2.4, -4.5, 0.0, -sign),
                (4.6, -1.0, 0.0, 0.5 * sign),
                (6.0, -2.0, 0.0, 0.0),
            ],
        ));
    }
    channels.extend(blinks(LENGTH, &[1.35, 3.9, 4.6]));
    Clip {
        name: "Idle",
        channels,
    }
}

/// A walk cycle of [`WALK_CYCLE`] seconds: two steps, with the hips dropping onto each stance
/// leg, the shoulders counter-rotating and the arms swinging.
fn walk(skeleton: &[Bone]) -> Clip {
    let length = WALK_CYCLE;
    let half = length / 2.0;
    // One leg's cycle, `phase` seconds in: contact, stance, toe-off, swing.
    let leg = |thigh: usize, shin: usize, foot: usize, phase: f32| {
        let at = |t: f32| (t + phase) % length;
        let mut thigh_keys = vec![
            (at(0.0), 26.0, 0.0, 0.0),
            (at(0.3), 6.0, 0.0, 0.0),
            (at(0.6), -18.0, 0.0, 0.0),
            (at(0.9), 8.0, 0.0, 0.0),
        ];
        let mut shin_keys = vec![
            (at(0.0), -6.0, 0.0, 0.0),
            (at(0.3), -4.0, 0.0, 0.0),
            (at(0.6), -8.0, 0.0, 0.0),
            (at(0.9), -52.0, 0.0, 0.0),
        ];
        let mut foot_keys = vec![
            (at(0.0), -14.0, 0.0, 0.0),
            (at(0.3), 2.0, 0.0, 0.0),
            (at(0.6), 18.0, 0.0, 0.0),
            (at(0.9), -6.0, 0.0, 0.0),
        ];
        for keys in [&mut thigh_keys, &mut shin_keys, &mut foot_keys] {
            wrap(keys, length);
        }
        vec![
            turn(thigh, &thigh_keys),
            turn(shin, &shin_keys),
            turn(foot, &foot_keys),
        ]
    };
    let mut channels = leg(THIGH_L, SHIN_L, FOOT_L, 0.0);
    channels.extend(leg(THIGH_R, SHIN_R, FOOT_R, half));
    channels.push(shift(
        skeleton,
        &[
            (0.0, Vec3::ZERO),
            (0.15, Vec3::new(0.012, -0.022, 0.0)),
            (0.3, Vec3::new(0.014, -0.008, 0.0)),
            (0.6, Vec3::ZERO),
            (0.75, Vec3::new(-0.012, -0.022, 0.0)),
            (0.9, Vec3::new(-0.014, -0.008, 0.0)),
            (1.2, Vec3::ZERO),
        ],
    ));
    channels.push(turn(
        HIPS,
        &[
            (0.0, 0.0, 4.5, 0.0),
            (0.3, 0.0, 3.0, -2.5),
            (0.6, 0.0, -4.5, 0.0),
            (0.9, 0.0, -3.0, 2.5),
            (1.2, 0.0, 4.5, 0.0),
        ],
    ));
    channels.push(turn(
        CHEST,
        &[
            (0.0, 1.5, -4.0, 0.0),
            (0.6, 1.5, 4.0, 0.0),
            (1.2, 1.5, -4.0, 0.0),
        ],
    ));
    channels.push(turn(
        NECK,
        &[
            (0.0, -1.0, 1.5, 0.0),
            (0.6, -1.0, -1.5, 0.0),
            (1.2, -1.0, 1.5, 0.0),
        ],
    ));
    for (arm, forearm, offset) in [
        (UPPERARM_L, FOREARM_L, 0.0f32),
        (UPPERARM_R, FOREARM_R, half),
    ] {
        let swing = |t: f32, degrees: f32| ((t + offset) % length, degrees, 0.0, 0.0);
        let mut arm_keys = vec![swing(0.0, -22.0), swing(0.6, 24.0)];
        let mut forearm_keys = vec![swing(0.0, -8.0), swing(0.3, -26.0), swing(0.6, -12.0)];
        wrap(&mut arm_keys, length);
        wrap(&mut forearm_keys, length);
        channels.push(turn(arm, &arm_keys));
        channels.push(turn(forearm, &forearm_keys));
    }
    channels.extend(blinks(length, &[0.5]));
    Clip {
        name: "Walk",
        channels,
    }
}

/// A greeting: the character turns its head, raises a hand and waves twice.
fn greet() -> Clip {
    const LENGTH: f32 = 3.2;
    let mut channels = vec![
        turn(
            UPPERARM_R,
            &[
                (0.0, 0.0, 0.0, 0.0),
                (0.5, -14.0, -8.0, 96.0),
                (2.5, -14.0, -8.0, 96.0),
                (3.2, 0.0, 0.0, 0.0),
            ],
        ),
        turn(
            FOREARM_R,
            &[
                (0.0, -2.0, 0.0, 0.0),
                (0.5, -8.0, 0.0, 34.0),
                (1.0, -8.0, 0.0, 10.0),
                (1.5, -8.0, 0.0, 40.0),
                (2.0, -8.0, 0.0, 10.0),
                (2.5, -8.0, 0.0, 34.0),
                (3.2, -2.0, 0.0, 0.0),
            ],
        ),
        turn(
            HAND_R,
            &[
                (0.0, 0.0, 0.0, 0.0),
                (0.6, 0.0, 0.0, 10.0),
                (1.2, 0.0, 0.0, -8.0),
                (1.8, 0.0, 0.0, 10.0),
                (2.4, 0.0, 0.0, -6.0),
                (3.2, 0.0, 0.0, 0.0),
            ],
        ),
        turn(
            NECK,
            &[
                (0.0, 0.5, 0.0, 0.0),
                (0.6, 2.5, -5.0, -1.5),
                (2.4, 1.5, -4.0, -1.0),
                (3.2, 0.5, 0.0, 0.0),
            ],
        ),
        turn(
            CHEST,
            &[
                (0.0, 0.0, 0.0, 0.0),
                (0.6, -1.5, -3.0, 0.0),
                (2.4, -1.0, -2.5, 0.0),
                (3.2, 0.0, 0.0, 0.0),
            ],
        ),
        turn(
            UPPERARM_L,
            &[
                (0.0, 0.0, 0.0, -1.2),
                (1.6, -2.0, 0.0, -3.0),
                (3.2, 0.0, 0.0, -1.2),
            ],
        ),
    ];
    channels.extend(blinks(LENGTH, &[0.75, 2.2]));
    Clip {
        name: "Greet",
        channels,
    }
}

pub fn clips(skeleton: &[Bone]) -> Vec<Clip> {
    vec![idle(skeleton), walk(skeleton), greet()]
}
