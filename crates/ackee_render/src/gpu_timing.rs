//! GPU timings per render graph pass, from timestamp queries.
//!
//! When the profiler records and the device has `TIMESTAMP_QUERY_INSIDE_ENCODERS`, each graph
//! pass is bracketed by two timestamps. After the frame is submitted, the resolved queries are
//! copied into a buffer that maps once the GPU finishes; a later frame reads it and adds the
//! passes to the profiler as `GPU <pass>` scopes on the GPU track
//! ([`ackee_core::profile::record_gpu_scopes`]), starting from when the frame was submitted.
//!
//! Apple's GPUs take a timestamp only where a render or compute pass begins and ends
//! (`TIMESTAMP_QUERY` alone). There the passes themselves carry the queries: whatever begins a
//! pass asks [`stamp`] for a pair, which belongs to the graph pass the thread is recording. Such
//! a GPU works on several passes at once: a pass's vertices are done early, and its pixels then
//! wait for the pass before. So each moment is counted once, for the pass that finished next
//! ([`own_times`]), and the passes add up to the time the GPU was at work on the frame. That sum,
//! [`GpuTimer::take_frames`], is what dynamic resolution goes by on such a device.

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ackee_core::profile;

use crate::graph::PassTimer;

/// Passes timed per frame at most.
const MAX_PASSES: u32 = 64;
/// Readbacks still waiting for the GPU at most; frames beyond that aren't timed.
const MAX_PENDING: usize = 8;
/// Render and compute passes timed per frame at most, where they carry the queries.
const MAX_STAMPS: u32 = 512;

const WAITING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

struct Readback {
    buffer: wgpu::Buffer,
    frame: u64,
    submitted: Duration,
    names: Vec<&'static str>,
    /// Which pass in `names` each pair belongs to; `None` where pair `i` is pass `i`'s.
    owners: Option<Vec<u32>>,
    /// The render scale the frame was drawn at, where its time was asked for.
    scale: Option<f32>,
    profiled: bool,
    state: Arc<AtomicU8>,
}

/// The pairs a frame's render and compute passes have taken, from any thread that records.
#[derive(Clone)]
struct Stamps {
    query_set: wgpu::QuerySet,
    next: Arc<AtomicU32>,
    /// The graph pass each pair belongs to, by pair.
    owners: Arc<Mutex<Vec<u32>>>,
}

thread_local! {
    /// The stamps and the graph pass this thread is recording, while it records one.
    static RECORDING: RefCell<Option<(Stamps, u32)>> = const { RefCell::new(None) };
}

/// A pair of timestamps for the render or compute pass about to begin, or nothing where passes
/// are not what is timed.
pub(crate) fn stamp() -> Stamp {
    Stamp(pair())
}

/// The queries of the pair [`stamp`] gives out: also what the upscalers' passes ask, which
/// record inside a graph pass and know nothing of the renderer.
fn pair() -> Option<(wgpu::QuerySet, u32)> {
    RECORDING.with_borrow(|recording| {
        let (stamps, slot) = recording.as_ref()?;
        let pair = stamps.next.fetch_add(1, Ordering::Relaxed);
        if pair >= MAX_STAMPS {
            return None;
        }
        let mut owners = stamps.owners.lock().ok()?;
        if owners.len() <= pair as usize {
            owners.resize(pair as usize + 1, *slot);
        }
        owners[pair as usize] = *slot;
        Some((stamps.query_set.clone(), pair * 2))
    })
}

/// What [`stamp`] gives a pass.
pub(crate) struct Stamp(Option<(wgpu::QuerySet, u32)>);

impl Stamp {
    pub fn render(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let (query_set, first) = self.0.as_ref()?;
        Some(wgpu::RenderPassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(*first),
            end_of_pass_write_index: Some(first + 1),
        })
    }

    pub fn compute(&self) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let (query_set, first) = self.0.as_ref()?;
        Some(wgpu::ComputePassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(*first),
            end_of_pass_write_index: Some(first + 1),
        })
    }
}

/// When each of `spans` had the GPU to itself, as (start, ticks): from its beginning, or the end
/// of whatever finished before it, to its own end.
fn own_times(spans: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| (spans[i].1, spans[i].0));
    let mut own = vec![(0, 0); spans.len()];
    let mut finished = 0;
    for i in order {
        let (begin, end) = spans[i];
        let start = begin.max(finished).min(end);
        own[i] = (start, end - start);
        finished = end;
    }
    own
}

