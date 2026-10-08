//! Phase 45d: environment queries, in a real headless run.
//!
//! A scout stands in a yard with a threat to the north and a wall between them on one side.
//! Queries find cover (points the threat cannot see), flanks (points to the threat's side) and
//! reachable points on the navigation mesh, and rank equal scores in the order they were
//! generated. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::blackboard::{BlackboardValue, blackboard_set};
use ackee_engine::env_query::{QueryDesc, QueryItem, query, run_query};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

fn assets(name: &str) -> PathBuf {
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
                 blackboard: Some((keys: [(name: "threat", type: Entity)]))),
            ],
        )"#,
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
