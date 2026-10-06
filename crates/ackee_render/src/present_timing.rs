//! When a presented image was finished on the GPU: a timestamp written at the end of the last
//! commands that draw into it (Phase 23, frame generation's pacing).
//!
//! A present is shown once the presentation engine has it *and* the GPU has finished drawing
//! it, so where the GPU is behind the CPU, when `present` was called says little about when the
//! image reached the display. A generated frame in particular is presented as soon as the
//! frame-generation pass is submitted, and the pass then runs for a millisecond or more after
//! whatever the GPU still had to do. A render thread's generating window therefore writes a GPU
//! timestamp after the commands that finish each image it presents (the frame-generation pass
//! for a generated frame, the copy for a real one), and reads them back a frame or two later
//! without waiting ([`ReadyClock::poll`]).
//!
//! The GPU's clock has an epoch of its own. [`ReadyClock::to_cpu`] puts a GPU time on the
//! profiler's clock ([`ackee_core::profile::now`]) with an offset learnt from the timestamps
//! themselves: the GPU cannot finish commands before they were submitted, so each timestamp
//! bounds the offset from below, and a small copy submitted to a GPU with nothing else to do
//! bounds it within its own few microseconds. The bound is the largest seen, let down slowly
//! so the two clocks may drift apart.
//!
//! On the web there is no render thread, and nothing here is used.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WAITING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// Timestamps waiting for the GPU at most; an image past that is not timed.
const MAX_PENDING: usize = 32;
/// Query slots, a ring: more than can be pending.
const SLOTS: u32 = 64;
/// `resolve_query_set`'s destination offset alignment.
const RESOLVE_STRIDE: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
/// How many arrived times are kept to be looked up by key.
const RECENT: usize = 64;
/// How fast the offset's bound is let down, in seconds a second: more than two clocks on one
/// machine drift apart, so a bound that stops being met again is let go of.
const DRIFT: f64 = 20.0e-6;

/// A timestamp written into an encoder, to be handed back once that encoder is submitted.
#[must_use = "hand it to `ReadyClock::submitted` once the encoder is submitted"]
pub(crate) struct Stamp {
    key: u64,
    logged: bool,
    buffer: wgpu::Buffer,
}

struct Pending {
    key: u64,
    logged: bool,
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// When the encoder was submitted, on the profiler's clock.
    submitted: Duration,
}

#[derive(Default)]
struct State {
    next_slot: u32,
    free: Vec<wgpu::Buffer>,
    pending: VecDeque<Pending>,
    /// Stamps written and not yet submitted.
    unsubmitted: usize,
    /// Times read back and not yet taken ([`ReadyClock::take_arrived`]).
    arrived: Vec<(u64, Duration)>,
    /// The last few times read back, to look up by key.
    recent: VecDeque<(u64, Duration)>,
    /// The profiler's clock less the GPU's, in seconds, and when (on the profiler's clock) it
    /// was last raised.
    offset: Option<(f64, Duration)>,
}

/// GPU timestamps of when presented images were finished, shared by the render thread and the
/// thread presenting frame generation's real frames.
pub(crate) struct ReadyClock {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f64,
    /// The next key [`ReadyClock::next_key`] hands out.
    keys: AtomicU64,
    state: Mutex<State>,
}

impl ReadyClock {
    /// A clock, where the device writes timestamps inside command encoders.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Arc<Self>> {
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(needed) {
            return None;
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("ackee present timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: SLOTS,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee present timestamps resolve"),
            size: u64::from(SLOTS) * RESOLVE_STRIDE,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Arc::new(Self {
            query_set,
            resolve,
            period: f64::from(queue.get_timestamp_period()),
            keys: AtomicU64::new(0),
            state: Mutex::new(State::default()),
        }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A key no stamp has had.
    pub(crate) fn next_key(&self) -> u64 {
        self.keys.fetch_add(1, Ordering::Relaxed)
    }

    /// Writes a timestamp at this point of `encoder` and copies it out, under `key`; `None`
    /// where too many are still waiting for the GPU. `logged`: whether it times a present, and
    /// goes to the render thread's log when it comes back ([`ReadyClock::take_arrived`]); every
    /// stamp can be looked up ([`ReadyClock::ready`]).
    pub(crate) fn stamp(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        key: u64,
        logged: bool,
    ) -> Option<Stamp> {
        let (slot, buffer) = {
            let mut state = self.state();
            if state.pending.len() + state.unsubmitted >= MAX_PENDING {
                return None;
            }
            state.unsubmitted += 1;
            let slot = state.next_slot;
            state.next_slot = (slot + 1) % SLOTS;
            (slot, state.free.pop())
        };
        let buffer = buffer.unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee present timestamp readback"),
                size: 8,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let offset = u64::from(slot) * RESOLVE_STRIDE;
        encoder.write_timestamp(&self.query_set, slot);
        encoder.resolve_query_set(&self.query_set, slot..slot + 1, &self.resolve, offset);
        encoder.copy_buffer_to_buffer(&self.resolve, offset, &buffer, 0, 8);
        Some(Stamp {
            key,
            logged,
            buffer,
        })
    }

    /// After the encoder holding `stamp` is submitted: maps its readback, and gives back its
    /// key. `submitted` is when the submit began, on the profiler's clock, or any time before:
    /// never after (the GPU's clock is placed on the CPU's by it).
    pub(crate) fn submitted(&self, stamp: Stamp, submitted: Duration) -> u64 {
        let key = stamp.key;
        let state = Arc::new(AtomicU8::new(WAITING));
        let callback_state = Arc::clone(&state);
        stamp
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let value = if result.is_ok() { MAPPED } else { FAILED };
                callback_state.store(value, Ordering::Release);
            });
        let mut guard = self.state();
        guard.unsubmitted = guard.unsubmitted.saturating_sub(1);
        guard.pending.push_back(Pending {
            key: stamp.key,
            logged: stamp.logged,
            buffer: stamp.buffer,
            state,
            submitted,
        });
        key
    }

