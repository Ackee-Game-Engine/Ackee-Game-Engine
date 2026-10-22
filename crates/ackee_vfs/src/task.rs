//! Work that finishes later: [`Pending`] results, and a small worker pool for blocking reads
//! and decoding.
//!
//! A `Pending` can be polled each frame with [`Pending::try_take`], awaited as a `Future`, or
//! (on native targets) waited for with [`Pending::wait`]. On wasm32 there are no threads:
//! [`spawn_blocking`] runs the work immediately, and sources that are truly asynchronous (HTTP
//! in Phase 11) complete their `Pending` from the browser's event loop.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Waker};

struct Slot<T> {
    value: Option<T>,
    taken: bool,
    waker: Option<Waker>,
}

struct Shared<T> {
    slot: Mutex<Slot<T>>,
    ready: Condvar,
}

/// A value that becomes available later.
pub struct Pending<T> {
    shared: Arc<Shared<T>>,
}

/// Completes a [`Pending`].
pub struct Completer<T> {
    shared: Arc<Shared<T>>,
}

impl<T> std::fmt::Debug for Pending<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("ready", &self.is_ready())
            .finish()
    }
}

impl<T> std::fmt::Debug for Completer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Completer").finish_non_exhaustive()
    }
}

/// A pending value and the handle that completes it.
pub fn pending<T>() -> (Pending<T>, Completer<T>) {
    let shared = Arc::new(Shared {
        slot: Mutex::new(Slot {
            value: None,
            taken: false,
            waker: None,
        }),
        ready: Condvar::new(),
    });
    (
        Pending {
            shared: Arc::clone(&shared),
        },
        Completer { shared },
    )
}

impl<T> Pending<T> {
    /// A pending value that is already available.
    pub fn ready(value: T) -> Self {
        let (pending, completer) = pending();
        completer.complete(value);
        pending
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Slot<T>> {
        self.shared.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the value arrived (and hasn't been taken).
    pub fn is_ready(&self) -> bool {
        self.lock().value.is_some()
    }

    /// Takes the value if it arrived. Doesn't block.
    pub fn try_take(&mut self) -> Option<T> {
        let mut slot = self.lock();
        let value = slot.value.take();
        slot.taken |= value.is_some();
        value
    }

    /// Blocks until the value arrives (for tools and tests; frames should poll).
    ///
    /// # Panics
    /// If the value was already taken, or its completer was dropped without completing.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(self) -> T {
        let mut slot = self.lock();
        loop {
            if let Some(value) = slot.value.take() {
                slot.taken = true;
                return value;
            }
            assert!(!slot.taken, "the pending value was already taken");
            assert!(
                Arc::strong_count(&self.shared) > 1,
                "the pending value will never arrive"
            );
            slot = self
                .shared
                .ready
                .wait_timeout(slot, std::time::Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl<T> Future for Pending<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut slot = self.lock();
        match slot.value.take() {
            Some(value) => {
                slot.taken = true;
                Poll::Ready(value)
            }
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl<T> Completer<T> {
    pub fn complete(self, value: T) {
        let waker = {
            let mut slot = self.shared.slot.lock().unwrap_or_else(|e| e.into_inner());
            slot.value = Some(value);
            slot.waker.take()
        };
        self.shared.ready.notify_all();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Microseconds every job on the I/O workers sleeps before it starts: see [`set_worker_delay`].
#[cfg(not(target_arch = "wasm32"))]
static WORKER_DELAY_MICROS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Makes every job the I/O workers start from now on sleep `delay` first: a slow disk, for tests
/// that show a run does not depend on how fast the disk was (Phase 43c). Zero (the default) is
/// no delay. Process-wide; no effect on wasm32, which has no workers.
pub fn set_worker_delay(delay: std::time::Duration) {
    #[cfg(not(target_arch = "wasm32"))]
    WORKER_DELAY_MICROS.store(
        u64::try_from(delay.as_micros()).unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(target_arch = "wasm32")]
    let _ = delay;
}

/// Runs blocking work (a disk read, decoding an image) off the calling thread.
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Pending<T> {
    let (pending, completer) = pending();
    pool::submit(Box::new(move || {
        let delay = WORKER_DELAY_MICROS.load(std::sync::atomic::Ordering::Relaxed);
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_micros(delay));
        }
        completer.complete(work())
    }));
    pending
}

/// Runs the work immediately: wasm32 has no threads.
#[cfg(target_arch = "wasm32")]
pub fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Pending<T> {
    Pending::ready(work())
}

#[cfg(not(target_arch = "wasm32"))]
mod pool {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex, OnceLock};

    type Job = Box<dyn FnOnce() + Send>;

    /// A few threads shared by every caller; jobs are short (one file or one decode).
    pub(super) fn submit(job: Job) {
        static QUEUE: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let (sender, receiver) = channel::<Job>();
            let receiver = Arc::new(Mutex::new(receiver));
            let threads = std::thread::available_parallelism()
                .map_or(2, |n| n.get())
                .clamp(2, 4);
            for index in 0..threads {
                let receiver = Arc::clone(&receiver);
                std::thread::Builder::new()
                    .name(format!("ackee-io-{index}"))
                    .spawn(move || {
                        loop {
                            let job = receiver.lock().unwrap_or_else(|e| e.into_inner()).recv();
                            match job {
                                // A panicking job must not take the worker down.
                                Ok(job) => {
                                    let _ =
                                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                                }
                                Err(_) => return,
                            }
                        }
                    })
                    .expect("spawning an I/O worker");
            }
            Mutex::new(sender)
        });
        queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(job)
            .expect("the I/O workers are running");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_arrive_by_polling_waiting_or_awaiting() {
        let mut ready = Pending::ready(3);
        assert!(ready.is_ready());
        assert_eq!(ready.try_take(), Some(3));
        assert_eq!(ready.try_take(), None);

        let (mut polled, completer) = pending::<&str>();
        assert_eq!(polled.try_take(), None);
        completer.complete("done");
        assert_eq!(polled.try_take(), Some("done"));

        let work = spawn_blocking(|| (1..=10).sum::<i32>());
        assert_eq!(work.wait(), 55);

        // As a future, woken by the worker.
        let many: Vec<Pending<usize>> = (0..16).map(|i| spawn_blocking(move || i * 2)).collect();
        let total: usize = many.into_iter().map(block_on).sum();
        assert_eq!(total, (0..16).map(|i| i * 2).sum());
    }

    #[test]
    #[should_panic(expected = "never arrive")]
    fn waiting_for_a_dropped_completer_panics() {
        let (pending, completer) = pending::<u8>();
        drop(completer);
        pending.wait();
    }

    /// A minimal executor for the test: parks the thread until woken.
    fn block_on<F: Future>(future: F) -> F::Output {
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return value;
            }
            std::thread::park_timeout(std::time::Duration::from_millis(50));
        }
    }
}
