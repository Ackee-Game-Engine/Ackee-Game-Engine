//! The ECS's baseline (Phase 26, from the Bevy review): what iteration, change scans and
//! structural changes cost before and beside the dynamic query path.
//!
//! `cargo bench -p ackee_ecs --bench iteration` prints one line per case: the median of
//! several runs, in milliseconds, and the rate per entity.
#![expect(unsafe_code, reason = "the dynamic walk hands out raw column pointers")]

use std::hint::black_box;
use std::time::{Duration, Instant};

use ackee_ecs::{
    Changed, CommandQueue, Component, DynamicQuery, DynamicTerm, Entity, TermAccess, World,
};

#[derive(Clone, Copy)]
struct Position([f32; 3]);
impl Component for Position {}
#[derive(Clone, Copy)]
struct Velocity([f32; 3]);
impl Component for Velocity {}
#[derive(Clone, Copy)]
struct Wide([f32; 16]);
impl Component for Wide {}

macro_rules! markers {
    ($($name:ident),*) => {$(
        #[derive(Clone, Copy)]
        struct $name;
        impl Component for $name {}
    )*};
}
markers!(M0, M1, M2, M3, M4, M5, M6, M7);

const N: usize = 100_000;

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

fn report(name: &str, entities: usize, mut f: impl FnMut()) {
    f();
    let runs: Vec<Duration> = (0..9)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    let t = median(runs);
    let ms = t.as_secs_f64() * 1e3;
    let ns_per = t.as_secs_f64() * 1e9 / entities.max(1) as f64;
    println!("{name:<40} {ms:>9.3} ms  {ns_per:>7.2} ns/entity");
}

/// [`report`] for a case that needs a fresh world each run, built outside the timing.
fn report_with_setup<S>(name: &str, entities: usize, setup: impl Fn() -> S, mut f: impl FnMut(S)) {
    let runs: Vec<Duration> = (0..9)
        .map(|_| {
            let state = setup();
            let start = Instant::now();
            f(state);
            start.elapsed()
        })
        .collect();
    let t = median(runs);
    let ms = t.as_secs_f64() * 1e3;
    let ns_per = t.as_secs_f64() * 1e9 / entities.max(1) as f64;
    println!("{name:<40} {ms:>9.3} ms  {ns_per:>7.2} ns/entity");
}

fn dense() -> World {
    let mut world = World::new();
    for i in 0..N {
        world.spawn_bundle((Position([i as f32; 3]), Velocity([1.0; 3])));
    }
    world
}

/// The same entities over 256 archetypes (every combination of eight markers).
fn fragmented() -> World {
    let mut world = World::new();
    for i in 0..N {
        let e = world.spawn_bundle((Position([i as f32; 3]), Velocity([1.0; 3])));
        let bits = i % 256;
        macro_rules! maybe {
            ($($bit:literal => $m:ident),*) => {$(
                if bits & (1 << $bit) != 0 {
                    world.insert(e, $m).unwrap();
                }
            )*};
        }
        maybe!(0 => M0, 1 => M1, 2 => M2, 3 => M3, 4 => M4, 5 => M5, 6 => M6, 7 => M7);
    }
    world
}

fn typed_step(world: &mut World) {
    for (p, v) in world.query::<(&mut Position, &Velocity)>() {
        p.0[0] += v.0[0];
        p.0[1] += v.0[1];
        p.0[2] += v.0[2];
    }
}

fn dynamic_step(world: &mut World, query: &mut DynamicQuery) {
    let mut columns = Vec::new();
    for mut chunk in world.query_dynamic(query).chunks() {
        while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
            let p = columns[0].cast::<Position>();
            let v = columns[1].cast::<Velocity>().cast_const();
            for row in 0..run.len {
                // SAFETY: the columns are Position and Velocity, `run.len` rows each.
                unsafe {
                    let p = &mut *p.add(row);
                    let v = &*v.add(row);
                    p.0[0] += v.0[0];
                    p.0[1] += v.0[1];
                    p.0[2] += v.0[2];
                }
            }
        }
    }
}

fn move_query(world: &World) -> DynamicQuery {
    DynamicQuery::new(vec![
        DynamicTerm::new(world.component_id::<Position>().unwrap(), TermAccess::Write),
        DynamicTerm::new(world.component_id::<Velocity>().unwrap(), TermAccess::Read),
    ])
    .unwrap()
}

fn main() {
    println!("ackee_ecs baseline, {N} entities");

    let mut world = dense();
    report("dense iteration, typed", N, || typed_step(&mut world));
    let mut query = move_query(&world);
    report("dense iteration, dynamic", N, || {
        dynamic_step(&mut world, &mut query)
    });

    let mut world = fragmented();
    report("fragmented (256 archetypes), typed", N, || {
        typed_step(&mut world)
    });
    let mut query = move_query(&world);
    report("fragmented (256 archetypes), dynamic", N, || {
        dynamic_step(&mut world, &mut query)
    });

    let mut world = World::new();
    for i in 0..N {
        world.spawn_bundle((Position([i as f32; 3]), Wide([1.0; 16])));
    }
    report("wide component read, typed", N, || {
        let sum: f32 = world
            .query_ref::<&Wide>()
            .map(|w| w.0.iter().sum::<f32>())
            .sum();
        black_box(sum);
    });

    let mut world = dense();
    world.clear_trackers();
    let changed: Vec<Entity> = world.query_ref::<Entity>().step_by(100).collect();
    for e in &changed {
        world.get_mut::<Velocity>(*e).unwrap().0[0] = 2.0;
    }
    world.set_last_change_tick(world.change_tick() - 1);
    report("Changed<Velocity> scan (1% changed)", N, || {
        black_box(
            world
                .query_ref_filtered::<Entity, Changed<Velocity>>()
                .count(),
        );
    });

    report("spawn (two components)", N, || {
        let mut world = World::new();
        for i in 0..N {
            world.spawn_bundle((Position([i as f32; 3]), Velocity([1.0; 3])));
        }
        black_box(world.entity_count());
    });

    let mut world = dense();
    let entities: Vec<Entity> = world.query_ref::<Entity>().collect();
    report("insert one (archetype move)", N, || {
        for &e in &entities {
            world.insert(e, M0).unwrap();
        }
        for &e in &entities {
            world.remove::<M0>(e);
        }
    });

    report_with_setup(
        "despawn",
        N,
        || {
            let world = dense();
            let entities: Vec<Entity> = world.query_ref::<Entity>().collect();
            (world, entities)
        },
        |(mut world, entities)| {
            for e in entities {
                world.despawn(e);
            }
            black_box(world.entity_count());
        },
    );

    report("command apply (spawns)", N, || {
        let mut world = World::new();
        let mut commands = CommandQueue::default();
        for i in 0..N {
            commands.spawn_bundle((Position([i as f32; 3]), Velocity([1.0; 3])));
        }
        commands.apply(&mut world);
        black_box(world.entity_count());
    });
}
