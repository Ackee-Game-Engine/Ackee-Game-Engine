//! Phase 62: destruction and soft bodies in headless runs.
//!
//! A wall fractured from its asset stands as one static body of pieces; a blow breaks the
//! pieces near it off as bodies of their own, which fall, while the bottom stays; the same
//! blow breaks the same pieces and the run's hash holds at one thread and many. A save keeps
//! what broke. A ball thrown hard enough breaks it by contact force. Over the loopback, the
//! server breaks and a client breaks the same connections. A soft crate lands, squashes and
//! keeps its volume, the same every run.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::destruction::{Debris, Destructible, PieceOf, damage_at};
use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::net::{LoopbackHub, NetRole};
use ackee_engine::netplay::{start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::soft_bodies::SoftBodyState;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
     collider: Some((shape: Cuboid(half_extents: (50.0, 0.5, 50.0))))),
    (id: Some(2), name: Some("Wall"), transform: (translation: (0.0, 1.5, 0.0)),
     mesh: Some(Cube),
     rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (2.0, 1.5, 0.15)), friction: 0.8)),
     destructible: Some((fracture: "wall.fracture.ron", anchored: true, force_threshold: 2000.0, impact_damage: 0.02, debris_seconds: 30.0))),
    (id: Some(3), name: Some("Jelly"), transform: (translation: (5.0, 2.0, 0.0)),
     mesh: Some(Cube),
     soft_body: Some((resolution: 3, mass: 4.0, edge_compliance: 0.001))),
])"#;

const WALL: &str = r#"(
    mesh: Box(half_extents: (2.0, 1.5, 0.15)),
    settings: (pattern: Voronoi(pieces: 16), seed: 5, strength: 60.0),
    interior_color: (0.6, 0.55, 0.5, 1.0),
)"#;

fn assets(test: &str) -> PathBuf {
    let dir = support::scratch("destruction", test);
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("wall.fracture.ron"), WALL).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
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
    app.into_simulation().unwrap()
}

fn steps(game: &mut Simulation, frames: usize) {
    for _ in 0..frames {
        game.step().unwrap();
    }
}

fn wall(world: &World) -> Entity {
    support::named(world, "Wall")
}

fn pieces_off(world: &World) -> usize {
    let wall = wall(world);
    world.get::<Destructible>(wall).unwrap().pieces_off(wall)
}

/// A blow to the wall's top, then two seconds.
fn break_the_top(dir: &Path) -> GameReport {
    let mut game = game(dir);
    steps(&mut game, 10);
    let broke = damage_at(
        game.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    assert!(broke > 0, "the blow broke something");
    steps(&mut game, 120);
    GameReport::capture(game.world())
}

#[test]
fn a_blow_breaks_the_top_off_a_wall_and_the_same_blow_breaks_the_same() {
    let dir = assets("blow");
    let mut game = game(&dir);
    steps(&mut game, 10);
    let world = game.world();
    let wall_entity = wall(world);
    let d = world.get::<Destructible>(wall_entity).unwrap();
    assert_eq!(d.piece_count(), 16);
    assert_eq!(world.query_ref::<(Entity, &PieceOf)>().count(), 16);
    assert_eq!(pieces_off(world), 0, "whole before the blow");
    let piece = world.query_ref::<(Entity, &PieceOf)>().next().unwrap().0;
    let before = world.get::<Transform>(piece).unwrap().translation;
    // Standing still as one static body.
    steps(&mut game, 30);
    assert_eq!(
        game.world().get::<Transform>(piece).unwrap().translation,
        before
    );

    let broke = damage_at(
        game.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    assert!(broke > 0);
    steps(&mut game, 120);
    let world = game.world();
    let off = pieces_off(world);
    assert!(
        off > 0 && off < 16,
        "some pieces came off, the bottom stayed: {off}"
    );
    let debris: Vec<Entity> = world
        .query_ref::<(Entity, &Debris)>()
        .map(|(e, _)| e)
        .collect();
    assert!(!debris.is_empty());
    // What came off fell.
    let lowest = debris
        .iter()
        .map(|&e| world.get::<Transform>(e).unwrap().translation.y)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest < 1.0, "{lowest}");

    // The same blow breaks the same, to the bit.
    let first = break_the_top(&dir);
    assert!(first.destruction.contains_key("Wall"), "{first:?}");
    assert_eq!(first.to_json(), break_the_top(&dir).to_json());

    // And at one thread and four, in processes of their own.
    if std::env::var_os("ACKEE_DESTRUCTION_CHILD").is_some() {
        println!("DESTRUCTION {}", first.to_json().replace('\n', " "));
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "a_blow_breaks_the_top_off_a_wall_and_the_same_blow_breaks_the_same",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_DESTRUCTION_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("DESTRUCTION "))
            .unwrap_or_else(|| panic!("no report with {threads} threads:\n{text}"));
        assert_eq!(
            line.trim_start_matches("DESTRUCTION ").trim(),
            first.to_json().replace('\n', " ").trim(),
            "with ACKEE_THREADS={threads}",
        );
    }
}

