//! Phase 55's done-when: a character walking 30 km from the origin is the same walk as at the
//! origin, offset by the move. The world moves back under the camera (the floating origin,
//! ADR 0092), so everything is simulated near `(0, 0, 0)` either way: the same steps, bit for
//! bit, and the report says how far out it was.

use std::time::Duration;

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::physics::*;
use ackee_engine::render::Camera;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::FloatingOriginDesc;
use ackee_engine::world_origin::{self, WorldOrigin};

const FRAME: Duration = Duration::from_micros(16_667);

/// A floor, a walker with a camera on it, and three boxes to walk past, all `offset` from the
/// origin; the floating origin on.
fn scene(offset: Vec3) -> (World, Entity) {
    let mut world = World::new();
    world.insert_resource(Physics::default());
    world_origin::install(&mut world, Some(FloatingOriginDesc::default()), None);
    world.spawn_bundle((
        Transform::from_translation(offset + Vec3::new(0.0, -0.5, 0.0)),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [200.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ));
    for i in 0..3 {
        world.spawn_bundle((
            Transform::from_translation(offset + Vec3::new(10.0 * i as f32, 0.4, 1.5)),
            RigidBody(RigidBodyDesc::default()),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid {
                    half_extents: [0.4, 0.4, 0.4],
                },
                ..Default::default()
            }),
        ));
    }
    let walker = world.spawn_bundle((
        Transform::from_translation(offset + Vec3::new(-20.0, 1.0, 0.0)),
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
        Camera::default(),
    ));
    (world, walker)
}

/// Walks for ten seconds, the world kept under the camera; the walker's path in absolute
/// metres, and every body's final translation (local).
fn walk(offset: Vec3) -> (Vec<[f64; 3]>, Vec<Vec3>, WorldOrigin) {
    let (mut world, walker) = scene(offset);
    let dt = FRAME.as_secs_f32();
    let mut path = Vec::new();
    for tick in 0..600 {
        world_origin::update_world_origin(&mut world);
        let desired = if tick < 30 {
            Vec3::new(0.0, -2.0 * dt, 0.0)
        } else {
            Vec3::new(4.0 * dt, -2.0 * dt, 0.3 * dt)
        };
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.move_character(world, walker, desired, dt);
            physics.step(world, FRAME);
        });
        let origin = *world.resource::<WorldOrigin>().unwrap();
        let at = world.get::<Transform>(walker).unwrap().translation;
        path.push(origin.absolute(at));
    }
    let mut bodies: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(e, t)| (e, t.translation))
        .collect();
    bodies.sort_by_key(|(e, _)| e.to_bits());
    let origin = *world.resource::<WorldOrigin>().unwrap();
    (path, bodies.into_iter().map(|(_, t)| t).collect(), origin)
}

#[test]
fn a_walk_30_km_out_is_the_walk_at_the_origin_offset_by_the_move() {
    // Both offsets well past the 2,048 m threshold. The walk was first written 2,048 m out
    // in z, exactly on the threshold: a rebase moves an axis only past it (`> threshold`), the
    // walker starts at exactly 2,048 m and only walks back towards the origin, so the origin
    // never moved in z and the expectation that it did was wrong.
    let far = Vec3::new(30_720.0, 0.0, -3_072.0);
    let (near_path, near_bodies, near_origin) = walk(Vec3::ZERO);
    let (far_path, far_bodies, far_origin) = walk(far);
    assert!(
        !near_origin.moved(),
        "the walk at the origin never strays far enough to move it"
    );
    assert_eq!(
        far_origin.offset,
        [30_720.0, 0.0, -3_072.0],
        "moved once, under the camera"
    );
    assert_eq!(far_origin.epoch, 1);
    // Every body ends where it does at the origin, to the bit: the same simulation.
    assert_eq!(near_bodies, far_bodies);
    // And the walker's absolute path is the one at the origin, offset by the move: the same
    // local position with the origin added, to the bit. (Taking the origin off again in `f64`
    // need not give the local position back exactly, so it is added on both sides.)
    for (near, far_at) in near_path.iter().zip(&far_path) {
        assert_eq!(far_at[0], 30_720.0 + near[0]);
        assert_eq!(far_at[2], -3_072.0 + near[2]);
        assert_eq!(far_at[1], near[1]);
    }
    // It walked: 38 m east at its pace, a little less for the boxes it shoulders past (about
    // 33 m on Windows).
    assert!(
        near_path.last().unwrap()[0] > 10.0,
        "{:?}",
        near_path.last()
    );
}

/// Phase 55c: a rebase moves the navigation mesh with the world, so an agent's path query
/// answers the same after it: the same corners, moved with everything else.
#[test]
fn a_path_query_answers_the_same_after_a_rebase() {
    use ackee_engine::game::{GameAssets, GamePlugin};
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/large_worlds/navigation");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
            environment: (
                navigation: Some((
                    agents: [(name: "walker", radius: 0.4, height: 1.8, step_height: 0.4)],
                    bounds: Some((min: (-15.0, -1.0, -15.0), max: (15.0, 5.0, 15.0))),
                    tile_size: 32,
                )),
            ),
            entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (15.0, 0.5, 15.0))))),
                (name: Some("Wall"), transform: (translation: (0.0, 1.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (6.0, 1.5, 0.25))))),
            ],
        )"#,
    )
    .unwrap();
    let mut app = ackee_engine::App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().expect("the scene starts");
    sim.step().unwrap();
    let path = |world: &World, from: Vec3, to: Vec3| -> Vec<Vec3> {
        let nav = world
            .resource::<ackee_engine::nav::NavWorld>()
            .expect("the scene's navigation");
        let path = nav.find_path(0, from, to).expect("a path");
        assert!(!path.partial);
        path.points.iter().map(|p| p.pos).collect()
    };
    // Round the wall, from in front of it to behind it.
    let (from, to) = (Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 5.0));
    let before = path(sim.world(), from, to);
    assert!(before.len() > 2, "it goes round: {before:?}");

    assert!(world_origin::rebase_to(
        sim.world_mut(),
        [8192.0, 0.0, -4096.0]
    ));
    let delta = Vec3::new(8192.0, 0.0, -4096.0);
    let after = path(sim.world(), from - delta, to - delta);
    assert_eq!(before.len(), after.len(), "{before:?} then {after:?}");
    for (a, b) in before.iter().zip(&after) {
        assert!((*a - delta - *b).abs().max_element() < 5e-3, "{a} then {b}");
    }
    // And the steps after the rebase find it where the colliders are now.
    for _ in 0..3 {
        sim.step().unwrap();
    }
    let again = path(sim.world(), from - delta, to - delta);
    assert_eq!(again.len(), before.len());
    for (a, b) in before.iter().zip(&again) {
        assert!((*a - delta - *b).abs().max_element() < 5e-3, "{a} then {b}");
    }
}
