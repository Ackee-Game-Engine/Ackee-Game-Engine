//! Scenes with nested children: spawning, the schedule, saving and despawning.

use std::path::Path;
use std::time::Duration;

use ackee_engine::game::{GameAssets, GamePlugin, capture_scene, despawn_entity, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::hierarchy::{children, parent, world_transform};

const SCENE: &str = r#"(entities: [
    (
        name: Some("Cart"),
        transform: (translation: (10.0, 0.0, 0.0)),
        children: [
            (
                name: Some("Wheel"),
                transform: (translation: (1.0, 0.0, 0.0)),
                children: [(name: Some("Hubcap"), transform: (translation: (0.0, 0.0, 0.5)))],
            ),
            (name: Some("Seat"), transform: (translation: (0.0, 1.0, 0.0))),
        ],
    ),
    (name: Some("Loner"), transform: (translation: (0.0, 3.0, 0.0))),
])"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

#[test]
fn nested_scenes_spawn_save_and_despawn_as_trees() {
    let scene = SceneFile::parse(SCENE, Path::new("cart.ron")).unwrap();
    let mut world = World::new();
    let roots = spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    assert_eq!(roots.len(), 2, "only top-level entities are returned");

    let (cart, wheel, hubcap, seat, loner) = (
        find(&world, "Cart"),
        find(&world, "Wheel"),
        find(&world, "Hubcap"),
        find(&world, "Seat"),
        find(&world, "Loner"),
    );
    assert_eq!(children(&world, cart), &[wheel, seat]);
    assert_eq!(parent(&world, hubcap), Some(wheel));
    assert_eq!(
        world_transform(&world, hubcap).unwrap().translation,
        Vec3::new(11.0, 0.0, 0.5)
    );
    assert!(
        !world.has::<GlobalTransform>(loner),
        "entities outside hierarchies are unchanged"
    );

    let saved = capture_scene(&world);
    assert_eq!(saved.entities.len(), 2);
    assert_eq!(saved.entities[0].children.len(), 2);
    assert_eq!(
        saved.entities[0].children[0].children[0].name.as_deref(),
        Some("Hubcap")
    );
    assert_eq!(
        saved.entities[0].children[1].transform.translation,
        [0.0, 1.0, 0.0],
        "children save local transforms"
    );

    assert!(despawn_entity(&mut world, cart));
    for e in [cart, wheel, hubcap, seat] {
        assert!(!world.is_alive(e));
    }
    assert!(world.is_alive(loner));
}

#[test]
fn the_game_schedule_propagates_transforms_and_steps_fixed_time() {
    let dir = std::env::temp_dir().join("ackee-hierarchy-test");
    std::fs::create_dir_all(&dir).unwrap();
    let scene_path = dir.join("cart.ron");
    std::fs::write(&scene_path, SCENE).unwrap();

    let mut app = App::new();
    app.set_fixed_delta(Some(Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: scene_path,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.add_system(|world| {
        let cart = find(world, "Cart");
        world.get_mut::<Transform>(cart).unwrap().translation.x += 1.0;
    });
    let world = app.run_simulation(30).unwrap();

    assert_eq!(world.resource::<FixedTime>().unwrap().tick(), 30);
    let hubcap = find(&world, "Hubcap");
    assert_eq!(
        world.get::<GlobalTransform>(hubcap).unwrap().0.translation,
        Vec3::new(41.0, 0.0, 0.5),
        "post-update propagation sees this frame's movement"
    );
}
