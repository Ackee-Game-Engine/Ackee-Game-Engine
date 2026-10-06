//! Phase 35b: transitions that do not pop. An interrupted transition (cross-faded or
//! inertialized) is continuous in position and velocity, and an inertialized transition
//! agrees with a cross-fade where both have nothing to blend.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_anim::{
    ClipSet, GraphState, Pose, PoseArena, PoseExpr, StateMachineDef, TransitionBlend, TransitionDef,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

const TICK: f32 = 1.0 / 60.0;

/// A root and one leg; each clip swings the leg about X around its own centre, at its own
/// rate, and slides it along Z, so every clip differs in rotation and in translation.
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
    let swinging = |name: &str, duration: f32, centre: f32, swing: f32, slide: f32| {
        let keys = 121;
        let times: Vec<f32> = (0..keys)
            .map(|i| duration * i as f32 / (keys - 1) as f32)
            .collect();
        let phase = |t: f32| t / duration * std::f32::consts::TAU;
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
                            .map(|&t| Quat::from_rotation_x(centre + swing * phase(t).sin()))
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 1,
                    times: times.clone(),
                    values: Keyframes::Translation(
                        times
                            .iter()
                            .map(|&t| Vec3::new(0.0, 0.0, slide * phase(t).cos()))
                            .collect(),
                    ),
                    step: false,
                },
            ],
            morph_channels: Vec::new(),
        }
    };
    ClipSet::new(
        Arc::new(skeleton),
        Arc::new(vec![
            swinging("A", 1.0, 0.8, 0.3, 0.2),
            swinging("B", 0.8, -0.6, 0.4, -0.1),
            swinging("C", 1.2, 0.1, 0.5, 0.3),
        ]),
        0,
    )
}

fn machine(blend: TransitionBlend, duration: f32) -> BTreeMap<String, StateMachineDef> {
    let transition = |from, to| TransitionDef {
        from,
        to,
        duration,
        priority: 0,
        automatic: false,
        blend,
    };
    BTreeMap::from([(
        "M".to_owned(),
        StateMachineDef {
            states: vec!["A".into(), "B".into(), "C".into()],
            entry: 0,
            transitions: vec![transition(0, 1), transition(1, 2), transition(2, 0)],
        },
    )])
}

/// Plays the machine, firing each transition on the tick its list says.
fn run(blend: TransitionBlend, duration: f32, fire: &[(u32, usize)], ticks: u32) -> Vec<Pose> {
    run_at(blend, duration, fire, ticks, TICK)
}

fn run_at(
    blend: TransitionBlend,
    duration: f32,
    fire: &[(u32, usize)],
    ticks: u32,
    delta: f32,
) -> Vec<Pose> {
    let (set, machines) = (set(), machine(blend, duration));
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut poses = Vec::new();
    for tick in 0..ticks {
        arena.clear();
        let states = ["A", "B", "C"]
            .iter()
            .enumerate()
            .map(|(i, clip)| {
                arena.push(PoseExpr::Clip {
                    node: 10 + i as u32,
                    clip: (*clip).into(),
                    speed: 1.0,
                    looping: true,
                    start: 0.0,
                    sync_group: None,
                })
            })
            .collect();
        let mut conditions = vec![false; 3];
        for &(at, transition) in fire {
            if at == tick {
                conditions[transition] = true;
            }
        }
        arena.output = arena.push(PoseExpr::StateMachine {
            node: 1,
            machine: "M".into(),
            states,
            conditions,
        });
        poses.push(state.evaluate(&arena, &set, &machines, delta).0);
    }
    poses
}

fn angle(pose: &Pose) -> f32 {
    let (axis, angle) = pose.joints[1].rotation.to_axis_angle();
    angle * axis.x.signum()
}

fn slide(pose: &Pose) -> f32 {
    pose.joints[1].translation.z
}

/// The largest change from one tick to the next (a jump in position shows here) and the
/// largest change of that change (a jump in velocity), over `range`.
fn roughness(values: &[f32], range: std::ops::Range<usize>) -> (f32, f32) {
    let mut step: f32 = 0.0;
    let mut bend: f32 = 0.0;
    for i in range {
        step = step.max((values[i] - values[i - 1]).abs());
        bend = bend.max((values[i + 1] - 2.0 * values[i] + values[i - 1]).abs());
    }
    (step, bend)
}

