//! Asset pools the frame reads as snapshots (Phase 23, step 1).
//!
//! The draw reads whole pools -- the ray scene's material table walks every material and
//! texture by slot, and virtual geometry, skinning, cloth, the voxel clipmap and foliage each
//! look meshes up as they go -- so a frame drawn on another thread than the one that uploads
//! needs the pools as they were when its world was read. A [`SharedPool`] keeps its values as
//! `Arc`s in a pool that is itself behind an `Arc`, and a [`PoolSnapshot`] is a second
//! reference to that pool: taking one copies nothing.
//!
//! A change made while a snapshot is still out copies the pool first -- its slots and a
//! reference count per value, never a value -- so the snapshot keeps what it had and the pool
//! goes on with the change. That is the "copied only on frames where something changed" of the
//! roadmap: a frame in which nothing is uploaded copies nothing, and on one thread, where the
//! frame's snapshot is gone before the next upload, nothing is copied at all. A value changed in
//! place ([`SharedPool::get_mut`]) is itself copied only if a snapshot still holds it.

use std::sync::Arc;

use ackee_core::{Handle, Pool};

fn inner<T>(handle: Handle<T>) -> Handle<Arc<T>> {
    Handle::from_raw_parts(handle.index(), handle.generation())
}

fn outer<T>(handle: Handle<Arc<T>>) -> Handle<T> {
    Handle::from_raw_parts(handle.index(), handle.generation())
}

/// A pool as one frame reads it: the values it held when the snapshot was taken, whatever has
/// been uploaded, changed or freed since.
pub(crate) struct PoolSnapshot<T>(Arc<Pool<Arc<T>>>);

impl<T> Clone for PoolSnapshot<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for PoolSnapshot<T> {
    fn default() -> Self {
        Self(Arc::new(Pool::new()))
    }
}

impl<T> std::fmt::Debug for PoolSnapshot<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolSnapshot")
            .field("len", &self.0.len())
            .finish()
    }
}

impl<T> PoolSnapshot<T> {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn contains(&self, handle: Handle<T>) -> bool {
        self.0.contains(inner(handle))
    }

    pub fn get(&self, handle: Handle<T>) -> Option<&T> {
        self.0.get(inner(handle)).map(|value| &**value)
    }

    /// Every live value with its handle, in slot order.
    pub fn iter(&self) -> impl Iterator<Item = (Handle<T>, &T)> {
        self.0
            .iter()
            .map(|(handle, value)| (outer(handle), &**value))
    }

    /// Whether two snapshots are of the same pool as it stood at one moment.
    #[cfg(test)]
    pub fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A pool the assets half writes and the frame reads through [`SharedPool::snapshot`].
///
/// It reads like a [`Pool`] (through [`PoolSnapshot`], which it dereferences to), and it is
/// written like one, with the one difference that [`SharedPool::remove`] hands back the value's
/// `Arc`, since a snapshot may still be holding it.
pub(crate) struct SharedPool<T> {
    current: PoolSnapshot<T>,
    /// How many changes found a snapshot still out and copied the pool to make them.
    copies: u64,
}

impl<T> Default for SharedPool<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::fmt::Debug for SharedPool<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedPool")
            .field("len", &self.current.len())
            .field("copies", &self.copies)
            .finish()
    }
}

impl<T> std::ops::Deref for SharedPool<T> {
    type Target = PoolSnapshot<T>;

    fn deref(&self) -> &PoolSnapshot<T> {
        &self.current
    }
}

impl<T> SharedPool<T> {
    pub fn new() -> Self {
        Self {
            current: PoolSnapshot::default(),
            copies: 0,
        }
    }

    /// The pool as it stands, for a frame to read while this one goes on changing.
    pub fn snapshot(&self) -> PoolSnapshot<T> {
        self.current.clone()
    }

    /// How many times a change has had to copy the pool because a snapshot was out.
    pub fn copies(&self) -> u64 {
        self.copies
    }

    /// The pool, to change: copied first where a snapshot still reads it.
    fn pool_mut(&mut self) -> &mut Pool<Arc<T>> {
        if Arc::strong_count(&self.current.0) > 1 {
            self.copies += 1;
        }
        Arc::make_mut(&mut self.current.0)
    }

    pub fn insert(&mut self, value: T) -> Handle<T> {
        outer(self.pool_mut().insert(Arc::new(value)))
    }

    /// The slot index the next [`SharedPool::insert`] will hand out.
    pub fn next_index(&self) -> u32 {
        self.current.0.next_index()
    }

