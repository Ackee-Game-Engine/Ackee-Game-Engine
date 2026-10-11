//! Shape casts, point projection, contact manifolds and contact force events.

use std::time::Duration;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

fn collider(shape: ShapeDesc) -> ColliderDesc {
    ColliderDesc {
        shape,
        ..Default::default()
    }
}

fn fixed(world: &mut World, at: Vec3, desc: ColliderDesc) -> Entity {
    world.spawn_bundle((Transform::from_translation(at), Collider(desc)))
}

fn ground(world: &mut World) -> Entity {
    fixed(
        world,
        Vec3::new(0.0, -0.5, 0.0),
        collider(ShapeDesc::Cuboid {
            half_extents: [20.0, 0.5, 20.0],
        }),
    )
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn shape_casts_find_the_first_solid_collider() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    let shelf = fixed(
        &mut world,
        Vec3::new(3.0, 2.0, 0.0),
        ColliderDesc {
            layer: "shelf".into(),
            ..collider(ShapeDesc::Cuboid {
                half_extents: [1.0, 0.1, 1.0],
            })
        },
    );
    let _sensor = fixed(
        &mut world,
        Vec3::new(0.0, 3.0, 0.0),
        ColliderDesc {
            sensor: true,
            ..collider(ShapeDesc::Ball { radius: 1.0 })
        },
    );
    let layers = CollisionLayers::new(&["shelf".to_owned()], &[]).unwrap();
    physics.set_collision_layers(&world, layers.clone());
    physics.step(&mut world, FRAME);

    // A 0.5 m ball dropped from 10 m touches the floor after 9.5 m, through the sensor.
    let ball = ShapeDesc::Ball { radius: 0.5 };
    let down = |physics: &Physics, x: f32, mask| {
        physics.shape_cast(
            &ball,
            Vec3::new(x, 10.0, 0.0),
            Quat::IDENTITY,
            Vec3::NEG_Y,
            20.0,
            None,
            mask,
        )
    };
    let hit = down(&physics, 0.0, LayerMask::ALL).unwrap();
    assert_eq!(hit.entity, floor);
    assert!(close(hit.distance, 9.5, 1e-3), "{}", hit.distance);
    assert!(hit.point.distance(Vec3::ZERO) < 5e-3, "{}", hit.point);
    assert!(hit.normal.distance(Vec3::Y) < 1e-3);
    assert!(!hit.started_inside);

    // Over the shelf: the shelf first, unless the mask leaves its layer out.
    let hit = down(&physics, 3.0, LayerMask::ALL).unwrap();
    assert_eq!(hit.entity, shelf);
    assert!(close(hit.distance, 7.4, 1e-3), "{}", hit.distance);
    assert_eq!(
        down(&physics, 3.0, layers.mask(&["default"]))
            .unwrap()
            .entity,
        floor
    );
    assert!(down(&physics, 3.0, layers.mask(&["default"])).is_some());
    assert!(
        physics
            .shape_cast(
                &ball,
                Vec3::new(3.0, 10.0, 0.0),
                Quat::IDENTITY,
                Vec3::NEG_Y,
                5.0,
                None,
                LayerMask::ALL
            )
            .is_none(),
        "out of range"
    );

    // A rotated box: a 2 m long plank lying along X, cast sideways at a wall.
    let wall = fixed(
        &mut world,
        Vec3::new(10.0, 5.0, 0.0),
        collider(ShapeDesc::Cuboid {
            half_extents: [0.5, 5.0, 5.0],
        }),
    );
    physics.step(&mut world, FRAME);
    let plank = ShapeDesc::Cuboid {
        half_extents: [0.1, 1.0, 0.1],
    };
    let hit = physics
        .shape_cast(
            &plank,
            Vec3::new(0.0, 5.0, 0.0),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::X,
            50.0,
            None,
            LayerMask::ALL,
        )
        .unwrap();
    assert_eq!(hit.entity, wall);
    assert!(
        close(hit.distance, 8.5, 1e-3),
        "turned, it reaches 1 m ahead: {}",
        hit.distance
    );

    // Starting inside (moving further in), and shapes that can't be cast.
    let inside = physics
        .shape_cast(
            &ball,
            Vec3::new(0.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::NEG_Y,
            5.0,
            None,
            LayerMask::ALL,
        )
        .unwrap();
    assert!(inside.started_inside && inside.distance == 0.0);
    let hull = ShapeDesc::ConvexHull {
        mesh: "rock.gltf".into(),
    };
    assert!(
        physics
            .shape_cast(
                &hull,
                Vec3::new(0.0, 10.0, 0.0),
                Quat::IDENTITY,
                Vec3::NEG_Y,
                20.0,
                None,
                LayerMask::ALL
            )
            .is_none()
    );
}

#[test]
fn points_project_onto_the_closest_solid_surface() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let block = fixed(
        &mut world,
        Vec3::ZERO,
        collider(ShapeDesc::Cuboid {
            half_extents: [1.0; 3],
        }),
    );
    physics.step(&mut world, FRAME);

    let outside = physics
        .project_point(Vec3::new(3.0, 0.5, 0.0), 10.0, true, LayerMask::ALL)
        .unwrap();
    assert_eq!(outside.entity, block);
    assert!(outside.point.distance(Vec3::new(1.0, 0.5, 0.0)) < 1e-4);
    assert!(!outside.inside && close(outside.distance, 2.0, 1e-4));
    assert!(
        physics
            .project_point(Vec3::new(3.0, 0.5, 0.0), 1.0, true, LayerMask::ALL)
            .is_none(),
        "beyond max distance"
    );

    let solid = physics
        .project_point(Vec3::new(0.2, 0.0, 0.0), 10.0, true, LayerMask::ALL)
        .unwrap();
    assert!(solid.inside && solid.distance == 0.0);
    assert_eq!(solid.point, Vec3::new(0.2, 0.0, 0.0));
    let hollow = physics
        .project_point(Vec3::new(0.2, 0.0, 0.0), 10.0, false, LayerMask::ALL)
        .unwrap();
    assert!(hollow.inside);
    assert!(
        hollow.point.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-4,
        "{}",
        hollow.point
    );
    assert!(
        physics
            .project_point(Vec3::new(3.0, 0.5, 0.0), 10.0, true, LayerMask::NONE)
            .is_none()
    );
}

