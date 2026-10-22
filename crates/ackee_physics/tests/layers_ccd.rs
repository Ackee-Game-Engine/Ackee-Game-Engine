//! Collision layers (the filter matrix, layer masks on queries, changing layers live) and
//! continuous collision detection.

use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn pair(a: &str, b: &str) -> [String; 2] {
    [a.to_owned(), b.to_owned()]
}

/// `default`, `player`, `pickup`, `debris` and `ghost`: players pass through pickups, debris
/// through debris, and ghosts through everything.
fn game_layers() -> CollisionLayers {
    let mut layers = CollisionLayers::new(
        &names(&["player", "pickup", "debris", "ghost"]),
        &[pair("player", "pickup"), pair("debris", "debris")],
    )
    .unwrap();
    let ghost = layers.index("ghost").unwrap();
    for other in 0..layers.names().len() {
        layers.set_collides(ghost, other, false);
    }
    layers
}

fn cuboid(world: &mut World, at: Vec3, half: Vec3, layer: &str, body: Option<BodyKind>) -> Entity {
    let collider = Collider(ColliderDesc {
        shape: ShapeDesc::Cuboid {
            half_extents: half.to_array(),
        },
        layer: layer.to_owned(),
        ..Default::default()
    });
    let entity = world.spawn_bundle((Transform::from_translation(at), collider));
    if let Some(kind) = body {
        world
            .insert(
                entity,
                RigidBody(RigidBodyDesc {
                    kind,
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    entity
}

fn ground(world: &mut World, layer: &str) -> Entity {
    cuboid(
        world,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(20.0, 0.5, 20.0),
        layer,
        None,
    )
}

fn y(world: &World, entity: Entity) -> f32 {
    world.get::<Transform>(entity).unwrap().translation.y
}

fn run(physics: &mut Physics, world: &mut World, frames: usize) -> Vec<ContactEvent> {
    let mut events = Vec::new();
    for _ in 0..frames {
        physics.step(world, FRAME);
        events.extend_from_slice(physics.events());
    }
    events
}

#[test]
fn layer_tables_validate_and_describe_themselves() {
    let layers = game_layers();
    assert_eq!(
        layers.names(),
        ["default", "player", "pickup", "debris", "ghost"]
    );
    assert!(layers.collides(1, 0) && layers.collides(0, 1));
    assert!(
        !layers.collides(1, 2) && !layers.collides(2, 1),
        "symmetric"
    );
    assert!(!layers.collides(3, 3));
    assert!(layers.collides(1, 1));
    assert_eq!(layers.collision_mask(4), LayerMask::NONE);
    assert_eq!(
        layers.mask(&["player", "debris", "nope"]),
        LayerMask(0b1010)
    );

    // The ignored pairs rebuild the same table.
    let pairs = layers.ignored_pairs();
    assert!(pairs.contains(&pair("player", "pickup")));
    assert!(pairs.contains(&pair("default", "ghost")));
    assert!(pairs.contains(&pair("ghost", "ghost")));
    let rebuilt = CollisionLayers::new(&layers.names()[1..], &pairs).unwrap();
    assert_eq!(rebuilt, layers);

    assert_eq!(
        CollisionLayers::new(&[], &[]).unwrap(),
        CollisionLayers::default()
    );
    assert!(CollisionLayers::new(&names(&["a", "a"]), &[]).is_err());
    assert!(CollisionLayers::new(&names(&[""]), &[]).is_err());
    assert!(CollisionLayers::new(&names(&["a"]), &[pair("a", "b")]).is_err());
    let many: Vec<String> = (0..31).map(|i| format!("layer{i}")).collect();
    let full = CollisionLayers::new(&many, &[pair("layer30", "default")]).unwrap();
    assert_eq!(full.names().len(), MAX_LAYERS);
    assert!(!full.collides(31, 0));
    let too_many: Vec<String> = (0..32).map(|i| format!("layer{i}")).collect();
    assert!(CollisionLayers::new(&too_many, &[]).is_err());
}

#[test]
fn the_filter_matrix_decides_what_collides() {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_collision_layers(&world, game_layers());
    let floor = ground(&mut world, "default");
    let dynamic = Some(BodyKind::Dynamic);
    let half = Vec3::splat(0.5);

    // Debris falls through debris but lands on the floor.
    let lower = cuboid(
        &mut world,
        Vec3::new(-4.0, 0.5, 0.0),
        half,
        "debris",
        dynamic,
    );
    let upper = cuboid(
        &mut world,
        Vec3::new(-4.0, 2.0, 0.0),
        half,
        "debris",
        dynamic,
    );
    // A player lands on a crate on the default layer, but not on a pickup.
    let crate_ = cuboid(&mut world, Vec3::new(0.0, 0.5, 0.0), half, "default", None);
    let on_crate = cuboid(
        &mut world,
        Vec3::new(0.0, 2.0, 0.0),
        half,
        "player",
        dynamic,
    );
    let pickup = cuboid(&mut world, Vec3::new(4.0, 0.5, 0.0), half, "pickup", None);
    let on_pickup = cuboid(
        &mut world,
        Vec3::new(4.0, 2.0, 0.0),
        half,
        "player",
        dynamic,
    );
    // A ghost falls through the floor.
    let ghost = cuboid(&mut world, Vec3::new(8.0, 2.0, 0.0), half, "ghost", dynamic);
    // An unknown layer is `default`.
    let stray = cuboid(
        &mut world,
        Vec3::new(-8.0, 2.0, 0.0),
        half,
        "nonexistent",
        dynamic,
    );

    let events = run(&mut physics, &mut world, 180);
    for (entity, expected) in [
        (lower, 0.5),
        (upper, 0.5),
        (on_crate, 1.5),
        (on_pickup, 0.5),
        (stray, 0.5),
    ] {
        assert!(
            (y(&world, entity) - expected).abs() < 0.02,
            "rests at {expected}: {}",
            y(&world, entity)
        );
    }
    assert!(y(&world, ghost) < -5.0, "{}", y(&world, ghost));
    let touched = |a: Entity, b: Entity| {
        events
            .iter()
            .any(|e| (e.a == a && e.b == b) || (e.a == b && e.b == a))
    };
    assert!(touched(on_crate, crate_) && touched(lower, floor));
    assert!(!touched(on_pickup, pickup) && !touched(lower, upper) && !touched(ghost, floor));
}

#[test]
fn queries_hit_only_the_layers_in_their_mask() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let layers = game_layers();
    physics.set_collision_layers(&world, layers.clone());
    let floor = ground(&mut world, "default");
    let pickup = cuboid(
        &mut world,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::splat(0.5),
        "pickup",
        None,
    );
    let ghost = cuboid(
        &mut world,
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::splat(0.5),
        "ghost",
        None,
    );
    physics.step(&mut world, FRAME);

    let down = |mask| {
        physics
            .raycast_layers(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 20.0, None, mask)
            .map(|hit| hit.entity)
    };
    assert_eq!(
        down(LayerMask::ALL),
        Some(ghost),
        "even a layer that collides with nothing"
    );
    assert_eq!(
        physics
            .raycast(Vec3::new(0.0, 10.0, 0.0), Vec3::NEG_Y, 20.0, None)
            .map(|h| h.entity),
        Some(ghost)
    );
    assert_eq!(down(layers.mask(&["pickup", "default"])), Some(pickup));
    assert_eq!(down(layers.mask(&["default"])), Some(floor));
    assert_eq!(down(layers.mask(&["player"])), None);

    // A sensor overlapping a pickup and the floor lists what its mask allows. Sensors only
    // detect layers theirs collides with: a sensor on `player` doesn't see the pickup at all.
    let sensor = |world: &mut World, layer: &str| {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.25, 0.0),
            Collider(ColliderDesc {
                shape: ShapeDesc::Ball { radius: 1.0 },
                sensor: true,
                layer: layer.to_owned(),
                ..Default::default()
            }),
        ))
    };
    let seer = sensor(&mut world, "default");
    let player = sensor(&mut world, "player");
    run(&mut physics, &mut world, 2);
    let sorted = |mut entities: Vec<Entity>| {
        entities.sort_by_key(|e| e.to_bits());
        entities
    };
    assert_eq!(sorted(physics.overlapping(seer)), [floor, pickup, player]);
    assert_eq!(
        physics.overlapping_layers(seer, layers.mask(&["pickup"])),
        [pickup]
    );
    assert_eq!(sorted(physics.overlapping(player)), [floor, seer]);
}

