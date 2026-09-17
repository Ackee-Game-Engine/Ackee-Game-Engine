//! The island sample: the walker crosses the beach onto the grass with a footstep for each
//! ground it stands on, the terrain under it is always loaded however far it walks, the
//! boulders roll down the hill, a four-kilometer crossing stays within the tile budget with
//! ground under the character the whole way, and both languages play it out the same way.
//!
//! Builds `samples/terrain_rust` and `samples/terrain_cpp` and simulates each without a GPU.

mod support;

use std::path::PathBuf;

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

fn assets() -> PathBuf {
    support::root().join("samples/terrain_assets")
}

fn replay() -> InputRecording {
    InputRecording::load(&assets().join("replays/walk.ron")).unwrap()
}

/// Walking north (inland) from the first frame to the last.
fn walk_north(frames: u64) -> InputRecording {
    InputRecording {
        events: vec![
            KeyEvent {
                frame: 2,
                key: KeyCode::KeyW,
                down: true,
            },
            KeyEvent {
                frame: frames - 2,
                key: KeyCode::KeyW,
                down: false,
            },
        ],
    }
}

fn count(report: &GameReport, sound: &str) -> usize {
    report.sounds.iter().filter(|s| *s == sound).count()
}

fn steps(report: &GameReport) -> usize {
    ["step_sand", "step_grass", "step_rock"]
        .iter()
        .map(|name| count(report, &format!("sounds/{name}.wav")))
        .sum()
}

#[test]
fn the_walker_crosses_the_beach_onto_the_grass() {
    let dir = support::scratch("terrain_sample", "rust_walk");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        replay(),
        480,
        &dir,
    );

    // The footsteps follow the ground: sand where the walker starts, grass once it is up the
    // beach, and none of the rock that is half a kilometer inland.
    assert!(count(&report, "sounds/step_sand.wav") >= 2, "{report:?}");
    assert!(count(&report, "sounds/step_grass.wav") >= 8, "{report:?}");
    assert_eq!(count(&report, "sounds/step_rock.wav"), 0, "{report:?}");
    assert_eq!(report.globals["steps"], steps(&report) as f64);

    // The replay turns the camera halfway through, and the walker walks where the camera looks,
    // so it leaves the beach on a curve. Wherever that takes it, it is off the sand it started
    // on, above the water, and standing on ground it walked to.
    let walker = report.positions["Walker"];
    let walked = ((walker.x - 0.0).powi(2) + (walker.z - 878.0).powi(2)).sqrt();
    assert!(walked > 20.0, "walked at least 20 m: {walker:?}");
    assert!(
        walker.y > 13.0 && walker.y < 40.0,
        "above the water, on the low ground: {walker:?}"
    );
}

/// The done-when walk: the ground under the character is always there, however far it walks,
/// and the surfaces it crosses name themselves.
#[test]
fn a_long_walk_inland_never_runs_out_of_ground() {
    const FRAMES: u64 = 7500;
    let dir = support::scratch("terrain_sample", "rust_inland");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        walk_north(FRAMES),
        FRAMES,
        &dir,
    );

    // Walking a hundred seconds at 6 m/s crosses the beach, the meadows and the rock cap in
    // the middle of the island — about 600 m and four tiles.
    let walker = report.positions["Walker"];
    eprintln!(
        "the walker ended at {walker:?} after {} steps: {} on sand, {} on grass, {} on rock",
        steps(&report),
        count(&report, "sounds/step_sand.wav"),
        count(&report, "sounds/step_grass.wav"),
        count(&report, "sounds/step_rock.wav"),
    );
    assert!(walker.z < 260.0, "reached the middle: {walker:?}");
    assert!(walker.y > 100.0, "climbed the cap: {walker:?}");
    for ground in ["step_sand", "step_grass", "step_rock"] {
        assert!(
            count(&report, &format!("sounds/{ground}.wav")) > 0,
            "{ground} underfoot at some point"
        );
    }
    // A step every 2.1 m: had the ground ever gone missing under it, the walker would have
    // fallen through and stopped stepping.
    assert!(steps(&report) > 200, "{} steps", steps(&report));
}

#[test]
fn boulders_roll_down_the_hill() {
    let dir = support::scratch("terrain_sample", "rust_boulders");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        replay(),
        480,
        &dir,
    );
    for name in ["Boulder1", "Boulder4", "Boulder6"] {
        let boulder = report.positions[name];
        assert!(
            boulder.z > 806.0,
            "{name} rolled down the slope, toward the beach: {boulder:?}"
        );
        assert!(
            boulder.y > 12.0,
            "{name} is still above the sea: {boulder:?}"
        );
    }
}

