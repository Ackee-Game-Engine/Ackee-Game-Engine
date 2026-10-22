use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

fn ground(world: &mut World) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [20.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ))
}

fn dynamic_box(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            ..Default::default()
        }),
    ))
}

fn character(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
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
    ))
}

fn y(world: &World, e: Entity) -> f32 {
    world.get::<Transform>(e).unwrap().translation.y
}

#[test]
fn box_falls_and_rests_on_ground() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let crate_ = dynamic_box(&mut world, Vec3::new(0.0, 5.0, 0.0));

    assert_eq!(
        physics.step(&mut world, FRAME),
        1,
        "one fixed step per 60 Hz frame"
    );
    assert_eq!(physics.body_count(), 2);
    assert!(y(&world, crate_) < 5.0, "gravity pulls the box down");
    for _ in 0..180 {
        physics.step(&mut world, FRAME);
    }
    assert!(
        (y(&world, crate_) - 0.5).abs() < 0.02,
        "box rests on the ground, y = {}",
        y(&world, crate_)
    );
    assert!(physics.linear_velocity(crate_).unwrap().length() < 0.05);
    assert!(
        physics.events().is_empty() || physics.events().iter().all(|e| !e.sensor),
        "no sensor events"
    );
}

#[test]
fn step_fixed_matches_step_and_keeps_events_for_the_frame() {
    let run = |fixed: bool| {
        let mut world = World::new();
        let mut physics = Physics::default();
        ground(&mut world);
        let crate_ = dynamic_box(&mut world, Vec3::new(0.0, 1.0, 0.0));
        let mut events = 0;
        for _ in 0..120 {
            if fixed {
                physics.begin_frame();
                physics.step_fixed(&mut world);
            } else {
                physics.step(&mut world, FRAME);
            }
            events += physics.events().len();
        }
        (*world.get::<Transform>(crate_).unwrap(), events)
    };
    assert_eq!(run(true), run(false));

    // Two fixed steps in one frame: events from both remain visible.
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    dynamic_box(&mut world, Vec3::new(0.0, 0.52, 0.0));
    physics.begin_frame();
    physics.step_fixed(&mut world);
    physics.step_fixed(&mut world);
    assert!(physics.events().iter().any(|e| e.started));
}

#[test]
fn parented_bodies_simulate_in_world_space() {
    use ackee_scene::hierarchy::{set_parent, world_transform};
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let holder = world.spawn_bundle(Transform::from_xyz(10.0, 3.0, 0.0));
    let crate_ = dynamic_box(&mut world, Vec3::new(0.0, 2.0, 0.0));
    set_parent(&mut world, crate_, Some(holder), false).unwrap();
    // The crate starts at (10, 5, 0) in world space.
    for _ in 0..240 {
        physics.step(&mut world, FRAME);
    }
    let world_pose = world_transform(&world, crate_).unwrap().translation;
    assert!(
        (world_pose.x - 10.0).abs() < 0.05 && (world_pose.y - 0.5).abs() < 0.02,
        "fell onto the ground under its parent: {world_pose}"
    );
    let local = world.get::<Transform>(crate_).unwrap().translation;
    assert!(
        (local.y + 2.5).abs() < 0.02,
        "local transform is relative to the parent: {local}"
    );
}

#[test]
fn velocity_impulse_and_teleport() {
    let mut world = World::new();
    let mut physics = Physics::new(Vec3::ZERO, FRAME);
    let ball = world.spawn_bundle((
        Transform::default(),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.5 },
            ..Default::default()
        }),
    ));
    physics.sync(&mut world);
    assert!(physics.set_linear_velocity(ball, Vec3::new(2.0, 0.0, 0.0)));
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    let x = world.get::<Transform>(ball).unwrap().translation.x;
    assert!(
        (x - 2.0).abs() < 0.05,
        "moved 2 m in 1 s without gravity: {x}"
    );

    physics.apply_impulse(ball, Vec3::new(0.0, 0.0, 10.0));
    assert!(physics.linear_velocity(ball).unwrap().z > 0.0);

    // Gameplay code teleports the body by writing its Transform.
    world.get_mut::<Transform>(ball).unwrap().translation = Vec3::new(-10.0, 3.0, 0.0);
    physics.step(&mut world, FRAME);
    let t = world.get::<Transform>(ball).unwrap().translation;
    assert!(
        (t.x + 10.0).abs() < 0.2 && (t.y - 3.0).abs() < 0.01,
        "teleported: {t}"
    );
}

