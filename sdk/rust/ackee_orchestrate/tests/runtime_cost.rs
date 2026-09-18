//! What a generated program's per-tick round trip costs in Tokio alone, with no engine and no
//! generated code involved.
//!
//! A tick reaches the program as: `Runtime::block_on` on the engine's thread, a command through
//! an unbounded channel to the coordinator task, and a oneshot acknowledgement back. Measuring
//! that shape directly says how much of an Orchestrate update is Tokio and which part of Tokio
//! it is -- in particular whether enabling the IO and time drivers makes `block_on` park on the
//! operating system every frame.
//!
//! Manual: `cargo test -p ackee_orchestrate --test runtime_cost -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::{mpsc, oneshot, watch};

const WARMUP: usize = 2_000;
const FRAMES: usize = 50_000;
const SAMPLES: usize = 5;

fn best_ns(mut samples: Vec<Duration>) -> f64 {
    samples.sort_unstable();
    samples[0].as_nanos() as f64 / FRAMES as f64
}

/// `block_on` with nothing to do: the floor for entering the runtime once per frame.
fn empty_block_on(runtime: &Runtime) -> f64 {
    for _ in 0..WARMUP {
        runtime.block_on(async {});
    }
    let mut samples = Vec::new();
    for _ in 0..SAMPLES {
        let started = Instant::now();
        for _ in 0..FRAMES {
            runtime.block_on(async {});
        }
        samples.push(started.elapsed());
    }
    best_ns(samples)
}

/// The generated shape: send a command to a spawned coordinator and await its acknowledgement.
fn command_round_trip(runtime: &Runtime) -> f64 {
    let (commands, mut rx) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
    runtime.spawn(async move {
        while let Some(reply) = rx.recv().await {
            let _ = reply.send(());
        }
    });
    let tick = || {
        runtime.block_on(async {
            let (tx, rx) = oneshot::channel();
            commands.send(tx).unwrap();
            rx.await.unwrap();
        });
    };
    for _ in 0..WARMUP {
        tick();
    }
    let mut samples = Vec::new();
    for _ in 0..SAMPLES {
        let started = Instant::now();
        for _ in 0..FRAMES {
            tick();
        }
        samples.push(started.elapsed());
    }
    best_ns(samples)
}

/// The coordinator loop a generated program actually runs, built up one construct at a time.
///
/// The plain round trip above is cheap, so whatever makes a generated tick expensive is one of
/// the other things the loop does every frame: two `watch::Receiver::changed()` futures (one in
/// each `select!`), and `drain_events` twice, which takes three mutexes each time even with no
/// events to drain.
fn coordinator_shaped(
    runtime: &Runtime,
    outer_watch: bool,
    inner_watch: bool,
    drains: usize,
) -> f64 {
    let (commands, mut rx) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
    let (shutdown_tx, shutdown) = watch::channel(false);
    // Events live behind the same two mutexes the generated context uses.
    let batch = std::sync::Arc::new(std::sync::Mutex::new(
        std::collections::VecDeque::<u8>::new(),
    ));
    let events = std::sync::Arc::new(std::sync::Mutex::new(
        std::collections::VecDeque::<u8>::new(),
    ));
    let drain = {
        let batch = batch.clone();
        let events = events.clone();
        move || {
            {
                let mut batch = batch.lock().unwrap();
                batch.append(&mut events.lock().unwrap());
            }
            let pending: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
            while batch.lock().unwrap().pop_front().is_some() {}
            events.lock().unwrap().extend(pending);
        }
    };
    let mut receiver = shutdown.clone();
    runtime.spawn(async move {
        loop {
            let command = if outer_watch {
                tokio::select! { biased; _ = receiver.changed() => break, c = rx.recv() => c }
            } else {
                rx.recv().await
            };
            let Some(reply) = command else { break };
            if inner_watch {
                tokio::select! { biased;
                    _ = receiver.changed() => break,
                    () = async { for _ in 0..drains { drain(); } } => { let _ = reply.send(()); }
                }
            } else {
                for _ in 0..drains {
                    drain();
                }
                let _ = reply.send(());
            }
        }
    });
    let tick = || {
        runtime.block_on(async {
            let (tx, rx) = oneshot::channel();
            commands.send(tx).unwrap();
            rx.await.unwrap();
        });
    };
    for _ in 0..WARMUP {
        tick();
    }
    let mut samples = Vec::new();
    for _ in 0..SAMPLES {
        let started = Instant::now();
        for _ in 0..FRAMES {
            tick();
        }
        samples.push(started.elapsed());
    }
    drop(shutdown_tx);
    best_ns(samples)
}

