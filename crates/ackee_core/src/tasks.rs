//! The engine's worker pool.
//!
//! One pool per process, shared by the schedule, parallel queries, physics, cooking and the
//! editor's background jobs. It is built the first time it is used and lives for the rest of
//! the process.
//!
//! ```
//! use ackee_core::tasks;
//!
//! let squares = tasks::par_chunks(&[1, 2, 3, 4, 5, 6], 2, |start, chunk| {
//!     (start, chunk.iter().map(|n| n * n).sum::<i32>())
//! });
//! assert_eq!(squares, [(0, 5), (2, 25), (4, 61)]);
//! ```
//!
//! # How many threads
//!
//! In order:
//!
//! 1. `ACKEE_THREADS`, if it parses as a number of at least 1.
//! 2. Whatever [`configure`] was given (the player, editor and server pass `[engine] threads`
//!    from `ackee.toml`).
//! 3. [`std::thread::available_parallelism`] minus one, at least 1 — the calling thread does
//!    its share of the work, and oversubscribing costs more in scheduling than it returns.
//!
//! **One thread means no pool at all.** Every entry point here runs its work inline on the
//! caller, so `ACKEE_THREADS=1` is not "the parallel engine with one worker" but the
//! single-threaded engine: same thread, same thread-locals, same order. That is what makes it
//! a usable reference for the parity and determinism tests.
//!
//! # Determinism
//!
//! [`par_chunks`] and [`par_chunks_mut`] split a slice at fixed boundaries and return results
//! in chunk order, never in completion order, so a parallel walk produces exactly what a
//! serial walk would have produced. Anything built from one — draw lists, cull results — is
//! byte-identical between thread counts.
//!
//! # Memory tags
//!
//! Work handed to the pool is counted under the memory tag of the thread that handed it over
//! ([`crate::memory::Inherited`]), so a system's parallel work lands under the system's tag;
//! work handed over untagged is counted under `tasks` (Phase 47b).
//!
//! # Not for blocking work
//!
//! Disk reads and decodes belong on the VFS I/O pool (`ackee_vfs::task::spawn_blocking`,
//! threads named `ackee-io-N`). A blocking read parked on a compute worker holds a core that
//! the frame is waiting on.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Requested thread count, or 0 when [`configure`] has not been called.
static REQUESTED: AtomicUsize = AtomicUsize::new(0);

/// Returned by [`configure`] when the pool has already been built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyStarted;

impl std::fmt::Display for AlreadyStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the worker pool is already running; configure it before its first use")
    }
}

impl std::error::Error for AlreadyStarted {}

/// Asks for `threads` workers, overriding `available_parallelism`. `ACKEE_THREADS` still wins.
///
/// Must be called before anything uses the pool; afterwards the size is fixed and this returns
/// [`AlreadyStarted`] rather than quietly ignoring the setting.
pub fn configure(threads: usize) -> Result<(), AlreadyStarted> {
    if started() {
        return Err(AlreadyStarted);
    }
    REQUESTED.store(threads.max(1), Ordering::Relaxed);
    if started() {
        return Err(AlreadyStarted);
    }
    Ok(())
}

/// The size the pool was built at, or will be built at.
pub fn thread_count() -> usize {
    imp::thread_count()
}

/// True once work has actually run on the pool.
pub fn started() -> bool {
    imp::started()
}

fn resolve_thread_count() -> usize {
    // `core.threads`, or its old name `ACKEE_THREADS` (Phase 85b); 0 leaves it to the
    // project and the CPU.
    if let Ok(threads) = usize::try_from(crate::cvar::int("core.threads"))
        && threads >= 1
    {
        return threads;
    }
    match REQUESTED.load(Ordering::Relaxed) {
        0 => std::thread::available_parallelism()
            .map_or(1, |n| n.get().saturating_sub(1))
            .max(1),
        n => n,
    }
}

