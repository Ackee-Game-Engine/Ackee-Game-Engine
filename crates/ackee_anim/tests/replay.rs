//! A scripted replay through every pose node that existed before Phase 35, hashed: the
//! proof that graphs which ask for none of 35b-35d (no inertialized transition, no sync
//! marker, no sync group) evaluate to the same bits as before. The expected hash was taken
//! from the evaluator as it stood before Phase 35 (commit 62bb241a), running this scenario.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_anim::{
    ClipEvent, ClipSet, GraphState, Pose, PoseArena, PoseExpr, RootMotion, StateMachineDef,
    TransitionBlend, TransitionDef,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

/// The bits of every pose, root motion and event the scenario produced.
const BEFORE_PHASE_35: u64 = 0x8172_bdaa_f444_7e2a;

fn clip(node: u32, name: &str, speed: f32, looping: bool) -> PoseExpr {
    PoseExpr::Clip {
        node,
        clip: name.into(),
        speed,
        looping,
        start: 0.0,
        sync_group: None,
    }
}

fn transition(from: usize, to: usize, duration: f32, automatic: bool) -> TransitionDef {
    TransitionDef {
        from,
        to,
        duration,
        priority: 0,
        automatic,
        blend: TransitionBlend::CrossFade,
    }
}

fn set() -> ClipSet {
    let joint = |name: &str, parent| Joint {
        name: name.into(),
        parent,
        rest: JointPose {
            translation: Vec3::new(0.0, 0.5, 0.0),
            ..Default::default()
        },
    };
    let skeleton = Skeleton {
        joints: vec![
            joint("root", None),
            joint("leg", Some(0)),
            joint("arm", Some(0)),
            joint("hand", Some(2)),
        ],
        inverse_bind: vec![Mat4::IDENTITY; 4],
        root: Mat4::IDENTITY,
    };
    let cycle = |name: &str, duration: f32, swing: f32, speed: f32, turn: f32| {
        let keys = 9;
        let times: Vec<f32> = (0..keys)
            .map(|i| duration * i as f32 / (keys - 1) as f32)
            .collect();
        AnimationClip {
            name: name.into(),
            duration,
            channels: vec![
                Channel {
                    joint: 1,
                    times: times.clone(),
                    values: Keyframes::Rotation(
                        times
                            .iter()
                            .map(|t| {
                                let phase = t / duration * std::f32::consts::TAU;
                                Quat::from_rotation_x(swing * phase.cos())
                            })
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 2,
                    times: times.clone(),
                    values: Keyframes::Rotation(
                        times
                            .iter()
                            .map(|t| Quat::from_rotation_z(0.3 * swing * (t * 5.0).sin()))
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 0,
                    times: times.clone(),
                    values: Keyframes::Translation(
                        times
                            .iter()
                            .map(|t| Vec3::new(0.1 * t, 1.0, -speed * t))
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 0,
                    times: times.clone(),
                    values: Keyframes::Rotation(
                        times
                            .iter()
                            .map(|t| Quat::from_rotation_y(turn * t))
                            .collect(),
                    ),
                    step: false,
                },
            ],
            morph_channels: Vec::new(),
        }
    };
    let mut set = ClipSet::new(
        Arc::new(skeleton),
        Arc::new(vec![
            cycle("Walk", 1.0, 0.4, 1.5, 0.1),
            cycle("Run", 0.6, 1.0, 4.0, -0.2),
            cycle("Land", 0.5, 0.1, 0.0, 0.0),
            cycle("Wave", 0.8, 0.7, 0.0, 0.0),
            cycle("Breathe", 2.0, 0.05, 0.0, 0.0),
        ]),
        0,
    );
    set.set_events(
        "Walk",
        vec![
            ClipEvent {
                time: 0.0,
                name: "FootLeft".into(),
            },
            ClipEvent {
                time: 0.5,
                name: "FootRight".into(),
            },
        ],
    );
    set.set_events(
        "Run",
        vec![ClipEvent {
            time: 0.3,
            name: "Stride".into(),
        }],
    );
    set.root_joint = Some(0);
    set
}

fn hash(h: &mut u64, bits: u32) {
    for byte in bits.to_le_bytes() {
        *h ^= u64::from(byte);
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn hash_pose(h: &mut u64, pose: &Pose, motion: &RootMotion) {
    for joint in &pose.joints {
        for v in joint.translation.to_array() {
            hash(h, v.to_bits());
        }
        for v in joint.rotation.to_array() {
            hash(h, v.to_bits());
        }
        for v in joint.scale.to_array() {
            hash(h, v.to_bits());
        }
    }
    for v in motion
        .translation
        .to_array()
        .into_iter()
        .chain(motion.rotation.to_array())
    {
        hash(h, v.to_bits());
    }
}

/// Six hundred ticks: a blend space ramping from walk to run and back inside a state
/// machine that lands and comes back by itself, under a masked wave and an additive breath,
/// with a blend between the machine and a plain clip.
fn scenario() -> u64 {
    let set = set();
    let machines = BTreeMap::from([(
        "Body".to_owned(),
        StateMachineDef {
            states: vec!["Move".into(), "Land".into(), "Stand".into()],
            entry: 0,
            transitions: vec![
                transition(0, 1, 0.15, false),
                transition(1, 0, 0.1, true),
                transition(0, 2, 0.25, false),
                transition(2, 0, 0.2, false),
            ],
        },
    )]);
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for tick in 0..600u32 {
        let t = tick as f32 / 60.0;
        let speed = 1.5 + 2.5 * (0.5 - 0.5 * (t * 0.9).cos());
        arena.clear();
        let locomotion = arena.blend_space_1d(
            10,
            vec!["Walk".into(), "Run".into()],
            &[1.5, 4.0],
            speed,
            1.0,
        );
        let land = arena.push(clip(11, "Land", 1.0, false));
        let stand = arena.push(clip(12, "Walk", 0.25, true));
        let land_now = tick % 150 == 100;
        let stand_now = (200..260).contains(&tick) || (460..490).contains(&tick);
        let machine = arena.push(PoseExpr::StateMachine {
            node: 13,
            machine: "Body".into(),
            states: vec![locomotion, land, stand],
            conditions: vec![land_now, false, stand_now, !stand_now],
        });
        let plain = arena.push(clip(14, "Run", 0.8, true));
        let mixed = arena.push(PoseExpr::Blend {
            a: machine,
            b: plain,
            alpha: 0.2 + 0.2 * (t * 1.3).sin(),
        });
        let wave = arena.push(clip(15, "Wave", 1.0, true));
        let layered = arena.push(PoseExpr::Layer {
            base: mixed,
            layer: wave,
            weight: 0.6,
            mask_root: "arm".into(),
        });
        let breathe = arena.push(clip(16, "Breathe", 1.0, true));
        arena.output = arena.push(PoseExpr::Additive {
            base: layered,
            additive: breathe,
            weight: 0.5,
        });
        let (pose, out) = state.evaluate(&arena, &set, &machines, 1.0 / 60.0);
        hash_pose(&mut h, &pose, &out.root_motion);
        for event in &out.events {
            for byte in event.name.bytes().chain(event.clip.bytes()) {
                hash(&mut h, u32::from(byte));
            }
        }
    }
    h
}

#[test]
fn graphs_that_ask_for_nothing_new_evaluate_to_the_bits_they_did_before_phase_35() {
    let got = scenario();
    assert_eq!(got, scenario(), "the scenario repeats");
    assert_eq!(got, BEFORE_PHASE_35, "{got:#018x}");
}
