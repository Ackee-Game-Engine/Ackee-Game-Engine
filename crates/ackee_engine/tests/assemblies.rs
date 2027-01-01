//! Things built from parts and liveries (ABI 1.67, ADR 0168) in whole games: parts set a vehicle up
//! and weigh on it, are entities while they are on, wear until they fail, and are saved as they are;
//! and the picture shows a livery.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::asset::ImageData;
use ackee_engine::game::{GameAssets, GamePlugin, InputReplay, capture_scene};
use ackee_engine::physics::{Physics, Vehicle};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::Name;
use ackee_engine::scene::hierarchy::parent;
use ackee_engine::{App, EngineError, Simulation};
use ackee_script_host::{
    Assembly, AssemblyData, EngineModelData, Livery, PartModel, SETUP, VehicleSetupData,
    load_assembly,
};
use support::named;

fn app(dir: &Path, scene: &str) -> App {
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
    app
}

fn run(game: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        game.step().unwrap();
    }
}

/// A folder with a frame, an engine that lasts a second of hard work, and a wing.
fn parts(test: &str) -> PathBuf {
    let dir = support::scratch("assemblies", test);
    for (name, text) in [
        (
            "frame.part.ron",
            r#"(kind: "frame", mass: 800, places: [(name: "engine", takes: ["engine"], at: (0, 0.5, 1)),
                (name: "wing", takes: ["wing"], at: (0, 1, 1.5), rotation: (0, 90, 0))],
                values: {"front.spring": Set(31000)}, tunes: {"front.spring": (20000, 50000)})"#,
        ),
        (
            "engine.part.ron",
            r#"(kind: "engine", mass: 150, prefab: "box.ron", values: {"engine.bore": Set(0.086),
                "engine.stroke": Set(0.086)}, wear: Some((by: Work, life: 0.0003,
                failed: {"engine.output": Times(0)})))"#,
        ),
        (
            "wing.part.ron",
            r#"(kind: "wing", mass: 10, prefab: "box.ron")"#,
        ),
        (
            "box.ron",
            r#"(name: Some("Box"), mesh: Some(Cube), children: [(name: Some("Bolt"))])"#,
        ),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
    }
    dir
}

const SCENE: &str = r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
     collider: Some((shape: Cuboid(half_extents: (900.0, 0.5, 900.0))))),
    (name: Some("Car"), transform: (translation: (0.0, 0.9, 0.0)),
     rigid_body: Some((mass: Some(1100.0))),
     collider: Some((shape: Cuboid(half_extents: (0.9, 0.3, 1.6)))),
     vehicle: Some((dynamics: Some(()))),
     assembly: Some((parts: [(part: "frame.part.ron"), (place: "engine", part: "engine.part.ron"),
        (place: "wing", part: "wing.part.ron")]))),
])"#;

