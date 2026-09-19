//! The island sample: the walker crosses the beach onto the grass with a footstep for each
//! ground it stands on, the terrain under it is always loaded however far it walks, the
//! boulders roll down the hill, and both languages play it out the same way. The last test
//! flies 4 km over the island instead of walking it, and watches the streamer's budget.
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
        ..Default::default()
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

/// The island's terrain, a camera flying over it and a character kept under the camera. No
/// gameplay module: the flight is flown from the test, frame by frame. Paths resolve against
/// `samples/terrain_assets`, so the terrain's tiles and foliage are the sample's own.
const FLIGHT: &str = r#"(
    entities: [
        (
            name: Some("Island"),
            terrain: Some((
                asset: "terrain/island.terrain.ron",
                world_size: 2000.0,
                height_scale: 140.0,
                friction: 0.9,
                load_radius: 400.0,
                tile_budget: 24,
            )),
        ),
        (
            name: Some("Flyer"),
            transform: (translation: (-950.0, 240.0, -950.0)),
            camera: Some((fov_degrees: 65.0, far: 2400.0)),
        ),
        (
            name: Some("Walker"),
            transform: (translation: (-950.0, 200.0, -950.0)),
            collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
            character_controller: Some((step_height: 0.4, max_slope_degrees: 52.0, snap_to_ground: 0.4)),
        ),
    ],
)"#;

/// The flight's corners, in the terrain's own space: across the island on its diagonal, then
/// west along the far edge. 4587 m over the 2 × 2 km island, so 4 km is flown before the end.
const WAYPOINTS: [(f32, f32); 3] = [(-950.0, -950.0), (950.0, 950.0), (-950.0, 950.0)];

fn leg_length(from: (f32, f32), to: (f32, f32)) -> f32 {
    ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt()
}

/// Where the flight has reached after `flown` meters along [`WAYPOINTS`].
fn along_the_flight(flown: f32) -> (f32, f32) {
    let mut left = flown;
    for pair in WAYPOINTS.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let leg = leg_length(from, to);
        if left <= leg {
            let t = left / leg;
            return (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        }
        left -= leg;
    }
    *WAYPOINTS.last().unwrap()
}

/// The done-when fly-through: 4 km over the island at 10 m a frame. The streamer never holds
/// more tiles than the terrain's budget (nor more than their bytes), and the character under
/// the camera always has a height field beneath it.
#[test]
fn a_4_km_fly_through_stays_within_the_budget_with_ground_underneath() {
    use std::collections::BTreeSet;

    use ackee_engine::game::{GameAssets, GamePlugin, spawn_scene};
    use ackee_engine::physics::Physics;
    use ackee_engine::prelude::*;
    use ackee_engine::scene::format::SceneFile;
    use ackee_engine::terrain::TILE_MEMORY;
    use ackee_engine::terrain_streaming::TerrainStream;

    /// The island's `tile_budget`, as `FLIGHT` (and the sample's `level.ron`) sets it.
    const BUDGET: usize = 24;
    const METERS: f32 = 4000.0;
    const STEP: f32 = 10.0;

    let dir = support::scratch("terrain_sample", "fly_through");
    // GamePlugin loads its startup scene relative to the scene file; the flight's assets are
    // the sample's, so it spawns from the string below instead, against the sample's root.
    let empty = dir.join("empty.ron");
    std::fs::write(&empty, "(entities: [])").unwrap();
    let root = assets();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: root.clone(),
            scene: empty,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.add_startup_system(move |world| {
        let scene = SceneFile::parse(FLIGHT, &root.join("flight.ron")).unwrap();
        spawn_scene(world, &scene, &root).unwrap();
    });
    let mut game = app.into_simulation().unwrap();
    let island = support::named(game.world(), "Island");
    let flyer = support::named(game.world(), "Flyer");
    let walker = support::named(game.world(), "Walker");

    let flight: f32 = WAYPOINTS.windows(2).map(|p| leg_length(p[0], p[1])).sum();
    assert!(flight >= METERS, "the flight is only {flight} m long");
    let mut most_tiles = 0;
    let mut most_memory = 0;
    let mut ever_loaded: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut evicted: BTreeSet<(u32, u32)> = BTreeSet::new();
    for frame in 0..=(METERS / STEP) as u32 {
        let (x, z) = along_the_flight(frame as f32 * STEP);
        game.world_mut()
            .get_mut::<Transform>(flyer)
            .unwrap()
            .translation = Vec3::new(x, 240.0, z);
        game.world_mut()
            .get_mut::<Transform>(walker)
            .unwrap()
            .translation = Vec3::new(x, 200.0, z);
        game.step().unwrap();

        let world = game.world();
        let stream = &world.get::<TerrainStream>(island).unwrap().0;
        let loaded: BTreeSet<(u32, u32)> = stream.loaded_tiles().into_iter().collect();
        assert!(
            loaded.len() <= BUDGET,
            "{} tiles loaded at ({x}, {z}), frame {frame}",
            loaded.len()
        );
        assert!(
            stream.memory() <= BUDGET * TILE_MEMORY,
            "{} bytes of tiles at ({x}, {z}), frame {frame}",
            stream.memory()
        );
        most_tiles = most_tiles.max(loaded.len());
        most_memory = most_memory.max(stream.memory());
        evicted.extend(ever_loaded.difference(&loaded).copied());
        ever_loaded.extend(loaded.iter().copied());

        // The ground under the character: the island's height field, not its own capsule.
        let hit = world.resource::<Physics>().unwrap().raycast(
            Vec3::new(x, 200.0, z),
            Vec3::NEG_Y,
            250.0,
            Some(walker),
        );
        assert_eq!(
            hit.map(|hit| hit.entity),
            Some(island),
            "no collider under the character at ({x}, {z}), frame {frame}"
        );
    }

    // The flight really streamed: it crossed most of the island, and what fell behind it was
    // evicted rather than the whole island piling up under the budget.
    eprintln!(
        "4 km over the island: {} of the 64 tiles loaded, {} of them evicted again, at most \
         {most_tiles} at once ({:.1} MiB of the {:.1} MiB budget)",
        ever_loaded.len(),
        evicted.len(),
        most_memory as f64 / (1024.0 * 1024.0),
        (BUDGET * TILE_MEMORY) as f64 / (1024.0 * 1024.0),
    );
    assert!(ever_loaded.len() > 32, "{} tiles seen", ever_loaded.len());
    assert!(!evicted.is_empty(), "nothing was evicted behind the camera");
    assert!(most_tiles > 8, "at most {most_tiles} tiles loaded at once");
}