#[test]
fn character_walks_is_grounded_and_blocked_by_walls() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    world.spawn_bundle((
        Transform::from_xyz(3.0, 1.0, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5, 1.0, 5.0],
            },
            ..Default::default()
        }),
    ));
    let player = character(&mut world, Vec3::new(0.0, 1.0, 0.0));
    physics.step(&mut world, FRAME);

    let dt = FRAME.as_secs_f32();
    let mut grounded = false;
    for _ in 0..120 {
        // Walk towards the wall at 3 m/s with gravity-like downward motion.
        let result = physics
            .move_character(&mut world, player, Vec3::new(3.0 * dt, -2.0 * dt, 0.0), dt)
            .unwrap();
        grounded = result.grounded;
        physics.step(&mut world, FRAME);
    }
    let t = world.get::<Transform>(player).unwrap().translation;
    assert!(grounded, "standing on the ground");
    assert!(world.get::<CharacterController>(player).unwrap().grounded);
    assert!(
        (t.y - 0.9).abs() < 0.1,
        "capsule bottom on the ground: y = {}",
        t.y
    );
    assert!(
        t.x < 2.2 && t.x > 1.5,
        "stopped by the wall at x = 2.5 minus radius: x = {}",
        t.x
    );
}

#[test]
fn character_pushes_dynamic_bodies() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let crate_ = dynamic_box(&mut world, Vec3::new(1.5, 0.5, 0.0));
    let player = character(&mut world, Vec3::new(0.0, 0.9, 0.0));
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
    }
    let start = world.get::<Transform>(crate_).unwrap().translation.x;
    let dt = FRAME.as_secs_f32();
    for _ in 0..90 {
        physics.move_character(&mut world, player, Vec3::new(2.5 * dt, -dt, 0.0), dt);
        physics.step(&mut world, FRAME);
    }
    let end = world.get::<Transform>(crate_).unwrap().translation.x;
    assert!(end > start + 0.5, "crate pushed from {start} to {end}");
}

#[test]
fn sensors_report_overlaps_and_events() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let pickup = world.spawn_bundle((
        Transform::from_xyz(2.0, 1.0, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.5 },
            sensor: true,
            ..Default::default()
        }),
    ));
    let player = character(&mut world, Vec3::new(0.0, 0.9, 0.0));
    physics.step(&mut world, FRAME);
    assert!(physics.overlapping(pickup).is_empty());

    let dt = FRAME.as_secs_f32();
    let mut started = false;
    for _ in 0..60 {
        physics.move_character(&mut world, player, Vec3::new(3.0 * dt, 0.0, 0.0), dt);
        physics.step(&mut world, FRAME);
        started |= physics
            .events()
            .iter()
            .any(|e| e.started && e.sensor && [e.a, e.b].contains(&pickup));
        if !physics.overlapping(pickup).is_empty() {
            break;
        }
    }
    assert_eq!(physics.overlapping(pickup), vec![player]);
    assert_eq!(physics.overlapping(player), vec![pickup]);
    assert!(started, "a sensor start event was reported");
    let x = world.get::<Transform>(player).unwrap().translation.x;
    assert!(x < 2.0, "sensors don't block the character (x = {x})");
}

#[test]
fn raycasts_hit_the_closest_solid() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    let crate_ = dynamic_box(&mut world, Vec3::new(0.0, 3.0, 0.0));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 1.0 },
            sensor: true,
            ..Default::default()
        }),
    ));
    // New bodies become queryable once a step has updated the broad phase.
    physics.step(&mut world, FRAME);

    let hit = physics
        .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 100.0, None)
        .expect("hits the crate");
    assert_eq!(hit.entity, crate_, "sensor above is ignored");
    let top = world.get::<Transform>(crate_).unwrap().translation.y + 0.5;
    assert!(
        (hit.distance - (10.0 - top)).abs() < 0.01,
        "distance {} (crate top at {top})",
        hit.distance
    );
    assert!((hit.normal - Vec3::Y).length() < 1e-3);

    let hit = physics
        .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 100.0, Some(crate_))
        .unwrap();
    assert_eq!(hit.entity, floor, "excluded entity is skipped");
    assert!(
        physics
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::Y, 100.0, None)
            .is_none()
    );
}

