//! Phase 47b: work handed to the task pool is counted under the memory tag of the thread that
//! handed it over, so a system's parallel work lands under the system's tag rather than in
//! `untagged`; work handed over untagged is counted under `tasks`.
//!
//! A test binary of its own, because the tracking allocator and its counts are the process's.

use ackee_core::memory::{self, Tag, TrackingAllocator};
use ackee_core::tasks;

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

static SYSTEM: Tag = Tag::new("system");

fn live(name: &str) -> i64 {
    memory::report().tag(name).map_or(0, |t| t.live_bytes)
}

const BLOCK: usize = 4096;
const BLOCKS: usize = 64;

#[test]
fn the_pools_work_is_counted_under_the_tag_that_gave_it() {
    assert!(memory::is_installed());
    memory::set_enabled(true);

    // Made on the pool's workers for a tagged caller: under the caller's tag.
    let before = live("system");
    let blocks: Vec<Vec<u8>> = {
        let _system = SYSTEM.enter();
        tasks::par_map((0..BLOCKS).collect(), |i| vec![i as u8; BLOCK])
    };
    assert!(
        live("system") - before >= (BLOCK * BLOCKS) as i64,
        "the workers' blocks went elsewhere: {:?}",
        memory::report().tags
    );
    let mut more = Vec::new();
    {
        let _system = SYSTEM.enter();
        let (mut left, mut right) = (Vec::new(), Vec::new());
        tasks::scope(|scope| {
            scope.spawn(|| left.push(vec![1u8; BLOCK]));
            scope.spawn(|| right.push(vec![2u8; BLOCK]));
        });
        more.push(left);
        more.push(right);
        let (a, b) = tasks::join(|| vec![3u8; BLOCK], || vec![4u8; BLOCK]);
        more.push(vec![a, b]);
    }
    assert!(live("system") - before >= (BLOCK * (BLOCKS + 4)) as i64);
    drop(blocks);
    drop(more);

    // Untagged work on the pool counts under `tasks`. With one thread there is no pool: the
    // work runs here, untagged, as the single-threaded engine's does.
    if tasks::thread_count() > 1 {
        let before = live("tasks");
        let blocks: Vec<Vec<u8>> = tasks::par_map((0..BLOCKS).collect(), |i| vec![i as u8; BLOCK]);
        assert!(
            live("tasks") - before >= (BLOCK * BLOCKS) as i64,
            "{:?}",
            memory::report().tags
        );
        drop(blocks);
    }
    // The tags still add up to the allocator's total.
    let report = memory::report();
    let sum: i64 = report.tags.iter().map(|t| t.live_bytes).sum();
    assert!(
        (sum - report.live_bytes).abs() < 1 << 20,
        "{sum} against {}",
        report.live_bytes
    );
    memory::set_enabled(false);
}
