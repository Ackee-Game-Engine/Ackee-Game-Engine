//! Phase 45d: environment queries, in a real headless run.
//!
//! A scout stands in a yard with a threat to the north and a wall between them on one side.
//! Queries find cover (points the threat cannot see), flanks (points to the threat's side) and
//! reachable points on the navigation mesh, and rank equal scores in the order they were
//! generated. A grid query answers the same through the Rust and C++ probes as the engine
//! does, ties included. No GPU; C++ is skipped when CMake is unavailable, unless
//! `ACKEE_REQUIRE_CPP=1`.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::blackboard::{BlackboardValue, blackboard_set};
use ackee_engine::env_query::{QueryDesc, QueryItem, query, run_query};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

/// A grid round the scout: points the wall hides from the threat, farthest from it first. The
/// threat is on the grid's middle row, so points either side of that row tie.
const GRID: &str = r#"(
    generator: grid(around: agent, half_extent: 4.5, spacing: 1.5),
    tests: [
        (test: line_of_sight(from: key("threat")), filter: Some((0.0, 0.0)), weight: 0.0),
        (test: distance(to: key("threat")), weight: 1.0),
    ],
)"#;

fn assets(name: &str) -> PathBuf {
    assets_with(name, "")
}

/// [`assets`], the scout carrying `components` (a scene's component list, without brackets).
fn assets_with(name: &str, components: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/env_queries")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
            environment: (
                navigation: Some((
                    agents: [(name: "scout", radius: 0.4, height: 1.8, step_height: 0.4)],
                    bounds: Some((min: (-15.0, -1.0, -15.0), max: (15.0, 5.0, 15.0))),
                    tile_size: 32,
                )),
            ),
            entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (15.0, 0.5, 15.0))))),
                // East of the scout, between it and the threat's line of fire.
                (name: Some("Wall"), transform: (translation: (4.0, 1.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (0.25, 1.5, 3.0))))),
                (name: Some("Threat"), transform: (translation: (10.0, 1.0, 0.0)),
                 collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4)))),
                (name: Some("Scout"), transform: (translation: (0.0, 1.0, 0.0)),
                 blackboard: Some((keys: [(name: "threat", type: Entity)])),
                 components: [COMPONENTS]),
            ],
        )"#
        .replace("COMPONENTS", components),
    )
    .unwrap();
    std::fs::write(dir.join("ai/grid.query.ron"), GRID).unwrap();
    std::fs::write(
        dir.join("ai/plain_grid.query.ron"),
        "(generator: grid(around: agent, half_extent: 2.0, spacing: 1.0))",
    )
    .unwrap();
    std::fs::write(
        dir.join("ai/cover.query.ron"),
        r#"(
            generator: ring(around: agent, radius: 6.0, count: 16),
            tests: [
                (test: line_of_sight(from: key("threat")), filter: Some((0.0, 0.0)), weight: 0.0),
                (test: distance(to: agent), weight: -1.0),
            ],
        )"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("ai/ring.query.ron"),
        r#"(
            generator: ring(around: agent, radius: 3.0, count: 8),
            tests: [(test: distance(to: key("threat")), weight: 1.0)],
        )"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("ai/reachable.query.ron"),
        r#"(
            generator: navmesh(around: agent, radius: 8.0, count: 12),
            nav_agent: "scout",
            tests: [
                (test: path_length(from: agent), filter: Some((0.0, 12.0)), weight: 1.0),
                (test: dot(from: key("threat")), weight: 0.5),
            ],
        )"#,
    )
    .unwrap();
    dir
}

fn run(dir: &Path) -> Simulation {
    run_with(dir, &[])
}

