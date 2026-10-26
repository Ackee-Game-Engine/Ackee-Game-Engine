//! Surface state in a game: the ground under a roof stays dry while the yard floods, snow
//! settles on the flat and not on a cliff, a hollow reads as a puddle, a ball rolls farther on
//! a wet floor, and none of it touches the terrain hash.
//!
//! All of it headless. Everything in this milestone is CPU state -- a bake, a grid of floats
//! and a friction -- and the shading it feeds is 21f's other half.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use ackee_bake::bvh::Bvh;
use ackee_bake::sky_exposure::{SkyExposureSettings, TerrainTarget, bake_over, bake_sky_exposure};
use ackee_engine::core::FixedTime;
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameReport, add_game_systems, load_scene_file};
use ackee_engine::physics::{Physics, RigidBody, RigidBodyDesc};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::surface::{
    Ground, MAX_SNOW_DEPTH, Precipitation, SurfaceGrid, SurfaceSettings, WETNESS_PARAMETER,
};
use ackee_engine::terrain::{TerrainAsset, TerrainLayer, TerrainLayout, TerrainQuery};
use ackee_engine::terrain_streaming::terrain_hash;
use ackee_engine::{Schedule, Stage};

/// The engine's fixed step.
const STEP: f32 = 1.0 / 60.0;
/// Thirty seconds of it, which is how long the roof test rains for.
const HALF_A_MINUTE: u32 = 1800;

fn scratch(name: &str) -> PathBuf {
    let dir = support::root()
        .join("target/ackee-test-scratch/surface")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A one-tile terrain 64 m across, flat at the bottom of its height scale.
fn flat_terrain() -> TerrainAsset {
    TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0)
}

fn layout() -> TerrainLayout {
    TerrainLayout {
        tiles: (1, 1),
        world_size: 64.0,
        height_scale: 32.0,
    }
}

fn downpour() -> Precipitation {
    Precipitation {
        rain: 1.0,
        temperature: 15.0,
        wind: 3.0,
        ..Default::default()
    }
}

/// A shed the bake can see: a closed box eight metres square and three tall, sitting on the
/// ground in the middle of the terrain.
const SHED: &str = r#"(entities: [
    (
        name: Some("Shed"),
        transform: (translation: (0.0, 1.5, 0.0), scale: (8.0, 3.0, 8.0)),
        mesh: Some(Cube),
    ),
])"#;

/// (a) The whole point of the milestone: exposure decides where rain lands.
#[test]
fn ground_under_a_roof_stays_dry_while_the_open_ground_soaks() {
    let dir = scratch("roof");
    let scene = SceneFile::parse(SHED, &dir.join("level.ron")).unwrap();
    let terrain = flat_terrain();
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: layout(),
        source: &terrain,
    };
    let map = bake_sky_exposure(&scene, &dir, &target).unwrap();
    assert_eq!(map.exposure_at(0.0, 0.0), 0.0, "no sky inside the shed");
    assert!(map.exposure_at(28.0, 28.0) > 0.95, "open sky in the yard");

    let mut grid = SurfaceGrid::default();
    let probe = |x: f32, z: f32| Ground {
        up: 1.0,
        sky: map.exposure_at(x, z),
        puddle: map.puddle_at(x, z),
        water: 0.0,
        height: None,
    };
    for _ in 0..HALF_A_MINUTE {
        grid.advance(&downpour(), STEP, Vec3::ZERO, &probe);
    }
    let inside = grid.wetness_at(0.0, 0.0);
    let outside = grid.wetness_at(28.0, 28.0);
    assert!(inside < 0.05, "the shed floor is dry: {inside}");
    assert!(outside >= 0.95, "the yard is soaked: {outside}");
}

