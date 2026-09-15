//! The simulation model in the engine: network ids for scene entities, the `replicated`
//! scene section, and the resources the game plugin installs from `[net]`.

use std::path::Path;

use ackee_engine::game::{GameAssets, GamePlugin, capture_scene, spawn_scene};
use ackee_engine::net::{
    ALLOCATED_IDS_START, NetConfig, NetEntityMap, NetId, NetRole, Predict, Relevancy, Replicated,
    assign_net_ids,
};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::format::{PredictDesc, RelevancyDesc, ReplicatedDesc, SceneFile};
use ackee_engine::scene::{EngineComponents, Name};

const SCENE: &str = r#"(entities: [
    (
        id: Some(5),
        name: Some("Crate"),
        replicated: Some((relevancy: Distance, distance: 30.0, priority: 2.0)),
    ),
    (
        id: Some(2),
        name: Some("Player"),
        replicated: Some((predict: Owner)),
        children: [(name: Some("Hat"))],
    ),
    (name: Some("Loose")),
])"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn net_id(world: &World, name: &str) -> NetId {
    *world.get::<NetId>(find(world, name)).expect("has a net id")
}

fn load() -> World {
    let mut world = World::new();
    world.insert_resource(ScriptHost::new());
    world.insert_resource(EngineComponents::with_scene_components());
    let scene = SceneFile::parse(SCENE, Path::new("net.ron")).unwrap();
    spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    assert_eq!(assign_net_ids(&mut world), 4);
    world
}

#[test]
fn level_entities_derive_ids_and_the_rest_are_allocated() {
    let world = load();
    assert_eq!(net_id(&world, "Crate"), NetId(5));
    assert_eq!(net_id(&world, "Player"), NetId(2));
    let hat = net_id(&world, "Hat");
    let loose = net_id(&world, "Loose");
    assert!(hat.0 >= ALLOCATED_IDS_START && loose.0 >= ALLOCATED_IDS_START);
    assert_ne!(hat, loose);

    let map = world.resource::<NetEntityMap>().unwrap();
    assert_eq!(map.len(), 4);
    assert_eq!(map.entity(&world, NetId(5)), Some(find(&world, "Crate")));
    assert_eq!(map.entity(&world, hat), Some(find(&world, "Hat")));
    assert_eq!(map.entity(&world, NetId(9)), None);

    // The same scene gives the same ids on another machine.
    let again = load();
    for name in ["Crate", "Player", "Hat", "Loose"] {
        assert_eq!(net_id(&again, name), net_id(&world, name), "{name}");
    }
}

#[test]
fn the_replicated_section_becomes_the_component_and_saves_back() {
    let world = load();
    let crate_ = world.get::<Replicated>(find(&world, "Crate")).unwrap();
    assert_eq!(crate_.relevancy, Relevancy::Distance(30.0));
    assert_eq!(crate_.priority, 2.0);
    assert!(crate_.interpolate);
    assert_eq!(crate_.predict, Predict::None);
    let player = world.get::<Replicated>(find(&world, "Player")).unwrap();
    assert_eq!(player.relevancy, Relevancy::Always);
    assert_eq!(player.predict, Predict::Owner);
    assert!(world.get::<Replicated>(find(&world, "Hat")).is_none());
    assert!(world.get::<Replicated>(find(&world, "Loose")).is_none());

    // Gameplay reads and writes it by name like any engine component.
    let components = world.resource::<EngineComponents>().unwrap();
    let registry = ackee_engine::engine_components::engine_components();
    let replicated = registry.get("Replicated").expect("registered");
    let value = (replicated.get)(&world, find(&world, "Crate")).unwrap();
    let PropertyValue::Struct(fields) = value else {
        panic!("a struct, got {value:?}");
    };
    assert!(
        fields
            .iter()
            .any(|(name, v)| name == "distance" && *v == PropertyValue::F32(30.0)),
        "{fields:?}"
    );
    assert!(components.get("Transform").is_some());

    // Saving keeps the section.
    let saved = capture_scene(&world);
    let crate_desc = saved
        .entities
        .iter()
        .find(|e| e.name.as_deref() == Some("Crate"))
        .unwrap();
    assert_eq!(
        crate_desc.replicated,
        Some(ReplicatedDesc {
            relevancy: RelevancyDesc::Distance,
            distance: 30.0,
            priority: 2.0,
            interpolate: true,
            predict: PredictDesc::None,
        })
    );
}

#[test]
fn the_game_plugin_installs_the_net_resources() {
    let dir = std::env::temp_dir().join(format!("ackee_net_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("level.ron");
    std::fs::write(&scene, SCENE).unwrap();

    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: scene.clone(),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: NetConfig {
            tick_rate: 30,
            snapshot_rate: 10,
            ..NetConfig::default()
        },
    });
    let world = app.run_simulation(2).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(world.resource::<NetRole>(), Some(&NetRole::Standalone));
    let config = world.resource::<NetConfig>().unwrap();
    assert_eq!(config.tick_rate, 30);
    assert_eq!(config.ticks_per_snapshot(), 3);
    assert_eq!(
        world.resource::<FixedTime>().unwrap().step(),
        config.tick_step(),
        "the tick rate is the fixed step"
    );
    assert_eq!(
        net_id(&world, "Crate"),
        NetId(5),
        "the game schedule assigns ids"
    );
    assert!(net_id(&world, "Hat").is_allocated());
    assert_eq!(world.resource::<NetEntityMap>().unwrap().len(), 4);
}