/// Runs `body` with a scope that outlives every task spawned into it.
///
/// ```
/// use ackee_core::tasks;
///
/// let mut left = [0u32; 4];
/// let mut right = [0u32; 4];
/// tasks::scope(|s| {
///     s.spawn(|| left.fill(1));
///     s.spawn(|| right.fill(2));
/// });
/// assert_eq!((left[0], right[0]), (1, 2));
/// ```
pub fn scope<'scope, R: Send>(body: impl FnOnce(&Scope<'scope, '_>) -> R + Send) -> R {
    imp::scope(body)
}

/// [`scope`], with `body` run on the calling thread rather than handed to a worker: the caller
/// works alongside the tasks it spawns and then waits for them.
///
/// For a thread outside the pool that hands work to it and has its own share to do (the render
/// thread recording a frame's groups, Phase 23). With one thread the tasks run where they are
/// spawned, in order, as with [`scope`].
///
/// ```
/// use ackee_core::tasks;
///
/// let caller = std::thread::current().id();
/// let mut ran_here = false;
/// let mut other = 0;
/// tasks::scope_here(|s| {
///     s.spawn(|| other = 2);
///     ran_here = std::thread::current().id() == caller;
/// });
/// assert!(ran_here);
/// assert_eq!(other, 2);
/// ```
pub fn scope_here<'scope, R>(body: impl FnOnce(&Scope<'scope, '_>) -> R) -> R {
    imp::scope_here(body)
}

/// [`par_chunks`] for a thread outside the pool: the caller takes chunks itself, in order, and
/// workers that are free take the others, so the call is never slower than the caller doing it
/// alone however busy the pool is with someone else's work. Results come back in chunk order.
///
/// ```
/// use ackee_core::tasks;
///
/// let sums = tasks::par_chunks_here(&[1, 2, 3, 4, 5], 2, |start, chunk| {
///     (start, chunk.iter().sum::<i32>())
/// });
/// assert_eq!(sums, [(0, 3), (2, 7), (4, 5)]);
/// ```
#[cfg(not(target_arch = "wasm32"))]
pub fn par_chunks_here<T, R>(
    items: &[T],
    chunk: usize,
    body: impl Fn(usize, &[T]) -> R + Send + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    use std::sync::Mutex;
    let chunk = chunk.max(1);
    let count = items.len().div_ceil(chunk);
    let serial = || {
        items
            .chunks(chunk)
            .enumerate()
            .map(|(i, slice)| body(i * chunk, slice))
            .collect()
    };
    if count <= 1 || thread_count() <= 1 {
        return serial();
    }
    let results: Vec<Mutex<Option<R>>> = (0..count).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= count {
                break;
            }
            let start = index * chunk;
            let slice = &items[start..(start + chunk).min(items.len())];
            let result = body(start, slice);
            *results[index].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        }
    };
    let work = &work;
    let helpers = (count - 1).min(thread_count());
    scope_here(|s| {
        for _ in 0..helpers {
            s.spawn(work);
        }
        work();
    });
    results
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every chunk ran")
        })
        .collect()
}

/// wasm32 has no pool, and what is walked there need not be `Send` (wgpu's WebGPU objects are
/// not): the chunks run here, in order.
#[cfg(target_arch = "wasm32")]
pub fn par_chunks_here<T, R>(items: &[T], chunk: usize, body: impl Fn(usize, &[T]) -> R) -> Vec<R> {
    let chunk = chunk.max(1);
    items
        .chunks(chunk)
        .enumerate()
        .map(|(i, slice)| body(i * chunk, slice))
        .collect()
}

/// Runs both closures, in parallel when the pool has room.
pub fn join<A, B, RA, RB>(a: A, b: B) -> (RA, RB)
where
    A: FnOnce() -> RA + Send,
    B: FnOnce() -> RB + Send,
    RA: Send,
    RB: Send,
{
    imp::join(a, b)
}

/// Runs `body` inside the engine's rayon pool, so rayon calls *within* it — including ones made
/// by a library such as rapier — use the engine's threads and nobody else's.
///
/// Unlike the other entry points here, this enters a pool even when the engine is on one
/// thread, using a pool of exactly one worker. It has to: a library that calls rayon would
/// otherwise reach rayon's own global pool, which is sized to the machine, and
/// `ACKEE_THREADS=1` would not be single-threaded at all.
///
/// A body that spawns a job and then blocks until it is done, as rapier's step does, is safe here
/// when it is called from outside the pool: while it runs, a sleeping worker is woken every few
/// milliseconds to take a job the others missed.
pub fn install<R: Send>(body: impl FnOnce() -> R + Send) -> R {
    imp::install(body)
}