fn models(world: &World) -> Vec<(String, Entity)> {
    let mut all: Vec<_> = (world.query_ref::<(Entity, &PartModel)>())
        .map(|(entity, part)| (part.place.clone(), entity))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

fn at(name: &str) -> usize {
    SETUP.iter().position(|own| *own == name).unwrap()
}

#[test]
fn parts_are_on_it_weigh_on_it_and_set_it_up() {
    let dir = parts("built");
    let mut game = app(&dir, SCENE).into_simulation().unwrap();
    run(&mut game, 3);
    let car = named(game.world(), "Car");
    let world = game.world();
    let mass = world.resource::<Physics>().unwrap().mass(car).unwrap();
    assert!((mass - 960.0).abs() < 0.1, "{mass}");
    let data = *world.get::<AssemblyData>(car).unwrap();
    assert_eq!((data.mass, data.parts, data.failed), (960.0, 3, 0));
    let setup = *world.get::<VehicleSetupData>(car).unwrap();
    assert_eq!(setup.values[at("front.spring")], 31_000.0);

    // Two parts are drawn, where they are on it, each with what its prefab has.
    let on = models(world);
    assert_eq!(on.len(), 2);
    let (place, engine) = &on[0];
    let own = world.get::<Transform>(*engine).unwrap();
    assert_eq!(
        (place.as_str(), own.translation),
        ("engine", Vec3::new(0.0, 0.5, 1.0))
    );
    assert!(on.iter().all(|(_, part)| parent(world, *part) == Some(car)));
    let bolts = world.query_ref::<&Name>().filter(|n| n.0 == "Bolt").count();
    assert_eq!(bolts, 2);

    // The wing taken off takes its entities, and the engine keeps its own.
    let mut desc = world.get::<Assembly>(car).unwrap().desc.clone();
    desc.parts.retain(|part| part.place != "wing");
    assert!(load_assembly(game.world_mut(), car, &desc));
    run(&mut game, 2);
    assert_eq!(models(game.world()), on[..1]);
    let bolts = (game.world().query_ref::<&Name>()).filter(|n| n.0 == "Bolt");
    assert_eq!(bolts.count(), 1);

    // Nothing left on it: it is the vehicle of the scene again.
    desc.parts.clear();
    load_assembly(game.world_mut(), car, &desc);
    run(&mut game, 2);
    let world = game.world();
    assert!(models(world).is_empty() && !world.has::<AssemblyData>(car));
    let mass = world.resource::<Physics>().unwrap().mass(car).unwrap();
    assert!((mass - 1100.0).abs() < 0.1, "{mass}");
    let setup = *world.get::<VehicleSetupData>(car).unwrap();
    assert_eq!(setup.values[at("front.spring")], 35_000.0);
}

#[test]
fn a_system_tunes_it_as_far_as_its_parts_let_it() {
    let dir = parts("tuned");
    let mut game = app(&dir, SCENE).into_simulation().unwrap();
    run(&mut game, 2);
    let car = named(game.world(), "Car");
    let setup = (game.world_mut()).get_mut::<VehicleSetupData>(car).unwrap();
    setup.values[at("front.spring")] = 90_000.0;
    setup.values[at("rear.spring")] = 90_000.0;
    run(&mut game, 2);
    let setup = *game.world().get::<VehicleSetupData>(car).unwrap();
    assert_eq!(setup.values[at("front.spring")], 50_000.0);
    // No part lets these be tuned.
    assert_eq!(setup.values[at("rear.spring")], 35_000.0);
}

fn drive(game: &mut Simulation, frames: u32) {
    let car = named(game.world(), "Car");
    for _ in 0..frames {
        let vehicle = game.world_mut().get_mut::<Vehicle>(car).unwrap();
        vehicle.input.throttle = 1.0;
        game.step().unwrap();
    }
}

#[test]
fn its_engine_wears_until_it_fails_and_is_saved_so() {
    let dir = parts("worn");
    let mut game = app(&dir, SCENE).into_simulation().unwrap();
    drive(&mut game, 400);
    let car = named(game.world(), "Car");
    let world = game.world();
    let data = *world.get::<AssemblyData>(car).unwrap();
    assert_eq!((data.failed, data.wear), (1, 1.0));
    // A failed engine gives nothing.
    let engine = *world.get::<EngineModelData>(car).unwrap();
    assert!(engine.torque <= 0.0 && engine.heat > 20.0, "{engine:?}");

    let saved = capture_scene(world);
    let text = saved.to_ron();
    assert!(
        !text.contains("Bolt"),
        "its parts are the assembly's: {text}"
    );
    let mut back = app(&dir, &text).into_simulation().unwrap();
    run(&mut back, 3);
    let world = back.world();
    let car = named(world, "Car");
    let again = *world.get::<AssemblyData>(car).unwrap();
    assert_eq!((again.failed, again.wear), (1, 1.0));
    assert_eq!(models(world).len(), 2);
    let mass = world.resource::<Physics>().unwrap().mass(car).unwrap();
    assert!((mass - 960.0).abs() < 0.1, "{mass}");
}

#[test]
fn without_its_rule_nothing_wears() {
    let dir = parts("rule");
    let mut game = app(&dir, SCENE).into_simulation().unwrap();
    run(&mut game, 1);
    let car = named(game.world(), "Car");
    let before = game.world().get::<AssemblyData>(car).unwrap().wear;
    ackee_ecs::set_rule_enabled(game.world_mut(), "parts.wear", false).unwrap();
    drive(&mut game, 400);
    let data = *game.world().get::<AssemblyData>(car).unwrap();
    assert_eq!((data.failed, data.wear), (0, before));
    assert!(game.world().get::<EngineModelData>(car).unwrap().torque > 50.0);
}

fn picture(dir: &Path, livery: &str) -> Option<ImageData> {
    let scene = format!(
        r#"(entities: [
            (name: Some("Camera"), transform: (translation: (0.0, 0.0, 3.0)), camera: Some(())),
            (name: Some("Sun"), transform: (rotation: (-20.0, 20.0, 0.0)),
             directional_light: Some((intensity: 1.0))),
            (name: Some("Shell"), mesh: Some(Sphere), {livery}),
            (name: Some("Other"), transform: (translation: (1.2, 0.0, 0.0)), mesh: Some(Sphere)),
        ])"#
    );
    match app(dir, &scene).run_headless(160, 120, 4) {
        Ok(image) => Some(image),
        Err(EngineError::Render(RenderError::NoAdapter(error)))
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

/// The colour in the middle of the shell, and of the other ball.
fn seen(image: &ImageData) -> [[u8; 3]; 2] {
    let at = |x: usize| {
        let i = (60 * 160 + x) * 4;
        [image.rgba8[i], image.rgba8[i + 1], image.rgba8[i + 2]]
    };
    [at(80), at(125)]
}

#[test]
fn the_picture_shows_a_livery() {
    let dir = support::scratch("assemblies", "livery");
    let Some(plain) = picture(&dir, "") else {
        return;
    };
    let red = r#"livery: Some((size: 256, paint: (color: (0.8, 0.02, 0.02)), layers: []))"#;
    let red = picture(&dir, red).unwrap();
    let disc = r#"livery: Some((size: 256, paint: (color: (0.8, 0.02, 0.02)), layers: [
        (shape: Disc, color: (0.02, 0.02, 0.8, 1.0), size: (0.4, 0.4, 2.0))]))"#;
    let disc = picture(&dir, disc).unwrap();
    let [_, other] = seen(&plain);
    let [[r, g, b], same] = seen(&red);
    assert!(r > 100 && r / 2 > g && r / 2 > b, "{r} {g} {b}");
    assert_eq!(other, same, "the ball beside it shares its material");
    let [[r, _, b], _] = seen(&disc);
    assert!(b > 100 && b / 2 > r, "{r} {b}");
}

#[test]
fn a_livery_is_saved() {
    let dir = support::scratch("assemblies", "saved");
    let scene = r#"(entities: [(name: Some("Shell"), mesh: Some(Sphere),
        livery: Some((size: 256, paint: (roughness: 0.2), slots: [0])))])"#;
    let mut game = app(&dir, scene).into_simulation().unwrap();
    run(&mut game, 2);
    let shell = named(game.world(), "Shell");
    let text = capture_scene(game.world()).to_ron();
    let mut back = app(&dir, &text).into_simulation().unwrap();
    run(&mut back, 1);
    let again = named(back.world(), "Shell");
    assert_eq!(
        game.world().get::<Livery>(shell).unwrap().desc,
        back.world().get::<Livery>(again).unwrap().desc
    );
}
