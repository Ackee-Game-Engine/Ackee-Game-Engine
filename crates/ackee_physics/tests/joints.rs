//! Joints: every kind keeps its locked axes and limits under load for 600 ticks (to 1 mm and
//! 1°, measured once the initial push has played out, after 2 s), motors reach their targets,
//! and joints break above their force.

use std::f32::consts::FRAC_PI_2;
use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);
const MM: f32 = 0.001;
const DEGREE: f32 = std::f32::consts::PI / 180.0;

fn body(world: &mut World, at: Vec3, kind: BodyKind) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc {
            kind,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.25; 3],
            },
            ..Default::default()
        }),
    ))
}

/// A dynamic box at `at` joined to the world (or `other`) with `desc`, given a push.
fn jointed(
    world: &mut World,
    at: Vec3,
    other: Option<Entity>,
    desc: JointDesc,
    velocity: Vec3,
) -> Entity {
    let entity = body(world, at, BodyKind::Dynamic);
    world
        .get_mut::<RigidBody>(entity)
        .unwrap()
        .0
        .linear_velocity = velocity.to_array();
    let joint = match other {
        Some(other) => Joint::to(other, desc),
        None => Joint::new(desc),
    };
    world.insert(entity, joint).unwrap();
    entity
}

/// Ticks before the violent start of a test has settled (the limits are measured after).
const SETTLE: usize = 120;

/// Runs 600 ticks, calling `check` after each.
fn run(physics: &mut Physics, world: &mut World, mut check: impl FnMut(&Physics, &World, usize)) {
    for tick in 0..600 {
        physics.step(world, FRAME);
        check(physics, world, tick);
    }
}

fn position(physics: &Physics, entity: Entity, axis: JointAxisDesc) -> f32 {
    physics
        .joint_position(entity, axis)
        .expect("the joint exists")
}

const LINEAR: [JointAxisDesc; 3] = [
    JointAxisDesc::LinearX,
    JointAxisDesc::LinearY,
    JointAxisDesc::LinearZ,
];
const ANGULAR: [JointAxisDesc; 3] = [
    JointAxisDesc::AngularX,
    JointAxisDesc::AngularY,
    JointAxisDesc::AngularZ,
];

#[test]
fn fixed_joints_hold_both_position_and_rotation() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // A box welded to the world beside its anchor, knocked sideways.
    let welded = jointed(
        &mut world,
        Vec3::new(1.0, 5.0, 0.0),
        None,
        JointDesc {
            anchor: [-0.5, 0.0, 0.0],
            ..Default::default()
        },
        Vec3::new(0.0, 3.0, 2.0),
    );
    let mut worst = (0.0f32, 0.0f32);
    run(&mut physics, &mut world, |physics, _, tick| {
        if tick < SETTLE {
            return;
        }
        for axis in LINEAR {
            worst.0 = worst.0.max(position(physics, welded, axis).abs());
        }
        for axis in ANGULAR {
            worst.1 = worst.1.max(position(physics, welded, axis).abs());
        }
    });
    assert!(worst.0 < MM && worst.1 < DEGREE, "errors {worst:?}");
}

