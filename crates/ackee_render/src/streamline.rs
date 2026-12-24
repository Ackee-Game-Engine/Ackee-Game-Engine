//! The renderer on NVIDIA Streamline (Phase 117a, [ADR 0149](../../../docs/adr/0149-nvidia-streamline.md)).
//!
//! Streamline carries DLSS, Ray Reconstruction, Frame Generation and Reflex. It has to run
//! before the graphics device it serves is made, so whether to use it is decided in
//! [`create_instance`], and it is used only where all of this holds:
//!
//! - the renderer was asked for DLSS or a low latency mode ([`crate::allow_dlss`],
//!   [`crate::allow_low_latency`]), which a window's is and a headless run, a capture, parity,
//!   the editor and a test that says nothing are not;
//! - `r.streamline` does not say `off`;
//! - the machine has an NVIDIA GPU, which DXGI is asked before anything of NVIDIA's is loaded;
//! - NVIDIA's files are where the engine looks for them, and signed;
//! - the GPU the renderer would pick runs DLSS or Reflex through it.
//!
//! Anywhere else the renderer is made as it is without Streamline, and the log says why.
//!
//! Streamline stops when the renderer it serves is dropped ([`Guard`]), so another renderer
//! can start it again. While it serves one, a second renderer is made without it.

#![expect(
    unsafe_code,
    reason = "DXGI's adapter list, and a window's swapchain let go of through wgpu-hal"
)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use ackee_streamline::{Feature, Streamline, sys};
use ackee_upscale::dlss::streamline as dlss;

use crate::low_latency::{
    DriverStatus, FrameTimings, LatencyBackend, LatencyMarker, LatencyTechnology, LowLatencyMode,
    SleepSettings,
};

/// Why the last renderer that wanted Streamline was made without it.
static WHY_NOT: Mutex<Option<String>> = Mutex::new(None);

/// Whether renderers made now may run on Streamline.
fn wanted() -> bool {
    (crate::dlss_device::dlss_asked_for() || crate::low_latency::asked_for())
        && !ackee_core::cvar::forced_off("r.streamline")
}

/// Whether the machine has an NVIDIA GPU, asked of DXGI.
fn has_nvidia_gpu() -> bool {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: plain DXGI calls with no caller pointers; the factory and adapters are released
    // as they go out of scope.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return false;
        };
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .any(|desc| desc.VendorId == ackee_upscale::dlss::NVIDIA_VENDOR)
    }
}

/// The features the engine drives.
const FEATURES: [Feature; 5] = Feature::ALL;

/// An instance whose devices go through Streamline, or `None` where the renderer is to be made
/// without it.
pub(crate) fn create_instance(descriptor: &wgpu::InstanceDescriptor) -> Option<wgpu::Instance> {
    if !wanted() {
        return None;
    }
    let because = |why: String| {
        *WHY_NOT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(why);
        None
    };
    if Streamline::current().is_some() {
        tracing::debug!("Streamline serves another renderer; this one is made without it");
        return because("NVIDIA Streamline serves another renderer".to_owned());
    }
    let without = |why: &dyn std::fmt::Display| {
        tracing::info!(reason = %why, "NVIDIA Streamline is not used");
        because(why.to_string())
    };
    if dlss::directory().is_none() {
        tracing::debug!("no NVIDIA Streamline beside the executable");
        return because(format!(
            "there is no NVIDIA Streamline ({}) beside the executable",
            ackee_streamline::INTERPOSER
        ));
    }
    if !has_nvidia_gpu() {
        return without(&"there is no NVIDIA GPU");
    }
    let instance = match dlss::create_instance(descriptor, &FEATURES) {
        Ok(instance) => instance,
        Err(error) => {
            stop();
            return without(&error);
        }
    };
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }));
    let usable = match &adapter {
        Ok(adapter) => dlss::supported(adapter, Feature::SuperResolution)
            .or_else(|_| dlss::supported(adapter, Feature::Reflex)),
        Err(error) => Err(ackee_upscale::UpscaleError::Unavailable(error.to_string())),
    };
    drop(adapter);
    if let Err(error) = usable {
        drop(instance);
        stop();
        return without(&error);
    }
    Some(instance)
}

/// Stops a Streamline that serves no device.
fn stop() {
    if let Some(streamline) = Streamline::current() {
        streamline.shut_down();
    }
}

