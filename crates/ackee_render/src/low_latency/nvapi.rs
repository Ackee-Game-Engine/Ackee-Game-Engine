//! NVIDIA Reflex on D3D12: NVAPI's entry points in `nvapi64.dll`, which the display driver
//! installs in the system directory ([ADR 0126](../../../../docs/adr/0126-nvidia-reflex.md)).
//!
//! NVIDIA's static library (`nvapi64.lib`) does one thing for each function: it loads
//! `nvapi64.dll`, asks its one export `nvapi_QueryInterface` for the function with a numeric
//! id, and calls what comes back. This does the same, so nothing of the NVAPI SDK is linked or
//! shipped. The library is loaded by its full path in the system directory, never by name, so
//! a file of that name beside the game is not loaded in its place.
//!
//! The ids, the parameter structures, their version numbers and the marker numbers below are
//! transcribed from NVIDIA's `nvapi.h`, `nvapi_lite_common.h` and `nvapi_interface.h`
//! (<https://github.com/NVIDIA/nvapi>), which are under the MIT licence:
//! Copyright (c) 2019-2026 NVIDIA CORPORATION & AFFILIATES. All rights reserved. The licence
//! text is `licenses/components/NVAPI.txt`. The layout tests at the end of this file hold every
//! structure to the size and offsets the header's declarations give under its `#pragma
//! pack(push, 8)`.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::Interface as _;

use super::{
    DriverStatus, FrameTimings, LatencyBackend, LatencyMarker, LatencyTechnology, LowLatencyMode,
    SleepSettings, Unavailable,
};

type Dx12 = wgpu::hal::api::Dx12;

/// `NvAPI_Status`: `NVAPI_OK`.
const NVAPI_OK: i32 = 0;

/// `nvapi_interface.h`'s ids for the functions used here.
mod id {
    pub const INITIALIZE: u32 = 0x0150_e828;
    pub const GET_ERROR_MESSAGE: u32 = 0x6c2d_048c;
    pub const D3D_SET_SLEEP_MODE: u32 = 0xac1c_a9e0;
    pub const D3D_GET_SLEEP_STATUS: u32 = 0xaef9_6ca1;
    pub const D3D_SLEEP: u32 = 0x852c_d1d2;
    pub const D3D_SET_LATENCY_MARKER: u32 = 0xd998_4c05;
    pub const D3D_GET_LATENCY: u32 = 0x1a58_7f9c;
}

/// `MAKE_NVAPI_VERSION(type, version)`: the structure's size, and its version above it.
const fn version<T>(version: u32) -> u32 {
    size_of::<T>() as u32 | (version << 16)
}

/// `NV_SET_SLEEP_MODE_PARAMS_V1`. `NvBool` is a byte.
#[repr(C)]
#[derive(Clone, Copy)]
struct SetSleepModeParams {
    version: u32,
    low_latency_mode: u8,
    low_latency_boost: u8,
    minimum_interval_us: u32,
    use_markers_to_optimize: u8,
    use_min_queue_time: u8,
    reserved: [u8; 30],
}

/// `NV_GET_SLEEP_STATUS_PARAMS_V1`.
#[repr(C)]
#[derive(Clone, Copy)]
struct GetSleepStatusParams {
    version: u32,
    low_latency_mode: u8,
    fullscreen_vrr: u8,
    control_panel_vsync_on: u8,
    sleep_interval_us: u32,
    use_game_sleep: u8,
    fullscreen_iflip: u8,
    frame_generation_multiplier: u8,
    dynamic_frame_generation_control: u8,
    dynamic_frame_generation_target_us: u32,
    reserved: [u8; 114],
}

/// `NV_LATENCY_MARKER_PARAMS_V1`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LatencyMarkerParams {
    version: u32,
    frame_id: u64,
    marker_type: i32,
    reserved0: u64,
    reserved: [u8; 56],
}

