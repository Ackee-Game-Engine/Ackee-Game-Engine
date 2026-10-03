//! A script despawn runs the engine's cleanup for every entity it despawns, children first
//! (Phase 30a): before it, materials, terrain, foliage and grooms of script-despawned entities
//! were never given back.

use std::sync::Mutex;

use ackee_ecs::{Entity, World};
use ackee_scene::Transform;
use ackee_scene::hierarchy::set_parent;
use ackee_script_host::ScriptHost;

static RELEASED: Mutex<Vec<Entity>> = Mutex::new(Vec::new());

fn record(world: &mut World, entity: Entity) {
    assert!(
        world.is_alive(entity),
        "cleanup runs before the entity goes"
    );
    RELEASED.lock().unwrap().push(entity);
}

#[test]
fn a_script_despawn_releases_each_entity_children_first() {
    let mut world = World::new();
    let parent = world.spawn_bundle(Transform::default());
    let child = world.spawn_bundle(Transform::default());
    let grandchild = world.spawn_bundle(Transform::default());
    set_parent(&mut world, child, Some(parent), false).unwrap();
    set_parent(&mut world, grandchild, Some(child), false).unwrap();
    let other = world.spawn_bundle(Transform::default());

    let mut host = ScriptHost::new();
    // Without a cleanup, nothing is called: a host the engine did not set up.
    assert!(host.despawn(&mut world, other));
    assert!(RELEASED.lock().unwrap().is_empty());

    host.set_despawn_cleanup(Some(record));
    assert!(host.despawn(&mut world, parent));
    assert_eq!(*RELEASED.lock().unwrap(), [grandchild, child, parent]);
    for entity in [parent, child, grandchild] {
        assert!(!world.is_alive(entity));
    }
}
