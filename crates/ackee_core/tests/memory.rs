//! The tracking allocator (Phase 47b): its tags add up to its own total, a block is taken off
//! the tag it was counted under wherever it is freed, past its ledger's limit blocks are
//! counted in `overflow` and the counts stay whole, and a tag costs nothing measurable while
//! counting is off.
//!
//! One test, because the allocator and its counts are the whole process's. It runs under Miri
//! too, with fewer allocations timed and the timings not compared, since an interpreter's
//! timings say nothing about the machine's.

#![expect(
    unsafe_code,
    reason = "resizing through the allocator, and timing it against the system's, called directly"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::time::{Duration, Instant};

use ackee_core::memory::{self, Tag, TrackingAllocator};

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

static LEVEL: Tag = Tag::new("level");
static PHYSICS: Tag = Tag::new("physics");

fn live(name: &str) -> i64 {
    memory::report().tag(name).map_or(0, |t| t.live_bytes)
}

/// The tags' sum against the allocator's total, read until no other thread moved either
/// between the two reads.
fn tags_match_the_total() -> bool {
    (0..100).any(|_| {
        let report = memory::report();
        report.tags.iter().map(|t| t.live_bytes).sum::<i64>() == report.live_bytes
    })
}

/// The fastest of several runs of `n` small allocations, in runs of a hundred with `tag`
/// entered around each run, as a system enters one around its work.
fn time(n: usize, tag: Option<&'static Tag>) -> Duration {
    (0..7)
        .map(|_| {
            let start = Instant::now();
            for run in 0..n / 100 {
                let _guard = tag.map(|t| t.enter());
                for i in 0..100 {
                    black_box(vec![(run + i) as u8; 24]);
                }
            }
            start.elapsed()
        })
        .min()
        .unwrap()
}