#[test]
fn a_save_keeps_what_broke() {
    let dir = assets("save");
    let mut game = game(&dir);
    steps(&mut game, 10);
    damage_at(
        game.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    steps(&mut game, 5);
    let broken = game
        .world()
        .get::<Destructible>(wall(game.world()))
        .unwrap()
        .state
        .broken_list();
    let scene = ackee_engine::game::capture_scene(game.world());
    let section = scene
        .entities
        .iter()
        .find(|e| e.name.as_deref() == Some("Wall"))
        .and_then(|e| e.destructible.clone())
        .unwrap();
    assert_eq!(section.broken, broken);
    // Loaded again, the same connections are broken and the pieces part.
    std::fs::write(dir.join("saved.ron"), ron::to_string(&scene).unwrap()).unwrap();
    let mut again = {
        let mut app = App::new();
        app.add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.clone(),
                scene: dir.join("saved.ron"),
                save_dir: dir.join("saves"),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: Default::default(),
            net: Default::default(),
        });
        app.into_simulation().unwrap()
    };
    steps(&mut again, 5);
    let world = again.world();
    assert_eq!(
        world
            .get::<Destructible>(wall(world))
            .unwrap()
            .state
            .broken_list(),
        broken
    );
    assert!(pieces_off(world) > 0);
}

#[test]
fn a_ball_thrown_hard_enough_breaks_the_wall() {
    let dir = assets("ball");
    let level = LEVEL.replace(
        "])",
        r#"    (id: Some(4), name: Some("Ball"), transform: (translation: (0.0, 1.5, -6.0)),
     mesh: Some(Sphere),
     rigid_body: Some((mass: Some(80.0), linear_velocity: (0.0, 0.0, 40.0), ccd: true)),
     collider: Some((shape: Ball(radius: 0.4)))),
])"#,
    );
    std::fs::write(dir.join("level.ron"), level).unwrap();
    let mut game = game(&dir);
    steps(&mut game, 60);
    assert!(pieces_off(game.world()) > 0, "the ball broke through");
}