#[test]
fn rewound_poses_move_bodies_for_ray_casts_only() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    // A box floating at x = 5 with a second collider on a child a metre above it.
    let crate_ = world.spawn_bundle((
        Transform::from_xyz(5.0, 3.0, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Kinematic,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            ..Default::default()
        }),
    ));
    let lid = world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        ackee_scene::hierarchy::Parent(crate_),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.25 },
            ..Default::default()
        }),
    ));
    physics.step(&mut world, FRAME);
    let down = |physics: &Physics, x: f32| {
        physics.raycast(Vec3::new(x, 10.0, 0.0), Vec3::NEG_Y, 100.0, None)
    };
    assert_eq!(down(&physics, 5.0).unwrap().entity, lid);
    assert_eq!(down(&physics, 0.0).unwrap().entity, floor);

    // Seen at x = 0, rotated a quarter turn about Z: the lid sticks out along -X there.
    physics.set_rewound_poses(vec![(
        crate_,
        Vec3::new(0.0, 3.0, 0.0),
        ackee_core::math::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
    )]);
    let hit = down(&physics, 0.0).expect("the rewound box");
    assert_eq!(hit.entity, crate_);
    assert!(
        (hit.distance - 6.5).abs() < 0.01,
        "top face at 3.5: {}",
        hit.distance
    );
    let hit = down(&physics, -1.0).expect("the lid, where the turn put it");
    assert_eq!(hit.entity, lid);
    assert_eq!(
        down(&physics, 5.0).unwrap().entity,
        floor,
        "not where it really is"
    );
    // The shooter's own body is never rewound or hit.
    assert_eq!(
        physics
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 100.0, Some(crate_))
            .unwrap()
            .entity,
        floor
    );
    // Other queries and the simulation still see the present.
    assert_eq!(world.get::<Transform>(crate_).unwrap().translation.x, 5.0);

    physics.clear_rewound_poses();
    assert!(physics.rewound_poses().is_empty());
    assert_eq!(down(&physics, 5.0).unwrap().entity, lid);
    assert_eq!(down(&physics, 0.0).unwrap().entity, floor);
}

#[test]
fn despawned_entities_leave_the_simulation() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let crate_ = dynamic_box(&mut world, Vec3::new(0.0, 2.0, 0.0));
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 2);
    world.despawn(crate_);
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 1);
    physics.clear();
    assert_eq!(physics.body_count(), 0);
}

#[test]
fn nested_dynamic_bodies_write_back_parents_first() {
    use ackee_scene::hierarchy::{set_parent, world_transform};

    // Several parent/child pairs of falling bodies, so a write-back in arbitrary order would put
    // some children back before their parents moved.
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let mut children = Vec::new();
    for i in 0..8 {
        let parent = dynamic_box(&mut world, Vec3::new(i as f32 * 3.0, 4.0, 0.0));
        let child = dynamic_box(&mut world, Vec3::new(i as f32 * 3.0, 6.0, 0.0));
        set_parent(&mut world, child, Some(parent), true).unwrap();
        children.push(child);
    }
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
        for &child in &children {
            let written = world_transform(&world, child).unwrap().translation;
            let (simulated, _) = physics.body_pose(child).unwrap();
            assert!(
                written.distance(simulated) < 1e-4,
                "written {written}, simulated {simulated}"
            );
        }
    }
}

/// A fixed collider under a group, as a level's pieces are: moving the group (or the piece)
/// moves the collider at the next sync, whether or not anything advances the world's change
/// tick in between, and a piece nothing moved stays where it is.
#[test]
fn fixed_colliders_follow_their_group_whatever_the_change_tick() {
    use ackee_scene::hierarchy::set_parent;
    for advance_ticks in [false, true] {
        let mut world = World::new();
        let mut physics = Physics::new(Vec3::ZERO, FRAME);
        let group = world.spawn_bundle((Transform::default(),));
        let wall = |world: &mut World, x: f32| {
            let piece = world.spawn_bundle((
                Transform::from_xyz(x, 0.0, 0.0),
                Collider(ColliderDesc {
                    shape: ShapeDesc::Cuboid {
                        half_extents: [0.5, 2.0, 2.0],
                    },
                    ..Default::default()
                }),
            ));
            set_parent(world, piece, Some(group), false).unwrap();
            piece
        };
        let near = wall(&mut world, 5.0);
        let far = wall(&mut world, 20.0);
        let hit = |physics: &Physics| {
            physics
                .raycast(Vec3::ZERO, Vec3::X, 100.0, None)
                .map(|hit| (hit.entity, hit.point.x))
        };
        let tick = |world: &mut World| {
            if advance_ticks {
                world.increment_change_tick();
            }
        };
        physics.step(&mut world, FRAME);
        assert_eq!(hit(&physics).map(|h| h.0), Some(near));
        // Syncs with nothing moved leave the pieces alone.
        for _ in 0..3 {
            tick(&mut world);
            physics.step(&mut world, FRAME);
        }
        let (entity, x) = hit(&physics).unwrap();
        assert_eq!(entity, near);
        assert!((x - 4.5).abs() < 1e-3, "{x}");
        // The group moves up out of the ray's way: both pieces go with it.
        tick(&mut world);
        world.get_mut::<Transform>(group).unwrap().translation.y = 10.0;
        tick(&mut world);
        physics.step(&mut world, FRAME);
        assert_eq!(hit(&physics), None, "ticks advanced: {advance_ticks}");
        // One piece comes back down on its own.
        tick(&mut world);
        world.get_mut::<Transform>(far).unwrap().translation.y = -10.0;
        tick(&mut world);
        physics.step(&mut world, FRAME);
        let (entity, x) = hit(&physics).unwrap();
        assert_eq!(entity, far, "ticks advanced: {advance_ticks}");
        assert!((x - 19.5).abs() < 1e-3, "{x}");
    }
}

