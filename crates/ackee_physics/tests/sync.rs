//! What a sync takes in after the first one: it looks only at what changed since, so each way
//! a collider can come, go, move or be held up has to be seen without looking at the rest.

use std::sync::Arc;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;
use ackee_scene::hierarchy::{Children, set_parent, with_descendants};

const FAR: f32 = 100.0;

fn cuboid(half: f32) -> Collider {
    Collider(ColliderDesc {
        shape: ShapeDesc::Cuboid {
            half_extents: [half; 3],
        },
        ..Default::default()
    })
}

fn wall(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((Transform::from_translation(at), cuboid(0.5)))
}

fn body(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc::default()),
        cuboid(0.5),
    ))
}

/// A frame: one step, and the tick a schedule would move on by.
fn step(world: &mut World, physics: &mut Physics) {
    physics.step_fixed(world);
    world.increment_change_tick();
}

/// What is straight below `x`, `z`.
fn below(physics: &Physics, x: f32, z: f32) -> Option<Entity> {
    physics
        .raycast(Vec3::new(x, 50.0, z), Vec3::NEG_Y, FAR, None)
        .map(|hit| hit.entity)
}

/// A level of walls nothing moves, some steps in.
fn level() -> (World, Physics) {
    let mut world = World::new();
    let mut physics = Physics::default();
    for i in 0..50 {
        wall(&mut world, Vec3::new(i as f32 * 2.0, 0.0, -20.0));
    }
    for _ in 0..3 {
        step(&mut world, &mut physics);
    }
    (world, physics)
}

#[test]
fn colliders_added_moved_and_removed_after_the_first_sync_are_followed() {
    let (mut world, mut physics) = level();
    assert_eq!(physics.body_count(), 50);

    let late = wall(&mut world, Vec3::ZERO);
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), Some(late));

    world.get_mut::<Transform>(late).unwrap().translation.x = 10.0;
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), None);
    assert_eq!(below(&physics, 10.0, 0.0), Some(late));

    // An entity that was there all along gets a collider.
    let bare = world.spawn_bundle((Transform::from_xyz(5.0, 0.0, 0.0),));
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 5.0, 0.0), None);
    world.insert(bare, cuboid(0.5)).unwrap();
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 5.0, 0.0), Some(bare));

    world.despawn(late);
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 10.0, 0.0), None);
    assert_eq!(physics.body_count(), 51);
}

#[test]
fn a_collider_added_in_the_tick_of_the_last_sync_is_seen() {
    let mut world = World::new();
    let mut physics = Physics::default();
    wall(&mut world, Vec3::ZERO);
    physics.step_fixed(&mut world);
    // No schedule here to move the tick on.
    let late = wall(&mut world, Vec3::X * 5.0);
    physics.step_fixed(&mut world);
    assert_eq!(below(&physics, 5.0, 0.0), Some(late));
}

#[test]
fn a_wall_moves_with_the_building_it_is_under() {
    let (mut world, mut physics) = level();
    let building = world.spawn_bundle((Transform::IDENTITY,));
    let floor = world.spawn_bundle((Transform::IDENTITY,));
    let wall = wall(&mut world, Vec3::ZERO);
    set_parent(&mut world, floor, Some(building), true).unwrap();
    set_parent(&mut world, wall, Some(floor), true).unwrap();
    step(&mut world, &mut physics);
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), Some(wall));

    world.get_mut::<Transform>(building).unwrap().translation.x = 30.0;
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), None);
    assert_eq!(below(&physics, 30.0, 0.0), Some(wall));
}

#[test]
fn a_collider_waits_for_its_mesh_however_long_it_takes() {
    let (mut world, mut physics) = level();
    let mesh = world.spawn_bundle((
        Transform::IDENTITY,
        Collider(ColliderDesc {
            shape: ShapeDesc::TriMesh {
                mesh: "floor.glb".into(),
            },
            ..Default::default()
        }),
    ));
    for _ in 0..5 {
        step(&mut world, &mut physics);
    }
    assert_eq!(below(&physics, 0.0, 0.0), None);
    world
        .insert(
            mesh,
            ColliderMesh(Arc::new(MeshGeometry {
                vertices: vec![
                    Vec3::new(-1.0, 0.0, -1.0),
                    Vec3::new(1.0, 0.0, -1.0),
                    Vec3::new(0.0, 0.0, 1.0),
                ],
                indices: vec![[0, 2, 1]],
            })),
        )
        .unwrap();
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), Some(mesh));
}

