//! CPU memory by tag (Phase 47b).
//!
//! An executable that wants its allocations counted installs [`TrackingAllocator`] as its
//! global allocator; the player and the editor do. Code marks what its allocations are for
//! with a [`Tag`] ([`Tag::enter`]): every allocation a thread makes while a tag is entered is
//! counted under it, and freed from it wherever it is freed. The rest is counted as
//! `untagged`.
//!
//! Counting is off by default ([`set_enabled`]). Off, an allocation costs one relaxed atomic
//! load more than the system allocator's, a free a multiply and one load, and entering a tag
//! one load, so the tags can stay in the code of a shipping game. Blocks counted while it was
//! on and not yet freed cost more: a free whose shard of the ledger (below) holds any takes
//! that shard's lock to look for its block.
//!
//! The allocator never touches memory outside the blocks it hands out: each block is exactly
//! what the system allocator gave for the caller's layout. A block counted while counting is on
//! is remembered in a ledger, a hash table keyed by the block's address that holds the tag it
//! was counted under. A free looks its block up there, takes it off that tag and forgets it; a
//! block made with counting off was never remembered, so turning counting on part-way through a
//! run never takes from a tag what was never added to it. The ledger lives in memory the
//! allocator asks the system for directly, so it never allocates from itself, and is split
//! into shards, each behind its own short lock that nothing allocates or panics under.
//!
//! The ledger remembers at most [`block_limit`] blocks at once ([`DEFAULT_BLOCK_LIMIT`] unless
//! [`set_block_limit`] says otherwise), or fewer if the system cannot give it the memory. A
//! block made past that is not counted under any tag; it is counted instead in the `overflow`
//! tag's `allocations` ([`OVERFLOW_TAG`]), so the report says that its live figures are short,
//! and by how many blocks, while every tag still adds up to the allocator's total.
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
use std::cell::{Cell, UnsafeCell};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};

/// How many tags there can be, `untagged` and `overflow` among them.
pub const MAX_TAGS: usize = 64;

/// The tag that counts the blocks the ledger could not remember: made while counting was on,
/// once [`block_limit`] blocks were already remembered (or the system had no memory left for
/// the ledger). Only its `allocations` moves; those blocks are in no tag's live figures, nor in
/// the allocator's total.
pub const OVERFLOW_TAG: &str = "overflow";

/// How many counted blocks the ledger remembers at once unless [`set_block_limit`] says
/// otherwise: about 8.4 million. Full, the ledger holds 9 to 18 bytes a block, so about 75 to
/// 150 MiB.
pub const DEFAULT_BLOCK_LIMIT: usize = 1 << 23;

/// `untagged`'s index.
const UNTAGGED: u8 = 0;
/// `overflow`'s index.
const OVERFLOW: u8 = 1;

static ENABLED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// What the installed allocator counts.
static TRACKER: Tracker = Tracker::new(DEFAULT_BLOCK_LIMIT);

/// Tag names by index; 0 is `untagged` and 1 is `overflow`.
static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

