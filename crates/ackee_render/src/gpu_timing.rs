//! GPU timings per render graph pass, from timestamp queries.
//!
//! When the profiler records and the device has `TIMESTAMP_QUERY_INSIDE_ENCODERS`, each graph
//! pass is bracketed by two timestamps. After the frame is submitted, the resolved queries are
//! copied into a buffer that maps once the GPU finishes; a later frame reads it and adds the
//! passes to the profiler as `GPU <pass>` scopes on the GPU track
//! ([`ackee_core::profile::record_gpu_scopes`]), starting from when the frame was submitted.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use ackee_core::profile;

use crate::graph::PassTimer;

/// Passes timed per frame at most.
const MAX_PASSES: u32 = 64;
/// Readbacks still waiting for the GPU at most; frames beyond that aren't timed.
const MAX_PENDING: usize = 8;

const WAITING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

struct Readback {
    buffer: wgpu::Buffer,
    frame: u64,
    submitted: Duration,
    names: Vec<&'static str>,
    state: Arc<AtomicU8>,
}

pub(crate) struct GpuTimer {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    /// Nanoseconds per timestamp tick.
    period: f32,
    free: Vec<wgpu::Buffer>,
    pending: Vec<Readback>,
    /// This frame's timed passes, in order.
    names: Vec<&'static str>,
}

impl GpuTimer {
    /// A timer, when the device can write timestamps inside command encoders.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(needed) {
            return None;
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("ackee pass timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: MAX_PASSES * 2,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee pass timestamps resolve"),
            size: u64::from(MAX_PASSES * 2) * 8,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Self {
            query_set,
            resolve,
            period: queue.get_timestamp_period(),
            free: Vec::new(),
            pending: Vec::new(),
            names: Vec::new(),
        })
    }

    /// Whether this frame's passes get timestamps.
    pub fn active(&self) -> bool {
        profile::is_enabled() && self.pending.len() < MAX_PENDING
    }

    /// Reads finished readbacks into the profiler. Doesn't wait for the GPU.
    pub fn collect(&mut self, device: &wgpu::Device) {
        if self.pending.is_empty() {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        let mut index = 0;
        while index < self.pending.len() {
            match self.pending[index].state.load(Ordering::Acquire) {
                WAITING => index += 1,
                state => {
                    let readback = self.pending.remove(index);
                    if state == MAPPED {
                        self.record(&readback);
                        readback.buffer.unmap();
                    }
                    self.free.push(readback.buffer);
                }
            }
        }
    }

    fn record(&self, readback: &Readback) {
        let Ok(data) = readback.buffer.slice(..).get_mapped_range() else {
            return;
        };
        let ticks: Vec<u64> = data
            .as_chunks::<8>()
            .0
            .iter()
            .take(readback.names.len() * 2)
            .map(|bytes| u64::from_le_bytes(*bytes))
            .collect();
        let Some(&first) = ticks.first() else {
            return;
        };
        let nanos =
            |ticks: u64| Duration::from_nanos((ticks as f64 * f64::from(self.period)) as u64);
        let scopes = readback.names.iter().enumerate().map(|(i, name)| {
            let (begin, end) = (ticks[i * 2], ticks[i * 2 + 1]);
            (
                Cow::Owned(format!("GPU {name}")),
                readback.submitted + nanos(begin.saturating_sub(first)),
                nanos(end.saturating_sub(begin)),
            )
        });
        profile::record_gpu_scopes(readback.frame, scopes.collect::<Vec<_>>());
    }

    /// Copies this frame's timestamps out, after the graph ran and before the encoder finishes.
    pub fn resolve(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<PendingFrame> {
        if self.names.is_empty() {
            return None;
        }
        let queries = self.names.len() as u32 * 2;
        encoder.resolve_query_set(&self.query_set, 0..queries, &self.resolve, 0);
        let buffer = self.free.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee pass timestamps readback"),
                size: u64::from(MAX_PASSES * 2) * 8,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &buffer, 0, u64::from(queries) * 8);
        Some(PendingFrame {
            buffer,
            names: std::mem::take(&mut self.names),
        })
    }

    /// After submitting: maps the readback so a later frame can read it. `profiler_frame` is
    /// the profiler's frame the timings are filed under: the one current when the frame was
    /// read out of the world, which the draw is handed rather than asks for, since it may be
    /// drawn after the profiler has moved on.
    pub fn submitted(&mut self, frame: PendingFrame, profiler_frame: Option<u64>) {
        let state = Arc::new(AtomicU8::new(WAITING));
        let callback_state = state.clone();
        frame
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let value = if result.is_ok() { MAPPED } else { FAILED };
                callback_state.store(value, Ordering::Release);
            });
        self.pending.push(Readback {
            buffer: frame.buffer,
            frame: profiler_frame.unwrap_or(0),
            submitted: profile::now(),
            names: frame.names,
            state,
        });
    }
}

/// A frame's timestamps on their way to the CPU.
pub(crate) struct PendingFrame {
    buffer: wgpu::Buffer,
    names: Vec<&'static str>,
}

/// Each pass's pair of queries is at its slot, laid out before the frame records, so passes
/// recorded on different threads (the graph's recording groups) never share one. Passes past
/// [`MAX_PASSES`] are not timed.
impl PassTimer for GpuTimer {
    fn plan(&mut self, passes: &[&'static str]) {
        self.names.clear();
        self.names
            .extend(passes.iter().take(MAX_PASSES as usize).copied());
    }

    fn begin(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        if slot < self.names.len() {
            encoder.write_timestamp(&self.query_set, slot as u32 * 2);
        }
    }

    fn end(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        if slot < self.names.len() {
            encoder.write_timestamp(&self.query_set, slot as u32 * 2 + 1);
        }
    }
}
