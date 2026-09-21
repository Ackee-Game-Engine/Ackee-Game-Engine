//! Scene colliders: mesh shapes from glTF files, physics material files and compound bodies,
//! from loose files and from a cooked pack (with its precomputed convex hull).

mod support;

use std::path::Path;
use std::time::Duration;

use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
use ackee_engine::game::spawn_scene;
use ackee_engine::physics::{Collider, ColliderMesh, CombineRule, Physics};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::hierarchy::world_transform;
use ackee_engine::vfs;

const LEVEL: &str = r#"(entities: [
    // A unit cube stretched into a 20 m slab: a triangle mesh scaled with the entity.
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0), scale: (20.0, 1.0, 20.0)),
     collider: Some((shape: TriMesh(mesh: "models/cube.gltf"), material: Some("ice.physmat.ron")))),
    (name: Some("Rock"), transform: (translation: (-3.0, 3.0, 0.0)), rigid_body: Some(()),
     collider: Some((shape: ConvexHull(mesh: "models/cube.gltf"), density: 2.0))),
    (name: Some("Cart"), transform: (translation: (3.0, 2.0, 0.0)), rigid_body: Some(()),
     children: [
        (name: Some("Left wheel"), transform: (translation: (-1.0, 0.0, 0.0)), collider: Some((shape: Cylinder(half_height: 0.5, radius: 0.5)))),
        (name: Some("Right wheel"), transform: (translation: (1.0, 0.0, 0.0)), collider: Some((shape: Cylinder(half_height: 0.5, radius: 0.5)))),
     ]),
])"#;

const ICE: &str = "(friction: 0.05, restitution: 0.1, friction_combine: Min)";

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// Spawns the level from `root` and simulates it for two seconds. Returns where the rock and
/// the cart's wheels ended up.
fn simulate(root: &Path) -> (World, Physics) {
    let text = vfs::read_to_string(root.join("level.ron")).unwrap();
    let scene = SceneFile::parse(&text, &root.join("level.ron")).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, root).unwrap();
    let mut physics = Physics::default();
    for _ in 0..120 {
        physics.step(&mut world, Duration::from_micros(16_667));
    }
    (world, physics)
}

fn check(world: &World, physics: &Physics) {
    let floor = find(world, "Floor");
    let collider = &world.get::<Collider>(floor).unwrap().0;
    assert_eq!(
        (collider.friction, collider.friction_combine),
        (0.05, CombineRule::Min),
        "the material file's values"
    );
    let triangles = &world.get::<ColliderMesh>(floor).unwrap().0;
    assert_eq!(triangles.indices.len(), 12, "a cube's triangles");

    let rock = find(world, "Rock");
    assert_eq!(world.get::<ColliderMesh>(rock).unwrap().0.vertices.len(), 8);
    let y = world_transform(world, rock).unwrap().translation.y;
    assert!((y - 0.5).abs() < 0.02, "the rock rests on the floor: {y}");
    assert!((physics.mass(rock).unwrap() - 2.0).abs() < 1e-3);

    let cart = find(world, "Cart");
    assert_eq!(physics.body_count(), 3, "floor, rock and one cart body");
    assert_eq!(physics.body_entity(find(world, "Left wheel")), Some(cart));
    let y = world_transform(world, cart).unwrap().translation.y;
    assert!((y - 0.5).abs() < 0.02, "the cart stands on its wheels: {y}");
}

#[test]
fn mesh_colliders_materials_and_compound_bodies_load_loose_and_packed() {
    let scratch = support::scratch("colliders", "scene");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    std::fs::copy(
        support::root().join("samples/demo_assets/models/cube.gltf"),
        assets.join("models/cube.gltf"),
    )
    .unwrap();
    std::fs::write(assets.join("level.ron"), LEVEL).unwrap();
    std::fs::write(assets.join("ice.physmat.ron"), ICE).unwrap();

    let (world, physics) = simulate(&assets);
    check(&world, &physics);
    let loose = world_transform(&world, find(&world, "Rock")).unwrap();

    let pack = scratch.join("game.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            input: None,
            compress_textures: false,
            cache: None,
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    assert_eq!(report.count(CookKind::ConvexHull), 1);
    assert_eq!(report.count(CookKind::PhysicsMaterial), 1);
    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    assert!(
        vfs::read_packed(mounted.join("models/cube.gltf.hull")).is_some(),
        "the hull is cooked next to the model"
    );
    let (world, physics) = simulate(&mounted);
    check(&world, &physics);
    assert_eq!(
        world_transform(&world, find(&world, "Rock")).unwrap(),
        loose,
        "the cooked hull simulates exactly like the one built at load time"
    );

    // A missing physics material or mesh fails the cook.
    std::fs::write(
        assets.join("level.ron"),
        LEVEL.replace("ice.physmat.ron", "missing.physmat.ron"),
    )
    .unwrap();
    let error = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            input: None,
            compress_textures: false,
            cache: None,
            ..Default::default()
        },
        &scratch.join("broken.ackpak"),
    )
    .unwrap_err();
    assert!(error.contains("missing.physmat.ron"), "{error}");
}