/// Maps over `items` in chunks of at most `chunk`, in parallel, and returns one result per
/// chunk **in chunk order**. `body` is given the index of the chunk's first element.
pub fn par_chunks<T, R>(
    items: &[T],
    chunk: usize,
    body: impl Fn(usize, &[T]) -> R + Send + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    imp::par_chunks(items, chunk.max(1), body)
}

/// Runs `body` over `items` in chunks of at most `chunk`, in parallel. `body` is given the
/// index of the chunk's first element, so per-element seeds stay the same at any thread count.
pub fn par_chunks_mut<T>(
    items: &mut [T],
    chunk: usize,
    body: impl Fn(usize, &mut [T]) + Send + Sync,
) where
    T: Send,
{
    imp::par_chunks_mut(items, chunk.max(1), body);
}

/// Maps over `items` in parallel, one call per item, and returns the results **in the order
/// the items were given**, not the order they finished.
///
/// This is how a walk that was serial becomes parallel without changing what it produces: the
/// caller splits its work into a `Vec` in the order a serial run would have done it, and gets
/// its results back in that order.
pub fn par_map<T, R>(items: Vec<T>, body: impl Fn(T) -> R + Send + Sync) -> Vec<R>
where
    T: Send,
    R: Send,
{
    // One piece of work is not worth entering the pool: a world with a handful of animators
    // would otherwise pay for threading it will never use.
    if items.len() <= 1 {
        return items.into_iter().map(body).collect();
    }
    imp::par_map(items, body)
}

/// A scope tasks can be spawned into; see [`scope`].
///
/// `'scope` is what spawned tasks may borrow; the second lifetime is the scope's own and is
/// always elided at the call site.
pub struct Scope<'scope, 'a> {
    inner: imp::ScopeRef<'scope, 'a>,
    marker: PhantomData<&'scope ()>,
}

impl std::fmt::Debug for Scope<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scope")
            .field("threads", &thread_count())
            .finish_non_exhaustive()
    }
}