/// Whether the next device is made from an instance of [`create_instance`]'s.
pub(crate) fn awaits_device() -> bool {
    Streamline::current().is_some() && !dlss::serves_any()
}

/// Whether `feature` runs on `adapter`, as Streamline says while it runs for a device made or
/// about to be; else why it does not run.
pub(crate) fn probe(
    adapter: &wgpu::Adapter,
    feature: Feature,
) -> Result<(), ackee_upscale::UpscaleError> {
    if Streamline::current().is_some() {
        return dlss::supported(adapter, feature);
    }
    let why = Streamline::given_up().or_else(|| {
        WHY_NOT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    });
    Err(ackee_upscale::UpscaleError::Unavailable(
        why.unwrap_or_else(|| "NVIDIA Streamline was not asked for (r.streamline)".to_owned()),
    ))
}

static SESSION: Mutex<Option<dlss::Session>> = Mutex::new(None);

/// Takes the device just made as the one Streamline serves.
pub(crate) fn adopt(device: &wgpu::Device) {
    if !awaits_device() {
        return;
    }
    // Frame generation's plugin stays out of the way until something is generated: with it
    // loaded, the window's swapchain is Streamline's and every frame is copied once more.
    if let Err(error) = ackee_upscale::dlss::sl_generation::load(false) {
        tracing::debug!(%error, "Frame Generation's plugin");
    }
    let session = dlss::adopt(device);
    if session.is_some() {
        for feature in FEATURES {
            if let Some(Ok((plugin, ngx))) =
                Streamline::current().map(|streamline| streamline.version(feature))
            {
                tracing::info!(
                    feature = feature.name(), %plugin, %ngx,
                    "Streamline"
                );
            }
        }
    }
    *SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = session;
}

/// Held by the renderer Streamline serves, as the last thing it lets go of: its window's
/// swapchain, its upscaler and its device's other holders are gone by then.
#[derive(Debug)]
pub(crate) struct Guard(());

impl Drop for Guard {
    fn drop(&mut self) {
        let session = SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        drop(session);
    }
}

/// The guard of the renderer on `device`, where Streamline serves it.
pub(crate) fn guard(device: &wgpu::Device) -> Option<Guard> {
    dlss::serving(device).map(|_| Guard(()))
}

/// Whether Streamline serves `device`.
pub(crate) fn serves(device: &wgpu::Device) -> bool {
    dlss::serving(device).is_some()
}

/// Lets go of the window's swapchain altogether, so that configuring the surface again makes a
/// new one: configuring alone resizes a D3D12 swapchain and keeps it, and frame generation's
/// plugin stands behind a swapchain only from when it is made. Nothing may hold an image of
/// the window's, and nothing of the frames' may still be running.
pub(crate) fn discard_swapchain(device: &wgpu::Device, surface: &wgpu::Surface<'_>) {
    use wgpu::hal::Surface as _;
    use wgpu::hal::api::{Dx12, Vulkan};
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    macro_rules! discard {
        ($api:ty) => {
            // SAFETY: the device is idle after the poll and no image of the surface's is held
            // (the callers do this between frames); the surface is configured again before it
            // is next used.
            unsafe {
                if let (Some(surface), Some(device)) =
                    (surface.as_hal::<$api>(), device.as_hal::<$api>())
                {
                    surface.unconfigure(&device);
                }
            }
        };
    }
    discard!(Vulkan);
    discard!(Dx12);
}

/// NVIDIA Reflex through Streamline's plugin and its latency markers.
#[derive(Debug)]
pub(crate) struct StreamlineLowLatency {
    streamline: &'static Streamline,
    /// The newest frame begun: the sleep is the next one's.
    begun: AtomicU64,
}

