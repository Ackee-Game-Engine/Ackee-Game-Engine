//! Vehicles with `dynamics` (ABI 1.66, ADR 0167) in whole games: what their wheels are over comes
//! from the terrain's layers and the weather, each rule of their step can be switched off, a save
//! brings them back as worn as they were, and drivers take them round a line.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, GamePlugin, InputReplay, capture_scene};
use ackee_engine::physics::Vehicle;
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::format::{EntityDesc, FloatingOriginDesc, SceneFile};
use ackee_engine::surface::SurfaceGrid;
use ackee_engine::terrain::{TerrainAsset, TerrainLayer};
use ackee_engine::{App, Simulation};
use ackee_script_host::{DriverAgentData, DrivetrainData, DrivingLineData, VehicleDamageData};
use support::named;

fn start(dir: &Path, scene: &str) -> Simulation {
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    app.into_simulation().unwrap()
}

fn run(game: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        game.step().unwrap();
    }
}

fn car(at: [f32; 3], dynamics: &str, more: &str) -> String {
    format!(
        r#"(name: Some("Car"), transform: (translation: {at:?}),
            rigid_body: Some((mass: Some(1100.0))),
            collider: Some((shape: Cuboid(half_extents: (0.9, 0.3, 1.6)))),
            vehicle: Some((dynamics: Some(({dynamics})))), {more}),"#
    )
    .replace('[', "(")
    .replace(']', ")")
    .replace("<", "[")
    .replace(">", "]")
}

const FLOOR: &str = r#"(name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
    collider: Some((shape: Cuboid(half_extents: (900.0, 0.5, 900.0))))),"#;

fn vehicle<'a>(game: &'a mut Simulation, name: &str) -> &'a mut Vehicle {
    let entity = named(game.world(), name);
    game.world_mut().get_mut::<Vehicle>(entity).unwrap()
}

fn place(game: &Simulation, name: &str) -> Vec3 {
    let entity = named(game.world(), name);
    game.world().get::<Transform>(entity).unwrap().translation
}

fn field(test: &str, grip: f32) -> (Simulation, PathBuf) {
    let dir = support::scratch("vehicle_dynamics", test);
    TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("ground")], |_, _| 0)
        .save(&dir.join("terrain/field.terrain.ron"))
        .unwrap();
    std::fs::write(
        dir.join("ground.physmat.ron"),
        format!("(surface: Some((grip: {grip:?}, wet_grip: 0.5)))"),
    )
    .unwrap();
    let scene = format!(
        r#"(entities: [(name: Some("Field"), terrain: Some((asset: "terrain/field.terrain.ron",
            world_size: 800.0, height_scale: 20.0, layer_materials: ["ground.physmat.ron"]))), {}])"#,
        car([0.0, 0.9, 0.0], "", "")
    );
    (start(&dir, &scene), dir)
}

#[test]
fn a_terrain_layer_and_the_weather_say_how_it_grips() {
    let slows = |name: &str, grip: f32, wet: bool| {
        let (mut game, _) = field(name, grip);
        vehicle(&mut game, "Car").input.throttle = 1.0;
        run(&mut game, 300);
        if wet {
            let grid = SurfaceGrid::new(
                &ackee_engine::surface::Precipitation {
                    global_wetness: 1.0,
                    ..Default::default()
                },
                Default::default(),
            );
            game.world_mut().insert_resource(grid);
        }
        let from = place(&game, "Car");
        let speed = vehicle(&mut game, "Car").state.speed;
        let input = &mut vehicle(&mut game, "Car").input;
        (input.throttle, input.brake) = (0.0, 0.5);
        run(&mut game, 1);
        let over = vehicle(&mut game, "Car").over.clone();
        assert_eq!(over.len(), 4);
        assert!(
            over.iter().all(|o| o.terrain.unwrap().grip == grip),
            "{over:?}"
        );
        if wet {
            assert!(over.iter().all(|o| o.wetness > 0.9), "{over:?}");
        }
        run(&mut game, 900);
        // How hard it slowed; ice did not let it get as fast.
        speed * speed / (2.0 * from.distance(place(&game, "Car")))
    };
    let road = slows("road", 1.0, false);
    let ice = slows("ice", 0.3, false);
    assert!(ice < road * 0.6, "{ice} {road}");
    let wet = slows("wet", 1.0, true);
    assert!(wet < road * 0.9, "{wet} {road}");
}