pub(crate) struct GpuTimer {
    /// Where the passes carry the queries.
    stamps: Option<Stamps>,
    /// The render scale of the frame being recorded, where dynamic resolution wants its time.
    scale: Option<f32>,
    /// Frames' times since [`GpuTimer::take_frames`], as (scale, milliseconds).
    frames: Vec<(f32, f32)>,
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
    /// A timer, when the device can write timestamps at all.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let features = device.features();
        if !features.contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let by_pass = !features.contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let count = if by_pass { MAX_STAMPS } else { MAX_PASSES } * 2;
        if by_pass {
            ackee_upscale::time_passes_with(pair);
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("ackee pass timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee pass timestamps resolve"),
            size: u64::from(count) * 8,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Self {
            stamps: by_pass.then(|| Stamps {
                query_set: query_set.clone(),
                next: Arc::default(),
                owners: Arc::default(),
            }),
            scale: None,
            frames: Vec::new(),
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
        (profile::is_enabled() || self.scale.is_some()) && self.pending.len() < MAX_PENDING
    }

    /// Whether the passes carry the queries, and so whether [`GpuTimer::take_frames`] answers.
    pub fn times_by_pass(&self) -> bool {
        self.stamps.is_some()
    }

    /// Has the next frame timed whether or not the profiler records, as drawn at `scale`.
    pub fn time_frame(&mut self, scale: Option<f32>) {
        self.scale = scale.filter(|_| self.stamps.is_some());
    }

    /// The frames the GPU has finished since the last call, oldest first, as (scale, milliseconds
    /// the GPU was at work on it).
    pub fn take_frames(&mut self) -> Vec<(f32, f32)> {
        std::mem::take(&mut self.frames)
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

    fn record(&mut self, readback: &Readback) {
        let Ok(data) = readback.buffer.slice(..).get_mapped_range() else {
            return;
        };
        let pairs = (readback.owners.as_ref()).map_or(readback.names.len(), Vec::len);
        let ticks: Vec<(u64, u64)> = (data.as_chunks::<8>().0.as_chunks::<2>().0.iter())
            .take(pairs)
            .map(|[begin, end]| (u64::from_le_bytes(*begin), u64::from_le_bytes(*end)))
            .collect();
        let nanos =
            |ticks: u64| Duration::from_nanos((ticks as f64 * f64::from(self.period)) as u64);
        // Each pass's start and how long it ran.
        let times: Vec<Option<(u64, u64)>> = match &readback.owners {
            None => (ticks.iter())
                .map(|&(begin, end)| Some((begin, end.saturating_sub(begin))))
                .collect(),
            Some(owners) => {
                // A pass the GPU could not time reads as zero or as all ones.
                let (spans, owners): (Vec<(u64, u64)>, Vec<u32>) = (ticks.iter().copied())
                    .zip(owners.iter().copied())
                    .filter(|((begin, end), _)| *begin > 0 && end >= begin && *end < u64::MAX)
                    .unzip();
                let mut passes: Vec<Option<(u64, u64)>> = vec![None; readback.names.len()];
                let mut busy = 0;
                for ((start, ran), owner) in own_times(&spans).into_iter().zip(owners) {
                    busy += ran;
                    let pass = passes[owner as usize].get_or_insert((start, 0));
                    *pass = (pass.0.min(start), pass.1 + ran);
                }
                if let Some(scale) = readback.scale.filter(|_| busy > 0) {
                    self.frames
                        .push((scale, nanos(busy).as_secs_f32() * 1000.0));
                }
                passes
            }
        };
        if !readback.profiled {
            return;
        }
        let Some(first) = times.iter().flatten().map(|time| time.0).min() else {
            return;
        };
        let scopes = (readback.names.iter().zip(times)).filter_map(|(name, time)| {
            let (begin, ran) = time?;
            Some((
                Cow::Owned(format!("GPU {name}")),
                readback.submitted + nanos(begin.saturating_sub(first)),
                nanos(ran),
            ))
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
        let owners = (self.stamps.as_ref())
            .map(|stamps| std::mem::take(&mut *stamps.owners.lock().expect("no panic holds it")));
        let queries = owners.as_ref().map_or(self.names.len(), Vec::len) as u32 * 2;
        if queries == 0 {
            self.names.clear();
            return None;
        }
        encoder.resolve_query_set(&self.query_set, 0..queries, &self.resolve, 0);
        let buffer = self.free.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee pass timestamps readback"),
                size: self.resolve.size(),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &buffer, 0, u64::from(queries) * 8);
        Some(PendingFrame {
            buffer,
            names: std::mem::take(&mut self.names),
            owners,
            scale: self.scale,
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
            owners: frame.owners,
            scale: frame.scale,
            profiled: profile::is_enabled(),
            state,
        });
    }
}

/// A frame's timestamps on their way to the CPU.
pub(crate) struct PendingFrame {
    buffer: wgpu::Buffer,
    names: Vec<&'static str>,
    owners: Option<Vec<u32>>,
    scale: Option<f32>,
}

/// Each pass's pair of queries is at its slot, laid out before the frame records, so passes
/// recorded on different threads (the graph's recording groups) never share one. Passes past
/// [`MAX_PASSES`] are not timed.
impl PassTimer for GpuTimer {
    fn plan(&mut self, passes: &[&'static str]) {
        self.names.clear();
        if let Some(stamps) = &self.stamps {
            stamps.next.store(0, Ordering::Relaxed);
            stamps.owners.lock().expect("no panic holds it").clear();
        }
        self.names
            .extend(passes.iter().take(MAX_PASSES as usize).copied());
    }

    fn begin(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        if slot >= self.names.len() {
            return;
        }
        match &self.stamps {
            Some(stamps) => RECORDING.set(Some((stamps.clone(), slot as u32))),
            None => encoder.write_timestamp(&self.query_set, slot as u32 * 2),
        }
    }

    fn end(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        if self.stamps.is_some() {
            RECORDING.set(None);
        } else if slot < self.names.len() {
            encoder.write_timestamp(&self.query_set, slot as u32 * 2 + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::own_times;

    #[test]
    fn each_moment_is_the_next_to_finish_s() {
        assert_eq!(own_times(&[]), []);
        // Apart, and out of order.
        assert_eq!(own_times(&[(5, 9), (1, 3)]), [(5, 4), (1, 2)]);
        // One that began early and waited, one inside another, one that ends with another.
        assert_eq!(
            own_times(&[(1, 10), (2, 14), (4, 6), (12, 14)]),
            [(6, 4), (10, 4), (4, 2), (14, 0)]
        );
    }
}