#[test]
fn stiff_impulse_chains_need_more_solver_iterations() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Rapier's default 4 iterations let this two-body cantilever sag by about 4 mm at its
    // joints; 16 hold it within 1 mm (the multibody solver holds chains exactly).
    physics.set_solver_iterations(16);
    assert_eq!(physics.solver_iterations(), 16);
    // A beam cantilevered from the world, and a box welded to its end.
    let beam = jointed(
        &mut world,
        Vec3::new(1.0, 5.0, 0.0),
        None,
        JointDesc {
            anchor: [-1.0, 0.0, 0.0],
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let tip = jointed(
        &mut world,
        Vec3::new(2.0, 5.0, 0.0),
        Some(beam),
        JointDesc::default(),
        Vec3::new(0.0, 3.0, 2.0),
    );
    let mut worst = (0.0f32, 0.0f32);
    run(&mut physics, &mut world, |physics, _, tick| {
        if tick < SETTLE {
            return;
        }
        for entity in [beam, tip] {
            for axis in LINEAR {
                worst.0 = worst.0.max(position(physics, entity, axis).abs());
            }
            for axis in ANGULAR {
                worst.1 = worst.1.max(position(physics, entity, axis).abs());
            }
        }
    });
    assert!(worst.0 < MM && worst.1 < DEGREE, "errors {worst:?}");
}

#[test]
fn revolute_joints_turn_about_their_axis_within_limits() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // A pendulum hinged about Z at the world, released sideways toward its +45° limit.
    let pendulum = jointed(
        &mut world,
        Vec3::new(0.0, 4.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Revolute {
                limits: Some([-30.0, 45.0]),
            },
            anchor: [0.0, 1.0, 0.0],
            axis: [0.0, 0.0, 1.0],
            ..Default::default()
        },
        Vec3::new(6.0, 0.0, 0.0),
    );
    let (mut low, mut high, mut off_axis) = (0.0f32, 0.0f32, 0.0f32);
    run(&mut physics, &mut world, |physics, _, tick| {
        let angle = position(physics, pendulum, JointAxisDesc::AngularX);
        high = high.max(angle);
        if tick < SETTLE {
            return;
        }
        low = low.min(angle);
        for axis in LINEAR {
            off_axis = off_axis.max(position(physics, pendulum, axis).abs() / MM);
        }
        for axis in [JointAxisDesc::AngularY, JointAxisDesc::AngularZ] {
            off_axis = off_axis.max(position(physics, pendulum, axis).abs() / DEGREE);
        }
    });
    assert!(
        high > 40.0 * DEGREE,
        "reaches the upper limit: {}",
        high / DEGREE
    );
    let mut settled_high = 0.0f32;
    run(&mut physics, &mut world, |physics, _, _| {
        settled_high = settled_high.max(position(physics, pendulum, JointAxisDesc::AngularX));
    });
    assert!(settled_high < 46.0 * DEGREE, "{}", settled_high / DEGREE);
    assert!(low > -31.0 * DEGREE, "{}", low / DEGREE);
    assert!(off_axis < 1.0, "locked axes: {off_axis}");
}

#[test]
fn prismatic_joints_slide_within_limits() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // A slider along -Y (its axis points down), limited to 1.5 m of travel, dropped with a push.
    let slider = jointed(
        &mut world,
        Vec3::new(0.0, 5.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Prismatic {
                limits: Some([0.0, 1.5]),
            },
            axis: [0.0, -1.0, 0.0],
            ..Default::default()
        },
        Vec3::new(3.0, -2.0, 1.0),
    );
    let mut travel = 0.0f32;
    let mut off_axis = 0.0f32;
    run(&mut physics, &mut world, |physics, _, _| {
        travel = travel.max(position(physics, slider, JointAxisDesc::LinearX));
        for axis in [JointAxisDesc::LinearY, JointAxisDesc::LinearZ] {
            off_axis = off_axis.max(position(physics, slider, axis).abs() / MM);
        }
        for axis in ANGULAR {
            off_axis = off_axis.max(position(physics, slider, axis).abs() / DEGREE);
        }
    });
    assert!((travel - 1.5).abs() < MM, "rests on the limit: {travel}");
    assert!(off_axis < 1.0, "locked axes: {off_axis}");
}