/// `NV_LATENCY_RESULT_PARAMS_V1::FrameReport`.
#[repr(C)]
#[derive(Clone, Copy)]
struct FrameReport {
    frame_id: u64,
    input_sample_time: u64,
    sim_start_time: u64,
    sim_end_time: u64,
    render_submit_start_time: u64,
    render_submit_end_time: u64,
    present_start_time: u64,
    present_end_time: u64,
    driver_start_time: u64,
    driver_end_time: u64,
    os_render_queue_start_time: u64,
    os_render_queue_end_time: u64,
    gpu_render_start_time: u64,
    gpu_render_end_time: u64,
    gpu_active_render_time_us: u32,
    gpu_frame_time_us: u32,
    camera_constructed_time: u64,
    cross_adapter_copy_time_us: u32,
    ai_frame_time_us: u32,
    reserved: [u8; 104],
}

/// Frames in `NV_LATENCY_RESULT_PARAMS_V1`.
const REPORT_FRAMES: usize = 64;

/// `NV_LATENCY_RESULT_PARAMS_V1`: the newest finished frame is the last.
#[repr(C)]
#[derive(Clone, Copy)]
struct LatencyResultParams {
    version: u32,
    frame_report: [FrameReport; REPORT_FRAMES],
    reserved: [u8; 32],
}

/// `NV_LATENCY_MARKER_TYPE`. The numbers differ from Vulkan's from 8 on, where NVAPI has
/// `PC_LATENCY_PING`.
///
/// A generated frame's present is NVAPI's out-of-band present, sent through the same
/// `NvAPI_D3D_SetLatencyMarker` as every other marker, which the driver takes (checked on driver
/// 617.14). NVAPI has a second call for such markers, `NvAPI_D3D12_SetAsyncFrameMarker`, which
/// takes a command queue: it is for a queue the driver was told runs out of band from the
/// game's frames, as a frame generation pacer's own queue does, and on the one queue wgpu has
/// the driver refuses it (`NVAPI_ERROR`). The engine has no such queue, so it does not use it.
fn marker_type(marker: LatencyMarker) -> i32 {
    match marker {
        LatencyMarker::SimulationStart => 0,
        LatencyMarker::SimulationEnd => 1,
        LatencyMarker::RenderSubmitStart => 2,
        LatencyMarker::RenderSubmitEnd => 3,
        LatencyMarker::PresentStart => 4,
        LatencyMarker::PresentEnd => 5,
        LatencyMarker::InputSample => 6,
        LatencyMarker::TriggerFlash => 7,
        LatencyMarker::GeneratedPresentStart => 11,
        LatencyMarker::GeneratedPresentEnd => 12,
    }
}

type Status = i32;
type QueryInterface = unsafe extern "C" fn(id: u32) -> *mut c_void;

/// The functions looked up from the library, which stays loaded for the life of the process.
struct Api {
    _library: libloading::Library,
    get_error_message: Option<unsafe extern "C" fn(Status, *mut [u8; 64]) -> Status>,
    set_sleep_mode: unsafe extern "C" fn(*mut c_void, *mut SetSleepModeParams) -> Status,
    get_sleep_status: unsafe extern "C" fn(*mut c_void, *mut GetSleepStatusParams) -> Status,
    sleep: unsafe extern "C" fn(*mut c_void) -> Status,
    set_latency_marker: unsafe extern "C" fn(*mut c_void, *mut LatencyMarkerParams) -> Status,
    get_latency: unsafe extern "C" fn(*mut c_void, *mut LatencyResultParams) -> Status,
}

/// The function `nvapi_QueryInterface` gives for `id`, as the function pointer type `F`.
///
/// # Safety
/// `F` must be the `extern "C"` function pointer type NVAPI declares for `id`.
unsafe fn entry<F: Copy>(query: QueryInterface, id: u32) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: `query` is the library's own lookup, which answers null for an id it does not
    // have; a non-null answer is the function the id names, which the caller says is an `F`.
    unsafe {
        let pointer = query(id);
        (!pointer.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, F>(&pointer))
    }
}