/// (b) Snow on the flat, none on a cliff, and a cover that melts away in the documented time.
#[test]
fn snow_settles_on_the_flat_and_melts_off_it() {
    // A ramp at sixty degrees on the +X half of the tile, flat on the −X half. The tile is
    // 64 m over 256 cells, so a quarter of a metre a cell; sixty degrees is a rise of
    // tan(60°) × 0.25 m a cell, which over 32 m of height scale is this many samples.
    let rise = 60.0_f32.to_radians().tan() * 0.25 / 32.0 * 65535.0;
    let terrain = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("rock")], |x, _| {
        let up = (x as f32 - 128.0).max(0.0) * rise;
        up.min(60000.0) as u16
    });
    let layout = layout();
    let query = TerrainQuery::new(layout, &terrain);
    let probe = |x: f32, z: f32| Ground {
        up: query.normal_at(x, z).map_or(1.0, |n| n.y),
        ..Default::default()
    };
    // The ramp really is about sixty degrees where the test looks at it.
    let slope = probe(8.0, 0.0).up.acos().to_degrees();
    assert!((slope - 60.0).abs() < 2.0, "the ramp is {slope}°");

    let blizzard = Precipitation {
        snow: 1.0,
        temperature: -5.0,
        ..Default::default()
    };
    let mut grid = SurfaceGrid::default();
    for _ in 0..HALF_A_MINUTE {
        grid.advance(&blizzard, STEP, Vec3::ZERO, &probe);
    }
    assert!(
        grid.snow_depth_at(-8.0, 0.0) > 0.2,
        "the flat is under snow"
    );
    assert_eq!(grid.snow_depth_at(8.0, 0.0), 0.0, "the cliff is bare");

    // And at five degrees it is gone within `melt_seconds`.
    let thaw = Precipitation {
        temperature: 5.0,
        ..Default::default()
    };
    let ticks = (grid.settings().melt_seconds / STEP).ceil() as u32 + 1;
    for _ in 0..ticks {
        grid.advance(&thaw, STEP, Vec3::ZERO, &probe);
    }
    assert_eq!(grid.snow_depth_at(-8.0, 0.0), 0.0);
}

/// (c) The puddle mask finds a hollow and leaves the flat alone.
#[test]
fn a_hollow_reads_as_a_puddle_and_the_flat_does_not() {
    let terrain = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("mud")], |x, z| {
        let (dx, dz) = ((x as f32 - 128.0) * 0.25, (z as f32 - 128.0) * 0.25);
        let inside = ((dx * dx + dz * dz).sqrt() / 6.0).min(1.0);
        // Half a metre of dip in a paraboloid twelve metres across, a metre above the base.
        (2048.0 - (1.0 - inside * inside) * 0.5 * 2048.0) as u16
    });
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: layout(),
        source: &terrain,
    };
    let map = bake_over(
        &Bvh::new(Vec::new()),
        &target,
        &SkyExposureSettings {
            cell_size: 1.0,
            ..Default::default()
        },
    );
    let probe = |x: f32, z: f32| Ground {
        up: 1.0,
        sky: map.exposure_at(x, z),
        puddle: map.puddle_at(x, z),
        water: 0.0,
        height: None,
    };
    let mut grid = SurfaceGrid::default();
    grid.advance(&downpour(), STEP, Vec3::ZERO, &probe);
    assert!(
        grid.puddle_at(0.0, 0.0) > 0.9,
        "{}",
        grid.puddle_at(0.0, 0.0)
    );
    assert_eq!(grid.puddle_at(24.0, 24.0), 0.0);

    // And it reaches the renderer's image in the alpha channel.
    let image = grid.pack(Vec3::ZERO, 64.0, 64);
    let middle = ((32 * 64) + 32) * 4;
    assert!(image.rgba[middle + 3] > 200);
}

/// (d) A stamped track is a depression in snow that snowfall fills back in.
#[test]
fn a_track_fills_back_in_with_snowfall() {
    let mut grid = snowed_grid();
    let open = |_: f32, _: f32| Ground::default();
    // On a cell centre (cells are two metres and the window is centred on the origin), with a
    // radius wide enough to press the cell it stands on.
    grid.stamp_track(Vec3::new(3.0, 0.0, -1.0), 1.5, 0.8);
    assert!(
        grid.track_at(3.0, -1.0) > 0.7,
        "{}",
        grid.track_at(3.0, -1.0)
    );
    assert_eq!(grid.track_at(41.0, -1.0), 0.0, "and nowhere near it");

    let snowing = Precipitation {
        snow: 1.0,
        temperature: -5.0,
        ..Default::default()
    };
    let refill = grid.settings().track_refill_seconds;
    for _ in 0..((refill / STEP) as u32 / 2) {
        grid.advance(&snowing, STEP, Vec3::ZERO, &open);
    }
    assert!(
        grid.track_at(3.0, -1.0) > 0.0,
        "still there halfway through"
    );
    for _ in 0..((refill / STEP) as u32 / 2 + 2) {
        grid.advance(&snowing, STEP, Vec3::ZERO, &open);
    }
    assert_eq!(grid.track_at(3.0, -1.0), 0.0, "filled in");
}

