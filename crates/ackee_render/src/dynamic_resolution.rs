//! Dynamic resolution (Phase 22, milestone 22h): the render scale moved between two bounds to
//! hold a GPU frame budget, while the output size stays where it is.
//!
//! # What runs it
//!
//! Only a renderer that presents -- the windowed player's, or a recording one standing in for
//! it ([`crate::Renderer::recording`]) -- and that has not been told to hold its scale
//! ([`crate::Renderer::hold_dynamic_resolution`], which the windowed runner does for a run on
//! a fixed time step: a replay). Headless runs, screenshots, captures, parity, `ackee render`
//! and the editor store the setting, read it back by name, and draw at the fixed scale they
//! draw at without it, so no timer ever chooses what a reproducible image holds.
//!
//! # How the frame is timed
//!
//! Where the device has `TIMESTAMP_QUERY` and `TIMESTAMP_QUERY_INSIDE_ENCODERS`, a
//! `FrameTimer` writes one timestamp when the frame's encoder is made and one after its graph
//! (before the generated frame, when frame generation draws one, so the budget is the real
//! frame's). It runs whether or not the profiler records and costs two queries a frame. The
//! pair is resolved into a small readback buffer that maps when the GPU is done; the next
//! frames read it without waiting, so a measurement arrives a frame or two late, tagged with
//! the scale it was drawn at, and the controller ignores the ones drawn before its last change.
//! An upscaler that submits early (DLSS) leaves the pair spanning two submissions on one queue,
//! which is still the frame's GPU time.
//!
//! With `TIMESTAMP_QUERY` alone, as on Apple's GPUs, the frame's render and compute passes carry
//! the timestamps (`gpu_timing.rs`) and its time is how long any of them was running.
//!
//! Without timestamps the renderer falls back to the CPU's frame interval: the time from one
//! frame's draw to the next. That is the GPU's time only when the GPU is what the frame waits
//! for, and with vsync the interval never drops below the display's refresh, so a budget at or
//! below the refresh period cannot see headroom and the scale only goes down. Set the budget a
//! little above the refresh period on such a device, or run without vsync.
//!
//! # The controller
//!
//! [`ResolutionController`] smooths the measurements and acts only when the smoothed time
//! leaves the band `[0.85, 1.0] × budget`. A step aims at 0.9 of the budget, taking the GPU's
//! cost as proportional to the pixels drawn (the square of the scale), is capped at 0.2 of scale
//! per change and quantised to 0.05, so render sizes change a handful of times rather than every
//! frame. After a change it waits for four measurements drawn at the new scale before acting
//! again. It goes up only where the prediction stays under 0.95 of the budget, and a scale it
//! had to leave soon after reaching it is not tried again for 180 measurements (360, 720 and
//! 1440 if the same scale overshoots again, and at once if the load plainly changed), which is
//! what stops a scale on the edge of the budget from flickering.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// The window's dynamic resolution setting (`[window] dynamic_resolution`): the GPU frame budget
/// to hold and the render scales to hold it between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicResolution {
    /// The GPU time a frame may take, in milliseconds. 16.6 by default: 60 frames a second.
    pub budget_ms: f32,
    /// The lowest render scale (render size over output size) the controller goes to.
    pub min: f32,
    /// The highest, which is where it starts and where it returns when the load goes.
    pub max: f32,
}

impl Default for DynamicResolution {
    fn default() -> Self {
        Self {
            budget_ms: 16.6,
            min: 0.5,
            max: 1.0,
        }
    }
}

impl DynamicResolution {
    /// The render scales the renderer takes at all ([`crate::Renderer::set_render_scale`]).
    pub const SCALES: std::ops::RangeInclusive<f32> = 0.25..=2.0;
    /// The budgets taken, in milliseconds.
    pub const BUDGETS: std::ops::RangeInclusive<f32> = 1.0..=1000.0;

