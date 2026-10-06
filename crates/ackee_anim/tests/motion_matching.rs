//! Phase 35d: motion matching. A database built from a small synthetic locomotion set (the
//! samples have no locomotion clips of their own: Ada and Isla walk on the spot), the
//! search's answers for running straight and turning hard, its agreement with brute force,
//! its repeatability, and its cost.

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;
use std::time::Instant;

use ackee_anim::motion_matching::FEATURES;
use ackee_anim::{
    ClipSet, DatabaseClip, FeatureWeights, GraphState, MatchJoints, MotionDatabase, Pose,
    PoseArena, PoseExpr,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

const TICK: f32 = 1.0 / 60.0;
const JOINTS: MatchJoints = MatchJoints {
    root: 0,
    hips: 1,
    left_foot: 2,
    right_foot: 3,
};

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
            joint("root", None, Vec3::ZERO),
            joint("hips", Some(0), Vec3::new(0.0, 1.0, 0.0)),
            // The left foot on the character's left, -X: it faces -Z.
            joint("leftFoot", Some(1), Vec3::new(-0.1, -1.0, 0.0)),
            joint("rightFoot", Some(1), Vec3::new(0.1, -1.0, 0.0)),
        ],
        inverse_bind: vec![Mat4::IDENTITY; 4],
        root: Mat4::IDENTITY,
    }
}

/// A looping locomotion cycle: the root travels at `speed` m/s along its heading while
/// turning at `turn` rad/s (positive is to the left), and the feet stride with it.
fn locomotion(name: &str, duration: f32, speed: f32, turn: f32) -> AnimationClip {
    let keys = (duration * 60.0) as usize + 1;
    let times: Vec<f32> = (0..keys)
        .map(|i| duration * i as f32 / (keys - 1) as f32)
        .collect();
    let heading = |t: f32| Quat::from_rotation_y(turn * t);
    let position = |t: f32| {
        if turn.abs() < 1e-6 {
            Vec3::new(0.0, 0.0, -speed * t)
        } else {
            let r = speed / turn;
            Vec3::new(r * ((turn * t).cos() - 1.0), 0.0, -r * (turn * t).sin())
        }
    };
    let stride = (speed * 0.12).min(0.5);
    let foot = |t: f32, side: f32, x: f32| {
        let phase = TAU * t / duration + if side > 0.0 { 0.0 } else { 0.5 * TAU };
        Vec3::new(x, -1.0 + 0.1 * phase.sin().max(0.0), -stride * phase.cos())
    };
    let channel = |joint, values| Channel {
        joint,
        times: times.clone(),
        values,
        step: false,
    };
    AnimationClip {
        name: name.into(),
        duration,
        channels: vec![
            channel(
                0,
                Keyframes::Translation(times.iter().map(|&t| position(t)).collect()),
            ),
            channel(
                0,
                Keyframes::Rotation(times.iter().map(|&t| heading(t)).collect()),
            ),
            channel(
                2,
                Keyframes::Translation(times.iter().map(|&t| foot(t, -1.0, -0.1)).collect()),
            ),
            channel(
                3,
                Keyframes::Translation(times.iter().map(|&t| foot(t, 1.0, 0.1)).collect()),
            ),
        ],
        morph_channels: Vec::new(),
    }
}

fn set(clips: Vec<AnimationClip>) -> ClipSet {
    let mut set = ClipSet::new(Arc::new(skeleton()), Arc::new(clips), 0);
    set.root_joint = Some(0);
    set
}

fn small_set() -> ClipSet {
    set(vec![
        locomotion("Idle", 1.0, 0.0, 0.0),
        locomotion("RunForward", 0.8, 4.0, 0.0),
        locomotion("TurnLeft", 1.0, 3.0, FRAC_PI_2 * 1.5),
        locomotion("TurnRight", 1.0, 3.0, -FRAC_PI_2 * 1.5),
    ])
}

fn looping(names: &[&str]) -> Vec<DatabaseClip> {
    names
        .iter()
        .map(|name| DatabaseClip {
            name: (*name).into(),
            looping: true,
        })
        .collect()
}

fn small_database() -> (ClipSet, MotionDatabase) {
    let set = small_set();
    let database = MotionDatabase::build(
        &set,
        JOINTS,
        &looping(&["Idle", "RunForward", "TurnLeft", "TurnRight"]),
        30.0,
        FeatureWeights::default(),
    );
    (set, database)
}