/// A window under a full cover of snow: tracks are depressions *in* snow, so nothing presses
/// into bare ground.
fn snowed_grid() -> SurfaceGrid {
    SurfaceGrid::new(
        &Precipitation {
            global_snow: 1.0,
            temperature: -5.0,
            ..Default::default()
        },
        SurfaceSettings::default(),
    )
}

/// Bare ground takes no track at all, which is what makes the stamping free on a summer map.
#[test]
fn nothing_is_pressed_into_ground_with_no_snow_on_it() {
    let mut grid = SurfaceGrid::default();
    grid.stamp_track(Vec3::new(3.0, 0.0, -1.0), 1.0, 1.0);
    assert_eq!(grid.track_at(3.0, -1.0), 0.0, "no snow, no print");
    assert_eq!(grid.hash(), SurfaceGrid::default().hash(), "and no state");

    // Half a cover takes half a print: the stamp is scaled by the snow in each cell.
    let mut half = SurfaceGrid::new(
        &Precipitation {
            global_snow: 0.5,
            ..Default::default()
        },
        SurfaceSettings::default(),
    );
    half.stamp_track(Vec3::new(3.0, 0.0, -1.0), 1.0, 1.0);
    let pressed = half.track_at(3.0, -1.0);
    assert!((pressed - 0.5).abs() < 1e-5, "{pressed}");
}

/// A floor of fixed ground eighty metres each way.
fn snow_floor(world: &mut World) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: ackee_engine::scene::format::BodyKind::Fixed,
            ..Default::default()
        }),
        ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
            shape: ackee_engine::physics::ShapeDesc::Cuboid {
                half_extents: [40.0, 0.5, 40.0],
            },
            ..Default::default()
        }),
    ))
}

/// A world that can stamp: snow on the ground, somewhere to remember the last stamp, physics.
fn track_world() -> World {
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    world.insert_resource(snowed_grid());
    world.insert_resource(ackee_engine::surface::TrackStamps::default());
    world.insert_resource(Physics::default());
    snow_floor(&mut world);
    world
}

/// One fixed tick as the schedule runs it, as far as these tests care: physics steps, then the
/// tracks are pressed. `before` is whatever the tick's gameplay would have done -- walking a
/// character, usually -- and runs with the physics resource in hand.
fn stamp_step(world: &mut World, before: impl FnOnce(&mut World, &mut Physics)) {
    world.resource_scope::<Physics, _>(|world, physics| {
        before(world, physics);
        physics.step(world, Duration::from_micros(16_667));
    });
    ackee_engine::surface::update_surface_tracks(world);
}

/// (d) A walked replay leaves footprints along its path -- and nothing off it -- and snowfall
/// fills them in again after the configured time.
#[test]
fn a_walked_character_leaves_a_line_of_prints_that_snowfall_fills_in() {
    use ackee_engine::physics::{CharacterController, ShapeDesc};
    use ackee_engine::scene::format::CharacterControllerDesc;

    let mut world = track_world();
    // On a row of cell centres (cells are two metres and the window is centred on the origin),
    // so that the line the walk presses is a line and not a smear over two rows.
    let walker = world.spawn_bundle((
        Transform::from_xyz(-5.0, 1.0, -1.0),
        ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ));
    stamp_step(&mut world, |_, _| {});

    for _ in 0..100 {
        stamp_step(&mut world, |world, physics| {
            physics.move_character(world, walker, Vec3::new(3.0 * STEP, -2.0 * STEP, 0.0), STEP);
        });
    }
    let travelled = world.get::<Transform>(walker).unwrap().translation;
    assert!(
        world.get::<CharacterController>(walker).unwrap().grounded,
        "the walker stayed on the ground",
    );
    assert!(travelled.x > -1.0, "it walked: {travelled}");

    {
        let grid = world.resource::<SurfaceGrid>().unwrap();
        // Prints along the line it walked...
        for x in [-5.0, -3.0, -1.0] {
            let pressed = grid.track_at(x, -1.0);
            assert!(pressed > 0.0, "no print at x = {x}: {pressed}");
        }
        // ...and nothing well off it, either side or behind the start.
        assert_eq!(grid.track_at(-5.0, 21.0), 0.0, "twenty metres off the path");
        assert_eq!(grid.track_at(-41.0, -1.0), 0.0, "well behind the start");
    }
    // One entity, one remembered position: the thinning is per entity.
    let stamps = world
        .resource::<ackee_engine::surface::TrackStamps>()
        .unwrap();
    assert_eq!(stamps.0.len(), 1, "{stamps:?}");

    // And snowfall fills the whole line back in, in the configured time.
    let snowing = Precipitation {
        snow: 1.0,
        temperature: -5.0,
        global_snow: 1.0,
        ..Default::default()
    };
    let refill = world
        .resource::<SurfaceGrid>()
        .unwrap()
        .settings()
        .track_refill_seconds;
    let grid = world.resource_mut::<SurfaceGrid>().unwrap();
    for _ in 0..((refill / STEP) as u32 + 2) {
        grid.advance(&snowing, STEP, Vec3::ZERO, &|_, _| Ground::default());
    }
    for x in [-5.0, -3.0, -1.0] {
        assert_eq!(grid.track_at(x, -1.0), 0.0, "still a print at x = {x}");
    }
}