#[test]
fn contacts_describe_how_a_resting_box_touches_the_ground() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    // A 1 kg cube resting on the floor.
    let cube = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        RigidBody(RigidBodyDesc {
            can_sleep: false,
            ..Default::default()
        }),
        Collider(collider(ShapeDesc::Cuboid {
            half_extents: [0.5; 3],
        })),
    ));
    for _ in 0..120 {
        physics.step(&mut world, FRAME);
    }
    let contacts = physics.contacts(cube);
    assert_eq!(contacts.len(), 1);
    let contact = &contacts[0];
    assert_eq!(contact.other, floor);
    assert!(
        contact.normal.distance(Vec3::NEG_Y) < 1e-3,
        "toward the floor: {}",
        contact.normal
    );
    assert!(contact.points.len() >= 4, "{:?}", contact.points);
    for point in &contact.points {
        assert!(close(point.point.y, 0.0, 0.01), "{}", point.point);
        assert!(point.point.x.abs() <= 0.51 && point.point.z.abs() <= 0.51);
        assert!(point.separation < 0.01, "{}", point.separation);
    }
    // The floor holds up its weight: 9.81 N for a 60th of a second.
    let impulse: f32 = contact.points.iter().map(|p| p.impulse).sum();
    assert!(close(impulse, 9.81 / 60.0, 0.02), "{impulse}");
    assert!(
        close(contact.impulse.y, 9.81 / 60.0, 0.02),
        "{}",
        contact.impulse
    );

    // The floor sees the same contact the other way round.
    let from_floor = physics.contacts(floor);
    assert_eq!(from_floor.len(), 1);
    assert_eq!(from_floor[0].other, cube);
    assert!(from_floor[0].normal.distance(Vec3::Y) < 1e-3);
    assert!(close(from_floor[0].impulse.y, -contact.impulse.y, 1e-5));

    // Lifted away, nothing touches.
    world.get_mut::<Transform>(cube).unwrap().translation.y = 5.0;
    physics.step(&mut world, FRAME);
    assert!(physics.contacts(cube).is_empty());
}