/// [`run`] with gameplay modules loaded, in order.
fn run_with(dir: &Path, modules: &[&Path]) -> Simulation {
    let mut app = App::new();
    for module in modules {
        app.load_module(module).unwrap();
    }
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
    sim.step().unwrap();
    let world = sim.world_mut();
    let (scout, threat) = (named(world, "Scout"), named(world, "Threat"));
    assert!(blackboard_set(
        world,
        scout,
        "threat",
        BlackboardValue::Entity(threat.to_bits())
    ));
    sim.step().unwrap();
    sim
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn cover_is_where_the_threat_cannot_see() {
    let sim = run(&assets("cover"));
    let world = sim.world();
    let scout = named(world, "Scout");
    let cover = query(world, scout, "ai/cover.query.ron").expect("the query loads");
    // The wall, between the scout and the threat to its east, hides the seven points of the
    // ring that look at the threat through it: the west side, from 112.5 degrees round to
    // 247.5.
    assert_eq!(cover.len(), 7, "{cover:?}");
    let angles: Vec<f32> = cover
        .iter()
        .map(|item| {
            item.position
                .z
                .atan2(item.position.x)
                .to_degrees()
                .rem_euclid(360.0)
        })
        .collect();
    for item in &cover {
        assert!(item.position.x < 0.0, "{item:?}");
        assert_eq!(item.score, 0.0, "a filter-only test scores nothing");
    }
    // Every score is the same, so the ranking is the order the ring made them in.
    for pair in angles.windows(2) {
        assert!(pair[0] < pair[1], "generation order: {angles:?}");
    }
    assert!(query(world, scout, "ai/missing.query.ron").is_err());
}

#[test]
fn equal_scores_keep_the_order_they_were_generated_in() {
    let sim = run(&assets("ties"));
    let world = sim.world();
    let scout = named(world, "Scout");
    let ring = query(world, scout, "ai/ring.query.ron").unwrap();
    assert_eq!(ring.len(), 8);
    // Farthest from the threat (east) first: due west, then the two pairs either side of it,
    // each pair in ring order, then the east side last.
    assert!(ring[0].position.x < -2.9, "{:?}", ring[0]);
    for pair in [(1, 2), (3, 4), (5, 6)] {
        let (a, b) = (ring[pair.0], ring[pair.1]);
        assert!(
            (a.score - b.score).abs() < 1e-5,
            "a symmetric pair scores the same: {a:?} {b:?}"
        );
    }
    assert!(ring[7].position.x > 2.9);
    // Run again from the description: the same answer, bit for bit.
    let text = std::fs::read_to_string(assets_dir("ties").join("ai/ring.query.ron")).unwrap();
    let desc: QueryDesc = ron::from_str(&text).unwrap();
    let again: Vec<QueryItem> = run_query(world, scout, &desc);
    assert_eq!(ring, again);
}

fn assets_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/env_queries")
        .join(name)
}

#[test]
fn navmesh_points_are_reachable_and_the_same_every_run() {
    let first = {
        let sim = run(&assets("navmesh_a"));
        let scout = named(sim.world(), "Scout");
        query(sim.world(), scout, "ai/reachable.query.ron").unwrap()
    };
    let second = {
        let sim = run(&assets("navmesh_b"));
        let scout = named(sim.world(), "Scout");
        query(sim.world(), scout, "ai/reachable.query.ron").unwrap()
    };
    assert!(!first.is_empty());
    assert_eq!(first, second);
    for item in &first {
        assert!(item.position.distance(Vec3::new(0.0, 0.0, 0.0)) <= 9.0);
    }
    for pair in first.windows(2) {
        assert!(pair[0].score >= pair[1].score, "best first");
    }
}

