//! Collider shapes, compound bodies and physics material combine rules.

use std::sync::Arc;
use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;
use ackee_scene::hierarchy::set_parent;

const FRAME: Duration = Duration::from_micros(16_667);

fn collider(shape: ShapeDesc) -> Collider {
    Collider(ColliderDesc {
        shape,
        ..Default::default()
    })
}

fn ground(world: &mut World) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        collider(ShapeDesc::Cuboid {
            half_extents: [30.0, 0.5, 30.0],
        }),
    ))
}

fn dynamic(world: &mut World, at: Vec3, shape: ShapeDesc) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc::default()),
        collider(shape),
    ))
}

fn position(world: &World, entity: Entity) -> Vec3 {
    ackee_scene::hierarchy::world_transform(world, entity)
        .unwrap()
        .translation
}

fn run(physics: &mut Physics, world: &mut World, frames: usize) {
    for _ in 0..frames {
        physics.step(world, FRAME);
    }
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn child_colliders_form_one_compound_body() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let floor = ground(&mut world);
    let body = world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0),
        RigidBody(RigidBodyDesc::default()),
    ));
    let cube = |density| {
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            density,
            ..Default::default()
        })
    };
    let light = world.spawn_bundle((Transform::from_xyz(-1.0, 0.0, 0.0), cube(1.0)));
    let heavy = world.spawn_bundle((Transform::from_xyz(1.0, 0.0, 0.0), cube(3.0)));
    for child in [light, heavy] {
        set_parent(&mut world, child, Some(body), false).unwrap();
    }

    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 2, "the ground and one compound body");
    assert_eq!(physics.body_entity(heavy), Some(body));
    assert_eq!(physics.body_entity(body), Some(body));
    assert!(close(physics.mass(body).unwrap(), 4.0, 1e-3));
    assert_eq!(
        physics.mass(heavy),
        physics.mass(body),
        "children report their body"
    );
    let center = physics.center_of_mass(body).unwrap();
    assert!(
        close(center.x, 0.5, 1e-3),
        "weighted toward the heavy cube: {center}"
    );

    // It falls as one piece and settles on both cubes.
    let mut touched = Vec::new();
    for _ in 0..240 {
        physics.step(&mut world, FRAME);
        touched.extend(
            physics
                .events()
                .iter()
                .filter(|e| e.started)
                .flat_map(|e| [e.a, e.b]),
        );
    }
    for child in [light, heavy] {
        assert!(
            close(position(&world, child).y, 0.5, 0.02),
            "{}",
            position(&world, child)
        );
    }
    assert!(close(
        position(&world, heavy).x - position(&world, light).x,
        2.0,
        1e-3
    ));
    assert!(touched.contains(&heavy) && touched.contains(&floor));
    assert!(
        !touched.contains(&body),
        "contacts name the collider's entity"
    );

    // Rays hit the child, and excluding the body excludes its children.
    let down = Vec3::NEG_Y;
    let hit = physics
        .raycast(position(&world, heavy) + Vec3::Y * 5.0, down, 20.0, None)
        .unwrap();
    assert_eq!(hit.entity, heavy);
    let through = physics
        .raycast(
            position(&world, heavy) + Vec3::Y * 5.0,
            down,
            20.0,
            Some(body),
        )
        .unwrap();
    assert_eq!(through.entity, floor);

    // Moving a child moves its collider; removing one takes its mass away.
    world.get_mut::<Transform>(light).unwrap().translation.x = -2.0;
    physics.step(&mut world, FRAME);
    let center = physics.center_of_mass(body).unwrap() - position(&world, body);
    assert!(close(center.x, 0.25, 0.01), "{center}");
    world.despawn(light);
    physics.step(&mut world, FRAME);
    assert!(close(physics.mass(body).unwrap(), 3.0, 1e-3));
    assert_eq!(physics.body_entity(light), None);

    // Despawning the body removes it with its colliders.
    world.despawn(heavy);
    world.despawn(body);
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 1);
    let hit = physics
        .raycast(Vec3::new(1.0, 5.0, 0.0), down, 20.0, None)
        .unwrap();
    assert_eq!(hit.entity, floor);
}

#[test]
fn a_body_with_its_own_collider_keeps_its_mass_setting() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let body = world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0),
        RigidBody(RigidBodyDesc {
            mass: Some(10.0),
            ..Default::default()
        }),
        collider(ShapeDesc::Ball { radius: 0.5 }),
    ));
    let child = world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        collider(ShapeDesc::Cuboid {
            half_extents: [0.5; 3],
        }),
    ));
    set_parent(&mut world, child, Some(body), false).unwrap();
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 1);
    assert!(close(physics.mass(body).unwrap(), 11.0, 1e-3));
}