impl StreamlineLowLatency {
    /// For the window on `device`, where Streamline serves it and Reflex runs.
    pub(crate) fn new(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Result<Self, String> {
        let streamline =
            dlss::serving(device).ok_or_else(|| "Streamline does not serve it".to_owned())?;
        dlss::supported(adapter, Feature::Reflex).map_err(|error| crate::caps::why(&error))?;
        let state = streamline
            .reflex_state()
            .map_err(|error| error.to_string())?;
        if !state.low_latency_available {
            return Err("the driver offers no low latency mode here".to_owned());
        }
        Ok(Self {
            streamline,
            begun: AtomicU64::new(0),
        })
    }
}

/// Streamline's number for a marker; `None` for those it sends itself or no longer takes.
fn marker_number(marker: LatencyMarker) -> Option<sys::Marker> {
    Some(match marker {
        LatencyMarker::SimulationStart => sys::MARKER_SIMULATION_START,
        LatencyMarker::SimulationEnd => sys::MARKER_SIMULATION_END,
        LatencyMarker::RenderSubmitStart => sys::MARKER_RENDER_SUBMIT_START,
        LatencyMarker::RenderSubmitEnd => sys::MARKER_RENDER_SUBMIT_END,
        LatencyMarker::PresentStart => sys::MARKER_PRESENT_START,
        LatencyMarker::PresentEnd => sys::MARKER_PRESENT_END,
        LatencyMarker::TriggerFlash => sys::MARKER_TRIGGER_FLASH,
        LatencyMarker::InputSample
        | LatencyMarker::GeneratedPresentStart
        | LatencyMarker::GeneratedPresentEnd => return None,
    })
}

impl LatencyBackend for StreamlineLowLatency {
    fn technology(&self) -> LatencyTechnology {
        LatencyTechnology::NvidiaReflex
    }

    fn interface(&self) -> &'static str {
        "Streamline"
    }

    fn set_sleep_mode(&self, settings: SleepSettings) -> Result<(), String> {
        use sys::Structure as _;
        if !self.streamline.is_running() {
            return Ok(());
        }
        self.streamline
            .reflex_set_options(&sys::ReflexOptions {
                header: sys::ReflexOptions::header(),
                mode: match settings.mode {
                    LowLatencyMode::Off => sys::REFLEX_OFF,
                    LowLatencyMode::On => sys::REFLEX_ON,
                    LowLatencyMode::Boost => sys::REFLEX_BOOST,
                },
                frame_limit_us: settings.minimum_interval_us,
                markers_to_optimize: false,
                virtual_key: 0,
                thread: 0,
            })
            .map_err(|error| error.to_string())
    }

    fn sleep(&self) -> Result<(), String> {
        if !self.streamline.is_running() {
            return Ok(());
        }
        let next = self.begun.load(Ordering::Acquire) + 1;
        self.streamline
            .token(next as u32)
            .and_then(|token| self.streamline.reflex_sleep(token))
            .map_err(|error| error.to_string())
    }

    fn marker(&self, marker: LatencyMarker, frame: u64) {
        if marker == LatencyMarker::SimulationStart {
            self.begun.store(frame, Ordering::Release);
        }
        let Some(number) = marker_number(marker) else {
            return;
        };
        if !self.streamline.is_running() {
            return;
        }
        if let Err(error) = self
            .streamline
            .token(frame as u32)
            .and_then(|token| self.streamline.marker(number, token))
        {
            tracing::debug!(%error, ?marker, frame, "a latency marker was refused");
        }
    }

    fn timings(&self) -> Vec<FrameTimings> {
        if !self.streamline.is_running() {
            return Vec::new();
        }
        let Ok(state) = self.streamline.reflex_state() else {
            return Vec::new();
        };
        if !state.report_available {
            return Vec::new();
        }
        let mut frames: Vec<FrameTimings> = state
            .reports
            .iter()
            .map(|report| FrameTimings {
                frame: report.frame,
                input_sample: report.input_sample,
                simulation_start: report.simulation_start,
                simulation_end: report.simulation_end,
                render_submit_start: report.render_submit_start,
                render_submit_end: report.render_submit_end,
                present_start: report.present_start,
                present_end: report.present_end,
                driver_start: report.driver_start,
                driver_end: report.driver_end,
                os_render_queue_start: report.os_render_queue_start,
                os_render_queue_end: report.os_render_queue_end,
                gpu_render_start: report.gpu_render_start,
                gpu_render_end: report.gpu_render_end,
            })
            .filter(|frame| *frame != FrameTimings::default())
            .collect();
        frames.sort_by_key(|frame| frame.frame);
        frames
    }

    fn status(&self) -> Option<DriverStatus> {
        None
    }

    fn generates_frames(&self) -> bool {
        self.streamline.is_running() && self.streamline.has(Feature::FrameGeneration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_marker_of_a_frames_own_has_a_number() {
        let numbers: Vec<_> = LatencyMarker::ALL
            .into_iter()
            .filter_map(marker_number)
            .collect();
        assert_eq!(numbers, [0, 1, 2, 3, 4, 5, 7]);
    }
}