/// The clip of the frame the database picks for a request, starting from frame `from`.
fn pick(database: &MotionDatabase, from: Option<usize>, velocity: [f32; 2]) -> String {
    let moving = from.map_or([0.0, 0.0], |f| database.root_velocity[f]);
    let trajectory = database.desired_trajectory(moving, velocity, [0.0, 0.0], 0.2);
    let query = database.query(from, &trajectory);
    let (best, _) = database.search(&query).expect("a frame");
    database.clips[database.frames[best].clip as usize]
        .name
        .clone()
}

#[test]
fn a_database_round_trips() {
    let (_, database) = small_database();
    assert_eq!(database.len(), 30 + 24 + 30 + 30);
    let bytes = database.to_bytes();
    let back = MotionDatabase::from_bytes(&bytes).expect("it reads back");
    assert_eq!(back, database);
    assert_eq!(back.to_bytes(), bytes);
    // Cut short, or not a database at all, it says so.
    assert!(MotionDatabase::from_bytes(&bytes[..bytes.len() - 3]).is_err());
    assert!(MotionDatabase::from_bytes(b"ACKMMDB\0\x09\0\0\0").is_err());
    assert!(MotionDatabase::from_bytes(b"not one").is_err());
}

#[test]
fn a_straight_run_picks_forward_clips_and_a_sharp_turn_picks_turning_ones() {
    let (_, database) = small_database();
    let running = database.clip_frames(1).start + 5;
    let idle = database.clip_frames(0).start + 5;
    // Forward is -Z for this character; left is -X.
    for from in [None, Some(running)] {
        assert_eq!(pick(&database, from, [0.0, -4.0]), "RunForward", "{from:?}");
    }
    // Standing still is the idle, from standing. (From a standstill a run is only picked once
    // the trajectory has got going, and stopping from a run at full tilt keeps the run until
    // it has slowed: a set with start and stop clips would pick those in between.)
    for from in [None, Some(idle)] {
        assert_eq!(pick(&database, from, [0.0, 0.0]), "Idle", "{from:?}");
    }
    for from in [None, Some(running)] {
        assert_eq!(pick(&database, from, [-3.0, 0.0]), "TurnLeft", "{from:?}");
        assert_eq!(pick(&database, from, [3.0, 0.0]), "TurnRight", "{from:?}");
        // Turning back on itself turns one way or the other, never runs on.
        assert!(pick(&database, from, [0.0, 3.0]).starts_with("Turn"));
    }
}

#[test]
fn a_clip_that_does_not_loop_is_searched_only_where_its_future_is_known() {
    let set = small_set();
    let mut clips = looping(&["Idle", "RunForward"]);
    clips.push(DatabaseClip {
        name: "TurnLeft".into(),
        looping: false,
    });
    let database = MotionDatabase::build(&set, JOINTS, &clips, 30.0, FeatureWeights::default());
    // Every frame plays, 0 to 1 s...
    assert_eq!(database.clip_frames(2).len(), 31);
    // ...but a turn asked for finds one no later than 0.6 s before the end.
    for velocity in [[-3.0, 0.0], [-1.0, -2.0], [0.0, 0.0], [-2.0, 1.0]] {
        for from in [None, Some(database.clip_frames(2).start + 25)] {
            let moving = from.map_or([0.0, 0.0], |f| database.root_velocity[f]);
            let trajectory = database.desired_trajectory(moving, velocity, [0.0, 0.0], 0.2);
            let query = database.query(from, &trajectory);
            let (best, _) = database.search(&query).unwrap();
            assert_eq!(
                Some((best, database.cost(&query, best))),
                database.search_brute_force(&query)
            );
            let frame = database.frames[best];
            assert!(frame.clip != 2 || frame.time <= 0.4 + 1e-4, "{frame:?}");
        }
    }
}

/// Plays a motion-matching node asking for `velocity(tick)`; the clip it plays each tick, the
/// pose, and whether it is inertializing.
fn play(ticks: u32, velocity: impl Fn(u32) -> [f32; 2]) -> Vec<(usize, Pose, bool)> {
    let (set, database) = small_database();
    let database = Arc::new(database);
    let machines = BTreeMap::new();
    let mut state = GraphState::default();
    let mut arena = PoseArena::default();
    (0..ticks)
        .map(|tick| {
            arena.clear();
            arena.output = arena.push(PoseExpr::MotionMatch {
                node: 7,
                database: database.clone(),
                velocity: velocity(tick),
                facing: [0.0, 0.0],
                interval: 0.1,
                bias: 0.1,
                blend: 0.2,
            });
            let (pose, _) = state.evaluate(&arena, &set, &machines, TICK);
            let (clip, _, blending) = state.motion_match(7).expect("it played");
            (clip, pose, blending)
        })
        .collect()
}