#[test]
fn new_primitive_shapes_rest_at_their_heights() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let shapes = [
        (
            ShapeDesc::Cylinder {
                half_height: 0.5,
                radius: 0.4,
            },
            0.5,
        ),
        (
            ShapeDesc::Cone {
                half_height: 0.5,
                radius: 0.6,
            },
            0.5,
        ),
        (
            ShapeDesc::RoundCuboid {
                half_extents: [0.4; 3],
                border_radius: 0.1,
            },
            0.5,
        ),
    ];
    let bodies: Vec<(Entity, f32)> = shapes
        .into_iter()
        .enumerate()
        .map(|(i, (shape, rest))| {
            let at = Vec3::new(i as f32 * 3.0, 2.0, 0.0);
            (dynamic(&mut world, at, shape), rest)
        })
        .collect();
    run(&mut physics, &mut world, 300);
    for (body, rest) in bodies {
        let y = position(&world, body).y;
        assert!(close(y, rest, 0.02), "rests at {rest}: {y}");
    }
}

#[test]
fn height_fields_follow_their_rows_and_columns() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // Two rows along Z: 0 at -Z, 1 at +Z, so the surface climbs toward +Z; the columns are
    // equal.
    let field = world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        collider(ShapeDesc::HeightField {
            size: [10.0, 4.0, 10.0],
            rows: 2,
            columns: 3,
            heights: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        }),
    ));
    physics.step(&mut world, FRAME);
    let height_at = |physics: &Physics, x: f32, z: f32| {
        let hit = physics
            .raycast(Vec3::new(x, -20.0, z), Vec3::Y, 40.0, None)
            .expect("the field is over the ray");
        assert_eq!(hit.entity, field);
        hit.point.y
    };
    assert!(close(height_at(&physics, 0.0, -5.0), 1.0, 1e-3));
    assert!(close(height_at(&physics, 3.0, 0.0), 3.0, 1e-3));
    assert!(close(height_at(&physics, -3.0, 5.0), 5.0, 1e-3));
    assert!(
        physics
            .raycast(Vec3::new(6.0, -20.0, 0.0), Vec3::Y, 40.0, None)
            .is_none(),
        "nothing beyond its extent"
    );

    // A ball dropped on it comes to rest on the slope's surface or rolls down it, never
    // through it.
    let ball = dynamic(
        &mut world,
        Vec3::new(0.0, 6.0, 0.0),
        ShapeDesc::Ball { radius: 0.5 },
    );
    run(&mut physics, &mut world, 120);
    let at = position(&world, ball);
    assert!(
        at.y >= height_at(&physics, at.x, at.z.clamp(-5.0, 5.0)) + 0.4,
        "{at}"
    );

    // Bad grids are skipped with a warning instead of panicking.
    let bad = world.spawn_bundle((
        Transform::default(),
        collider(ShapeDesc::HeightField {
            size: [1.0; 3],
            rows: 2,
            columns: 2,
            heights: vec![0.0; 3],
        }),
    ));
    let count = physics.body_count();
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), count);
    assert_eq!(physics.body_entity(bad), None);
}

fn quad() -> MeshGeometry {
    MeshGeometry {
        vertices: vec![
            Vec3::new(-0.5, 0.0, -0.5),
            Vec3::new(0.5, 0.0, -0.5),
            Vec3::new(0.5, 0.0, 0.5),
            Vec3::new(-0.5, 0.0, 0.5),
        ],
        indices: vec![[0, 2, 1], [0, 3, 2]],
    }
}

fn cube_corners() -> Vec<Vec3> {
    (0..8)
        .map(|i| {
            Vec3::new(
                if i & 1 == 0 { -0.5 } else { 0.5 },
                if i & 2 == 0 { -0.5 } else { 0.5 },
                if i & 4 == 0 { -0.5 } else { 0.5 },
            )
        })
        .collect()
}

