//! Phase 26 in the engine: a module's data components and systems in a running game, through
//! the engine's own schedule.
//!
//! - the systems appear in the schedule's description with what they declared, in the layers
//!   their access allows, after the behaviours unless ordered otherwise;
//! - a system moving `Transform`s makes the same world as a behaviour moving one through the
//!   transform calls;
//! - data components and a module resource come from a scene and a prefab, and round-trip
//!   through a save;
//! - the run is the same at one thread and at four.

mod support;

use std::path::Path;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::EngineRequests;
use ackee_engine::schedule::Stage;

fn scene(dir: &Path, crowd: usize) -> String {
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("prefabs/healer.ron"),
        r#"(name: Some("Healer"), components: [(type: "data_rust.Health", properties: {"hp": 33.0})])"#,
    )
    .unwrap();
    let mut entities = String::from(
        r#"(name: Some("Camera"), camera: Some(())),
        (name: Some("Mover"), components: [(type: "data_rust.Velocity", properties: {"value": [2.0, 0.0, 0.5]})]),
        (name: Some("Walker"), components: [(type: "data_rust.Walker", properties: {"velocity": [2.0, 0.0, 0.5]})]),
        (name: Some("Spawner"), components: [(type: "Spawner", properties: {"remaining": 3})]),
        (prefab: Some("prefabs/healer.ron")),
"#,
    );
    for i in 0..crowd {
        entities.push_str(&format!(
            "(name: Some(\"Crowd{i}\"), components: [(type: \"data_rust.Health\", properties: {{\"hp\": {}.0}})]),\n",
            50 + i % 50
        ));
    }
    format!(
        r#"(
    resources: {{"data_rust.Tally": {{"spawned": 5}}, "data_rust.Totals": {{"runs": 1}}}},
    entities: [{entities}],
)"#
    )
}

fn game(name: &str, crowd: usize) -> ackee_engine::Simulation {
    let dir = support::scratch("data_systems", name);
    std::fs::write(dir.join("level.ron"), scene(&dir, crowd)).unwrap();
    let module = support::rust_module("data_rust");
    let mut app = App::new();
    app.load_module(&module).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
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

fn property(world: &World, entity: Entity, ty: &str, name: &str) -> PropertyValue {
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, ty, name)
        .unwrap_or_else(|| panic!("{ty}.{name}"))
}

fn f32_of(value: PropertyValue) -> f32 {
    match value {
        PropertyValue::F32(v) => v,
        other => panic!("{other:?}"),
    }
}

fn layer_of(layers: &[Vec<String>], label: &str) -> usize {
    layers
        .iter()
        .position(|layer| layer.iter().any(|l| l == label))
        .unwrap_or_else(|| panic!("no layer holds {label}: {layers:?}"))
}

#[test]
fn module_systems_join_the_schedule_with_what_they_declared() {
    let mut sim = game("schedule", 0);
    sim.step().unwrap();
    let text = sim.describe_schedule();
    assert!(
        text.contains("data_rust.decay [write Health, parallel]"),
        "the declaration is described:\n{text}"
    );
    assert!(
        text.contains("data_rust.count [changed Health, write data_rust.Tally]"),
        "{text}"
    );
    assert!(
        text.contains("data_rust.census [exclusive]"),
        "a main-thread system is exclusive:\n{text}"
    );

    // `count` after `decay`, as it said; both after the behaviours, by default.
    let update = sim.run_order(Stage::Update);
    let (decay, count, scripts) = (
        layer_of(&update, "data_rust.decay"),
        layer_of(&update, "data_rust.count"),
        layer_of(&update, "scripts"),
    );
    assert!(
        scripts < decay && decay < count,
        "scripts {scripts}, decay {decay}, count {count}"
    );
    let fixed = sim.run_order(Stage::FixedUpdate);
    assert!(layer_of(&fixed, "scripts fixed") < layer_of(&fixed, "data_rust.integrate"));
    // Where the behaviours' fixed ticks run: before the physics step, not at the stage's end.
    assert!(
        layer_of(&fixed, "data_rust.integrate") < layer_of(&fixed, "physics"),
        "a fixed-update system nothing orders runs before physics: {fixed:?}"
    );
    // `decay` touches only `Health` (and reads the host and the time), so the systems that
    // write neither share its layer: it is not a barrier.
    assert!(
        update[decay].len() > 1,
        "decay runs beside other systems: {:?}",
        update[decay]
    );
}

