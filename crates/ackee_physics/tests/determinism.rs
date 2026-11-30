//! Rewinding and determinism: snapshot at tick 300, restore, and re-simulate to 600 with the
//! same world hash as an uninterrupted run.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_physics::*;
use ackee_scene::Transform;

/// A pile of boxes and balls tumbling onto a slope and a floor, with a character walking
/// into them: contacts, rotation, sleeping and kinematic pushes.
fn scene() -> (World, Physics) {
    let mut world = World::new();
    populate(&mut world);
    (world, Physics::default())
}

/// The entities of [`scene`].
fn populate(world: &mut World) {
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [30.0, 0.5, 30.0],
            },
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::from_rotation_z(0.35),
            scale: Vec3::ONE,
        },
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [4.0, 0.2, 3.0],
            },
            ..Default::default()
        }),
    ));
    for i in 0..24 {
        let x = (i % 4) as f32 - 1.5;
        let z = ((i / 4) % 3) as f32 - 1.0;
        let y = 4.0 + (i / 12) as f32 * 1.5 + (i % 3) as f32 * 0.37;
        let shape = if i % 3 == 0 {
            ShapeDesc::Ball { radius: 0.4 }
        } else {
            ShapeDesc::Cuboid {
                half_extents: [0.4, 0.3, 0.35],
            }
        };
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(x * 1.1, y, z * 1.1),
                rotation: Quat::from_rotation_y(i as f32 * 0.4),
                scale: Vec3::ONE,
            },
            RigidBody(RigidBodyDesc {
                angular_velocity: [0.0, (i % 5) as f32 * 0.3, 0.0],
                ..Default::default()
            }),
            Collider(ColliderDesc {
                shape,
                restitution: 0.2,
                ..Default::default()
            }),
        ));
    }
    world.spawn_bundle((
        Transform::from_xyz(-8.0, 1.0, 0.0),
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
    ));
}

/// One fixed tick: the character walks right for a while, then physics steps.
fn tick(world: &mut World, physics: &mut Physics, n: u32) {
    let character = world
        .query_ref::<(ackee_ecs::Entity, &CharacterController)>()
        .map(|(e, _)| e)
        .next()
        .unwrap();
    if n > 60 && n < 400 {
        let dt = physics.fixed_step().as_secs_f32();
        physics.move_character(world, character, Vec3::new(3.0 * dt, -9.81 * dt, 0.0), dt);
    }
    physics.begin_frame();
    physics.step_fixed(world);
}

fn run(world: &mut World, physics: &mut Physics, ticks: std::ops::Range<u32>) {
    for n in ticks {
        tick(world, physics, n);
    }
}

#[test]
fn restoring_a_snapshot_resimulates_identically() {
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..300);
    let snapshot = physics.snapshot(&world);
    let hash_at_300 = physics.world_hash();
    run(&mut world, &mut physics, 300..600);
    let uninterrupted = physics.world_hash();
    assert_ne!(uninterrupted, hash_at_300, "the scene is still moving");

    physics.restore(&mut world, &snapshot);
    assert_eq!(physics.world_hash(), hash_at_300);
    run(&mut world, &mut physics, 300..600);
    assert_eq!(
        physics.world_hash(),
        uninterrupted,
        "re-simulation after restore"
    );

    // A second world built the same way agrees too.
    let (mut other, mut other_physics) = scene();
    run(&mut other, &mut other_physics, 0..600);
    assert_eq!(other_physics.world_hash(), uninterrupted, "a fresh run");
}

#[test]
fn restore_puts_transforms_back() {
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..30);
    let before: Vec<Transform> = world.query_ref::<&Transform>().copied().collect();
    let snapshot = physics.snapshot(&world);
    run(&mut world, &mut physics, 30..90);
    assert_ne!(
        world.query_ref::<&Transform>().copied().collect::<Vec<_>>(),
        before
    );
    physics.restore(&mut world, &snapshot);
    assert_eq!(
        world.query_ref::<&Transform>().copied().collect::<Vec<_>>(),
        before
    );
}

/// A scene unloaded and loaded again (`Physics::clear`, as the engine's `load_scene` does)
/// simulates the same in every `Physics`. Two of them hash their maps differently, and the
/// order bodies leave rapier's arenas decides the handles the next scene's bodies get, and with
/// them the solver's order: in the maps' order, the reloaded scene parted by tenths of a
/// millimetre within a second.
#[test]
fn a_reloaded_scene_simulates_the_same_in_every_physics() {
    let reloaded = || {
        let (mut world, mut physics) = scene();
        run(&mut world, &mut physics, 0..90);
        let entities: Vec<ackee_ecs::Entity> = world
            .query_ref::<(ackee_ecs::Entity, &Transform)>()
            .map(|(e, _)| e)
            .collect();
        for entity in entities {
            world.despawn(entity);
        }
        physics.clear();
        populate(&mut world);
        run(&mut world, &mut physics, 0..300);
        physics.world_hash()
    };
    let first = reloaded();
    for _ in 0..4 {
        assert_eq!(reloaded(), first, "a reload simulated differently");
    }
}