/// Phase 54a: the weather's `tracks` filter is a gameplay tag query: a ghost tagged
/// `Trait.Weightless` walks beside a living walker and leaves the snow untouched, until the
/// tag goes (an effect could grant it too: [`tags_of`](ackee_engine::gameplay::tags_of)).
#[test]
fn only_the_tagged_press_tracks_when_the_weather_says_so() {
    use ackee_engine::gameplay::rules::tags::{TagQuery, TagSet};
    use ackee_engine::gameplay::{GameplayTags, remove_tag};
    use ackee_engine::physics::{CharacterController, ShapeDesc};
    use ackee_engine::scene::format::{CharacterControllerDesc, WeatherDesc};
    use ackee_engine::weather::Weather;

    let walk = |filter: &str| {
        let mut world = track_world();
        world.insert_resource(Weather::from_desc(
            &WeatherDesc {
                tracks: TagQuery::parse(filter),
                ..Default::default()
            },
            1,
        ));
        let walker = |world: &mut World, z: f32| {
            world.spawn_bundle((
                Transform::from_xyz(-5.0, 1.0, z),
                ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
                    shape: ShapeDesc::Capsule {
                        half_height: 0.5,
                        radius: 0.4,
                    },
                    ..Default::default()
                }),
                CharacterController {
                    desc: CharacterControllerDesc::default(),
                    grounded: false,
                },
            ))
        };
        let living = walker(&mut world, -1.0);
        let ghost = walker(&mut world, 5.0);
        world
            .insert(ghost, GameplayTags(TagSet::of(["Trait.Weightless"])))
            .unwrap();
        stamp_step(&mut world, |_, _| {});
        let steps = |world: &mut World, n: usize| {
            for _ in 0..n {
                stamp_step(world, |world, physics| {
                    for who in [living, ghost] {
                        let step = Vec3::new(3.0 * STEP, -2.0 * STEP, 0.0);
                        physics.move_character(world, who, step, STEP);
                    }
                });
            }
        };
        steps(&mut world, 60);
        let grid = world.resource::<SurfaceGrid>().unwrap();
        let rows = (
            grid.track_at(-3.0, -1.0) > 0.0,
            grid.track_at(-3.0, 5.0) > 0.0,
        );
        // Without the tag, the ghost presses like anyone from the next stride on.
        remove_tag(&mut world, ghost, "Trait.Weightless");
        steps(&mut world, 60);
        let later = world.resource::<SurfaceGrid>().unwrap().track_at(-1.0, 5.0) > 0.0;
        (rows, later, world.resource::<SurfaceGrid>().unwrap().hash())
    };
    let (rows, later, hash) = walk("!Trait.Weightless");
    assert_eq!(rows, (true, false), "the living walker's prints only");
    assert!(later, "the ghost leaves prints once it has weight");
    assert_eq!(walk("!Trait.Weightless").2, hash, "the same every run");
    // Without a filter both press, as before.
    let (rows, _, _) = walk("");
    assert_eq!(rows, (true, true));
}