    /// The setting made usable: a finite budget within [`DynamicResolution::BUDGETS`], bounds
    /// within [`DynamicResolution::SCALES`], and `min` no higher than `max`. Anything not a
    /// number takes the default's value.
    pub fn sanitized(self) -> Self {
        let defaults = Self::default();
        let within = |value: f32, range: &std::ops::RangeInclusive<f32>, default: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                default
            }
        };
        let budget_ms = within(self.budget_ms, &Self::BUDGETS, defaults.budget_ms);
        let max = within(self.max, &Self::SCALES, defaults.max);
        let min = within(self.min, &Self::SCALES, defaults.min).min(max);
        Self {
            budget_ms,
            min,
            max,
        }
    }
}

/// Moves the render scale between two bounds to hold a frame budget (see the module
/// documentation for the rules).
#[derive(Debug, Clone)]
pub struct ResolutionController {
    budget_ms: f32,
    lower: f32,
    upper: f32,
    scale: f32,
    /// The smoothed frame time at `scale`, in milliseconds.
    smoothed: f32,
    /// Measurements taken at `scale` since it was chosen.
    samples: u32,
    /// Measurements since the scale last went up, while that is recent, and the scale it went
    /// up from.
    since_raise: Option<(u32, f32)>,
    /// A scale that proved too expensive right after it was reached, and for how many more
    /// measurements it is not tried again.
    ceiling: Option<(f32, u32)>,
    /// How many times in a row the same scale has overshot, which doubles the wait.
    overshoots: u32,
    /// The scale that overshot last.
    last_overshoot: Option<f32>,
    /// How many times the scale has changed.
    changes: u64,
}

impl ResolutionController {
    /// Below this fraction of the budget the scale may go up.
    pub const LOW: f32 = 0.85;
    /// Above this fraction of the budget the scale goes down.
    pub const HIGH: f32 = 1.0;
    /// The fraction of the budget a step aims for.
    pub const TARGET: f32 = 0.9;
    /// The scales the controller chooses are multiples of this (or one of the bounds).
    pub const QUANTUM: f32 = 0.05;
    /// The most one change moves the scale by.
    pub const MAX_STEP: f32 = 0.2;
    /// Measurements at a new scale before the controller acts on them.
    pub const WINDOW: u32 = 4;
    /// How much of each new measurement the smoothed time takes, once the window is full.
    pub const SMOOTHING: f32 = 0.25;
    /// A measurement is taken as at most this many budgets: one hitch (a pipeline compiled, a
    /// texture uploaded) should not throw the scale to the floor.
    pub const SPIKE: f32 = 3.0;
    /// A drop this many measurements or fewer after a rise means the rise overshot.
    pub const OVERSHOOT: u32 = 30;
    /// How many measurements a scale that overshot stays out of reach; doubled each time the
    /// same scale overshoots again, up to eight times as long.
    pub const BACKOFF: u32 = 180;
    /// A step up is taken only where the predicted time is at most this fraction of the
    /// budget: the margin that keeps measurement noise from walking the scale over the edge.
    pub const RAISE: f32 = 0.95;
    /// Where the scale that overshot is predicted at this fraction of the budget or less, the
    /// load has changed and it is in reach again at once.
    pub const CLEAR: f32 = 0.75;

    /// A controller for `budget_ms` between `lower` and `upper`, starting at `upper`.
    pub fn new(budget_ms: f32, lower: f32, upper: f32) -> Self {
        let upper = upper.max(0.0);
        Self {
            budget_ms: budget_ms.max(f32::EPSILON),
            lower: lower.min(upper),
            upper,
            scale: upper,
            smoothed: 0.0,
            samples: 0,
            since_raise: None,
            ceiling: None,
            overshoots: 0,
            last_overshoot: None,
            changes: 0,
        }
    }

    /// The scale chosen.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The budget, in milliseconds.
    pub fn budget_ms(&self) -> f32 {
        self.budget_ms
    }

    /// The bounds in force.
    pub fn bounds(&self) -> (f32, f32) {
        (self.lower, self.upper)
    }

    /// The smoothed frame time at the scale chosen, once a measurement has arrived.
    pub fn smoothed_ms(&self) -> Option<f32> {
        (self.samples > 0).then_some(self.smoothed)
    }

    /// How many times the scale has changed since the controller was made.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Changes the budget. The measurements so far still count.
    pub fn set_budget(&mut self, budget_ms: f32) {
        self.budget_ms = budget_ms.max(f32::EPSILON);
    }