impl Api {
    /// The system directory's `nvapi64.dll`.
    fn path() -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        std::path::Path::new(&root)
            .join("System32")
            .join("nvapi64.dll")
    }

    fn load() -> Result<Self, String> {
        let path = Self::path();
        // SAFETY: the library is NVIDIA's own, installed by the display driver in the system
        // directory and loaded by its full path; its initialisation is what NVAPI's static
        // library runs too.
        let library = unsafe { libloading::Library::new(&path) }.map_err(|error| {
            format!(
                "{} did not load (it comes with NVIDIA's display driver): {error}",
                path.display()
            )
        })?;
        // SAFETY: `nvapi_QueryInterface` is the library's one documented export, with this
        // signature.
        let query: QueryInterface = *unsafe { library.get(b"nvapi_QueryInterface\0") }
            .map_err(|error| format!("nvapi64.dll has no nvapi_QueryInterface: {error}"))?;
        let missing = |name: &str| format!("the installed NVAPI has no {name}: update the driver");
        // SAFETY: each id is looked up as the function type `nvapi.h` declares for it.
        let api = unsafe {
            let initialize: unsafe extern "C" fn() -> Status =
                entry(query, id::INITIALIZE).ok_or_else(|| missing("NvAPI_Initialize"))?;
            let status = initialize();
            if status != NVAPI_OK {
                return Err(format!(
                    "NvAPI_Initialize failed with {status} (no NVIDIA driver is running?)"
                ));
            }
            Self {
                get_error_message: entry(query, id::GET_ERROR_MESSAGE),
                set_sleep_mode: entry(query, id::D3D_SET_SLEEP_MODE)
                    .ok_or_else(|| missing("NvAPI_D3D_SetSleepMode"))?,
                get_sleep_status: entry(query, id::D3D_GET_SLEEP_STATUS)
                    .ok_or_else(|| missing("NvAPI_D3D_GetSleepStatus"))?,
                sleep: entry(query, id::D3D_SLEEP).ok_or_else(|| missing("NvAPI_D3D_Sleep"))?,
                set_latency_marker: entry(query, id::D3D_SET_LATENCY_MARKER)
                    .ok_or_else(|| missing("NvAPI_D3D_SetLatencyMarker"))?,
                get_latency: entry(query, id::D3D_GET_LATENCY)
                    .ok_or_else(|| missing("NvAPI_D3D_GetLatency"))?,
                _library: library,
            }
        };
        Ok(api)
    }

    /// The process's NVAPI, loaded and initialised the first time it is asked for.
    fn get() -> Result<&'static Self, String> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(Self::load).as_ref().map_err(Clone::clone)
    }

    /// `Ok` for `NVAPI_OK`, and NVAPI's own words for anything else.
    fn check(&self, call: &str, status: Status) -> Result<(), String> {
        if status == NVAPI_OK {
            return Ok(());
        }
        let mut text = [0u8; 64];
        let described = self.get_error_message.is_some_and(|describe| {
            // SAFETY: `NvAPI_GetErrorMessage` writes a NUL-terminated `NvAPI_ShortString`,
            // which is 64 bytes.
            unsafe { describe(status, &raw mut text) == NVAPI_OK }
        });
        let length = text.iter().position(|byte| *byte == 0).unwrap_or(0);
        match described && length > 0 {
            true => Err(format!(
                "{call}: {} ({status})",
                String::from_utf8_lossy(&text[..length])
            )),
            false => Err(format!("{call} failed with {status}")),
        }
    }
}

pub(crate) struct NvapiLowLatency {
    api: &'static Api,
    /// The device every call names, kept alive by this reference.
    device: ID3D12Device,
    /// Markers the driver answered with anything but `NVAPI_OK`, by their place in
    /// [`LatencyMarker::ALL`].
    rejected: [std::sync::atomic::AtomicU64; LatencyMarker::ALL.len()],
}