/// What each possible shape of the tick path would cost, to decide whether restructuring the
/// generated program is worth it before doing it.
///
/// - *spawned task*: what is generated today -- a coordinator task, a command channel and a
///   oneshot acknowledgement, driven by `block_on`.
/// - *inline future*: the same coordinator, but owned by `Scripts` and polled inside
///   `block_on` instead of spawned. No task, no scheduler wake; the channel stays.
/// - *direct call*: a toy counter with no runtime. Not a semantically equivalent generated
///   program and not a bound on achievable end-to-end savings.
#[test]
#[ignore = "manual performance measurement"]
fn what_each_tick_design_would_cost() {
    let runtime = Builder::new_current_thread().enable_time().build().unwrap();

    // Today's shape.
    let spawned = command_round_trip(&runtime);

    // The coordinator owned here and polled inside block_on, with no task behind it.
    let inline = {
        let (commands, mut rx) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
        let mut entry = Box::pin(async move {
            while let Some(reply) = rx.recv().await {
                let _ = reply.send(());
            }
        });
        let mut tick = || {
            runtime.block_on(async {
                let (tx, reply) = oneshot::channel();
                commands.send(tx).unwrap();
                tokio::select! {
                    _ = &mut entry => {},
                    _ = reply => {},
                }
            });
        };
        for _ in 0..WARMUP {
            tick();
        }
        let mut samples = Vec::new();
        for _ in 0..SAMPLES {
            let started = Instant::now();
            for _ in 0..FRAMES {
                tick();
            }
            samples.push(started.elapsed());
        }
        best_ns(samples)
    };

    // Arithmetic reference only; excludes generated lifecycle and engine work.
    let direct = {
        let mut state = 0u64;
        let mut tick = || {
            state = std::hint::black_box(state.wrapping_add(1));
        };
        for _ in 0..WARMUP {
            tick();
        }
        let mut samples = Vec::new();
        for _ in 0..SAMPLES {
            let started = Instant::now();
            for _ in 0..FRAMES {
                tick();
            }
            samples.push(started.elapsed());
        }
        best_ns(samples)
    };

    eprintln!("BENCH tick design: spawned task {spawned:.1} ns (today)");
    eprintln!(
        "BENCH tick design: inline future {inline:.1} ns (saves {:.1} ns)",
        spawned - inline
    );
    eprintln!("BENCH tick design: toy counter {direct:.1} ns (not equivalent script work)");
}

#[test]
#[ignore = "manual performance measurement"]
fn which_construct_in_the_coordinator_loop_costs_the_time() {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    type Case = (&'static str, bool, bool, usize);
    let cases: [Case; 5] = [
        ("channel + oneshot only", false, false, 0),
        ("+ outer select on watch.changed()", true, false, 0),
        ("+ inner select on watch.changed()", true, true, 0),
        ("+ one drain_events", true, true, 1),
        ("+ both drain_events (the real loop)", true, true, 2),
    ];
    let mut previous = 0.0;
    for (name, outer, inner, drains) in cases {
        let ns = coordinator_shaped(&runtime, outer, inner, drains);
        let delta = if previous == 0.0 {
            String::new()
        } else {
            format!(" ({:+.1} ns)", ns - previous)
        };
        eprintln!("BENCH {name}: {ns:.1} ns/tick{delta}");
        previous = ns;
    }
}

#[test]
#[ignore = "manual performance measurement"]
fn the_per_tick_round_trip_costs_this_much_in_tokio_alone() {
    type Configuration = (&'static str, fn() -> Runtime);
    let configurations: [Configuration; 3] = [
        ("current_thread + enable_all", || {
            Builder::new_current_thread().enable_all().build().unwrap()
        }),
        ("current_thread + enable_time", || {
            Builder::new_current_thread().enable_time().build().unwrap()
        }),
        ("current_thread, no drivers", || {
            Builder::new_current_thread().build().unwrap()
        }),
    ];
    for (name, build) in configurations {
        let runtime = build();
        let empty = empty_block_on(&runtime);
        let round_trip = command_round_trip(&runtime);
        eprintln!(
            "BENCH {name}: empty block_on {empty:.1} ns, command round trip {round_trip:.1} ns"
        );
    }
}