    /// Changes the bounds, moving the scale inside them if it is outside. Returns whether the
    /// scale moved; if it did, the measurements start over.
    pub fn set_bounds(&mut self, lower: f32, upper: f32) -> bool {
        let upper = upper.max(0.0);
        let lower = lower.min(upper);
        if (lower, upper) == (self.lower, self.upper) {
            return false;
        }
        // Bounds that widen upwards are room to try again: the controller started at the old
        // top, and the new one is where it would have started.
        let widened = upper > self.upper && self.scale >= self.upper;
        self.lower = lower;
        self.upper = upper;
        let scale = if widened {
            upper
        } else {
            self.scale.clamp(lower, upper)
        };
        self.change_to(scale)
    }

    /// Takes a measurement: `ms` milliseconds for a frame drawn at `scale`. Measurements of
    /// frames drawn at another scale than the one chosen (before the last change) are ignored.
    /// Returns the new scale, if it changed.
    pub fn update(&mut self, scale: f32, ms: f32) -> Option<f32> {
        if (scale - self.scale).abs() > 1e-4 || !ms.is_finite() || ms < 0.0 {
            return None;
        }
        let ms = ms.min(Self::SPIKE * self.budget_ms);
        if let Some((_, left)) = self.ceiling.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                self.ceiling = None;
            }
        }
        if let Some((since, _)) = self.since_raise.as_mut() {
            *since += 1;
            if *since > Self::OVERSHOOT {
                self.since_raise = None;
            }
        }
        self.samples += 1;
        self.smoothed = if self.samples == 1 {
            ms
        } else if self.samples <= Self::WINDOW {
            self.smoothed + (ms - self.smoothed) / self.samples as f32
        } else {
            self.smoothed + (ms - self.smoothed) * Self::SMOOTHING
        };
        if self.samples < Self::WINDOW {
            return None;
        }
        if let Some((ceiling, _)) = self.ceiling
            && self.predicted(ceiling) <= Self::CLEAR * self.budget_ms
        {
            self.ceiling = None;
            self.overshoots = 0;
            self.last_overshoot = None;
        }
        let next = if self.smoothed > Self::HIGH * self.budget_ms {
            // Straight back down after going up returns to where it came from, unless the
            // frame is further over than that.
            self.lowered().map(|lowered| match self.since_raise {
                Some((_, from)) if from < self.scale => lowered.max(from),
                _ => lowered,
            })
        } else if self.smoothed < Self::LOW * self.budget_ms {
            self.raised()
        } else {
            None
        }?;
        if next < self.scale && self.since_raise.is_some() {
            // Gone up and straight back down: that scale is over the budget, whatever the
            // prediction said.
            let again = self
                .last_overshoot
                .is_some_and(|last| (last - self.scale).abs() < 1e-4);
            self.overshoots = if again {
                (self.overshoots + 1).min(3)
            } else {
                0
            };
            self.ceiling = Some((self.scale, Self::BACKOFF << self.overshoots));
            self.last_overshoot = Some(self.scale);
        }
        self.since_raise = (next > self.scale).then_some((0, self.scale));
        self.change_to(next).then_some(next)
    }

    fn change_to(&mut self, scale: f32) -> bool {
        if (scale - self.scale).abs() <= 1e-6 {
            return false;
        }
        self.scale = scale;
        self.samples = 0;
        self.changes += 1;
        true
    }

    /// The frame time predicted at `scale`, from the smoothed time at the scale chosen.
    fn predicted(&self, scale: f32) -> f32 {
        let ratio = scale / self.scale.max(f32::EPSILON);
        self.smoothed * ratio * ratio
    }

    /// The scale at which the predicted time is the target.
    fn aimed(&self) -> f32 {
        self.scale * (Self::TARGET * self.budget_ms / self.smoothed.max(f32::EPSILON)).sqrt()
    }

    fn lowered(&self) -> Option<f32> {
        let aimed = self.aimed().max(self.scale - Self::MAX_STEP);
        let next = floor_to_grid(aimed)
            .min(grid_below(self.scale))
            .max(self.lower);
        (next < self.scale).then_some(next)
    }

    fn raised(&self) -> Option<f32> {
        let limit = match self.ceiling {
            Some((ceiling, _)) => self.upper.min(grid_below(ceiling)),
            None => self.upper,
        };
        let aimed = self.aimed().min(self.scale + Self::MAX_STEP);
        let next = floor_to_grid(aimed).min(limit);
        if next > self.scale + 1e-6 {
            return Some(next);
        }
        // The aim rounds to where the scale already is: one step up, if even that is predicted
        // to stay within the budget with a margin. Otherwise the band has no grid point in it
        // here, and the scale stays below it rather than hunting across it.
        let step = grid_above(self.scale).min(limit);
        (step > self.scale + 1e-6 && self.predicted(step) <= Self::RAISE * self.budget_ms)
            .then_some(step)
    }
}

