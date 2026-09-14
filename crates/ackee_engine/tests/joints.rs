//! Joints from scene files: a small rope bridge whose planks name each other by scene id,
//! spawned in any order.

use std::path::Path;
use std::time::Duration;

use ackee_engine::game::spawn_scene;
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::hierarchy::world_transform;

/// Four planks between two posts; each plank hangs from the one before it (the first from the
/// left post). The last is also tied to the right post by a second joint, on a collider-only
/// child that is part of its body. The planks come before the posts in the file, so their
/// joints wait for entities spawned later.
const BRIDGE: &str = r#"(entities: [
    (id: Some(11), name: Some("Plank 1"), transform: (translation: (-1.5, 5.0, 0.0)), rigid_body: Some(()),
     collider: Some((shape: Cuboid(half_extents: (0.45, 0.05, 0.5)))),
     joint: Some((other: Some(1), kind: Revolute(limits: None), anchor: (-0.5, 0.0, 0.0), axis: (0.0, 0.0, 1.0)))),
    (id: Some(12), name: Some("Plank 2"), transform: (translation: (-0.5, 5.0, 0.0)), rigid_body: Some(()),
     collider: Some((shape: Cuboid(half_extents: (0.45, 0.05, 0.5)))),
     joint: Some((other: Some(11), kind: Revolute(limits: None), anchor: (-0.5, 0.0, 0.0), axis: (0.0, 0.0, 1.0)))),
    (id: Some(13), name: Some("Plank 3"), transform: (translation: (0.5, 5.0, 0.0)), rigid_body: Some(()),
     collider: Some((shape: Cuboid(half_extents: (0.45, 0.05, 0.5)))),
     joint: Some((other: Some(12), kind: Revolute(limits: None), anchor: (-0.5, 0.0, 0.0), axis: (0.0, 0.0, 1.0)))),
    (id: Some(14), name: Some("Plank 4"), transform: (translation: (1.5, 5.0, 0.0)), rigid_body: Some(()),
     collider: Some((shape: Cuboid(half_extents: (0.45, 0.05, 0.5)))),
     joint: Some((other: Some(13), kind: Revolute(limits: None), anchor: (-0.5, 0.0, 0.0), axis: (0.0, 0.0, 1.0))),
     children: [
        (name: Some("Tie"), transform: (translation: (0.5, 0.0, 0.0)),
         collider: Some((shape: Ball(radius: 0.05), sensor: true)),
         joint: Some((other: Some(2), kind: Rope(max: 0.01)))),
     ]),
    (id: Some(1), name: Some("Left post"), transform: (translation: (-2.0, 5.0, 0.0)), collider: Some((shape: Cuboid(half_extents: (0.05, 0.05, 0.05))))),
    (id: Some(2), name: Some("Right post"), transform: (translation: (2.0, 5.0, 0.0)), collider: Some((shape: Cuboid(half_extents: (0.05, 0.05, 0.05))))),
])"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

#[test]
fn scene_joints_resolve_scene_ids_and_hold_a_bridge() {
    let scene = SceneFile::parse(BRIDGE, Path::new("bridge.ron")).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    let mut physics = Physics::default();
    for _ in 0..240 {
        physics.step(&mut world, Duration::from_micros(16_667));
    }
    for plank in ["Plank 1", "Plank 2", "Plank 3", "Plank 4", "Tie"] {
        assert!(physics.has_joint(find(&world, plank)), "{plank} is joined");
    }
    // The bridge sags between its posts but hangs on to both.
    let middle = world_transform(&world, find(&world, "Plank 2"))
        .unwrap()
        .translation;
    assert!(middle.y < 5.0 && middle.y > 3.5, "sags: {middle}");
    let tie = world_transform(&world, find(&world, "Tie"))
        .unwrap()
        .translation;
    assert!(
        tie.distance(Vec3::new(2.0, 5.0, 0.0)) < 0.05,
        "tied to the right post: {tie}"
    );
}