impl NvapiLowLatency {
    pub(crate) fn new(
        info: &wgpu::AdapterInfo,
        device: &wgpu::Device,
    ) -> Result<Self, Unavailable> {
        if info.vendor != super::vulkan::NVIDIA_VENDOR {
            return Err(Unavailable::Vendor(format!(
                "NVIDIA Reflex needs an NVIDIA GPU, and the window renders on {}",
                info.name
            )));
        }
        let not_d3d12 = || Unavailable::Backend("the device is not a D3D12 device".to_owned());
        let raw_device = {
            // SAFETY: the raw device is cloned (a COM reference) and used while it lives.
            let hal = unsafe { device.as_hal::<Dx12>() }.ok_or_else(not_d3d12)?;
            hal.raw_device().clone()
        };
        let api = Api::get().map_err(Unavailable::Driver)?;
        let backend = Self {
            api,
            device: raw_device,
            rejected: Default::default(),
        };
        // A driver that cannot answer for this device has no Reflex on it.
        backend.sleep_status().map_err(|error| {
            Unavailable::Driver(format!(
                "the driver has no low latency mode for this device: {error}"
            ))
        })?;
        Ok(backend)
    }

    fn sleep_status(&self) -> Result<GetSleepStatusParams, String> {
        let mut params = GetSleepStatusParams {
            version: version::<GetSleepStatusParams>(1),
            low_latency_mode: 0,
            fullscreen_vrr: 0,
            control_panel_vsync_on: 0,
            sleep_interval_us: 0,
            use_game_sleep: 0,
            fullscreen_iflip: 0,
            frame_generation_multiplier: 0,
            dynamic_frame_generation_control: 0,
            dynamic_frame_generation_target_us: 0,
            reserved: [0; 114],
        };
        // SAFETY: the device is a live `ID3D12Device`, which is the `IUnknown` NVAPI asks for,
        // and the structure is `NV_GET_SLEEP_STATUS_PARAMS_V1` with its version set.
        let status = unsafe { (self.api.get_sleep_status)(self.device.as_raw(), &raw mut params) };
        self.api.check("NvAPI_D3D_GetSleepStatus", status)?;
        Ok(params)
    }
}

impl NvapiLowLatency {
    /// Counts a marker the driver refused, and says so the first time for each kind.
    fn note(&self, marker: LatencyMarker, status: Status) {
        if status != NVAPI_OK
            && let Some(place) = LatencyMarker::ALL.iter().position(|kind| *kind == marker)
            && self.rejected[place].fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0
            && let Err(error) = self.api.check("the marker", status)
        {
            tracing::warn!(?marker, %error, "the driver refused a low latency marker");
        }
    }
}

impl LatencyBackend for NvapiLowLatency {
    fn technology(&self) -> LatencyTechnology {
        LatencyTechnology::NvidiaReflex
    }

    fn set_sleep_mode(&self, settings: SleepSettings) -> Result<(), String> {
        let on = settings.mode != LowLatencyMode::Off;
        let mut params = SetSleepModeParams {
            version: version::<SetSleepModeParams>(1),
            low_latency_mode: u8::from(on),
            low_latency_boost: u8::from(settings.mode == LowLatencyMode::Boost),
            minimum_interval_us: settings.minimum_interval_us,
            // The markers are placed where NVIDIA's guide puts them, so the driver may pace
            // by them.
            use_markers_to_optimize: u8::from(on),
            use_min_queue_time: 0,
            reserved: [0; 30],
        };
        // SAFETY: as `sleep_status`, with `NV_SET_SLEEP_MODE_PARAMS_V1`.
        let status = unsafe { (self.api.set_sleep_mode)(self.device.as_raw(), &raw mut params) };
        self.api.check("NvAPI_D3D_SetSleepMode", status)
    }