/// The largest multiple of the quantum at or below `scale`.
fn floor_to_grid(scale: f32) -> f32 {
    let q = ResolutionController::QUANTUM;
    (scale / q + 1e-3).floor() * q
}

/// The largest multiple of the quantum below `scale`.
fn grid_below(scale: f32) -> f32 {
    let q = ResolutionController::QUANTUM;
    ((scale / q - 1e-3).ceil() - 1.0) * q
}

/// The smallest multiple of the quantum above `scale`.
fn grid_above(scale: f32) -> f32 {
    let q = ResolutionController::QUANTUM;
    ((scale / q + 1e-3).floor() + 1.0) * q
}

/// What the renderer measured the frame's GPU time with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameTiming {
    /// Two GPU timestamps around the frame's graph.
    GpuTimestamps,
    /// The CPU's interval between one frame's draw and the next: the device has no
    /// timestamps (see the module documentation for what that means with vsync).
    CpuInterval,
    /// A source the caller installed ([`crate::Renderer::set_frame_time_source`]).
    Injected,
}

impl FrameTiming {
    /// A name for logs and reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::GpuTimestamps => "gpu timestamps",
            Self::CpuInterval => "cpu frame interval",
            Self::Injected => "injected",
        }
    }
}

/// A source of frame times standing in for the GPU's: given the render size a frame was drawn
/// at, how many milliseconds it took.
pub type FrameTimeSource = Box<dyn FnMut([u32; 2]) -> f32 + Send + Sync>;

const WAITING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// Readbacks in flight at most; a frame beyond that is not timed.
const MAX_IN_FLIGHT: usize = 4;

struct Readback {
    buffer: wgpu::Buffer,
    scale: f32,
    state: Arc<AtomicU8>,
}

/// Two timestamps around the frame, always on while dynamic resolution runs (see the module
/// documentation).
pub(crate) struct FrameTimer {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f32,
    free: Vec<wgpu::Buffer>,
    /// Resolved and submitted, waiting for the GPU.
    pending: VecDeque<Readback>,
    /// Resolved into this frame's encoder, not yet submitted.
    resolved: Option<(wgpu::Buffer, f32)>,
    /// Whether this frame's first timestamp was written.
    started: bool,
    /// Whether this frame's second one was, which a pass inside the graph may do.
    ended: AtomicBool,
}

impl FrameTimer {
    /// A timer, where the device can write timestamps inside command encoders.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let needed =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(needed) {
            return None;
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("ackee frame timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee frame timestamps resolve"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Some(Self {
            query_set,
            resolve,
            period: queue.get_timestamp_period(),
            free: Vec::new(),
            pending: VecDeque::new(),
            resolved: None,
            started: false,
            ended: AtomicBool::new(false),
        })
    }

    /// Writes the frame's first timestamp, unless too many frames are still in flight.
    pub fn begin(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.started = self.pending.len() < MAX_IN_FLIGHT;
        self.ended.store(false, Ordering::Relaxed);
        if self.started {
            encoder.write_timestamp(&self.query_set, 0);
        }
    }

    /// Writes the frame's second timestamp, once: from inside the graph before the generated
    /// frame is drawn, or after the graph otherwise.
    pub fn end(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.started && !self.ended.swap(true, Ordering::Relaxed) {
            encoder.write_timestamp(&self.query_set, 1);
        }
    }

