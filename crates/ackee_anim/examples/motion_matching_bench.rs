//! What motion matching costs: building a database, keeping it, searching it, and a
//! motion-matching node's tick on a humanoid-sized skeleton. The figures in `docs/perf.md`
//! (Phase 35d) come from this, in a release build:
//!
//! ```text
//! cargo run --release -p ackee_anim --example motion_matching_bench
//! ```

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Instant;

use ackee_anim::{
    ClipSet, DatabaseClip, FeatureWeights, GraphState, MatchJoints, MotionDatabase, PoseArena,
    PoseExpr,
};
use ackee_asset::animation::{AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};

/// A search, for timing.
type Search<'a> = dyn Fn(&[f32; 30]) -> Option<(usize, f32)> + 'a;

/// A root, hips, two feet and 61 more joints in a chain under the hips: 65, a humanoid's
/// count, every one of them animated.
const EXTRA: usize = 61;

fn skeleton() -> Skeleton {
    let joint = |name: String, parent, at: Vec3| Joint {
        name,
        parent,
        rest: JointPose {
            translation: at,
            ..Default::default()
        },
    };
    let mut joints = vec![
        joint("root".into(), None, Vec3::ZERO),
        joint("hips".into(), Some(0), Vec3::new(0.0, 1.0, 0.0)),
        joint("leftFoot".into(), Some(1), Vec3::new(-0.1, -1.0, 0.0)),
        joint("rightFoot".into(), Some(1), Vec3::new(0.1, -1.0, 0.0)),
    ];
    for i in 0..EXTRA {
        let parent = if i == 0 { 1 } else { joints.len() - 1 };
        joints.push(joint(
            format!("j{i}"),
            Some(parent),
            Vec3::new(0.0, 0.02, 0.0),
        ));
    }
    let count = joints.len();
    Skeleton {
        joints,
        inverse_bind: vec![Mat4::IDENTITY; count],
        root: Mat4::IDENTITY,
    }
}

fn clip(name: String, duration: f32, speed: f32, turn: f32) -> AnimationClip {
    let keys = (duration * 30.0) as usize + 1;
    let times: Vec<f32> = (0..keys)
        .map(|i| duration * i as f32 / (keys - 1) as f32)
        .collect();
    let position = |t: f32| {
        if turn.abs() < 1e-6 {
            Vec3::new(0.0, 0.0, -speed * t)
        } else {
            let r = speed / turn;
            Vec3::new(r * ((turn * t).cos() - 1.0), 0.0, -r * (turn * t).sin())
        }
    };
    let channel = |joint, values| Channel {
        joint,
        times: times.clone(),
        values,
        step: false,
    };
    let foot = |t: f32, side: f32| {
        let phase = TAU * t / duration + if side > 0.0 { 0.0 } else { 0.5 * TAU };
        Vec3::new(
            0.1 * side,
            -1.0 + 0.1 * phase.sin().max(0.0),
            -0.3 * phase.cos(),
        )
    };
    let mut channels = vec![
        channel(
            0,
            Keyframes::Translation(times.iter().map(|&t| position(t)).collect()),
        ),
        channel(
            0,
            Keyframes::Rotation(
                times
                    .iter()
                    .map(|&t| Quat::from_rotation_y(turn * t))
                    .collect(),
            ),
        ),
        channel(
            2,
            Keyframes::Translation(times.iter().map(|&t| foot(t, -1.0)).collect()),
        ),
        channel(
            3,
            Keyframes::Translation(times.iter().map(|&t| foot(t, 1.0)).collect()),
        ),
    ];
    for j in 0..EXTRA {
        channels.push(channel(
            4 + j,
            Keyframes::Rotation(
                times
                    .iter()
                    .map(|&t| Quat::from_rotation_x(0.1 * (TAU * t / duration + j as f32).sin()))
                    .collect(),
            ),
        ));
    }
    AnimationClip {
        name,
        duration,
        channels,
        morph_channels: Vec::new(),
    }
}