/// Phase 45d: a grid is made row by row from -X -Z, `spacing` apart out to `half_extent` each
/// side of its centre; with nothing to score, every point ties and keeps that order.
#[test]
fn a_grid_is_made_row_by_row_from_the_corner() {
    let sim = run(&assets("grid"));
    let world = sim.world();
    let scout = named(world, "Scout");
    let plain = query(world, scout, "ai/plain_grid.query.ron").unwrap();
    let expected: Vec<Vec3> = (-2..=2)
        .flat_map(|z| (-2..=2).map(move |x| Vec3::new(x as f32, 1.0, z as f32)))
        .collect();
    let found: Vec<Vec3> = plain.iter().map(|item| item.position).collect();
    assert_eq!(found, expected);
    assert!(plain.iter().all(|item| item.score == 0.0));
    // Spacing wider than the extent is the centre alone; no spacing makes no points.
    let one = QueryDesc {
        generator: ackee_engine::env_query::Generator::Grid {
            around: ackee_engine::env_query::QueryContext::Agent,
            half_extent: 0.5,
            spacing: 1.0,
        },
        nav_agent: String::new(),
        tests: Vec::new(),
    };
    let points: Vec<Vec3> = run_query(world, scout, &one)
        .iter()
        .map(|item| item.position)
        .collect();
    assert_eq!(points, [Vec3::new(0.0, 1.0, 0.0)]);
    let none = QueryDesc {
        generator: ackee_engine::env_query::Generator::Grid {
            around: ackee_engine::env_query::QueryContext::Agent,
            half_extent: 2.0,
            spacing: 0.0,
        },
        ..one
    };
    assert!(run_query(world, scout, &none).is_empty());
}

/// Where the 7 by 7 grid of 1.5 m round the scout made a point: its place in generation order.
fn grid_index(position: Vec3) -> i32 {
    let (x, z) = (
        (position.x / 1.5).round() as i32,
        (position.z / 1.5).round() as i32,
    );
    (z + 3) * 7 + (x + 3)
}

/// Phase 45d: the grid filtered by the wall and scored by distance from the threat. Points the
/// threat can see past the wall are gone, the rest rank farthest first, and points with equal
/// scores (mirror images across the threat's row) keep the order the grid made them in.
#[test]
fn grid_ties_rank_in_generation_order() {
    let sim = run(&assets("grid_ties"));
    let world = sim.world();
    let scout = named(world, "Scout");
    let items = query(world, scout, "ai/grid.query.ron").unwrap();
    assert!(items.len() > 20 && items.len() < 49, "{}", items.len());
    // The column past the wall, which the threat sees, is filtered out.
    assert!(items.iter().all(|item| item.position.x < 4.0), "{items:?}");
    let mut ties = 0;
    for pair in items.windows(2) {
        assert!(pair[0].score >= pair[1].score, "best first: {pair:?}");
        if pair[0].score == pair[1].score {
            ties += 1;
            assert!(
                grid_index(pair[0].position) < grid_index(pair[1].position),
                "a tie keeps generation order: {pair:?}"
            );
        }
    }
    assert!(ties >= 10, "{ties} ties");
}

/// FNV-1a over each item's position and score by their bits, in order: the probes' own
/// `query_hash`.
fn query_hash(items: &[QueryItem]) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for item in items {
        let p = item.position;
        for value in [p.x, p.y, p.z, item.score] {
            for byte in value.to_bits().to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    hash as i64
}

/// Phase 45d: the same real queries, asked through the Rust probe and the C++ probe for the
/// same scout, answer the same points with the same scores in the same order as the engine,
/// ties ranked alike.
#[test]
fn a_query_answers_the_same_in_rust_and_cpp() {
    let Some(cpp) = support::cpp_module_from(
        &support::root().join("crates/ackee_script_host/test_modules/probe_cpp"),
        "cpp",
        "probe_cpp20",
    ) else {
        return;
    };
    let rust = support::rust_module("probe_rust");
    let dir = assets_with(
        "parity",
        r#"(type: "probe_cpp20.CppAgent"), (type: "probe_rust.Agent")"#,
    );
    let mut sim = run_with(&dir, &[&cpp, &rust]);
    let scout = named(sim.world(), "Scout");
    let languages = ["probe_cpp20.CppAgent", "probe_rust.Agent"];
    sim.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            for type_name in languages {
                host.call_function(world, scout, type_name, "survey", &[])
                    .unwrap_or_else(|error| panic!("{type_name}.survey: {error}"));
            }
        });
    let world = sim.world();
    let host = world.resource::<ScriptHost>().unwrap();
    for (path, count, hash) in [
        ("ai/grid.query.ron", "grid_count", "grid_hash"),
        ("ai/cover.query.ron", "cover_count", "cover_hash"),
    ] {
        let engine = query(world, scout, path).unwrap();
        assert!(!engine.is_empty(), "{path}");
        for type_name in languages {
            assert_eq!(
                host.get_property(world, scout, type_name, count),
                Some(PropertyValue::I32(engine.len() as i32)),
                "{type_name}: {path}"
            );
            assert_eq!(
                host.get_property(world, scout, type_name, hash),
                Some(PropertyValue::I64(query_hash(&engine))),
                "{type_name}: {path}, every point, score and place"
            );
        }
    }
}

