//! What a query's `exclude` covers: the whole entity, its ragdoll's bone bodies included.
//!
//! A character that carries a ragdoll keeps a capsule on every one of its bones whether the
//! ragdoll is limp or riding the animation, so a query that starts inside the character -- foot
//! placement casts a ray down from above each ankle -- starts inside one of those capsules.
//! Excluding only the entity's own rigid body would answer such a ray at its own origin.

use std::time::Duration;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

/// The lawn: a slab whose top is y = 0.
fn ground(world: &mut World) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, -0.5, 0.0)),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [20.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ))
}

/// A character standing at `at`, with a controller so it can be walked about.
fn character(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.3,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ))
}

/// A shin: the bone body a foot ray would otherwise stop in.
fn shin(physics: &mut Physics, entity: Entity, bone: u16, at: Vec3) -> BoneId {
    physics
        .add_bone(
            entity,
            bone,
            &BoneBodyDesc {
                position: at,
                shape: ShapeDesc::Capsule {
                    half_height: 0.2,
                    radius: 0.09,
                },
                ..Default::default()
            },
        )
        .expect("a capsule is a shape a bone can take")
}

/// A world with the lawn, a character at the origin and a shin bone around `y = 0.5`.
fn standing() -> (World, Physics, Entity, Entity) {
    let mut world = World::new();
    let mut physics = Physics::default();
    let lawn = ground(&mut world);
    let ada = character(&mut world, Vec3::new(0.0, 0.8, 0.0));
    physics.sync(&mut world);
    shin(&mut physics, ada, 7, Vec3::new(0.0, 0.5, 0.0));
    physics.step(&mut world, FRAME);
    (world, physics, lawn, ada)
}

#[test]
fn a_ray_that_excludes_an_entity_misses_its_ragdolls_bones() {
    let (_world, physics, lawn, ada) = standing();
    // Straight down from inside the shin, the way foot placement casts from above an ankle.
    let origin = Vec3::new(0.0, 0.55, 0.0);

    let hit = physics
        .raycast(origin, Vec3::NEG_Y, 3.0, Some(ada))
        .expect("the lawn is under her");
    assert_eq!(hit.entity, lawn, "the ray reaches the ground, not her shin");
    assert!(
        (hit.distance - 0.55).abs() < 1e-3,
        "and reaches all of it: {} m",
        hit.distance
    );
    assert_eq!(hit.bone, None);

    // Excluding nothing, the same ray does stop in the shin, which is what makes the case above
    // worth a test rather than a comment.
    let inside = physics
        .raycast(origin, Vec3::NEG_Y, 3.0, None)
        .expect("something is under the origin");
    assert_eq!(inside.entity, ada);
    assert_eq!(inside.bone, Some(7), "her own shin");
}

#[test]
fn another_entitys_bones_are_still_hit() {
    let (mut world, mut physics, _lawn, ada) = standing();
    // Bones and nothing else, so that what the ray finds along +X can only be the other
    // character's shin.
    let other = world.spawn_bundle((Transform::from_translation(Vec3::new(2.0, 0.8, 0.0)),));
    physics.sync(&mut world);
    shin(&mut physics, other, 7, Vec3::new(2.0, 0.5, 0.0));
    physics.step(&mut world, FRAME);

    let hit = physics
        .raycast(Vec3::new(-1.0, 0.5, 0.0), Vec3::X, 5.0, Some(ada))
        .expect("the other character is along +X");
    assert_eq!(hit.entity, other, "excluding her excludes only her");
    assert_eq!(hit.bone, Some(7));
}

#[test]
fn a_shape_cast_that_excludes_an_entity_misses_its_ragdolls_bones() {
    let (_world, physics, lawn, ada) = standing();
    let ball = ShapeDesc::Ball { radius: 0.05 };
    let hit = physics
        .shape_cast(
            &ball,
            Vec3::new(0.0, 0.55, 0.0),
            Quat::IDENTITY,
            Vec3::NEG_Y,
            3.0,
            Some(ada),
            LayerMask::ALL,
        )
        .expect("the lawn is under her");
    assert_eq!(hit.entity, lawn);
    assert!(!hit.started_inside, "it did not start in her shin");

    let inside = physics
        .shape_cast(
            &ball,
            Vec3::new(0.0, 0.55, 0.0),
            Quat::IDENTITY,
            Vec3::NEG_Y,
            3.0,
            None,
            LayerMask::ALL,
        )
        .expect("something is around the origin");
    assert_eq!(inside.entity, ada);
    assert_eq!(inside.bone, Some(7));
}

#[test]
fn a_character_controller_does_not_walk_into_its_own_bones() {
    let (mut world, mut physics, _lawn, ada) = standing();
    // A bone capsule right where she is about to step. Nothing of hers may stop her.
    shin(&mut physics, ada, 8, Vec3::new(0.3, 0.8, 0.0));
    physics.step(&mut world, FRAME);

    let moved = physics
        .move_character(&mut world, ada, Vec3::new(0.25, 0.0, 0.0), 1.0 / 60.0)
        .expect("she has a controller");
    assert!(
        (moved.translation.x - 0.25).abs() < 1e-3,
        "she walks the whole way: {} m",
        moved.translation.x
    );
}
