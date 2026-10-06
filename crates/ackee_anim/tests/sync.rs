//! Phase 35c: clips that keep in step. Sync markers align a blend space's clips by their
//! foot contacts, sync groups share a phase across nodes, and markers are found from the
//! feet when a character has none written down.

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::sync::Arc;

use ackee_anim::sync::{LEFT_FOOT, RIGHT_FOOT};
use ackee_anim::{
    ClipSet, GraphState, Pose, PoseArena, PoseExpr, StateMachineDef, SyncMarker, SyncTrack,
    TransitionBlend, TransitionDef,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

const TICK: f32 = 1.0 / 60.0;
const SWING: f32 = 0.5;

/// A root, two legs and two feet. Each leg swings forward and back once a cycle, reaching
/// forward as its foot lands; each foot lifts while its leg swings through. `left` is where
/// in the cycle (0 to 1) the left foot lands; the right lands half a cycle later.
fn walk(name: &str, duration: f32, left: f32, swing: f32) -> AnimationClip {
    let keys = 241;
    let times: Vec<f32> = (0..keys)
        .map(|i| duration * i as f32 / (keys - 1) as f32)
        .collect();
    let leg = |t: f32, landing: f32| swing * (TAU * (t / duration - landing)).cos();
    let lift = |t: f32, landing: f32| {
        let u = (t / duration - landing).rem_euclid(1.0);
        if u < 0.5 {
            0.0
        } else {
            0.15 * (TAU * (u - 0.5)).sin()
        }
    };
    let mut channels = Vec::new();
    for (joint, landing) in [(1, left), (2, left + 0.5)] {
        channels.push(Channel {
            joint,
            times: times.clone(),
            values: Keyframes::Rotation(
                times
                    .iter()
                    .map(|&t| Quat::from_rotation_x(leg(t, landing)))
                    .collect(),
            ),
            step: false,
        });
        channels.push(Channel {
            joint: joint + 2,
            times: times.clone(),
            values: Keyframes::Translation(
                times
                    .iter()
                    // Longer as the leg leans, as a knee would make it, so that the foot
                    // is on the ground all through the stance and lifts only in the swing.
                    .map(|&t| Vec3::new(0.0, (lift(t, landing) - 1.0) / leg(t, landing).cos(), 0.0))
                    .collect(),
            ),
            step: false,
        });
    }
    AnimationClip {
        name: name.into(),
        duration,
        channels,
        morph_channels: Vec::new(),
    }
}

fn skeleton() -> Skeleton {
    let joint = |name: &str, parent, at: Vec3| Joint {
        name: name.into(),
        parent,
        rest: JointPose {
            translation: at,
            ..Default::default()
        },
    };
    Skeleton {
        joints: vec![
            joint("root", None, Vec3::new(0.0, 1.0, 0.0)),
            joint("leftLeg", Some(0), Vec3::new(-0.1, 0.0, 0.0)),
            joint("rightLeg", Some(0), Vec3::new(0.1, 0.0, 0.0)),
            joint("leftFoot", Some(1), Vec3::new(0.0, -1.0, 0.0)),
            joint("rightFoot", Some(2), Vec3::new(0.0, -1.0, 0.0)),
        ],
        inverse_bind: vec![Mat4::IDENTITY; 5],
        root: Mat4::IDENTITY,
    }
}

/// `Early` lands the left foot a tenth into its 1 s cycle, `Late` at six tenths of its
/// 1.2 s one.
fn set(markers: bool) -> ClipSet {
    let mut set = ClipSet::new(
        Arc::new(skeleton()),
        Arc::new(vec![
            walk("Early", 1.0, 0.1, SWING),
            walk("Late", 1.2, 0.6, SWING),
        ]),
        0,
    );
    if markers {
        let marker = |time: f32, name: &str| SyncMarker {
            time,
            name: name.into(),
        };
        set.set_markers("Early", &[marker(0.1, LEFT_FOOT), marker(0.6, RIGHT_FOOT)]);
        set.set_markers("Late", &[marker(0.72, LEFT_FOOT), marker(0.12, RIGHT_FOOT)]);
    }
    set
}

fn angle(pose: &Pose, joint: usize) -> f32 {
    let (axis, angle) = pose.joints[joint].rotation.to_axis_angle();
    angle * axis.x.signum()
}

/// Half of each clip, for two cycles.
fn blend_half_and_half(set: &ClipSet) -> Vec<Pose> {
    let machines = BTreeMap::new();
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    (0..132)
        .map(|_| {
            arena.clear();
            arena.output = arena.blend_space_1d(
                1,
                vec!["Early".into(), "Late".into()],
                &[0.0, 1.0],
                0.5,
                1.0,
            );
            state.evaluate(&arena, set, &machines, TICK).0
        })
        .collect()
}

#[test]
fn clips_whose_left_foot_lands_at_a_tenth_and_six_tenths_blend_without_the_feet_crossing() {
    let synced = blend_half_and_half(&set(true));
    let reach = synced
        .iter()
        .map(|p| angle(p, 1).abs())
        .fold(0.0f32, f32::max);
    assert!(
        reach > 0.97 * SWING,
        "the legs swing as far as either clip's: {reach}"
    );
    for (tick, pose) in synced.iter().enumerate() {
        let (left, right) = (angle(pose, 1), angle(pose, 2));
        // Each leg is where the other is half a stride on: always opposite, never passing
        // through the same place out of turn.
        assert!(
            (left + right).abs() < 0.02,
            "tick {tick}: left {left}, right {right}",
        );
    }

    // Without markers the same blend is half a cycle out: each leg averages a forward swing
    // with a backward one and hardly moves.
    let unsynced = blend_half_and_half(&set(false));
    let reach = unsynced
        .iter()
        .map(|p| angle(p, 1).abs())
        .fold(0.0f32, f32::max);
    assert!(reach < 0.25 * SWING, "{reach}");
}

/// Where the walk's clip and the run's are, each tick (seconds), when they are playing.
type Times = (Option<f32>, Option<f32>);

/// A machine walking with `Early`, which cross-fades to `Late` at tick 40.
fn walk_to_run(group: Option<&str>) -> (Vec<Pose>, Vec<Times>, ClipSet) {
    let set = set(true);
    let machines = BTreeMap::from([(
        "Gait".to_owned(),
        StateMachineDef {
            states: vec!["Walk".into(), "Run".into()],
            entry: 0,
            transitions: vec![TransitionDef {
                from: 0,
                to: 1,
                duration: 0.3,
                priority: 0,
                automatic: false,
                blend: TransitionBlend::CrossFade,
            }],
        },
    )]);
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    let mut poses = Vec::new();
    let mut times = Vec::new();
    for tick in 0..80 {
        arena.clear();
        let clip = |node: u32, name: &str| PoseExpr::Clip {
            node,
            clip: name.into(),
            speed: 1.0,
            looping: true,
            start: 0.0,
            sync_group: group.map(Arc::from),
        };
        let walk = arena.push(clip(1, "Early"));
        let run = arena.push(clip(2, "Late"));
        arena.output = arena.push(PoseExpr::StateMachine {
            node: 3,
            machine: "Gait".into(),
            states: vec![walk, run],
            conditions: vec![tick >= 40],
        });
        poses.push(state.evaluate(&arena, &set, &machines, TICK).0);
        times.push((state.clip_time(1), state.clip_time(2)));
    }
    (poses, times, set)
}

#[test]
fn a_cross_fade_in_a_sync_group_starts_the_new_state_at_the_matching_phase() {
    let (poses, times, set) = walk_to_run(Some("feet"));
    let early = set.markers("Early").unwrap();
    let late = set.markers("Late").unwrap();
    let phase = |track: &SyncTrack, time: Option<f32>| track.phase_at(time.unwrap());
    // On the tick the run starts it is at the walk's point of the stride, not at its start.
    let (walk, run) = times[40];
    assert!(
        (phase(early, walk) - phase(late, run)).abs() < 1e-4,
        "walk at {walk:?}, run at {run:?}",
    );
    // And the two keep step through the fade.
    for (tick, (walk, run)) in times.iter().enumerate().take(57).skip(40) {
        assert!(
            (phase(early, *walk) - phase(late, *run)).abs() < 1e-4,
            "tick {tick}",
        );
    }
    // So the legs never fall out of opposition, before, during or after.
    for (tick, pose) in poses.iter().enumerate() {
        let (left, right) = (angle(pose, 1), angle(pose, 2));
        assert!((left + right).abs() < 0.02, "tick {tick}: {left} {right}");
    }

    // Without the group, the run starts from its own start, out of step with the walk.
    let (_, times, _) = walk_to_run(None);
    let (walk, run) = times[40];
    assert!((phase(early, walk) - phase(late, run)).abs() > 0.1);
}

#[test]
fn markers_are_found_where_the_feet_come_down() {
    let skeleton = skeleton();
    let found = |clip: &AnimationClip| {
        let markers = ackee_anim::sync::foot_markers(&skeleton, clip, [Some(3), Some(4)]);
        let of = |name: &str| -> Vec<f32> {
            markers
                .iter()
                .filter(|m| m.name == name)
                .map(|m| m.time / clip.duration)
                .collect()
        };
        (of(LEFT_FOOT), of(RIGHT_FOOT))
    };
    let (left_early, right_early) = found(&walk("Early", 1.0, 0.1, SWING));
    let (left_late, right_late) = found(&walk("Late", 1.2, 0.6, SWING));
    for markers in [&left_early, &right_early, &left_late, &right_late] {
        assert_eq!(
            markers.len(),
            1,
            "one contact per foot per cycle: {markers:?}"
        );
    }
    // Where the foot is set down, a little before the leg is at its furthest forward.
    assert!(
        (left_early[0] - 0.1).rem_euclid(1.0) > 0.9,
        "{left_early:?}"
    );
    assert!(
        (left_early[0] - 0.1).rem_euclid(1.0) < 0.99,
        "{left_early:?}"
    );
    // And the same in both clips, a tenth and six tenths into their cycles.
    let apart = (left_late[0] - left_early[0]).rem_euclid(1.0);
    assert!((apart - 0.5).abs() < 0.01, "{apart}");
    let feet = (right_early[0] - left_early[0]).rem_euclid(1.0);
    assert!((feet - 0.5).abs() < 0.01, "{feet}");

    // A clip set finds them for every clip that has none.
    let mut set = set(false);
    assert_eq!(set.detect_foot_markers(Some(3), Some(4)), 2);
    let (early, late) = (set.markers("Early").unwrap(), set.markers("Late").unwrap());
    assert_eq!(early.names(), late.names());
    assert_eq!(
        set.detect_foot_markers(Some(3), Some(4)),
        0,
        "they have some now"
    );
}