#[test]
fn the_server_breaks_and_a_client_breaks_the_same() {
    let dir = assets("net");
    let hub = LoopbackHub::with_seed(62);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..30 {
        server.step().unwrap();
        client.step().unwrap();
    }
    // The client's own blows do nothing: the server decides.
    assert_eq!(
        damage_at(
            client.world_mut(),
            None,
            Vec3::new(0.3, 2.4, -0.5),
            1.4,
            500.0
        ),
        0
    );
    let broke = damage_at(
        server.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    assert!(broke > 0);
    for _ in 0..30 {
        server.step().unwrap();
        client.step().unwrap();
    }
    let broken = |sim: &Simulation| {
        let world = sim.world();
        world
            .get::<Destructible>(wall(world))
            .unwrap()
            .state
            .broken_list()
    };
    assert_eq!(broken(&client), broken(&server));
    assert!(pieces_off(client.world()) > 0);
    // A client that joins late is told what broke.
    let mut late = game(&dir);
    start_client(late.world_mut(), hub.client()).unwrap();
    for _ in 0..30 {
        server.step().unwrap();
        client.step().unwrap();
        late.step().unwrap();
    }
    assert_eq!(broken(&late), broken(&server));
}

/// How tall and how wide a soft body's cage is: the spread of its particles up, and across.
fn cage_extent(world: &World, entity: Entity) -> (f32, f32) {
    let body = &world.get::<SoftBodyState>(entity).unwrap().body;
    let spread = |axis: usize| {
        let (lo, hi) = body
            .x
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p[axis]), hi.max(p[axis]))
            });
        hi - lo
    };
    (spread(1), spread(0).max(spread(2)))
}

#[test]
fn a_soft_crate_lands_squashes_and_keeps_its_volume_the_same_every_run() {
    let dir = assets("soft");
    let run = || {
        let mut game = game(&dir);
        // Falling, still the shape it was made.
        steps(&mut game, 5);
        let jelly = support::named(game.world(), "Jelly");
        let falling = cage_extent(game.world(), jelly);
        steps(&mut game, 175);
        let world = game.world();
        let state = world.get::<SoftBodyState>(jelly).unwrap();
        let ratio = state.volume_ratio();
        let y = world.get::<Transform>(jelly).unwrap().translation.y;
        let resting = cage_extent(world, jelly);
        (
            GameReport::capture(world).to_json(),
            ratio,
            y,
            falling,
            resting,
        )
    };
    let (first, ratio, y, falling, resting) = run();
    // Squashed: its own weight presses it lower and spreads it wider than it fell. It is a
    // stiff jelly (an edge compliance of 0.001), so by a millimetre or two.
    assert!(
        resting.0 < falling.0 - 0.001,
        "it squashes under its own weight: {} m tall falling, {} m resting",
        falling.0,
        resting.0
    );
    assert!(
        resting.1 > falling.1,
        "and bulges: {falling:?} then {resting:?}"
    );
    assert!((0.9..=1.1).contains(&ratio), "volume kept: {ratio}");
    assert!(y > 0.2 && y < 1.0, "it rests on the floor: {y}");
    assert!(first.contains("\"soft_bodies\""), "{first}");
    assert_eq!(run().0, first, "the same every run");
}

/// The ragdoll playground's demolition corner (Phase 62d): its replay strikes the wall, which
/// breaks; the soft crate lands, is tossed and keeps its volume. The parity test holds the C++
/// sample to the same report.
#[test]
fn the_playground_wall_breaks_and_the_crate_keeps_its_volume() {
    let assets = support::root().join("samples/ragdoll_playground_assets");
    let report = support::simulate(
        &support::rust_module("ragdoll_playground_rust"),
        &assets,
        ackee_engine::platform::InputRecording::load(&assets.join("replays/play.ron")).unwrap(),
        480,
        &support::scratch("destruction", "playground"),
    );
    assert!(report.globals["wall_broken"] > 0.0, "{:?}", report.globals);
    assert!(report.globals["pieces_off"] > 0.0, "{:?}", report.globals);
    let volume = report.globals["jelly_volume"];
    assert!((900.0..=1100.0).contains(&volume), "{volume}");
    assert!(report.destruction.contains_key("BreakableWall"));
    assert!(report.soft_bodies.contains_key("SoftCrate"));
}