#[test]
fn changing_layers_regroups_existing_colliders() {
    let mut world = World::new();
    let mut physics = Physics::default();
    ground(&mut world, "default");
    let crate_ = cuboid(
        &mut world,
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::splat(0.5),
        "debris",
        Some(BodyKind::Dynamic),
    );
    // Without a layer table, `debris` is unknown and falls back to `default`.
    run(&mut physics, &mut world, 30);
    assert!((y(&world, crate_) - 0.5).abs() < 0.02);

    let layers = CollisionLayers::new(&names(&["debris"]), &[pair("debris", "default")]).unwrap();
    physics.set_collision_layers(&world, layers);
    run(&mut physics, &mut world, 60);
    assert!(
        y(&world, crate_) < -1.0,
        "falls through: {}",
        y(&world, crate_)
    );
}

#[test]
fn characters_move_through_layers_theirs_ignores() {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_collision_layers(&world, game_layers());
    ground(&mut world, "default");
    let wall = |world: &mut World, x: f32, layer: &str| {
        cuboid(
            world,
            Vec3::new(x, 1.0, 0.0),
            Vec3::new(0.25, 1.0, 5.0),
            layer,
            None,
        )
    };
    wall(&mut world, 2.0, "pickup");
    wall(&mut world, 4.0, "default");
    let character = world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            layer: "player".into(),
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ));
    physics.step(&mut world, FRAME);
    for _ in 0..120 {
        physics.move_character(&mut world, character, Vec3::new(0.1, 0.0, 0.0), 1.0 / 60.0);
        physics.step(&mut world, FRAME);
    }
    let x = world.get::<Transform>(character).unwrap().translation.x;
    assert!(
        x > 3.0 && x < 3.8,
        "through the pickup wall, stopped by the other: {x}"
    );
}

