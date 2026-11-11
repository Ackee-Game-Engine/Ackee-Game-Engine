//! Phase 80 in the evaluator: notify states begin, tick and end however a clip stops being
//! played; float curves blend with the clips that carry them; the debugger's record of a
//! tick; and the 80f pose nodes (aim offsets, distance matching, orientation and slope
//! warping) on a humanoid.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_anim::graph::ClipOwner;
use ackee_anim::ik::ModelPose;
use ackee_anim::{
    ClipSet, Curve, CurveKey, FloatCurve, FullBodyRig, GraphState, Montage, NotifyState, PoseArena,
    PoseExpr, REST,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use ackee_asset::test_human::{TestHumanOptions, test_human};
use glam::{Mat4, Quat, Vec3};

const STEP: f32 = 1.0 / 60.0;

fn hold(name: &str, duration: f32, joint: usize, angle: f32) -> AnimationClip {
    AnimationClip {
        name: name.into(),
        duration,
        channels: vec![Channel {
            joint,
            times: vec![0.0, duration],
            values: Keyframes::Rotation(vec![Quat::from_rotation_x(angle); 2]),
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
        joints: vec![joint("root", None), joint("arm", Some(0))],
        inverse_bind: vec![Mat4::IDENTITY; 2],
        root: Mat4::IDENTITY,
    };
    let mut set = ClipSet::new(
        Arc::new(skeleton),
        Arc::new(vec![hold("Swing", 1.0, 1, 0.5), hold("Idle", 1.0, 1, 0.0)]),
        0,
    );
    set.set_notify_states(
        "Swing",
        vec![
            NotifyState::new("Hit", 0.2, 0.5),
            NotifyState::new("Trail", 0.1, 3.0),
        ],
    );
    set
}

fn clip(arena: &mut PoseArena, node: u32, name: &str, looping: bool) -> u32 {
    arena.push(PoseExpr::Clip {
        node,
        clip: Arc::from(name),
        speed: 1.0,
        looping,
        start: 0.0,
        sync_group: None,
    })
}

/// The events of `ticks` ticks of an arena built by `build` (given the tick), as
/// `tick name` lines.
fn run(
    set: &ClipSet,
    state: &mut GraphState,
    ticks: usize,
    build: impl Fn(usize, &mut PoseArena),
) -> Vec<String> {
    let machines = BTreeMap::new();
    let mut out = Vec::new();
    for tick in 0..ticks {
        let mut arena = PoseArena::default();
        build(tick, &mut arena);
        let (_, output) = state.evaluate(&arena, set, &machines, STEP);
        out.extend(output.events.iter().map(|e| format!("{tick} {}", e.name)));
    }
    out
}

#[test]
fn a_looping_clip_opens_and_closes_its_window_each_pass() {
    let set = set();
    let mut state = GraphState::default();
    let events = run(&set, &mut state, 125, |_, arena| {
        let handle = clip(arena, 1, "Swing", true);
        arena.output = handle;
    });
    let hits: Vec<&String> = events.iter().filter(|e| e.contains("Hit:")).collect();
    let begins = hits.iter().filter(|e| e.ends_with(":begin")).count();
    let ends = hits.iter().filter(|e| e.ends_with(":end")).count();
    let ticks = hits.iter().filter(|e| e.ends_with(":tick")).count();
    assert_eq!((begins, ends), (2, 2), "{hits:?}");
    // The playhead as the clip moves it: a tick for every one it is inside [0.2, 0.5), and
    // the beginning on the first of them.
    let mut time = 0.0f32;
    let mut inside = Vec::new();
    for tick in 0..125 {
        time = (time + STEP).rem_euclid(1.0);
        if (0.2..0.5).contains(&time) {
            inside.push(tick);
        }
    }
    assert_eq!(ticks, inside.len(), "{hits:?}");
    assert!((35..=37).contains(&ticks));
    assert_eq!(*hits[0], format!("{} Hit:begin", inside[0]));
    let first_end = hits.iter().position(|e| e.ends_with(":end")).unwrap();
    assert!(hits[..first_end].iter().all(|e| !e.ends_with(":end")));
    // A window cut at the clip's end (Trail runs to 3 s on a 1 s clip) closes as the clip
    // loops, and reopens 0.1 s into the next pass.
    let trail: Vec<&String> = events
        .iter()
        .filter(|e| e.contains("Trail:begin") || e.contains("Trail:end"))
        .collect();
    assert_eq!(trail.len(), 4, "{trail:?}");
}

#[test]
fn a_window_ends_when_its_clip_stops_being_played() {
    let set = set();
    // Faded out: the blend leaves the clip with no weight on tick 30.
    let mut state = GraphState::default();
    let events = run(&set, &mut state, 40, |tick, arena| {
        let a = clip(arena, 1, "Swing", true);
        let b = clip(arena, 2, "Idle", true);
        let alpha = if tick < 25 { 0.0 } else { 1.0 };
        arena.output = arena.push(PoseExpr::Blend { a, b, alpha });
    });
    let hits: Vec<&String> = events.iter().filter(|e| e.contains("Hit:")).collect();
    assert_eq!(hits.last().unwrap().as_str(), "25 Hit:end", "{hits:?}");
    assert!(events.iter().any(|e| e == "25 Trail:end"), "{events:?}");
    assert_eq!(hits.iter().filter(|e| e.ends_with(":begin")).count(), 1);

    // Not reached any more: the clip node is gone from the arena on tick 20.
    let mut state = GraphState::default();
    let events = run(&set, &mut state, 25, |tick, arena| {
        arena.output = if tick < 20 {
            clip(arena, 1, "Swing", true)
        } else {
            clip(arena, 2, "Idle", true)
        };
    });
    assert!(events.iter().any(|e| e == "20 Hit:end"), "{events:?}");
    assert!(events.iter().any(|e| e == "20 Trail:end"), "{events:?}");
    let after: Vec<&String> = events
        .iter()
        .filter(|e| e.split(' ').next().unwrap().parse::<usize>().unwrap() > 20)
        .collect();
    assert!(after.is_empty(), "{after:?}");
}

#[test]
fn an_interrupted_montage_ends_its_windows() {
    let set = set();
    let mut state = GraphState::default();
    let machines = BTreeMap::new();
    let mut events = Vec::new();
    for tick in 0..40 {
        if tick == 0 {
            state.play_montage("Upper", Montage::of("Swing"), None);
        }
        if tick == 20 {
            state.play_montage("Upper", Montage::of("Idle"), None);
        }
        let mut arena = PoseArena::default();
        let source = clip(&mut arena, 1, "Idle", true);
        arena.output = arena.push(PoseExpr::Slot {
            source,
            name: Arc::from("Upper"),
            mask_root: Arc::from(""),
        });
        let (_, output) = state.evaluate(&arena, &set, &machines, STEP);
        events.extend(output.events.iter().map(|e| format!("{tick} {}", e.name)));
    }
    let begins = events.iter().filter(|e| e.ends_with(":begin")).count();
    let ends = events.iter().filter(|e| e.ends_with(":end")).count();
    assert_eq!(begins, 2, "{events:?}");
    assert_eq!(ends, 2, "every window begun is ended: {events:?}");
    assert!(events.iter().any(|e| e == "20 Hit:end"), "{events:?}");
}

#[test]
fn curves_blend_with_the_clips_that_carry_them_and_the_debugger_sees_the_tick() {
    let mut set = set();
    let ramp = |name: &str, from: f32, to: f32| FloatCurve {
        name: name.into(),
        keys: Curve::new(vec![CurveKey::new(0.0, from), CurveKey::new(1.0, to)]),
    };
    set.set_curves(
        "Swing",
        vec![ramp("Glow", 0.0, 1.0), ramp("Only", 4.0, 4.0)],
    );
    set.set_curves("Idle", vec![ramp("Glow", 10.0, 10.0)]);
    let mut state = GraphState::default();
    state.record_debug = true;
    let machines = BTreeMap::new();
    let mut arena = PoseArena::default();
    let a = clip(&mut arena, 1, "Swing", true);
    let b = clip(&mut arena, 2, "Idle", true);
    arena.output = arena.push(PoseExpr::Blend { a, b, alpha: 0.25 });
    let mut output = None;
    for _ in 0..25 {
        output = Some(state.evaluate(&arena, &set, &machines, STEP).1);
    }
    let output = output.unwrap();
    let time = state.clip_time(1).unwrap();
    let swing = Curve::new(vec![CurveKey::new(0.0, 0.0), CurveKey::new(1.0, 1.0)]).evaluate(time);
    let glow = output.curves["Glow"];
    assert!((glow - (0.75 * swing + 0.25 * 10.0)).abs() < 1e-4, "{glow}");
    assert_eq!(
        output.curves["Only"], 4.0,
        "a curve one clip carries is its value"
    );

    let debug = state.debug();
    assert_eq!(debug.clips.len(), 2);
    assert_eq!(debug.clips[0].owner, ClipOwner::Clip(1));
    assert!((debug.clips[0].weight - 0.75).abs() < 1e-6);
    assert!((debug.clips[1].weight - 0.25).abs() < 1e-6);
    assert!(debug.events.iter().any(|e| e.name == "Hit:tick"));
    assert_eq!(debug.curves["Only"], 4.0);

    // Without recording, nothing is kept.
    let mut quiet = GraphState::default();
    quiet.evaluate(&arena, &set, &machines, STEP);
    assert!(quiet.debug().clips.is_empty());
}

#[test]
fn graphs_without_notify_states_or_curves_evaluate_exactly_as_before() {
    let mut plain = set();
    plain.set_notify_states("Swing", Vec::new());
    let machines = BTreeMap::new();
    let mut arena = PoseArena::default();
    arena.output = clip(&mut arena, 1, "Swing", true);
    let (mut a, mut b) = (GraphState::default(), GraphState::default());
    b.record_debug = true;
    for _ in 0..90 {
        let (pa, oa) = a.evaluate(&arena, &plain, &machines, STEP);
        let (pb, ob) = b.evaluate(&arena, &plain, &machines, STEP);
        assert_eq!(pa, pb, "recording the debugger's view changes no pose");
        assert_eq!(oa, ob);
        assert!(oa.events.is_empty() && oa.curves.is_empty());
    }
}

// ----- 80f on a humanoid -------------------------------------------------------------

fn human() -> ClipSet {
    let model = test_human(TestHumanOptions::default());
    let skeleton = model.skeleton.expect("skinned");
    let hips = skeleton.joint_index("hips").expect("hips");
    // A stop: the hips travel 1.5 m forward, slowing to a halt.
    let times: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
    let rest = skeleton.joints[hips].rest.translation;
    let stop = AnimationClip {
        name: "Stop".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: hips,
            times: times.clone(),
            values: Keyframes::Translation(
                times
                    .iter()
                    .map(|t| rest + Vec3::new(0.0, 0.0, 1.5 * (1.0 - (1.0 - t) * (1.0 - t))))
                    .collect(),
            ),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    let head = skeleton.joint_index("head").expect("head");
    let look = |name: &str, yaw: f32| AnimationClip {
        name: name.into(),
        duration: 0.0,
        channels: vec![Channel {
            joint: head,
            times: vec![0.0],
            values: Keyframes::Rotation(vec![
                skeleton.joints[head].rest.rotation * Quat::from_rotation_y(yaw),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    let mut set = ClipSet::new(
        Arc::new(skeleton.clone()),
        Arc::new(vec![
            stop,
            look("AimCentre", 0.0),
            look("AimLeft", 0.8),
            look("AimRight", -0.8),
        ]),
        0,
    );
    set.root_joint = Some(hips);
    set
}

fn evaluate(set: &ClipSet, state: &mut GraphState, arena: &PoseArena) -> Vec<JointPose> {
    state.evaluate(arena, set, &BTreeMap::new(), STEP).0.joints
}

#[test]
fn an_aim_offset_turns_the_head_by_its_samples() {
    let set = human();
    let head = set.skeleton.joint_index("head").unwrap();
    let mut arena = PoseArena::default();
    let mut aim = |point: [f32; 2]| {
        arena.clear();
        arena.output = arena.push(PoseExpr::AimOffset {
            node: 1,
            base: REST,
            clips: ["AimCentre", "AimLeft", "AimRight"].map(Arc::from).to_vec(),
            positions: vec![[0.0, 0.0], [-1.0, 0.0], [1.0, 0.0]],
            point,
            reference: Arc::from("AimCentre"),
            weight: 1.0,
        });
        let pose = evaluate(&set, &mut GraphState::default(), &arena);
        let turn = set.skeleton.joints[head].rest.rotation.inverse() * pose[head].rotation;
        let (axis, angle) = turn.to_axis_angle();
        angle * axis.y.signum()
    };
    assert!(aim([0.0, 0.0]).abs() < 1e-5);
    assert!((aim([-1.0, 0.0]) - 0.8).abs() < 1e-4);
    let half = aim([0.5, 0.0]);
    assert!((half + 0.4).abs() < 0.02, "half way right: {half}");
}

#[test]
fn a_distance_matched_stop_plays_by_the_distance_left_and_never_goes_back() {
    let set = human();
    let hips = set.root_joint.unwrap();
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut times = Vec::new();
    for remaining in [1.5f32, 1.0, 0.5, 0.75, 0.0] {
        arena.clear();
        arena.output = arena.push(PoseExpr::DistanceMatch {
            node: 4,
            clip: Arc::from("Stop"),
            distance: remaining,
            start: false,
        });
        let pose = evaluate(&set, &mut state, &arena);
        // The travel is not left in the pose: the hips stay over the start.
        let rest = set.skeleton.joints[hips].rest.translation;
        assert!((pose[hips].translation.z - rest.z).abs() < 1e-5);
        times.push(state.clip_time(4).unwrap());
    }
    assert_eq!(times[0], 0.0);
    // 1 m left of 1.5: (1 - t)^2 = 2/3.
    assert!(
        (times[1] - (1.0 - (2.0f32 / 3.0).sqrt())).abs() < 0.02,
        "{times:?}"
    );
    assert!(times[3] >= times[2], "never back: {times:?}");
    assert!((times[4] - 1.0).abs() < 1e-3);
}

#[test]
fn orientation_warping_turns_the_legs_and_keeps_the_head() {
    let set = human();
    let skeleton = &set.skeleton;
    let rig = FullBodyRig::detect(skeleton).unwrap();
    let foot = rig.legs[0].unwrap().end;
    let head = *rig.torso.last().unwrap();
    let mut arena = PoseArena::default();
    arena.output = arena.push(PoseExpr::OrientationWarp {
        node: 1,
        source: REST,
        angle: 0.5,
        weight: 1.0,
    });
    let pose = evaluate(&set, &mut GraphState::default(), &arena);
    let (rest, warped) = (
        ModelPose::new(skeleton, &skeleton.rest_pose()),
        ModelPose::new(skeleton, &pose),
    );
    let yaw = |q: Quat| {
        let f = q * Vec3::Z;
        f.x.atan2(f.z)
    };
    let turned = yaw(warped.rotations[foot]) - yaw(rest.rotations[foot]);
    assert!((turned - 0.5).abs() < 1e-3, "the feet turn: {turned}");
    let kept = warped.rotations[head].dot(rest.rotations[head]).abs();
    assert!(kept > 1.0 - 1e-5, "the head faces as it did: {kept}");
}

#[test]
fn slope_warping_puts_the_feet_on_the_slope() {
    let set = human();
    let skeleton = &set.skeleton;
    let rig = FullBodyRig::detect(skeleton).unwrap();
    // A slope rising towards +x: 0.2 m a metre.
    let normal = Vec3::new(-0.2, 1.0, 0.0).normalize();
    let mut arena = PoseArena::default();
    arena.output = arena.push(PoseExpr::SlopeWarp {
        node: 1,
        source: REST,
        normal,
        weight: 1.0,
    });
    let pose = evaluate(&set, &mut GraphState::default(), &arena);
    let (rest, warped) = (
        ModelPose::new(skeleton, &skeleton.rest_pose()),
        ModelPose::new(skeleton, &pose),
    );
    for leg in rig.legs.iter().flatten() {
        let (before, after) = (rest.positions[leg.end], warped.positions[leg.end]);
        let wanted = before.y + 0.2 * before.x;
        assert!(
            (after.y - wanted).abs() < 2e-3,
            "foot at {after} for a slope height {wanted}"
        );
    }
    assert!(
        warped.positions[rig.hips].y < rest.positions[rig.hips].y,
        "the pelvis drops for the downhill leg"
    );
}
