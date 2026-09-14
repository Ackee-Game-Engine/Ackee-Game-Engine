//! Forces, torques, impulses at points, angular velocity, gravity scale, locked axes,
//! dominance and sleeping.

use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

/// A 1 kg, 1 m cube (density 1).
fn cube(world: &mut World, at: Vec3, body: RigidBodyDesc) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(body),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            ..Default::default()
        }),
    ))
}

fn floating() -> RigidBodyDesc {
    RigidBodyDesc {
        gravity_scale: 0.0,
        angular_damping: 0.0,
        ..Default::default()
    }
}

fn ground(world: &mut World) {
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [20.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ));
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn forces_and_torques_act_for_one_step_each() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let pushed = cube(&mut world, Vec3::ZERO, floating());
    let spun = cube(&mut world, Vec3::new(0.0, 0.0, 10.0), floating());
    physics.step(&mut world, FRAME);
    assert!(close(physics.mass(pushed).unwrap(), 1.0, 1e-4));

    // 10 N on 1 kg for one second of fixed steps: 10 m/s. A cube's inertia about an axis is
    // m/6 = 1/6 kg·m², so 1 N·m for a second spins it at 6 rad/s.
    for _ in 0..60 {
        assert!(physics.add_force(pushed, Vec3::new(10.0, 0.0, 0.0)));
        assert!(physics.add_torque(spun, Vec3::new(0.0, 1.0, 0.0)));
        physics.step(&mut world, FRAME);
    }
    let velocity = physics.linear_velocity(pushed).unwrap();
    assert!(close(velocity.x, 10.0, 0.01), "{velocity}");
    let spin = physics.angular_velocity(spun).unwrap();
    assert!(close(spin.y, 6.0, 0.01), "{spin}");

    // Without adding them again they stop acting.
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
    }
    assert!(close(
        physics.linear_velocity(pushed).unwrap().x,
        velocity.x,
        1e-4
    ));
    assert!(close(
        physics.angular_velocity(spun).unwrap().y,
        spin.y,
        1e-4
    ));
}

#[test]
fn impulses_at_points_push_and_spin() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let cube = cube(&mut world, Vec3::ZERO, floating());
    physics.step(&mut world, FRAME);

    // 1 N·s at the cube's +Z face, pushing +X: 1 m/s, and 0.5 N·m·s of spin about +Y
    // (r × J = (0, 0, 0.5) × (1, 0, 0) = (0, 0.5, 0)), 3 rad/s with inertia 1/6.
    assert!(physics.apply_impulse_at_point(cube, Vec3::X, Vec3::new(0.0, 0.0, 0.5)));
    physics.step(&mut world, FRAME);
    assert!(close(physics.linear_velocity(cube).unwrap().x, 1.0, 1e-3));
    let spin = physics.angular_velocity(cube).unwrap();
    assert!(close(spin.y, 3.0, 1e-2), "{spin}");

    assert!(physics.apply_torque_impulse(cube, Vec3::new(0.0, -0.5, 0.0)));
    physics.step(&mut world, FRAME);
    assert!(physics.angular_velocity(cube).unwrap().length() < 1e-2);

    assert!(physics.set_angular_velocity(cube, Vec3::new(0.0, 0.0, 2.0)));
    assert_eq!(
        physics.angular_velocity(cube),
        Some(Vec3::new(0.0, 0.0, 2.0))
    );
    let missing = Entity::from_bits(u64::MAX);
    assert!(!physics.add_force(missing, Vec3::X));
    assert_eq!(physics.angular_velocity(missing), None);
}

#[test]
fn gravity_scale_changes_how_hard_a_body_falls() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let scaled = |scale| RigidBodyDesc {
        gravity_scale: scale,
        ..Default::default()
    };
    let normal = cube(&mut world, Vec3::new(0.0, 10.0, 0.0), scaled(1.0));
    let heavy = cube(&mut world, Vec3::new(3.0, 10.0, 0.0), scaled(2.0));
    let floaty = cube(&mut world, Vec3::new(6.0, 10.0, 0.0), scaled(0.0));
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
    }
    let fall = |physics: &Physics, e| physics.linear_velocity(e).unwrap().y;
    assert!(close(
        fall(&physics, heavy),
        2.0 * fall(&physics, normal),
        1e-3
    ));
    assert_eq!(fall(&physics, floaty), 0.0);
    physics.set_gravity_scale(floaty, -1.0);
    assert_eq!(physics.gravity_scale(floaty), Some(-1.0));
    physics.step(&mut world, FRAME);
    assert!(fall(&physics, floaty) > 0.0, "rises");
}

