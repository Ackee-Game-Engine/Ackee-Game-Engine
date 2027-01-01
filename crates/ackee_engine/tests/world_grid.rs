//! Phase 77c: a streaming grid, in a real headless run.
//!
//! A 4 × 4 km world of 256 m cells in two grid layers -- `main`, kept within 300 m, with a
//! marker in every cell and a walking robot in every third, and `detail`, kept within 120 m,
//! with a rock in every cell -- is partitioned to the disk the way the cook and the world
//! editor write it. A player walks across it corner to corner and partway back. The walk runs
//! once with the disk as it is and once with every I/O job held up, with preloads in the
//! background as a wall-clock game has them: no frame waits for the disk (the slow run's
//! frames each take far less than one read), the grid holds the game's clock instead while a
//! cell it needs is still loading, and what the world holds at every tick of game time is the
//! same to the byte.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::preload::BackgroundPreloads;
use ackee_engine::prelude::*;
use ackee_engine::scene::far_field::{DataLayerDesc, GridLayerDesc, WorldPartitionDesc};
use ackee_engine::scene::format::{EntityDesc, MeshDesc, SceneFile, StreamingSourceDesc};
use ackee_engine::scene::{Name, SceneId};
use ackee_engine::world_grid::{CellState, WorldGrid};
use ackee_engine::{App, Simulation};

const SIDE: f32 = 4096.0;
const CELL: f32 = 256.0;

fn at(name: String, x: f32, y: f32, z: f32) -> EntityDesc {
    let mut e = EntityDesc {
        name: Some(name),
        ..Default::default()
    };
    e.transform.translation = [x, y, z];
    e
}

fn world() -> SceneFile {
    let mut scene = SceneFile::default();
    scene.entities.push(EntityDesc {
        name: Some("World".into()),
        world_partition: Some(WorldPartitionDesc {
            cell_size: CELL,
            layers: vec![
                GridLayerDesc {
                    name: "main".into(),
                    range: 300.0,
                },
                GridLayerDesc {
                    name: "detail".into(),
                    range: 120.0,
                },
            ],
            prefetch: 64.0,
            data_layers: vec![DataLayerDesc {
                name: "night".into(),
                active: false,
            }],
            ..Default::default()
        }),
        ..Default::default()
    });
    scene.entities.push(EntityDesc {
        id: Some(2),
        streaming_source: Some(StreamingSourceDesc::default()),
        ..at("Player".into(), 0.0, 0.0, 0.0)
    });
    let cells = (SIDE / CELL) as i32;
    let mut id = 10;
    for cx in 0..cells {
        for cz in 0..cells {
            let (x, z) = ((cx as f32 + 0.5) * CELL, (cz as f32 + 0.5) * CELL);
            id += 1;
            scene.entities.push(EntityDesc {
                id: Some(id),
                grid_layer: Some("main".into()),
                mesh: Some(MeshDesc::Cube),
                ..at(format!("marker {cx} {cz}"), x, 0.5, z)
            });
            if (cx + cz) % 3 == 0 {
                id += 1;
                scene.entities.push(EntityDesc {
                    id: Some(id),
                    grid_layer: Some("main".into()),
                    mesh: Some(MeshDesc::Gltf("models/robot.gltf".into())),
                    animator: Some(ackee_engine::scene::format::AnimatorDesc {
                        clip: Some("Walk".into()),
                        looping: true,
                        playing: true,
                        ..Default::default()
                    }),
                    ..at(format!("robot {cx} {cz}"), x + 20.0, 0.0, z)
                });
            }
            id += 1;
            scene.entities.push(EntityDesc {
                id: Some(id),
                grid_layer: Some("detail".into()),
                mesh: Some(MeshDesc::Sphere),
                ..at(format!("rock {cx} {cz}"), x - 30.0, 0.2, z + 10.0)
            });
            if cx == cz {
                id += 1;
                scene.entities.push(EntityDesc {
                    id: Some(id),
                    grid_layer: Some("main".into()),
                    data_layer: Some("night".into()),
                    ..at(format!("lamp {cx} {cz}"), x, 3.0, z)
                });
            }
        }
    }
    scene
}

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/world_grid")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::copy(
        repository.join("samples/demo_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    std::fs::write(dir.join("level.ron"), world().to_ron()).unwrap();
    let index = ackee_engine::far_field_build::write_partition(&dir, "level.ron")
        .unwrap()
        .expect("the level has a partition");
    assert!(index.cells.len() > 400, "{} cells", index.cells.len());
    dir
}