#[test]
fn an_attached_collider_is_moved_on_its_body_and_outlives_it() {
    let (mut world, mut physics) = level();
    let owner = world.spawn_bundle((
        Transform::IDENTITY,
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
    ));
    let part = wall(&mut world, Vec3::ZERO);
    set_parent(&mut world, part, Some(owner), true).unwrap();
    step(&mut world, &mut physics);
    step(&mut world, &mut physics);
    assert_eq!(physics.body_entity(part), Some(owner));

    world.get_mut::<Transform>(part).unwrap().translation.x = 7.0;
    step(&mut world, &mut physics);
    assert_eq!(below(&physics, 0.0, 0.0), None);
    assert_eq!(below(&physics, 7.0, 0.0), Some(part));

    // Its body goes and it stays: it stands as a wall of its own.
    set_parent(&mut world, part, None, true).unwrap();
    world.despawn(owner);
    step(&mut world, &mut physics);
    assert_eq!(physics.body_entity(part), Some(part));
    assert_eq!(below(&physics, 7.0, 0.0), Some(part));
}

#[test]
fn a_cleared_simulation_takes_the_same_world_in_again() {
    let (mut world, mut physics) = level();
    physics.clear();
    assert_eq!(physics.body_count(), 0);
    step(&mut world, &mut physics);
    assert_eq!(physics.body_count(), 50);
}

#[test]
fn a_force_acts_for_one_step() {
    let (mut world, mut physics) = level();
    physics.set_gravity(Vec3::ZERO);
    let ball = body(&mut world, Vec3::Y * 5.0);
    step(&mut world, &mut physics);
    physics.add_force(ball, Vec3::X * 60.0);
    physics.add_torque(ball, Vec3::Y * 10.0);
    // A force given before a snapshot is spent once after it, too.
    let snapshot = physics.snapshot(&world);
    for _ in 0..2 {
        step(&mut world, &mut physics);
        let (pushed, spun) = (
            physics.linear_velocity(ball).unwrap(),
            physics.angular_velocity(ball).unwrap(),
        );
        assert!(pushed.x > 0.5 && spun.y > 0.1, "{pushed} {spun}");
        step(&mut world, &mut physics);
        assert_eq!(physics.linear_velocity(ball), Some(pushed));
        physics.restore(&mut world, &snapshot);
    }
}

#[test]
fn a_body_made_dynamic_moves_its_entity_and_one_made_fixed_stays() {
    let (mut world, mut physics) = level();
    let block = wall(&mut world, Vec3::Y * 5.0);
    step(&mut world, &mut physics);
    assert!(physics.set_body_kind(block, BodyKind::Dynamic));
    for _ in 0..10 {
        step(&mut world, &mut physics);
    }
    let fallen = world.get::<Transform>(block).unwrap().translation.y;
    assert!(fallen < 4.95, "{fallen}");
    assert!(physics.set_body_kind(block, BodyKind::Fixed));
    for _ in 0..10 {
        step(&mut world, &mut physics);
    }
    let after = world.get::<Transform>(block).unwrap().translation.y;
    assert!((after - fallen).abs() < 0.01, "{fallen} {after}");
}

