//! Phase 55's done-when: a character walking 30 km from the origin is the same walk as at the
//! origin, offset by the move. The world moves back under the camera (the floating origin,
//! ADR 0092), so everything is simulated near `(0, 0, 0)` either way: the same steps, bit for
//! bit, and the report says how far out it was.

use std::time::Duration;

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::physics::*;
use ackee_engine::render::Camera;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::FloatingOriginDesc;
use ackee_engine::world_origin::{self, WorldOrigin};

const FRAME: Duration = Duration::from_micros(16_667);

/// A floor, a walker with a camera on it, and three boxes to walk past, all `offset` from the
/// origin; the floating origin on.
fn scene(offset: Vec3) -> (World, Entity) {
    let mut world = World::new();
    world.insert_resource(Physics::default());
    world_origin::install(&mut world, Some(FloatingOriginDesc::default()), None);
    world.spawn_bundle((
        Transform::from_translation(offset + Vec3::new(0.0, -0.5, 0.0)),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [200.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ));
    for i in 0..3 {
        world.spawn_bundle((
            Transform::from_translation(offset + Vec3::new(10.0 * i as f32, 0.4, 1.5)),
            RigidBody(RigidBodyDesc::default()),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid {
                    half_extents: [0.4, 0.4, 0.4],
                },
                ..Default::default()
            }),
        ));
    }
    let walker = world.spawn_bundle((
        Transform::from_translation(offset + Vec3::new(-20.0, 1.0, 0.0)),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
        Camera::default(),
    ));
    (world, walker)
}

/// Walks for ten seconds, the world kept under the camera; the walker's path in absolute
/// metres, and every body's final translation (local).
fn walk(offset: Vec3) -> (Vec<[f64; 3]>, Vec<Vec3>, WorldOrigin) {
    let (mut world, walker) = scene(offset);
    let dt = FRAME.as_secs_f32();
    let mut path = Vec::new();
    for tick in 0..600 {
        world_origin::update_world_origin(&mut world);
        let desired = if tick < 30 {
            Vec3::new(0.0, -2.0 * dt, 0.0)
        } else {
            Vec3::new(4.0 * dt, -2.0 * dt, 0.3 * dt)
        };
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.move_character(world, walker, desired, dt);
            physics.step(world, FRAME);
        });
        let origin = *world.resource::<WorldOrigin>().unwrap();
        let at = world.get::<Transform>(walker).unwrap().translation;
        path.push(origin.absolute(at));
    }
    let mut bodies: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(e, t)| (e, t.translation))
        .collect();
    bodies.sort_by_key(|(e, _)| e.to_bits());
    let origin = *world.resource::<WorldOrigin>().unwrap();
    (path, bodies.into_iter().map(|(_, t)| t).collect(), origin)
}

#[test]
fn a_walk_30_km_out_is_the_walk_at_the_origin_offset_by_the_move() {
    let far = Vec3::new(30_720.0, 0.0, -2_048.0);
    let (near_path, near_bodies, near_origin) = walk(Vec3::ZERO);
    let (far_path, far_bodies, far_origin) = walk(far);
    assert!(
        !near_origin.moved(),
        "the walk at the origin never strays far enough to move it"
    );
    assert_eq!(
        far_origin.offset,
        [30_720.0, 0.0, -2_048.0],
        "moved once, under the camera"
    );
    assert_eq!(far_origin.epoch, 1);
    // Every body ends where it does at the origin, to the bit: the same simulation.
    assert_eq!(near_bodies, far_bodies);
    // And the walker's absolute path is the one at the origin, offset by the move.
    for (near, far_at) in near_path.iter().zip(&far_path) {
        assert_eq!(far_at[0] - 30_720.0, near[0]);
        assert_eq!(far_at[2] + 2_048.0, near[2]);
        assert_eq!(far_at[1], near[1]);
    }
    // It walked: 38 m east.
    assert!(
        near_path.last().unwrap()[0] > 15.0,
        "{:?}",
        near_path.last()
    );
}
