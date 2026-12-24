//! Low latency mode for a window: NVIDIA Reflex, behind an interface another vendor's mode
//! could sit behind too ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md)).
//!
//! A low latency mode has the GPU's driver decide when a frame should start, so that the frame
//! reaches the GPU just as the GPU is free and nothing waits in a queue with old input in it.
//! The application tells the driver where its frame's stages begin and end
//! ([`LatencyMarker`]), waits where the driver says to before reading the next frame's input
//! ([`LowLatency::sleep`]), and can read back what the driver measured
//! ([`LowLatency::report`]).
//!
//! **Two driver interfaces, no SDK.** On Vulkan the mode is the `VK_NV_low_latency2`
//! extension, which the `ash` the renderer already builds has (`vulkan`). On D3D12 it is the
//! NVAPI entry points of `nvapi64.dll`, which the display driver installs: the library is
//! loaded at run time and its functions are looked up by id, which is all NVIDIA's static
//! library does (`nvapi`). Neither needs the Reflex SDK or Streamline
//! ([ADR 0048](../../../docs/adr/0048-frame-generation-and-presentation.md) keeps presentation
//! the engine's own).
//!
//! **Asked for, never assumed**, as DLSS is ([`crate::allow_dlss`]): only a window's renderer
//! made after [`allow_low_latency`] has a mode at all. Headless runs, captures, parity, the
//! editor and every test that does not ask make their device as a machine without the mode
//! does, send no marker and never sleep. Where the mode is not there, nothing is an error:
//! [`LowLatency::availability`] says why, a mode asked for is kept and does nothing.
//!
//! **Frames are numbered on the main thread** ([`LowLatency::begin_frame`]) and the number
//! travels with the frame's packet to the render thread and, where frames are generated, to
//! the presenting thread, so a marker always names the frame it belongs to whichever thread
//! sends it.
//!
//! **The engine's own measure** is kept here too, with or without a driver's mode: the time
//! from a frame's input being read to the present of its real frame returning
//! ([`LatencyReport::input_to_present_ms`]). The driver's queue and the display's scan-out come
//! after it and are not in it; the driver's report covers the first of them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub mod fake;
#[cfg(windows)]
pub(crate) mod nvapi;
#[cfg(windows)]
pub(crate) mod vulkan;

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets windows' renderers created from now on run the GPU driver's low latency mode where the
/// machine has one (`true`), or makes them as if it had none (`false`, the default). Read when
/// a renderer's device is created, so it is called before it. `r.low_latency`
/// (`ACKEE_LOW_LATENCY`) goes over it either way.
///
/// Off by default because the Vulkan device and swapchain are made differently for it
/// (`VK_NV_low_latency2`, and the swapchain's latency mode), and a renderer that did not ask --
/// a test, a screenshot, a parity run -- must be made the same way on every machine. The
/// windowed player asks.
pub fn allow_low_latency(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// Whether a renderer created now may use a low latency mode: asked for through
/// [`allow_low_latency`] or `r.low_latency on`, and not refused by `r.low_latency off`.
pub(crate) fn asked_for() -> bool {
    ackee_core::cvar::switch("r.low_latency").or(ALLOWED.load(Ordering::Relaxed))
}

/// What a game asks of the low latency mode (`low_latency` by name, `[window] low_latency`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LowLatencyMode {
    /// The driver does not pace frames. Markers are still sent and the sleep still called
    /// where a mode is available, as NVIDIA asks, so its report and overlay keep working.
    #[default]
    Off,
    /// The driver starts each frame just in time for the GPU.
    On,
    /// As `On`, and the GPU keeps its clocks up while it waits for a CPU-bound game, at some
    /// cost in power.
    Boost,
}

impl LatencyMarker {
    /// Every marker.
    pub const ALL: [Self; 10] = [
        Self::SimulationStart,
        Self::InputSample,
        Self::SimulationEnd,
        Self::RenderSubmitStart,
        Self::RenderSubmitEnd,
        Self::PresentStart,
        Self::PresentEnd,
        Self::GeneratedPresentStart,
        Self::GeneratedPresentEnd,
        Self::TriggerFlash,
    ];
}

impl LowLatencyMode {
    /// Every mode, in the order `low_latency` numbers them.
    pub const ALL: [Self; 3] = [Self::Off, Self::On, Self::Boost];

    /// The mode `low_latency` numbers `index`, if it is one.
    pub fn from_index(index: f32) -> Option<Self> {
        (index.fract() == 0.0 && (0.0..3.0).contains(&index)).then(|| Self::ALL[index as usize])
    }

    /// The number `low_latency` reads for this mode.
    pub fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::On => 1,
            Self::Boost => 2,
        }
    }

    /// The name `[window] low_latency` and `--low-latency` take.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Boost => "boost",
        }
    }

    /// The mode [`LowLatencyMode::name`] calls `name`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// The driver technology behind a window's low latency mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LatencyTechnology {
    /// NVIDIA Reflex: `VK_NV_low_latency2` on Vulkan, NVAPI on D3D12.
    NvidiaReflex,
}

impl LatencyTechnology {
    /// The technology's name as its owner writes it, for a settings menu's label.
    pub fn name(self) -> &'static str {
        match self {
            Self::NvidiaReflex => "NVIDIA Reflex",
        }
    }

    /// The number `low_latency_available` reads: 1 NVIDIA Reflex (0 is "none").
    pub fn index(self) -> u32 {
        match self {
            Self::NvidiaReflex => 1,
        }
    }
}

