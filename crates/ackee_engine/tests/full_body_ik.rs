//! Phase 65a: full-body IK in a real headless run.
//!
//! The character studio's figure reaches its right hand out in front of it with both feet
//! pinned (`Reach` in `samples/character_rust`). Its skeleton names a humanoid but the scene gives
//! it no rig, so the first effector gameplay sets attaches one. While the reach is all the way
//! in, the hand is on the point and the feet stay where they stood; and two runs report the same
//! poses to the bit.

mod support;

use std::path::PathBuf;

use ackee_engine::characters::socket_transform;
use ackee_engine::game::{GameAssets, GamePlugin, GameReport, InputReplay};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::rigs::CharacterRig;

/// Where `Reach` puts the hand, from where the figure stands (`REACH_OFFSET` in the module).
const REACH_OFFSET: Vec3 = Vec3::new(-0.25, 1.15, 0.35);
/// The reach is over by 2.1 s; a little after it.
const FRAMES: u64 = 150;

fn assets() -> PathBuf {
    support::root().join("samples/character_assets")
}

#[derive(Debug, Default)]
struct Observed {
    peak: f64,
    hand_worst: f32,
    feet_moved: f32,
    rigged: bool,
    report: String,
}

fn global(world: &World, name: &str) -> f64 {
    GameReport::capture(world)
        .globals
        .get(name)
        .copied()
        .unwrap_or_default()
}

fn run() -> Observed {
    let dir = support::scratch("full_body_ik", "studio");
    let assets = assets();
    let mut app = App::new();
    app.load_module(support::rust_module("character_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: dir,
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    let replay = InputRecording::load(&assets.join("replays/studio.ron")).unwrap();
    app.world_mut().insert_resource(InputReplay(replay));
    let mut game = app.into_simulation().unwrap();

    let mut out = Observed::default();
    let mut feet: Option<[Vec3; 2]> = None;
    for _ in 0..FRAMES {
        game.step().unwrap();
        let world = game.world();
        let figure = support::named(world, "Character");
        let reach = global(world, "reach");
        out.peak = out.peak.max(reach);
        out.rigged |= world.has::<CharacterRig>(figure);
        let foot = |joint| socket_transform(world, figure, joint).map_or(Vec3::ZERO, |(p, _)| p);
        if reach > 0.0 && feet.is_none() {
            feet = Some([foot("foot.L"), foot("foot.R")]);
        }
        if reach >= 1.0 {
            let here = world.get::<Transform>(figure).copied().unwrap_or_default();
            let target = here.translation + REACH_OFFSET;
            if let Some((hand, _)) = socket_transform(world, figure, "hand.R") {
                out.hand_worst = out.hand_worst.max(hand.distance(target));
            }
            if let Some([left, right]) = feet {
                out.feet_moved = out
                    .feet_moved
                    .max(foot("foot.L").distance(left))
                    .max(foot("foot.R").distance(right));
            }
        }
    }
    out.report = GameReport::capture(game.world()).to_json();
    out
}

#[test]
fn the_figure_reaches_the_point_with_its_feet_where_they_stood() {
    let first = run();
    assert!(first.rigged, "the first effector attached a rig");
    assert_eq!(first.peak, 1.0, "the reach eased all the way in");
    assert!(
        first.hand_worst < 0.01,
        "the hand stayed within a centimetre of the point: {} m",
        first.hand_worst
    );
    assert!(
        first.feet_moved < 0.005,
        "the pinned feet stayed put: {} m",
        first.feet_moved
    );
    let second = run();
    assert_eq!(first.report, second.report, "two runs report the same");
}
