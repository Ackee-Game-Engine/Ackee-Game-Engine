//! Stable scene ids: entity references in script properties survive scene files and saves,
//! including references to entities that come later in the file or have no authored id.

mod support;

use std::path::Path;

use ackee_engine::game::{capture_scene, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::format::{PropertyLiteral, SceneFile};
use ackee_engine::scene::ids::{RUNTIME_IDS_START, entity_for_id, scene_id_of};
use ackee_engine::scene::{EngineComponents, Name};

const INVENTORY: &str = "probe_rust.Inventory";

// The chest points at the key, which comes later in the file. "Old" has no id.
const SCENE: &str = r#"(entities: [
    (
        id: Some(2),
        name: Some("Chest"),
        components: [(type: "Inventory", properties: { "target": 3, "owner": "Chest" })],
    ),
    (name: Some("Old")),
    (id: Some(3), name: Some("Key"), children: [(id: Some(4), name: Some("Ring"))]),
])"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn target(world: &World, entity: Entity) -> Option<PropertyValue> {
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, INVENTORY, "target")
}

fn saved_target(scene: &SceneFile, name: &str) -> Option<PropertyLiteral> {
    let entity = scene
        .entities
        .iter()
        .find(|e| e.name.as_deref() == Some(name))
        .unwrap();
    entity.components[0].properties.get("target").cloned()
}

#[test]
fn entity_references_survive_scenes_and_saves() {
    let mut world = World::new();
    world.insert_resource(ScriptHost::new());
    world.insert_resource(EngineComponents::with_scene_components());
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.load_module(world, support::rust_module("probe_rust"))
        })
        .unwrap();

    let scene = SceneFile::parse(SCENE, Path::new("ids.ron")).unwrap();
    spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    let (chest, old, key, ring) = (
        find(&world, "Chest"),
        find(&world, "Old"),
        find(&world, "Key"),
        find(&world, "Ring"),
    );
    assert_eq!(scene_id_of(&world, key), Some(3));
    assert_eq!(scene_id_of(&world, ring), Some(4));
    assert_eq!(entity_for_id(&world, 2), Some(chest));
    let old_id = scene_id_of(&world, old).unwrap();
    assert!(
        old_id >= RUNTIME_IDS_START,
        "entities without an id get a runtime id"
    );
    assert_eq!(
        target(&world, chest),
        Some(PropertyValue::Entity(key.to_bits())),
        "a reference to an entity later in the scene is set once it exists"
    );

    // Saving writes ids and references them by id, including runtime ids.
    let saved = capture_scene(&world);
    assert_eq!(
        saved_target(&saved, "Chest"),
        Some(PropertyLiteral::Number(3.0))
    );
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.set_property(
                world,
                chest,
                INVENTORY,
                "target",
                PropertyValue::Entity(old.to_bits()),
            )
        })
        .unwrap();
    let saved = capture_scene(&world);
    assert_eq!(
        saved_target(&saved, "Chest"),
        Some(PropertyLiteral::Number(old_id as f64))
    );
    let text = saved.to_ron();

    // Loading the save into a cleared world restores the reference and keeps new runtime
    // ids clear of the saved ones.
    clear_scene(&mut world);
    let loaded = SceneFile::parse(&text, Path::new("save.ron")).unwrap();
    spawn_scene(&mut world, &loaded, Path::new(".")).unwrap();
    let (chest, old) = (find(&world, "Chest"), find(&world, "Old"));
    assert_eq!(scene_id_of(&world, old), Some(old_id));
    assert_eq!(
        target(&world, chest),
        Some(PropertyValue::Entity(old.to_bits()))
    );
    let extra = world.spawn();
    let extra_id = ackee_engine::scene::ids::assign_scene_id(&mut world, extra, None);
    assert!(extra_id > old_id);

    // A reference to an entity that is gone isn't saved (the component default applies),
    // and a reference to a missing id is dropped with a warning.
    ackee_engine::game::despawn_entity(&mut world, old);
    assert_eq!(saved_target(&capture_scene(&world), "Chest"), None);
    clear_scene(&mut world);
    let dangling = SCENE.replace(r#""target": 3"#, r#""target": 99"#);
    spawn_scene(
        &mut world,
        &SceneFile::parse(&dangling, Path::new("dangling.ron")).unwrap(),
        Path::new("."),
    )
    .unwrap();
    assert_eq!(
        target(&world, find(&world, "Chest")),
        Some(PropertyValue::Entity(0))
    );

    world.resource_scope::<ScriptHost, _>(|world, host| host.unload_all(world));
}