/// Phase 62b: debris keeps to the budget, the oldest going first, and fades: its pieces shrink
/// over the second after `debris_seconds` and then it goes.
#[test]
fn debris_keeps_to_its_budget_and_fades() {
    use ackee_engine::destruction::{DestructionSettings, shatter};
    let dir = assets("budget");
    std::fs::write(
        dir.join("level.ron"),
        LEVEL.replace("debris_seconds: 30.0", "debris_seconds: 1.0"),
    )
    .unwrap();
    let mut game = game(&dir);
    game.world_mut()
        .insert_resource(DestructionSettings { debris_budget: 5 });
    steps(&mut game, 10);
    let wall = wall(game.world());
    assert!(shatter(game.world_mut(), wall) > 0);
    steps(&mut game, 1);
    let debris = |world: &World| -> Vec<(Entity, f32)> {
        let mut found: Vec<(Entity, f32)> = world
            .query_ref::<(Entity, &Debris)>()
            .map(|(e, d)| (e, d.age))
            .collect();
        found.sort_by_key(|(e, _)| e.to_bits());
        found
    };
    let now = debris(game.world());
    assert!(
        !now.is_empty() && now.len() <= 5,
        "within the budget: {}",
        now.len()
    );
    // Shattered, sixteen pieces would be fifteen bodies off the anchored bottom; the budget
    // took the rest, and pieces whose body went are no longer anywhere.
    let d = game.world().get::<Destructible>(wall).unwrap();
    assert!(d.pieces_off(wall) > now.len());

    // Before `debris_seconds` the pieces are whole size; in the second after they shrink.
    let piece_scale = |world: &World, body: Entity| -> Option<f32> {
        let children = world.get::<ackee_engine::scene::hierarchy::Children>(body)?;
        let first = *children.0.first()?;
        Some(world.get::<Transform>(first)?.scale.x)
    };
    let body = now[0].0;
    steps(&mut game, 50);
    assert_eq!(piece_scale(game.world(), body), Some(1.0), "not fading yet");
    steps(&mut game, 30);
    let fading = piece_scale(game.world(), body).expect("still there");
    assert!(fading < 0.9 && fading > 0.0, "fading: {fading}");
    steps(&mut game, 40);
    assert!(!game.world().is_alive(body), "gone after the fade");
    assert!(debris(game.world()).is_empty());
}

/// The default budget is 64 bodies.
#[test]
fn the_default_debris_budget_is_sixty_four() {
    assert_eq!(
        ackee_engine::destruction::DestructionSettings::default().debris_budget,
        64
    );
}

const CORRIDOR: &str = r#"(
    environment: (
        navigation: Some((
            agents: [(name: "walker", radius: 0.3, height: 1.8, step_height: 0.3)],
            bounds: Some((min: (-12.0, -1.0, -12.0), max: (12.0, 5.0, 12.0))),
            tile_size: 32,
        )),
    ),
    entities: [
        (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (12.0, 0.5, 12.0))))),
        // Two long walls make a corridor along x; the breakable one closes it at x = 0.
        (name: Some("North"), transform: (translation: (0.0, 1.5, -2.25)),
         collider: Some((shape: Cuboid(half_extents: (12.0, 1.5, 0.25))))),
        (name: Some("South"), transform: (translation: (0.0, 1.5, 2.25)),
         collider: Some((shape: Cuboid(half_extents: (12.0, 1.5, 0.25))))),
        (name: Some("Wall"), transform: (translation: (0.0, 1.5, 0.0)),
         mesh: Some(Cube),
         rigid_body: Some((kind: Fixed)),
         collider: Some((shape: Cuboid(half_extents: (0.15, 1.5, 2.0)), friction: 0.8)),
         destructible: Some((fracture: "wall.fracture.ron", anchored: false, debris_seconds: 30.0))),
    ],
)"#;

const CORRIDOR_WALL: &str = r#"(
    mesh: Box(half_extents: (0.15, 1.5, 2.0)),
    settings: (pattern: Voronoi(pieces: 8), seed: 3, strength: 60.0),
)"#;

