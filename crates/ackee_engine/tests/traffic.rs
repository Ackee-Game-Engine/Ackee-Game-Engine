//! Lanes and the traffic on them (ABI 1.63, ADR 0164) in whole games: the sample's crossing
//! replays to the same hash, is saved and read with everyone where they were, and a driver that
//! is a vehicle is driven by the physics near a camera and by the rule away from one.

mod support;

use ackee_engine::game::{
    GameAssets, GamePlugin, InputReplay, SaveSettings, capture_scene, spawn_scene,
};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::save_slot;
use ackee_engine::{App, Simulation};
use ackee_script_host::{ScheduledRouteData, TrafficDriverData, WorldTraffic, traffic_hash};

const PHYSICAL: u32 = ackee_script_api::ACKEE_TRAFFIC_PHYSICAL;
const LOST: u32 = ackee_script_api::ACKEE_TRAFFIC_LOST;
const ARRIVED: u32 = ackee_script_api::ACKEE_TRAFFIC_ARRIVED;

fn sample(test: &str) -> Simulation {
    let dir = support::scratch("traffic", test);
    let scene = support::root().join("samples/terrain_assets/traffic.ron");
    let mut app = App::new();
    app.load_module(support::rust_module("traffic_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.world_mut().insert_resource(SaveSettings {
        version: 1,
        world_edits: true,
    });
    app.add_plugin(plugin(&dir, scene));
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    app.into_simulation().unwrap()
}

fn plugin(dir: &std::path::Path, scene: std::path::PathBuf) -> GamePlugin {
    GamePlugin {
        assets: GameAssets {
            root: scene.parent().unwrap().to_owned(),
            scene,
            save_dir: dir.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    }
}

fn run(simulation: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        simulation.step().unwrap();
    }
}

fn drivers(world: &World) -> Vec<TrafficDriverData> {
    world.query_ref::<&TrafficDriverData>().copied().collect()
}

#[test]
fn a_crossing_keeps_moving_and_comes_back_from_a_save() {
    let mut game = sample("crossing");
    run(&mut game, 5400);
    let world = game.world();
    let all = drivers(world);
    assert_eq!(all.len(), 11);
    assert!(all.iter().all(|d| d.state & LOST == 0), "{all:?}");
    let globals = world
        .resource::<ackee_engine::scene::Globals>()
        .unwrap()
        .0
        .clone();
    assert_eq!(
        globals["ways"], 12.0,
        "three ways on from each of four roads"
    );
    assert!(globals["metres"] > 2000.0);
    assert!(
        globals["errands"] >= 2.0 && globals["waited"] > 1.0,
        "{globals:?}"
    );

    let dir = support::scratch("traffic", "save");
    let slot = save_slot::slot_path(&dir, "game");
    save_slot::write(&slot, &capture_scene(world), 1).unwrap();
    let scene = save_slot::load(&slot).unwrap().scene;
    let mut back = World::new();
    back.insert_resource(SaveSettings {
        version: 1,
        world_edits: true,
    });
    let assets = support::root().join("samples/terrain_assets");
    spawn_scene(&mut back, &scene, &assets).unwrap();
    let places = |world: &World| {
        let mut all: Vec<_> = (drivers(world).iter())
            .map(|d| (d.lane, d.distance.to_bits(), d.goal_lane, d.speed.to_bits()))
            .collect();
        all.sort_unstable();
        all
    };
    assert_eq!(places(world), places(&back));
    let again = capture_scene(&back);
    assert_eq!(
        scene.lanes, again.lanes,
        "lanes, their owners and timetables"
    );
    assert_eq!(back.query_ref::<&ScheduledRouteData>().count(), 1);

    // The lanes go with their road, as they did in the game that made them.
    let count = |world: &World| {
        let all = world.resource::<WorldTraffic>().unwrap();
        all.traffic.graph.len()
    };
    let before = count(&back);
    let road = back
        .query_ref::<(Entity, &ackee_script_host::RoadData)>()
        .next()
        .unwrap()
        .0;
    back.despawn(road);
    ackee_script_host::update_traffic(&mut back, 1.0 / 60.0);
    // Two lanes, the turn between them, and the ways from and to them over the crossing.
    assert_eq!(count(&back), before - 9);
    ackee_engine::game::clear_scene(&mut back);
    assert!(back.resource::<WorldTraffic>().is_none());
}

#[test]
fn the_same_game_twice_has_the_same_traffic() {
    let hash = || {
        let mut game = sample("twice");
        run(&mut game, 600);
        traffic_hash(game.world()).expect("drivers")
    };
    assert_eq!(hash(), hash());
}

/// A flat floor with a lane that goes straight on and then round a bend, and a car on it.
fn level(reach: f32, camera: f32) -> String {
    format!(
        r#"(
    lanes: Some((
        lanes: [
            (id: 1, at: (0.0, 0.0, 0.0), points: [(0.0, 0.0, 0.0), (0.0, 0.0, -120.0)], width: 3.5, speed: 12.0, kinds: 1),
            (id: 2, at: (30.0, 0.0, -150.0), points: [(0.0, 0.0, 0.0), (150.0, 0.0, 0.0)], width: 3.5, speed: 12.0, kinds: 1),
        ],
        ways: [(from: 1, to: 2, id: 3, speed: 9.0)],
        physics_reach: {reach:?},
    )),
    entities: [
        (name: Some("Camera"), transform: (translation: ({camera:?}, 30.0, 0.0)), camera: Some(())),
        (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (400.0, 0.5, 400.0))))),
        (name: Some("Car"), transform: (translation: (0.0, 1.0, 0.0)),
         rigid_body: Some((mass: Some(900.0), angular_damping: 0.3)),
         collider: Some((shape: Cuboid(half_extents: (0.85, 0.3, 2.0)))),
         vehicle: Some((
             wheels: [
                 (position: (-0.8, -0.15, -1.3), radius: 0.35, rest_length: 0.4, travel: 0.25, steered: true, driven: false),
                 (position: (0.8, -0.15, -1.3), radius: 0.35, rest_length: 0.4, travel: 0.25, steered: true, driven: false),
                 (position: (-0.8, -0.15, 1.3), radius: 0.35, rest_length: 0.4, travel: 0.25, driven: true),
                 (position: (0.8, -0.15, 1.3), radius: 0.35, rest_length: 0.4, travel: 0.25, driven: true),
             ],
             max_steer_degrees: 35.0, roll_influence: 0.1,
         )),
         traffic: Some((lane: 1, distance: 5.0, goal: Some((2, 100.0)), length: 4.0, height: 0.75))),
    ],
)"#
    )
}