fn run(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().expect("the scene starts");
    sim.world_mut().insert_resource(BackgroundPreloads);
    sim
}

/// Where the player is after `tick` ticks of game time: from near one corner across to near the
/// other at 24 m a tick, and partway back.
fn walk(tick: u64) -> (f32, f32) {
    let out = 200u64;
    let t = match tick {
        t if t <= out => t as f32,
        t => (2 * out).saturating_sub(t) as f32,
    };
    let along = 100.0 + t * 24.0 / std::f32::consts::SQRT_2;
    (along.min(SIDE - 100.0), along.min(SIDE - 100.0))
}

const TICKS: u64 = 300;

/// Every entity of the scene the world holds, by id: its name and where it is.
fn snapshot(world: &World) -> String {
    let mut rows: Vec<(u64, String)> = world
        .query_ref::<(&SceneId, Option<&Name>, &Transform)>()
        .map(|(id, name, t)| {
            (
                id.0,
                format!("{:?} {:?}", name.map(|n| n.0.as_str()), t.translation),
            )
        })
        .collect();
    rows.sort();
    let mut out: String = rows
        .iter()
        .map(|(id, row)| format!("{id} {row}\n"))
        .collect();
    if let Some(grid) = world.resource::<WorldGrid>() {
        let added: Vec<String> = grid
            .cells
            .iter()
            .filter(|(_, s)| matches!(s, CellState::Added { .. }))
            .map(|(k, s)| format!("{}:{},{}={s:?}", k.layer, k.cell.x, k.cell.z))
            .collect();
        out += &format!("cells {added:?}\n");
    }
    out
}

fn ticks(world: &World) -> u64 {
    let elapsed = world.resource::<Time>().unwrap().elapsed();
    (elapsed.as_secs_f64() * 60.0).round() as u64
}

struct Walked {
    /// The world each tick of game time started from, after the walk's input.
    at: Vec<String>,
    held_frames: u64,
    /// The ticks the clock was held before, however long.
    waits: usize,
    reads_ahead: u64,
    frames: usize,
    slowest: Duration,
}