/// Phase 62b: a wall across a corridor blocks the navigation mesh; once it is broken and its
/// pieces have gone, the tiles under it are rebuilt and a path runs through where it stood.
#[test]
fn a_broken_wall_opens_a_path() {
    use ackee_engine::destruction::shatter;
    let dir = support::scratch("destruction", "corridor");
    std::fs::write(dir.join("level.ron"), CORRIDOR).unwrap();
    std::fs::write(dir.join("wall.fracture.ron"), CORRIDOR_WALL).unwrap();
    let mut game = game(&dir);
    steps(&mut game, 10);
    let (from, to) = (Vec3::new(-8.0, 0.0, 0.0), Vec3::new(8.0, 0.0, 0.0));
    let path = |world: &World| {
        world
            .resource::<ackee_engine::nav::NavWorld>()
            .expect("the corridor's navigation")
            .find_path(0, from, to)
    };
    let blocked = path(game.world());
    assert!(
        blocked.as_ref().is_none_or(|p| p.partial),
        "the wall closes the corridor: {blocked:?}"
    );

    let wall = wall(game.world());
    assert!(shatter(game.world_mut(), wall) > 0);
    // The pieces fall and roll; the rebuild is asked for as they part.
    steps(&mut game, 240);
    let open = path(game.world()).expect("a path");
    assert!(!open.partial, "through where the wall stood: {open:?}");
    let length: f32 = open
        .points
        .windows(2)
        .map(|w| (w[1].pos - w[0].pos).length())
        .sum();
    assert!(length < 20.0, "straight down the corridor: {length} m");
}

/// Phase 62: a rollback puts the simulation back as it was, broken pieces and soft bodies with
/// the physics. Restored to before a blow, the wall is whole again and its debris gone; the
/// soft crate is where it was; and played on from there without the blow, nothing breaks.
#[test]
fn a_rollback_restores_broken_pieces_and_soft_bodies() {
    use ackee_engine::rollback::{restore_simulation, snapshot_simulation};
    let dir = assets("rollback");
    let mut game = game(&dir);
    steps(&mut game, 30);
    let wall = wall(game.world());
    let jelly = support::named(game.world(), "Jelly");
    let hashes = |world: &World| {
        (
            ackee_engine::destruction::destruction_hashes(world),
            ackee_engine::soft_bodies::soft_body_hashes(world),
        )
    };
    let snapshot = snapshot_simulation(game.world()).expect("physics");
    let before = hashes(game.world());
    let jelly_then = game.world().get::<Transform>(jelly).unwrap().translation;

    damage_at(
        game.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    steps(&mut game, 60);
    assert!(pieces_off(game.world()) > 0);
    assert!(game.world().query_ref::<(Entity, &Debris)>().count() > 0);
    assert_ne!(hashes(game.world()), before);

    restore_simulation(game.world_mut(), &snapshot);
    assert_eq!(pieces_off(game.world()), 0, "every piece back on the wall");
    assert_eq!(
        game.world().query_ref::<(Entity, &Debris)>().count(),
        0,
        "and the debris bodies gone"
    );
    assert_eq!(
        game.world().get::<Transform>(jelly).unwrap().translation,
        jelly_then
    );
    assert_eq!(
        hashes(game.world()).1,
        before.1,
        "the crate's particles as they were"
    );
    let d = game.world().get::<Destructible>(wall).unwrap();
    assert!(d.state.broken_list().is_empty(), "nothing broken");
    assert_eq!(
        game.world().query_ref::<(Entity, &PieceOf)>().count(),
        16,
        "sixteen pieces again"
    );
    // Played on without the blow: it stands.
    steps(&mut game, 60);
    assert_eq!(pieces_off(game.world()), 0);

    // A snapshot taken after the break puts the debris back on the bodies it was on.
    damage_at(
        game.world_mut(),
        None,
        Vec3::new(0.3, 2.4, -0.5),
        1.4,
        500.0,
    );
    steps(&mut game, 2);
    let broken = snapshot_simulation(game.world()).expect("physics");
    let then = hashes(game.world());
    let off = pieces_off(game.world());
    steps(&mut game, 90);
    restore_simulation(game.world_mut(), &broken);
    assert_eq!(pieces_off(game.world()), off);
    assert_eq!(
        hashes(game.world()),
        then,
        "the pieces and their bodies as they were"
    );
}