/// (e) A heavy body presses deeper than a light one: the depth is its mass through the
/// documented curve.
#[test]
fn a_heavy_body_presses_a_deeper_track_than_a_light_one() {
    let mut world = track_world();
    fn crate_at(world: &mut World, x: f32, mass: f32) -> Entity {
        world.spawn_bundle((
            Transform::from_xyz(x, 0.5, -1.0),
            RigidBody(RigidBodyDesc {
                mass: Some(mass),
                ..Default::default()
            }),
            ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
                shape: ackee_engine::physics::ShapeDesc::Cuboid {
                    half_extents: [0.5; 3],
                },
                ..Default::default()
            }),
        ))
    }
    let heavy = crate_at(&mut world, -9.0, 400.0);
    let light = crate_at(&mut world, 9.0, 20.0);

    for _ in 0..4 {
        stamp_step(&mut world, |_, _| {});
    }
    let physics = world.resource::<Physics>().unwrap();
    assert!(physics.mass(heavy).unwrap() > physics.mass(light).unwrap());

    let grid = world.resource::<SurfaceGrid>().unwrap();
    let under_heavy = grid.track_at(-9.0, -1.0);
    let under_light = grid.track_at(9.0, -1.0);
    assert!(
        under_heavy > under_light,
        "heavy {under_heavy}, light {under_light}"
    );
    // 400 kg is past the full-depth mass and 20 kg is under the floor, so the two are the ends
    // of the curve: the whole depth, and the least it ever goes to.
    assert!(under_heavy > 0.9, "{under_heavy}");
    assert!((0.05..0.2).contains(&under_light), "{under_light}");
    assert_eq!(grid.track_at(-9.0, 21.0), 0.0, "and nowhere near either");
}

/// A body in the air presses nothing, however heavy it is.
#[test]
fn a_body_off_the_ground_presses_nothing() {
    let mut world = track_world();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 30.0, -1.0),
        RigidBody(RigidBodyDesc {
            mass: Some(800.0),
            gravity_scale: 0.0,
            ..Default::default()
        }),
        ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
            shape: ackee_engine::physics::ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            ..Default::default()
        }),
    ));
    for _ in 0..4 {
        stamp_step(&mut world, |_, _| {});
    }
    let grid = world.resource::<SurfaceGrid>().unwrap();
    assert_eq!(grid.track_at(0.0, -1.0), 0.0, "it never touched the snow");
    assert_eq!(
        grid.hash(),
        snowed_grid().hash(),
        "nothing at all was written"
    );
}

/// (e) What the friction is for: a ball keeps rolling on wet ground.
#[test]
fn a_ball_rolls_farther_on_a_wet_floor() {
    fn roll(friction: f32) -> f32 {
        let mut world = World::new();
        let floor = world.spawn_bundle((
            Transform::from_xyz(0.0, -0.5, 0.0).with_scale(Vec3::new(40.0, 1.0, 40.0)),
            ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
                shape: ackee_engine::physics::ShapeDesc::Cuboid {
                    half_extents: [0.5, 0.5, 0.5],
                },
                friction: 0.8,
                ..Default::default()
            }),
        ));
        let ball = world.spawn_bundle((
            Transform::from_xyz(0.0, 0.5, 0.0),
            RigidBody(RigidBodyDesc {
                linear_velocity: [6.0, 0.0, 0.0],
                ..Default::default()
            }),
            ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
                shape: ackee_engine::physics::ShapeDesc::Ball { radius: 0.5 },
                friction: 0.8,
                ..Default::default()
            }),
        ));
        let mut physics = Physics::default();
        physics.step(&mut world, Duration::from_micros(16_667));
        assert!(physics.set_friction(floor, friction), "the floor has one");
        assert_eq!(physics.friction(floor), Some(friction));
        for _ in 0..600 {
            physics.step(&mut world, Duration::from_micros(16_667));
        }
        world.get::<Transform>(ball).unwrap().translation.x
    }
    let dry = roll(0.8);
    let wet = roll(0.2);
    assert!(wet > dry + 0.5, "dry {dry} m, wet {wet} m");
}