#[test]
fn mesh_shapes_wait_for_their_geometry_and_use_the_world_scale() {
    let mut world = World::new();
    let mut physics = Physics::default();
    // A unit quad scaled to 20 m.
    let floor = world.spawn_bundle((
        Transform::default().with_scale(Vec3::new(20.0, 1.0, 20.0)),
        collider(ShapeDesc::TriMesh {
            mesh: "models/floor.gltf".into(),
        }),
    ));
    // A hull of a unit cube's corners (and a point inside), scaled to 2 m.
    let mut corners = cube_corners();
    corners.push(Vec3::ZERO);
    let hull = convex_hull(&corners);
    assert_eq!(hull.len(), 8, "the inside point isn't a corner");
    let rock = world.spawn_bundle((
        Transform::from_xyz(3.0, 4.0, 3.0).with_scale(Vec3::splat(2.0)),
        RigidBody(RigidBodyDesc::default()),
        collider(ShapeDesc::ConvexHull {
            mesh: "models/rock.gltf".into(),
        }),
    ));

    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_count(), 0, "no geometry yet");
    world.insert(floor, ColliderMesh(Arc::new(quad()))).unwrap();
    world
        .insert(
            rock,
            ColliderMesh(Arc::new(MeshGeometry {
                vertices: hull,
                indices: Vec::new(),
            })),
        )
        .unwrap();
    run(&mut physics, &mut world, 240);
    assert_eq!(physics.body_count(), 2);
    let y = position(&world, rock).y;
    assert!(close(y, 1.0, 0.02), "a 2 m cube rests on the floor: {y}");
    assert!(
        close(physics.mass(rock).unwrap(), 8.0, 1e-2),
        "scaled volume times density"
    );
    let hit = physics
        .raycast(Vec3::new(9.0, 5.0, -9.0), Vec3::NEG_Y, 10.0, None)
        .unwrap();
    assert_eq!(hit.entity, floor, "the scaled quad reaches 9 m out");

    // Flat point sets have no hull, and broken meshes are skipped.
    assert!(convex_hull(&quad().vertices).is_empty());
    let broken = world.spawn_bundle((
        Transform::default(),
        collider(ShapeDesc::TriMesh {
            mesh: "models/broken.gltf".into(),
        }),
        ColliderMesh(Arc::new(MeshGeometry {
            vertices: quad().vertices,
            indices: vec![[0, 1, 9]],
        })),
    ));
    physics.step(&mut world, FRAME);
    assert_eq!(physics.body_entity(broken), None);
}

/// How high a ball dropped from 2 m bounces off the ground, for its restitution settings.
fn bounce(restitution: f32, rule: CombineRule) -> f32 {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world);
    let ball = world.spawn_bundle((
        Transform::from_xyz(0.0, 2.5, 0.0),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.5 },
            restitution,
            restitution_combine: rule,
            ..Default::default()
        }),
    ));
    let mut bounced = false;
    let mut peak = 0.0f32;
    for _ in 0..180 {
        physics.step(&mut world, FRAME);
        let velocity = physics.linear_velocity(ball).unwrap().y;
        bounced |= velocity > 0.1;
        if bounced {
            peak = peak.max(position(&world, ball).y - 0.5);
        }
    }
    peak
}

#[test]
fn restitution_and_friction_combine_by_rule() {
    // The ground's restitution is 0 with the default Average rule.
    let max = bounce(0.8, CombineRule::Max);
    let average = bounce(0.8, CombineRule::Average);
    let min = bounce(0.8, CombineRule::Min);
    assert!(max > 1.0, "0.8 restitution returns most of the 2 m: {max}");
    assert!(
        average > 0.2 && average < max * 0.5,
        "0.4 restitution: {average} vs {max}"
    );
    assert!(min < 0.05, "no restitution: {min}");

    // A box sliding across the ground: Min with a frictionless material keeps it going.
    let slide = |material: PhysicsMaterialDesc| {
        let mut world = World::new();
        let mut physics = Physics::default();
        ground(&mut world);
        let mut desc = ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            ..Default::default()
        };
        desc.apply_material(&material);
        let crate_ = world.spawn_bundle((
            Transform::from_xyz(-10.0, 0.5, 0.0),
            RigidBody(RigidBodyDesc {
                linear_velocity: [5.0, 0.0, 0.0],
                ..Default::default()
            }),
            Collider(desc),
        ));
        run(&mut physics, &mut world, 120);
        position(&world, crate_).x + 10.0
    };
    let ice = slide(PhysicsMaterialDesc {
        friction: 0.0,
        friction_combine: CombineRule::Min,
        ..Default::default()
    });
    let rubber = slide(PhysicsMaterialDesc {
        friction: 1.0,
        ..Default::default()
    });
    assert!(close(ice, 10.0, 0.1), "slides 2 s at 5 m/s: {ice}");
    assert!(rubber < 3.0, "friction stops it: {rubber}");
}