#[test]
fn distance_and_rope_joints_keep_their_range() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let hook = body(&mut world, Vec3::new(0.0, 8.0, 0.0), BodyKind::Fixed);
    let rope = jointed(
        &mut world,
        Vec3::new(1.0, 8.0, 0.0),
        Some(hook),
        JointDesc {
            kind: JointKind::Rope { max: 2.0 },
            other_anchor: Some([0.0; 3]),
            ..Default::default()
        },
        Vec3::new(0.0, 0.0, 4.0),
    );
    let spring = jointed(
        &mut world,
        Vec3::new(-1.5, 8.0, 0.0),
        Some(hook),
        JointDesc {
            kind: JointKind::Distance { min: 1.0, max: 1.5 },
            other_anchor: Some([0.0; 3]),
            ..Default::default()
        },
        Vec3::new(0.0, 6.0, 0.0),
    );
    let (mut rope_max, mut spring_range) = (0.0f32, (f32::MAX, 0.0f32));
    run(&mut physics, &mut world, |physics, _, tick| {
        rope_max = rope_max.max(physics.joint_anchor_distance(rope).unwrap());
        if tick > 0 {
            let d = physics.joint_anchor_distance(spring).unwrap();
            spring_range = (spring_range.0.min(d), spring_range.1.max(d));
        }
    });
    assert!(rope_max <= 2.0 + MM && rope_max > 1.99, "{rope_max}");
    assert!(
        spring_range.0 >= 1.0 - MM && spring_range.1 <= 1.5 + MM,
        "{spring_range:?}"
    );
}

#[test]
fn spherical_joints_limit_swing_and_twist() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Hanging below its anchor with the twist axis pointing down, pushed sideways and spun.
    let ball = jointed(
        &mut world,
        Vec3::new(0.0, 4.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Spherical {
                swing1: Some(30.0),
                swing2: Some(30.0),
                twist: Some([-15.0, 15.0]),
            },
            anchor: [0.0, 1.0, 0.0],
            axis: [0.0, -1.0, 0.0],
            ..Default::default()
        },
        Vec3::new(8.0, 0.0, 8.0),
    );
    world.get_mut::<RigidBody>(ball).unwrap().0.angular_velocity = [0.0, 10.0, 0.0];
    let (mut swing, mut twist, mut stretch) = (0.0f32, 0.0f32, 0.0f32);
    run(&mut physics, &mut world, |physics, _, tick| {
        if tick < SETTLE {
            return;
        }
        for axis in [JointAxisDesc::AngularY, JointAxisDesc::AngularZ] {
            swing = swing.max(position(physics, ball, axis).abs());
        }
        twist = twist.max(position(physics, ball, JointAxisDesc::AngularX).abs());
        stretch = stretch.max(physics.joint_anchor_distance(ball).unwrap());
    });
    assert!(
        swing < 31.0 * DEGREE && swing > 20.0 * DEGREE,
        "{}",
        swing / DEGREE
    );
    assert!(
        twist < 16.0 * DEGREE && twist > 10.0 * DEGREE,
        "{}",
        twist / DEGREE
    );
    assert!(stretch < MM, "the anchors stay together: {stretch}");
}

#[test]
fn generic_joints_lock_limit_or_free_each_axis() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Free to spin about X, sliding up to 0.5 m either way along Y, everything else locked.
    let cart = jointed(
        &mut world,
        Vec3::new(0.0, 3.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Generic {
                axes: [
                    AxisMode::Locked,
                    AxisMode::Limited([-0.5, 0.5]),
                    AxisMode::Locked,
                    AxisMode::Free,
                    AxisMode::Locked,
                    AxisMode::Locked,
                ],
            },
            ..Default::default()
        },
        Vec3::new(2.0, -3.0, 2.0),
    );
    world.get_mut::<RigidBody>(cart).unwrap().0.angular_velocity = [3.0, 0.0, 0.0];
    let (mut slide, mut locked, mut spun) = (0.0f32, 0.0f32, 0.0f32);
    run(&mut physics, &mut world, |physics, _, _| {
        slide = slide.max(position(physics, cart, JointAxisDesc::LinearY).abs());
        for axis in [JointAxisDesc::LinearX, JointAxisDesc::LinearZ] {
            locked = locked.max(position(physics, cart, axis).abs() / MM);
        }
        for axis in [JointAxisDesc::AngularY, JointAxisDesc::AngularZ] {
            locked = locked.max(position(physics, cart, axis).abs() / DEGREE);
        }
        spun = spun.max(position(physics, cart, JointAxisDesc::AngularX).abs());
    });
    assert!((slide - 0.5).abs() < MM, "{slide}");
    assert!(locked < 1.0, "{locked}");
    assert!(spun > FRAC_PI_2, "the free axis turns: {spun}");
}