/// The hash after 3600 ticks with the `deterministic` feature. It must match on every
/// platform; `scripts/ci-local.sh` runs this as the `determinism` step.
#[cfg(feature = "deterministic")]
#[test]
fn deterministic_hash_matches_the_reference() {
    const REFERENCE: u64 = 0x11cf_10ec_c8fd_a705;
    let (mut world, mut physics) = scene();
    run(&mut world, &mut physics, 0..3600);
    let hash = physics.world_hash();
    println!("deterministic world hash after 3600 ticks: {hash:#018x}");
    if let Ok(path) = std::env::var("ACKEE_DETERMINISM_OUT") {
        std::fs::write(path, format!("{hash:#018x}\n")).unwrap();
    }
    assert_eq!(hash, REFERENCE, "{hash:#018x}");
}

/// A floor with many separate piles on it: separate piles mean many islands, which is what
/// rapier's parallel solver splits across threads.
fn crowded_scene() -> (World, Physics) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [200.0, 0.5, 200.0],
            },
            ..Default::default()
        }),
    ));
    // 60 piles of 12, well apart, so they settle as separate islands.
    for pile in 0..60 {
        let ox = (pile % 10) as f32 * 20.0 - 90.0;
        let oz = (pile / 10) as f32 * 20.0 - 50.0;
        for i in 0..12 {
            let x = ox + (i % 3) as f32 * 0.6 - 0.6;
            let z = oz + (i / 3) as f32 * 0.6 - 0.6;
            world.spawn_bundle((
                Transform::from_xyz(x, 1.0 + i as f32 * 0.7, z),
                RigidBody(RigidBodyDesc::default()),
                Collider(ColliderDesc {
                    shape: ShapeDesc::Cuboid {
                        half_extents: [0.25, 0.25, 0.25],
                    },
                    ..Default::default()
                }),
            ));
        }
    }
    (world, Physics::default())
}

/// The crowded scene has no character to drive, so it steps plainly.
fn run_plain(world: &mut World, physics: &mut Physics, ticks: std::ops::Range<u32>) {
    for _ in ticks {
        physics.begin_frame();
        physics.step_fixed(world);
    }
}

/// Phase 15h: the same scene must hash the same however many threads the solver was given.
///
/// This is the test the milestone turns on. The thread count comes from the engine's pool,
/// which is fixed for the life of the process, so the two runs are separate processes: the
/// harness re-runs this test binary with `ACKEE_THREADS` set and compares what it printed.
#[test]
fn the_solver_hashes_the_same_at_any_thread_count() {
    // The child run: simulate, print, exit. The scene is deliberately far larger than the one
    // the other tests use — rapier splits the solve by island, and a couple of dozen bodies
    // would never reach the parallel path, so a small scene would pass this test without ever
    // testing it.
    if std::env::var("ACKEE_PHYSICS_THREAD_CHILD").is_ok() {
        let (mut world, mut physics) = crowded_scene();
        run_plain(&mut world, &mut physics, 0..1200);
        println!("HASH {:#018x}", physics.world_hash());
        return;
    }

    let exe = std::env::current_exe().expect("the test binary's path");
    let hash_with = |threads: &str| -> String {
        let output = std::process::Command::new(&exe)
            .args([
                "the_solver_hashes_the_same_at_any_thread_count",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_PHYSICS_THREAD_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("running this test binary again");
        assert!(
            output.status.success(),
            "the {threads}-thread run failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("HASH ").map(str::to_owned))
            .unwrap_or_else(|| panic!("the {threads}-thread run printed no hash"))
    };

    let one = hash_with("1");
    let many = hash_with("8");
    assert_eq!(
        one, many,
        "the world hash after 3600 ticks depends on the thread count: \
         1 thread gave {one}, 8 threads gave {many}"
    );
    println!("world hash on 1 and on 8 threads: {one}");
}

/// Worlds stepped at once all finish, and all get the hash a world stepped alone gets.
///
/// rapier's step hands a pass to a spare worker and waits for it, so four worlds stepping at
/// once on two workers used to hold both workers and wait for ever; a test binary whose
/// tests step physics side by side did exactly that on a machine with four cores. The pool's
/// size is fixed for the life of the process, so the four steppers run in a child process
/// given two workers, and the child is given a minute to come back.
#[test]
fn worlds_stepped_at_once_all_finish() {
    const TICKS: u32 = 300;
    if std::env::var("ACKEE_PHYSICS_AT_ONCE_CHILD").is_ok() {
        let hashes: Vec<u64> = std::thread::scope(|scope| {
            let steppers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let (mut world, mut physics) = crowded_scene();
                        run_plain(&mut world, &mut physics, 0..TICKS);
                        physics.world_hash()
                    })
                })
                .collect();
            steppers
                .into_iter()
                .map(|stepper| stepper.join().expect("a stepper panicked"))
                .collect()
        });
        let (mut world, mut physics) = crowded_scene();
        run_plain(&mut world, &mut physics, 0..TICKS);
        let alone = physics.world_hash();
        assert!(
            hashes.iter().all(|hash| *hash == alone),
            "stepped at once: {hashes:x?}; stepped alone: {alone:x}"
        );
        println!("AT ONCE {alone:#018x}");
        return;
    }

    let exe = std::env::current_exe().expect("the test binary's path");
    let mut child = std::process::Command::new(&exe)
        .args([
            "worlds_stepped_at_once_all_finish",
            "--exact",
            "--nocapture",
        ])
        .env("ACKEE_PHYSICS_AT_ONCE_CHILD", "1")
        .env("ACKEE_THREADS", "2")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("running this test binary again");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while child.try_wait().expect("asking after the child").is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("four worlds stepped at once on two workers had not finished in a minute");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("the child's output");
    assert!(
        output.status.success(),
        "the run of four worlds failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("AT ONCE "),
        "the run of four worlds printed no hash"
    );
}

