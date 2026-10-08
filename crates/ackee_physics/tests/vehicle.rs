//! Phase 46a: a buggy on a floor, driven by a script of inputs: it settles on its springs,
//! drives forward, turns the way it is steered, brakes and reverses; and a rewind to a snapshot
//! re-simulates to the same world hash as an uninterrupted drive, as a fresh world does.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

fn scene() -> (World, Physics, Entity) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [200.0, 0.5, 200.0],
            },
            ..Default::default()
        }),
    ));
    // A kerb to cross with the sphere-cast front wheels.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.05, -40.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [6.0, 0.05, 0.5],
            },
            ..Default::default()
        }),
    ));
    let mut desc = VehicleDesc::default();
    for wheel in desc.wheels.iter_mut().take(2) {
        wheel.cast = vehicle::WheelCast::Sphere;
    }
    let buggy = world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        },
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.9, 0.3, 1.6],
            },
            density: 200.0,
            ..Default::default()
        }),
        Vehicle::new(desc),
    ));
    (world, Physics::default(), buggy)
}

/// The script: settle, full throttle, steer right, brake, reverse.
fn input(n: u32) -> VehicleInput {
    match n {
        0..60 => VehicleInput::default(),
        60..300 => VehicleInput {
            throttle: 1.0,
            ..Default::default()
        },
        300..420 => VehicleInput {
            throttle: 0.6,
            steer: 1.0,
            ..Default::default()
        },
        420..600 => VehicleInput {
            brake: 1.0,
            ..Default::default()
        },
        _ => VehicleInput {
            throttle: -1.0,
            ..Default::default()
        },
    }
}

fn tick(world: &mut World, physics: &mut Physics, buggy: Entity, n: u32) {
    world.get_mut::<Vehicle>(buggy).unwrap().input = input(n);
    physics.begin_frame();
    physics.step_fixed(world);
}

fn run(world: &mut World, physics: &mut Physics, buggy: Entity, ticks: std::ops::Range<u32>) {
    for n in ticks {
        tick(world, physics, buggy, n);
    }
}

fn at(world: &World, buggy: Entity) -> Transform {
    *world.get::<Transform>(buggy).unwrap()
}

#[test]
fn a_buggy_settles_drives_turns_brakes_and_reverses() {
    let (mut world, mut physics, buggy) = scene();
    run(&mut world, &mut physics, buggy, 0..60);
    let state = world.get::<Vehicle>(buggy).unwrap().state.clone();
    assert!(
        state.wheels.iter().all(|w| w.contact),
        "on its wheels: {state:?}"
    );
    let resting = at(&world, buggy).translation;
    assert!(
        resting.y > 0.4 && resting.y < 1.0,
        "held up by its springs: {resting}"
    );
    assert!(
        resting.x.abs() < 0.05 && resting.z.abs() < 0.05,
        "and still: {resting}"
    );

    run(&mut world, &mut physics, buggy, 60..300);
    let driven = at(&world, buggy).translation;
    let state = world.get::<Vehicle>(buggy).unwrap().state.clone();
    assert!(driven.z < -20.0, "drove forward, -Z: {driven}");
    assert!(driven.x.abs() < 1.0, "in a straight line: {driven}");
    assert!(state.gear >= 2, "and changed up: {state:?}");
    assert!(state.speed > 8.0, "{state:?}");

    run(&mut world, &mut physics, buggy, 300..420);
    let turned = at(&world, buggy);
    assert!(
        turned.translation.x > driven.x + 2.0,
        "turned right, +X: {turned:?}"
    );

    run(&mut world, &mut physics, buggy, 420..600);
    let state = world.get::<Vehicle>(buggy).unwrap().state.clone();
    assert!(state.speed.abs() < 0.3, "braked to a stop: {state:?}");

    run(&mut world, &mut physics, buggy, 600..720);
    let state = world.get::<Vehicle>(buggy).unwrap().state.clone();
    assert_eq!(state.gear, -1, "in reverse");
    assert!(state.speed < -1.0, "going backwards: {state:?}");
}

#[test]
fn a_rewound_drive_replays_to_the_same_hash() {
    let (mut world, mut physics, buggy) = scene();
    run(&mut world, &mut physics, buggy, 0..250);
    let snapshot = physics.snapshot(&world);
    let at_250 = physics.world_hash();
    run(&mut world, &mut physics, buggy, 250..700);
    let uninterrupted = physics.world_hash();
    assert_ne!(uninterrupted, at_250);

    physics.restore(&mut world, &snapshot);
    assert_eq!(
        physics.world_hash(),
        at_250,
        "the vehicle's state came back too"
    );
    run(&mut world, &mut physics, buggy, 250..700);
    assert_eq!(
        physics.world_hash(),
        uninterrupted,
        "re-simulated identically"
    );

    let (mut other, mut other_physics, other_buggy) = scene();
    run(&mut other, &mut other_physics, other_buggy, 0..700);
    assert_eq!(other_physics.world_hash(), uninterrupted, "a fresh drive");
}

#[test]
#[ignore]
fn trace() {
    let (mut world, mut physics, buggy) = scene();
    for n in 0..720 {
        tick(&mut world, &mut physics, buggy, n);
        if n % 20 == 0 {
            let t = at(&world, buggy);
            let s = world.get::<Vehicle>(buggy).unwrap().state.clone();
            let up = t.rotation * Vec3::Y;
            let contacts = s.wheels.iter().filter(|w| w.contact).count();
            eprintln!(
                "{n} pos {:.2} {:.2} {:.2} up {:.2} speed {:.2} gear {} rpm {:.0} contacts {contacts}",
                t.translation.x, t.translation.y, t.translation.z, up.y, s.speed, s.gear, s.rpm
            );
        }
    }
}
