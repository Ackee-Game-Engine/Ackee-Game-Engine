//! CPU memory by tag (Phase 47b).
//!
//! An executable that wants its allocations counted installs [`TrackingAllocator`] as its
//! global allocator; the player and the editor do. Code marks what its allocations are for
//! with a [`Tag`] ([`Tag::enter`]): every allocation a thread makes while a tag is entered is
//! counted under it, and freed from it wherever it is freed. The rest is counted as
//! `untagged`.
//!
//! Counting is off by default ([`set_enabled`]). Off, an allocation costs one relaxed atomic
//! load more than the system allocator's, and entering a tag costs one too, so the tags can
//! stay in the code of a shipping game. The allocator keeps a small header in front of every
//! block either way: it is how a free finds the tag its block was counted under, and whether it
//! was counted at all (one made with counting off never is, so turning counting on part-way
//! through a run never takes from a tag what was never added to it).
//!
//! ```
//! use ackee_core::memory::{self, Tag};
//!
//! static LEVEL: Tag = Tag::new("level");
//! let _level = LEVEL.enter();
//! // allocations here are counted under `level`, when the tracking allocator is installed
//! let report = memory::report();
//! assert_eq!(report.tags.iter().map(|t| t.live_bytes).sum::<i64>(), report.live_bytes);
//! ```
#![expect(
    unsafe_code,
    reason = "a global allocator is unsafe to implement: it hands out raw memory"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering};

/// How many tags there can be, `untagged` among them.
pub const MAX_TAGS: usize = 64;

/// Bytes kept in front of every block: the counted tag, and room for any alignment up to 16.
const HEADER: usize = 16;

static ENABLED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);

struct Counters {
    live_bytes: AtomicI64,
    live_allocations: AtomicI64,
    allocations: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const ZERO: Counters = Counters {
    live_bytes: AtomicI64::new(0),
    live_allocations: AtomicI64::new(0),
    allocations: AtomicU64::new(0),
};

static COUNTERS: [Counters; MAX_TAGS] = [ZERO; MAX_TAGS];

/// Tag names by index; 0 is `untagged`.
static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

thread_local! {
    /// The tag the thread's allocations are counted under.
    static CURRENT: Cell<u8> = const { Cell::new(0) };
}

/// Turns counting on or off. What was counted stays counted, and is taken off its tag when it
/// is freed whether counting is on then or not.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Whether this executable's allocator is [`TrackingAllocator`]: without it there is nothing
/// to count, and every tag reads zero.
pub fn is_installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// What allocations are for. A `static`, so entering it costs a load once it has its index.
#[derive(Debug)]
pub struct Tag {
    name: &'static str,
    /// Its index plus one, once it has one.
    index: AtomicU8,
}

impl Tag {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            index: AtomicU8::new(0),
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    fn index(&self) -> u8 {
        match self.index.load(Ordering::Relaxed) {
            0 => {
                let index = register(self.name);
                self.index.store(index + 1, Ordering::Relaxed);
                index
            }
            stored => stored - 1,
        }
    }

    /// Counts the thread's allocations under this tag until the guard is dropped, when the
    /// tag before it is back. Off, it does nothing.
    pub fn enter(&'static self) -> TagGuard {
        if !is_enabled() {
            return TagGuard { previous: None };
        }
        let index = self.index();
        let previous = CURRENT.with(|current| current.replace(index));
        TagGuard {
            previous: Some(previous),
        }
    }
}

/// Puts the previous tag back when dropped ([`Tag::enter`]).
#[derive(Debug)]
#[must_use = "the tag is left as soon as the guard is dropped"]
pub struct TagGuard {
    previous: Option<u8>,
}

impl Drop for TagGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.previous {
            let _ = CURRENT.try_with(|current| current.set(previous));
        }
    }
}

/// The index of a tag name, given one if it has none. Names past [`MAX_TAGS`] share the last.
fn register(name: &'static str) -> u8 {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if names.is_empty() {
        names.push("untagged");
    }
    if let Some(index) = names.iter().position(|n| *n == name) {
        return index as u8;
    }
    if names.len() < MAX_TAGS {
        names.push(name);
        (names.len() - 1) as u8
    } else {
        (MAX_TAGS - 1) as u8
    }
}

/// One tag's share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagUsage {
    pub name: &'static str,
    /// Bytes counted under it and not yet freed.
    pub live_bytes: i64,
    pub live_allocations: i64,
    /// Allocations counted under it since the run began.
    pub allocations: u64,
}

/// Every tag's share, and what the allocator counted in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryReport {
    pub installed: bool,
    pub enabled: bool,
    /// By name, `untagged` first.
    pub tags: Vec<TagUsage>,
    /// The allocator's own total: every counted block not yet freed.
    pub live_bytes: i64,
}

impl MemoryReport {
    /// One tag's share, by name.
    pub fn tag(&self, name: &str) -> Option<&TagUsage> {
        self.tags.iter().find(|t| t.name == name)
    }
}

static TOTAL_LIVE: AtomicI64 = AtomicI64::new(0);

