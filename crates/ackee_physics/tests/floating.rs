//! Phase 52f: a box of half the water's density floats half under; a boat in waves rewinds to
//! a snapshot and re-simulates to the same world hash; without water nothing changes.

use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;
use ackee_water::{Buoyancy, WaterBody, WaterField};

fn water(waves: &str) -> Arc<WaterField> {
    let mut field = WaterField::default();
    let body = WaterBody::parse(&format!("(shape: Ocean, level: 0.0, waves: {waves})")).unwrap();
    field.add(Vec3::ZERO, body);
    Arc::new(field)
}

fn floating_box(world: &mut World, at: Vec3, density: f32) -> Entity {
    let half = Vec3::new(1.0, 0.5, 1.0);
    world.spawn_bundle((
        Transform::from_xyz(at.x, at.y, at.z),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: half.to_array(),
            },
            density,
            ..Default::default()
        }),
        Floating {
            buoyancy: Buoyancy {
                pontoons: Buoyancy::box_pontoons(half),
                volume: 8.0 * half.x * half.y * half.z,
                height: 2.0 * half.y,
                density: 1000.0,
                linear_drag: 1.0,
                angular_drag: 0.5,
            },
        },
    ))
}

#[test]
fn a_box_of_half_the_waters_density_floats_half_under() {
    let mut world = World::new();
    let crate_ = floating_box(&mut world, Vec3::new(0.0, 3.0, 0.0), 500.0);
    let mut physics = Physics::default();
    physics.set_water(water("None"));
    for _ in 0..2400 {
        physics.step_fixed(&mut world);
    }
    let (position, _) = physics.body_pose(crate_).unwrap();
    assert!(
        position.y.abs() < 0.03,
        "it settled with its centre at {}",
        position.y
    );
    let submerged = physics.submerged(crate_).unwrap();
    assert!((submerged - 0.5).abs() < 0.03, "{submerged}");
    // A denser box sits deeper.
    let mut world = World::new();
    let heavy = floating_box(&mut world, Vec3::new(0.0, 3.0, 0.0), 800.0);
    let mut physics = Physics::default();
    physics.set_water(water("None"));
    for _ in 0..2400 {
        physics.step_fixed(&mut world);
    }
    assert!(physics.body_pose(heavy).unwrap().0.y < -0.2);
}

#[test]
fn a_boat_in_waves_replays_to_the_same_hash() {
    let run = |rewind: bool| {
        let mut world = World::new();
        floating_box(&mut world, Vec3::new(0.0, 1.0, 0.0), 400.0);
        let mut physics = Physics::default();
        physics.set_water(water("Some((wind_speed: 11.0, seed: 3))"));
        for _ in 0..120 {
            physics.step_fixed(&mut world);
        }
        let snapshot = physics.snapshot(&world);
        for _ in 0..90 {
            physics.step_fixed(&mut world);
        }
        if rewind {
            physics.restore(&mut world, &snapshot);
            for _ in 0..90 {
                physics.step_fixed(&mut world);
            }
        }
        (physics.world_hash(), physics.water_time())
    };
    let (straight, t1) = run(false);
    let (rewound, t2) = run(true);
    assert_eq!(straight, rewound);
    assert_eq!(t1, t2);
}

#[test]
fn without_water_a_floating_body_just_falls() {
    let mut a = World::new();
    floating_box(&mut a, Vec3::new(0.0, 3.0, 0.0), 500.0);
    let mut physics_a = Physics::default();
    let mut b = World::new();
    let plain = b.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [1.0, 0.5, 1.0],
            },
            density: 500.0,
            ..Default::default()
        }),
    ));
    let mut physics_b = Physics::default();
    for _ in 0..30 {
        physics_a.step_fixed(&mut a);
        physics_b.step_fixed(&mut b);
    }
    assert_eq!(physics_a.world_hash(), physics_b.world_hash());
    assert!(physics_b.body_pose(plain).unwrap().0.y < 3.0);
}

#[test]
fn a_character_swims_in_deep_water_and_walks_out() {
    use ackee_scene::water::SwimmerDesc;
    let mut world = World::new();
    // A beach: a floor sloping from 3 m under the water up out of it along +X.
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, -1.5, 0.0),
            rotation: ackee_core::math::Quat::from_rotation_z(0.1),
            scale: Vec3::ONE,
        },
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [60.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ));
    let swimmer = world.spawn_bundle((
        Transform::from_xyz(-25.0, 2.0, 0.0),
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
        Swimmer(SwimmerDesc::default()),
    ));
    let mut physics = Physics::default();
    physics.set_water(water("None"));
    let dt = 1.0 / 60.0;
    let mut fall = 0.0f32;
    let mut swam = false;
    // Out of the water and up the beach, short of its far end.
    for _ in 0..1200 {
        fall -= 9.81 * dt;
        let moved = physics
            .move_character(&mut world, swimmer, Vec3::new(4.0 * dt, fall * dt, 0.0), dt)
            .unwrap();
        if moved.grounded {
            fall = 0.0;
        }
        if physics.is_swimming(swimmer) {
            swam = true;
            fall = 0.0;
            let y = world.get::<Transform>(swimmer).unwrap().translation.y;
            assert!(y > -1.5, "a swimmer sank to {y}");
        }
        physics.step_fixed(&mut world);
    }
    assert!(swam, "it never swam");
    let end = world.get::<Transform>(swimmer).unwrap().translation;
    assert!(!physics.is_swimming(swimmer), "still swimming at {end}");
    assert!(end.x > 5.0, "it did not walk out: {end}");
}