#[test]
fn motors_reach_their_targets() {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    let motor = |axis, target_position, target_velocity, stiffness, damping| JointMotorDesc {
        axis,
        target_position,
        target_velocity,
        stiffness,
        damping,
        ..Default::default()
    };
    // A wheel spinning at 90°/s, an arm driven to 60°, and a piston driven to 0.75 m.
    let wheel = jointed(
        &mut world,
        Vec3::new(-3.0, 0.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Revolute { limits: None },
            motors: vec![motor(JointAxisDesc::AngularX, 0.0, 90.0, 0.0, 10.0)],
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let arm = jointed(
        &mut world,
        Vec3::new(0.0, 0.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Revolute { limits: None },
            anchor: [0.0, -0.5, 0.0],
            axis: [0.0, 0.0, 1.0],
            motors: vec![motor(JointAxisDesc::AngularX, 60.0, 0.0, 200.0, 30.0)],
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let piston = jointed(
        &mut world,
        Vec3::new(3.0, 0.0, 0.0),
        None,
        JointDesc {
            kind: JointKind::Prismatic { limits: None },
            axis: [0.0, 1.0, 0.0],
            motors: vec![JointMotorDesc {
                model: MotorModelDesc::Force,
                max_force: Some(1_000.0),
                ..motor(JointAxisDesc::LinearX, 0.75, 0.0, 400.0, 60.0)
            }],
            ..Default::default()
        },
        Vec3::ZERO,
    );
    let mut previous = 0.0;
    let mut wheel_speed = 0.0;
    run(&mut physics, &mut world, |physics, _, tick| {
        let angle = position(physics, wheel, JointAxisDesc::AngularX);
        if tick == 598 {
            previous = angle;
        } else if tick == 599 {
            let mut step = angle - previous;
            if step < -std::f32::consts::PI {
                step += std::f32::consts::TAU;
            }
            wheel_speed = step / FRAME.as_secs_f32();
        }
    });
    assert!(
        (wheel_speed - 90.0 * DEGREE).abs() < 0.02 * 90.0 * DEGREE,
        "{} °/s",
        wheel_speed / DEGREE
    );
    let angle = position(&physics, arm, JointAxisDesc::AngularX);
    assert!((angle - 60.0 * DEGREE).abs() < DEGREE, "{}", angle / DEGREE);
    let extension = position(&physics, piston, JointAxisDesc::LinearX);
    assert!((extension - 0.75).abs() < MM, "{extension}");

    // Retargeting moves the arm to -20°; axes without a motor refuse.
    assert!(physics.set_joint_motor_target(arm, JointAxisDesc::AngularX, -20.0 * DEGREE, 0.0));
    assert!(!physics.set_joint_motor_target(arm, JointAxisDesc::LinearY, 1.0, 0.0));
    for _ in 0..300 {
        physics.step(&mut world, FRAME);
    }
    let angle = position(&physics, arm, JointAxisDesc::AngularX);
    assert!((angle + 20.0 * DEGREE).abs() < DEGREE, "{}", angle / DEGREE);
}

#[test]
fn joints_break_above_their_force() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // 0.5 m boxes of density 1 weigh 0.125 kg: 1.23 N under gravity.
    let hang = |world: &mut World, x: f32, break_force: f32| {
        jointed(
            world,
            Vec3::new(x, 5.0, 0.0),
            None,
            JointDesc {
                break_force: Some(break_force),
                ..Default::default()
            },
            Vec3::ZERO,
        )
    };
    let weak = hang(&mut world, -2.0, 0.5);
    let strong = hang(&mut world, 2.0, 5.0);
    let mut broken = Vec::new();
    for _ in 0..120 {
        physics.begin_frame();
        physics.step_fixed(&mut world);
        broken.extend_from_slice(physics.broken_joints());
    }
    assert_eq!(
        broken,
        [JointBroken {
            entity: weak,
            other: None
        }]
    );
    assert!(!physics.has_joint(weak) && physics.has_joint(strong));
    let y = |e| world.get::<Transform>(e).unwrap().translation.y;
    assert!(y(weak) < 0.0, "falls once broken: {}", y(weak));
    assert!((y(strong) - 5.0).abs() < 0.01);

    // A broken joint stays broken; removing the component and adding it again rejoins.
    world.remove::<Joint>(weak);
    physics.step(&mut world, FRAME);
    world
        .insert(weak, Joint::new(JointDesc::default()))
        .unwrap();
    physics.step(&mut world, FRAME);
    assert!(physics.has_joint(weak));
}

#[test]
fn multibody_chains_are_stiff_and_must_be_trees() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Ten links hanging from the world, each hinged about Z to the one above.
    let mut links = Vec::new();
    let mut parent = None;
    for i in 0..10 {
        let link = jointed(
            &mut world,
            Vec3::new(0.6 * (i + 1) as f32, 10.0, 0.0),
            parent,
            JointDesc {
                kind: JointKind::Revolute { limits: None },
                anchor: [-0.3, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                solver: JointSolver::Multibody,
                ..Default::default()
            },
            Vec3::ZERO,
        );
        links.push(link);
        parent = Some(link);
    }
    let mut stretch = 0.0f32;
    run(&mut physics, &mut world, |physics, _, tick| {
        if tick > 0 {
            for &link in &links {
                stretch = stretch.max(physics.joint_anchor_distance(link).unwrap());
            }
        }
    });
    assert!(stretch < MM, "{stretch}");
    let bottom = world.get::<Transform>(links[9]).unwrap().translation;
    assert!(bottom.y < 5.0, "the chain hangs down: {bottom}");

    // Closing a loop is refused (the joint is skipped, nothing panics).
    let first = links[0];
    world
        .insert(
            links[9],
            Joint::to(
                first,
                JointDesc {
                    solver: JointSolver::Multibody,
                    ..Default::default()
                },
            ),
        )
        .unwrap();
    physics.step(&mut world, FRAME);
    assert!(physics.has_joint(first));
}

#[test]
fn joints_follow_despawns_snapshots_and_scene_ids() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let hook = body(&mut world, Vec3::new(0.0, 5.0, 0.0), BodyKind::Fixed);
    let bob = jointed(
        &mut world,
        Vec3::new(1.0, 5.0, 0.0),
        Some(hook),
        JointDesc {
            kind: JointKind::Spherical {
                swing1: None,
                swing2: None,
                twist: None,
            },
            other_anchor: Some([0.0; 3]),
            ..Default::default()
        },
        Vec3::ZERO,
    );
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
    }
    let snapshot = physics.snapshot(&world);
    let run = |physics: &mut Physics, world: &mut World| {
        for _ in 0..60 {
            physics.step(world, FRAME);
        }
        *world.get::<Transform>(bob).unwrap()
    };
    let first = run(&mut physics, &mut world);
    physics.restore(&mut world, &snapshot);
    assert_eq!(run(&mut physics, &mut world), first, "joints rewind too");
    assert!((physics.joint_anchor_distance(bob).unwrap()) < MM);

    world.despawn(hook);
    physics.step(&mut world, FRAME);
    assert!(!physics.has_joint(bob), "the other body is gone");

    // A joint naming its other entity by scene id waits for it.
    let mut world = World::new();
    let mut physics = Physics::default();
    let swing = jointed(
        &mut world,
        Vec3::new(1.0, 5.0, 0.0),
        None,
        JointDesc {
            other: Some(42),
            ..Default::default()
        },
        Vec3::ZERO,
    );
    physics.step(&mut world, FRAME);
    assert!(!physics.has_joint(swing));
    let beam = body(&mut world, Vec3::new(0.0, 5.0, 0.0), BodyKind::Fixed);
    ackee_scene::ids::assign_scene_id(&mut world, beam, Some(42));
    physics.step(&mut world, FRAME);
    assert!(physics.has_joint(swing));
}