/// Everything above at once and at random, against a simulation that looks at every entity in
/// every sync (a restore makes the next one do that): the two agree to the bit, so bodies are
/// made and dropped in the same order however they are found.
#[test]
fn looking_at_what_changed_finds_what_looking_at_everything_does() {
    struct Random(u32);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as usize % n
        }
        fn place(&mut self) -> Vec3 {
            Vec3::new(
                self.below(80) as f32 * 0.25 - 10.0,
                self.below(40) as f32 * 0.25 + 0.5,
                self.below(80) as f32 * 0.25 - 10.0,
            )
        }
    }

    let run = |seed: u32, everything: bool| {
        let mut random = Random(seed);
        let (mut world, mut physics) = level();
        let mut alive: Vec<Entity> = Vec::new();
        let mut limp: Vec<Entity> = Vec::new();
        let mut hashes = Vec::new();
        for _ in 0..200 {
            if everything {
                let now = physics.snapshot(&world);
                physics.restore(&mut world, &now);
            }
            for _ in 0..random.below(4) {
                let at = random.place();
                let one = (!alive.is_empty()).then(|| alive[random.below(alive.len())]);
                match (random.below(12), one) {
                    (0 | 1, _) => alive.push(body(&mut world, at)),
                    (2, _) => alive.push(wall(&mut world, at)),
                    (3, _) => alive.push(world.spawn_bundle((Transform::from_translation(at),))),
                    (4, Some(e)) => world.get_mut::<Transform>(e).unwrap().translation = at,
                    (5, Some(e)) => {
                        // With what is under it, or leaving that to stand on its own.
                        if at.y < 5.0 {
                            let under = world.get::<Children>(e).map_or(vec![], |c| c.0.clone());
                            for child in under {
                                set_parent(&mut world, child, None, true).unwrap();
                            }
                        }
                        set_parent(&mut world, e, None, true).unwrap();
                        for e in with_descendants(&world, e).into_iter().rev() {
                            world.despawn(e);
                        }
                        alive.retain(|e| world.is_alive(*e));
                    }
                    (6, Some(e)) => {
                        let parent = alive[random.below(alive.len())];
                        // Refused for a parent below its own child.
                        let _ = set_parent(&mut world, e, Some(parent), true);
                    }
                    (7, Some(e)) if !world.has::<Collider>(e) => {
                        world.insert(e, cuboid(0.3)).unwrap();
                    }
                    (8, Some(e)) => {
                        physics.add_force(e, at);
                    }
                    // Fast enough to be swept, in some steps and not in others.
                    (9, Some(e)) => {
                        physics.set_linear_velocity(e, (at - Vec3::Y * 5.0) * 12.0);
                    }
                    (10, Some(e)) if world.has::<RigidBody>(e) && !world.has::<Joint>(e) => {
                        let joint = match random.below(2) {
                            0 => Joint::new(JointDesc::default()),
                            _ => Joint::to(alive[random.below(alive.len())], JointDesc::default()),
                        };
                        world.insert(e, joint).unwrap();
                    }
                    (11, Some(e)) if physics.bones(e).is_empty() => {
                        let bones = [0u16, 1].map(|bone| {
                            let bone_at = at + Vec3::Y * f32::from(bone);
                            let desc = BoneBodyDesc {
                                position: bone_at,
                                kinematic: false,
                                ..Default::default()
                            };
                            physics.add_bone(e, bone, &desc).unwrap()
                        });
                        let joint = BoneJointDesc {
                            parent: bones[0],
                            child: bones[1],
                            parent_frame_position: Vec3::Y,
                            parent_frame_rotation: Quat::IDENTITY,
                            child_frame_position: Vec3::ZERO,
                            child_frame_rotation: Quat::IDENTITY,
                            swing1: Some(0.5),
                            swing2: None,
                            twist: None,
                        };
                        physics.add_bone_joint(e, &joint).unwrap();
                        physics.add_bone_force(bones[1], at);
                        limp.push(e);
                    }
                    _ => {}
                }
                if random.below(2) == 0 {
                    world.increment_change_tick();
                }
            }
            // Ragdolls are the engine's to take away.
            limp.retain(|&e| {
                let stays = world.is_alive(e);
                if !stays {
                    physics.remove_bones(e);
                }
                stays
            });
            physics.step_fixed(&mut world);
            hashes.push(physics.world_hash());
        }
        (hashes, physics.body_count())
    };
    for seed in 1..=40 {
        let changed = run(seed, false);
        assert!(changed.1 > 60, "the run made bodies: {}", changed.1);
        let every = run(seed, true);
        let parted = changed.0.iter().zip(&every.0).position(|(a, b)| a != b);
        assert_eq!(parted, None, "seed {seed}: the first step they part at");
    }
}