    /// Ends the frame if nothing did, and copies the pair out, tagged with the scale the frame
    /// was drawn at. Before the encoder finishes.
    pub fn finish(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scale: f32,
    ) {
        if !std::mem::take(&mut self.started) {
            return;
        }
        if !self.ended.swap(true, Ordering::Relaxed) {
            encoder.write_timestamp(&self.query_set, 1);
        }
        encoder.resolve_query_set(&self.query_set, 0..2, &self.resolve, 0);
        let buffer = self.free.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee frame timestamps readback"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &buffer, 0, 16);
        self.resolved = Some((buffer, scale));
    }

    /// After the submit: maps the readback so a later frame can read it.
    pub fn submitted(&mut self) {
        let Some((buffer, scale)) = self.resolved.take() else {
            return;
        };
        let state = Arc::new(AtomicU8::new(WAITING));
        let callback_state = state.clone();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let value = if result.is_ok() { MAPPED } else { FAILED };
                callback_state.store(value, Ordering::Release);
            });
        self.pending.push_back(Readback {
            buffer,
            scale,
            state,
        });
    }

    /// The frames the GPU has finished since the last call, oldest first, as (scale,
    /// milliseconds). Does not wait.
    pub fn collect(&mut self, device: &wgpu::Device) -> Vec<(f32, f32)> {
        let mut times = Vec::new();
        if self.pending.is_empty() {
            return times;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        while let Some(front) = self.pending.front() {
            let state = front.state.load(Ordering::Acquire);
            if state == WAITING {
                break;
            }
            let readback = self.pending.pop_front().expect("just looked");
            if state == MAPPED {
                if let Ok(data) = readback.buffer.slice(..).get_mapped_range() {
                    let ticks = data.as_chunks::<8>().0;
                    let (begin, end) = (u64::from_le_bytes(ticks[0]), u64::from_le_bytes(ticks[1]));
                    // A frame whose timestamps went backwards (a GPU that reset its clock) is
                    // not a measurement.
                    if end > begin {
                        let ms = (end - begin) as f64 * f64::from(self.period) / 1.0e6;
                        times.push((readback.scale, ms as f32));
                    }
                }
                readback.buffer.unmap();
            }
            self.free.push(readback.buffer);
        }
        times
    }
}

/// An output size and quality mode, and NGX's range of render sizes for them.
pub(crate) type DlssRangeKey = (
    ([u32; 2], ackee_upscale::Quality),
    Option<([u32; 2], [u32; 2])>,
);

/// The renderer's dynamic resolution: the setting, whether it is held, and the controller and
/// timer while it runs.
#[derive(Default)]
pub(crate) struct DynamicResolutionState {
    /// Whether dynamic resolution is asked for.
    pub enabled: bool,
    /// The budget and bounds, kept while it is off so turning it on again finds them.
    pub settings: DynamicResolution,
    /// Kept at a fixed scale although it presents (a replay in a window).
    pub held: bool,
    /// While it runs.
    pub controller: Option<ResolutionController>,
    /// Made the first time it runs, where the device can.
    pub timer: Option<FrameTimer>,
    /// Whether the GPU's time comes from the passes' own timestamps instead
    /// ([`crate::gpu_timing`]): Apple's GPUs.
    pub by_pass: bool,
    pub timer_tried: bool,
    /// A stand-in for the GPU's times, for tests and tools.
    pub source: Option<FrameTimeSource>,
    /// Measurements from the source, for the next frame to take.
    pub injected: Vec<(f32, f32)>,
    /// When the last frame was drawn, and at what scale, for the CPU fallback.
    pub last_draw: Option<(std::time::Duration, f32)>,
    /// The last measurement taken, in milliseconds.
    pub last_ms: Option<f32>,
    /// NGX's range of render sizes for the quality mode, while DLSS draws.
    pub dlss_range: Option<([u32; 2], [u32; 2])>,
    /// NGX's answer for an output size and quality mode, which does not change.
    pub dlss_range_cache: Option<DlssRangeKey>,
}