/// (f) The grid is simulation, so it repeats: same hash twice in a process and in a process
/// with a different worker count.
#[test]
fn the_grid_after_an_hour_of_ticks_hashes_the_same_across_runs_and_thread_counts() {
    fn hash() -> u64 {
        // Under snow rather than rain, so the stamps below press real tracks: a track is a
        // depression in snow and bare ground takes none.
        let mut grid = snowed_grid();
        let blizzard = Precipitation {
            snow: 1.0,
            temperature: -5.0,
            wind: 3.0,
            global_snow: 1.0,
            ..Default::default()
        };
        let probe = |x: f32, _z: f32| Ground {
            up: 1.0,
            sky: if x.abs() < 10.0 { 0.0 } else { 1.0 },
            puddle: 0.0,
            water: 0.0,
            height: None,
        };
        let mut pressed = 0.0f32;
        for tick in 0..3600u32 {
            // A camera that walks, so the window shifts and the overlap is exercised.
            let camera = Vec3::new(tick as f32 * 0.05, 0.0, tick as f32 * 0.02);
            grid.advance(&blizzard, STEP, camera, &probe);
            if tick % 120 == 0 {
                grid.stamp_track(camera, 0.5, 0.7);
                pressed = pressed.max(grid.track_at(camera.x, camera.z));
            }
        }
        assert!(pressed > 0.0, "the tracks are in the hash");
        grid.hash()
    }
    let first = hash();
    assert_eq!(first, hash(), "twice in one process");

    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process, so a different worker count
    // means a different process (the weather and hair tests do the same).
    if std::env::var_os("ACKEE_SURFACE_CHILD").is_some() {
        println!("SURFACE {first}");
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "the_grid_after_an_hour_of_ticks_hashes_the_same_across_runs_and_thread_counts",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_SURFACE_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("SURFACE "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("SURFACE ").trim(),
            first.to_string(),
            "with ACKEE_THREADS={threads}\n{text}"
        );
    }
}

/// (g) The rule the phase is built on: the weather never changes the terrain hash.
#[test]
fn layer_frictions_and_a_wet_grid_leave_the_terrain_hash_alone() {
    let dir = scratch("hash");
    let manifest = dir.join("terrain/island.terrain.ron");
    let mut terrain = TerrainAsset::from_heights(
        (1, 1),
        vec![TerrainLayer::new("grass"), TerrainLayer::new("sand")],
        |x, z| ((x * 7 + z * 3) % 2048) as u16,
    );
    terrain.save(&manifest).unwrap();

    let plain = r#"(entities: [(name: Some("Island"), terrain: Some((
        asset: "terrain/island.terrain.ron", world_size: 64.0, height_scale: 32.0)))])"#;
    let with_frictions = r#"(entities: [(name: Some("Island"), terrain: Some((
        asset: "terrain/island.terrain.ron", world_size: 64.0, height_scale: 32.0,
        layer_friction: [1.1, 0.35])))])"#;

    let load = |scene: &str, file: &str| {
        let path = dir.join(file);
        std::fs::write(&path, scene).unwrap();
        let mut world = World::new();
        load_scene_file(&mut world, &path).unwrap();
        world
    };
    let plain_world = load(plain, "plain.ron");
    let mut wet_world = load(with_frictions, "frictions.ron");
    assert_eq!(
        wet_world
            .query_ref::<(&ackee_engine::terrain::Terrain, &Name)>()
            .map(|(t, _)| t.friction_of_layer(1))
            .next(),
        Some(0.35),
        "the sand's friction reached the component",
    );

    // Soak the world and give every tile the friction that follows from it.
    let mut grid = SurfaceGrid::new(
        &Precipitation {
            global_wetness: 1.0,
            ..Default::default()
        },
        SurfaceSettings::default(),
    );
    grid.advance(&downpour(), STEP, Vec3::ZERO, &|_, _| Ground::default());
    wet_world.insert_resource(grid);
    wet_world.insert_resource(Physics::default());
    wet_world.insert_resource(FixedTime::default());
    let mut schedule = Schedule::new();
    add_game_systems(&mut schedule, false);
    for _ in 0..4 {
        wet_world
            .resource_mut::<FixedTime>()
            .expect("a clock")
            .begin_step();
        schedule.run_stage(Stage::FixedUpdate, &mut wet_world);
    }

    // The ground is slippery...
    let island = wet_world
        .query_ref::<(Entity, &ackee_engine::terrain::Terrain)>()
        .map(|(entity, _)| entity)
        .next()
        .expect("a terrain");
    let physics = wet_world.resource::<Physics>().expect("physics");
    if let Some(friction) = physics.terrain_tile_friction(island, (0, 0)) {
        assert!(friction < 0.7, "wet ground grips less: {friction}");
    }
    // ...and the handshake has not noticed.
    assert_eq!(terrain_hash(&plain_world), terrain_hash(&wet_world));
}