/// A kinematic platform: a flat box moved by its `Transform`, as gameplay moves a lift.
fn platform(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Kinematic,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [2.0, 0.25, 2.0],
            },
            ..Default::default()
        }),
    ))
}

fn at(world: &World, e: Entity) -> Vec3 {
    world.get::<Transform>(e).unwrap().translation
}

/// Phase 39d: a character standing on a lift arrives with it, and doesn't slide off a moving
/// platform; on fixed ground nothing changes.
#[test]
fn a_character_rides_a_lift_and_a_moving_platform() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let lift = platform(&mut world, Vec3::new(0.0, 0.25, 0.0));
    let player = character(&mut world, Vec3::new(0.0, 1.45, 0.0));
    let dt = FRAME.as_secs_f32();
    let fall = Vec3::new(0.0, -2.0 * dt, 0.0);
    // Settle onto the lift.
    for _ in 0..10 {
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    let rest = at(&world, player).y - at(&world, lift).y;
    assert!(world.get::<CharacterController>(player).unwrap().grounded);

    // The lift rises 3 m over two seconds; the character only presses down.
    for _ in 0..120 {
        world.get_mut::<Transform>(lift).unwrap().translation.y += 3.0 / 120.0;
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    let gap = at(&world, player).y - at(&world, lift).y;
    assert!(
        (gap - rest).abs() < 0.02,
        "it stays on the lift: {rest} then {gap}"
    );
    assert!(at(&world, player).x.abs() < 1e-3, "and doesn't slide");

    // The lift becomes a train: 2 m sideways, carrying the character along.
    let start = at(&world, player).x;
    for _ in 0..60 {
        world.get_mut::<Transform>(lift).unwrap().translation.x += 2.0 / 60.0;
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    let moved = at(&world, player).x - start;
    assert!((moved - 2.0).abs() < 0.02, "carried {moved} m");
    let gap = at(&world, player).y - at(&world, lift).y;
    assert!((gap - rest).abs() < 0.02, "{gap}");
}

/// Phase 39d: a crouch keeps the feet where they are, and standing up under a low ceiling is
/// refused until the character is clear of it.
#[test]
fn standing_up_under_a_low_ceiling_is_refused() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    // A ceiling 1.6 m up over x < 2.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.85, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [2.0, 0.25, 2.0],
            },
            ..Default::default()
        }),
    ));
    // Crouched (half height 0.2: 1.2 m tall) under it.
    let player = character(&mut world, Vec3::new(0.0, 0.9, 0.0));
    physics.step(&mut world, FRAME);
    let feet = |world: &World| {
        let half = match world.get::<Collider>(player).unwrap().0.shape {
            ShapeDesc::Capsule {
                half_height,
                radius,
            } => half_height + radius,
            _ => unreachable!(),
        };
        at(world, player).y - half
    };
    let before = feet(&world);
    assert!(
        physics.resize_character(&mut world, player, 0.2),
        "crouching is always allowed"
    );
    assert!((feet(&world) - before).abs() < 1e-5, "the feet stay put");
    physics.step(&mut world, FRAME);
    assert!(
        !physics.resize_character(&mut world, player, 0.5),
        "standing would put the head in the ceiling"
    );
    assert!(matches!(
        world.get::<Collider>(player).unwrap().0.shape,
        ShapeDesc::Capsule { half_height, .. } if half_height == 0.2
    ));
    // Out from under it, standing up works.
    let dt = FRAME.as_secs_f32();
    for _ in 0..60 {
        physics.move_character(&mut world, player, Vec3::new(4.0 * dt, -dt, 0.0), dt);
        physics.step(&mut world, FRAME);
    }
    assert!(at(&world, player).x > 2.5);
    let before = feet(&world);
    assert!(physics.resize_character(&mut world, player, 0.5));
    assert!((feet(&world) - before).abs() < 1e-5);
}