/// A calm world: a floor, a box sliding to rest and a ball rolling across it.
fn calm() -> (World, Physics) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [30.0, 0.5, 30.0],
            },
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        RigidBody(RigidBodyDesc {
            linear_velocity: [3.0, 0.0, 1.0],
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5, 0.5, 0.5],
            },
            friction: 0.6,
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-4.0, 0.4, 2.0),
        RigidBody(RigidBodyDesc {
            linear_velocity: [0.0, 0.0, -2.0],
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.4 },
            ..Default::default()
        }),
    ));
    (world, Physics::default())
}

/// Runs `make` twice for four seconds, rebasing the second run by 1 km at the first second
/// (the entities' transforms shifted alongside, as the engine does); how far apart the
/// bodies end, the second run's put back.
fn rebased_apart(make: fn() -> (World, Physics)) -> f32 {
    let shift = Vec3::new(1024.0, 0.0, -1024.0);
    let (mut a, mut physics_a) = make();
    let (mut b, mut physics_b) = make();
    let step = std::time::Duration::from_secs_f64(1.0 / 60.0);
    for tick in 0..240 {
        if tick == 60 {
            physics_b.sync(&mut b);
            physics_b.shift_origin(shift);
            let roots: Vec<ackee_ecs::Entity> = b
                .query_ref::<(ackee_ecs::Entity, &Transform)>()
                .map(|(e, _)| e)
                .collect();
            for entity in roots {
                if let Some(t) = b.get_mut::<Transform>(entity) {
                    t.translation -= shift;
                }
            }
        }
        physics_a.step(&mut a, step);
        physics_b.step(&mut b, step);
    }
    let mut worst = 0.0f32;
    for (entity, t) in a.query_ref::<(ackee_ecs::Entity, &Transform)>() {
        let there = b.get::<Transform>(entity).unwrap().translation + shift;
        worst = worst.max((there - t.translation).length());
    }
    worst
}

/// A floating origin's rebase (Phase 55c) moves the whole simulation and nothing in it: a box
/// sliding to rest and a ball rolling end where the unshifted run's do, 1 km nearer the
/// origin, to within what coordinates near 1 km can say (0.06 mm). A tumbling pile is chaotic
/// and parts by centimetres to metres from any perturbation the size of a rounding, a rebase's
/// included; that is measured for the record (docs/perf.md), not held to a bound.
#[test]
fn a_rebase_mid_simulation_moves_nothing_but_the_origin() {
    let calm = rebased_apart(calm);
    assert!(calm < 1e-3, "a calm world's bodies ended {calm} m apart");
    let pile = rebased_apart(scene);
    eprintln!("rebase at 1 km: calm world {calm:e} m apart, tumbling pile {pile:e} m apart");
}