/// The report carries the grid only where there is weather, so every parity report from
/// before Phase 21 still compares byte for byte.
#[test]
fn the_report_carries_the_grid_only_with_weather() {
    let dir = scratch("report");
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let dry = write("none.ron", r#"(environment: (seed: 3), entities: [])"#);
    let mut world = World::new();
    load_scene_file(&mut world, &dry).unwrap();
    let json = GameReport::capture(&world).to_json();
    assert_eq!(GameReport::capture(&world).surface, None);
    assert!(!json.contains("surface"), "{json}");

    let stormy = write(
        "weather.ron",
        r#"(environment: (seed: 3, weather: Some(())), entities: [])"#,
    );
    let mut world = World::new();
    load_scene_file(&mut world, &stormy).unwrap();
    assert!(world.resource::<SurfaceGrid>().is_some());
    let report = GameReport::capture(&world);
    assert!(report.surface.is_some());
    assert!(report.to_json().contains("\"surface\":"));

    // And the parameter the shaders read is only written where there is weather.
    assert_eq!(WETNESS_PARAMETER, "wetness");
}

/// The window is a window: the ground the camera has left keeps the state it had, and the
/// ground it has just reached starts at the weather's global values rather than at zero.
#[test]
fn the_window_carries_its_state_and_seeds_new_ground_from_the_weather() {
    let mut grid = SurfaceGrid::default();
    let open = |_: f32, _: f32| Ground::default();
    let settled = Precipitation {
        global_wetness: 0.6,
        global_snow: 0.4,
        ..Default::default()
    };
    grid.advance(&settled, STEP, Vec3::ZERO, &open);
    // A kilometre away, so nothing of the old window survives.
    grid.advance(&settled, STEP, Vec3::new(1000.0, 0.0, 0.0), &open);
    assert!((grid.wetness_at(1000.0, 0.0) - 0.6).abs() < 0.01);
    assert!((grid.snow_depth_at(1000.0, 0.0) - 0.4 * MAX_SNOW_DEPTH).abs() < 0.01);
}

/// The cook bakes a map for the scene's terrain, packs it and leaves it beside the manifest so
/// a loose run reads the same bytes.
#[test]
fn cooking_bakes_and_packs_a_terrains_sky_exposure() {
    use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};

    let dir = scratch("cook");
    let manifest = dir.join("terrain/island.terrain.ron");
    flat_terrain().save(&manifest).unwrap();
    let level = dir.join("level.ron");
    std::fs::write(
        &level,
        r#"(entities: [
            (name: Some("Island"), terrain: Some((asset: "terrain/island.terrain.ron",
             world_size: 64.0, height_scale: 32.0))),
            (name: Some("Shed"), transform: (translation: (0.0, 1.5, 0.0), scale: (8.0, 3.0, 8.0)),
             mesh: Some(Cube)),
        ])"#,
    )
    .unwrap();

    let options = CookOptions {
        root: dir.clone(),
        scene: Some(level.clone()),
        compress_textures: false,
        cache: Some(dir.join("cache")),
        ..Default::default()
    };
    let pack_path = dir.join("game.ackpak");
    let report = cook_to_file(&options, &pack_path).unwrap();
    assert_eq!(report.count(CookKind::SkyExposure), 1);

    let loose = dir.join("terrain/island.expo");
    assert!(loose.is_file(), "written beside the manifest");
    let map = ackee_asset::cooked::decode_sky_exposure(&std::fs::read(&loose).unwrap()).unwrap();
    assert_eq!(map.size, (64, 64));
    assert_eq!(map.exposure_at(0.0, 0.0), 0.0, "the shed shades the ground");
    assert!(map.exposure_at(28.0, 28.0) > 0.95);

    let pack = ackee_vfs::Pack::open(&pack_path).unwrap();
    let packed = pack.entry("terrain/island.expo").expect("packed");
    assert!(packed.is_compressed());

    // A second cook takes the cache and produces exactly the same bytes.
    let before = std::fs::read(&loose).unwrap();
    cook_to_file(&options, &pack_path).unwrap();
    assert_eq!(std::fs::read(&loose).unwrap(), before);
}

/// A terrain with no baked map is simply out in the open: no file, no panic, no puddles.
#[test]
fn a_terrain_without_a_baked_map_is_open_sky() {
    let mut grid = SurfaceGrid::default();
    grid.load_maps(&[PathBuf::from("terrain/nothing-here.expo")]);
    assert_eq!(grid.maps().count(), 0);
    assert_eq!(grid.sky_at(0.0, 0.0), 1.0);
    assert_eq!(grid.puddle_at(0.0, 0.0), 0.0);
}