/// Fires a 5 cm ball at 200 m/s at a 5 cm wall and returns how far past the wall's near face
/// the ball ends up (negative: it stopped in front).
fn bullet_through_wall(ccd: bool, soft_ccd: f32) -> f32 {
    let mut world = World::new();
    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.025, 2.0, 2.0],
            },
            ..Default::default()
        }),
    ));
    let bullet = world.spawn_bundle((
        Transform::from_xyz(-5.0, 0.0, 0.0),
        RigidBody(RigidBodyDesc {
            linear_velocity: [200.0, 0.0, 0.0],
            ccd,
            soft_ccd,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.025 },
            ..Default::default()
        }),
    ));
    for _ in 0..60 {
        physics.step(&mut world, FRAME);
    }
    world.get::<Transform>(bullet).unwrap().translation.x + 0.025
}

#[test]
fn ccd_stops_a_fast_small_ball_at_a_thin_wall() {
    // 200 m/s is 3.3 m per 60 Hz step, far more than the 7.5 cm the ball and wall span. (rapier's
    // predictive contacts already stop a straight shot like this one without CCD; CCD also
    // covers what those miss, such as fast rotation.)
    let with_ccd = bullet_through_wall(true, 0.0);
    assert!(with_ccd < 0.0, "stopped at the wall: {with_ccd}");
    let with_soft = bullet_through_wall(false, 4.0);
    assert!(with_soft < 0.0, "soft CCD catches it too: {with_soft}");
}

/// Phase 39c: an overlap query answers at once what a sensor of the same shape reports after
/// a step, in the same order; the mask keeps its layers, and the shape is honoured.
#[test]
fn overlap_queries_match_a_sensor_after_a_step() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let layers = game_layers();
    physics.set_collision_layers(&world, layers.clone());
    let floor = ground(&mut world, "default");
    let crates: Vec<Entity> = (0..6)
        .map(|i| {
            let at = Vec3::new(-2.5 + i as f32, 0.5, (i % 2) as f32 * 0.6);
            let layer = if i % 3 == 0 { "debris" } else { "default" };
            cuboid(
                &mut world,
                at,
                Vec3::splat(0.3),
                layer,
                Some(BodyKind::Dynamic),
            )
        })
        .collect();
    let far = cuboid(
        &mut world,
        Vec3::new(30.0, 0.5, 0.0),
        Vec3::splat(0.3),
        "default",
        Some(BodyKind::Dynamic),
    );
    // Asked before any step, the query already knows every collider placed so far.
    run(&mut physics, &mut world, 1);
    let center = Vec3::new(0.0, 0.5, 0.0);
    let half = Vec3::new(1.6, 0.6, 1.0);
    let queried = physics.overlap_box(
        center,
        half,
        ackee_core::math::Quat::IDENTITY,
        LayerMask::ALL,
    );

    // The same box as a sensor, on a layer that collides with everything here.
    let sensor = world.spawn_bundle((
        Transform::from_translation(center),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: half.to_array(),
            },
            sensor: true,
            ..Default::default()
        }),
    ));
    run(&mut physics, &mut world, 1);
    let sensed = physics.overlapping(sensor);
    assert!(
        sensed.contains(&floor) && !sensed.contains(&far),
        "{sensed:?}"
    );
    assert!(sensed.len() >= 4, "{sensed:?}");
    let queried_now = physics.overlap_box(
        center,
        half,
        ackee_core::math::Quat::IDENTITY,
        LayerMask::ALL,
    );
    assert_eq!(queried_now, sensed, "the same entities, in the same order");
    assert_eq!(queried, sensed, "and the query needed no step of its own");

    // The mask keeps layers; a sphere and a capsule answer by their own shapes.
    let debris = layers.mask(&["debris"]);
    let only_debris = physics.overlap_box(center, half, ackee_core::math::Quat::IDENTITY, debris);
    assert_eq!(only_debris, physics.overlapping_layers(sensor, debris));
    assert!(only_debris.iter().all(|e| crates.contains(e)));
    let small = physics.overlap_sphere(Vec3::new(-2.5, 0.5, 0.0), 0.35, LayerMask::ALL);
    assert_eq!(
        small,
        [crates[0]],
        "the first crate alone, clear of the floor"
    );
    let upright = physics.overlap_capsule(
        Vec3::new(30.0, 1.5, 0.0),
        1.0,
        0.4,
        ackee_core::math::Quat::IDENTITY,
        LayerMask::ALL,
    );
    assert!(upright.contains(&far), "{upright:?}");
    assert!(
        physics
            .overlap_sphere(Vec3::new(0.0, 50.0, 0.0), 1.0, LayerMask::ALL)
            .is_empty()
    );
}
