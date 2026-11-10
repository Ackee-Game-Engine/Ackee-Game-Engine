//! NVIDIA Reflex on Vulkan: the `VK_NV_low_latency2` extension, called through the `ash` the
//! renderer already builds ([ADR 0126](../../../../docs/adr/0126-nvidia-reflex.md)).
//!
//! The device must have been made with the extension ([`crate::vulkan_device`] adds it where
//! a low latency mode was asked for and the driver offers it) and the swapchain with the
//! extension's latency mode enabled, which the engine's patched wgpu-hal does for every
//! swapchain of such a device (`third_party/PATCHES.md`).
//!
//! Every call but the wait itself takes the swapchain, and wgpu makes a new one whenever the
//! surface is configured, on whichever thread draws. So the swapchain's handle is kept here
//! behind a lock that every call holds while the driver has the handle, and
//! [`LatencyBackend::reconfigure`] holds while wgpu replaces it: a marker from the main thread
//! never names a swapchain the render thread is destroying. The lock is not wgpu's own
//! (which a present holds for as long as it takes), so a marker never waits for a present.
//!
//! The sleep is a timeline semaphore the driver signals when the next frame should start:
//! `vkLatencySleepNV` under the lock, and the wait outside it.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ash::vk;

use super::{
    FrameTimings, LatencyBackend, LatencyMarker, LatencyTechnology, LowLatencyMode, SleepSettings,
    Unavailable,
};

type Vulkan = wgpu::hal::api::Vulkan;

/// NVIDIA's PCI vendor id.
pub(crate) const NVIDIA_VENDOR: u32 = 0x10DE;

/// The extension's name, for the device ([`crate::vulkan_device`]).
pub(crate) const EXTENSION: &std::ffi::CStr = ash::nv::low_latency2::NAME;

/// Frames a report holds at most, as NVAPI's does.
const REPORT_FRAMES: usize = 64;

/// Whether the adapter is an NVIDIA GPU on Vulkan whose driver offers the extension.
pub(crate) fn offered(adapter: &wgpu::Adapter) -> bool {
    let info = adapter.get_info();
    if info.backend != wgpu::Backend::Vulkan || info.vendor != NVIDIA_VENDOR {
        return false;
    }
    // SAFETY: the adapter is only read for its extension list, within this call.
    let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
        return false;
    };
    // SAFETY: the physical device belongs to the instance.
    let extensions = unsafe {
        hal.shared_instance()
            .raw_instance()
            .enumerate_device_extension_properties(hal.raw_physical_device())
    }
    .unwrap_or_default();
    extensions
        .iter()
        .any(|extension| extension.extension_name_as_c_str() == Ok(EXTENSION))
}

/// The swapchain's raw handle as wgpu has it now; `None` before the surface is configured.
fn raw_swapchain(surface: &wgpu::Surface<'static>) -> Option<vk::SwapchainKHR> {
    // SAFETY: the surface is only asked for its swapchain's handle, which is used under this
    // module's lock and replaced whenever the surface is configured again.
    let hal = unsafe { surface.as_hal::<Vulkan>() }?;
    hal.raw_native_swapchain()
}

pub(crate) struct VulkanLowLatency {
    /// Keeps the device, and with it the semaphore, alive.
    _device: wgpu::Device,
    surface: Arc<wgpu::Surface<'static>>,
    raw: ash::Device,
    functions: ash::nv::low_latency2::Device,
    /// The timeline semaphore the driver signals to end a sleep.
    semaphore: vk::Semaphore,
    /// The swapchain every call names, and the semaphore's last value: held across each
    /// driver call that takes the swapchain.
    chain: Mutex<Chain>,
    /// The least interval last set, for how long a sleep may reasonably take.
    interval_us: AtomicU32,
    /// A sleep the driver never ended: no more are tried.
    stuck: AtomicBool,
}

struct Chain {
    swapchain: Option<vk::SwapchainKHR>,
    value: u64,
}

