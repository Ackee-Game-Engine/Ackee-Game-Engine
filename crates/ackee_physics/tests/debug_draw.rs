//! Physics debug lines: collider outlines where the colliders are, joints, contacts, axes and
//! bounding boxes by mode.

use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

fn spawn(world: &mut World, at: Vec3, shape: ShapeDesc, body: Option<RigidBodyDesc>) -> Entity {
    let entity = world.spawn_bundle((
        Transform::from_translation(at),
        Collider(ColliderDesc {
            shape,
            ..Default::default()
        }),
    ));
    if let Some(body) = body {
        world.insert(entity, RigidBody(body)).unwrap();
    }
    entity
}

fn only(mode: impl FnOnce(&mut PhysicsDebugMode)) -> PhysicsDebugMode {
    let mut m = PhysicsDebugMode {
        colliders: false,
        body_axes: false,
        joints: false,
        contacts: false,
        bounding_boxes: false,
    };
    mode(&mut m);
    m
}

#[test]
fn collider_outlines_trace_their_shapes() {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    spawn(
        &mut world,
        Vec3::new(5.0, 0.0, 0.0),
        ShapeDesc::Ball { radius: 1.5 },
        Some(RigidBodyDesc::default()),
    );
    spawn(
        &mut world,
        Vec3::new(-5.0, 0.0, 0.0),
        ShapeDesc::Cuboid {
            half_extents: [1.0, 2.0, 3.0],
        },
        None,
    );
    physics.step(&mut world, FRAME);

    assert!(physics.debug_lines(only(|_| {})).is_empty());
    let lines = physics.debug_lines(only(|m| m.colliders = true));
    let (ball, cuboid): (Vec<&PhysicsDebugLine>, Vec<&PhysicsDebugLine>) =
        lines.iter().partition(|l| l.from.x > 0.0);
    assert!(
        ball.len() > 12 && cuboid.len() >= 12,
        "{} {}",
        ball.len(),
        cuboid.len()
    );
    for line in &ball {
        for point in [line.from, line.to] {
            let distance = point.distance(Vec3::new(5.0, 0.0, 0.0));
            assert!((distance - 1.5).abs() < 0.01, "on the sphere: {distance}");
        }
    }
    let corners = Vec3::new(1.0, 2.0, 3.0);
    for line in &cuboid {
        for point in [line.from, line.to] {
            let local = (point - Vec3::new(-5.0, 0.0, 0.0)).abs();
            assert!(local.cmple(corners + 1e-4).all(), "inside the box: {local}");
            let on_faces = (local - corners).abs().cmplt(Vec3::splat(1e-4));
            assert!(on_faces.bitmask().count_ones() >= 2, "on an edge: {local}");
        }
    }
    // Colors are opaque and differ between the dynamic ball and the fixed box.
    assert!(lines.iter().all(|l| l.color[3] > 0.0));
    assert_ne!(ball[0].color, cuboid[0].color);

    // Bounding boxes and body axes add their own lines.
    assert_eq!(
        physics.debug_lines(only(|m| m.bounding_boxes = true)).len(),
        24
    );
    // Three axes per body: the ball's, and the fixed body the box collider makes.
    let axes = physics.debug_lines(only(|m| m.body_axes = true));
    assert_eq!(axes.len(), 6);
    for center in [Vec3::new(5.0, 0.0, 0.0), Vec3::new(-5.0, 0.0, 0.0)] {
        assert_eq!(
            axes.iter()
                .filter(|l| l.from.distance(center) < 1e-4)
                .count(),
            3
        );
    }
}

#[test]
fn joints_and_contacts_show_when_asked() {
    let mut world = World::new();
    let mut physics = Physics::default();
    spawn(
        &mut world,
        Vec3::new(0.0, -0.5, 0.0),
        ShapeDesc::Cuboid {
            half_extents: [10.0, 0.5, 10.0],
        },
        None,
    );
    spawn(
        &mut world,
        Vec3::new(0.0, 0.5, 0.0),
        ShapeDesc::Cuboid {
            half_extents: [0.5; 3],
        },
        Some(RigidBodyDesc::default()),
    );
    let lamp = spawn(
        &mut world,
        Vec3::new(4.0, 3.0, 0.0),
        ShapeDesc::Ball { radius: 0.2 },
        Some(RigidBodyDesc::default()),
    );
    world
        .insert(
            lamp,
            Joint::new(JointDesc {
                kind: JointKind::Rope { max: 1.0 },
                other_anchor: Some([4.0, 4.0, 0.0]),
                ..Default::default()
            }),
        )
        .unwrap();
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    let joints = physics.debug_lines(only(|m| m.joints = true));
    assert!(!joints.is_empty());
    assert!(
        joints
            .iter()
            .any(|l| l.from.distance(Vec3::new(4.0, 4.0, 0.0)) < 0.05
                || l.to.distance(Vec3::new(4.0, 4.0, 0.0)) < 0.05),
        "a line reaches the rope's anchor: {joints:?}"
    );
    let contacts = physics.debug_lines(only(|m| m.contacts = true));
    assert!(!contacts.is_empty(), "the resting box touches the ground");
    assert!(contacts.iter().all(|l| l.from.y.abs() < 0.2));
    // Axes for the ground, the box and the lamp; the anchor body for joints to the world draws
    // none.
    assert_eq!(physics.debug_lines(only(|m| m.body_axes = true)).len(), 9);
}