#[test]
fn a_system_moving_transforms_makes_the_world_a_behaviour_makes() {
    let mut sim = game("transforms", 0);
    // A behaviour's fixed ticks start the frame after its `on_begin_play`, where a system runs
    // from the first step: start both from the same place once both are running.
    sim.step().unwrap();
    for name in ["Mover", "Walker"] {
        let entity = support::named(sim.world(), name);
        *sim.world_mut().get_mut::<Transform>(entity).unwrap() = Transform::default();
    }
    for _ in 0..30 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let (mover, walker) = (
        support::named(world, "Mover"),
        support::named(world, "Walker"),
    );
    let moved = *world.get::<Transform>(mover).unwrap();
    let walked = *world.get::<Transform>(walker).unwrap();
    assert!(moved.translation.x > 0.5, "it moved: {moved:?}");
    assert_eq!(
        moved, walked,
        "the system and the behaviour agree to the bit"
    );
    assert_eq!(
        world.get::<GlobalTransform>(mover).map(|g| g.0),
        world.get::<GlobalTransform>(walker).map(|g| g.0),
        "and so does the propagation"
    );
}

#[test]
fn data_and_resources_come_from_scenes_and_prefabs_and_survive_a_save() {
    let mut sim = game("saves", 0);
    sim.step().unwrap();
    let healer = support::named(sim.world(), "Healer");
    // From the prefab, run down by one frame of `decay`.
    let hp = f32_of(property(sim.world(), healer, "data_rust.Health", "hp"));
    assert!(hp > 32.0 && hp <= 33.0, "{hp}");
    // The scene set the resource; the spawner's first child counts two more.
    let tally = |world: &World| {
        world
            .resource::<ScriptHost>()
            .unwrap()
            .resource_properties(world, "data_rust.Tally")
    };
    assert_eq!(tally(sim.world())[1].1, PropertyValue::U32(7));

    // A data component added at run time, then a save.
    let mover = support::named(sim.world(), "Mover");
    sim.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, mover, "data_rust.Target").unwrap();
            host.set_property(
                world,
                mover,
                "data_rust.Target",
                "entity",
                PropertyValue::Entity(healer.to_bits()),
            )
            .unwrap();
            host.set_property(
                world,
                healer,
                "data_rust.Health",
                "hp",
                PropertyValue::F32(12.0),
            )
            .unwrap();
            host.set_resource_property(
                world,
                "data_rust.Tally",
                "changed",
                PropertyValue::U32(4242),
            )
            .unwrap();
        });
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .save = Some("slot".into());
    sim.step().unwrap();
    let saved_hp = f32_of(property(sim.world(), healer, "data_rust.Health", "hp"));

    // Change everything, then load.
    sim.world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            world.remove_by_id(mover, host.component_id("data_rust.Target").unwrap());
            host.set_resource_property(world, "data_rust.Tally", "changed", PropertyValue::U32(0))
                .unwrap();
        });
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load = Some("slot".into());
    sim.step().unwrap();

    let world = sim.world();
    let (mover, healer) = (
        support::named(world, "Mover"),
        support::named(world, "Healer"),
    );
    let hp = f32_of(property(world, healer, "data_rust.Health", "hp"));
    assert!(
        (saved_hp - hp).abs() < 0.1,
        "the save's hp ({saved_hp}) came back, less a frame: {hp}"
    );
    match property(world, mover, "data_rust.Target", "entity") {
        PropertyValue::Entity(bits) => {
            assert_eq!(Entity::from_bits(bits), healer, "re-linked by scene id")
        }
        other => panic!("{other:?}"),
    }
    let changed = tally(world)[0].1.clone();
    assert!(
        matches!(changed, PropertyValue::U32(n) if n >= 4242),
        "the resource came back from the save: {changed:?}"
    );
}