impl<'scope> Scope<'scope, '_> {
    /// Spawns a task. It has finished by the time [`scope`] returns.
    ///
    /// With one thread the task runs here and now, which is what keeps `ACKEE_THREADS=1`
    /// equivalent to the single-threaded engine.
    pub fn spawn(&self, body: impl FnOnce() + Send + 'scope) {
        imp::spawn(&self.inner, body);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::OnceLock;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    use rayon::ThreadPool;
    use rayon::prelude::*;

    use super::{PhantomData, Scope, resolve_thread_count};
    use crate::memory::{Inherited, TASKS};

    pub type ScopeRef<'scope, 'a> = Option<&'a rayon::Scope<'scope>>;

    static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
    static SIZE: OnceLock<usize> = OnceLock::new();

    /// `None` when the engine is running on one thread, and then there is no pool to speak of.
    fn pool() -> Option<&'static ThreadPool> {
        POOL.get_or_init(|| {
            // See `install`: rayon's registry is not compatible with strict provenance, so a
            // Miri run stays on one thread and checks the work rather than the pool.
            let threads = if cfg!(miri) {
                1
            } else {
                *SIZE.get_or_init(resolve_thread_count)
            };
            if threads <= 1 {
                return None;
            }
            let built = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .thread_name(|i| format!("ackee-worker-{i}"))
                .start_handler(|i| crate::profile::name_thread(format!("ackee-worker-{i}")))
                .build();
            match built {
                Ok(pool) => Some(pool),
                Err(error) => {
                    crate::log::warn!(%error, "cannot start the worker pool; running on one thread");
                    None
                }
            }
        })
        .as_ref()
    }

    pub fn thread_count() -> usize {
        *SIZE.get_or_init(resolve_thread_count)
    }

    pub fn started() -> bool {
        POOL.get().is_some()
    }

    pub fn scope<'scope, R: Send>(body: impl FnOnce(&Scope<'scope, '_>) -> R + Send) -> R {
        match pool() {
            Some(pool) => pool.scope(|s| {
                body(&Scope {
                    inner: Some(s),
                    marker: PhantomData,
                })
            }),
            None => body(&Scope {
                inner: None,
                marker: PhantomData,
            }),
        }
    }

    pub fn scope_here<'scope, R>(body: impl FnOnce(&Scope<'scope, '_>) -> R) -> R {
        match pool() {
            Some(pool) => pool.in_place_scope(|s| {
                body(&Scope {
                    inner: Some(s),
                    marker: PhantomData,
                })
            }),
            None => body(&Scope {
                inner: None,
                marker: PhantomData,
            }),
        }
    }

    pub fn spawn<'scope>(scope: &ScopeRef<'scope, '_>, body: impl FnOnce() + Send + 'scope) {
        match scope {
            Some(scope) => {
                let tag = Inherited::here();
                scope.spawn(move |_| {
                    let _tag = tag.enter(&TASKS);
                    body();
                });
            }
            None => body(),
        }
    }

    pub fn join<A, B, RA, RB>(a: A, b: B) -> (RA, RB)
    where
        A: FnOnce() -> RA + Send,
        B: FnOnce() -> RB + Send,
        RA: Send,
        RB: Send,
    {
        match pool() {
            Some(pool) => {
                let tag = Inherited::here();
                pool.join(
                    move || {
                        let _tag = tag.enter(&TASKS);
                        a()
                    },
                    move || {
                        let _tag = tag.enter(&TASKS);
                        b()
                    },
                )
            }
            None => (a(), b()),
        }
    }

    /// A pool of exactly one worker, for `install` when the engine is single-threaded. Built
    /// only if something actually asks, so a single-threaded run that never calls a rayon
    /// library starts no threads at all.
    fn lone_pool() -> Option<&'static ThreadPool> {
        static LONE: OnceLock<Option<ThreadPool>> = OnceLock::new();
        LONE.get_or_init(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .thread_name(|_| "ackee-worker-0".to_owned())
                .start_handler(|_| crate::profile::name_thread("ackee-worker-0"))
                .build()
                .map_err(|error| {
                    crate::log::warn!(%error, "cannot start the single worker; running inline");
                })
                .ok()
        })
        .as_ref()
    }

    pub fn install<R: Send>(body: impl FnOnce() -> R + Send) -> R {
        // Under Miri the work runs inline. rayon's registry casts integers to pointers, which
        // `-Zmiri-strict-provenance` refuses, so entering a pool would abort the run before it
        // checked anything of ours. What Miri is here to check — provenance in this crate and
        // in `ackee_ecs` — does not depend on which thread the work ran on.
        let pool = if cfg!(miri) {
            None
        } else {
            pool().or_else(lone_pool)
        };
        match pool {
            Some(pool) => {
                let tag = Inherited::here();
                let body = move || {
                    let _tag = tag.enter(&TASKS);
                    body()
                };
                // On a worker already it runs here, and there is nobody to keep watch.
                match rayon::current_thread_index() {
                    Some(_) => pool.install(body),
                    None => watched(pool, body),
                }
            }
            None => body(),
        }
    }

    /// Runs `body` on the pool and waits for it, waking a worker now and then meanwhile.
    ///
    /// rayon lets workers on their way to sleep miss a job pushed by another worker, since the
    /// one that pushed it gets to it in the end. One that blocks until the job is done never
    /// does, and everything stops. A job from outside always wakes a worker, and a worker that
    /// wakes looks through the others' queues first.
    fn watched<R: Send>(pool: &ThreadPool, body: impl FnOnce() -> R + Send) -> R {
        const LOOK_AGAIN: Duration = Duration::from_millis(4);
        let (done, wait) = mpsc::channel();
        pool.in_place_scope(|scope| {
            scope.spawn(move |_| {
                let _ = done.send(body());
            });
            loop {
                match wait.recv_timeout(LOOK_AGAIN) {
                    Ok(result) => break Some(result),
                    Err(RecvTimeoutError::Timeout) => scope.spawn(|_| {}),
                    // It panicked, which the scope passes on.
                    Err(RecvTimeoutError::Disconnected) => break None,
                }
            }
        })
        .expect("the scope has passed a panic on")
    }

    pub fn par_map<T, R>(items: Vec<T>, body: impl Fn(T) -> R + Send + Sync) -> Vec<R>
    where
        T: Send,
        R: Send,
    {
        match pool() {
            Some(pool) => {
                let tag = Inherited::here();
                pool.install(|| {
                    items
                        .into_par_iter()
                        .map(|item| {
                            let _tag = tag.enter(&TASKS);
                            body(item)
                        })
                        .collect()
                })
            }
            None => items.into_iter().map(body).collect(),
        }
    }

    pub fn par_chunks<T, R>(
        items: &[T],
        chunk: usize,
        body: impl Fn(usize, &[T]) -> R + Send + Sync,
    ) -> Vec<R>
    where
        T: Sync,
        R: Send,
    {
        match pool() {
            Some(pool) => {
                let tag = Inherited::here();
                pool.install(|| {
                    items
                        .par_chunks(chunk)
                        .enumerate()
                        .map(|(i, slice)| {
                            let _tag = tag.enter(&TASKS);
                            body(i * chunk, slice)
                        })
                        .collect()
                })
            }
            None => items
                .chunks(chunk)
                .enumerate()
                .map(|(i, slice)| body(i * chunk, slice))
                .collect(),
        }
    }

    pub fn par_chunks_mut<T>(
        items: &mut [T],
        chunk: usize,
        body: impl Fn(usize, &mut [T]) + Send + Sync,
    ) where
        T: Send,
    {
        match pool() {
            Some(pool) => {
                let tag = Inherited::here();
                pool.install(|| {
                    items
                        .par_chunks_mut(chunk)
                        .enumerate()
                        .for_each(|(i, slice)| {
                            let _tag = tag.enter(&TASKS);
                            body(i * chunk, slice);
                        });
                });
            }
            None => items
                .chunks_mut(chunk)
                .enumerate()
                .for_each(|(i, slice)| body(i * chunk, slice)),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    //! wasm32 has no threads: everything runs inline, which is the single-threaded engine.

    use super::{PhantomData, Scope};

    pub type ScopeRef<'scope, 'a> = PhantomData<(&'scope (), &'a ())>;

    pub fn thread_count() -> usize {
        1
    }

    pub fn started() -> bool {
        false
    }

    pub fn scope<'scope, R: Send>(body: impl FnOnce(&Scope<'scope, '_>) -> R + Send) -> R {
        body(&Scope {
            inner: PhantomData,
            marker: PhantomData,
        })
    }

    pub fn scope_here<'scope, R>(body: impl FnOnce(&Scope<'scope, '_>) -> R) -> R {
        body(&Scope {
            inner: PhantomData,
            marker: PhantomData,
        })
    }

    pub fn spawn<'scope>(_scope: &ScopeRef<'scope, '_>, body: impl FnOnce() + Send + 'scope) {
        body();
    }

    pub fn join<A, B, RA, RB>(a: A, b: B) -> (RA, RB)
    where
        A: FnOnce() -> RA + Send,
        B: FnOnce() -> RB + Send,
        RA: Send,
        RB: Send,
    {
        (a(), b())
    }

    pub fn install<R: Send>(body: impl FnOnce() -> R + Send) -> R {
        body()
    }

    pub fn par_map<T, R>(items: Vec<T>, body: impl Fn(T) -> R + Send + Sync) -> Vec<R>
    where
        T: Send,
        R: Send,
    {
        items.into_iter().map(body).collect()
    }

    pub fn par_chunks<T, R>(
        items: &[T],
        chunk: usize,
        body: impl Fn(usize, &[T]) -> R + Send + Sync,
    ) -> Vec<R>
    where
        T: Sync,
        R: Send,
    {
        items
            .chunks(chunk)
            .enumerate()
            .map(|(i, slice)| body(i * chunk, slice))
            .collect()
    }

    pub fn par_chunks_mut<T>(
        items: &mut [T],
        chunk: usize,
        body: impl Fn(usize, &mut [T]) + Send + Sync,
    ) where
        T: Send,
    {
        items
            .chunks_mut(chunk)
            .enumerate()
            .for_each(|(i, slice)| body(i * chunk, slice));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn chunks_come_back_in_order_whatever_ran_first() {
        let items: Vec<u32> = (0..1000).collect();
        let sums = par_chunks(&items, 64, |start, chunk| {
            (start, chunk.iter().sum::<u32>())
        });
        let mut expected = Vec::new();
        for (i, chunk) in items.chunks(64).enumerate() {
            expected.push((i * 64, chunk.iter().sum::<u32>()));
        }
        assert_eq!(sums, expected);
    }

    #[test]
    fn chunks_mut_see_their_own_offset() {
        let mut items: Vec<usize> = vec![0; 300];
        par_chunks_mut(&mut items, 32, |start, chunk| {
            for (i, slot) in chunk.iter_mut().enumerate() {
                *slot = start + i;
            }
        });
        assert!(items.iter().enumerate().all(|(i, &v)| i == v));
    }

    #[test]
    fn scoped_tasks_have_all_finished_when_the_scope_returns() {
        let done = AtomicU32::new(0);
        scope(|s| {
            for _ in 0..32 {
                s.spawn(|| {
                    done.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        assert_eq!(done.load(Ordering::Relaxed), 32);
    }

    #[test]
    fn scope_here_runs_its_body_on_the_caller_and_waits_for_its_tasks() {
        let caller = std::thread::current().id();
        let done = AtomicU32::new(0);
        let body_thread = scope_here(|s| {
            for _ in 0..32 {
                s.spawn(|| {
                    done.fetch_add(1, Ordering::Relaxed);
                });
            }
            std::thread::current().id()
        });
        assert_eq!(body_thread, caller);
        assert_eq!(done.load(Ordering::Relaxed), 32);
    }

    #[test]
    fn chunks_taken_here_come_back_in_order() {
        let items: Vec<u32> = (0..10_000).collect();
        let here = par_chunks_here(&items, 97, |start, chunk| {
            (start, chunk.iter().map(|&n| u64::from(n)).sum::<u64>())
        });
        let there = par_chunks(&items, 97, |start, chunk| {
            (start, chunk.iter().map(|&n| u64::from(n)).sum::<u64>())
        });
        assert_eq!(here, there);
        assert!(par_chunks_here(&[] as &[u32], 4, |_, c| c.len()).is_empty());
    }

    #[test]
    #[cfg(all(not(target_arch = "wasm32"), not(miri)))]
    fn a_body_that_waits_for_a_job_it_spawned_is_not_left_waiting() {
        // About one in two thousand of these jobs was taken by nobody.
        let mut random = 1u32;
        for _ in 0..12_000 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let spin = |times: u32| (0..times).for_each(|_| std::hint::spin_loop());
            // So that the workers are on their way to sleep now and then.
            spin(random >> 17);
            let taken = install(|| {
                spin((random >> 7) & 0x3fff);
                let (done, wait) = std::sync::mpsc::channel();
                rayon::spawn(move || done.send(()).unwrap_or_default());
                // One worker has nobody to take it.
                rayon::current_num_threads() == 1
                    || (wait.recv_timeout(std::time::Duration::from_secs(2))).is_ok()
            });
            assert!(taken);
        }
    }

    #[test]
    #[should_panic(expected = "from the pool")]
    fn a_panic_in_an_installed_body_reaches_the_caller() {
        install(|| panic!("from the pool"));
    }

    #[test]
    fn par_map_keeps_the_order_it_was_given() {
        let items: Vec<usize> = (0..500).collect();
        let doubled = par_map(items.clone(), |n| n * 2);
        assert_eq!(doubled, items.iter().map(|n| n * 2).collect::<Vec<_>>());
    }

    #[test]
    fn join_returns_both_results() {
        assert_eq!(join(|| 2 + 2, || "four"), (4, "four"));
    }

    #[test]
    fn configuring_after_the_pool_started_is_an_error() {
        install(|| ());
        assert_eq!(configure(4), Err(AlreadyStarted));
    }
}