impl VulkanLowLatency {
    pub(crate) fn new(
        info: &wgpu::AdapterInfo,
        device: &wgpu::Device,
        surface: &Arc<wgpu::Surface<'static>>,
    ) -> Result<Self, Unavailable> {
        if info.vendor != NVIDIA_VENDOR {
            return Err(Unavailable::Vendor(format!(
                "NVIDIA Reflex needs an NVIDIA GPU, and the window renders on {}",
                info.name
            )));
        }
        let (raw, functions) = {
            // SAFETY: the device is read for its raw handle and extension list; the handle is
            // used only while the `wgpu::Device` kept beside it lives.
            let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or_else(|| {
                Unavailable::Backend("the device is not a Vulkan device".to_owned())
            })?;
            if !hal.enabled_device_extensions().contains(&EXTENSION) {
                return Err(Unavailable::Driver(
                    "the Vulkan device was made without VK_NV_low_latency2: the driver does \
                     not offer it, or the device came from outside the renderer"
                        .to_owned(),
                ));
            }
            let raw = hal.raw_device().clone();
            let functions =
                ash::nv::low_latency2::Device::new(hal.shared_instance().raw_instance(), &raw);
            (raw, functions)
        };
        let mut kind = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let create = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
        // SAFETY: a timeline semaphore on a live device, which wgpu-hal makes with timeline
        // semaphores wherever the driver has them; destroyed in `drop`.
        let semaphore = unsafe { raw.create_semaphore(&create, None) }.map_err(|error| {
            Unavailable::Driver(format!(
                "no timeline semaphore for the low latency sleep: {error}"
            ))
        })?;
        Ok(Self {
            _device: device.clone(),
            surface: Arc::clone(surface),
            raw,
            functions,
            semaphore,
            chain: Mutex::new(Chain {
                swapchain: raw_swapchain(surface),
                value: 0,
            }),
            interval_us: AtomicU32::new(0),
            stuck: AtomicBool::new(false),
        })
    }

    fn chain(&self) -> MutexGuard<'_, Chain> {
        self.chain
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for VulkanLowLatency {
    fn drop(&mut self) {
        // SAFETY: the semaphore is this backend's own, no wait on it is under way (a sleep
        // borrows the backend), and the device is still alive.
        unsafe { self.raw.destroy_semaphore(self.semaphore, None) };
    }
}

/// The extension's name for a marker.
fn marker_type(marker: LatencyMarker) -> vk::LatencyMarkerNV {
    match marker {
        LatencyMarker::SimulationStart => vk::LatencyMarkerNV::SIMULATION_START,
        LatencyMarker::SimulationEnd => vk::LatencyMarkerNV::SIMULATION_END,
        LatencyMarker::RenderSubmitStart => vk::LatencyMarkerNV::RENDERSUBMIT_START,
        LatencyMarker::RenderSubmitEnd => vk::LatencyMarkerNV::RENDERSUBMIT_END,
        LatencyMarker::PresentStart => vk::LatencyMarkerNV::PRESENT_START,
        LatencyMarker::PresentEnd => vk::LatencyMarkerNV::PRESENT_END,
        LatencyMarker::InputSample => vk::LatencyMarkerNV::INPUT_SAMPLE,
        LatencyMarker::TriggerFlash => vk::LatencyMarkerNV::TRIGGER_FLASH,
        LatencyMarker::GeneratedPresentStart => vk::LatencyMarkerNV::OUT_OF_BAND_PRESENT_START,
        LatencyMarker::GeneratedPresentEnd => vk::LatencyMarkerNV::OUT_OF_BAND_PRESENT_END,
    }
}

impl LatencyBackend for VulkanLowLatency {
    fn technology(&self) -> LatencyTechnology {
        LatencyTechnology::NvidiaReflex
    }

