//! Streamline's C interface as Rust types: the structures its functions take, the ids they are
//! told apart by, and the functions' signatures.
//!
//! Written by hand from the interface Streamline 2.14 documents, as the engine's NVAPI types are
//! ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md)); nothing of NVIDIA's is copied into the
//! repository. Every structure begins with the same [`Header`], which carries a type id and a
//! version, so a library of another version can tell what it was given. The unit tests hold
//! each size and offset to what NVIDIA's own headers compile to with MSVC.

use std::ffi::{c_char, c_void};

/// The version of the interface these types describe, which `slInit` is given.
pub const SDK_VERSION: u64 = (2 << 48) | (14 << 32) | (16 << 16) | 0xfedc;

/// A value Streamline reads as "not provided".
pub const INVALID_FLOAT: f32 = f32::MAX;

/// A structure's type id.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

/// What every structure begins with.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub next: *mut c_void,
    pub kind: Guid,
    pub version: usize,
}

/// A structure Streamline is given or fills in.
pub trait Structure {
    const KIND: Guid;
    const VERSION: usize;
    /// The header a value of this type begins with.
    fn header() -> Header {
        Header {
            next: std::ptr::null_mut(),
            kind: Self::KIND,
            version: Self::VERSION,
        }
    }
}

macro_rules! structure {
    ($name:ident, $version:literal, ($a:literal, $b:literal, $c:literal, $d:expr)) => {
        impl Structure for $name {
            const KIND: Guid = Guid($a, $b, $c, $d);
            const VERSION: usize = $version;
        }
    };
}

/// A feature's id.
pub type Feature = u32;
pub const FEATURE_DLSS: Feature = 0;
pub const FEATURE_REFLEX: Feature = 3;
pub const FEATURE_PCL: Feature = 4;
pub const FEATURE_DLSS_G: Feature = 1000;
pub const FEATURE_DLSS_RR: Feature = 1001;

/// What a function returned: 0 is success.
pub type ResultCode = i32;

/// The name of a result code, as Streamline's documentation spells it.
pub fn result_name(code: ResultCode) -> &'static str {
    const NAMES: [&str; 40] = [
        "ok",
        "input or output error",
        "the display driver is too old",
        "Windows is too old",
        "hardware-accelerated GPU scheduling is off in Windows' graphics settings",
        "no device was made yet",
        "no graphics adapter in this machine supports it",
        "this graphics adapter does not support it",
        "no plugins were found",
        "a Vulkan call failed",
        "a DXGI call failed",
        "a Direct3D call failed",
        "NRD error",
        "an NVAPI call failed",
        "a Reflex call failed",
        "NGX failed",
        "a JSON file could not be read",
        "a proxy is missing",
        "a resource's state is missing",
        "the integration is invalid",
        "an input is missing",
        "it is not initialised",
        "a compute call failed",
        "slInit was not called",
        "an exception was caught",
        "a parameter is invalid",
        "the frame's constants are missing",
        "the frame's constants were set twice",
        "the graphics API is missing or invalid",
        "the common constants are missing",
        "the interface is not supported",
        "the feature's plugin is missing",
        "the feature is not supported",
        "the feature's hooks are missing",
        "the feature's plugin failed to load",
        "the feature's priority is wrong",
        "a feature it depends on is missing",
        "the feature manager is in an invalid state",
        "the state is invalid",
        "out of video memory",
    ];
    usize::try_from(code)
        .ok()
        .and_then(|index| NAMES.get(index))
        .copied()
        .unwrap_or("an unknown error")
}

/// Streamline's three-valued boolean.
pub type Tristate = i8;
pub const FALSE: Tristate = 0;
pub const TRUE: Tristate = 1;
pub const INVALID: Tristate = 2;

pub const LOG_DEFAULT: u32 = 1;
pub const LOG_VERBOSE: u32 = 2;

pub const API_D3D12: u32 = 1;
pub const API_VULKAN: u32 = 2;