/// Done-when: a four-kilometer crossing of the island stays within the terrain's tile memory
/// budget, and the character never lacks a collider underneath.
///
/// The walker is carried along a path that crosses the island twice — 4 km at 25 m/s, with the
/// sample's own camera following it — and every frame the test checks the streamer against the
/// scene's `tile_budget` and fires a ray straight down at the character to see the ground it
/// stands on.
#[test]
fn a_four_kilometer_crossing_keeps_its_budget_and_its_ground() {
    use ackee_engine::App;
    use ackee_engine::game::{GameAssets, GamePlugin};
    use ackee_engine::physics::Physics;
    use ackee_engine::prelude::*;
    use ackee_engine::scene::Name;
    use ackee_engine::terrain::{Terrain, TerrainStream};
    use std::time::Duration;

    /// Meters flown, and how fast.
    const DISTANCE: f32 = 4000.0;
    const SPEED: f32 = 25.0;

    let dir = support::scratch("terrain_sample", "crossing");
    let mut app = App::new();
    app.set_fixed_delta(Some(Duration::from_secs_f64(1.0 / 60.0)));
    app.load_module(&support::rust_module("terrain_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets(),
            scene: assets().join("level.ron"),
            save_dir: dir.clone(),
        },
        input_map: Some(assets().join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut game = app.into_simulation().unwrap();
    game.step().unwrap();

    let find = |world: &World, name: &str| {
        world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap_or_else(|| panic!("no entity named {name}"))
    };
    let island = find(game.world(), "Island");
    let walker = find(game.world(), "Walker");
    let budget = game
        .world()
        .get::<Terrain>(island)
        .expect("the island has a terrain")
        .tile_budget as usize;

    // A path over the island and back: south-west corner, north-east corner, south-east.
    let legs = [
        (Vec3::new(-700.0, 0.0, 700.0), Vec3::new(700.0, 0.0, -700.0)),
        (Vec3::new(700.0, 0.0, -700.0), Vec3::new(700.0, 0.0, 700.0)),
        (Vec3::new(700.0, 0.0, 700.0), Vec3::new(-700.0, 0.0, -600.0)),
    ];
    let mut flown = 0.0f32;
    let mut leg = 0usize;
    let mut along = 0.0f32;
    let (mut worst_tiles, mut worst_memory, mut worst_gap) = (0usize, 0usize, 0.0f32);
    let (mut unloaded, mut blocked) = (0u32, 0u32);
    let mut frames = 0u32;

    while flown < DISTANCE {
        let (from, to) = legs[leg % legs.len()];
        let length = (to - from).length();
        along += SPEED / 60.0;
        flown += SPEED / 60.0;
        if along >= length {
            along = 0.0;
            leg += 1;
            continue;
        }
        let at = from + (to - from) / length * along;
        // Put the walker on the ground the terrain query reports, as a flight would.
        let sample = ackee_engine::script_host::terrain_sample(game.world(), at.x, at.z);
        let ground = sample.as_ref().map_or(12.0, |sample| sample.height);
        let transform = Transform {
            translation: Vec3::new(at.x, ground + 1.0, at.z),
            ..Transform::default()
        };
        let world = game.world_mut();
        let _ = world.insert(walker, transform);
        game.step().unwrap();
        frames += 1;

        let world = game.world();
        let stream = world
            .get::<TerrainStream>(island)
            .expect("the island streams");
        let loaded = stream.0.loaded_tiles().len();
        worst_tiles = worst_tiles.max(loaded);
        worst_memory = worst_memory.max(stream.0.memory());
        assert!(
            loaded <= budget,
            "{loaded} tiles loaded, over the scene's budget of {budget}"
        );

        // The ground under the character: a ray straight down from its head.
        let physics = world.resource::<Physics>().expect("physics");
        let head = Vec3::new(at.x, ground + 3.0, at.z);
        let hit = physics
            // The character's own capsule is around the ray's start; the ground is what matters.
            .raycast(head, Vec3::NEG_Y, 12.0, Some(walker))
            .unwrap_or_else(|| {
                panic!("no collider under the character at ({}, {})", at.x, at.z);
            });
        assert_eq!(hit.entity, island, "the ground is the island's height field");
        match sample {
            Some(sample) => {
                let gap = (sample.height - hit.point.y).abs();
                if gap > 0.5 {
                    // A palm stands where the character does: its capsules belong to the
                    // terrain entity too, so the ray stops in the trunk above the ground.
                    blocked += 1;
                } else {
                    // Otherwise the collider and the query agree about where the ground is.
                    worst_gap = worst_gap.max(gap);
                }
            }
            // Only while the first tiles are still loading, before the flight is under way.
            None => unloaded += 1,
        }
    }

    eprintln!(
        "flew {DISTANCE} m in {frames} frames: at most {worst_tiles} of {budget} tiles loaded \
         ({:.1} MB), the collider never more than {worst_gap:.3} m from the query's ground, \
         {unloaded} frames before the first tiles arrived and {blocked} with a palm in the way",
        worst_memory as f64 / 1_048_576.0
    );
    assert!(worst_tiles > 1, "tiles streamed in along the way");
    assert!(worst_gap < 0.05, "the colliders follow the heights within 5 cm");
    assert!(
        unloaded < 120,
        "{unloaded} frames without a loaded tile underneath"
    );
    assert!(
        blocked * 10 < frames,
        "{blocked} of {frames} frames stood in a palm"
    );
}

/// The recorded replay is compared through `samples/parity.toml` (`tests/parity.rs`); this
/// adds the long walk inland, which crosses tiles as they stream.
#[test]
fn cpp_and_rust_walk_the_island_identically() {
    let Some(cpp) = support::cpp_module("terrain_cpp") else {
        return;
    };
    let rust = support::rust_module("terrain_rust");
    let recording = walk_north(1800);
    let rust_dir = support::scratch("terrain_sample", "parity_rust");
    let cpp_dir = support::scratch("terrain_sample", "parity_cpp");
    let rust_report = support::simulate(&rust, &assets(), recording.clone(), 1800, &rust_dir);
    let cpp_report = support::simulate(&cpp, &assets(), recording, 1800, &cpp_dir);
    std::fs::write(rust_dir.join("report.json"), rust_report.to_json()).unwrap();
    std::fs::write(cpp_dir.join("report.json"), cpp_report.to_json()).unwrap();
    assert_eq!(
        cpp_report.to_json(),
        rust_report.to_json(),
        "identical outcomes"
    );
}