/// The fastest of several runs of `n` allocations and frees of 24 bytes through `allocator`.
fn time_allocator(n: usize, allocator: &dyn GlobalAlloc) -> Duration {
    let layout = Layout::from_size_align(24, 8).unwrap();
    (0..7)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..n {
                // SAFETY: a non-zero layout, freed with the allocator that made it.
                unsafe {
                    let block = black_box(allocator.alloc(layout));
                    allocator.dealloc(block, layout);
                }
            }
            start.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
fn the_tracking_allocator_counts_by_tag() {
    assert!(memory::is_installed());
    memory::set_enabled(true);

    // A block counted under its tag, and taken off it when freed, outside the tag.
    let before = live("level");
    let block = {
        let _level = LEVEL.enter();
        vec![0u8; 1 << 20]
    };
    assert_eq!(live("level") - before, 1 << 20);
    {
        let _physics = PHYSICS.enter();
        drop(block);
    }
    assert_eq!(
        live("level"),
        before,
        "freed from the tag it was counted under"
    );

    // Growing a block keeps it under its tag.
    let mut grown = {
        let _level = LEVEL.enter();
        Vec::<u8>::with_capacity(1000)
    };
    grown.reserve_exact(5000);
    assert_eq!(live("level") - before, grown.capacity() as i64);
    drop(grown);
    assert_eq!(live("level"), before);

    // Tags nest, and leaving one puts the outer one back.
    {
        let _level = LEVEL.enter();
        let inner = {
            let _physics = PHYSICS.enter();
            vec![0u8; 4096]
        };
        let outer = vec![0u8; 8192];
        assert!(live("physics") >= 4096);
        assert!(live("level") - before >= 8192);
        drop((inner, outer));
    }

    // What the tags hold adds up to what the allocator counted.
    assert!(tags_match_the_total());

    // Freed on another thread, a block is still taken off the tag it was counted under.
    let sent = {
        let _level = LEVEL.enter();
        vec![0u8; 3000]
    };
    assert_eq!(live("level") - before, 3000);
    std::thread::spawn(move || drop(sent)).join().unwrap();
    assert_eq!(live("level"), before, "freed on another thread");

    // Resized by the allocator itself: growing a small block moves it, shrinking a large one
    // usually does not (the system decides, and under Miri every resize moves). Either way it
    // stays under its tag, at its new size.
    let small = Layout::from_size_align(24, 8).unwrap();
    let large = Layout::from_size_align(1 << 20, 8).unwrap();
    let mut moved = 0;
    for (from, to) in [(small, large.size()), (large, large.size() - 4096)] {
        let block = {
            let _level = LEVEL.enter();
            // SAFETY: a non-zero layout.
            unsafe { ALLOCATOR.alloc(from) }
        };
        assert!(!block.is_null());
        assert_eq!(live("level") - before, from.size() as i64);
        // SAFETY: the block came from this allocator with `from`, and `to` is non-zero.
        let resized = unsafe { ALLOCATOR.realloc(block, from, to) };
        assert!(!resized.is_null());
        if resized != block {
            moved += 1;
        }
        assert_eq!(live("level") - before, to as i64, "{from:?} to {to}");
        let to = Layout::from_size_align(to, 8).unwrap();
        // SAFETY: the block came from this allocator with this layout.
        unsafe { ALLOCATOR.dealloc(resized, to) };
        assert_eq!(live("level"), before);
    }
    eprintln!("of two resizes, {moved} moved");
    assert!(tags_match_the_total());

    // Blocks made with counting off are never counted, so freeing them with it on takes
    // nothing from any tag.
    memory::set_enabled(false);
    let uncounted = {
        let _level = LEVEL.enter();
        vec![0u8; 1 << 16]
    };
    memory::set_enabled(true);
    let level = live("level");
    drop(uncounted);
    assert_eq!(live("level"), level);
    assert!(tags_match_the_total());

    // Blocks counted with counting on are taken off their tag when freed with it off, and a
    // block made with it off and grown with it on stays uncounted.
    let counted = {
        let _level = LEVEL.enter();
        vec![0u8; 5000]
    };
    memory::set_enabled(false);
    let mut uncounted = Vec::<u8>::with_capacity(100);
    assert_eq!(live("level") - before, 5000);
    drop(counted);
    assert_eq!(live("level"), before, "freed with counting off");
    memory::set_enabled(true);
    {
        let _level = LEVEL.enter();
        uncounted.reserve_exact(10_000);
    }
    assert_eq!(live("level"), before, "grown, but never counted");
    drop(uncounted);
    assert_eq!(live("level"), before);
    assert!(tags_match_the_total());

    // Past the ledger's limit, a block is counted in `overflow` instead of its tag; freeing it
    // takes nothing from anywhere, and the blocks remembered before are still taken off.
    let remembered = {
        let _level = LEVEL.enter();
        vec![0u8; 700]
    };
    let lost_before = memory::report()
        .tag(memory::OVERFLOW_TAG)
        .unwrap()
        .allocations;
    let limit = memory::block_limit();
    memory::set_block_limit(0);
    let lost = {
        let _level = LEVEL.enter();
        vec![0u8; 900]
    };
    let report = memory::report();
    let overflow = report.tag(memory::OVERFLOW_TAG).unwrap();
    assert!(overflow.allocations > lost_before);
    assert_eq!((overflow.live_bytes, overflow.live_allocations), (0, 0));
    assert_eq!(live("level") - before, 700, "the lost block is in no tag");
    drop(lost);
    drop(remembered);
    assert_eq!(live("level"), before);
    assert!(tags_match_the_total());
    memory::set_block_limit(limit);

    // Off, a tag is one load: allocating inside tags costs what allocating outside them
    // does, and the allocator costs what the system's does, within the noise of a shared
    // machine.
    memory::set_enabled(false);
    let n = if cfg!(miri) { 200 } else { 200_000 };
    time(n, None);
    let bare = time(n, None);
    let tagged = time(n, Some(&LEVEL));
    let system = time_allocator(n, &System);
    let tracking = time_allocator(n, &ALLOCATOR);
    eprintln!(
        "{n} allocations, counting off: {bare:?} untagged, {tagged:?} in tags; \
         {system:?} through the system allocator, {tracking:?} through the tracking one"
    );
    if cfg!(miri) {
        return;
    }
    assert!(
        tagged.as_secs_f64() < bare.as_secs_f64() * 1.25 + 0.002,
        "{tagged:?} against {bare:?}"
    );
    assert!(
        tracking.as_secs_f64() < system.as_secs_f64() * 1.5 + 0.002,
        "{tracking:?} against {system:?}"
    );
}
