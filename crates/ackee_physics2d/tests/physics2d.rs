//! Phase 58b: 2D physics behind the component model: a pile settles the same way every run
//! and after a rollback, a character walks a tilemap's outline, rays and joints work, and
//! layers keep apart what they say.

use ackee_2d::chains;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics2d::*;
use ackee_scene::Transform;

const DT: f32 = 1.0 / 60.0;

/// A floor of tiles from x 0 to 20 (row 0, one-metre cells, its top at y = 0), as the chain
/// a tilemap's outline makes.
fn floor(physics: &mut Physics2d, owner: Entity) {
    let cells: Vec<(i32, i32)> = (0..20)
        .map(|x| (x, 0))
        .chain([(10, -1), (10, -2)])
        .collect();
    let chains: Vec<Vec<[f32; 2]>> = chains::chains(cells, |_, _| true)
        .into_iter()
        .map(|c| c.into_iter().map(|[x, y]| [x as f32, y as f32]).collect())
        .collect();
    physics.set_static_chains(owner, &chains);
}

fn spawn_box(world: &mut World, x: f32, y: f32, angle: f32) -> Entity {
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(x, y, 0.0),
            rotation: Quat::from_rotation_z(angle),
            ..Default::default()
        },
        RigidBody2d(Body2dDesc::default()),
        Collider2d(Collider2dDesc {
            shape: Shape2dDesc::Box {
                half_extents: [0.25, 0.25],
            },
            ..Default::default()
        }),
    ))
}

fn pile() -> (World, Physics2d, Vec<Entity>) {
    let mut world = World::new();
    let mut physics = Physics2d::default();
    let owner = world.spawn_bundle((Transform::default(),));
    floor(&mut physics, owner);
    let boxes = (0..24)
        .map(|i| {
            spawn_box(
                &mut world,
                3.0 + (i % 6) as f32 * 0.55,
                1.0 + (i / 6) as f32 * 0.6,
                i as f32 * 0.1,
            )
        })
        .collect();
    (world, physics, boxes)
}

#[test]
fn a_pile_settles_the_same_way_every_run() {
    let run = || {
        let (mut world, mut physics, boxes) = pile();
        let mut hashes = Vec::new();
        for _ in 0..240 {
            physics.step(&mut world, DT);
            hashes.push(physics.world_hash());
        }
        let heights: Vec<f32> = boxes
            .iter()
            .map(|&b| world.get::<Transform>(b).unwrap().translation.y)
            .collect();
        (hashes, heights)
    };
    let (first, heights) = run();
    assert_eq!(first, run().0, "the same bits, step for step");
    assert!(
        heights.iter().all(|&y| y > 0.2 && y < 4.0),
        "on the floor, not through it: {heights:?}"
    );
}

#[test]
fn a_rollback_replays_to_the_same_bits() {
    let (mut world, mut physics, boxes) = pile();
    for _ in 0..60 {
        physics.step(&mut world, DT);
    }
    let snapshot = physics.snapshot(&world);
    for _ in 0..60 {
        physics.step(&mut world, DT);
    }
    let (hash, at) = (
        physics.world_hash(),
        *world.get::<Transform>(boxes[5]).unwrap(),
    );
    physics.restore(&mut world, &snapshot);
    for _ in 0..60 {
        physics.step(&mut world, DT);
    }
    assert_eq!(physics.world_hash(), hash);
    assert_eq!(*world.get::<Transform>(boxes[5]).unwrap(), at);
}

