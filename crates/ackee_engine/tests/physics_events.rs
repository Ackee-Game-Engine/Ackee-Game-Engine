//! Physics events reach the event registry: collision, trigger, contact force and broken
//! joint events published after each fixed step, on both entities involved.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ackee_engine::game::{GameAssets, GamePlugin, PHYSICS_EVENTS};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_engine::script_host::ScriptEvent;

/// A crate falls through a trigger zone onto the floor (hard enough for a force event), and a
/// lamp hangs from a joint too weak to hold it.
const SCENE: &str = r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (name: Some("Zone"), transform: (translation: (0.0, 3.0, 0.0)), collider: Some((shape: Cuboid(half_extents: (2.0, 0.5, 2.0)), sensor: true))),
    (name: Some("Crate"), transform: (translation: (0.0, 6.0, 0.0)), rigid_body: Some(()),
     collider: Some((force_event_threshold: Some(50.0)))),
    (name: Some("Lamp"), transform: (translation: (8.0, 6.0, 0.0)), rigid_body: Some(()), collider: Some(()),
     joint: Some((break_force: Some(1.0)))),
])"#;

#[test]
fn physics_events_are_published_to_the_registry() {
    let dir = std::env::temp_dir().join("ackee-physics-events-test");
    std::fs::create_dir_all(&dir).unwrap();
    let scene = dir.join("level.ron");
    std::fs::write(&scene, SCENE).unwrap();

    let mut app = App::new();
    app.set_fixed_delta(Some(Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let seen: Arc<Mutex<Vec<ScriptEvent>>> = Arc::default();
    {
        let host = app.world_mut().resource_mut::<ScriptHost>().unwrap();
        for name in [
            "CollisionBegin",
            "CollisionEnd",
            "TriggerEnter",
            "TriggerExit",
            "ContactForce",
            "JointBroken",
        ] {
            let seen = seen.clone();
            host.subscribe(name, move |event| seen.lock().unwrap().push(event.clone()));
        }
    }
    let world = app.run_simulation(120).unwrap();
    let find = |name: &str| {
        world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap()
    };
    let (floor, zone, crate_, lamp) = (find("Floor"), find("Zone"), find("Crate"), find("Lamp"));
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|e| e.component == PHYSICS_EVENTS));
    let count = |entity: Entity, name: &str, other: Entity| {
        seen.iter()
            .filter(|e| {
                e.entity == entity
                    && e.name == name
                    && e.args.first() == Some(&PropertyValue::Entity(other.to_bits()))
            })
            .count()
    };

    // Through the zone: enter and exit, seen from both sides.
    for (entity, other) in [(crate_, zone), (zone, crate_)] {
        assert_eq!(count(entity, "TriggerEnter", other), 1, "{seen:#?}");
        assert_eq!(count(entity, "TriggerExit", other), 1);
    }
    // Onto the floor: one collision begin each way, no end while it rests there.
    assert_eq!(count(crate_, "CollisionBegin", floor), 1);
    assert_eq!(count(floor, "CollisionBegin", crate_), 1);
    assert_eq!(count(crate_, "CollisionEnd", floor), 0);
    // The landing is a hard hit; the forces on each side are opposite.
    let force_on = |entity: Entity| {
        seen.iter()
            .find(|e| e.entity == entity && e.name == "ContactForce")
            .map(|e| (e.args[1].clone(), e.args[2].clone()))
            .unwrap()
    };
    let (PropertyValue::F32(magnitude), PropertyValue::Vec3(on_crate)) = force_on(crate_) else {
        panic!("ContactForce(other, magnitude, force)");
    };
    let (_, PropertyValue::Vec3(on_floor)) = force_on(floor) else {
        panic!();
    };
    assert!(magnitude > 50.0, "{magnitude}");
    assert_eq!(on_floor, [-on_crate[0], -on_crate[1], -on_crate[2]]);
    // The lamp's joint (to the world) broke once.
    assert_eq!(
        seen.iter()
            .filter(|e| e.name == "JointBroken")
            .map(|e| (e.entity, e.args.clone()))
            .collect::<Vec<_>>(),
        [(lamp, vec![PropertyValue::Entity(0)])]
    );
}
