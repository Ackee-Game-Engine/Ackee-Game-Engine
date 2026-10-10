//! What the tracking allocator costs, against the system allocator it wraps (Phase 47b).
//!
//! Ignored by default, since a timing on a shared machine proves nothing in CI. Run it alone,
//! in release, on a quiet machine:
//!
//! ```text
//! cargo test -p ackee_core --release --test memory_bench -- --ignored --nocapture
//! ```
//!
//! Each case allocates batches of blocks of mixed sizes and frees them in a scrambled order,
//! so the allocator sees what a frame's work gives it rather than one block reused, and prints
//! the fastest of several runs in ms and in ns per allocation and free.

#![expect(
    unsafe_code,
    reason = "timing the allocator against the system's, called directly"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::time::{Duration, Instant};

use ackee_core::memory::{self, Tag, TrackingAllocator};

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

static BENCH: Tag = Tag::new("bench");

/// Blocks in one batch.
const BATCH: usize = 1024;
/// Batches in one run.
const BATCHES: usize = 200;

/// The layouts of a batch: sizes from 8 to 4096 bytes, mostly small, as a game's are.
fn layouts() -> Vec<Layout> {
    let mut seed = 0x2545_f491_u32;
    (0..BATCH)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let size = match seed % 16 {
                0 => 1024 + (seed >> 8) as usize % 3072,
                1..=3 => 128 + (seed >> 8) as usize % 896,
                _ => 8 + (seed >> 8) as usize % 120,
            };
            Layout::from_size_align(size, 8).unwrap()
        })
        .collect()
}

/// The order a batch is freed in: a fixed scramble of the order it was made in.
fn free_order() -> Vec<usize> {
    let mut order: Vec<usize> = (0..BATCH).collect();
    let mut seed = 0x9e37_79b9_u32;
    for i in (1..BATCH).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        order.swap(i, seed as usize % (i + 1));
    }
    order
}

/// The fastest of seven runs of `BATCHES` batches through `allocator`, on one thread.
fn run(allocator: &dyn GlobalAlloc, tag: Option<&'static Tag>) -> Duration {
    let layouts = layouts();
    let order = free_order();
    let mut blocks = vec![std::ptr::null_mut::<u8>(); BATCH];
    (0..7)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..BATCHES {
                let _guard = tag.map(|t| t.enter());
                for (block, layout) in blocks.iter_mut().zip(&layouts) {
                    // SAFETY: a non-zero layout.
                    *block = black_box(unsafe { allocator.alloc(*layout) });
                }
                for &i in &order {
                    // SAFETY: the block came from `allocator` with this layout.
                    unsafe { allocator.dealloc(blocks[i], layouts[i]) };
                }
            }
            start.elapsed()
        })
        .min()
        .unwrap()
}

/// `run` on `threads` threads at once, as the slowest thread saw it.
fn run_threads(
    threads: usize,
    allocator: &'static (dyn GlobalAlloc + Sync),
    tag: Option<&'static Tag>,
) -> Duration {
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| scope.spawn(move || run(allocator, tag)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .max()
            .unwrap()
    })
}

fn print(case: &str, time: Duration) {
    let pairs = (BATCH * BATCHES) as f64;
    eprintln!(
        "{case:<52} {:>8.2} ms {:>7.1} ns per allocation and free",
        time.as_secs_f64() * 1e3,
        time.as_secs_f64() * 1e9 / pairs
    );
}

#[test]
#[ignore = "a timing: run alone in release, on a quiet machine"]
fn what_the_tracking_allocator_costs() {
    assert!(memory::is_installed());
    memory::set_enabled(false);
    run(&System, None);

    print("system allocator", run(&System, None));
    print("tracking, counting off", run(&ALLOCATOR, None));
    print(
        "tracking, counting off, in a tag",
        run(&ALLOCATOR, Some(&BENCH)),
    );

    memory::set_enabled(true);
    print(
        "tracking, counting on, in a tag",
        run(&ALLOCATOR, Some(&BENCH)),
    );

    // Blocks counted while counting was on, still live once it is off: a free then has to
    // find out whether its block was one of them.
    let live: Vec<Box<[u8; 64]>> = {
        let _bench = BENCH.enter();
        (0..100_000).map(|_| Box::new([0u8; 64])).collect()
    };
    memory::set_enabled(false);
    print(
        "tracking, counting off, 100,000 counted blocks live",
        run(&ALLOCATOR, None),
    );
    drop(live);

    let threads = 6;
    print(
        &format!("system allocator, {threads} threads"),
        run_threads(threads, &System, None),
    );
    print(
        &format!("tracking, counting off, {threads} threads"),
        run_threads(threads, &ALLOCATOR, Some(&BENCH)),
    );
    memory::set_enabled(true);
    print(
        &format!("tracking, counting on, {threads} threads"),
        run_threads(threads, &ALLOCATOR, Some(&BENCH)),
    );
    memory::set_enabled(false);
}