#[test]
fn a_character_walks_the_outline_and_stops_at_the_wall() {
    let mut world = World::new();
    let mut physics = Physics2d::default();
    let owner = world.spawn_bundle((Transform::default(),));
    floor(&mut physics, owner);
    let character = world.spawn_bundle((
        Transform::from_translation(Vec3::new(2.0, 1.5, 0.0)),
        RigidBody2d(Body2dDesc {
            kind: Body2dKind::Kinematic,
            ..Default::default()
        }),
        Collider2d(Collider2dDesc {
            shape: Shape2dDesc::Capsule {
                half_height: 0.3,
                radius: 0.3,
            },
            ..Default::default()
        }),
        Character2d {
            desc: Character2dDesc::default(),
            grounded: false,
        },
    ));
    // Queries see the world as of the last step, as rapier's do: the game steps every frame.
    for _ in 0..60 {
        physics.step(&mut world, DT);
        physics.move_character(&mut world, character, [0.0, -5.0 * DT], DT);
    }
    assert!(world.get::<Character2d>(character).unwrap().grounded);
    let y = world.get::<Transform>(character).unwrap().translation.y;
    assert!((y - 0.6).abs() < 0.05, "standing on the floor: {y}");
    // Walk right into the two-tile wall at x 10.
    for _ in 0..300 {
        physics.move_character(&mut world, character, [4.0 * DT, -DT], DT);
        physics.step(&mut world, DT);
    }
    let x = world.get::<Transform>(character).unwrap().translation.x;
    assert!(x < 10.0 && x > 9.0, "against the wall's left side: {x}");
}

#[test]
fn rays_hit_the_floor_and_bodies() {
    let (mut world, mut physics, boxes) = pile();
    physics.step(&mut world, DT);
    let hit = physics
        .raycast([0.5, 5.0], [0.0, -1.0], 10.0, None)
        .unwrap();
    // The floor is the owner entity's collider, not a box's.
    assert!(
        (hit.point[1] - 0.0).abs() < 1e-4 && hit.entity.is_none_or(|e| !boxes.contains(&e)),
        "{hit:?}"
    );
    assert!((hit.normal[1] - 1.0).abs() < 1e-4);
    let at = world.get::<Transform>(boxes[0]).unwrap().translation;
    let hit = physics
        .raycast([at.x, 9.0], [0.0, -1.0], 20.0, None)
        .unwrap();
    assert!(hit.entity.is_some(), "a box is in the way");
}

#[test]
fn a_pendulum_keeps_its_length_and_layers_keep_apart() {
    let mut world = World::new();
    let mut physics = Physics2d::default();
    let bob = spawn_box(&mut world, 2.0, 5.0, 0.0);
    world
        .insert(
            bob,
            Joint2d {
                desc: Joint2dDesc {
                    kind: Joint2dKind::Revolute,
                    anchor: [-2.0, 0.0],
                    ..Default::default()
                },
                other: None,
            },
        )
        .unwrap();
    for _ in 0..120 {
        physics.step(&mut world, DT);
        let p = world.get::<Transform>(bob).unwrap().translation;
        let length = ((p.x - 0.0).powi(2) + (p.y - 5.0).powi(2)).sqrt();
        assert!((length - 2.0).abs() < 0.05, "{length}");
    }
    assert!(
        world.get::<Transform>(bob).unwrap().translation.y < 4.5,
        "it swung down"
    );

    // Two layers that ignore each other fall through each other.
    let mut world = World::new();
    let mut physics = Physics2d::default();
    physics.set_layers(
        Layers2d::new(&["ghost".into()], &[["ghost".into(), "default".into()]]).unwrap(),
    );
    world.spawn_bundle((
        Transform::default(),
        Collider2d(Collider2dDesc {
            shape: Shape2dDesc::Box {
                half_extents: [5.0, 0.5],
            },
            ..Default::default()
        }),
    ));
    let ghost = spawn_box(&mut world, 0.0, 2.0, 0.0);
    world.get_mut::<Collider2d>(ghost).unwrap().0.layer = "ghost".into();
    let solid = spawn_box(&mut world, 1.0, 2.0, 0.0);
    for _ in 0..120 {
        physics.step(&mut world, DT);
    }
    assert!(
        world.get::<Transform>(ghost).unwrap().translation.y < -1.0,
        "fell through"
    );
    assert!(
        world.get::<Transform>(solid).unwrap().translation.y > 0.5,
        "landed"
    );
}