/// Why a renderer has no low latency mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// Nothing asked for one before the renderer was made ([`allow_low_latency`]), or
    /// `r.low_latency off` refused it.
    NotAskedFor,
    /// The renderer draws to no window: a headless run, a capture, a recording.
    NoWindow,
    /// The backend has no such mode (OpenGL, WebGPU in a browser, Metal).
    Backend(String),
    /// The GPU is not one whose driver has a mode the engine drives.
    Vendor(String),
    /// The GPU's driver does not offer it, or refused it.
    Driver(String),
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAskedFor => f.write_str(
                "a low latency mode was not asked for when the renderer was made \
                 (ackee_render::allow_low_latency, which the windowed player calls), or \
                 r.low_latency is off",
            ),
            Self::NoWindow => f.write_str("the renderer draws to no window"),
            Self::Backend(why) | Self::Vendor(why) | Self::Driver(why) => f.write_str(why),
        }
    }
}

/// A point in a frame the driver is told of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LatencyMarker {
    /// The frame begins: the first marker of a frame, after the sleep before it.
    SimulationStart,
    /// The frame's input was read.
    InputSample,
    /// The simulation is done and the frame is ready to draw.
    SimulationEnd,
    /// The frame's draw begins, on whichever thread draws.
    RenderSubmitStart,
    /// The frame's commands are all submitted.
    RenderSubmitEnd,
    /// The real frame's present begins.
    PresentStart,
    /// The real frame's present returned.
    PresentEnd,
    /// A generated frame's present begins: an image between two real frames, which belongs
    /// to no simulation of its own (the driver's "out of band" present), sent under the number
    /// of the real frame it was made with.
    GeneratedPresentStart,
    /// A generated frame's present returned.
    GeneratedPresentEnd,
    /// The mouse button a latency analyzer watches went down in this frame: the driver's
    /// overlay flashes its indicator.
    TriggerFlash,
}

/// What the driver is asked to do when it is told to sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SleepSettings {
    pub mode: LowLatencyMode,
    /// The least time between frame starts in microseconds, 0 for none: the engine's frame
    /// rate limit, which the driver keeps while it paces frames.
    pub minimum_interval_us: u32,
}

/// One frame of the driver's report: when each stage began and ended, in microseconds on the
/// driver's own clock. A time the driver did not record is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameTimings {
    /// The frame's number, as its markers gave it.
    pub frame: u64,
    pub input_sample: u64,
    pub simulation_start: u64,
    pub simulation_end: u64,
    pub render_submit_start: u64,
    pub render_submit_end: u64,
    pub present_start: u64,
    pub present_end: u64,
    pub driver_start: u64,
    pub driver_end: u64,
    pub os_render_queue_start: u64,
    pub os_render_queue_end: u64,
    pub gpu_render_start: u64,
    pub gpu_render_end: u64,
}

impl FrameTimings {
    /// Whether the driver timed the whole frame: every stage has both its times, each ends no
    /// sooner than it began, and the frame was simulated before it was submitted, submitted
    /// before the driver had it and on the GPU after that.
    pub fn complete(&self) -> bool {
        let stages = [
            (self.simulation_start, self.simulation_end),
            (self.render_submit_start, self.render_submit_end),
            (self.present_start, self.present_end),
            (self.driver_start, self.driver_end),
            (self.os_render_queue_start, self.os_render_queue_end),
            (self.gpu_render_start, self.gpu_render_end),
        ];
        stages
            .iter()
            .all(|(start, end)| *start != 0 && end >= start)
            && self.simulation_start <= self.render_submit_start
            && self.render_submit_start <= self.gpu_render_end
            && self.simulation_start <= self.gpu_render_end
    }
}

/// What the driver says of its own state, where it can be asked (NVAPI on D3D12; Vulkan's
/// extension has no such question).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DriverStatus {
    /// Whether the low latency mode is on in the driver. It can differ from what was asked:
    /// the control panel can override it.
    pub low_latency: bool,
    /// Whether the driver sees the application calling its sleep.
    pub application_sleeps: bool,
    /// The driver's latest sleep interval, in microseconds.
    pub sleep_interval_us: u32,
}

/// A driver's low latency mode, as the renderer drives it. One call may come from the main
/// thread while another comes from the render thread or the presenting thread.
pub trait LatencyBackend: Send + Sync {
    fn technology(&self) -> LatencyTechnology;

    /// What the technology is reached through, for the log.
    fn interface(&self) -> &'static str {
        "the driver"
    }

    /// Whether a frame generator that stands behind the window's swapchain runs with this
    /// backend: Streamline's DLSS Frame Generation, which needs its own Reflex.
    fn generates_frames(&self) -> bool {
        false
    }

    /// Sets the mode and the least frame interval. Called only when either changes.
    fn set_sleep_mode(&self, settings: SleepSettings) -> Result<(), String>;

    /// Waits until the driver says the next frame should start; returns at once where it has
    /// no reason to wait.
    fn sleep(&self) -> Result<(), String>;

    /// Tells the driver of a point in frame `frame`.
    fn marker(&self, marker: LatencyMarker, frame: u64);

    /// The driver's report: the frames it has timed, oldest first.
    fn timings(&self) -> Vec<FrameTimings>;

    /// The driver's own state, where it can be asked.
    fn status(&self) -> Option<DriverStatus> {
        None
    }

    /// The markers the driver refused and how many of each, where it answers for each.
    fn rejected_markers(&self) -> Vec<(LatencyMarker, u64)> {
        Vec::new()
    }

    /// Runs `configure`, which configures the window's surface again, with no other call
    /// into the backend under way, and takes up whatever swapchain it left.
    fn reconfigure(&self, configure: &mut dyn FnMut()) {
        configure();
    }
}