#[test]
fn the_node_runs_on_then_turns_and_inertializes_into_the_turn() {
    let ticks = play(
        120,
        |tick| if tick < 60 { [0.0, -4.0] } else { [-3.0, 0.0] },
    );
    assert!(ticks[..60].iter().all(|(clip, _, _)| *clip == 1), "it runs");
    let turned = ticks[60..]
        .iter()
        .position(|(clip, _, _)| *clip == 2)
        .expect("it turns left");
    assert!(turned <= 8, "within a search of asking: {turned} ticks");
    assert!(ticks[60 + turned].2, "and blends into it");
    // The root's travel is taken out of the pose: the root stays put while the clips run.
    for (_, pose, _) in &ticks {
        let root = pose.joints[0].translation;
        assert!(root.x.abs() < 1e-4 && root.z.abs() < 1e-4, "{root}");
    }
    // No jump at the switch: the feet move no more in that tick than a running stride does.
    let foot = |pose: &Pose| pose.joints[2].translation;
    let stride = ticks[1..60]
        .windows(2)
        .map(|w| (foot(&w[1].1) - foot(&w[0].1)).length())
        .fold(0.0f32, f32::max);
    for w in ticks[58..100].windows(2) {
        let step = (foot(&w[1].1) - foot(&w[0].1)).length();
        assert!(step < stride * 1.5 + 1e-3, "{step} against {stride}");
    }
}

#[test]
fn the_search_is_the_brute_force_answer_and_repeats_to_the_bit() {
    let (set, database) = big_database();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    for _ in 0..300 {
        let mut query = [0.0f32; FEATURES];
        for v in &mut query {
            *v = (random() - 0.5) * 6.0;
        }
        assert_eq!(database.search(&query), database.search_brute_force(&query));
    }
    // Two builds of the same clips are the same database, byte for byte.
    let again = MotionDatabase::build(
        &set,
        JOINTS,
        &database.clips,
        30.0,
        FeatureWeights::default(),
    );
    assert_eq!(again.to_bytes(), database.to_bytes());
    // And the node, played twice, poses the same.
    let request = |tick: u32| match tick / 40 {
        0 => [0.0, -4.0],
        1 => [-2.0, -2.0],
        2 => [3.0, 0.0],
        _ => [0.0, 0.0],
    };
    let a: Vec<Pose> = play(200, request).into_iter().map(|t| t.1).collect();
    let b: Vec<Pose> = play(200, request).into_iter().map(|t| t.1).collect();
    assert_eq!(a, b);
}

/// Forty clips of five seconds at 30 Hz: 6,000 frames, about what a few minutes of
/// locomotion capture gives.
fn big_database() -> (ClipSet, MotionDatabase) {
    let mut clips = Vec::new();
    for i in 0..40 {
        let speed = 0.5 + (i % 8) as f32 * 0.6;
        let turn = ((i / 8) as f32 - 2.0) * 0.6;
        clips.push(locomotion(&format!("Clip{i}"), 5.0, speed, turn));
    }
    let names: Vec<String> = clips.iter().map(|c| c.name.clone()).collect();
    let set = set(clips);
    let entries: Vec<DatabaseClip> = names
        .into_iter()
        .map(|name| DatabaseClip {
            name,
            looping: true,
        })
        .collect();
    let database = MotionDatabase::build(&set, JOINTS, &entries, 30.0, FeatureWeights::default());
    (set, database)
}

/// The budget: a search of a 6,000-frame database in under a millisecond even in a debug
/// build (the release figure is in docs/perf.md). A character searches every 0.1 s, so its
/// share of a 60 Hz tick is a sixth of that.
#[test]
fn a_search_fits_its_budget() {
    let (_, database) = big_database();
    assert_eq!(database.len(), 6000);
    let mut queries = Vec::new();
    for frame in (0..database.len()).step_by(37) {
        for velocity in [[0.0, -1.0], [-2.5, -1.0], [3.0, 2.0]] {
            let moving = database.root_velocity[frame];
            let trajectory = database.desired_trajectory(moving, velocity, [0.0, 0.0], 0.2);
            queries.push(database.query(Some(frame), &trajectory));
        }
    }
    let start = Instant::now();
    let mut found = 0usize;
    for query in &queries {
        found += database.search(query).map_or(0, |(f, _)| f);
    }
    let each = start.elapsed().as_secs_f64() * 1000.0 / queries.len() as f64;
    eprintln!(
        "{} searches of {} frames: {each:.4} ms each ({found})",
        queries.len(),
        database.len()
    );
    assert!(each < 1.0, "{each} ms a search");
}