fn main() {
    let joints = MatchJoints {
        root: 0,
        hips: 1,
        left_foot: 2,
        right_foot: 3,
    };
    println!("motion matching, {} joints", EXTRA + 4);
    for clip_count in [8usize, 40, 160] {
        let clips: Vec<AnimationClip> = (0..clip_count)
            .map(|i| {
                let speed = 0.5 + (i % 8) as f32 * 0.6;
                let turn = ((i / 8) % 5) as f32 * 0.6 - 1.2;
                clip(format!("Clip{i}"), 5.0, speed, turn)
            })
            .collect();
        let entries: Vec<DatabaseClip> = clips
            .iter()
            .map(|c| DatabaseClip {
                name: c.name.clone(),
                looping: true,
            })
            .collect();
        let mut set = ClipSet::new(Arc::new(skeleton()), Arc::new(clips), 0);
        set.root_joint = Some(0);

        let start = Instant::now();
        let database =
            MotionDatabase::build(&set, joints, &entries, 30.0, FeatureWeights::default());
        let build = start.elapsed().as_secs_f64() * 1000.0;
        let bytes = database.to_bytes().len();

        let mut queries = Vec::new();
        for frame in (0..database.len()).step_by(7) {
            for velocity in [[0.0, -1.0], [-2.5, -1.0], [3.0, 2.0], [0.0, 0.0]] {
                let trajectory = database.desired_trajectory(
                    database.root_velocity[frame],
                    velocity,
                    [0.0, 0.0],
                    0.2,
                );
                queries.push(database.query(Some(frame), &trajectory));
            }
        }
        let time = |f: &Search<'_>| {
            let start = Instant::now();
            let mut sink = 0usize;
            for _ in 0..3 {
                for query in &queries {
                    sink = sink.wrapping_add(f(query).map_or(0, |(i, _)| i));
                }
            }
            (
                start.elapsed().as_secs_f64() * 1000.0 / (3 * queries.len()) as f64,
                sink,
            )
        };
        let (pruned, a) = time(&|q| database.search(q));
        let (brute, b) = time(&|q| database.search_brute_force(q));
        assert_eq!(a, b);

        // A node, ticking at 60 Hz and searching every 0.1 s, asking for a new direction
        // every second.
        let database = Arc::new(database);
        let machines = BTreeMap::new();
        let mut state = GraphState::default();
        let mut arena = PoseArena::default();
        let ticks = 3600;
        let start = Instant::now();
        for tick in 0..ticks {
            let angle = (tick / 60) as f32 * 1.3;
            arena.clear();
            arena.output = arena.push(PoseExpr::MotionMatch {
                node: 1,
                database: database.clone(),
                velocity: [3.0 * angle.sin(), -3.0 * angle.cos()],
                facing: [0.0, 0.0],
                interval: 0.1,
                bias: 0.1,
                blend: 0.2,
            });
            std::hint::black_box(state.evaluate(&arena, &set, &machines, 1.0 / 60.0));
        }
        let tick = start.elapsed().as_secs_f64() * 1000.0 / ticks as f64;

        // A plain clip player on the same skeleton, for comparison.
        let mut state = GraphState::default();
        let start = Instant::now();
        for _ in 0..ticks {
            arena.clear();
            arena.output = arena.push(PoseExpr::Clip {
                node: 1,
                clip: "Clip0".into(),
                speed: 1.0,
                looping: true,
                start: 0.0,
                sync_group: None,
            });
            std::hint::black_box(state.evaluate(&arena, &set, &machines, 1.0 / 60.0));
        }
        let plain = start.elapsed().as_secs_f64() * 1000.0 / ticks as f64;

        println!(
            "{:>6} frames ({clip_count} clips of 5 s): build {build:.1} ms, {:.0} KiB; search \
             {pruned:.4} ms ({brute:.4} ms brute force); node tick {tick:.4} ms against a clip \
             player's {plain:.4} ms",
            database.len(),
            bytes as f64 / 1024.0,
        );
    }
}