/// The latency figures a game, the overlay and a report read, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LatencyReport {
    /// The newest frame whose real present returned (0 before the first).
    pub frame: u64,
    /// The engine's own measure: from a frame's input being read to the present of its real
    /// frame returning, smoothed over the last frames (an eighth of each new one). 0 before
    /// the first frame.
    pub input_to_present_ms: f32,
    /// How long the last [`LowLatency::sleep`] waited.
    pub sleep_ms: f32,
    /// The driver's report, where there is a mode and it has timed whole frames.
    pub driver: Option<DriverLatency>,
}

/// The driver's report, averaged over the frames it timed whole.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DriverLatency {
    /// How many frames the figures are the mean of.
    pub frames: u32,
    /// The newest frame among them.
    pub frame: u64,
    /// From the simulation's start to the GPU finishing the frame: the whole of what the
    /// application and the GPU add to latency.
    pub total_ms: f32,
    /// From the simulation's start to the driver handing the frame on: the application's
    /// share.
    pub game_ms: f32,
    /// From the frame entering the operating system's render queue to the GPU finishing it:
    /// the queue's and the GPU's share.
    pub render_ms: f32,
    pub simulation_ms: f32,
    pub render_submit_ms: f32,
    pub present_ms: f32,
    pub driver_ms: f32,
    pub os_render_queue_ms: f32,
    pub gpu_render_ms: f32,
}

impl DriverLatency {
    /// The mean of the frames of `timings` the driver timed whole; `None` where there are none.
    pub fn of(timings: &[FrameTimings]) -> Option<Self> {
        let whole: Vec<&FrameTimings> = timings.iter().filter(|frame| frame.complete()).collect();
        if whole.is_empty() {
            return None;
        }
        let mean = |span: fn(&FrameTimings) -> u64| {
            let total: u64 = whole.iter().map(|frame| span(frame)).sum();
            (total as f64 / whole.len() as f64 / 1000.0) as f32
        };
        Some(Self {
            frames: whole.len() as u32,
            frame: whole.iter().map(|frame| frame.frame).max().unwrap_or(0),
            total_ms: mean(|f| f.gpu_render_end.saturating_sub(f.simulation_start)),
            game_ms: mean(|f| f.driver_end.saturating_sub(f.simulation_start)),
            render_ms: mean(|f| f.gpu_render_end.saturating_sub(f.os_render_queue_start)),
            simulation_ms: mean(|f| f.simulation_end - f.simulation_start),
            render_submit_ms: mean(|f| f.render_submit_end - f.render_submit_start),
            present_ms: mean(|f| f.present_end - f.present_start),
            driver_ms: mean(|f| f.driver_end - f.driver_start),
            os_render_queue_ms: mean(|f| f.os_render_queue_end - f.os_render_queue_start),
            gpu_render_ms: mean(|f| f.gpu_render_end - f.gpu_render_start),
        })
    }
}

/// What changes as frames go by.
#[derive(Debug, Default)]
struct State {
    /// What was asked for.
    mode: LowLatencyMode,
    minimum_interval_us: u32,
    /// What the driver was last told, once it was.
    applied: Option<SleepSettings>,
    /// Whether a failure was logged, so that it is logged once.
    failed: bool,
    /// The frame whose simulation was last marked as ended.
    simulation_ended: u64,
    /// When each recent frame's input was read, on the profiler's clock, oldest first.
    inputs: VecDeque<(u64, Duration)>,
    /// Sleeps since the driver's report was last read.
    sleeps: u32,
    report: LatencyReport,
    /// The smoothed input-to-present time, in seconds, once there is one.
    input_to_present: Option<f64>,
    /// The last frames' input-to-present times in milliseconds, unsmoothed, oldest first.
    history: VecDeque<f32>,
}

/// A window's low latency mode: the driver's, where there is one, and the engine's own
/// measure of latency either way. Shared by the threads a frame passes through.
pub struct LowLatency {
    backend: Result<Box<dyn LatencyBackend>, Unavailable>,
    /// The frame the main thread is on (0 before the first).
    frame: AtomicU64,
    /// Whether the driver is left alone ([`LowLatency::hold`]).
    held: AtomicBool,
    /// Whether frame generation needs the mode on ([`LowLatency::require`]).
    required: AtomicBool,
    state: Mutex<State>,
}

impl std::fmt::Debug for LowLatency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LowLatency")
            .field("availability", &self.availability())
            .field("mode", &self.mode())
            .finish_non_exhaustive()
    }
}

impl LowLatency {
    /// How many frames' input times are kept for the engine's measure: more than are ever in
    /// flight between the main thread and a present.
    const INPUTS: usize = 16;
    /// How much of each new input-to-present time the smoothed one takes.
    const SMOOTHING: f64 = 0.125;
    /// Sleeps between reads of the driver's report: about twice a second at 60 fps.
    const REPORT_EVERY: u32 = 30;
    /// How many frames' input-to-present times are kept for a run's own statistics.
    pub const HISTORY: usize = 2048;

