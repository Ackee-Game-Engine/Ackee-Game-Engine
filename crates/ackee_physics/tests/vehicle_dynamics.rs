//! A vehicle with `dynamics` on real colliders (ABI 1.66): it stands, drives, takes its grip from
//! what its wheels are on, is harmed by what it hits, and rewinds to the same hash.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;
use ackee_scene::vehicle_dynamics::{DamageDesc, DynamicsDesc};

fn scene(edit: impl FnOnce(&mut DynamicsDesc)) -> (World, Physics, Entity, Entity) {
    let mut world = World::new();
    let floor = world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [400.0, 0.5, 400.0],
            },
            ..Default::default()
        }),
    ));
    let mut dynamics = DynamicsDesc::default();
    edit(&mut dynamics);
    let car = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.9, 0.0),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.9, 0.3, 1.6],
            },
            density: 300.0,
            ..Default::default()
        }),
        Vehicle::new(VehicleDesc {
            dynamics: Some(dynamics),
            ..VehicleDesc::default()
        }),
    ));
    (world, Physics::default(), car, floor)
}

fn run(world: &mut World, physics: &mut Physics, car: Entity, ticks: u32, input: VehicleInput) {
    for _ in 0..ticks {
        world.get_mut::<Vehicle>(car).unwrap().input = input;
        physics.begin_frame();
        physics.step_fixed(world);
    }
}

const RESTS: VehicleInput = VehicleInput {
    throttle: 0.0,
    brake: 0.0,
    steer: 0.0,
    handbrake: false,
    handbrake_share: 0.0,
    clutch: 0.0,
    gear: None,
};
const GOES: VehicleInput = VehicleInput {
    throttle: 1.0,
    ..RESTS
};
const BRAKES: VehicleInput = VehicleInput {
    brake: 0.5,
    ..RESTS
};

fn state(world: &World, car: Entity) -> VehicleState {
    world.get::<Vehicle>(car).unwrap().state.clone()
}

fn place(world: &World, car: Entity) -> Vec3 {
    world.get::<Transform>(car).unwrap().translation
}

#[test]
fn it_stands_drives_turns_and_stops() {
    let (mut world, mut physics, car, _) = scene(|_| {});
    run(&mut world, &mut physics, car, 180, RESTS);
    let rest = place(&world, car);
    assert!(rest.x.abs() < 0.02 && rest.z.abs() < 0.02, "{rest}");
    // Its springs carry its weight, which gravity is not counted into twice.
    let load: f32 = state(&world, car).wheels.iter().map(|w| w.load).sum();
    let weight = 1.8 * 0.6 * 3.2 * 300.0 * 9.81;
    assert!((load - weight).abs() < weight * 0.05, "{load} {weight}");

    run(&mut world, &mut physics, car, 300, GOES);
    let gone = state(&world, car);
    assert!(gone.speed > 15.0 && gone.gear >= 2, "{gone:?}");
    let before = place(&world, car);
    assert!(before.z < -30.0 && before.x.abs() < 0.5, "{before}");
    let right = VehicleInput {
        steer: 0.3,
        throttle: 0.2,
        ..RESTS
    };
    run(&mut world, &mut physics, car, 60, right);
    assert!(place(&world, car).x > before.x + 1.0);
    run(&mut world, &mut physics, car, 480, BRAKES);
    assert!(state(&world, car).speed.abs() < 0.05);
}

#[test]
fn a_collider_says_how_it_grips() {
    let stops = |grip: f32| {
        let (mut world, mut physics, car, floor) = scene(|_| {});
        run(&mut world, &mut physics, car, 300, GOES);
        let surface = Surface(SurfaceMaterial {
            grip,
            ..SurfaceMaterial::default()
        });
        world.insert(floor, surface).expect("the floor is there");
        let from = place(&world, car);
        run(&mut world, &mut physics, car, 900, BRAKES);
        (place(&world, car) - from).length()
    };
    let (road, ice) = (stops(1.0), stops(0.3));
    assert!(ice > road * 1.8, "{ice} {road}");
}