    /// Puts `value` in `handle`'s place, handing back the one it replaces: every handle sees
    /// the new value and a snapshot taken before keeps the old. `None` for a stale handle.
    pub fn replace(&mut self, handle: Handle<T>, value: Arc<T>) -> Option<Arc<T>> {
        if !self.current.contains(handle) {
            return None;
        }
        let slot = self.pool_mut().get_mut(inner(handle))?;
        Some(std::mem::replace(slot, value))
    }

    /// Frees a value, handing back its `Arc`: a snapshot taken before may still hold it.
    pub fn remove(&mut self, handle: Handle<T>) -> Option<Arc<T>> {
        if !self.current.contains(handle) {
            return None;
        }
        self.pool_mut().remove(inner(handle))
    }
}

impl<T: Clone> SharedPool<T> {
    /// A value to change in place. A snapshot still holding it keeps the value as it was, which
    /// costs a copy of the value; on one thread there is none out and nothing is copied.
    pub fn get_mut(&mut self, handle: Handle<T>) -> Option<&mut T> {
        if !self.current.contains(handle) {
            return None;
        }
        self.pool_mut().get_mut(inner(handle)).map(Arc::make_mut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A snapshot is the pool as it stood: what is inserted, changed or removed after it is
    /// the pool's alone, and a pool nothing has snapshotted is changed without a copy.
    #[test]
    fn a_snapshot_keeps_the_pool_as_it_stood() {
        let mut pool = SharedPool::new();
        let a = pool.insert(String::from("a"));
        let b = pool.insert(String::from("b"));
        *pool.get_mut(a).unwrap() += "!";
        assert_eq!(pool.copies(), 0, "nothing was out, so nothing was copied");

        let frame = pool.snapshot();
        assert!(
            frame.same_as(&pool.snapshot()),
            "two snapshots of one moment are one pool"
        );
        let c = pool.insert(String::from("c"));
        assert_eq!(
            pool.copies(),
            1,
            "the first change after a snapshot copies the pool"
        );
        *pool.get_mut(a).unwrap() += "?";
        pool.remove(b);
        assert_eq!(pool.copies(), 1, "and only the first");

        assert_eq!(frame.get(a).map(String::as_str), Some("a!"));
        assert_eq!(frame.get(b).map(String::as_str), Some("b"));
        assert!(!frame.contains(c));
        assert_eq!(frame.len(), 2);

        assert_eq!(pool.get(a).map(String::as_str), Some("a!?"));
        assert!(!pool.contains(b));
        assert_eq!(pool.get(c).map(String::as_str), Some("c"));
        let listed: Vec<(Handle<String>, &String)> = pool.iter().collect();
        assert_eq!(
            listed,
            vec![(a, &String::from("a!?")), (c, &String::from("c"))]
        );

        drop(frame);
        pool.insert(String::from("d"));
        assert_eq!(
            pool.copies(),
            1,
            "with the snapshot gone, a change copies nothing"
        );
        assert!(pool.remove(b).is_none(), "a stale handle frees nothing");
        assert!(pool.get_mut(b).is_none());
    }

    /// What a snapshot costs, and what the first change after one costs when a frame still
    /// holds it (a render thread's case; on one thread nothing is held). Run in release with
    /// `cargo test --release -p ackee_render --lib shared_pool -- --ignored --nocapture`; the
    /// numbers are in `docs/perf.md`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn what_a_snapshot_costs() {
        use std::time::Instant;
        for size in [1_000usize, 10_000, 100_000] {
            let mut pool = SharedPool::new();
            let handles: Vec<Handle<[u64; 32]>> = (0..size).map(|_| pool.insert([7; 32])).collect();
            let rounds = 200u32;
            let start = Instant::now();
            for _ in 0..rounds {
                std::hint::black_box(pool.snapshot());
            }
            let snapshot = start.elapsed() / rounds;
            // A streaming frame: the frame holds its snapshot while the schedule uploads.
            let mut copy = std::time::Duration::ZERO;
            for round in 0..rounds {
                let held = pool.snapshot();
                let start = Instant::now();
                let fresh = pool.insert([round as u64; 32]);
                copy += start.elapsed();
                pool.remove(fresh);
                drop(held);
            }
            let copy = copy / rounds;
            // The same upload with nothing held (one thread).
            let start = Instant::now();
            for round in 0..rounds {
                let fresh = pool.insert([round as u64; 32]);
                pool.remove(fresh);
            }
            let unheld = start.elapsed() / rounds;
            std::hint::black_box(&handles);
            eprintln!(
                "{size:>7} values: snapshot {snapshot:?}, first change while held {copy:?}, \
                 change with none held {unheld:?}"
            );
        }
    }
}
