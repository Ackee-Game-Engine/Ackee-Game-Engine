//! What a physics tick costs in a level of fixed colliders nothing moves.
//!
//! `cargo run --release -p ackee_physics --example static_level_bench [walls] [walkers]`

use std::time::{Duration, Instant};

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_physics::*;
use ackee_scene::{Parent, Transform};

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<usize>());
    let walls = args.next().and_then(Result::ok).unwrap_or(10_000);
    let walkers = args.next().and_then(Result::ok).unwrap_or(20);
    let mut world = World::new();
    let mut physics = Physics::default();

    // Walls in buildings of fifty, each under its building's entity, a metre and a half apart.
    let mut building = world.spawn();
    for i in 0..walls {
        if i % 50 == 0 {
            let b = (i / 50) as f32;
            building = world.spawn_bundle((Transform::from_xyz(
                (b % 20.0) * 16.0,
                0.0,
                (b / 20.0).floor() * 16.0,
            ),));
        }
        let n = (i % 50) as f32;
        world.spawn_bundle((
            Transform::from_xyz((n % 7.0) * 2.0, 0.5, (n / 7.0).floor() * 2.0),
            Parent(building),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid {
                    half_extents: [0.4, 0.5, 0.4],
                },
                ..Default::default()
            }),
        ));
    }
    let people: Vec<_> = (0..walkers)
        .map(|i| {
            world.spawn_bundle((
                Transform::from_xyz(
                    (i % 20) as f32 * 16.0 + 1.0,
                    1.0,
                    (i / 20) as f32 * 16.0 + 1.0,
                ),
                CharacterController {
                    desc: CharacterControllerDesc::default(),
                    grounded: false,
                },
                Collider(ColliderDesc {
                    shape: ShapeDesc::Capsule {
                        half_height: 0.5,
                        radius: 0.3,
                    },
                    ..Default::default()
                }),
            ))
        })
        .collect();
    for _ in 0..30 {
        physics.step_fixed(&mut world);
        world.increment_change_tick();
    }

    let ticks = 300;
    let (mut sync, mut step, mut moves) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    for _ in 0..ticks {
        let start = Instant::now();
        physics.sync(&mut world);
        sync += start.elapsed();
        world.increment_change_tick();
        let start = Instant::now();
        for &person in &people {
            physics.move_character(&mut world, person, Vec3::new(0.01, -0.01, 0.0), 1.0 / 60.0);
        }
        moves += start.elapsed();
        world.increment_change_tick();
        let start = Instant::now();
        physics.step_fixed(&mut world);
        step += start.elapsed();
        world.increment_change_tick();
    }
    let us = |d: Duration| d.as_secs_f64() * 1e6 / f64::from(ticks);
    println!(
        "{walls} walls, {walkers} walkers, hash {:016x}",
        physics.world_hash()
    );
    println!("sync alone       {:9.1} us", us(sync));
    println!("a whole step     {:9.1} us", us(step));
    println!("{walkers} characters moved {:7.1} us", us(moves));
}