/// Phase 87d on Phase 26: a scene change resets a module resource to its defaults unless it is
/// persistent; a later scene's `resources` map does not overwrite a persistent one, and a save
/// sets it. Persistent values named `Resource.field` are that resource's fields.
#[test]
fn persistent_resources_survive_a_scene_change() {
    use ackee_engine::game_rules::{PersistentValue, forget, persist, persisted};
    let mut sim = game("persistent", 0);
    let dir = sim.world().resource::<GameAssets>().unwrap().root.clone();
    std::fs::write(
        dir.join("next.ron"),
        r#"(
    resources: {"data_rust.Tally": {"spawned": 1}, "data_rust.Totals": {"best": 99, "runs": 99}},
    entities: [(name: Some("Camera"), camera: Some(()))],
)"#,
    )
    .unwrap();
    sim.step().unwrap();
    let field = |world: &World, resource: &str, field: &str| {
        world
            .resource::<ScriptHost>()
            .unwrap()
            .resource_properties(world, resource)
            .into_iter()
            .find(|(n, _)| n == field)
            .unwrap()
            .1
    };
    assert_eq!(
        field(sim.world(), "data_rust.Totals", "runs"),
        PropertyValue::U32(1)
    );

    // The named values reach the resource's fields, by short or full name.
    let world = sim.world_mut();
    persist(world, "Totals.best", PersistentValue::Int(7));
    assert_eq!(
        field(world, "data_rust.Totals", "best"),
        PropertyValue::U32(7)
    );
    assert_eq!(
        persisted(world, "data_rust.Totals.best"),
        Some(PersistentValue::Int(7))
    );
    assert!(!forget(world, "Totals.best"), "a field is always there");
    persist(world, "plain", PersistentValue::Int(1));
    assert_eq!(persisted(world, "plain"), Some(PersistentValue::Int(1)));
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.set_resource_property(
                world,
                "data_rust.Tally",
                "changed",
                PropertyValue::U32(4242),
            )
        })
        .unwrap();

    // A scene change: `Tally` starts again from its defaults and the new scene's map; `Totals`
    // keeps what it had, whatever the new scene's map says.
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load_scene = Some("next.ron".into());
    sim.step().unwrap();
    let world = sim.world();
    // Reset from 4242; what `count` adds after is the first scene's spawned children, which
    // were made at run time and so are not the scene's to clear.
    let changed = field(world, "data_rust.Tally", "changed");
    assert!(
        matches!(changed, PropertyValue::U32(n) if n < 100),
        "reset to its defaults: {changed:?}"
    );
    assert_eq!(
        field(world, "data_rust.Tally", "spawned"),
        PropertyValue::U32(1)
    );
    assert_eq!(
        field(world, "data_rust.Totals", "best"),
        PropertyValue::U32(7)
    );
    assert_eq!(
        field(world, "data_rust.Totals", "runs"),
        PropertyValue::U32(1)
    );
    assert_eq!(persisted(world, "plain"), Some(PersistentValue::Int(1)));

    // A save sets it, persistent or not.
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .save = Some("slot".into());
    sim.step().unwrap();
    persist(sim.world_mut(), "Totals.best", PersistentValue::Int(50));
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load = Some("slot".into());
    sim.step().unwrap();
    assert_eq!(
        field(sim.world(), "data_rust.Totals", "best"),
        PropertyValue::U32(7)
    );
}