    fn set_sleep_mode(&self, settings: SleepSettings) -> Result<(), String> {
        let info = vk::LatencySleepModeInfoNV::default()
            .low_latency_mode(settings.mode != LowLatencyMode::Off)
            .low_latency_boost(settings.mode == LowLatencyMode::Boost)
            .minimum_interval_us(settings.minimum_interval_us);
        let chain = self.chain();
        let Some(swapchain) = chain.swapchain else {
            return Err("the window has no swapchain yet".to_owned());
        };
        // SAFETY: the swapchain is the surface's current one, kept so by the lock held here;
        // it was made with the latency mode enabled on a device with the extension.
        unsafe {
            self.functions
                .set_latency_sleep_mode(swapchain, Some(&info))
        }
        .map_err(|error| format!("vkSetLatencySleepModeNV: {error}"))?;
        self.interval_us
            .store(settings.minimum_interval_us, Ordering::Relaxed);
        self.stuck.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn sleep(&self) -> Result<(), String> {
        if self.stuck.load(Ordering::Relaxed) {
            return Ok(());
        }
        let value = {
            let mut chain = self.chain();
            let Some(swapchain) = chain.swapchain else {
                return Ok(());
            };
            chain.value += 1;
            let info = vk::LatencySleepInfoNV::default()
                .signal_semaphore(self.semaphore)
                .value(chain.value);
            // SAFETY: as for the sleep mode; the semaphore is a timeline semaphore of this
            // device and `value` is past every value it was given before.
            unsafe { self.functions.latency_sleep(swapchain, &info) }
                .map_err(|error| format!("vkLatencySleepNV: {error}"))?;
            chain.value
        };
        // The wait is on the semaphore alone, so nothing holds the swapchain while it lasts.
        // The driver signals within the least interval; twice that and a quarter of a second
        // is a driver that is not going to.
        let interval = u64::from(self.interval_us.load(Ordering::Relaxed));
        let timeout_ns = (interval * 2 + 250_000) * 1_000;
        let semaphores = [self.semaphore];
        let values = [value];
        let wait = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: a wait on this backend's own semaphore, on a device with timeline
        // semaphores.
        match unsafe { self.raw.wait_semaphores(&wait, timeout_ns) } {
            Ok(()) => Ok(()),
            Err(vk::Result::TIMEOUT) => {
                self.stuck.store(true, Ordering::Relaxed);
                Err(format!(
                    "the driver did not end the low latency sleep within {} ms; it is not \
                     called again until the mode is next set",
                    timeout_ns / 1_000_000
                ))
            }
            Err(error) => Err(format!("vkWaitSemaphores: {error}")),
        }
    }

    fn marker(&self, marker: LatencyMarker, frame: u64) {
        let info = vk::SetLatencyMarkerInfoNV::default()
            .present_id(frame)
            .marker(marker_type(marker));
        let chain = self.chain();
        if let Some(swapchain) = chain.swapchain {
            // SAFETY: as for the sleep mode.
            unsafe { self.functions.set_latency_marker(swapchain, &info) };
        }
    }

    fn timings(&self) -> Vec<FrameTimings> {
        let chain = self.chain();
        let Some(swapchain) = chain.swapchain else {
            return Vec::new();
        };
        let mut count = vk::GetLatencyMarkerInfoNV::default();
        // SAFETY: as for the sleep mode; with no array the driver writes the count alone.
        unsafe { self.functions.get_latency_timings(swapchain, &mut count) };
        let wanted = (count.timing_count as usize).min(REPORT_FRAMES);
        if wanted == 0 {
            return Vec::new();
        }
        let mut reports = vec![vk::LatencyTimingsFrameReportNV::default(); wanted];
        let filled = {
            let mut info = vk::GetLatencyMarkerInfoNV::default().timings(&mut reports);
            // SAFETY: as above; the array holds `wanted` reports with their structure types
            // set, and the driver writes at most that many.
            unsafe { self.functions.get_latency_timings(swapchain, &mut info) };
            (info.timing_count as usize).min(wanted)
        };
        drop(chain);
        let mut frames: Vec<FrameTimings> = reports[..filled]
            .iter()
            .map(|report| FrameTimings {
                frame: report.present_id,
                input_sample: report.input_sample_time_us,
                simulation_start: report.sim_start_time_us,
                simulation_end: report.sim_end_time_us,
                render_submit_start: report.render_submit_start_time_us,
                render_submit_end: report.render_submit_end_time_us,
                present_start: report.present_start_time_us,
                present_end: report.present_end_time_us,
                driver_start: report.driver_start_time_us,
                driver_end: report.driver_end_time_us,
                os_render_queue_start: report.os_render_queue_start_time_us,
                os_render_queue_end: report.os_render_queue_end_time_us,
                gpu_render_start: report.gpu_render_start_time_us,
                gpu_render_end: report.gpu_render_end_time_us,
            })
            .filter(|frame| *frame != FrameTimings::default())
            .collect();
        frames.sort_by_key(|frame| frame.frame);
        frames
    }

    fn reconfigure(&self, configure: &mut dyn FnMut()) {
        let mut chain = self.chain();
        // Nothing names the old swapchain from here on: wgpu destroys it in `configure`.
        chain.swapchain = None;
        configure();
        chain.swapchain = raw_swapchain(&self.surface);
    }
}
