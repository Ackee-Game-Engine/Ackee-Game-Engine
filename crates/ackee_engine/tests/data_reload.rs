//! Phase 26: a data component's layout changes under a running game. The module is swapped on
//! disk mid-game and reloaded between frames, as the scripts system's hot reload does: a field
//! is added, one moved, one retyped, a type and a system removed. The entities and their other
//! fields stay, and the game keeps running on the new systems.

mod support;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;

fn variant(variant: &str) -> std::path::PathBuf {
    support::rust_module_variant_env("data_rust", "ACKEE_DATA_VARIANT", variant)
}

#[test]
fn a_data_layout_changes_under_a_running_game() {
    let dir = support::scratch("data_reload", "running");
    let mut entities = String::from(r#"(name: Some("Camera"), camera: Some(())),"#);
    for i in 0..50 {
        entities.push_str(&format!(
            r#"(name: Some("Agent{i}"), components: [(type: "data_rust.Health", properties: {{"hp": {i}.0}}), (type: "data_rust.Spawner", properties: {{"remaining": 0}}), (type: "data_rust.Velocity", properties: {{"value": [1.0, 0.0, 0.0]}})]),"#
        ));
    }
    std::fs::write(dir.join("level.ron"), format!("(entities: [{entities}])")).unwrap();
    // The module the game loads is a copy, replaced as a rebuild would replace it.
    let module = dir.join(format!(
        "{}data_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    std::fs::copy(variant("a"), &module).unwrap();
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
    let mut sim = app.into_simulation().unwrap();
    for _ in 0..10 {
        sim.step().unwrap();
    }
    let agents: Vec<Entity> = (0..50)
        .map(|i| support::named(sim.world(), &format!("Agent{i}")))
        .collect();
    let hp = |sim: &ackee_engine::Simulation, e: Entity| match sim
        .world()
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(sim.world(), e, "data_rust.Health", "hp")
    {
        Some(PropertyValue::F32(v)) => v,
        other => panic!("{other:?}"),
    };
    let before: Vec<f32> = agents.iter().map(|&e| hp(&sim, e)).collect();
    let x_before = sim
        .world()
        .get::<Transform>(agents[0])
        .unwrap()
        .translation
        .x;

    std::fs::copy(variant("b"), &module).unwrap();
    let report = sim
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            let id = host
                .modules()
                .find(|(_, m)| m.name == "data_rust")
                .unwrap()
                .0;
            host.reload_module(world, id)
        })
        .unwrap();
    assert_eq!(
        report.data_migrated, 100,
        "Health's and Spawner's values moved; Velocity's layout did not change"
    );
    assert!(
        report
            .fields_added
            .contains(&"data_rust.Health.armour".to_owned()),
        "{report:?}"
    );
    assert!(
        report
            .fields_added
            .contains(&"data_rust.Spawner.remaining".to_owned()),
        "a retyped field takes its default and is reported: {report:?}"
    );

    // Same entities, `hp` kept by name, `armour` at its default; and the game runs on.
    for (i, &e) in agents.iter().enumerate() {
        assert!(sim.world().is_alive(e));
        assert_eq!(hp(&sim, e), before[i], "agent {i}'s hp");
    }
    let host = sim.world().resource::<ScriptHost>().unwrap();
    assert_eq!(
        host.get_property(sim.world(), agents[3], "data_rust.Health", "armour"),
        Some(PropertyValue::F32(5.0))
    );
    assert_eq!(
        host.get_property(sim.world(), agents[3], "data_rust.Spawner", "remaining"),
        Some(PropertyValue::F32(0.0))
    );
    for _ in 0..10 {
        sim.step().unwrap();
    }
    let x_after = sim
        .world()
        .get::<Transform>(agents[0])
        .unwrap()
        .translation
        .x;
    assert!(
        x_after > x_before,
        "the reloaded `integrate` still moves the agents: {x_before} -> {x_after}"
    );
    assert!(hp(&sim, agents[10]) < before[10], "and `decay` still runs");
    let text = sim.describe_schedule();
    assert!(
        !text.contains("data_rust.expire"),
        "the removed system left the schedule"
    );
    assert!(text.contains("data_rust.decay"));
}