fn flat(test: &str, reach: f32, camera: f32) -> Simulation {
    let dir = support::scratch("traffic", test);
    std::fs::write(dir.join("level.ron"), level(reach, camera)).unwrap();
    let mut app = App::new();
    app.add_plugin(plugin(&dir, dir.join("level.ron")));
    app.into_simulation().unwrap()
}

fn car(world: &World) -> (Entity, Transform, TrafficDriverData) {
    let car = support::named(world, "Car");
    let at = *world.get::<Transform>(car).unwrap();
    (car, at, *world.get::<TrafficDriverData>(car).unwrap())
}

/// How far a car is from its lane.
fn off(world: &World) -> f32 {
    let (_, at, data) = car(world);
    let graph = &world.resource::<WorldTraffic>().unwrap().traffic.graph;
    // The lanes here are at a height of 0.
    let flat = at.translation * Vec3::new(1.0, 0.0, 1.0);
    graph.along(data.lane, flat).unwrap().1
}

#[test]
fn a_vehicle_near_a_camera_is_driven_along_its_lane_by_the_physics() {
    let mut game = flat("near", 1000.0, 0.0);
    let mut worst = 0.0f32;
    let mut top = 0.0f32;
    for _ in 0..2400 {
        run(&mut game, 1);
        let (_, _, data) = car(game.world());
        worst = worst.max(off(game.world()));
        top = top.max(data.speed);
    }
    let (_, at, data) = car(game.world());
    println!("{data:?} at {at:?}; at most {worst} m off, {top} m/s");
    assert!(data.state & PHYSICAL != 0 && data.state & ARRIVED != 0);
    assert!((at.translation - Vec3::new(130.0, at.translation.y, -150.0)).length() < 3.0);
    assert!(worst < 0.6, "it kept to its lane: {worst}");
    assert!((8.0..14.0).contains(&top), "{top}");
}

#[test]
fn a_vehicle_far_from_cameras_is_set_on_its_lane_and_handed_over_as_it_nears() {
    let mut game = flat("far", 40.0, 130.0);
    run(&mut game, 300);
    let (_, at, data) = car(game.world());
    assert!(data.state & PHYSICAL == 0);
    assert!(
        (at.translation.y - 0.75).abs() < 1e-4 && off(game.world()) < 0.3,
        "{at:?}"
    );
    // The camera comes to where it is.
    let camera = support::named(game.world(), "Camera");
    let here = at.translation + Vec3::Y * 10.0;
    let world = game.world_mut();
    world.get_mut::<Transform>(camera).unwrap().translation = here;
    let before = car(world).2.speed;
    run(&mut game, 2);
    let (_, _, data) = car(game.world());
    assert!(data.state & PHYSICAL != 0);
    assert!(
        (data.speed - before).abs() < 1.0,
        "{before} to {}",
        data.speed
    );
    // And goes again.
    (game.world_mut().get_mut::<Transform>(camera).unwrap())
        .translation
        .x = 900.0;
    run(&mut game, 2);
    assert!(car(game.world()).2.state & PHYSICAL == 0);
    run(&mut game, 1700);
    let (_, at, data) = car(game.world());
    assert!(data.state & ARRIVED != 0 && data.speed == 0.0, "{data:?}");
    assert!((at.translation - Vec3::new(130.0, 0.75, -150.0)).length() < 1.5);
}

#[test]
fn the_rule_can_be_turned_off_and_a_scene_without_lanes_says_nothing_of_them() {
    let mut game = flat("rule", 0.0, 0.0);
    run(&mut game, 30);
    let before = car(game.world()).2;
    let schedule = game.world_mut();
    ackee_engine::ecs::set_rule_enabled(schedule, "traffic", false).unwrap();
    run(&mut game, 30);
    assert_eq!(car(game.world()).2, before);

    let scene: SceneFile =
        SceneFile::parse("(entities: [(name: Some(\"A\"))])", "a.ron".as_ref()).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, std::path::Path::new(".")).unwrap();
    let text = capture_scene(&world).to_ron();
    assert!(
        !text.contains("lanes") && !text.contains("traffic"),
        "{text}"
    );
    assert_eq!(traffic_hash(&world), None);
}

#[test]
fn lanes_move_with_the_worlds_origin() {
    let mut game = flat("origin", 0.0, 0.0);
    run(&mut game, 200);
    let (_, before, was) = car(game.world());
    let delta = Vec3::new(-512.0, 0.0, 256.0);
    ackee_engine::world_origin::shift_world(game.world_mut(), delta);
    let moved = car(game.world()).1.translation - before.translation;
    assert!((moved.abs() - delta.abs()).length() < 1e-3);
    run(&mut game, 1);
    let (_, after, now) = car(game.world());
    let step = after.translation - before.translation - moved;
    assert!(step.length() < 0.3, "it went on from where it was: {step}");
    assert!(now.lane == was.lane && now.distance > was.distance);
}