fn replay(name: &str, delay: Duration, look_ahead: f32, pace: Duration) -> Walked {
    ackee_engine::vfs::set_worker_delay(delay);
    let dir = assets(name);
    let mut sim = run(&dir);
    (sim.world_mut()).insert_resource(ackee_engine::look_ahead::LookAhead::new(look_ahead));
    let mut at = Vec::new();
    let (mut frames, mut waits, mut waited) = (0, 0, false);
    let mut slowest = Duration::ZERO;
    let begun = Instant::now();
    loop {
        let tick = ticks(sim.world());
        if tick >= TICKS {
            break;
        }
        let world = sim.world_mut();
        let player = world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, n)| n.0 == "Player")
            .map(|(e, _)| e)
            .unwrap();
        let (x, z) = walk(tick);
        world
            .insert(player, Transform::from_xyz(x, 0.0, z))
            .unwrap();
        // What the tick about to run starts from, kept if this frame runs one.
        let before = snapshot(sim.world());
        let started = Instant::now();
        sim.step().unwrap();
        // The first frames load the scene itself, which a loading screen covers.
        if frames > 2 {
            slowest = slowest.max(started.elapsed());
        }
        frames += 1;
        // A held frame costs next to nothing, so thousands may pass while a read is out: the
        // limit is the wall clock's.
        if begun.elapsed() > Duration::from_secs(300) {
            let world = sim.world();
            let grid = world.resource::<WorldGrid>().unwrap();
            let loading: Vec<String> = grid
                .cells
                .iter()
                .filter(|(_, s)| !matches!(s, CellState::Added { .. }))
                .map(|(k, s)| {
                    let path = grid.path(k);
                    let preload = world
                        .resource::<ackee_engine::scene::AssetPreloads>()
                        .and_then(|p| p.state(&path));
                    format!("{}:{},{} {s:?} {preload:?}", k.layer, k.cell.x, k.cell.z)
                })
                .collect();
            let entries: Vec<String> = world
                .resource::<ackee_engine::scene::AssetPreloads>()
                .map(|p| p.entries().map(|(k, e)| format!("{k}={e:?}")).collect())
                .unwrap_or_default();
            panic!(
                "the walk never finished at tick {tick}: {loading:?} {:?} in flight {} {entries:?}",
                grid.stats,
                ackee_engine::preload::preloads_in_flight(world)
            );
        }
        // A held frame runs no tick; the frame that does starts from what the held ones left.
        if ticks(sim.world()) > tick {
            at.push(before);
            waits += usize::from(std::mem::take(&mut waited));
            std::thread::sleep(pace);
        } else {
            waited = true;
        }
    }
    let stats = sim
        .world()
        .resource::<WorldGrid>()
        .map(|g| g.stats)
        .unwrap();
    ackee_engine::vfs::set_worker_delay(Duration::ZERO);
    Walked {
        at,
        held_frames: stats.held_frames,
        waits,
        reads_ahead: stats.reads_ahead,
        frames,
        slowest,
    }
}

#[test]
fn a_walk_across_four_kilometres_replays_byte_identically_on_a_slow_disk() {
    let fast = replay("fast", Duration::ZERO, 0.0, Duration::ZERO);
    let delay = Duration::from_millis(120);
    let slow = replay("slow", delay, 0.0, Duration::ZERO);
    eprintln!(
        "fast: {} frames, {} held; slow: {} frames, {} held, slowest frame {:?}",
        fast.frames, fast.held_frames, slow.frames, slow.held_frames, slow.slowest
    );
    assert!(
        slow.held_frames > fast.held_frames && slow.frames > fast.frames,
        "the slow disk held the clock for more frames"
    );
    assert!(
        slow.slowest < delay,
        "no frame waited for a read: the slowest took {:?}",
        slow.slowest
    );
    assert_eq!(fast.at.len(), slow.at.len());
    for (tick, (a, b)) in fast.at.iter().zip(&slow.at).enumerate() {
        if a != b {
            let only = |x: &str, y: &str| -> Vec<String> {
                x.lines()
                    .filter(|l| !y.lines().any(|m| m == *l))
                    .map(str::to_owned)
                    .collect()
            };
            panic!(
                "tick {tick} differs with a slow disk: only fast {:?}, only slow {:?}",
                only(a, b),
                only(b, a)
            );
        }
    }

    let has = |tick: usize, name: &str| fast.at[tick].contains(&format!("Some(\"{name}\")"));
    // At the start: the corner's cells and none far away.
    assert!(has(1, "marker 0 0") && has(1, "rock 0 0"));
    assert!(!has(1, "marker 8 8") && !has(1, "marker 15 15"));
    // Half way, the middle; the corner is long gone.
    let middle = (0..fast.at.len()).find(|&t| has(t, "marker 8 8")).unwrap();
    assert!(!has(middle, "marker 0 0"));
    assert!(fast.at[middle].matches("Some(\"marker").count() < 20);
    // The detail layer is kept closer than the main one.
    assert!(
        fast.at[middle].matches("Some(\"rock").count()
            < fast.at[middle].matches("Some(\"marker").count()
    );
    // The night's lamps are held back: the layer is off.
    assert!(fast.at.iter().all(|s| !s.contains("lamp")));
}