#[test]
fn each_rule_of_its_step_can_be_switched_off() {
    let without = |rule: &str| {
        let dir = support::scratch("vehicle_dynamics", &format!("rule{rule}"));
        let scene = format!("(entities: [{FLOOR}{}])", car([0.0, 0.9, 0.0], "", ""));
        let mut game = start(&dir, &scene);
        run(&mut game, 1);
        if !rule.is_empty() {
            ackee_ecs::set_rule_enabled(game.world_mut(), rule, false).unwrap();
        }
        vehicle(&mut game, "Car").input.throttle = 1.0;
        run(&mut game, 240);
        let warm = vehicle(&mut game, "Car")
            .state
            .dynamics
            .as_ref()
            .map_or(0.0, |state| state.wheels[2].tyre.tread);
        (place(&game, "Car"), warm)
    };
    let (all, warm) = without("");
    assert!(all.z < -20.0 && warm > 21.0, "{all} {warm}");
    let (driven, cold) = without("vehicle.wear");
    assert!(driven.z < -20.0 && cold == 20.0, "{driven} {cold}");
    let (lies, _) = without("vehicle.solve");
    assert!(lies.y < 0.35 && lies.z.abs() < 1.0, "{lies}");
}

#[test]
fn a_save_brings_it_back_as_worn_and_as_harmed_as_it_was() {
    let dir = support::scratch("vehicle_dynamics", "save");
    std::fs::write(dir.join("soft.tyre.ron"), "(grip_along: 1.5)").unwrap();
    let wall = r#"(name: Some("Wall"), transform: (translation: (0.0, 1.0, -60.0)),
        collider: Some((shape: Cuboid(half_extents: (20.0, 2.0, 0.5))))),"#;
    let scene = format!(
        "(entities: [{FLOOR}{wall}{}])",
        car(
            [0.0, 0.9, 0.0],
            r#"damage: Some(()), axles: <(wheels: <0, 1>, tyre: "soft.tyre.ron"), (wheels: <2, 3>, drive_share: 1.0)>"#,
            ""
        )
    );
    let mut game = start(&dir, &scene);
    vehicle(&mut game, "Car").input.throttle = 1.0;
    run(&mut game, 480);
    let car = named(game.world(), "Car");
    let harm = *game.world().get::<VehicleDamageData>(car).unwrap();
    assert!(harm.aero > 0.0 || harm.engine > 0.0, "{harm:?}");
    let was = vehicle(&mut game, "Car").state.dynamics.clone().unwrap();

    let saved = capture_scene(game.world());
    let text = saved.to_ron();
    let back = SceneFile::parse(&text, &dir.join("save.ron")).unwrap();
    let desc = (back.entities.iter())
        .find(|e| e.vehicle.is_some())
        .unwrap();
    let condition = desc.vehicle.as_ref().unwrap().dynamics.as_ref().unwrap();
    let wheels = &condition.condition.as_ref().unwrap().wheels;
    assert_eq!(wheels[0].tyre, "soft.tyre.ron");
    assert_eq!(wheels[2].tyre, "");

    let mut again = start(&dir, &text);
    let car = named(again.world(), "Car");
    assert_eq!(*again.world().get::<VehicleDamageData>(car).unwrap(), harm);
    let own = vehicle(&mut again, "Car");
    assert!(own.desc.dynamics.as_ref().unwrap().condition.is_none());
    assert_eq!(own.tyres[0].grip_along, 1.5);
    let now = own.state.dynamics.clone().unwrap();
    for (a, b) in was.wheels.iter().zip(&now.wheels) {
        assert_eq!((a.tyre, a.harm), (b.tyre, b.harm));
        assert_eq!(a.brake_heat, b.brake_heat);
    }

    // What a system writes of the term is so from the next step on.
    let car = named(again.world(), "Car");
    *again.world_mut().get_mut::<VehicleDamageData>(car).unwrap() = VehicleDamageData::default();
    (again.world_mut().get_mut::<DrivetrainData>(car).unwrap()).gearbox = 1;
    run(&mut again, 2);
    let own = vehicle(&mut again, "Car");
    assert_eq!(own.state.dynamics.as_ref().unwrap().engine_harm, 0.0);
    let gearbox = own.desc.dynamics.as_ref().unwrap().drivetrain.gearbox;
    assert_eq!(
        gearbox,
        ackee_engine::scene::vehicle_dynamics::GearboxKind::Sequential
    );
}