/// What every tag holds now.
pub fn report() -> MemoryReport {
    let names: Vec<&'static str> = {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        if names.is_empty() {
            names.push("untagged");
        }
        names.clone()
    };
    let tags = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let counters = &COUNTERS[index];
            TagUsage {
                name,
                live_bytes: counters.live_bytes.load(Ordering::Relaxed),
                live_allocations: counters.live_allocations.load(Ordering::Relaxed),
                allocations: counters.allocations.load(Ordering::Relaxed),
            }
        })
        .collect();
    MemoryReport {
        installed: is_installed(),
        enabled: is_enabled(),
        tags,
        live_bytes: TOTAL_LIVE.load(Ordering::Relaxed),
    }
}

/// The system allocator, counting by tag ([`Tag`]) while counting is on.
///
/// ```ignore
/// #[global_allocator]
/// static ALLOCATOR: ackee_core::memory::TrackingAllocator = ackee_core::memory::TrackingAllocator;
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct TrackingAllocator;

/// The header's size for an alignment: 16, or the alignment past that, so the block after it
/// stays aligned.
fn header(align: usize) -> usize {
    align.max(HEADER)
}

fn count(tag: u8, bytes: i64, allocations: i64) {
    let counters = &COUNTERS[tag as usize];
    counters.live_bytes.fetch_add(bytes, Ordering::Relaxed);
    counters
        .live_allocations
        .fetch_add(allocations, Ordering::Relaxed);
    if allocations > 0 {
        counters.allocations.fetch_add(1, Ordering::Relaxed);
    }
    TOTAL_LIVE.fetch_add(bytes, Ordering::Relaxed);
}

impl TrackingAllocator {
    /// Writes the header and counts the block, returning the caller's part of it.
    ///
    /// # Safety
    /// `base` is a block of `header(layout.align()) + layout.size()` bytes from the system
    /// allocator, or null.
    unsafe fn finish(base: *mut u8, layout: Layout) -> *mut u8 {
        if base.is_null() {
            return base;
        }
        let offset = header(layout.align());
        // SAFETY: the block is `offset` bytes longer than the caller's part.
        let user = unsafe { base.add(offset) };
        let mark = if ENABLED.load(Ordering::Relaxed) {
            let tag = CURRENT.try_with(Cell::get).unwrap_or(0);
            count(tag, layout.size() as i64, 1);
            tag as u32 + 1
        } else {
            0
        };
        // SAFETY: the header is at least 16 bytes, and `user` at least 4-aligned, so the four
        // bytes before it are in the header and aligned for a u32.
        unsafe { user.cast::<u32>().sub(1).write(mark) };
        user
    }

    /// The block's start, its layout with the header, and the tag it was counted under (0 for
    /// none, or the tag plus one).
    ///
    /// # Safety
    /// `ptr` came from this allocator with `layout`.
    unsafe fn base(ptr: *mut u8, layout: Layout) -> (*mut u8, Layout, u32) {
        let offset = header(layout.align());
        // SAFETY: `finish` wrote the mark in the four bytes before `ptr`.
        let mark = unsafe { ptr.cast::<u32>().sub(1).read() };
        // SAFETY: `ptr` is `offset` bytes into its block.
        let base = unsafe { ptr.sub(offset) };
        // SAFETY: this layout was valid when the block was allocated.
        let full = unsafe {
            Layout::from_size_align_unchecked(layout.size() + offset, layout.align().max(4))
        };
        (base, full, mark)
    }

    fn full_layout(layout: Layout) -> Option<Layout> {
        let offset = header(layout.align());
        Layout::from_size_align(layout.size().checked_add(offset)?, layout.align().max(4)).ok()
    }
}

// SAFETY: every block is the system allocator's, with the header in front; the caller's part
// is aligned as asked (the header is a multiple of the alignment) and as long as asked.
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !INSTALLED.load(Ordering::Relaxed) {
            INSTALLED.store(true, Ordering::Relaxed);
        }
        let Some(full) = Self::full_layout(layout) else {
            return std::ptr::null_mut();
        };
        // SAFETY: `full` is non-zero in size (it has the header).
        unsafe { Self::finish(System.alloc(full), layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let Some(full) = Self::full_layout(layout) else {
            return std::ptr::null_mut();
        };
        // SAFETY: as `alloc`.
        unsafe { Self::finish(System.alloc_zeroed(full), layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator with `layout`.
        let (base, full, mark) = unsafe { Self::base(ptr, layout) };
        if mark != 0 {
            count((mark - 1) as u8, -(layout.size() as i64), -1);
        }
        // SAFETY: the block came from the system allocator with `full`.
        unsafe { System.dealloc(base, full) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` came from this allocator with `layout`.
        let (base, full, mark) = unsafe { Self::base(ptr, layout) };
        let offset = header(layout.align());
        let Some(new_full) = new_size.checked_add(offset) else {
            return std::ptr::null_mut();
        };
        // SAFETY: the block came from the system allocator with `full`; the header moves with
        // it, since it is at the front.
        let moved = unsafe { System.realloc(base, full, new_full) };
        if moved.is_null() {
            return moved;
        }
        if mark != 0 {
            count((mark - 1) as u8, new_size as i64 - layout.size() as i64, 0);
        }
        // SAFETY: the new block is `offset` bytes longer than the caller's part.
        unsafe { moved.add(offset) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_registered_once() {
        static A: Tag = Tag::new("test a");
        static B: Tag = Tag::new("test b");
        let a = A.index();
        assert_eq!(A.index(), a);
        assert_ne!(B.index(), a);
        assert_eq!(register("test a"), a);
        assert!(report().tag("test b").is_some());
        assert_eq!(report().tags[0].name, "untagged");
    }
}