/// Phase 39d: rewinding to a snapshot taken on a moving lift puts back what the character was
/// riding and where the lift was then, so running the same steps again lands the character
/// exactly where it went the first time. A restore that kept the later platform record would
/// carry it by the lift's movement since the snapshot, backwards.
#[test]
fn a_restore_on_a_lift_resimulates_the_same_ride() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let lift = platform(&mut world, Vec3::new(0.0, 0.25, 0.0));
    let player = character(&mut world, Vec3::new(0.0, 1.45, 0.0));
    let dt = FRAME.as_secs_f32();
    let fall = Vec3::new(0.0, -2.0 * dt, 0.0);
    let ride = |world: &mut World, physics: &mut Physics, steps: usize| {
        let mut path = Vec::new();
        for _ in 0..steps {
            world.get_mut::<Transform>(lift).unwrap().translation.y += 0.05;
            physics.move_character(world, player, fall, dt);
            physics.step(world, FRAME);
            path.push(at(world, player));
        }
        path
    };
    // Settle onto the lift and start it moving: the character is riding it.
    for _ in 0..10 {
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    ride(&mut world, &mut physics, 10);
    let snapshot = physics.snapshot(&world);
    let lift_then = at(&world, lift);
    let first = ride(&mut world, &mut physics, 30);
    let rest = first[29].y - at(&world, lift).y;

    physics.restore(&mut world, &snapshot);
    assert_eq!(
        at(&world, lift),
        lift_then,
        "the lift is rewound with the rest"
    );
    let again = ride(&mut world, &mut physics, 30);
    assert_eq!(first, again, "the same ride, step for step");
    let gap = again[29].y - at(&world, lift).y;
    assert!((gap - rest).abs() < 1e-5, "still on the lift: {gap}");

    // A snapshot from before the character stood on anything clears the riding on restore.
    let mut world = World::new();
    let mut physics = Physics::default();
    let lift = platform(&mut world, Vec3::new(0.0, 0.25, 0.0));
    let player = character(&mut world, Vec3::new(0.0, 3.0, 0.0));
    physics.step(&mut world, FRAME);
    let airborne = physics.snapshot(&world);
    for _ in 0..60 {
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    assert!(world.get::<CharacterController>(player).unwrap().grounded);
    physics.restore(&mut world, &airborne);
    // The lift moves while the character is in the air at the snapshot: it must not be carried.
    world.get_mut::<Transform>(lift).unwrap().translation.x += 1.0;
    let before = at(&world, player);
    physics.move_character(&mut world, player, Vec3::ZERO, dt);
    let after = at(&world, player);
    assert!(
        (after.x - before.x).abs() < 1e-4,
        "not carried by a lift it wasn't on: {before} then {after}"
    );
}

/// Phase 39d: a turning platform (a turntable, a rotating bridge) carries a character standing
/// off its centre round with it, and turns the character by the same angle.
#[test]
fn a_character_rides_a_turning_platform() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let table = platform(&mut world, Vec3::new(0.0, 0.25, 0.0));
    let player = character(&mut world, Vec3::new(1.2, 1.45, 0.0));
    let dt = FRAME.as_secs_f32();
    let fall = Vec3::new(0.0, -2.0 * dt, 0.0);
    for _ in 0..10 {
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    let start = at(&world, player);
    assert!(world.get::<CharacterController>(player).unwrap().grounded);
    // A quarter turn about the vertical axis over a second.
    let steps = 60;
    for i in 1..=steps {
        let angle = std::f32::consts::FRAC_PI_2 * i as f32 / steps as f32;
        world.get_mut::<Transform>(table).unwrap().rotation =
            ackee_core::math::Quat::from_rotation_y(angle);
        physics.move_character(&mut world, player, fall, dt);
        physics.step(&mut world, FRAME);
    }
    let end = at(&world, player);
    // (1.2, 0, 0) turned a quarter about +Y is (0, 0, -1.2).
    assert!(
        end.x.abs() < 0.02 && (end.z + start.x).abs() < 0.02,
        "carried round: {start} to {end}"
    );
    assert!((end.y - start.y).abs() < 0.02, "at the same height: {end}");
    let facing = world.get::<Transform>(player).unwrap().rotation * Vec3::X;
    assert!(
        facing.x.abs() < 0.02 && (facing.z + 1.0).abs() < 0.02,
        "and turned with it: {facing}"
    );
}
