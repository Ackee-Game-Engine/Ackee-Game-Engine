//! Rewinding and determinism: snapshot at tick 300, restore, and re-simulate to 600 with the
//! same world hash as an uninterrupted run.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_physics::*;
use ackee_scene::Transform;

/// A pile of boxes and balls tumbling onto a slope and a floor, with a character walking
/// into them: contacts, rotation, sleeping and kinematic pushes.
fn scene() -> (World, Physics) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [30.0, 0.5, 30.0],
            },
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::from_rotation_z(0.35),
            scale: Vec3::ONE,
        },
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [4.0, 0.2, 3.0],
            },
            ..Default::default()
        }),
    ));
    for i in 0..24 {
        let x = (i % 4) as f32 - 1.5;
        let z = ((i / 4) % 3) as f32 - 1.0;
        let y = 4.0 + (i / 12) as f32 * 1.5 + (i % 3) as f32 * 0.37;
        let shape = if i % 3 == 0 {
            ShapeDesc::Ball { radius: 0.4 }
        } else {
            ShapeDesc::Cuboid {
                half_extents: [0.4, 0.3, 0.35],
            }
        };
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(x * 1.1, y, z * 1.1),
                rotation: Quat::from_rotation_y(i as f32 * 0.4),
                scale: Vec3::ONE,
            },
            RigidBody(RigidBodyDesc {
                angular_velocity: [0.0, (i % 5) as f32 * 0.3, 0.0],
                ..Default::default()
            }),
            Collider(ColliderDesc {
                shape,
                restitution: 0.2,
                ..Default::default()
            }),
        ));
    }
    world.spawn_bundle((
        Transform::from_xyz(-8.0, 1.0, 0.0),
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
    ));
    (world, Physics::default())
}

/// One fixed tick: the character walks right for a while, then physics steps.
fn tick(world: &mut World, physics: &mut Physics, n: u32) {
    let character = world
        .query_ref::<(ackee_ecs::Entity, &CharacterController)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    if n > 60 && n < 400 {
        let dt = physics.fixed_step().as_secs_f32();
        physics.move_character(world, character, Vec3::new(3.0 * dt, -9.81 * dt, 0.0), dt);
    }
    physics.begin_frame();
    physics.step_fixed(world);
}

fn run(world: &mut World, physics: &mut Physics, ticks: std::ops::Range<u32>) {
    for n in ticks {
        tick(world, physics, n);
    }
}

#[test]
fn restoring_a_snapshot_resimulates_identically() {
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..300);
    let snapshot = physics.snapshot(&world);
    let hash_at_300 = physics.world_hash();
    run(&mut world, &mut physics, 300..600);
    let uninterrupted = physics.world_hash();
    assert_ne!(uninterrupted, hash_at_300, "the scene is still moving");

    physics.restore(&mut world, &snapshot);
    assert_eq!(physics.world_hash(), hash_at_300);
    run(&mut world, &mut physics, 300..600);
    assert_eq!(
        physics.world_hash(),
        uninterrupted,
        "re-simulation after restore"
    );

    // A second world built the same way agrees too.
    let (mut other, mut other_physics) = scene();
    run(&mut other, &mut other_physics, 0..600);
    assert_eq!(other_physics.world_hash(), uninterrupted, "a fresh run");
}

#[test]
fn restore_puts_transforms_back() {
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..30);
    let before: Vec<Transform> = world.query_ref::<&Transform>().copied().collect();
    let snapshot = physics.snapshot(&world);
    run(&mut world, &mut physics, 30..90);
    assert_ne!(
        world.query_ref::<&Transform>().copied().collect::<Vec<_>>(),
        before
    );
    physics.restore(&mut world, &snapshot);
    assert_eq!(
        world.query_ref::<&Transform>().copied().collect::<Vec<_>>(),
        before
    );
}

/// The hash after 3600 ticks with the `deterministic` feature. It must match on every
/// platform; `scripts/ci-local.sh` runs this as the `determinism` step.
#[cfg(feature = "deterministic")]
#[test]
fn deterministic_hash_matches_the_reference() {
    const REFERENCE: u64 = 0x11cf_10ec_c8fd_a705;
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..3600);
    let hash = physics.world_hash();
    println!("deterministic world hash after 3600 ticks: {hash:#018x}");
    if let Ok(path) = std::env::var("ACKEE_DETERMINISM_OUT") {
        std::fs::write(path, format!("{hash:#018x}\n")).unwrap();
    }
    assert_eq!(hash, REFERENCE, "{hash:#018x}");
}