thread_local! {
    /// The tag the thread's allocations are counted under.
    static CURRENT: Cell<u8> = const { Cell::new(UNTAGGED) };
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

/// Sets how many counted blocks the ledger remembers at once. It is split evenly over the
/// ledger's shards, so the limit is rounded up to a multiple of 64, and a shard that fills
/// before the others sends its blocks to `overflow` a little early. Lowering it below what is
/// remembered forgets nothing: those blocks are still taken off their tags when freed.
pub fn set_block_limit(blocks: usize) {
    TRACKER.ledger.limit.store(blocks, Ordering::Relaxed);
}

/// How many counted blocks the ledger remembers at once ([`set_block_limit`]).
pub fn block_limit() -> usize {
    TRACKER.ledger.limit.load(Ordering::Relaxed)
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

/// What the task pool's work is counted under when whoever gave it had no tag of its own.
pub static TASKS: Tag = Tag::new("tasks");

/// The tag the calling thread counts under now, carried to work that runs on another thread
/// (Phase 47b): the task pool's workers count what they do for a system under the system's tag,
/// rather than as `untagged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inherited(u8);

impl Inherited {
    /// The calling thread's tag.
    pub fn here() -> Self {
        Self(CURRENT.try_with(Cell::get).unwrap_or(UNTAGGED))
    }

    /// Counts this thread's allocations under the inherited tag until the guard is dropped, or
    /// under `fallback` where the work was given untagged. Off, it does nothing.
    pub fn enter(self, fallback: &'static Tag) -> TagGuard {
        if !is_enabled() {
            return TagGuard { previous: None };
        }
        let index = if self.0 == UNTAGGED {
            fallback.index()
        } else {
            self.0
        };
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

/// The tag names, with `untagged` and `overflow` first.
fn names() -> std::sync::MutexGuard<'static, Vec<&'static str>> {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if names.is_empty() {
        names.push("untagged");
        names.push(OVERFLOW_TAG);
    }
    names
}

/// The index of a tag name, given one if it has none. Names past [`MAX_TAGS`] share the last.
fn register(name: &'static str) -> u8 {
    let mut names = names();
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

/// What every tag holds now.
pub fn report() -> MemoryReport {
    let names: Vec<&'static str> = names().clone();
    MemoryReport {
        installed: is_installed(),
        enabled: is_enabled(),
        tags: TRACKER.tags(&names),
        live_bytes: TRACKER.total.load(Ordering::Relaxed),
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

/// The tag a block made now is counted under, or `None` with counting off.
fn counting_tag() -> Option<u8> {
    if ENABLED.load(Ordering::Relaxed) {
        Some(CURRENT.try_with(Cell::get).unwrap_or(UNTAGGED))
    } else {
        None
    }
}

/// Where the callers' blocks come from: the system allocator.
#[cfg(not(all(miri, windows)))]
const BLOCKS: System = System;

/// Where the callers' blocks come from under Miri on Windows: the system allocator, but for
/// blocks aligned past 16 bytes. For those, std's Windows allocator asks the heap for more and
/// keeps the heap's pointer in a header in front of the block, the very design this allocator
/// gave up, and Miri rejects it for the same reasons (ADR 0085). So under Miri on Windows they
/// come from Miri's own allocator instead; everywhere else, and under Miri on Linux as CI
/// runs it, every block is the system's.
#[cfg(all(miri, windows))]
const BLOCKS: miri_blocks::Blocks = miri_blocks::Blocks;

#[cfg(all(miri, windows))]
mod miri_blocks {
    use std::alloc::{GlobalAlloc, Layout, System};

    /// The largest alignment std's Windows allocator gives without a header.
    const HEAP_ALIGN: usize = 16;

    unsafe extern "Rust" {
        fn miri_alloc(size: usize, align: usize) -> *mut u8;
        fn miri_dealloc(ptr: *mut u8, size: usize, align: usize);
    }

    pub struct Blocks;

    // SAFETY: a block is the system's or Miri's by its alignment alone, which a block keeps
    // for its life, so it always goes back to the allocator it came from.
    unsafe impl GlobalAlloc for Blocks {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if layout.align() <= HEAP_ALIGN {
                // SAFETY: the caller's layout.
                unsafe { System.alloc(layout) }
            } else {
                // SAFETY: Miri's allocator takes any size and power-of-two alignment.
                unsafe { miri_alloc(layout.size(), layout.align()) }
            }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if layout.align() <= HEAP_ALIGN {
                // SAFETY: the block is the system's, made with `layout`.
                unsafe { System.dealloc(ptr, layout) }
            } else {
                // SAFETY: the block is Miri's, made with `layout`.
                unsafe { miri_dealloc(ptr, layout.size(), layout.align()) }
            }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if layout.align() <= HEAP_ALIGN {
                // SAFETY: the caller's layout.
                unsafe { System.alloc_zeroed(layout) }
            } else {
                // SAFETY: the caller's layout; `alloc` zeroes nothing, so the block is zeroed
                // here, as the trait's own `alloc_zeroed` does.
                unsafe {
                    let ptr = self.alloc(layout);
                    if !ptr.is_null() {
                        ptr.write_bytes(0, layout.size());
                    }
                    ptr
                }
            }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            if layout.align() <= HEAP_ALIGN {
                // SAFETY: the block is the system's, made with `layout`.
                unsafe { System.realloc(ptr, layout, new_size) }
            } else {
                // SAFETY: the new layout is valid, as the caller vouches; the block is Miri's,
                // and is copied to a new one and freed, as the trait's own `realloc` does.
                unsafe {
                    let new = Layout::from_size_align_unchecked(new_size, layout.align());
                    let moved = self.alloc(new);
                    if !moved.is_null() {
                        ptr.copy_to_nonoverlapping(moved, layout.size().min(new_size));
                        self.dealloc(ptr, layout);
                    }
                    moved
                }
            }
        }
    }
}

// SAFETY: every call is passed on to the system allocator (`BLOCKS`) with exactly the pointer,
// layout and size it was given, and its result returned as it came; the counting around it
// reads and writes only the allocator's own statics and the ledger's tables, which are blocks
// of the system allocator's that no caller ever sees.
unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !INSTALLED.load(Ordering::Relaxed) {
            INSTALLED.store(true, Ordering::Relaxed);
        }
        // SAFETY: the caller's layout, which is non-zero in size.
        let ptr = unsafe { BLOCKS.alloc(layout) };
        if let Some(tag) = counting_tag() {
            TRACKER.made(ptr.addr(), layout.size(), tag);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as `alloc`.
        let ptr = unsafe { BLOCKS.alloc_zeroed(layout) };
        if let Some(tag) = counting_tag() {
            TRACKER.made(ptr.addr(), layout.size(), tag);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // The block is forgotten before the system has it back, so its address is never in
        // the ledger twice: no other thread can be given it until then.
        TRACKER.freed(ptr.addr(), layout.size());
        // SAFETY: `ptr` came from the system allocator with `layout`.
        unsafe { BLOCKS.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Forgotten first, as in `dealloc`: a block that moves is freed by the system.
        let tag = TRACKER.ledger.remove(ptr.addr());
        // SAFETY: `ptr` came from the system allocator with `layout`, and the caller vouches
        // for `new_size`.
        let moved = unsafe { BLOCKS.realloc(ptr, layout, new_size) };
        if let Some(tag) = tag {
            TRACKER.resized(tag, ptr.addr(), layout.size(), moved.addr(), new_size);
        }
        moved
    }
}

/// One tag's counters.
struct Counters {
    live_bytes: AtomicI64,
    live_allocations: AtomicI64,
    allocations: AtomicU64,
}

impl Counters {
    const fn new() -> Self {
        Self {
            live_bytes: AtomicI64::new(0),
            live_allocations: AtomicI64::new(0),
            allocations: AtomicU64::new(0),
        }
    }
}

/// The counters, and the ledger that says which tag a block was counted under. The installed
/// allocator's is [`TRACKER`]; the tests make small ones of their own.
struct Tracker {
    tags: [Counters; MAX_TAGS],
    /// Every counted block not yet freed, in bytes.
    total: AtomicI64,
    ledger: Ledger,
}

impl Tracker {
    const fn new(limit: usize) -> Self {
        Self {
            tags: [const { Counters::new() }; MAX_TAGS],
            total: AtomicI64::new(0),
            ledger: Ledger::new(limit),
        }
    }

    fn count(&self, tag: u8, bytes: i64, allocations: i64) {
        let counters = &self.tags[tag as usize];
        counters.live_bytes.fetch_add(bytes, Ordering::Relaxed);
        counters
            .live_allocations
            .fetch_add(allocations, Ordering::Relaxed);
        if allocations > 0 {
            counters.allocations.fetch_add(1, Ordering::Relaxed);
        }
        self.total.fetch_add(bytes, Ordering::Relaxed);
    }

    /// A counted block the ledger could not remember.
    fn lost(&self) {
        self.tags[OVERFLOW as usize]
            .allocations
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a block just made at `addr` (0 when the system had no memory) under `tag`.
    fn made(&self, addr: usize, size: usize, tag: u8) {
        if addr == 0 {
            return;
        }
        if self.ledger.insert(addr, tag) {
            self.count(tag, size as i64, 1);
        } else {
            self.lost();
        }
    }

    /// Takes a block about to be freed off the tag it was counted under, if it was counted.
    fn freed(&self, addr: usize, size: usize) {
        if let Some(tag) = self.ledger.remove(addr) {
            self.count(tag, -(size as i64), -1);
        }
    }

    /// Counts a block counted under `tag` and resized from `old` to `new`, after the ledger
    /// forgot it at `old`. `new` is 0 when the system could not resize it and it stays at
    /// `old`. A block the ledger has no room for any more is taken off its tag and counted in
    /// `overflow`, as one made past the limit would have been.
    fn resized(&self, tag: u8, old: usize, old_size: usize, new: usize, new_size: usize) {
        let (at, size) = if new == 0 {
            (old, old_size)
        } else {
            (new, new_size)
        };
        if self.ledger.insert(at, tag) {
            self.count(tag, size as i64 - old_size as i64, 0);
        } else {
            self.count(tag, -(old_size as i64), -1);
            self.lost();
        }
    }

    fn tags(&self, names: &[&'static str]) -> Vec<TagUsage> {
        names
            .iter()
            .zip(&self.tags)
            .map(|(name, counters)| TagUsage {
                name,
                live_bytes: counters.live_bytes.load(Ordering::Relaxed),
                live_allocations: counters.live_allocations.load(Ordering::Relaxed),
                allocations: counters.allocations.load(Ordering::Relaxed),
            })
            .collect()
    }
}

/// How many shards the ledger is split into. A power of two.
const SHARDS: usize = 64;
/// The bits of a block's hash that pick its shard.
const SHARD_BITS: u32 = SHARDS.trailing_zeros();
/// The fewest slots a shard's table has once it has one. A power of two.
const FIRST_SLOTS: usize = 64;

/// Which tag each counted block was counted under, by the block's address.
struct Ledger {
    shards: [Shard; SHARDS],
    /// [`block_limit`].
    limit: AtomicUsize,
}

impl Ledger {
    const fn new(limit: usize) -> Self {
        Self {
            shards: [const { Shard::new() }; SHARDS],
            limit: AtomicUsize::new(limit),
        }
    }

    fn shard(&self, hash: u64) -> &Shard {
        &self.shards[hash as usize & (SHARDS - 1)]
    }

    /// Remembers a block at `addr` (not 0, and not remembered already) as counted under `tag`.
    /// False if its shard is full or the system had no memory to grow it.
    fn insert(&self, addr: usize, tag: u8) -> bool {
        let hash = mix(addr);
        let room = self.limit.load(Ordering::Relaxed).div_ceil(SHARDS);
        self.shard(hash).insert(addr, hash, tag, room)
    }

    /// Forgets a block at `addr`, returning the tag it was counted under, or `None` if it was
    /// never remembered.
    fn remove(&self, addr: usize) -> Option<u8> {
        let hash = mix(addr);
        self.shard(hash).remove(addr, hash)
    }

    /// How many blocks it remembers.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.len.load(Ordering::Relaxed))
            .sum()
    }
}

/// A block's address, mixed so every bit of it reaches the bits that pick the shard and the
/// slot (block addresses share their low bits, from alignment, and their high ones).
fn mix(addr: usize) -> u64 {
    let mut x = addr as u64;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x
}

/// Part of the ledger, behind its own lock. A cache line of its own, so a thread taking one
/// shard's lock does not slow a thread reading another's length.
#[repr(align(64))]
struct Shard {
    locked: AtomicBool,
    /// How many blocks its table holds. Written under the lock; read without it, so a free
    /// whose shard is empty (always, while counting has never been on) takes no lock. A block
    /// in the table was put there before the pointer to it was returned, so whichever thread
    /// frees it reads a length that counts it.
    len: AtomicUsize,
    table: UnsafeCell<Table>,
}

// SAFETY: the table is read and written only by the thread holding `locked`, which is taken
// with acquire ordering and let go with release; the rest are atomics.
unsafe impl Sync for Shard {}

impl Shard {
    const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            len: AtomicUsize::new(0),
            table: UnsafeCell::new(Table::EMPTY),
        }
    }

    /// Takes the lock. Nothing done under it allocates from the tracking allocator or panics,
    /// so an allocation from a thread-local's destructor, a panic or another thread can never
    /// find it held by a thread that is waiting on itself.
    fn lock(&self) -> Locked<'_> {
        let mut spins = 0u32;
        loop {
            if self
                .locked
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return Locked { shard: self };
            }
            while self.locked.load(Ordering::Relaxed) {
                if spins < 64 {
                    spins += 1;
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
            }
        }
    }

    fn insert(&self, addr: usize, hash: u64, tag: u8, room: usize) -> bool {
        let mut locked = self.lock();
        let len = self.len.load(Ordering::Relaxed);
        if len >= room {
            return false;
        }
        let table = locked.table();
        // At most half full, so a probe always ends at an empty slot.
        if (len + 1) * 2 > table.slots && !table.resize((table.slots * 2).max(FIRST_SLOTS)) {
            return false;
        }
        table.put(addr, hash, tag);
        self.len.store(len + 1, Ordering::Relaxed);
        true
    }

    fn remove(&self, addr: usize, hash: u64) -> Option<u8> {
        if self.len.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let mut locked = self.lock();
        let table = locked.table();
        let tag = table.take(addr, hash)?;
        let len = self.len.load(Ordering::Relaxed) - 1;
        self.len.store(len, Ordering::Relaxed);
        // Halved once an eighth full, so it is a quarter full after: a block made and freed
        // over and over at the boundary does not resize it every time.
        if table.slots > FIRST_SLOTS && len * 8 < table.slots {
            // If the system has no memory for the smaller table, the larger one stays.
            let _ = table.resize(table.slots / 2);
        }
        Some(tag)
    }
}

/// A shard's lock, held.
struct Locked<'a> {
    shard: &'a Shard,
}

impl Locked<'_> {
    fn table(&mut self) -> &mut Table {
        // SAFETY: the lock is held, so no other thread reads or writes the table until it is
        // let go, which is after this borrow of `self` ends.
        unsafe { &mut *self.shard.table.get() }
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        self.shard.locked.store(false, Ordering::Release);
    }
}

/// An open-addressing hash table of block addresses and their tags, with linear probing. Its
/// storage is one block of the system allocator's: `slots` addresses (0 for an empty slot,
/// since no block is at 0), then `slots` tags.
struct Table {
    keys: *mut usize,
    tags: *mut u8,
    /// 0, or a power of two.
    slots: usize,
}

impl Table {
    const EMPTY: Self = Self {
        keys: std::ptr::null_mut(),
        tags: std::ptr::null_mut(),
        slots: 0,
    };

    fn layout(slots: usize) -> Option<Layout> {
        let keys = Layout::array::<usize>(slots).ok()?;
        let tags = Layout::array::<u8>(slots).ok()?;
        Some(keys.extend(tags).ok()?.0)
    }

    /// A table of `slots` empty slots (at least one), from the system allocator.
    fn with_slots(slots: usize) -> Option<Self> {
        let layout = Self::layout(slots)?;
        // SAFETY: the layout is non-zero in size.
        let keys = unsafe { System.alloc_zeroed(layout) }.cast::<usize>();
        if keys.is_null() {
            return None;
        }
        // SAFETY: the tags follow the `slots` keys in the same block.
        let tags = unsafe { keys.add(slots) }.cast::<u8>();
        Some(Self { keys, tags, slots })
    }

    /// The slot a block hashed to `hash` would be in if no other were in the way.
    fn home(&self, hash: u64) -> usize {
        (hash >> SHARD_BITS) as usize & (self.slots - 1)
    }

    fn key(&self, slot: usize) -> usize {
        // SAFETY: every slot asked for is masked to the table's size.
        unsafe { self.keys.add(slot).read() }
    }

    fn tag(&self, slot: usize) -> u8 {
        // SAFETY: as `key`.
        unsafe { self.tags.add(slot).read() }
    }

    fn set(&mut self, slot: usize, key: usize, tag: u8) {
        // SAFETY: as `key`; `&mut self` means nothing else reads the table meanwhile.
        unsafe {
            self.keys.add(slot).write(key);
            self.tags.add(slot).write(tag);
        }
    }

    /// Puts a block in the table, which has an empty slot.
    fn put(&mut self, addr: usize, hash: u64, tag: u8) {
        let mut slot = self.home(hash);
        while self.key(slot) != 0 {
            slot = (slot + 1) & (self.slots - 1);
        }
        self.set(slot, addr, tag);
    }

    /// Takes a block out of the table, returning its tag. The blocks after it in its run move
    /// back to fill the gap (backward-shift deletion), so a probe never needs a tombstone to
    /// step over.
    fn take(&mut self, addr: usize, hash: u64) -> Option<u8> {
        if self.slots == 0 {
            return None;
        }
        let mask = self.slots - 1;
        let mut slot = self.home(hash);
        loop {
            match self.key(slot) {
                0 => return None,
                key if key == addr => break,
                _ => slot = (slot + 1) & mask,
            }
        }
        let tag = self.tag(slot);
        let mut hole = slot;
        let mut next = slot;
        loop {
            next = (next + 1) & mask;
            let key = self.key(next);
            if key == 0 {
                break;
            }
            // A block may move back into the hole if the hole is between its home slot and
            // where it is now, as a probe from its home would pass through the hole.
            let home = self.home(mix(key));
            if next.wrapping_sub(home) & mask >= next.wrapping_sub(hole) & mask {
                self.set(hole, key, self.tag(next));
                hole = next;
            }
        }
        self.set(hole, 0, 0);
        Some(tag)
    }

    /// Moves every block into a new table of `slots` slots, and gives the old one back to the
    /// system. False, leaving the table as it was, if the system has no memory for it.
    fn resize(&mut self, slots: usize) -> bool {
        let Some(mut new) = Self::with_slots(slots) else {
            return false;
        };
        for slot in 0..self.slots {
            let key = self.key(slot);
            if key != 0 {
                new.put(key, mix(key), self.tag(slot));
            }
        }
        // The old table is dropped, which gives its storage back.
        *self = new;
        true
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        if self.slots == 0 {
            return;
        }
        if let Some(layout) = Self::layout(self.slots) {
            // SAFETY: the storage came from the system allocator with this layout, and nothing
            // points into it once the table is gone.
            unsafe { System.dealloc(self.keys.cast(), layout) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many blocks the tests below make: fewer under Miri, which is slow, but still
    /// enough to grow and shrink a shard's table several times.
    const BLOCKS: usize = if cfg!(miri) { 3000 } else { 100_000 };

    /// Made-up block addresses, 16 apart as the system's are, from `start`.
    fn addresses(start: usize, n: usize) -> impl Iterator<Item = usize> {
        (0..n).map(move |i| start + 16 * i)
    }

    fn live(tracker: &Tracker, tag: u8) -> (i64, i64) {
        let counters = &tracker.tags[tag as usize];
        (
            counters.live_bytes.load(Ordering::Relaxed),
            counters.live_allocations.load(Ordering::Relaxed),
        )
    }

    fn sum_matches_total(tracker: &Tracker) -> bool {
        let sum: i64 = tracker
            .tags
            .iter()
            .map(|c| c.live_bytes.load(Ordering::Relaxed))
            .sum();
        sum == tracker.total.load(Ordering::Relaxed)
    }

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
        assert_eq!(report().tags[OVERFLOW as usize].name, OVERFLOW_TAG);
        assert_eq!(register(OVERFLOW_TAG), OVERFLOW);
    }

    #[test]
    fn the_ledger_finds_every_block_it_holds_as_it_grows_and_shrinks() {
        let ledger = Ledger::new(usize::MAX);
        for (i, addr) in addresses(0x1_0000, BLOCKS).enumerate() {
            assert!(ledger.insert(addr, (i % 7) as u8));
        }
        assert_eq!(ledger.len(), BLOCKS);
        assert_eq!(ledger.remove(0x10), None, "a block never remembered");
        // Every third block, so the runs left behind have holes to close.
        for (i, addr) in addresses(0x1_0000, BLOCKS).enumerate().step_by(3) {
            assert_eq!(ledger.remove(addr), Some((i % 7) as u8));
            assert_eq!(ledger.remove(addr), None, "forgotten once taken");
        }
        for (i, addr) in addresses(0x1_0000, BLOCKS).enumerate() {
            let expected = (i % 3 != 0).then_some((i % 7) as u8);
            assert_eq!(ledger.remove(addr), expected);
        }
        assert_eq!(ledger.len(), 0);
        for shard in &ledger.shards {
            // SAFETY: no other thread has this ledger.
            let slots = unsafe { (*shard.table.get()).slots };
            assert!(slots <= FIRST_SLOTS, "shrunk back once emptied: {slots}");
        }
    }

    #[test]
    fn a_table_closes_the_gap_across_its_end() {
        let mut table = Table::with_slots(8).unwrap();
        // Blocks whose home is the last slot, so their run wraps around to the start, and one
        // whose home is the first, which they push along.
        let homed = |slot: usize| (1..).filter(move |addr| table_home(8, *addr) == slot);
        let wrapping: Vec<usize> = homed(7).take(3).collect();
        let first = homed(0).next().unwrap();
        for &addr in wrapping.iter().chain([&first]) {
            table.put(addr, mix(addr), addr as u8);
        }
        assert_eq!(table.key(2), first, "pushed along by the run before it");
        assert_eq!(
            table.take(wrapping[0], mix(wrapping[0])),
            Some(wrapping[0] as u8)
        );
        assert_eq!(table.key(1), first, "moved back towards its home");
        assert_eq!(table.take(0x7777, mix(0x7777)), None);
        for &addr in wrapping[1..].iter().chain([&first]) {
            assert_eq!(table.take(addr, mix(addr)), Some(addr as u8));
        }
        assert!((0..8).all(|slot| table.key(slot) == 0));
        assert!(table.resize(1));
    }

    /// The home slot of `addr` in a table of `slots` slots.
    fn table_home(slots: usize, addr: usize) -> usize {
        (mix(addr) >> SHARD_BITS) as usize & (slots - 1)
    }

    #[test]
    fn a_block_is_taken_off_its_tag_and_one_made_with_counting_off_is_not() {
        let tracker = Tracker::new(usize::MAX);
        tracker.made(0x100, 40, 3);
        tracker.made(0x200, 8, 4);
        assert_eq!(live(&tracker, 3), (40, 1));
        tracker.freed(0x100, 40);
        assert_eq!(live(&tracker, 3), (0, 0));
        // A block never made under a tag, freed: nothing moves.
        tracker.freed(0x300, 1000);
        assert_eq!(live(&tracker, 4), (8, 1));
        assert_eq!(tracker.total.load(Ordering::Relaxed), 8);
        tracker.made(0, 16, 3);
        assert_eq!(
            live(&tracker, 3),
            (0, 0),
            "a failed allocation is not counted"
        );
    }

    #[test]
    fn a_resized_block_stays_on_its_tag_whether_it_moves_or_not() {
        let tracker = Tracker::new(usize::MAX);
        tracker.made(0x100, 40, 3);

        // In place.
        let tag = tracker.ledger.remove(0x100).unwrap();
        tracker.resized(tag, 0x100, 40, 0x100, 100);
        assert_eq!(live(&tracker, 3), (100, 1));

        // Moved: the old address is forgotten and the new one remembered.
        let tag = tracker.ledger.remove(0x100).unwrap();
        tracker.resized(tag, 0x100, 100, 0x900, 30);
        assert_eq!(live(&tracker, 3), (30, 1));
        assert_eq!(tracker.ledger.remove(0x100), None);

        // Failed: it stays where it was, as big as it was.
        let tag = tracker.ledger.remove(0x900).unwrap();
        tracker.resized(tag, 0x900, 30, 0, 5000);
        assert_eq!(live(&tracker, 3), (30, 1));

        tracker.freed(0x900, 30);
        assert_eq!(live(&tracker, 3), (0, 0));
        assert_eq!(tracker.tags[3].allocations.load(Ordering::Relaxed), 1);
        assert!(sum_matches_total(&tracker));
    }

    #[test]
    fn past_the_limit_blocks_go_to_overflow_and_the_counts_stay_whole() {
        // One block a shard; 64 in all.
        let tracker = Tracker::new(SHARDS);
        let n = 4 * SHARDS;
        for addr in addresses(0x1000, n) {
            tracker.made(addr, 10, 2);
        }
        let (bytes, blocks) = live(&tracker, 2);
        let lost = tracker.tags[OVERFLOW as usize]
            .allocations
            .load(Ordering::Relaxed);
        assert!(blocks <= SHARDS as i64);
        assert_eq!(blocks + lost as i64, n as i64, "each counted or lost");
        assert_eq!(bytes, 10 * blocks);
        assert_eq!(live(&tracker, OVERFLOW), (0, 0));
        assert!(sum_matches_total(&tracker));

        // Freeing every block, the lost ones among them, leaves nothing behind.
        for addr in addresses(0x1000, n) {
            tracker.freed(addr, 10);
        }
        assert_eq!(live(&tracker, 2), (0, 0));
        assert_eq!(tracker.total.load(Ordering::Relaxed), 0);

        // A block that grows into a full shard is taken off its tag, into overflow.
        let tracker = Tracker::new(SHARDS);
        tracker.made(0x40, 10, 2);
        let tag = tracker.ledger.remove(0x40).unwrap();
        tracker.ledger.limit.store(0, Ordering::Relaxed);
        tracker.resized(tag, 0x40, 10, 0x80, 20);
        assert_eq!(live(&tracker, 2), (0, 0));
        assert_eq!(
            tracker.tags[OVERFLOW as usize]
                .allocations
                .load(Ordering::Relaxed),
            1
        );
        assert!(sum_matches_total(&tracker));
    }

    #[test]
    fn threads_share_the_ledger() {
        static TRACKER: Tracker = Tracker::new(usize::MAX);
        let per_thread = BLOCKS / 10;
        // Each thread makes its blocks and the next one frees them, as a channel would.
        std::thread::scope(|scope| {
            for t in 0..4 {
                scope.spawn(move || {
                    for addr in addresses(0x100_0000 * (t + 1), per_thread) {
                        TRACKER.made(addr, 8, t as u8 + 2);
                    }
                });
            }
        });
        std::thread::scope(|scope| {
            for t in 0..4 {
                scope.spawn(move || {
                    let from = (t + 1) % 4;
                    for addr in addresses(0x100_0000 * (from + 1), per_thread) {
                        TRACKER.freed(addr, 8);
                    }
                });
            }
        });
        for tag in 2..6 {
            assert_eq!(live(&TRACKER, tag), (0, 0));
        }
        assert_eq!(TRACKER.ledger.len(), 0);
    }
}