pub const PREFERENCE_NO_STATE_TRACKING: u64 = 1 << 0;
pub const PREFERENCE_MANUAL_HOOKING: u64 = 1 << 2;
pub const PREFERENCE_ALLOW_OTA: u64 = 1 << 3;
pub const PREFERENCE_LOAD_DOWNLOADED: u64 = 1 << 6;
pub const PREFERENCE_FRAME_TAGS: u64 = 1 << 7;

pub type LogCallback = unsafe extern "C" fn(kind: u32, message: *const c_char);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Preferences {
    pub header: Header,
    pub show_console: bool,
    pub log_level: u32,
    pub plugin_paths: *const *const u16,
    pub plugin_path_count: u32,
    pub logs_path: *const u16,
    pub allocate: *const c_void,
    pub release: *const c_void,
    pub log: Option<LogCallback>,
    pub flags: u64,
    pub features: *const Feature,
    pub feature_count: u32,
    pub application_id: u32,
    pub engine: u32,
    pub engine_version: *const c_char,
    pub project_id: *const c_char,
    pub api: u32,
}
structure!(
    Preferences,
    1,
    (
        0x1ca10965,
        0xbf8e,
        0x432b,
        [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AdapterInfo {
    pub header: Header,
    pub luid: *const u8,
    pub luid_size: u32,
    pub vulkan_physical_device: *mut c_void,
}
structure!(
    AdapterInfo,
    1,
    (
        0x0677315f,
        0xa746,
        0x4492,
        [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ViewportHandle {
    pub header: Header,
    pub value: u32,
}
structure!(
    ViewportHandle,
    1,
    (
        0x171b6435,
        0x9b3c,
        0x4fc8,
        [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4]
    )
);

impl ViewportHandle {
    pub fn new(value: u32) -> Self {
        Self {
            header: Self::header(),
            value,
        }
    }
}

/// Which buffer a tag names.
pub type BufferType = u32;
pub const BUFFER_DEPTH: BufferType = 0;
pub const BUFFER_MOTION: BufferType = 1;
pub const BUFFER_HUDLESS: BufferType = 2;
pub const BUFFER_SCALING_INPUT: BufferType = 3;
pub const BUFFER_SCALING_OUTPUT: BufferType = 4;
pub const BUFFER_NORMALS: BufferType = 5;
pub const BUFFER_ROUGHNESS: BufferType = 6;
pub const BUFFER_ALBEDO: BufferType = 7;
pub const BUFFER_SPECULAR_ALBEDO: BufferType = 8;
pub const BUFFER_SPECULAR_MOTION: BufferType = 10;
pub const BUFFER_EXPOSURE: BufferType = 13;
pub const BUFFER_NORMAL_ROUGHNESS: BufferType = 14;
pub const BUFFER_UI_COLOUR_ALPHA: BufferType = 23;
pub const BUFFER_SPECULAR_HIT_DISTANCE: BufferType = 42;

pub const LIFECYCLE_ONLY_NOW: u32 = 0;
pub const LIFECYCLE_UNTIL_PRESENT: u32 = 1;
pub const LIFECYCLE_UNTIL_EVALUATE: u32 = 2;

/// A texture, as Streamline is told of it. The fields after `state` are Vulkan's.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Resource {
    pub header: Header,
    /// 0: a two-dimensional texture.
    pub kind: i8,
    pub native: *mut c_void,
    pub memory: *mut c_void,
    pub view: *mut c_void,
    /// `D3D12_RESOURCE_STATES` or `VkImageLayout`.
    pub state: u32,
    pub width: u32,
    pub height: u32,
    pub native_format: u32,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub gpu_address: u64,
    pub flags: u32,
    pub usage: u32,
    pub internal_flags: u16,
    pub reserved: u16,
}
structure!(
    Resource,
    1,
    (
        0x3a9d70cf,
        0x2418,
        0x4b72,
        [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub top: u32,
    pub left: u32,
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ResourceTag {
    pub header: Header,
    pub resource: *const Resource,
    pub buffer: BufferType,
    pub lifecycle: u32,
    pub extent: Extent,
}
structure!(
    ResourceTag,
    1,
    (
        0x4c6a5aad,
        0xb445,
        0x496c,
        [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53]
    )
);

/// A row-major matrix of the row-vector convention.
pub type Matrix = [[f32; 4]; 4];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Constants {
    pub header: Header,
    pub view_to_clip: Matrix,
    pub clip_to_view: Matrix,
    pub clip_to_lens_clip: Matrix,
    pub clip_to_previous_clip: Matrix,
    pub previous_clip_to_clip: Matrix,
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub pinhole_offset: [f32; 2],
    pub camera_position: [f32; 3],
    pub camera_up: [f32; 3],
    pub camera_right: [f32; 3],
    pub camera_forward: [f32; 3],
    pub near: f32,
    pub far: f32,
    pub vertical_fov: f32,
    pub aspect: f32,
    pub invalid_motion: f32,
    pub depth_inverted: Tristate,
    pub camera_motion_included: Tristate,
    pub motion_3d: Tristate,
    pub reset: Tristate,
    pub orthographic: Tristate,
    pub motion_dilated: Tristate,
    pub motion_jittered: Tristate,
    pub minimum_depth_separation: f32,
}
structure!(
    Constants,
    2,
    (
        0xdcd35ad7,
        0x4e4a,
        0x4bad,
        [0xa9, 0x0c, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FeatureVersion {
    pub header: Header,
    pub streamline: Version,
    pub ngx: Version,
}
structure!(
    FeatureVersion,
    1,
    (
        0x6d5b51f0,
        0x076b,
        0x486d,
        [0x99, 0x95, 0x5a, 0x56, 0x10, 0x43, 0xf5, 0xc1]
    )
);

pub const MODE_OFF: u32 = 0;
pub const MODE_PERFORMANCE: u32 = 1;
pub const MODE_BALANCED: u32 = 2;
pub const MODE_QUALITY: u32 = 3;
pub const MODE_ULTRA_PERFORMANCE: u32 = 4;
pub const MODE_DLAA: u32 = 6;

/// The render presets of a DLSS mode each, in the structures' order.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presets {
    pub dlaa: u32,
    pub quality: u32,
    pub balanced: u32,
    pub performance: u32,
    pub ultra_performance: u32,
    pub ultra_quality: u32,
}

impl Presets {
    /// `preset` in every mode.
    pub fn all(preset: u32) -> Self {
        Self {
            dlaa: preset,
            quality: preset,
            balanced: preset,
            performance: preset,
            ultra_performance: preset,
            ultra_quality: preset,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DlssOptions {
    pub header: Header,
    pub mode: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub sharpness: f32,
    pub pre_exposure: f32,
    pub exposure_scale: f32,
    pub hdr: Tristate,
    pub indicator_invert_x: Tristate,
    pub indicator_invert_y: Tristate,
    pub presets: Presets,
    pub auto_exposure: Tristate,
    pub alpha_upscaling: Tristate,
}
structure!(
    DlssOptions,
    3,
    (
        0x6ac826e4,
        0x4c61,
        0x4101,
        [0xa9, 0x2d, 0x63, 0x8d, 0x42, 0x10, 0x57, 0xb8]
    )
);

/// The render sizes a DLSS or Ray Reconstruction mode takes. The two features' structures differ
/// in their type id alone.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OptimalSettings {
    pub header: Header,
    pub render_width: u32,
    pub render_height: u32,
    pub sharpness: f32,
    pub min_width: u32,
    pub min_height: u32,
    pub max_width: u32,
    pub max_height: u32,
}
structure!(
    OptimalSettings,
    1,
    (
        0xef1d0957,
        0xfd58,
        0x4df7,
        [0xb5, 0x04, 0x8b, 0x69, 0xd8, 0xaa, 0x6b, 0x76]
    )
);

impl OptimalSettings {
    /// Ray Reconstruction's type id for the same structure.
    pub const RAY_RECONSTRUCTION: Guid = Guid(
        0xfbd0c637,
        0xa28f,
        0x41f2,
        [0xbc, 0x91, 0xb4, 0x21, 0xfa, 0xee, 0x8e, 0x1e],
    );
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DlssState {
    pub header: Header,
    pub vram_bytes: u64,
}
structure!(
    DlssState,
    1,
    (
        0x9366b056,
        0x8c01,
        0x463c,
        [0xbb, 0x91, 0xe6, 0x87, 0x82, 0x63, 0x6c, 0xe9]
    )
);

pub const NORMAL_ROUGHNESS_PACKED: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RayReconstructionOptions {
    pub header: Header,
    pub mode: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub sharpness: f32,
    pub pre_exposure: f32,
    pub exposure_scale: f32,
    pub hdr: Tristate,
    pub indicator_invert_x: Tristate,
    pub indicator_invert_y: Tristate,
    pub normal_roughness: u32,
    pub world_to_view: Matrix,
    pub view_to_world: Matrix,
    pub alpha_upscaling: Tristate,
    pub presets: Presets,
}
structure!(
    RayReconstructionOptions,
    3,
    (
        0x0ad87504,
        0x774e,
        0x4bf3,
        [0x96, 0x33, 0xa4, 0x4d, 0x1f, 0x7f, 0x9c, 0xb8]
    )
);

pub const GENERATION_OFF: u32 = 0;
pub const GENERATION_ON: u32 = 1;
pub const GENERATION_DYNAMIC: u32 = 3;

pub const GENERATION_DYNAMIC_RESOLUTION: u32 = 1 << 1;
pub const GENERATION_RETAIN_WHEN_OFF: u32 = 1 << 3;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FrameGenerationOptions {
    pub header: Header,
    pub mode: u32,
    /// Generated frames for each rendered one: 1 is "2x".
    pub frames_to_generate: u32,
    pub flags: u32,
    pub dynamic_width: u32,
    pub dynamic_height: u32,
    pub back_buffers: u32,
    pub motion_width: u32,
    pub motion_height: u32,
    pub colour_width: u32,
    pub colour_height: u32,
    pub colour_format: u32,
    pub motion_format: u32,
    pub depth_format: u32,
    pub hudless_format: u32,
    pub ui_format: u32,
    pub on_error: *const c_void,
    pub reserved_15: Tristate,
    pub queue_parallelism: u32,
    pub recompose_ui: Tristate,
    /// What dynamic mode aims at, in frames a second; 0 is the display's rate.
    pub dynamic_target: f32,
}
structure!(
    FrameGenerationOptions,
    5,
    (
        0xfac5f1cb,
        0x2dfd,
        0x4f36,
        [0xa1, 0xe6, 0x3a, 0x9e, 0x86, 0x52, 0x56, 0xc5]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FrameGenerationState {
    pub header: Header,
    pub vram_bytes: u64,
    /// 0 is "working"; otherwise a set of failure bits.
    pub status: u32,
    pub minimum_size: u32,
    /// Images presented since the state was last asked for.
    pub presented: u32,
    /// The most generated frames for each rendered one this machine can make.
    pub frames_to_generate_max: u32,
    pub reserved_4: Tristate,
    pub vsync_available: Tristate,
    pub inputs_fence: *mut c_void,
    pub inputs_fence_value: u64,
    pub dynamic_supported: Tristate,
}
structure!(
    FrameGenerationState,
    4,
    (
        0xcc8ac8e1,
        0xa179,
        0x44f5,
        [0x97, 0xfa, 0xe7, 0x41, 0x12, 0xf9, 0xbc, 0x61]
    )
);

pub const REFLEX_OFF: u32 = 0;
pub const REFLEX_ON: u32 = 1;
pub const REFLEX_BOOST: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ReflexOptions {
    pub header: Header,
    pub mode: u32,
    pub frame_limit_us: u32,
    pub markers_to_optimize: bool,
    pub virtual_key: u16,
    pub thread: u32,
}
structure!(
    ReflexOptions,
    1,
    (
        0xf03af81a,
        0x6d0b,
        0x4902,
        [0xa6, 0x51, 0xc4, 0x96, 0x5e, 0x21, 0x54, 0x34]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ReflexReport {
    pub header: Header,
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
    pub gpu_active_us: u32,
    pub gpu_frame_us: u32,
}
structure!(
    ReflexReport,
    1,
    (
        0x0d569b37,
        0xa1c8,
        0x4453,
        [0xbe, 0x4d, 0x40, 0xf4, 0xde, 0x57, 0x95, 0x2b]
    )
);

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ReflexReport2 {
    pub header: Header,
    pub camera_constructed: u64,
    pub cross_adapter_copy_us: u32,
}
structure!(
    ReflexReport2,
    1,
    (
        0x68bb0632,
        0x5e1c,
        0x402b,
        [0x89, 0x9d, 0xb4, 0x9f, 0x63, 0x3c, 0x56, 0xc2]
    )
);

pub const REFLEX_REPORTS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ReflexState {
    pub header: Header,
    pub low_latency_available: bool,
    pub report_available: bool,
    pub stats_message: u32,
    pub reports: [ReflexReport; REFLEX_REPORTS],
    pub flash_driver_controlled: bool,
    pub reports_2: [ReflexReport2; REFLEX_REPORTS],
}
structure!(
    ReflexState,
    2,
    (
        0xf0bb5985,
        0xdaf9,
        0x4728,
        [0xb2, 0xfd, 0xae, 0x80, 0xa2, 0xbd, 0x79, 0x89]
    )
);

/// A latency marker's number.
pub type Marker = u32;
pub const MARKER_SIMULATION_START: Marker = 0;
pub const MARKER_SIMULATION_END: Marker = 1;
pub const MARKER_RENDER_SUBMIT_START: Marker = 2;
pub const MARKER_RENDER_SUBMIT_END: Marker = 3;
pub const MARKER_PRESENT_START: Marker = 4;
pub const MARKER_PRESENT_END: Marker = 5;
pub const MARKER_TRIGGER_FLASH: Marker = 7;
pub const MARKER_PING: Marker = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PclState {
    pub header: Header,
    pub stats_message: u32,
}
structure!(
    PclState,
    1,
    (
        0xcfa32f9b,
        0x023c,
        0x420e,
        [0x90, 0x56, 0x68, 0x32, 0xb7, 0x4f, 0x89, 0xb5]
    )
);

/// A frame's token, which Streamline owns.
pub type FrameToken = c_void;

pub type SlInit = unsafe extern "C" fn(*const Preferences, u64) -> ResultCode;
pub type SlShutdown = unsafe extern "C" fn() -> ResultCode;
pub type SlIsFeatureSupported = unsafe extern "C" fn(Feature, *const AdapterInfo) -> ResultCode;
pub type SlSetFeatureLoaded = unsafe extern "C" fn(Feature, bool) -> ResultCode;
pub type SlEvaluateFeature = unsafe extern "C" fn(
    Feature,
    *const FrameToken,
    *const *const Header,
    u32,
    *mut c_void,
) -> ResultCode;
pub type SlFreeResources = unsafe extern "C" fn(Feature, *const ViewportHandle) -> ResultCode;
pub type SlSetTagForFrame = unsafe extern "C" fn(
    *const FrameToken,
    *const ViewportHandle,
    *const ResourceTag,
    u32,
    *mut c_void,
) -> ResultCode;
pub type SlGetFeatureVersion = unsafe extern "C" fn(Feature, *mut FeatureVersion) -> ResultCode;
pub type SlUpgradeInterface = unsafe extern "C" fn(*mut *mut c_void) -> ResultCode;
pub type SlSetConstants =
    unsafe extern "C" fn(*const Constants, *const FrameToken, *const ViewportHandle) -> ResultCode;
pub type SlGetFeatureFunction =
    unsafe extern "C" fn(Feature, *const c_char, *mut *mut c_void) -> ResultCode;
pub type SlGetNewFrameToken = unsafe extern "C" fn(*mut *mut FrameToken, *const u32) -> ResultCode;
pub type SlSetD3dDevice = unsafe extern "C" fn(*mut c_void) -> ResultCode;

pub type DlssOptimal = unsafe extern "C" fn(*const DlssOptions, *mut OptimalSettings) -> ResultCode;
pub type DlssGetState = unsafe extern "C" fn(*const ViewportHandle, *mut DlssState) -> ResultCode;
pub type DlssSetOptions =
    unsafe extern "C" fn(*const ViewportHandle, *const DlssOptions) -> ResultCode;
pub type RrOptimal =
    unsafe extern "C" fn(*const RayReconstructionOptions, *mut OptimalSettings) -> ResultCode;
pub type RrSetOptions =
    unsafe extern "C" fn(*const ViewportHandle, *const RayReconstructionOptions) -> ResultCode;
pub type FgGetState = unsafe extern "C" fn(
    *const ViewportHandle,
    *mut FrameGenerationState,
    *const FrameGenerationOptions,
) -> ResultCode;
pub type FgSetOptions =
    unsafe extern "C" fn(*const ViewportHandle, *const FrameGenerationOptions) -> ResultCode;
pub type ReflexGetState = unsafe extern "C" fn(*mut ReflexState) -> ResultCode;
pub type ReflexSleep = unsafe extern "C" fn(*const FrameToken) -> ResultCode;
pub type ReflexSetOptions = unsafe extern "C" fn(*const ReflexOptions) -> ResultCode;
pub type PclGetState = unsafe extern "C" fn(*mut PclState) -> ResultCode;
pub type PclSetMarker = unsafe extern "C" fn(Marker, *const FrameToken) -> ResultCode;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Sizes and offsets as MSVC compiles NVIDIA's Streamline 2.14.16 headers.
    #[test]
    fn the_structures_are_laid_out_as_the_library_reads_them() {
        assert_eq!(SDK_VERSION, 0x0002_000e_0010_fedc);
        assert_eq!(size_of::<Header>(), 32);

        assert_eq!(size_of::<Preferences>(), 144);
        assert_eq!(offset_of!(Preferences, log_level), 36);
        assert_eq!(offset_of!(Preferences, plugin_paths), 40);
        assert_eq!(offset_of!(Preferences, logs_path), 56);
        assert_eq!(offset_of!(Preferences, log), 80);
        assert_eq!(offset_of!(Preferences, flags), 88);
        assert_eq!(offset_of!(Preferences, features), 96);
        assert_eq!(offset_of!(Preferences, application_id), 108);
        assert_eq!(offset_of!(Preferences, engine_version), 120);
        assert_eq!(offset_of!(Preferences, project_id), 128);
        assert_eq!(offset_of!(Preferences, api), 136);

        assert_eq!(size_of::<AdapterInfo>(), 56);
        assert_eq!(offset_of!(AdapterInfo, vulkan_physical_device), 48);
        assert_eq!(size_of::<ViewportHandle>(), 40);

        assert_eq!(size_of::<Resource>(), 112);
        assert_eq!(offset_of!(Resource, native), 40);
        assert_eq!(offset_of!(Resource, state), 64);
        assert_eq!(offset_of!(Resource, native_format), 76);
        assert_eq!(offset_of!(Resource, gpu_address), 88);
        assert_eq!(offset_of!(Resource, usage), 100);
        assert_eq!(offset_of!(Resource, internal_flags), 104);

        assert_eq!(size_of::<ResourceTag>(), 64);
        assert_eq!(offset_of!(ResourceTag, buffer), 40);
        assert_eq!(offset_of!(ResourceTag, extent), 48);

        assert_eq!(size_of::<Constants>(), 456);
        assert_eq!(offset_of!(Constants, jitter), 352);
        assert_eq!(offset_of!(Constants, motion_scale), 360);
        assert_eq!(offset_of!(Constants, camera_position), 376);
        assert_eq!(offset_of!(Constants, near), 424);
        assert_eq!(offset_of!(Constants, invalid_motion), 440);
        assert_eq!(offset_of!(Constants, depth_inverted), 444);
        assert_eq!(offset_of!(Constants, motion_jittered), 450);
        assert_eq!(offset_of!(Constants, minimum_depth_separation), 452);

        assert_eq!(size_of::<FeatureVersion>(), 56);
        assert_eq!(offset_of!(FeatureVersion, ngx), 44);

        assert_eq!(size_of::<DlssOptions>(), 88);
        assert_eq!(offset_of!(DlssOptions, hdr), 56);
        assert_eq!(offset_of!(DlssOptions, presets), 60);
        assert_eq!(offset_of!(DlssOptions, auto_exposure), 84);
        assert_eq!(offset_of!(DlssOptions, alpha_upscaling), 85);
        assert_eq!(size_of::<OptimalSettings>(), 64);
        assert_eq!(offset_of!(OptimalSettings, max_height), 56);
        assert_eq!(size_of::<DlssState>(), 40);

        assert_eq!(size_of::<RayReconstructionOptions>(), 224);
        assert_eq!(offset_of!(RayReconstructionOptions, normal_roughness), 60);
        assert_eq!(offset_of!(RayReconstructionOptions, world_to_view), 64);
        assert_eq!(offset_of!(RayReconstructionOptions, alpha_upscaling), 192);
        assert_eq!(offset_of!(RayReconstructionOptions, presets), 196);

        assert_eq!(size_of::<FrameGenerationOptions>(), 120);
        assert_eq!(offset_of!(FrameGenerationOptions, ui_format), 88);
        assert_eq!(offset_of!(FrameGenerationOptions, on_error), 96);
        assert_eq!(offset_of!(FrameGenerationOptions, queue_parallelism), 108);
        assert_eq!(offset_of!(FrameGenerationOptions, recompose_ui), 112);
        assert_eq!(offset_of!(FrameGenerationOptions, dynamic_target), 116);

        assert_eq!(size_of::<FrameGenerationState>(), 88);
        assert_eq!(offset_of!(FrameGenerationState, status), 40);
        assert_eq!(offset_of!(FrameGenerationState, presented), 48);
        assert_eq!(offset_of!(FrameGenerationState, frames_to_generate_max), 52);
        assert_eq!(offset_of!(FrameGenerationState, vsync_available), 57);
        assert_eq!(offset_of!(FrameGenerationState, inputs_fence), 64);
        assert_eq!(offset_of!(FrameGenerationState, dynamic_supported), 80);

        assert_eq!(size_of::<ReflexOptions>(), 48);
        assert_eq!(offset_of!(ReflexOptions, virtual_key), 42);
        assert_eq!(size_of::<ReflexReport>(), 152);
        assert_eq!(offset_of!(ReflexReport, gpu_render_end), 136);
        assert_eq!(size_of::<ReflexReport2>(), 48);
        assert_eq!(size_of::<ReflexState>(), 12848);
        assert_eq!(offset_of!(ReflexState, stats_message), 36);
        assert_eq!(offset_of!(ReflexState, reports), 40);
        assert_eq!(offset_of!(ReflexState, flash_driver_controlled), 9768);
        assert_eq!(offset_of!(ReflexState, reports_2), 9776);
        assert_eq!(size_of::<PclState>(), 40);
    }

    #[test]
    fn result_codes_have_names() {
        assert_eq!(result_name(0), "ok");
        assert!(result_name(4).contains("GPU scheduling"));
        assert_eq!(result_name(39), "out of video memory");
        assert_eq!(result_name(40), "an unknown error");
        assert_eq!(result_name(-1), "an unknown error");
    }
}