/// A hash of every `Health` and every entity's existence after a run.
fn crowd_run() -> String {
    let mut sim = game("threads", 4000);
    for _ in 0..40 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let host = world.resource::<ScriptHost>().unwrap();
    let health = host.component_id("data_rust.Health").unwrap();
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut entities = world.entities_with(health);
    entities.sort_by_key(|e| e.to_bits());
    for entity in &entities {
        let hp = f32_of(property(world, *entity, "data_rust.Health", "hp"));
        for byte in entity
            .to_bits()
            .to_le_bytes()
            .into_iter()
            .chain(hp.to_bits().to_le_bytes())
        {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    format!("{} {hash:016x}", entities.len())
}

#[test]
fn a_parallel_system_is_the_same_at_one_thread_and_four() {
    let first = crowd_run();
    if std::env::var_os("ACKEE_DATA_CHILD").is_some() {
        println!("DATA {first}");
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "a_parallel_system_is_the_same_at_one_thread_and_four",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_DATA_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("DATA "))
            .unwrap_or_else(|| panic!("no run with {threads} threads:\n{text}"));
        assert_eq!(
            line.trim_start_matches("DATA ").trim(),
            first.trim(),
            "with ACKEE_THREADS={threads}"
        );
    }
}

/// ADR 0159: a scene's rules file runs while the scene is loaded, is read again when it changes,
/// comes back with a save, and goes with the scene. Rules whose order goes round in a circle lose
/// their order, not the game.
#[test]
fn a_scenes_rules_file_runs_reloads_saves_and_goes_with_it() {
    let mut sim = game("rules_file", 0);
    let dir = sim.world().resource::<GameAssets>().unwrap().root.clone();
    let rules = |amount: u32, more: &str| {
        format!(
            "(rules: [(name: \"beat\", with: [\"Pulse\"], call: \"data_rust.bump\", \
             params: {{\"amount\": {amount}}}, before: [\"rules.other\"]), {more}])"
        )
    };
    std::fs::write(
        dir.join("level.data_rules.ron"),
        rules(
            1,
            "(name: \"other\", with: [\"Pulse\"], call: \"data_rust.bump\", \
             params: {\"amount\": 10}, before: [\"rules.beat\"])",
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("ruled.ron"),
        r#"(
    rules_file: Some("level.data_rules.ron"),
    entities: [(name: Some("Camera"), camera: Some(())), (name: Some("Heart"), components: [(type: "Pulse")])],
)"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("plain.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(())), (name: Some("Heart"), components: [(type: "Pulse")])])"#,
    )
    .unwrap();
    let request = |sim: &mut ackee_engine::Simulation, set: fn(&mut EngineRequests)| {
        set(sim.world_mut().resource_mut::<EngineRequests>().unwrap());
        sim.step().unwrap();
    };
    let beats = |world: &World| match property(
        world,
        support::named(world, "Heart"),
        "data_rust.Pulse",
        "beats",
    ) {
        PropertyValue::U32(n) => n,
        other => panic!("{other:?}"),
    };
    // How much one frame adds.
    let gained = |sim: &mut ackee_engine::Simulation| {
        let before = beats(sim.world());
        sim.step().unwrap();
        beats(sim.world()) - before
    };
    let status = |world: &World| world.resource::<ScriptHost>().unwrap().data_rules();

    request(&mut sim, |r| r.load_scene = Some("ruled.ron".into()));
    assert!(status(sim.world()).iter().all(|r| r.problem.is_none()));
    sim.step().unwrap();
    assert_eq!(gained(&mut sim), 11, "both run, circle or not");

    // Each is a rule of the schedule.
    ackee_engine::ecs::set_rule_enabled(sim.world_mut(), "rules.other", false).unwrap();
    assert_eq!(gained(&mut sim), 1);

    // The file changes. One that does not read leaves the rules as they were.
    let file = dir.join("level.data_rules.ron");
    let rewrite = |text: &str, seconds: u64| {
        std::fs::write(&file, text).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
    };
    rewrite(&rules(3, "").replace(", before: [\"rules.other\"]", ""), 10);
    ackee_engine::data_rules::reload_changed(sim.world_mut());
    assert_eq!(gained(&mut sim), 3);
    rewrite("(rules: [(nme: 1)])", 20);
    ackee_engine::data_rules::reload_changed(sim.world_mut());
    assert_eq!(gained(&mut sim), 3);
    rewrite(&rules(5, "").replace(", before: [\"rules.other\"]", ""), 30);

    request(&mut sim, |r| r.save = Some("slot".into()));
    request(&mut sim, |r| r.load_scene = Some("plain.ron".into()));
    assert_eq!(gained(&mut sim), 0, "gone with its scene");
    assert!(status(sim.world()).is_empty());
    request(&mut sim, |r| r.load = Some("slot".into()));
    sim.step().unwrap();
    assert_eq!(gained(&mut sim), 5, "the save brings its scene's rules");
}
