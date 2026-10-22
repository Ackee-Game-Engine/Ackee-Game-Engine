//! Phase 65a: full-body IK in a real headless run.
//!
//! The character studio's figure reaches its right hand out in front of it with both feet
//! pinned (`Reach` in `samples/character_rust`). Its skeleton names a humanoid but the scene gives
//! it no rig, so the first effector gameplay sets attaches one. While the reach is all the way
//! in, the hand is on the point and the feet stay on their pins; and two runs report the same
//! poses to the bit. The rig debugger is asked to record the figure before it has a rig (Phase
//! 65c), and the solve is written down from the tick the rig arrives.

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
    /// Ticks whose full-body solve the rig debugger had written down.
    recorded: u32,
    /// The worst a recorded effector ended from where it was going, metres.
    recorded_miss: f32,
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
    // The editor's rig debugger, switched on before gameplay has given the figure a rig.
    let figure = support::named(game.world(), "Character");
    assert!(!game.world().has::<CharacterRig>(figure), "no rig yet");
    assert!(
        ackee_engine::rigs::record_rig(game.world_mut(), figure, true),
        "a humanoid can be recorded before its rig exists"
    );

    let mut out = Observed::default();
    for _ in 0..FRAMES {
        game.step().unwrap();
        let world = game.world();
        let figure = support::named(world, "Character");
        let reach = global(world, "reach");
        out.peak = out.peak.max(reach);
        out.rigged |= world.has::<CharacterRig>(figure);
        if let Some(step) = world
            .get::<CharacterRig>(figure)
            .and_then(CharacterRig::last_solve)
        {
            assert_eq!(step.kind, "Full Body IK");
            assert_eq!(step.before.len(), step.after.len());
            out.recorded += 1;
            if reach >= 1.0 {
                for &(at, going) in &step.effectors {
                    out.recorded_miss = out.recorded_miss.max(at.distance(going));
                }
            }
        }
        if reach >= 1.0 {
            let here = world.get::<Transform>(figure).copied().unwrap_or_default();
            let target = here.translation + REACH_OFFSET;
            if let Some((hand, _)) = socket_transform(world, figure, "hand.R") {
                out.hand_worst = out.hand_worst.max(hand.distance(target));
            }
            // A pin holds a foot where the animation puts it on each tick (the idle sways it a
            // little), so what is checked is that the solve kept each foot on its pin.
            for foot in ["left_foot", "right_foot"] {
                let miss = ackee_engine::rigs::fbik_effector_error(world, figure, foot)
                    .expect("a pinned foot is solved");
                out.feet_moved = out.feet_moved.max(miss);
            }
        }
    }
    out.report = GameReport::capture(game.world()).to_json();
    out
}

#[test]
fn the_figure_reaches_the_point_with_its_feet_on_their_pins() {
    let first = run();
    assert!(first.rigged, "the first effector attached a rig");
    assert!(
        first.recorded > 0,
        "the debugger recorded the solve from the rig's first tick"
    );
    assert!(
        first.recorded_miss < 0.01,
        "and each effector ended where the record says it was going: {} m",
        first.recorded_miss
    );
    assert_eq!(first.peak, 1.0, "the reach eased all the way in");
    assert!(
        first.hand_worst < 0.01,
        "the hand stayed within a centimetre of the point: {} m",
        first.hand_worst
    );
    assert!(
        first.feet_moved < 1e-3,
        "the pinned feet stayed on their pins: {} m",
        first.feet_moved
    );
    let second = run();
    assert_eq!(first.report, second.report, "two runs report the same");
}