    fn sleep(&self) -> Result<(), String> {
        // SAFETY: as `sleep_status`; the call returns when the driver says to go on.
        let status = unsafe { (self.api.sleep)(self.device.as_raw()) };
        self.api.check("NvAPI_D3D_Sleep", status)
    }

    fn marker(&self, marker: LatencyMarker, frame: u64) {
        let mut params = LatencyMarkerParams {
            version: version::<LatencyMarkerParams>(1),
            frame_id: frame,
            marker_type: marker_type(marker),
            reserved0: 0,
            reserved: [0; 56],
        };
        // SAFETY: as `sleep_status`, with `NV_LATENCY_MARKER_PARAMS_V1`.
        let status =
            unsafe { (self.api.set_latency_marker)(self.device.as_raw(), &raw mut params) };
        self.note(marker, status);
    }

    fn rejected_markers(&self) -> Vec<(LatencyMarker, u64)> {
        LatencyMarker::ALL
            .into_iter()
            .zip(&self.rejected)
            .map(|(marker, count)| (marker, count.load(std::sync::atomic::Ordering::Relaxed)))
            .filter(|(_, count)| *count > 0)
            .collect()
    }

    fn timings(&self) -> Vec<FrameTimings> {
        // 15 KiB, so not on the stack of whichever thread asks.
        let mut params: Box<LatencyResultParams> = bytemuck::zeroed_box();
        params.version = version::<LatencyResultParams>(1);
        // SAFETY: as `sleep_status`, with `NV_LATENCY_RESULT_PARAMS_V1`, which the driver
        // fills with up to 64 frames.
        let status = unsafe { (self.api.get_latency)(self.device.as_raw(), &raw mut *params) };
        if status != NVAPI_OK {
            return Vec::new();
        }
        let mut frames: Vec<FrameTimings> = params
            .frame_report
            .iter()
            .map(|report| FrameTimings {
                frame: report.frame_id,
                input_sample: report.input_sample_time,
                simulation_start: report.sim_start_time,
                simulation_end: report.sim_end_time,
                render_submit_start: report.render_submit_start_time,
                render_submit_end: report.render_submit_end_time,
                present_start: report.present_start_time,
                present_end: report.present_end_time,
                driver_start: report.driver_start_time,
                driver_end: report.driver_end_time,
                os_render_queue_start: report.os_render_queue_start_time,
                os_render_queue_end: report.os_render_queue_end_time,
                gpu_render_start: report.gpu_render_start_time,
                gpu_render_end: report.gpu_render_end_time,
            })
            .filter(|frame| *frame != FrameTimings::default())
            .collect();
        frames.sort_by_key(|frame| frame.frame);
        frames
    }

    fn status(&self) -> Option<DriverStatus> {
        let status = self.sleep_status().ok()?;
        Some(DriverStatus {
            low_latency: status.low_latency_mode != 0,
            application_sleeps: status.use_game_sleep != 0,
            sleep_interval_us: status.sleep_interval_us,
        })
    }
}

// SAFETY: the structures are plain integers and byte arrays with no padding that is read, and
// all-zero is a valid value of each (it is what the driver is handed).
unsafe impl bytemuck::Zeroable for LatencyResultParams {}