impl DynamicResolutionState {
    /// The controller's scale, while it runs.
    pub fn scale(&self) -> Option<f32> {
        self.controller.as_ref().map(ResolutionController::scale)
    }

    /// How the frames are timed while it runs.
    pub fn timing(&self) -> Option<FrameTiming> {
        self.controller.as_ref()?;
        Some(if self.source.is_some() {
            FrameTiming::Injected
        } else if self.timer.is_some() || self.by_pass {
            FrameTiming::GpuTimestamps
        } else {
            FrameTiming::CpuInterval
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `frames` frames of a GPU whose frame time at a scale is `cost(scale, frame)`, with
    /// measurements arriving `latency` frames late. Returns the scale each frame was drawn at.
    fn run(
        controller: &mut ResolutionController,
        frames: usize,
        latency: usize,
        mut cost: impl FnMut(f32, usize) -> f32,
    ) -> Vec<f32> {
        let mut in_flight: VecDeque<(f32, f32)> = VecDeque::new();
        let mut drawn = Vec::with_capacity(frames);
        for frame in 0..frames {
            let scale = controller.scale();
            drawn.push(scale);
            in_flight.push_back((scale, cost(scale, frame)));
            if in_flight.len() > latency {
                let (scale, ms) = in_flight.pop_front().unwrap();
                controller.update(scale, ms);
            }
        }
        drawn
    }

    /// A deterministic noise in [-1, 1] per frame.
    fn noise(frame: usize) -> f32 {
        let mut x = frame as u32 ^ 0x9e37_79b9;
        x = x.wrapping_mul(0x85eb_ca6b);
        x ^= x >> 13;
        x = x.wrapping_mul(0xc2b2_ae35);
        x ^= x >> 16;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn on_grid_or_bound(scale: f32, lower: f32, upper: f32) -> bool {
        let q = ResolutionController::QUANTUM;
        ((scale / q).round() * q - scale).abs() < 1e-4
            || (scale - lower).abs() < 1e-6
            || (scale - upper).abs() < 1e-6
    }

    #[test]
    fn converges_within_the_budget_and_returns_to_max() {
        let budget = 16.6;
        let mut controller = ResolutionController::new(budget, 0.5, 1.0);
        // A GPU that takes 30 ms at full scale: 4 ms fixed, the rest by pixel. The load goes
        // at frame 300.
        let loaded = |scale: f32| 4.0 + 26.0 * scale * scale;
        let light = |scale: f32| 2.0 + 8.0 * scale * scale;
        let drawn = run(&mut controller, 600, 2, |scale, frame| {
            let ms = if frame < 300 {
                loaded(scale)
            } else {
                light(scale)
            };
            ms * (1.0 + 0.03 * noise(frame))
        });
        // Within the budget within 120 frames (two seconds at 60 Hz), and still there.
        let settled = drawn[120];
        assert!(loaded(settled) <= budget, "settled at {settled}");
        assert!(
            loaded(settled) >= ResolutionController::LOW * budget * 0.8,
            "settled far below the budget: {settled}, {} ms",
            loaded(settled)
        );
        assert!(drawn[120..300].iter().all(|&s| s == settled), "{drawn:?}");
        // Back at the top when the load goes, within two seconds too.
        assert_eq!(drawn[420], 1.0, "{:?}", &drawn[300..420]);
        assert!(drawn[420..].iter().all(|&s| s == 1.0));
    }

    #[test]
    fn respects_the_bounds_and_the_quantum() {
        // Far over the budget: down to the floor and no further.
        let mut controller = ResolutionController::new(10.0, 0.33, 0.9);
        assert_eq!(controller.scale(), 0.9);
        let drawn = run(&mut controller, 200, 1, |scale, _| 100.0 * scale * scale);
        assert!(drawn.iter().all(|&s| (0.33..=0.9).contains(&s)));
        assert!(drawn.iter().all(|&s| on_grid_or_bound(s, 0.33, 0.9)));
        assert_eq!(*drawn.last().unwrap(), 0.33);
        // No change is bigger than the step cap plus one quantum of rounding.
        for pair in drawn.windows(2) {
            assert!(
                (pair[1] - pair[0]).abs()
                    <= ResolutionController::MAX_STEP + ResolutionController::QUANTUM + 1e-4,
                "{pair:?}"
            );
        }
        // Far under it: up to the ceiling and no further.
        let mut controller = ResolutionController::new(10.0, 0.33, 0.9);
        let drawn = run(&mut controller, 200, 1, |_, _| 1.0);
        assert!(drawn.iter().all(|&s| s == 0.9));
    }

    #[test]
    fn does_not_oscillate() {
        // Costs whose band has no grid point in it (0.5 is 13.9 ms, under 0.85 × 16.6; 0.55 is
        // 16.8 ms, over it), with noise: the controller stays below the band rather than
        // hunting across it.
        let budget = 16.6;
        let mut controller = ResolutionController::new(budget, 0.25, 1.0);
        let drawn = run(&mut controller, 3000, 2, |scale, frame| {
            55.5 * scale * scale * (1.0 + 0.04 * noise(frame))
        });
        let settled = &drawn[200..];
        let changes = settled.windows(2).filter(|p| p[0] != p[1]).count();
        assert_eq!(changes, 0, "changed {changes} times after settling");
        assert_eq!(settled[0], 0.5);

        // A GPU that lies to the prediction: 0.7 is under the band, 0.75 is predicted to fit
        // and does not. The backoff keeps that to a few tries in a minute rather than one
        // every few frames.
        let mut controller = ResolutionController::new(budget, 0.25, 1.0);
        let drawn = run(&mut controller, 3600, 2, |scale, frame| {
            let base = if scale > 0.72 { 15.0 } else { 13.5 };
            base * (scale / 0.7).powi(2) * (1.0 + 0.02 * noise(frame))
        });
        let changes = drawn[200..].windows(2).filter(|p| p[0] != p[1]).count();
        eprintln!("a GPU that lies to the prediction: {changes} changes in 3400 frames");
        assert!(changes <= 10, "changed {changes} times in a minute");
        assert!(changes >= 2, "never tried the step up: {changes}");
    }

    #[test]
    fn ignores_measurements_of_frames_drawn_before_a_change() {
        let mut controller = ResolutionController::new(10.0, 0.5, 1.0);
        for _ in 0..ResolutionController::WINDOW {
            controller.update(1.0, 30.0);
        }
        let lowered = controller.scale();
        assert!(lowered < 1.0);
        // Late arrivals from full scale change nothing.
        for _ in 0..10 {
            assert_eq!(controller.update(1.0, 30.0), None);
        }
        assert_eq!(controller.smoothed_ms(), None);
        assert_eq!(controller.scale(), lowered);
    }

    #[test]
    fn a_hitch_does_not_throw_the_scale_to_the_floor() {
        let mut controller = ResolutionController::new(16.6, 0.25, 1.0);
        let drawn = run(&mut controller, 200, 1, |_, frame| {
            if frame == 50 { 500.0 } else { 12.0 }
        });
        assert!(drawn.iter().all(|&s| s >= 0.8), "{drawn:?}");
    }

    #[test]
    fn bounds_move_the_scale_inside_them() {
        let mut controller = ResolutionController::new(10.0, 0.5, 1.0);
        assert!(controller.set_bounds(0.5, 0.8));
        assert_eq!(controller.scale(), 0.8);
        assert!(!controller.set_bounds(0.5, 0.8));
        // Widened upwards from the top: the new top.
        assert!(controller.set_bounds(0.5, 1.0));
        assert_eq!(controller.scale(), 1.0);
    }

    #[test]
    fn the_setting_is_sanitized() {
        let setting = DynamicResolution {
            budget_ms: f32::NAN,
            min: 1.5,
            max: 0.8,
        }
        .sanitized();
        assert_eq!(setting.budget_ms, 16.6);
        assert_eq!((setting.min, setting.max), (0.8, 0.8));
        let setting = DynamicResolution {
            budget_ms: 0.0,
            min: 0.0,
            max: 9.0,
        }
        .sanitized();
        assert_eq!(
            (setting.budget_ms, setting.min, setting.max),
            (1.0, 0.25, 2.0)
        );
    }
}