#[test]
fn contact_force_events_report_hard_hits() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    let body = |world: &mut World, x: f32, y: f32, threshold: f32| {
        world.spawn_bundle((
            Transform::from_xyz(x, y, 0.0),
            RigidBody(RigidBodyDesc::default()),
            Collider(ColliderDesc {
                force_event_threshold: Some(threshold),
                ..collider(ShapeDesc::Cuboid {
                    half_extents: [0.5; 3],
                })
            }),
        ))
    };
    // Dropped from 10 m, it lands at 14 m/s: far over 100 N while stopping. Resting, a 1 kg box
    // weighs 9.81 N, under 100 N.
    let dropped = body(&mut world, -2.0, 10.0, 100.0);
    let resting = body(&mut world, 2.0, 0.5, 100.0);
    let mut events = Vec::new();
    for _ in 0..180 {
        physics.step(&mut world, FRAME);
        events.extend_from_slice(physics.force_events());
    }
    assert!(
        events.iter().all(|e| e.a != resting && e.b != resting),
        "{events:?}"
    );
    let landing: Vec<_> = events
        .iter()
        .filter(|e| e.a == dropped || e.b == dropped)
        .collect();
    assert!(!landing.is_empty());
    assert!(landing.iter().any(|e| e.started));
    let first = landing[0];
    assert!(first.a == floor || first.b == floor);
    assert!(
        first.total_force_magnitude > 100.0,
        "{}",
        first.total_force_magnitude
    );
    assert!(
        first.max_force_magnitude > 0.0
            && first.max_force_magnitude <= first.total_force_magnitude + 1e-3
    );

    // With a threshold of 5 N, merely resting reports too.
    let sensitive = body(&mut world, 6.0, 0.5, 5.0);
    let mut resting_events = 0;
    for _ in 0..30 {
        physics.step(&mut world, FRAME);
        resting_events += physics
            .force_events()
            .iter()
            .filter(|e| e.a == sensitive || e.b == sensitive)
            .count();
    }
    assert!(resting_events > 0);
}

/// Phase 45: a wall made since the last step isn't in the world rays search, but is among the
/// pending colliders and blocks a segment through it, whether a sync has already built it (a
/// character's move syncs) or not; a height field not built yet blocks by its bounds. The step
/// takes them in and the list empties.
#[test]
fn colliders_made_since_the_last_step_are_pending_until_it() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    physics.step(&mut world, FRAME);
    assert!(physics.pending_colliders(&world).is_empty());
    let (from, to) = (Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, -10.0));
    let through = |physics: &Physics, world: &World, mask: LayerMask| {
        let rays = physics.raycast_layers(from, to - from, 10.0, None, mask);
        let pending = physics.pending_colliders(world);
        (rays.is_some(), pending.blocks(from, to, mask, &[]))
    };

    // Not synced yet.
    let wall = fixed(
        &mut world,
        Vec3::new(0.0, 1.0, -5.0),
        collider(ShapeDesc::Cuboid {
            half_extents: [1.0, 1.0, 0.25],
        }),
    );
    assert_eq!(through(&physics, &world, LayerMask::ALL), (false, true));
    assert!(
        !physics
            .pending_colliders(&world)
            .blocks(from, to, LayerMask::ALL, &[wall])
    );
    assert!(
        !physics.pending_colliders(&world).blocks(
            from,
            Vec3::new(5.0, 1.0, -10.0),
            LayerMask::ALL,
            &[]
        ),
        "a segment that misses it"
    );
    // Synced (built into the sets) by a sync outside a step, still not in the broad phase.
    physics.sync(&mut world);
    assert_eq!(through(&physics, &world, LayerMask::ALL), (false, true));
    assert_eq!(through(&physics, &world, LayerMask::NONE), (false, false));
    // The step takes it in: rays find it and nothing is pending.
    physics.step(&mut world, FRAME);
    assert_eq!(through(&physics, &world, LayerMask::ALL), (true, false));

    // A height field not built yet: its bounds.
    world.despawn(wall);
    physics.step(&mut world, FRAME);
    let mound = fixed(
        &mut world,
        Vec3::new(0.0, 0.0, -5.0),
        collider(ShapeDesc::HeightField {
            size: [4.0, 2.0, 4.0],
            rows: 2,
            columns: 2,
            heights: vec![0.0, 1.0, 1.0, 0.0],
        }),
    );
    assert_eq!(through(&physics, &world, LayerMask::ALL), (false, true));
    assert!(
        !physics.pending_colliders(&world).blocks(
            Vec3::new(0.0, 3.0, 0.0),
            Vec3::new(0.0, 3.0, -10.0),
            LayerMask::ALL,
            &[]
        ),
        "over it"
    );
    physics.step(&mut world, FRAME);
    assert!(physics.pending_colliders(&world).is_empty());
    let _ = mound;
}
