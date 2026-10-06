//! Rooms and portals (ADR 0064) in a real headless run: a scene's `room` and `portal` sections
//! become the renderer's components, and gameplay opens and shuts a door by name, as both
//! SDKs' `set_field` do, with no ABI of its own.

use std::path::PathBuf;

use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::render::{Portal, Room};
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

/// A room, and a door in its front wall, shut.
const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), camera: Some(()), transform: (translation: (0.0, 1.6, -8.0))),
    (name: Some("Hall"), transform: (translation: (0.0, 1.5, 3.0)),
     room: Some((half_extents: (3.0, 1.5, 3.0), offset: (0.0, 0.0, 0.5)))),
    (name: Some("Front door"), transform: (translation: (0.0, 1.05, -0.1)),
     portal: Some((size: (1.0, 2.1), open: false))),
])"#;

fn run() -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/rooms")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    let mut app = App::new();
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
    app.into_simulation().expect("the scene starts")
}

fn named(sim: &Simulation, name: &str) -> Entity {
    sim.world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(entity, _)| entity)
        .unwrap()
}

#[test]
fn a_scenes_rooms_and_portals_reach_the_renderer_and_doors_open_by_name() {
    let mut sim = run();
    sim.step().unwrap();
    let hall = named(&sim, "Hall");
    let door = named(&sim, "Front door");
    assert_eq!(
        sim.world().get::<Room>(hall),
        Some(&Room {
            half_extents: Vec3::new(3.0, 1.5, 3.0),
            offset: Vec3::new(0.0, 0.0, 0.5),
        })
    );
    assert_eq!(
        sim.world().get::<Portal>(door),
        Some(&Portal {
            size: [1.0, 2.1],
            open: false,
        })
    );
    let registry = ackee_engine::engine_components::engine_components();
    assert_eq!(
        registry.get_field(sim.world(), door, "Portal", "open"),
        Some(PropertyValue::Bool(false))
    );
    registry
        .set_field(
            sim.world_mut(),
            door,
            "Portal",
            "open",
            PropertyValue::Bool(true),
        )
        .unwrap();
    assert!(sim.world().get::<Portal>(door).unwrap().open);
    // A room is not a portal: the field is refused where the component is not.
    assert!(
        registry
            .set_field(
                sim.world_mut(),
                hall,
                "Portal",
                "open",
                PropertyValue::Bool(true)
            )
            .is_err()
    );
}