    /// A mode driven through `backend`.
    pub fn with_backend(backend: Box<dyn LatencyBackend>) -> Arc<Self> {
        Arc::new(Self {
            backend: Ok(backend),
            frame: AtomicU64::new(0),
            held: AtomicBool::new(false),
            required: AtomicBool::new(false),
            state: Mutex::default(),
        })
    }

    /// No mode, for the reason given. The engine's own measure still works.
    pub fn unavailable(why: Unavailable) -> Arc<Self> {
        Arc::new(Self {
            backend: Err(why),
            frame: AtomicU64::new(0),
            held: AtomicBool::new(false),
            required: AtomicBool::new(false),
            state: Mutex::default(),
        })
    }

    /// The mode of a window's renderer: the driver's where it was asked for
    /// ([`allow_low_latency`]) and the adapter, the device and the surface have one.
    pub(crate) fn for_window(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        surface: &Arc<wgpu::Surface<'static>>,
    ) -> Arc<Self> {
        match Self::window_backend(adapter, device, surface) {
            Ok(backend) => {
                tracing::info!(
                    technology = backend.technology().name(),
                    through = backend.interface(),
                    "the window has a low latency mode"
                );
                Self::with_backend(backend)
            }
            Err(why) => {
                tracing::info!(reason = %why, "the window has no low latency mode");
                Self::unavailable(why)
            }
        }
    }

    /// The driver's mode on a device alone, with no window and whatever was or was not asked
    /// for: for testing a driver interface that needs no swapchain, which NVAPI on D3D12 is
    /// (its sleep mode, its status, its sleep and its markers take the device). Vulkan's
    /// extension works on a swapchain, so a Vulkan device has none here.
    #[doc(hidden)]
    pub fn for_device(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Arc<Self> {
        let info = adapter.get_info();
        #[cfg(windows)]
        if info.backend == wgpu::Backend::Dx12 {
            return match nvapi::NvapiLowLatency::new(&info, device) {
                Ok(backend) => Self::with_backend(Box::new(backend)),
                Err(why) => Self::unavailable(why),
            };
        }
        let _ = device;
        Self::unavailable(Unavailable::Backend(format!(
            "on {} a low latency mode needs a window's swapchain",
            info.backend
        )))
    }

    fn window_backend(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        surface: &Arc<wgpu::Surface<'static>>,
    ) -> Result<Box<dyn LatencyBackend>, Unavailable> {
        if !asked_for() {
            return Err(Unavailable::NotAskedFor);
        }
        let info = adapter.get_info();
        // Streamline's Reflex wherever Streamline serves the window: its Frame Generation runs
        // with no other. The driver's own interfaces are for a window without it.
        #[cfg(windows)]
        if crate::streamline::serves(device) {
            match crate::streamline::StreamlineLowLatency::new(adapter, device) {
                Ok(backend) => return Ok(Box::new(backend)),
                Err(reason) => {
                    tracing::info!(%reason, "no Reflex through Streamline; asking the driver");
                }
            }
        }
        #[cfg(windows)]
        match info.backend {
            wgpu::Backend::Vulkan => {
                return vulkan::VulkanLowLatency::new(&info, device, surface)
                    .map(|backend| Box::new(backend) as Box<dyn LatencyBackend>);
            }
            wgpu::Backend::Dx12 => {
                return nvapi::NvapiLowLatency::new(&info, device)
                    .map(|backend| Box::new(backend) as Box<dyn LatencyBackend>);
            }
            _ => {}
        }
        let _ = (device, surface);
        Err(Unavailable::Backend(format!(
            "the {} backend has no low latency mode the engine drives (NVIDIA Reflex runs on \
             Vulkan and D3D12 on Windows)",
            info.backend
        )))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The technology that runs here, or why none does.
    pub fn availability(&self) -> Result<LatencyTechnology, &Unavailable> {
        match &self.backend {
            Ok(backend) => Ok(backend.technology()),
            Err(why) => Err(why),
        }
    }

    /// What the technology is reached through ("Streamline", or the driver's own interface);
    /// `None` where there is none.
    pub fn interface(&self) -> Option<&'static str> {
        self.backend
            .as_ref()
            .ok()
            .map(|backend| backend.interface())
    }

    /// Whether a driver's mode is here to be switched on.
    pub fn available(&self) -> bool {
        self.backend.is_ok()
    }

    /// Leaves the driver alone (`true`) or drives it again: held, nothing is sent to it and
    /// nothing waits on it, whatever mode is asked for. A run that must reproduce itself (a
    /// fixed time step: a replay) is held, as its dynamic resolution is.
    pub fn hold(&self, held: bool) {
        self.held.store(held, Ordering::Release);
    }

    /// The driver's mode, where there is one and it is not held.
    fn driver(&self) -> Option<&dyn LatencyBackend> {
        match &self.backend {
            Ok(backend) if !self.held.load(Ordering::Acquire) => Some(backend.as_ref()),
            _ => None,
        }
    }

    /// The mode asked for; kept, and without effect, where none is available.
    pub fn mode(&self) -> LowLatencyMode {
        self.state().mode
    }

    /// The mode in force: what was asked for, or [`LowLatencyMode::On`] where that is off and
    /// frame generation needs one.
    pub fn effective_mode(&self) -> LowLatencyMode {
        match self.mode() {
            LowLatencyMode::Off if self.required.load(Ordering::Acquire) => LowLatencyMode::On,
            asked => asked,
        }
    }

    /// Keeps the mode on whatever is asked for, or stops keeping it: NVIDIA's Frame Generation
    /// runs only with Reflex. What was asked for is kept, and reads back, meanwhile.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn require(&self, required: bool) {
        self.required.store(required, Ordering::Release);
    }

