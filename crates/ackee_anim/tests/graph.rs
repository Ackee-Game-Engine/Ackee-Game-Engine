//! Pose expressions evaluated the way an animation graph drives them: rebuilt every tick,
//! with state carried between ticks by node id.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_anim::{
    ClipEvent, ClipSet, GraphState, Pose, PoseArena, PoseExpr, StateMachineDef, TransitionBlend,
    TransitionDef,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

/// A root and one leg. `Walk` swings the leg 0.4 rad and travels 1.5 m a second, `Run`
/// swings it 1.0 rad at 4 m/s over a shorter cycle, `Land` plays once.
fn set() -> ClipSet {
    let joint = |name: &str, parent| Joint {
        name: name.into(),
        parent,
        rest: JointPose::default(),
    };
    let skeleton = Skeleton {
        joints: vec![joint("root", None), joint("leg", Some(0))],
        inverse_bind: vec![Mat4::IDENTITY; 2],
        root: Mat4::IDENTITY,
    };
    let cycle = |name: &str, duration: f32, swing: f32, speed: f32| AnimationClip {
        name: name.into(),
        duration,
        channels: vec![
            Channel {
                joint: 1,
                times: vec![0.0, duration / 2.0, duration],
                values: Keyframes::Rotation(vec![
                    Quat::from_rotation_x(swing),
                    Quat::from_rotation_x(-swing),
                    Quat::from_rotation_x(swing),
                ]),
                step: false,
            },
            Channel {
                joint: 0,
                times: vec![0.0, duration],
                values: Keyframes::Translation(vec![
                    Vec3::ZERO,
                    Vec3::new(0.0, 0.0, -speed * duration),
                ]),
                step: false,
            },
        ],
        morph_channels: Vec::new(),
    };
    let mut set = ClipSet::new(
        Arc::new(skeleton),
        Arc::new(vec![
            cycle("Walk", 1.0, 0.4, 1.5),
            cycle("Run", 0.6, 1.0, 4.0),
            cycle("Land", 0.5, 0.1, 0.0),
        ]),
        0,
    );
    set.set_events(
        "Walk",
        vec![
            ClipEvent {
                time: 0.5,
                name: "FootRight".into(),
            },
            ClipEvent {
                time: 0.0,
                name: "FootLeft".into(),
            },
        ],
    );
    set
}

fn locomotion(arena: &mut PoseArena, speed: f32) {
    arena.clear();
    arena.output = arena.blend_space_1d(
        7,
        vec!["Walk".into(), "Run".into()],
        &[1.5, 4.0],
        speed,
        1.0,
    );
}

fn swing(pose: &Pose) -> f32 {
    let (axis, angle) = pose.joints[1].rotation.to_axis_angle();
    angle * axis.x.signum()
}

#[test]
fn a_walk_run_blend_space_follows_a_speed_parameter() {
    let (set, machines) = (set(), BTreeMap::new());
    let at = |speed: f32| {
        let mut state = GraphState::default();
        let mut arena = PoseArena::default();
        locomotion(&mut arena, speed);
        // The first tick of a cycle: the swing is at (nearly) its widest.
        state.evaluate(&arena, &set, &machines, 1e-4).0
    };
    assert!((swing(&at(1.5)) - 0.4).abs() < 1e-3, "all walk");
    assert!((swing(&at(4.0)) - 1.0).abs() < 1e-3, "all run");
    assert!((swing(&at(2.75)) - 0.7).abs() < 1e-3, "half of each");
    assert!(
        (swing(&at(0.0)) - 0.4).abs() < 1e-3,
        "clamped at the slow end"
    );

    // Kept in step: halfway through the blended cycle both clips are at their half-way key,
    // whatever the mix, so the blended swing is the mix of the two extremes.
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let cycle = 0.5 * 1.0 + 0.5 * 0.6;
    let ticks = 40;
    let mut pose = None;
    for _ in 0..ticks / 2 {
        locomotion(&mut arena, 2.75);
        pose = Some(
            state
                .evaluate(&arena, &set, &machines, cycle / ticks as f32)
                .0,
        );
    }
    assert!((swing(&pose.unwrap()) + 0.7).abs() < 1e-3);
}