#[test]
fn an_interrupted_transition_is_continuous_in_position_and_velocity() {
    // A -> B at 0.5 s, and B -> C at 0.65 s, when A -> B is about a third done. Played at 60
    // and at 240 ticks a second: where the pose is continuous, the largest change in a tick
    // shrinks with the tick (four times); where its velocity is continuous too, the largest
    // change of that change shrinks with the square of the tick (sixteen times). A jump in
    // position would not shrink at all, and a jump in velocity only four times.
    for blend in [TransitionBlend::CrossFade, TransitionBlend::Inertialize] {
        let coarse = run_at(blend, 0.3, &[(30, 0), (39, 1)], 90, 1.0 / 60.0);
        let fine = run_at(blend, 0.3, &[(120, 0), (156, 1)], 360, 1.0 / 240.0);
        for (what, read) in [
            ("rotation", angle as fn(&Pose) -> f32),
            ("translation", slide),
        ] {
            let values = |poses: &[Pose]| poses.iter().map(read).collect::<Vec<_>>();
            let (step, bend) = roughness(&values(&coarse), 2..80);
            let (fine_step, fine_bend) = roughness(&values(&fine), 8..320);
            assert!(
                fine_step < step / 3.0,
                "{blend:?} {what}: the largest step went from {step} to {fine_step}",
            );
            assert!(
                fine_bend < bend / 8.0,
                "{blend:?} {what}: the largest bend went from {bend} to {fine_bend}",
            );
            // And nothing near the size of the difference between the states (1.4 rad,
            // 0.3 m), which is what restarting a fade from one state used to jump by.
            assert!(step < 0.15, "{blend:?} {what}: a step of {step}");
        }
    }
}

#[test]
fn a_cross_fade_interrupted_carries_the_old_blend_rather_than_restarting_it() {
    // Interrupted on the tick after B -> C would have restarted from B alone: the pose on the
    // tick of the interruption is the A/B blend still, not B.
    let interrupted = run(TransitionBlend::CrossFade, 0.3, &[(30, 0), (39, 1)], 41);
    let plain = run(TransitionBlend::CrossFade, 0.3, &[(30, 0)], 41);
    assert_eq!(
        interrupted[39], plain[39],
        "the new fade starts at nothing, so the tick it fires shows the blend it interrupts",
    );
    let b_alone = angle(&run(TransitionBlend::CrossFade, 0.0, &[(30, 0)], 40)[39]);
    assert!(
        (angle(&interrupted[39]) - b_alone).abs() > 0.3,
        "and that blend is well away from B alone",
    );
}

#[test]
fn inertialized_and_cross_faded_transitions_agree_at_their_ends() {
    let fire = [(20, 0), (70, 1)];
    let duration = 0.25;
    let faded = run(TransitionBlend::CrossFade, duration, &fire, 120);
    let inert = run(TransitionBlend::Inertialize, duration, &fire, 120);
    // A fade is over once its elapsed time reaches the duration; a tick of slack for the
    // sum of sixtieths landing either side of it.
    let span = (duration / TICK).round() as usize + 1;
    for (tick, (a, b)) in faded.iter().zip(&inert).enumerate() {
        if tick <= 20 || (20 + span..=70).contains(&tick) || tick >= 70 + span {
            assert_eq!(a, b, "tick {tick}");
        }
    }
    // In between they differ (they are different blends), but not by much.
    let middle = 20 + span / 3;
    assert_ne!(faded[middle], inert[middle]);
    assert!((angle(&faded[middle]) - angle(&inert[middle])).abs() < 0.6);
}

#[test]
fn an_inertialized_machine_repeats_to_the_bit_and_forgets_like_any_other() {
    let fire = [(10, 0), (14, 1), (19, 2), (21, 0)];
    let a = run(TransitionBlend::Inertialize, 0.3, &fire, 60);
    let b = run(TransitionBlend::Inertialize, 0.3, &fire, 60);
    assert_eq!(a, b);
}