/// Two long sides and two round ends, and three who drive there.
fn ring(origin: f64) -> SceneFile {
    let mut points = String::new();
    for i in 0..64 {
        let turn = f64::from(i) / 64.0 * std::f64::consts::TAU;
        let (x, z) = (
            turn.cos() * 90.0,
            turn.sin() * 90.0 + 80.0 * turn.sin().signum(),
        );
        points += &format!(
            "(at: ({:?}, 0.0, {z:?}), left: 6.0, right: 6.0),",
            x + origin
        );
    }
    let cars: String = (0..3u8)
        .map(|i| {
            let more = format!(
                r#"driver_agent: Some((line: "Ring", skill: {:?}, seed: {i}))"#,
                0.9 - 0.1 * f32::from(i)
            );
            let z = 20.0 - 12.0 * f32::from(i);
            // The last has no dynamics.
            car([90.0, 0.9, z], "", &more)
                .replace(
                    "dynamics: Some(())",
                    if i == 2 { "" } else { "dynamics: Some(())" },
                )
                .replace("\"Car\"", &format!("\"Car{i}\""))
                .replace(
                    "rigid_body:",
                    "", // replaced below: they face along the ring
                )
        })
        .collect();
    let cars = cars.replace(
        "Some((mass: Some(1100.0)))",
        "rigid_body: Some((mass: Some(1100.0)))",
    );
    let text = format!(
        r#"(entities: [{FLOOR}(name: Some("Ring"), driving_line: Some((closed: true, points: [{points}]))), {cars}])"#
    );
    let mut scene = SceneFile::parse(&text, Path::new("ring.ron")).unwrap();
    for entity in &mut scene.entities {
        if entity.vehicle.is_some() {
            entity.transform.rotation = [0.0, 180.0, 0.0];
        }
    }
    if origin != 0.0 {
        scene.environment.floating_origin = Some(FloatingOriginDesc::default());
        scene.world_origin = Some([origin, 0.0, 0.0]);
    }
    scene
}

fn drivers(game: &Simulation) -> Vec<(DriverAgentData, [u32; 3])> {
    (0..3)
        .map(|i| {
            let entity = named(game.world(), &format!("Car{i}"));
            let mut data = *game.world().get::<DriverAgentData>(entity).unwrap();
            data.line = Default::default();
            let at = game.world().get::<Transform>(entity).unwrap().translation;
            (data, at.to_array().map(f32::to_bits))
        })
        .collect()
}

#[test]
fn drivers_go_round_a_line_the_same_near_and_far_and_after_a_save() {
    let far = 65_536.0;
    let dir = support::scratch("vehicle_dynamics", "ring");
    let mut here = start(&dir, &ring(0.0).to_ron());
    let ring_entity = named(here.world(), "Ring");
    let line = *here.world().get::<DrivingLineData>(ring_entity).unwrap();
    assert!(line.length > 700.0 && line.seconds > 15.0, "{line:?}");
    run(&mut here, 3600);
    let after = drivers(&here);
    for (driver, _) in &after {
        assert!(driver.rounds >= 1, "{driver:?}");
        assert!(driver.offset.abs() < 7.0, "{driver:?}");
    }

    let mut there = start(&dir, &ring(far).to_ron());
    run(&mut there, 3600);
    assert_eq!(
        after,
        drivers(&there),
        "the ring 65 km out is the ring here"
    );

    let saved = capture_scene(here.world());
    let agent = |scene: &SceneFile| {
        let all: Vec<EntityDesc> = scene.entities.clone();
        all.iter().filter_map(|e| e.driver_agent.clone()).count()
    };
    assert_eq!(agent(&saved), 3);
    let mut back = start(&dir, &saved.to_ron());
    run(&mut back, 2700);
    for ((was, _), (now, _)) in after.iter().zip(drivers(&back)) {
        assert!(now.rounds > was.rounds, "{was:?} {now:?}");
    }
}