// The layouts `nvapi.h` declares, under its `#pragma pack(push, 8)` (natural alignment).
const _: () = {
    assert!(size_of::<SetSleepModeParams>() == 44);
    assert!(offset_of!(SetSleepModeParams, low_latency_mode) == 4);
    assert!(offset_of!(SetSleepModeParams, low_latency_boost) == 5);
    assert!(offset_of!(SetSleepModeParams, minimum_interval_us) == 8);
    assert!(offset_of!(SetSleepModeParams, use_markers_to_optimize) == 12);
    assert!(offset_of!(SetSleepModeParams, use_min_queue_time) == 13);
    assert!(offset_of!(SetSleepModeParams, reserved) == 14);

    assert!(size_of::<GetSleepStatusParams>() == 136);
    assert!(offset_of!(GetSleepStatusParams, low_latency_mode) == 4);
    assert!(offset_of!(GetSleepStatusParams, fullscreen_vrr) == 5);
    assert!(offset_of!(GetSleepStatusParams, control_panel_vsync_on) == 6);
    assert!(offset_of!(GetSleepStatusParams, sleep_interval_us) == 8);
    assert!(offset_of!(GetSleepStatusParams, use_game_sleep) == 12);
    assert!(offset_of!(GetSleepStatusParams, fullscreen_iflip) == 13);
    assert!(offset_of!(GetSleepStatusParams, frame_generation_multiplier) == 14);
    assert!(offset_of!(GetSleepStatusParams, dynamic_frame_generation_control) == 15);
    assert!(offset_of!(GetSleepStatusParams, dynamic_frame_generation_target_us) == 16);
    assert!(offset_of!(GetSleepStatusParams, reserved) == 20);

    assert!(size_of::<LatencyMarkerParams>() == 88);
    assert!(offset_of!(LatencyMarkerParams, frame_id) == 8);
    assert!(offset_of!(LatencyMarkerParams, marker_type) == 16);
    assert!(offset_of!(LatencyMarkerParams, reserved0) == 24);
    assert!(offset_of!(LatencyMarkerParams, reserved) == 32);

    assert!(size_of::<FrameReport>() == 240);
    assert!(offset_of!(FrameReport, gpu_render_end_time) == 104);
    assert!(offset_of!(FrameReport, gpu_active_render_time_us) == 112);
    assert!(offset_of!(FrameReport, gpu_frame_time_us) == 116);
    assert!(offset_of!(FrameReport, camera_constructed_time) == 120);
    assert!(offset_of!(FrameReport, cross_adapter_copy_time_us) == 128);
    assert!(offset_of!(FrameReport, ai_frame_time_us) == 132);
    assert!(offset_of!(FrameReport, reserved) == 136);

    assert!(size_of::<LatencyResultParams>() == 15_400);
    assert!(offset_of!(LatencyResultParams, frame_report) == 8);
    assert!(offset_of!(LatencyResultParams, reserved) == 8 + 64 * 240);
};

#[cfg(test)]
mod tests {
    use super::*;

    /// `MAKE_NVAPI_VERSION`: the size in the low word, the version above it. The numbers are
    /// what the header's macros come to for each structure.
    #[test]
    fn versions_are_the_headers() {
        assert_eq!(version::<SetSleepModeParams>(1), 0x0001_002c);
        assert_eq!(version::<GetSleepStatusParams>(1), 0x0001_0088);
        assert_eq!(version::<LatencyMarkerParams>(1), 0x0001_0058);
        assert_eq!(version::<LatencyResultParams>(1), 0x0001_3c28);
    }

    /// NVAPI's marker numbers, which part ways with Vulkan's at 8.
    #[test]
    fn markers_have_nvapis_numbers() {
        let numbers = [
            (LatencyMarker::SimulationStart, 0),
            (LatencyMarker::SimulationEnd, 1),
            (LatencyMarker::RenderSubmitStart, 2),
            (LatencyMarker::RenderSubmitEnd, 3),
            (LatencyMarker::PresentStart, 4),
            (LatencyMarker::PresentEnd, 5),
            (LatencyMarker::InputSample, 6),
            (LatencyMarker::TriggerFlash, 7),
            (LatencyMarker::GeneratedPresentStart, 11),
            (LatencyMarker::GeneratedPresentEnd, 12),
        ];
        for (marker, number) in numbers {
            assert_eq!(marker_type(marker), number, "{marker:?}");
        }
    }

    #[test]
    fn the_library_is_the_system_directorys() {
        let path = Api::path();
        assert!(path.is_absolute(), "{}", path.display());
        assert!(path.ends_with("System32/nvapi64.dll") || path.ends_with(r"System32\nvapi64.dll"));
    }
}
