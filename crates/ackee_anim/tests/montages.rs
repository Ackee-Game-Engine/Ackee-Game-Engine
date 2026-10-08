//! Montages (Phase 42d): a one-shot in the upper-body slot leaves the legs' state machine and
//! the legs' joints exactly as they would have been; a second montage interrupts the first
//! and says so; a stopped montage eases out and says so; sections are jumped to.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_anim::{
    ClipSet, GraphState, Montage, MontageEnd, MontageResult, MontageSection, PoseArena, PoseExpr,
    StateMachineDef, TransitionBlend, TransitionDef,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

fn swing(name: &str, duration: f32, joint: usize, amount: f32) -> AnimationClip {
    let times: Vec<f32> = (0..9).map(|i| duration * i as f32 / 8.0).collect();
    AnimationClip {
        name: name.into(),
        duration,
        channels: vec![Channel {
            joint,
            times: times.clone(),
            values: Keyframes::Rotation(
                times
                    .iter()
                    .map(|t| {
                        Quat::from_rotation_x(amount * (t / duration * std::f32::consts::TAU).sin())
                    })
                    .collect(),
            ),
            step: false,
        }],
        morph_channels: Vec::new(),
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
            joint("spine", Some(0)),
            joint("arm", Some(2)),
        ],
        inverse_bind: vec![Mat4::IDENTITY; 4],
        root: Mat4::IDENTITY,
    };
    ClipSet::new(
        Arc::new(skeleton),
        Arc::new(vec![
            swing("Walk", 1.0, 1, 0.5),
            swing("Run", 0.6, 1, 0.9),
            swing("Wave", 0.8, 3, 1.2),
            swing("Punch", 0.5, 3, 0.8),
        ]),
        0,
    )
}

fn machines() -> BTreeMap<String, StateMachineDef> {
    let transition = |from, to| TransitionDef {
        from,
        to,
        duration: 0.2,
        priority: 0,
        automatic: false,
        blend: TransitionBlend::CrossFade,
    };
    BTreeMap::from([(
        "Legs".to_owned(),
        StateMachineDef {
            states: vec!["Walk".into(), "Run".into()],
            entry: 0,
            transitions: vec![transition(0, 1), transition(1, 0)],
        },
    )])
}

/// One tick of a graph: the legs' machine (walking, running from tick 30 to 90) under the
/// upper-body slot.
fn tick(arena: &mut PoseArena, tick: u32) {
    arena.clear();
    let clip = |node, name: &str| PoseExpr::Clip {
        node,
        clip: name.into(),
        speed: 1.0,
        looping: true,
        start: 0.0,
        sync_group: None,
    };
    let walk = arena.push(clip(1, "Walk"));
    let run = arena.push(clip(2, "Run"));
    let running = (30..90).contains(&tick);
    let legs = arena.push(PoseExpr::StateMachine {
        node: 3,
        machine: "Legs".into(),
        states: vec![walk, run],
        conditions: vec![running, !running],
    });
    arena.output = arena.push(PoseExpr::Slot {
        source: legs,
        name: "UpperBody".into(),
        mask_root: "spine".into(),
    });
}

#[test]
fn a_montage_on_the_upper_body_leaves_the_legs_undisturbed() {
    let (set, machines) = (set(), machines());
    let (mut plain, mut acting) = (GraphState::default(), GraphState::default());
    let mut arena = PoseArena::default();
    let mut moved_arm = false;
    for t in 0..120u32 {
        if t == 20 {
            acting.play_montage("UpperBody", Montage::of("Wave"), None);
        }
        tick(&mut arena, t);
        let (a, _) = plain.evaluate(&arena, &set, &machines, 1.0 / 60.0);
        let (b, _) = acting.evaluate(&arena, &set, &machines, 1.0 / 60.0);
        assert_eq!(plain.machine(3), acting.machine(3), "tick {t}: the machine");
        assert_eq!(a.joints[0], b.joints[0], "tick {t}: the root");
        assert_eq!(a.joints[1], b.joints[1], "tick {t}: the leg");
        moved_arm |= a.joints[3] != b.joints[3];
    }
    assert!(moved_arm, "the montage moved the arm");
    // The wave ran to its end: 0.8 s from tick 20.
    assert_eq!(
        acting.take_montage_ends(),
        [MontageEnd {
            id: 1,
            slot: "UpperBody".into(),
            result: MontageResult::Completed,
        }]
    );
    assert_eq!(acting.montage("UpperBody"), None);
}

#[test]
fn a_second_montage_interrupts_the_first_and_a_stop_eases_out() {
    let (set, machines) = (set(), machines());
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut run = |state: &mut GraphState, ticks: std::ops::Range<u32>| {
        for t in ticks {
            tick(&mut arena, t);
            state.evaluate(&arena, &set, &machines, 1.0 / 60.0);
        }
    };
    let wave = state.play_montage("UpperBody", Montage::of("Wave"), None);
    run(&mut state, 0..10);
    let punch = state.play_montage("UpperBody", Montage::of("Punch"), None);
    assert_eq!(
        state.take_montage_ends(),
        [MontageEnd {
            id: wave,
            slot: "UpperBody".into(),
            result: MontageResult::Interrupted,
        }]
    );
    run(&mut state, 10..15);
    let (id, time, weight) = state.montage("UpperBody").unwrap();
    assert_eq!(id, punch);
    assert!(
        (time - 5.0 / 60.0).abs() < 1e-5 && weight > 0.0 && weight < 1.0,
        "easing in"
    );
    // Stopped over a tenth of a second: gone six ticks later, as stopped.
    assert!(state.stop_montage("UpperBody", 0.1));
    run(&mut state, 15..22);
    assert_eq!(state.montage("UpperBody"), None);
    assert_eq!(
        state.take_montage_ends(),
        [MontageEnd {
            id: punch,
            slot: "UpperBody".into(),
            result: MontageResult::Stopped,
        }]
    );
    assert!(
        !state.stop_montage("UpperBody", 0.1),
        "nothing left to stop"
    );
}

#[test]
fn montages_start_at_and_jump_to_sections() {
    let (set, machines) = (set(), machines());
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let combo = Montage {
        clip: "Wave".into(),
        sections: vec![
            MontageSection {
                name: "Second".into(),
                time: 0.4,
            },
            MontageSection {
                name: "Finish".into(),
                time: 0.7,
            },
        ],
        ..Montage::of("Wave")
    };
    state.play_montage("UpperBody", combo, Some("Second"));
    tick(&mut arena, 0);
    state.evaluate(&arena, &set, &machines, 1.0 / 60.0);
    let (_, time, _) = state.montage("UpperBody").unwrap();
    assert!((time - (0.4 + 1.0 / 60.0)).abs() < 1e-5, "{time}");
    assert!(state.jump_montage("UpperBody", "Finish"));
    assert!(!state.jump_montage("UpperBody", "Nowhere"));
    assert_eq!(state.montage("UpperBody").unwrap().1, 0.7);
}