    /// Whether Streamline's frame generation can run on this window: Streamline drives the mode,
    /// and it is not held.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn generates_frames(&self) -> bool {
        self.driver()
            .is_some_and(|backend| backend.generates_frames())
    }

    /// Asks for a mode. The driver is told at the next [`LowLatency::sleep`].
    pub fn set_mode(&self, mode: LowLatencyMode) {
        self.state().mode = mode;
    }

    /// Whether the driver paces frames: a mode is available and switched on. The engine's own
    /// frame rate limiter then stands aside, and its limit goes to the driver
    /// ([`LowLatency::set_minimum_interval`]).
    pub fn paces_frames(&self) -> bool {
        self.driver().is_some() && self.effective_mode() != LowLatencyMode::Off
    }

    /// The least time between frame starts the driver is to keep while it paces frames;
    /// `None` for no limit.
    pub fn set_minimum_interval(&self, interval: Option<Duration>) {
        let micros = interval.map_or(0, |interval| {
            u32::try_from(interval.as_micros()).unwrap_or(u32::MAX)
        });
        self.state().minimum_interval_us = micros;
    }

    /// What the driver was last told, once it was told anything.
    pub fn applied(&self) -> Option<SleepSettings> {
        self.state().applied
    }

    /// What the driver says of its own state, where it can be asked.
    pub fn driver_status(&self) -> Option<DriverStatus> {
        self.backend
            .as_ref()
            .ok()
            .and_then(|backend| backend.status())
    }

    /// The markers the driver refused, and how many of each; empty where it took them all,
    /// and where it does not answer for each (Vulkan).
    pub fn rejected_markers(&self) -> Vec<(LatencyMarker, u64)> {
        self.backend
            .as_ref()
            .map_or_else(|_| Vec::new(), |backend| backend.rejected_markers())
    }

    /// Starts a frame on the main thread, after the sleep before it and before its input is
    /// read: numbers it and marks its simulation's start. Returns the frame's number.
    pub fn begin_frame(&self) -> u64 {
        let frame = self.frame.fetch_add(1, Ordering::AcqRel) + 1;
        self.mark(LatencyMarker::SimulationStart, frame);
        frame
    }

    /// The frame the main thread is on; 0 where none was begun, which is every renderer but a
    /// window's under the windowed runner.
    pub fn current_frame(&self) -> u64 {
        self.frame.load(Ordering::Acquire)
    }

    /// Marks the end of the current frame's simulation, once a frame.
    pub fn end_simulation(&self) {
        let frame = self.current_frame();
        if frame == 0 {
            return;
        }
        {
            let mut state = self.state();
            if state.simulation_ended == frame {
                return;
            }
            state.simulation_ended = frame;
        }
        self.mark(LatencyMarker::SimulationEnd, frame);
    }

    /// Tells the driver, where there is one, of a point in frame `frame`, and keeps the
    /// engine's own measure. Nothing for frame 0, which is no frame.
    pub fn mark(&self, marker: LatencyMarker, frame: u64) {
        if frame == 0 {
            return;
        }
        match marker {
            LatencyMarker::InputSample => {
                let now = ackee_core::profile::now();
                let mut state = self.state();
                if state.inputs.len() == Self::INPUTS {
                    state.inputs.pop_front();
                }
                state.inputs.push_back((frame, now));
            }
            LatencyMarker::PresentEnd => {
                let now = ackee_core::profile::now();
                let mut state = self.state();
                let read = state
                    .inputs
                    .iter()
                    .find(|(input, _)| *input == frame)
                    .map(|(_, at)| *at);
                if let Some(seconds) = read
                    .and_then(|read| now.checked_sub(read))
                    .map(|span| span.as_secs_f64())
                {
                    let smoothed = match state.input_to_present {
                        Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                        None => seconds,
                    };
                    state.input_to_present = Some(smoothed);
                    state.report.input_to_present_ms = (smoothed * 1000.0) as f32;
                    state.report.frame = frame;
                    if state.history.len() == Self::HISTORY {
                        state.history.pop_front();
                    }
                    state.history.push_back((seconds * 1000.0) as f32);
                }
            }
            _ => {}
        }
        if let Some(backend) = self.driver() {
            backend.marker(marker, frame);
        }
    }

    /// Tells the driver what is asked of it, where that changed since it was last told.
    fn apply(&self, backend: &dyn LatencyBackend) {
        let mode = self.effective_mode();
        let wanted = {
            let state = self.state();
            let wanted = SleepSettings {
                mode,
                // The driver keeps the limit only while it paces frames; otherwise the
                // engine's own limiter does.
                minimum_interval_us: match mode {
                    LowLatencyMode::Off => 0,
                    LowLatencyMode::On | LowLatencyMode::Boost => state.minimum_interval_us,
                },
            };
            if state.applied == Some(wanted) {
                return;
            }
            wanted
        };
        let set = backend.set_sleep_mode(wanted);
        let mut state = self.state();
        match set {
            Ok(()) => {
                tracing::info!(
                    mode = wanted.mode.name(),
                    minimum_interval_us = wanted.minimum_interval_us,
                    "low latency mode"
                );
                state.applied = Some(wanted);
                state.failed = false;
            }
            Err(error) if !state.failed => {
                state.failed = true;
                tracing::warn!(%error, "the driver refused the low latency mode");
            }
            Err(_) => {}
        }
    }

    /// Waits where the driver says the next frame should start: after a frame is presented
    /// and before the next reads its input. Tells the driver first of a mode or a limit that
    /// changed. Returns how long it waited; nothing, at once, where there is no mode.
    ///
    /// Called once a frame whatever the mode asked for, as NVIDIA asks: with the mode off
    /// the driver has no reason to wait unless its own control panel gives it one.
    pub fn sleep(&self) -> Duration {
        let Some(backend) = self.driver() else {
            return Duration::ZERO;
        };
        self.apply(backend);
        let began = ackee_core::profile::now();
        let slept = {
            ackee_core::profile_scope!("low latency sleep");
            backend.sleep()
        };
        let waited = ackee_core::profile::now().saturating_sub(began);
        let read_report = {
            let mut state = self.state();
            if let Err(error) = slept
                && !state.failed
            {
                state.failed = true;
                tracing::warn!(%error, "the driver's low latency sleep failed");
            }
            state.report.sleep_ms = (waited.as_secs_f64() * 1000.0) as f32;
            state.sleeps += 1;
            state.sleeps >= Self::REPORT_EVERY
        };
        if read_report {
            self.read_driver_report();
        }
        waited
    }

    /// Reads the driver's report now, rather than when [`LowLatency::sleep`] next would.
    pub fn read_driver_report(&self) {
        let Some(backend) = self.driver() else {
            return;
        };
        let driver = DriverLatency::of(&backend.timings());
        let mut state = self.state();
        state.sleeps = 0;
        state.report.driver = driver;
    }

    /// The driver's report frame by frame, oldest first; empty where there is no mode.
    pub fn driver_timings(&self) -> Vec<FrameTimings> {
        self.backend
            .as_ref()
            .map_or_else(|_| Vec::new(), |backend| backend.timings())
    }

    /// The latest latency figures.
    pub fn report(&self) -> LatencyReport {
        self.state().report
    }

    /// The engine's own measure frame by frame: the input-to-present times of the last
    /// [`LowLatency::HISTORY`] frames in milliseconds, unsmoothed, oldest first. For a run's
    /// own statistics; a game reads [`LowLatency::report`].
    pub fn input_to_present_history(&self) -> Vec<f32> {
        self.state().history.iter().copied().collect()
    }

    /// Runs `configure`, which configures the window's surface again, with no call into the
    /// driver's mode under way on any thread, and has the mode take up the new swapchain.
    pub(crate) fn reconfigure(&self, mut configure: impl FnMut()) {
        match &self.backend {
            Ok(backend) => {
                backend.reconfigure(&mut configure);
                // A swapchain made again has no mode until it is told.
                self.state().applied = None;
            }
            Err(_) => configure(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Call, FakeLatency};
    use super::*;

    fn fake() -> (Arc<LowLatency>, Arc<FakeLatency>) {
        let fake = Arc::new(FakeLatency::default());
        (LowLatency::with_backend(Box::new(Arc::clone(&fake))), fake)
    }

    #[test]
    fn modes_have_numbers_and_names() {
        for (index, mode) in LowLatencyMode::ALL.into_iter().enumerate() {
            assert_eq!(mode.index() as usize, index);
            assert_eq!(LowLatencyMode::from_index(index as f32), Some(mode));
            assert_eq!(LowLatencyMode::named(mode.name()), Some(mode));
        }
        assert_eq!(LowLatencyMode::default(), LowLatencyMode::Off);
        for refused in [-1.0, 3.0, 0.5, f32::NAN, f32::INFINITY] {
            assert_eq!(LowLatencyMode::from_index(refused), None, "{refused}");
        }
        assert_eq!(LowLatencyMode::named("ultra"), None);
        assert_eq!(LatencyTechnology::NvidiaReflex.name(), "NVIDIA Reflex");
        assert_eq!(LatencyTechnology::NvidiaReflex.index(), 1);
    }

    /// The driver is told of a mode or a limit when it changes and not again, and keeps the
    /// engine's limit only while it paces frames.
    #[test]
    fn the_driver_is_told_of_a_mode_when_it_changes() {
        let (latency, fake) = fake();
        assert_eq!(latency.availability(), Ok(LatencyTechnology::NvidiaReflex));
        assert!(!latency.paces_frames(), "off by default");
        assert_eq!(latency.applied(), None);

        // Off, with a limit the engine keeps itself: the driver hears of no limit.
        latency.set_minimum_interval(Some(Duration::from_micros(16_667)));
        latency.sleep();
        let off = SleepSettings::default();
        assert_eq!(latency.applied(), Some(off));
        latency.sleep();
        latency.sleep();
        assert_eq!(fake.modes(), vec![off], "told once");
        assert_eq!(fake.sleeps(), 3, "the sleep is called whatever the mode");

        latency.set_mode(LowLatencyMode::On);
        assert!(latency.paces_frames());
        latency.sleep();
        let on = SleepSettings {
            mode: LowLatencyMode::On,
            minimum_interval_us: 16_667,
        };
        assert_eq!(fake.modes(), vec![off, on]);

        // A new limit, then none, then boost.
        latency.set_minimum_interval(Some(Duration::from_millis(10)));
        latency.sleep();
        latency.set_minimum_interval(None);
        latency.sleep();
        latency.set_mode(LowLatencyMode::Boost);
        latency.sleep();
        latency.sleep();
        let told = fake.modes();
        assert_eq!(told.len(), 5);
        assert_eq!(told[2].minimum_interval_us, 10_000);
        assert_eq!(
            told[3],
            SleepSettings {
                mode: LowLatencyMode::On,
                minimum_interval_us: 0
            }
        );
        assert_eq!(told[4].mode, LowLatencyMode::Boost);

        // A swapchain made again is told again.
        let mut configured = 0;
        latency.reconfigure(|| configured += 1);
        assert_eq!(configured, 1);
        latency.sleep();
        assert_eq!(fake.modes().len(), 6);
        assert_eq!(fake.modes()[5], told[4]);
    }

    /// A refusal is not an error: the mode stays asked for and the driver is asked again.
    #[test]
    fn a_driver_that_refuses_is_asked_again() {
        let (latency, fake) = fake();
        fake.refuse_modes(true);
        latency.set_mode(LowLatencyMode::On);
        latency.sleep();
        latency.sleep();
        assert_eq!(latency.applied(), None);
        assert_eq!(latency.mode(), LowLatencyMode::On);
        fake.refuse_modes(false);
        latency.sleep();
        assert_eq!(
            latency.applied().map(|applied| applied.mode),
            Some(LowLatencyMode::On)
        );
    }

    /// Frames are numbered from 1 on the main thread, each begins with its simulation's start,
    /// and a marker for frame 0 goes nowhere.
    #[test]
    fn markers_carry_their_frames_number_in_order() {
        let (latency, fake) = fake();
        assert_eq!(latency.current_frame(), 0);
        latency.mark(LatencyMarker::RenderSubmitStart, 0);
        latency.end_simulation();
        assert!(fake.calls().is_empty(), "no frame was begun");

        let mut expected = Vec::new();
        for frame in 1..=3u64 {
            latency.sleep();
            expected.push(Call::Sleep);
            assert_eq!(latency.begin_frame(), frame);
            assert_eq!(latency.current_frame(), frame);
            latency.mark(LatencyMarker::InputSample, frame);
            latency.end_simulation();
            // A second view drawn in the same frame ends no second simulation.
            latency.end_simulation();
            for marker in [
                LatencyMarker::RenderSubmitStart,
                LatencyMarker::RenderSubmitEnd,
                LatencyMarker::PresentStart,
                LatencyMarker::PresentEnd,
            ] {
                latency.mark(marker, frame);
            }
            expected.extend(
                [
                    LatencyMarker::SimulationStart,
                    LatencyMarker::InputSample,
                    LatencyMarker::SimulationEnd,
                    LatencyMarker::RenderSubmitStart,
                    LatencyMarker::RenderSubmitEnd,
                    LatencyMarker::PresentStart,
                    LatencyMarker::PresentEnd,
                ]
                .map(|marker| Call::Marker(marker, frame)),
            );
        }
        let calls: Vec<Call> = fake
            .calls()
            .into_iter()
            .filter(|call| !matches!(call, Call::Mode(_)))
            .collect();
        assert_eq!(calls, expected);
    }

    /// The render thread's markers name the frame they were handed, not the one the main
    /// thread has moved on to.
    #[test]
    fn a_frame_keeps_its_number_across_threads() {
        let (latency, fake) = fake();
        let first = latency.begin_frame();
        latency.mark(LatencyMarker::InputSample, first);
        latency.end_simulation();
        // The main thread is a frame ahead while the render thread presents the first.
        let second = latency.begin_frame();
        let render = std::thread::spawn({
            let latency = Arc::clone(&latency);
            move || {
                latency.mark(LatencyMarker::RenderSubmitStart, first);
                latency.mark(LatencyMarker::RenderSubmitEnd, first);
                latency.mark(LatencyMarker::GeneratedPresentStart, first);
                latency.mark(LatencyMarker::GeneratedPresentEnd, first);
                latency.mark(LatencyMarker::PresentStart, first);
                latency.mark(LatencyMarker::PresentEnd, first);
            }
        });
        render.join().unwrap();
        latency.end_simulation();
        assert_eq!((first, second), (1, 2));
        let of = |frame: u64| -> Vec<LatencyMarker> {
            fake.calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Marker(marker, at) if at == frame => Some(marker),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(of(1).len(), 9);
        assert_eq!(of(1)[0], LatencyMarker::SimulationStart);
        assert_eq!(
            of(2),
            vec![LatencyMarker::SimulationStart, LatencyMarker::SimulationEnd]
        );
        // The engine's own measure is of the frame presented.
        let report = latency.report();
        assert_eq!(report.frame, 1);
        assert!(report.input_to_present_ms >= 0.0);
    }

    /// The engine's measure runs from a frame's input to its real present, generated frames
    /// left out, with no driver at all.
    #[test]
    fn the_engines_measure_needs_no_driver() {
        let latency = LowLatency::unavailable(Unavailable::NoWindow);
        assert_eq!(latency.availability(), Err(&Unavailable::NoWindow));
        assert!(!latency.available() && !latency.paces_frames());
        latency.set_mode(LowLatencyMode::Boost);
        assert_eq!(latency.mode(), LowLatencyMode::Boost, "kept");
        assert!(!latency.paces_frames(), "and without effect");
        assert_eq!(latency.sleep(), Duration::ZERO);
        assert_eq!(latency.report(), LatencyReport::default());

        let frame = latency.begin_frame();
        latency.mark(LatencyMarker::InputSample, frame);
        std::thread::sleep(Duration::from_millis(4));
        latency.mark(LatencyMarker::GeneratedPresentEnd, frame);
        assert_eq!(
            latency.report().frame,
            0,
            "a generated frame is not the frame"
        );
        latency.mark(LatencyMarker::PresentEnd, frame);
        let report = latency.report();
        assert_eq!(report.frame, 1);
        assert!(
            (4.0..500.0).contains(&report.input_to_present_ms),
            "{} ms",
            report.input_to_present_ms
        );
        assert_eq!(report.driver, None);
        // A present of a frame whose input was never read measures nothing.
        latency.mark(LatencyMarker::PresentEnd, 77);
        assert_eq!(latency.report().frame, 1);
        let history = latency.input_to_present_history();
        assert_eq!(history.len(), 1);
        assert!((history[0] - report.input_to_present_ms).abs() < 1e-3);
    }

    /// A held mode sends the driver nothing and waits on nothing, and takes up where it was
    /// when it is let go.
    #[test]
    fn a_held_mode_leaves_the_driver_alone() {
        let (latency, fake) = fake();
        latency.set_mode(LowLatencyMode::On);
        latency.hold(true);
        assert!(latency.available() && !latency.paces_frames());
        assert_eq!(latency.sleep(), Duration::ZERO);
        let frame = latency.begin_frame();
        latency.mark(LatencyMarker::InputSample, frame);
        latency.end_simulation();
        latency.mark(LatencyMarker::PresentEnd, frame);
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
        assert_eq!(
            latency.report().frame,
            1,
            "the engine's own measure goes on"
        );
        latency.hold(false);
        assert!(latency.paces_frames());
        latency.sleep();
        assert_eq!(fake.modes().len(), 1);
    }

    #[test]
    fn every_reason_reads_as_a_sentence() {
        let reasons = [
            Unavailable::NotAskedFor,
            Unavailable::NoWindow,
            Unavailable::Backend("the Gl backend has no low latency mode".into()),
            Unavailable::Vendor("the GPU is not an NVIDIA GPU".into()),
            Unavailable::Driver("the driver does not offer VK_NV_low_latency2".into()),
        ];
        for reason in reasons {
            let text = reason.to_string();
            assert!(text.len() > 10 && !text.ends_with('.'), "{text}");
        }
    }

    /// The driver's report is read every so many sleeps, and the figures are the means of the
    /// frames it timed whole.
    #[test]
    fn the_report_is_the_mean_of_whole_frames() {
        let frame = |frame: u64, base: u64, gpu: u64| FrameTimings {
            frame,
            input_sample: base + 50,
            simulation_start: base,
            simulation_end: base + 2_000,
            render_submit_start: base + 2_000,
            render_submit_end: base + 5_000,
            present_start: base + 5_000,
            present_end: base + 5_500,
            driver_start: base + 2_100,
            driver_end: base + 5_600,
            os_render_queue_start: base + 2_200,
            os_render_queue_end: base + 6_000,
            gpu_render_start: base + 2_300,
            gpu_render_end: base + gpu,
        };
        let whole = [frame(7, 1_000_000, 9_000), frame(8, 1_016_000, 11_000)];
        assert!(whole.iter().all(FrameTimings::complete));
        // A frame the driver has not finished, and one whose times run backwards.
        let unfinished = FrameTimings {
            gpu_render_end: 0,
            ..frame(9, 1_032_000, 9_000)
        };
        let backwards = FrameTimings {
            simulation_end: 5,
            ..frame(10, 1_048_000, 9_000)
        };
        assert!(!unfinished.complete() && !backwards.complete());
        assert!(!FrameTimings::default().complete());
        assert_eq!(DriverLatency::of(&[unfinished, backwards]), None);

        let driver = DriverLatency::of(&[whole[0], unfinished, whole[1], backwards]).unwrap();
        assert_eq!((driver.frames, driver.frame), (2, 8));
        let close = |value: f32, expected: f32| (value - expected).abs() < 1e-3;
        assert!(close(driver.total_ms, 10.0), "{}", driver.total_ms);
        assert!(close(driver.game_ms, 5.6));
        assert!(close(driver.render_ms, 7.8));
        assert!(close(driver.simulation_ms, 2.0));
        assert!(close(driver.render_submit_ms, 3.0));
        assert!(close(driver.present_ms, 0.5));
        assert!(close(driver.driver_ms, 3.5));
        assert!(close(driver.os_render_queue_ms, 3.8));
        assert!(close(driver.gpu_render_ms, 7.7));

        let (latency, fake) = fake();
        fake.set_timings(whole.to_vec());
        assert_eq!(latency.report().driver, None, "not read yet");
        for _ in 0..LowLatency::REPORT_EVERY - 1 {
            latency.sleep();
        }
        assert_eq!(latency.report().driver, None);
        latency.sleep();
        assert_eq!(latency.report().driver, Some(driver));
        assert_eq!(latency.driver_timings(), whole.to_vec());
        fake.set_timings(Vec::new());
        latency.read_driver_report();
        assert_eq!(latency.report().driver, None);
    }
}