/// ADR 0166: with `look_ahead`, the cells along the way are read before they are within reach, so
/// the clock is held for far fewer of them, and the world at every tick is the one it always was.
#[test]
fn a_flight_that_looks_ahead_waits_less_and_changes_nothing() {
    let delay = Duration::from_millis(20);
    // A game's frames take time, which is what a read ahead is done in.
    let pace = Duration::from_millis(8);
    let plain = replay("plain", delay, 0.0, pace);
    // 1.4 km a second: three quarters of one is four cells.
    let ahead = replay("ahead", delay, 0.75, pace);
    eprintln!(
        "held for {} of {} ticks, looking ahead for {}; {} read ahead",
        plain.waits,
        plain.at.len(),
        ahead.waits,
        ahead.reads_ahead
    );
    assert_eq!(plain.reads_ahead, 0);
    assert!(ahead.reads_ahead > 20);
    assert!(ahead.waits * 3 < plain.waits);
    assert!(
        plain.at == ahead.at,
        "what is loaded ahead is not in the world"
    );
}

/// ABI 1.51: the scripts' bridge answers each cell's state (none, idle, loading, loaded, in
/// the world) and readiness at points relative to a moved origin, and whether the clock is
/// held; without a grid, every place is ready.
#[test]
fn the_script_bridge_reads_the_grid_through_the_moved_origin() {
    use ackee_engine::far_field_api::EngineWorldPartition;
    use ackee_engine::scene::far_field::{CellCoord, CellKey};
    use ackee_engine::script_host::{GridCellState, WorldPartitionApi};
    use ackee_engine::world_grid::GridSource;
    let mut world = World::new();
    let bridge = EngineWorldPartition;
    assert!(bridge.grid_ready_at(&world, [0.0; 3]));
    assert_eq!(bridge.grid_cell(&world, "main", [0.0; 3]), None);
    assert!(!bridge.grid_holding(&world));
    let key = |x: i32, z: i32| CellKey {
        layer: "main".into(),
        cell: CellCoord { x, z },
    };
    let cells = [key(0, 0), key(1, 0), key(0, 1), key(1, 1)]
        .into_iter()
        .map(|k| (k, SceneFile::default()))
        .collect();
    let mut grid = WorldGrid::new(
        WorldPartitionDesc::default(),
        "level.cells".into(),
        GridSource::Memory(cells),
    );
    grid.cells.insert(
        key(0, 0),
        CellState::Added {
            handle: 1,
            namespace: 9,
        },
    );
    grid.cells.insert(key(1, 0), CellState::Loading);
    grid.cells.insert(key(1, 1), CellState::Loaded);
    grid.stats.held = true;
    world.insert_resource(grid);
    world.insert_resource(ackee_engine::scene::world_origin::WorldOrigin {
        offset: [256.0, 0.0, 0.0],
        epoch: 1,
        settings: None,
    });
    // 256 m short of the grid's absolute metres.
    let cell = |x: f32, z: f32| bridge.grid_cell(&world, "main", [x - 256.0, 0.0, z]);
    assert_eq!(cell(10.0, 10.0), Some(GridCellState::InWorld));
    assert_eq!(cell(300.0, 10.0), Some(GridCellState::Loading));
    assert_eq!(cell(10.0, 300.0), Some(GridCellState::Idle));
    assert_eq!(cell(300.0, 300.0), Some(GridCellState::Loaded));
    assert_eq!(cell(-300.0, 10.0), None, "no such cell");
    assert_eq!(bridge.grid_cell(&world, "far", [-246.0, 0.0, 10.0]), None);
    assert!(bridge.grid_ready_at(&world, [-246.0, 0.0, 10.0]));
    assert!(!bridge.grid_ready_at(&world, [44.0, 0.0, 10.0]));
    assert!(bridge.grid_holding(&world));
}