    /// Reads back what the GPU has written, without waiting; `device` is polled once.
    pub(crate) fn poll(&self, device: &wgpu::Device) {
        if self.state().pending.is_empty() {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        let mut state = self.state();
        let mut index = 0;
        while index < state.pending.len() {
            let now = state.pending[index].state.load(Ordering::Acquire);
            if now == WAITING {
                index += 1;
                continue;
            }
            let pending = state.pending.remove(index).expect("just looked");
            if now == MAPPED {
                let ticks = pending
                    .buffer
                    .slice(..)
                    .get_mapped_range()
                    .ok()
                    .map(|data| u64::from_le_bytes(data.as_chunks::<8>().0[0]));
                pending.buffer.unmap();
                if let Some(ticks) = ticks {
                    let ready = Duration::from_nanos((ticks as f64 * self.period) as u64);
                    if pending.logged {
                        state.arrived.push((pending.key, ready));
                    }
                    if state.recent.len() == RECENT {
                        state.recent.pop_front();
                    }
                    state.recent.push_back((pending.key, ready));
                    // The GPU finished no earlier than the submit began.
                    let bound = pending.submitted.as_secs_f64() - ready.as_secs_f64();
                    state.offset = Some(match state.offset {
                        Some((offset, raised)) => {
                            let aged = pending.submitted.saturating_sub(raised).as_secs_f64();
                            let let_down = offset - aged * DRIFT;
                            match bound > let_down {
                                true => (bound, pending.submitted),
                                false => (offset, raised),
                            }
                        }
                        None => (bound, pending.submitted),
                    });
                }
            }
            state.free.push(pending.buffer);
        }
    }

    /// The times read back since the last call, as (key, time on the GPU's clock), in the
    /// order they arrived.
    pub(crate) fn take_arrived(&self) -> Vec<(u64, Duration)> {
        std::mem::take(&mut self.state().arrived)
    }

    /// When the image stamped under `key` was finished on the GPU, if it was read back lately.
    pub(crate) fn ready(&self, key: u64) -> Option<Duration> {
        self.state()
            .recent
            .iter()
            .rev()
            .find(|(recent, _)| *recent == key)
            .map(|(_, ready)| *ready)
    }

    /// A time on the GPU's clock on the profiler's, once a timestamp has come back.
    pub(crate) fn to_cpu(&self, gpu: Duration) -> Option<Duration> {
        let (offset, raised) = self.state().offset?;
        let aged = ackee_core::profile::now()
            .saturating_sub(raised)
            .as_secs_f64();
        let seconds = gpu.as_secs_f64() + offset - aged * DRIFT;
        (seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
    }
}

/// Query slots for [`ChunkTimer`], a ring.
const CHUNK_SLOTS: u32 = 1024;
/// Marks one frame writes at most: a command buffer's end or a batch's start each.
const MAX_MARKS: u32 = 128;
/// Frames whose marks are still waiting for the GPU at most.
const MAX_CHUNK_FRAMES: usize = 4;

/// What a mark stands for: the start of a batch of command buffers on the GPU (`waited`: the
/// batch was held back for something, so the GPU may have idled before it), or the end of a
/// frame's command buffer (by its place in the frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Batch { waited: bool },
    After(usize),
}

/// One frame's marks, as they are written.
pub(crate) struct ChunkFrame {
    base: u32,
    marks: Vec<Mark>,
}

struct ChunkReadback {
    buffer: wgpu::Buffer,
    marks: Vec<Mark>,
    state: Arc<AtomicU8>,
}

/// A frame's marks on their way to be read back ([`ChunkTimer::finish`]).
pub(crate) struct ChunkReadbackToken {
    buffer: wgpu::Buffer,
    marks: Vec<Mark>,
}

/// How long the GPU takes over each of a frame's command buffers: a timestamp at the start of
/// each batch submitted and after each command buffer, each in a command buffer of its own
/// between the frame's, all resolved at once when the frame is done and read back a frame or
/// two later without waiting.
pub(crate) struct ChunkTimer {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f64,
    next: u32,
    free: Vec<wgpu::Buffer>,
    pending: VecDeque<ChunkReadback>,
}

impl ChunkTimer {
    /// A timer, where the device writes timestamps inside command encoders.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(needed) {
            return None;
        }
        Some(Self {
            query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("ackee command buffer timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: CHUNK_SLOTS,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee command buffer timestamps resolve"),
                size: u64::from(MAX_MARKS) * 8,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            period: f64::from(queue.get_timestamp_period()),
            next: 0,
            free: Vec::new(),
            pending: VecDeque::new(),
        })
    }

    /// A frame to mark, unless too many are still waiting for the GPU.
    pub(crate) fn begin(&mut self) -> Option<ChunkFrame> {
        if self.pending.len() >= MAX_CHUNK_FRAMES {
            return None;
        }
        if self.next + MAX_MARKS > CHUNK_SLOTS {
            self.next = 0;
        }
        let base = self.next;
        self.next += MAX_MARKS;
        Some(ChunkFrame {
            base,
            marks: Vec::new(),
        })
    }

    /// A command buffer that writes the frame's next mark, if it has room for one.
    pub(crate) fn mark(
        &self,
        device: &wgpu::Device,
        frame: &mut ChunkFrame,
        mark: Mark,
    ) -> Option<wgpu::CommandBuffer> {
        let index = u32::try_from(frame.marks.len()).ok()?;
        if index >= MAX_MARKS {
            return None;
        }
        frame.marks.push(mark);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee command buffer timestamp"),
        });
        encoder.write_timestamp(&self.query_set, frame.base + index);
        Some(encoder.finish())
    }

    /// The command buffer that reads the frame's marks out, to be submitted after all of them;
    /// then [`ChunkTimer::submitted`] with what comes back.
    pub(crate) fn finish(
        &mut self,
        device: &wgpu::Device,
        frame: ChunkFrame,
    ) -> Option<(wgpu::CommandBuffer, ChunkReadbackToken)> {
        let count = u32::try_from(frame.marks.len())
            .ok()
            .filter(|count| *count > 0)?;
        let buffer = self.free.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee command buffer timestamps readback"),
                size: u64::from(MAX_MARKS) * 8,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee command buffer timestamps"),
        });
        encoder.resolve_query_set(
            &self.query_set,
            frame.base..frame.base + count,
            &self.resolve,
            0,
        );
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &buffer, 0, u64::from(count) * 8);
        Some((
            encoder.finish(),
            ChunkReadbackToken {
                buffer,
                marks: frame.marks,
            },
        ))
    }

    /// After the command buffer [`ChunkTimer::finish`] made is submitted.
    pub(crate) fn submitted(&mut self, token: ChunkReadbackToken) {
        let state = Arc::new(AtomicU8::new(WAITING));
        let callback_state = Arc::clone(&state);
        token
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let value = if result.is_ok() { MAPPED } else { FAILED };
                callback_state.store(value, Ordering::Release);
            });
        self.pending.push_back(ChunkReadback {
            buffer: token.buffer,
            marks: token.marks,
            state,
        });
    }

    /// The frames the GPU has finished since the last call, oldest first: each mark, and when
    /// the GPU wrote it after the frame's first. The caller polls the device.
    pub(crate) fn collect(&mut self) -> Vec<Vec<(Mark, Duration)>> {
        let mut frames = Vec::new();
        while let Some(front) = self.pending.front() {
            let state = front.state.load(Ordering::Acquire);
            if state == WAITING {
                break;
            }
            let readback = self.pending.pop_front().expect("just looked");
            if state == MAPPED {
                let ticks: Option<Vec<u64>> = readback
                    .buffer
                    .slice(..)
                    .get_mapped_range()
                    .ok()
                    .map(|data| {
                        data.as_chunks::<8>()
                            .0
                            .iter()
                            .take(readback.marks.len())
                            .map(|bytes| u64::from_le_bytes(*bytes))
                            .collect()
                    });
                readback.buffer.unmap();
                if let Some(ticks) = ticks
                    && let Some(&first) = ticks.first()
                {
                    let times = readback
                        .marks
                        .iter()
                        .zip(&ticks)
                        .map(|(mark, &ticks)| {
                            let nanos = ticks.saturating_sub(first) as f64 * self.period;
                            (*mark, Duration::from_nanos(nanos as u64))
                        })
                        .collect();
                    frames.push(times);
                }
            }
            self.free.push(readback.buffer);
        }
        frames
    }
}