#[test]
fn root_motion_leaves_the_pose_and_comes_out_as_travel_even_across_the_loop() {
    let mut set = set();
    set.root_joint = Some(0);
    let machines = BTreeMap::new();
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut travelled = Vec3::ZERO;
    for _ in 0..90 {
        arena.clear();
        arena.output = arena.push(PoseExpr::Clip {
            node: 1,
            clip: "Walk".into(),
            speed: 1.0,
            looping: true,
            start: 0.0,
            sync_group: None,
        });
        let (pose, out) = state.evaluate(&arena, &set, &machines, 1.0 / 60.0);
        assert!(
            pose.joints[0].translation.abs_diff_eq(Vec3::ZERO, 1e-6),
            "in place"
        );
        travelled += out.root_motion.translation;
    }
    // A second and a half at 1.5 m/s, straight ahead, through one wrap of the clip.
    assert!(
        travelled.abs_diff_eq(Vec3::new(0.0, 0.0, -2.25), 1e-3),
        "{travelled}"
    );
}

#[test]
fn a_state_machine_transitions_on_a_condition_fires_a_notify_and_returns_by_itself() {
    let set = set();
    let machines = BTreeMap::from([(
        "Locomotion".to_owned(),
        StateMachineDef {
            states: vec!["Move".into(), "Land".into()],
            entry: 0,
            transitions: vec![
                TransitionDef {
                    from: 0,
                    to: 1,
                    duration: 0.1,
                    priority: 0,
                    automatic: false,
                    blend: TransitionBlend::CrossFade,
                },
                TransitionDef {
                    from: 1,
                    to: 0,
                    duration: 0.1,
                    priority: 0,
                    automatic: true,
                    blend: TransitionBlend::CrossFade,
                },
            ],
        },
    )]);
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut tick = |state: &mut GraphState, landed: bool| {
        arena.clear();
        let walk = arena.push(PoseExpr::Clip {
            node: 1,
            clip: "Walk".into(),
            speed: 1.0,
            looping: true,
            start: 0.0,
            sync_group: None,
        });
        let land = arena.push(PoseExpr::Clip {
            node: 2,
            clip: "Land".into(),
            speed: 1.0,
            looping: false,
            start: 0.0,
            sync_group: None,
        });
        arena.output = arena.push(PoseExpr::StateMachine {
            node: 3,
            machine: "Locomotion".into(),
            states: vec![walk, land],
            conditions: vec![landed, false],
        });
        state.evaluate(&arena, &set, &machines, 0.05).1
    };

    let mut fired = Vec::new();
    for _ in 0..12 {
        fired.extend(tick(&mut state, false).events);
    }
    assert_eq!(state.machine(3).unwrap().current, 0);
    let names: Vec<&str> = fired.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["FootRight"],
        "0.6 s of walking passes the half-way event once"
    );

    tick(&mut state, true);
    assert_eq!(state.machine(3).unwrap().current, 1, "the condition held");
    assert!(state.machine(3).unwrap().fade().is_some());
    // Land is half a second long and returns on its own, a fade's length before its end.
    let mut ticks = 0;
    while state.machine(3).unwrap().current == 1 {
        tick(&mut state, false);
        ticks += 1;
        assert!(ticks < 20, "the automatic transition never fired");
    }
    assert!((7..=9).contains(&ticks), "{ticks}");
}

#[test]
fn evaluation_is_deterministic_and_forgets_what_it_no_longer_reaches() {
    let (set, machines) = (set(), BTreeMap::new());
    let run = || {
        let mut state = GraphState::default();
        let mut arena = PoseArena::default();
        let mut poses = Vec::new();
        for i in 0..50 {
            locomotion(&mut arena, 1.5 + i as f32 * 0.05);
            poses.push(state.evaluate(&arena, &set, &machines, 1.0 / 60.0).0);
        }
        (poses, state)
    };
    let (a, mut state) = run();
    let (b, _) = run();
    assert_eq!(a, b);

    // A tick that reaches nothing leaves nothing behind but the tick count.
    let empty = PoseArena::default();
    state.evaluate(&empty, &set, &machines, 1.0 / 60.0);
    let mut fresh = GraphState::default();
    for _ in 0..51 {
        fresh.evaluate(&empty, &set, &machines, 1.0 / 60.0);
    }
    assert_eq!(state, fresh);
}