/// A query of a generator alone, with nothing to score: its points in generation order.
fn points_of(
    world: &World,
    scout: Entity,
    generator: ackee_engine::env_query::Generator,
) -> Vec<Vec3> {
    let desc = QueryDesc {
        generator,
        nav_agent: String::new(),
        tests: Vec::new(),
    };
    run_query(world, scout, &desc)
        .iter()
        .map(|item| item.position)
        .collect()
}

/// Phase 87f: the donut, cone, line and path generators, each in its order and the same every
/// run.
#[test]
fn donut_cone_line_and_path_generators_make_their_points_in_order() {
    use ackee_engine::env_query::{Generator, QueryContext};
    let make = |name: &str| {
        let sim = run(&assets(name));
        let scout = named(sim.world(), "Scout");
        let threat = named(sim.world(), "Threat");
        let mut sim = sim;
        blackboard_set(
            sim.world_mut(),
            scout,
            "threat",
            BlackboardValue::Entity(threat.to_bits()),
        );
        let world = sim.world();
        let donut = points_of(
            world,
            scout,
            Generator::Donut {
                around: QueryContext::Agent,
                inner: 2.0,
                outer: 4.0,
                rings: 3,
                count: 8,
            },
        );
        let cone = points_of(
            world,
            scout,
            Generator::Cone {
                around: QueryContext::Agent,
                angle: 90.0,
                range: 6.0,
                rows: 3,
                count: 5,
            },
        );
        let line = points_of(
            world,
            scout,
            Generator::Line {
                from: QueryContext::Agent,
                to: QueryContext::Key("threat".into()),
                spacing: 2.5,
            },
        );
        let path = points_of(
            world,
            scout,
            Generator::Path {
                from: QueryContext::Agent,
                to: QueryContext::Key("threat".into()),
                spacing: 1.0,
            },
        );
        (donut, cone, line, path)
    };
    let (donut, cone, line, path) = make("generators_a");
    let centre = Vec3::new(0.0, 1.0, 0.0);
    assert_eq!(donut.len(), 24);
    for (i, p) in donut.iter().enumerate() {
        let ring = 2.0 + (i / 8) as f32;
        assert!(((*p - centre).length() - ring).abs() < 1e-4, "{i}: {p}");
    }
    assert_eq!(cone.len(), 15);
    // Every point in front (the scout faces -Z), within 45 degrees of it, rows outwards.
    for (i, p) in cone.iter().enumerate() {
        let d = *p - centre;
        let row = 2.0 * (i / 5 + 1) as f32;
        assert!((d.length() - row).abs() < 1e-4, "{i}: {p}");
        assert!(Vec3::NEG_Z.dot(d / d.length()) >= std::f32::consts::FRAC_1_SQRT_2 - 1e-4);
    }
    assert!(cone[0].x < cone[4].x, "left to right");
    assert_eq!(
        line,
        [0.0, 2.5, 5.0, 7.5, 10.0]
            .map(|x| Vec3::new(x, 1.0, 0.0))
            .to_vec(),
        "both ends and every 2.5 m between"
    );
    assert!(path.len() >= 10, "the path round the wall: {}", path.len());
    for pair in path.windows(2) {
        assert!((pair[1] - pair[0]).length() <= 1.0 + 1e-3);
    }
    assert_eq!((donut, cone, line, path), make("generators_b"));
}