#[test]
fn a_wall_harms_it_once_and_a_repair_mends_it() {
    let (mut world, mut physics, car, _) = scene(|d| d.damage = Some(DamageDesc::default()));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, -60.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [20.0, 2.0, 0.5],
            },
            ..Default::default()
        }),
    ));
    run(&mut world, &mut physics, car, 120, RESTS);
    assert!(
        physics.take_vehicle_impacts().is_empty(),
        "standing is no impact"
    );
    run(&mut world, &mut physics, car, 480, GOES);
    let impacts = physics.take_vehicle_impacts();
    assert!(!impacts.is_empty() && impacts.len() < 6, "{impacts:?}");
    assert!(impacts[0].harm > 0.2 && impacts[0].point.z < -50.0);
    let own = state(&world, car).dynamics.expect("its dynamics");
    assert!(own.aero_harm > 0.2 && own.wheels[0].harm > own.wheels[2].harm);

    let vehicle = world.get_mut::<Vehicle>(car).unwrap();
    vehicle.edits = vec![VehicleEdit::Harm(VehicleHarm::default())];
    vehicle
        .edits
        .extend((0..4).map(|w| VehicleEdit::WheelHarm(w, 0.0)));
    run(&mut world, &mut physics, car, 1, RESTS);
    let own = state(&world, car).dynamics.expect("its dynamics");
    assert!(own.aero_harm == 0.0 && own.wheels.iter().all(|w| w.harm == 0.0));
}

#[test]
fn its_parts_are_switched_off_one_by_one() {
    let (mut world, mut physics, car, _) = scene(|_| {});
    run(&mut world, &mut physics, car, 120, RESTS);
    physics.set_vehicle_parts(VehicleParts {
        wear: false,
        ..VehicleParts::default()
    });
    run(&mut world, &mut physics, car, 300, GOES);
    let own = state(&world, car).dynamics.expect("its dynamics");
    assert!(own.wheels[2].tyre.wear == 0.0 && own.wheels[2].tyre.tread == 20.0);
    // Without what pushes it, it falls onto its body.
    physics.set_vehicle_parts(VehicleParts {
        solve: false,
        ..VehicleParts::default()
    });
    run(&mut world, &mut physics, car, 300, GOES);
    assert!(place(&world, car).y < 0.35, "{}", place(&world, car));
}

#[test]
fn a_rewound_drive_replays_to_the_same_hash() {
    let drive = |world: &mut World, physics: &mut Physics, car: Entity| {
        run(world, physics, car, 200, GOES);
        let right = VehicleInput {
            steer: 0.6,
            throttle: 0.5,
            ..RESTS
        };
        run(world, physics, car, 120, right);
        run(world, physics, car, 60, BRAKES);
        physics.world_hash()
    };
    let (mut world, mut physics, car, _) = scene(|d| d.damage = Some(DamageDesc::default()));
    run(&mut world, &mut physics, car, 100, GOES);
    let snapshot = physics.snapshot(&world);
    let at = physics.world_hash();
    let first = drive(&mut world, &mut physics, car);
    physics.restore(&mut world, &snapshot);
    assert_eq!(physics.world_hash(), at);
    assert_eq!(drive(&mut world, &mut physics, car), first);
}

/// What is built on a body is weighed where it is, and what it weighed before comes back.
#[test]
fn a_body_weighs_what_is_built_on_it() {
    let (mut world, mut physics, car, _) = scene(|_| {});
    physics.sync(&mut world);
    physics.step_fixed(&mut world);
    let own = physics.mass(car).unwrap();
    let built = BodyMass {
        mass: own * 2.0,
        centre: Vec3::new(0.0, 0.1, -0.5),
    };
    world.insert(car, built).unwrap();
    physics.sync(&mut world);
    physics.step_fixed(&mut world);
    assert!((physics.mass(car).unwrap() / own - 2.0).abs() < 1e-4);
    let at = world.get::<Transform>(car).unwrap().translation;
    let centre = physics.center_of_mass(car).unwrap() - at;
    assert!(centre.distance(built.centre) < 0.02, "{centre}");
    world.remove::<BodyMass>(car);
    physics.sync(&mut world);
    physics.step_fixed(&mut world);
    assert!((physics.mass(car).unwrap() / own - 1.0).abs() < 1e-4);
}