#[test]
fn locked_axes_hold_movement_and_rotation() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Can't fall, but can slide sideways; can spin about Y but not tip.
    let rail = cube(
        &mut world,
        Vec3::new(0.0, 5.0, 0.0),
        RigidBodyDesc {
            lock_translation: AxisLocks {
                y: true,
                ..Default::default()
            },
            lock_rotation: AxisLocks {
                x: true,
                z: true,
                ..Default::default()
            },
            linear_velocity: [2.0, 0.0, 0.0],
            angular_velocity: [3.0, 3.0, 3.0],
            angular_damping: 0.0,
            ..Default::default()
        },
    );
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    let at = world.get::<Transform>(rail).unwrap().translation;
    assert!(close(at.y, 5.0, 1e-4) && at.x > 1.5, "{at}");
    // It turned about Y but its up axis never tipped.
    let rotation = world.get::<Transform>(rail).unwrap().rotation;
    assert!((rotation * Vec3::Y).y > 0.9999, "{rotation}");
    assert!((rotation * Vec3::X).x < 0.9, "spun about Y: {rotation}");

    // Unlocking at runtime lets it fall.
    assert!(physics.set_locked_axes(rail, AxisLocks::default(), AxisLocks::default()));
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
    }
    assert!(world.get::<Transform>(rail).unwrap().translation.y < 4.5);
}

#[test]
fn higher_dominance_pushes_without_being_pushed() {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    let bull = cube(
        &mut world,
        Vec3::new(-2.0, 0.0, 0.0),
        RigidBodyDesc {
            dominance: 10,
            linear_velocity: [3.0, 0.0, 0.0],
            ..Default::default()
        },
    );
    let crate_ = cube(
        &mut world,
        Vec3::new(0.0, 0.0, 0.0),
        RigidBodyDesc::default(),
    );
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    let bull_speed = physics.linear_velocity(bull).unwrap().x;
    assert!(
        close(bull_speed, 3.0, 1e-3),
        "keeps its speed: {bull_speed}"
    );
    // The crate is shoved out of the way (rapier resolves it like a moving wall pushing it
    // out, not by handing it the bull's speed).
    let crate_x = world.get::<Transform>(crate_).unwrap().translation.x;
    assert!(
        crate_x > 0.2 && physics.linear_velocity(crate_).unwrap().x > 0.2,
        "{crate_x}"
    );

    // Equal dominance: momentum is shared.
    physics.set_dominance(bull, 0);
    physics.set_linear_velocity(crate_, Vec3::new(-3.0, 0.0, 0.0));
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    assert!(physics.linear_velocity(bull).unwrap().x < 2.9);
}

#[test]
fn bodies_sleep_at_rest_unless_told_not_to() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let sleepy = cube(
        &mut world,
        Vec3::new(-2.0, 0.5, 0.0),
        RigidBodyDesc::default(),
    );
    let awake = cube(
        &mut world,
        Vec3::new(2.0, 0.5, 0.0),
        RigidBodyDesc {
            can_sleep: false,
            ..Default::default()
        },
    );
    let dozing = cube(
        &mut world,
        Vec3::new(6.0, 3.0, 0.0),
        RigidBodyDesc {
            start_asleep: true,
            ..Default::default()
        },
    );
    physics.step(&mut world, FRAME);
    assert_eq!(physics.is_sleeping(dozing), Some(true));
    for _ in 0..300 {
        physics.step(&mut world, FRAME);
    }
    assert_eq!(physics.is_sleeping(sleepy), Some(true));
    assert_eq!(physics.is_sleeping(awake), Some(false));
    assert!(
        close(
            world.get::<Transform>(dozing).unwrap().translation.y,
            3.0,
            1e-6
        ),
        "an asleep body hangs in the air until woken"
    );

    assert!(physics.set_sleeping(dozing, false));
    for _ in 0..120 {
        physics.step(&mut world, FRAME);
    }
    assert!(close(
        world.get::<Transform>(dozing).unwrap().translation.y,
        0.5,
        0.02
    ));
    physics.apply_impulse(sleepy, Vec3::new(0.0, 3.0, 0.0));
    assert_eq!(
        physics.is_sleeping(sleepy),
        Some(false),
        "an impulse wakes it"
    );
    assert!(physics.set_sleeping(awake, true));
    assert_eq!(physics.is_sleeping(awake), Some(true));
}
