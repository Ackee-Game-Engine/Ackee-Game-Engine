//! Loading `ackee_ngx.dll` and calling it. The C interface is documented in
//! `crates/ackee_ngx/include/ackee_ngx.h`; this module mirrors its structures and wraps each
//! call so a failure comes back as an [`UpscaleError`] carrying the shim's reason.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::UpscaleError;

/// The file the shim is built as.
pub(crate) const LIBRARY: &str = "ackee_ngx.dll";

/// The lowest shim interface this crate speaks.
const INTERFACE: u32 = 1;

/// The shim interface that added Ray Reconstruction.
pub(crate) const RR_INTERFACE: u32 = 2;

/// The shim interface that added Frame Generation.
pub(crate) const FG_INTERFACE: u32 = 3;

/// The shim interface that added the game's own NGX project id.
const PROJECT_ID_INTERFACE: u32 = 4;

/// The shim interface that added Super Resolution render presets and NGX's memory statistic.
pub(crate) const PRESET_INTERFACE: u32 = 5;

/// The shim interface that added D3D12 evaluations recorded into the caller's command list.
pub(crate) const ON_LIST_INTERFACE: u32 = 6;

const OK: i32 = 0;
const UNAVAILABLE: i32 = 1;

/// Mirrors `AckeeNgxOptimalSettings`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OptimalSettings {
    pub render_width: u32,
    pub render_height: u32,
    pub min_width: u32,
    pub min_height: u32,
    pub max_width: u32,
    pub max_height: u32,
}

/// Mirrors `AckeeNgxDlssCreate`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct DlssCreate {
    pub render_width: u32,
    pub render_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub quality: i32,
    pub flags: u32,
}

/// `ACKEE_NGX_FLAG_HDR`.
pub(crate) const FLAG_HDR: u32 = 1 << 0;
/// `ACKEE_NGX_FLAG_MV_LOW_RES`.
pub(crate) const FLAG_MV_LOW_RES: u32 = 1 << 2;

/// Mirrors `AckeeNgxDlssFrame`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct DlssFrame {
    pub jitter_x: f32,
    pub jitter_y: f32,
    pub motion_scale_x: f32,
    pub motion_scale_y: f32,
    pub render_width: u32,
    pub render_height: u32,
    pub reset: i32,
    pub frame_time_ms: f32,
    pub pre_exposure: f32,
}

/// Mirrors `AckeeNgxVkImage`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct VkImage {
    pub image_view: u64,
    pub image: u64,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub read_write: u32,
}

/// Mirrors `AckeeNgxRrCreate`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct RrCreate {
    pub render_width: u32,
    pub render_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub quality: i32,
    pub flags: u32,
    pub roughness_packed: u32,
    pub hardware_depth: u32,
    pub preset: u32,
}

/// Mirrors `AckeeNgxRrFrame`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct RrFrame {
    pub base: DlssFrame,
    pub world_to_view: [f32; 16],
    pub view_to_clip: [f32; 16],
    pub has_matrices: i32,
}

/// Mirrors `AckeeNgxD3d12RrImages`: `ID3D12Resource*`s, null where absent.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct D3d12RrImages {
    pub colour: *mut c_void,
    pub depth: *mut c_void,
    pub motion: *mut c_void,
    pub output: *mut c_void,
    pub diffuse_albedo: *mut c_void,
    pub specular_albedo: *mut c_void,
    pub normals: *mut c_void,
    pub roughness: *mut c_void,
    pub specular_hit_distance: *mut c_void,
    pub specular_motion: *mut c_void,
}

/// Mirrors `AckeeNgxVkRrImages`: image descriptions, null where absent.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct VkRrImages {
    pub colour: *const VkImage,
    pub depth: *const VkImage,
    pub motion: *const VkImage,
    pub output: *const VkImage,
    pub diffuse_albedo: *const VkImage,
    pub specular_albedo: *const VkImage,
    pub normals: *const VkImage,
    pub roughness: *const VkImage,
    pub specular_hit_distance: *const VkImage,
    pub specular_motion: *const VkImage,
}

/// Mirrors `AckeeNgxFgCreate`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FgCreate {
    pub output_width: u32,
    pub output_height: u32,
    pub render_width: u32,
    pub render_height: u32,
    pub backbuffer_format: u32,
    pub dynamic_resolution: u32,
}

/// Mirrors `AckeeNgxFgFrame`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FgFrame {
    pub clip_to_prev_clip: [f32; 16],
    pub prev_clip_to_clip: [f32; 16],
    pub view_to_clip: [f32; 16],
    pub clip_to_view: [f32; 16],
    pub camera_position: [f32; 3],
    pub camera_up: [f32; 3],
    pub camera_right: [f32; 3],
    pub camera_forward: [f32; 3],
    pub near_plane: f32,
    pub far_plane: f32,
    pub vertical_fov: f32,
    pub aspect_ratio: f32,
    pub jitter_x: f32,
    pub jitter_y: f32,
    pub motion_scale_x: f32,
    pub motion_scale_y: f32,
    pub render_width: u32,
    pub render_height: u32,
    pub reset: i32,
    pub depth_inverted: i32,
    pub colour_hdr: i32,
    pub not_rendering_game_frames: i32,
    pub orthographic: i32,
}

/// Mirrors `AckeeNgxD3d12FgImages`: `ID3D12Resource*`s, null where absent.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct D3d12FgImages {
    pub backbuffer: *mut c_void,
    pub depth: *mut c_void,
    pub motion: *mut c_void,
    pub output: *mut c_void,
    pub hudless: *mut c_void,
    pub ui: *mut c_void,
}

/// Mirrors `AckeeNgxVkFgImages`: image descriptions, null where absent.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct VkFgImages {
    pub backbuffer: *const VkImage,
    pub depth: *const VkImage,
    pub motion: *const VkImage,
    pub output: *const VkImage,
    pub hudless: *const VkImage,
    pub ui: *const VkImage,
}

type FgAvailable = unsafe extern "C" fn(*mut c_void, *const u8, *mut c_char, usize) -> i32;
type D3d12CreateFg =
    unsafe extern "C" fn(*mut c_void, *const FgCreate, *mut *mut c_void, *mut c_char, usize) -> i32;
type D3d12EvaluateFg = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const D3d12FgImages,
    *const FgFrame,
    *mut c_char,
    usize,
) -> i32;
type VulkanCreateFg = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const FgCreate,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type VulkanEvaluateFg = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const VkFgImages,
    *const FgFrame,
    *mut c_char,
    usize,
) -> i32;

/// The Frame Generation entry points of an interface-3 shim.
pub(crate) struct FgEntryPoints {
    available: FgAvailable,
    d3d12_create: D3d12CreateFg,
    d3d12_evaluate: D3d12EvaluateFg,
    d3d12_release: Release,
    vulkan_create: VulkanCreateFg,
    vulkan_evaluate: VulkanEvaluateFg,
    vulkan_release: Release,
}

type D3d12CreateDlssPreset = unsafe extern "C" fn(
    *mut c_void,
    *const DlssCreate,
    u32,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type VulkanCreateDlssPreset = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const DlssCreate,
    u32,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type DlssVram = unsafe extern "C" fn(*mut c_void, *mut u64, *mut c_char, usize) -> i32;

type D3d12EvaluateDlssOnList = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const DlssFrame,
    *mut c_char,
    usize,
) -> i32;
type D3d12EvaluateRrOnList = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const D3d12RrImages,
    *const RrFrame,
    *mut c_char,
    usize,
) -> i32;
type D3d12EvaluateFgOnList = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const D3d12FgImages,
    *const FgFrame,
    *mut c_char,
    usize,
) -> i32;

/// The D3D12 evaluations of an interface-6 shim that record into the caller's command list.
pub(crate) struct OnListEntryPoints {
    dlss: D3d12EvaluateDlssOnList,
    rr: D3d12EvaluateRrOnList,
    fg: D3d12EvaluateFgOnList,
}

/// The Super Resolution preset entry points of an interface-5 shim.
struct PresetEntryPoints {
    d3d12_create: D3d12CreateDlssPreset,
    vulkan_create: VulkanCreateDlssPreset,
    vram: DlssVram,
}

type Version = unsafe extern "C" fn() -> u32;
type SetProjectId = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> i32;
type RrAvailable = unsafe extern "C" fn(*mut c_void, *mut c_char, usize) -> i32;
type D3d12CreateRr =
    unsafe extern "C" fn(*mut c_void, *const RrCreate, *mut *mut c_void, *mut c_char, usize) -> i32;
type D3d12EvaluateRr = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const D3d12RrImages,
    *const RrFrame,
    *mut c_char,
    usize,
) -> i32;
type VulkanCreateRr = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const RrCreate,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type VulkanEvaluateRr = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const VkRrImages,
    *const RrFrame,
    *mut c_char,
    usize,
) -> i32;

/// The Ray Reconstruction entry points of an interface-2 shim.
pub(crate) struct RrEntryPoints {
    available: RrAvailable,
    optimal_settings: OptimalSettingsFn,
    d3d12_create: D3d12CreateRr,
    d3d12_evaluate: D3d12EvaluateRr,
    vulkan_create: VulkanCreateRr,
    vulkan_evaluate: VulkanEvaluateRr,
}
type OptimalSettingsFn = unsafe extern "C" fn(
    *mut c_void,
    u32,
    u32,
    i32,
    *mut OptimalSettings,
    *mut c_char,
    usize,
) -> i32;
type D3d12CreateContext = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const u16,
    *const c_char,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type D3d12CreateDlss = unsafe extern "C" fn(
    *mut c_void,
    *const DlssCreate,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type D3d12EvaluateDlss = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const DlssFrame,
    *mut c_char,
    usize,
) -> i32;
type Release = unsafe extern "C" fn(*mut c_void, *mut c_void);
type Destroy = unsafe extern "C" fn(*mut c_void);
type VulkanInstanceExtensions =
    unsafe extern "C" fn(*mut c_char, usize, *mut usize, *mut c_char, usize) -> i32;
type VulkanDeviceExtensions = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_char,
    usize,
    *mut usize,
    *mut c_char,
    usize,
) -> i32;
type VulkanCreateContext = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const u16,
    *const c_char,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type VulkanCreateDlss = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *const DlssCreate,
    *mut *mut c_void,
    *mut c_char,
    usize,
) -> i32;
type VulkanEvaluateDlss = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *const VkImage,
    *const VkImage,
    *const VkImage,
    *const VkImage,
    *const VkImage,
    *const DlssFrame,
    *mut c_char,
    usize,
) -> i32;

/// The loaded shim: its entry points, resolved once. The library is never unloaded, because
/// NGX keeps state (and threads) inside the process for as long as it has been initialised.
pub(crate) struct Shim {
    /// Where it was loaded from, for messages.
    pub path: PathBuf,
    optimal_settings: OptimalSettingsFn,
    d3d12_create_context: D3d12CreateContext,
    d3d12_create_dlss: D3d12CreateDlss,
    d3d12_evaluate_dlss: D3d12EvaluateDlss,
    d3d12_release_dlss: Release,
    d3d12_destroy_context: Destroy,
    vulkan_instance_extensions: VulkanInstanceExtensions,
    vulkan_device_extensions: VulkanDeviceExtensions,
    vulkan_create_context: VulkanCreateContext,
    vulkan_create_dlss: VulkanCreateDlss,
    vulkan_evaluate_dlss: VulkanEvaluateDlss,
    vulkan_release_dlss: Release,
    vulkan_destroy_context: Destroy,
    /// The interface version the shim reported.
    pub version: u32,
    /// Ray Reconstruction's entry points, when the shim speaks [`RR_INTERFACE`] or later.
    rr: Option<RrEntryPoints>,
    /// Frame Generation's entry points, when the shim speaks [`FG_INTERFACE`] or later.
    fg: Option<FgEntryPoints>,
    /// `ackee_ngx_set_project_id`, when the shim speaks [`PROJECT_ID_INTERFACE`] or later.
    set_project_id: Option<SetProjectId>,
    /// The preset entry points, when the shim speaks [`PRESET_INTERFACE`] or later.
    presets: Option<PresetEntryPoints>,
    /// The D3D12 evaluations into the caller's command list, when the shim speaks
    /// [`ON_LIST_INTERFACE`] or later.
    on_list: Option<OnListEntryPoints>,
}

impl std::fmt::Debug for Shim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shim")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// The directories searched for the shim, in order: `ACKEE_DLSS_DIR`, the executable's
/// directory, and -- for a test or bench binary in `target/<profile>/deps` -- the profile
/// directory above it, where `cargo build -p ackee_ngx` puts the DLL.
pub(crate) fn search_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(dir) = std::env::var_os("ACKEE_DLSS_DIR").filter(|dir| !dir.is_empty()) {
        directories.push(PathBuf::from(dir));
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        if exe_dir.file_name().is_some_and(|name| name == "deps")
            && let Some(profile) = exe_dir.parent()
        {
            directories.push(exe_dir.clone());
            directories.push(profile.to_path_buf());
        } else {
            directories.push(exe_dir);
        }
    }
    directories
}

/// Loads the shim from the first of `directories` that has it, once per path per process.
pub(crate) fn load(directories: &[PathBuf]) -> Result<&'static Shim, UpscaleError> {
    let Some(path) = directories
        .iter()
        .map(|dir| dir.join(LIBRARY))
        .find(|path| path.is_file())
    else {
        let searched: Vec<String> = directories
            .iter()
            .map(|d| d.display().to_string())
            .collect();
        return Err(UpscaleError::Unavailable(format!(
            "no {LIBRARY} in {} (build it with DLSS_SDK set, or set ACKEE_DLSS_DIR)",
            if searched.is_empty() {
                "any search directory".to_owned()
            } else {
                searched.join(", ")
            }
        )));
    };
    static LOADED: OnceLock<Mutex<HashMap<PathBuf, Result<&'static Shim, UpscaleError>>>> =
        OnceLock::new();
    let mut loaded = LOADED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loaded
        .entry(path.clone())
        .or_insert_with(|| open(&path).map(|shim| &*Box::leak(Box::new(shim))))
        .clone()
}

fn open(path: &Path) -> Result<Shim, UpscaleError> {
    let unavailable = |why: String| UpscaleError::Unavailable(format!("{}: {why}", path.display()));
    // SAFETY: loading runs the DLL's initialisers. ackee_ngx.dll is our shim, whose only
    // initialisers are the C runtime's and NGX's static loader, neither of which does anything
    // at load beyond setting up its own state.
    let library = unsafe { libloading::Library::new(path) }
        .map_err(|error| unavailable(format!("could not be loaded: {error}")))?;

    macro_rules! symbol {
        ($name:literal) => {{
            // SAFETY: the symbol's type is the one include/ackee_ngx.h declares for it, which
            // the matching type alias above mirrors.
            let symbol = unsafe { library.get($name) }.map_err(|error| {
                unavailable(format!(
                    "has no {}: {error}",
                    String::from_utf8_lossy(&$name[..$name.len() - 1])
                ))
            })?;
            *symbol
        }};
    }

    let version: Version = symbol!(b"ackee_ngx_version\0");
    // SAFETY: ackee_ngx_version takes nothing and returns a constant.
    let version = unsafe { version() };
    if version < INTERFACE {
        return Err(unavailable(if version == 0 {
            "was built without the NVIDIA DLSS SDK (rebuild ackee_ngx with DLSS_SDK set)".to_owned()
        } else {
            format!("speaks interface {version}; this engine needs {INTERFACE}")
        }));
    }
    let shim = Shim {
        path: path.to_path_buf(),
        optimal_settings: symbol!(b"ackee_ngx_optimal_settings\0"),
        d3d12_create_context: symbol!(b"ackee_ngx_d3d12_create_context\0"),
        d3d12_create_dlss: symbol!(b"ackee_ngx_d3d12_create_dlss\0"),
        d3d12_evaluate_dlss: symbol!(b"ackee_ngx_d3d12_evaluate_dlss\0"),
        d3d12_release_dlss: symbol!(b"ackee_ngx_d3d12_release_dlss\0"),
        d3d12_destroy_context: symbol!(b"ackee_ngx_d3d12_destroy_context\0"),
        vulkan_instance_extensions: symbol!(b"ackee_ngx_vulkan_instance_extensions\0"),
        vulkan_device_extensions: symbol!(b"ackee_ngx_vulkan_device_extensions\0"),
        vulkan_create_context: symbol!(b"ackee_ngx_vulkan_create_context\0"),
        vulkan_create_dlss: symbol!(b"ackee_ngx_vulkan_create_dlss\0"),
        vulkan_evaluate_dlss: symbol!(b"ackee_ngx_vulkan_evaluate_dlss\0"),
        vulkan_release_dlss: symbol!(b"ackee_ngx_vulkan_release_dlss\0"),
        vulkan_destroy_context: symbol!(b"ackee_ngx_vulkan_destroy_context\0"),
        version,
        // An interface-1 shim still serves Super Resolution; only Ray Reconstruction is
        // missing from it.
        rr: if version >= RR_INTERFACE {
            Some(RrEntryPoints {
                available: symbol!(b"ackee_ngx_rr_available\0"),
                optimal_settings: symbol!(b"ackee_ngx_rr_optimal_settings\0"),
                d3d12_create: symbol!(b"ackee_ngx_d3d12_create_rr\0"),
                d3d12_evaluate: symbol!(b"ackee_ngx_d3d12_evaluate_rr\0"),
                vulkan_create: symbol!(b"ackee_ngx_vulkan_create_rr\0"),
                vulkan_evaluate: symbol!(b"ackee_ngx_vulkan_evaluate_rr\0"),
            })
        } else {
            None
        },
        // Likewise an interface-2 shim serves everything but Frame Generation.
        fg: if version >= FG_INTERFACE {
            Some(FgEntryPoints {
                available: symbol!(b"ackee_ngx_fg_available\0"),
                d3d12_create: symbol!(b"ackee_ngx_d3d12_create_fg\0"),
                d3d12_evaluate: symbol!(b"ackee_ngx_d3d12_evaluate_fg\0"),
                d3d12_release: symbol!(b"ackee_ngx_d3d12_release_fg\0"),
                vulkan_create: symbol!(b"ackee_ngx_vulkan_create_fg\0"),
                vulkan_evaluate: symbol!(b"ackee_ngx_vulkan_evaluate_fg\0"),
                vulkan_release: symbol!(b"ackee_ngx_vulkan_release_fg\0"),
            })
        } else {
            None
        },
        // An older shim initialises NGX with the project id Ackee was built with.
        set_project_id: if version >= PROJECT_ID_INTERFACE {
            Some(symbol!(b"ackee_ngx_set_project_id\0"))
        } else {
            None
        },
        // An older shim creates every feature with NGX's default preset.
        presets: if version >= PRESET_INTERFACE {
            Some(PresetEntryPoints {
                d3d12_create: symbol!(b"ackee_ngx_d3d12_create_dlss_preset\0"),
                vulkan_create: symbol!(b"ackee_ngx_vulkan_create_dlss_preset\0"),
                vram: symbol!(b"ackee_ngx_dlss_vram\0"),
            })
        } else {
            None
        },
        // An older shim submits each D3D12 evaluation itself, so the caller submits first.
        on_list: if version >= ON_LIST_INTERFACE {
            Some(OnListEntryPoints {
                dlss: symbol!(b"ackee_ngx_d3d12_evaluate_dlss_on_list\0"),
                rr: symbol!(b"ackee_ngx_d3d12_evaluate_rr_on_list\0"),
                fg: symbol!(b"ackee_ngx_d3d12_evaluate_fg_on_list\0"),
            })
        } else {
            None
        },
    };
    // The function pointers above stay valid because the library is never unloaded.
    std::mem::forget(library);
    Ok(shim)
}

/// An error buffer for one call.
struct ErrorText([u8; 1024]);

impl ErrorText {
    fn new() -> Self {
        Self([0; 1024])
    }

    fn ptr(&mut self) -> *mut c_char {
        self.0.as_mut_ptr().cast()
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn into_error(self, status: i32, what: &str) -> UpscaleError {
        let text = CStr::from_bytes_until_nul(&self.0)
            .map(|text| text.to_string_lossy().into_owned())
            .unwrap_or_default();
        let why = if text.is_empty() {
            format!("{what} returned {status}")
        } else {
            text
        };
        if status == UNAVAILABLE {
            UpscaleError::Unavailable(why)
        } else {
            UpscaleError::Failed(why)
        }
    }
}

/// Runs one shim call with an error buffer and turns its status into a `Result`.
fn call(what: &str, f: impl FnOnce(*mut c_char, usize) -> i32) -> Result<(), UpscaleError> {
    let mut error = ErrorText::new();
    let status = f(error.ptr(), error.len());
    if status == OK {
        Ok(())
    } else {
        Err(error.into_error(status, what))
    }
}

/// A NUL-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Splits a NUL-separated, NUL-terminated list.
fn names(bytes: &[u8]) -> Vec<std::ffi::CString> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .filter_map(|name| std::ffi::CString::new(name).ok())
        .collect()
}

/// A writable directory for NGX's logs and caches.
fn data_path() -> Vec<u16> {
    let dir = std::env::temp_dir().join("ackee-ngx");
    let _ = std::fs::create_dir_all(&dir);
    wide(&dir.to_string_lossy())
}

const ENGINE_VERSION: &CStr =
    match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
        Ok(version) => version,
        Err(_) => panic!("the package version has a NUL in it"),
    };

impl Shim {
    /// Hands the shim the game's project id ([`super::set_project_id`]) before NGX is
    /// initialised or asked about extensions, so the driver sees the game rather than Ackee.
    fn name_project(&self) -> Result<(), UpscaleError> {
        let (Some(set_project_id), Some(id)) = (self.set_project_id, super::project_id()) else {
            return Ok(());
        };
        let id = std::ffi::CString::new(id)
            .map_err(|_| UpscaleError::Failed("the NGX project id has a NUL in it".to_owned()))?;
        call("ackee_ngx_set_project_id", |err, len| {
            // SAFETY: the id is a NUL-terminated string of ours and the error buffer is sized
            // as the call expects.
            unsafe { set_project_id(id.as_ptr(), err, len) }
        })
    }

    /// NGX's optimal settings for a quality index at an output size.
    ///
    /// # Safety
    ///
    /// `context` must be a live context from this shim.
    pub unsafe fn optimal_settings(
        &self,
        context: *mut c_void,
        output: [u32; 2],
        quality: i32,
    ) -> Result<OptimalSettings, UpscaleError> {
        let mut settings = OptimalSettings::default();
        call("ackee_ngx_optimal_settings", |err, len| {
            // SAFETY: the caller promises a live context; the output and error buffers are
            // ours and sized as the call expects.
            unsafe {
                (self.optimal_settings)(
                    context,
                    output[0],
                    output[1],
                    quality,
                    &mut settings,
                    err,
                    len,
                )
            }
        })?;
        Ok(settings)
    }

    /// Initialises NGX on a D3D12 device and its direct queue.
    ///
    /// # Safety
    ///
    /// `device` and `queue` must be a live `ID3D12Device*` and `ID3D12CommandQueue*` of it.
    pub unsafe fn d3d12_create_context(
        &self,
        device: *mut c_void,
        queue: *mut c_void,
    ) -> Result<*mut c_void, UpscaleError> {
        self.name_project()?;
        let path = data_path();
        let mut context = std::ptr::null_mut();
        call("ackee_ngx_d3d12_create_context", |err, len| {
            // SAFETY: the caller promises live D3D12 objects; the strings and outputs are ours.
            unsafe {
                (self.d3d12_create_context)(
                    device,
                    queue,
                    path.as_ptr(),
                    ENGINE_VERSION.as_ptr(),
                    &mut context,
                    err,
                    len,
                )
            }
        })?;
        Ok(context)
    }

    /// Whether the shim sets Super Resolution render presets (interface 5); an older one creates
    /// every feature with NGX's default and ignores the preset it is given.
    pub fn sets_presets(&self) -> bool {
        self.presets.is_some()
    }

    /// Creates a DLSS feature on a D3D12 context with the Super Resolution render preset
    /// `preset` for its quality mode (0 is NGX's default). A shim without presets
    /// ([`Shim::sets_presets`]) creates it with the default.
    ///
    /// # Safety
    ///
    /// `context` must be a live D3D12 context from this shim.
    pub unsafe fn d3d12_create_dlss(
        &self,
        context: *mut c_void,
        desc: &DlssCreate,
        preset: u32,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        if let Some(presets) = &self.presets {
            call("ackee_ngx_d3d12_create_dlss_preset", |err, len| {
                // SAFETY: the caller promises a live context; the description and outputs are
                // ours.
                unsafe { (presets.d3d12_create)(context, desc, preset, &mut feature, err, len) }
            })?;
        } else {
            call("ackee_ngx_d3d12_create_dlss", |err, len| {
                // SAFETY: as above.
                unsafe { (self.d3d12_create_dlss)(context, desc, &mut feature, err, len) }
            })?;
        }
        Ok(feature)
    }

    /// The video memory NGX's DLSS Super Resolution library has allocated in this process, in
    /// bytes, or `None` where the shim or the library cannot say.
    ///
    /// # Safety
    ///
    /// `context` must be a live context from this shim.
    pub unsafe fn dlss_vram(&self, context: *mut c_void) -> Option<u64> {
        let presets = self.presets.as_ref()?;
        let mut bytes = 0u64;
        call("ackee_ngx_dlss_vram", |err, len| {
            // SAFETY: the caller promises a live context; the output is ours.
            unsafe { (presets.vram)(context, &mut bytes, err, len) }
        })
        .ok()?;
        Some(bytes)
    }

    /// Evaluates DLSS on a D3D12 context's queue.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, and the images must be live
    /// `ID3D12Resource*`s in the states `ackee_ngx.h` describes.
    #[expect(clippy::too_many_arguments, reason = "mirrors the C call")]
    pub unsafe fn d3d12_evaluate_dlss(
        &self,
        context: *mut c_void,
        feature: *mut c_void,
        colour: *mut c_void,
        depth: *mut c_void,
        motion: *mut c_void,
        exposure: *mut c_void,
        output: *mut c_void,
        frame: &DlssFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_dlss", |err, len| {
            // SAFETY: the caller promises live objects in the right states; the frame and the
            // error buffer are ours.
            unsafe {
                (self.d3d12_evaluate_dlss)(
                    context, feature, colour, depth, motion, exposure, output, frame, err, len,
                )
            }
        })
    }

    /// The D3D12 evaluations that record into the caller's command list, or `None` for a shim
    /// older than [`ON_LIST_INTERFACE`], whose D3D12 evaluations submit themselves.
    pub fn on_list(&self) -> Option<&OnListEntryPoints> {
        self.on_list.as_ref()
    }

    /// Waits for the context's work and releases a D3D12 feature.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together; `feature` is dead afterwards.
    pub unsafe fn d3d12_release_dlss(&self, context: *mut c_void, feature: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.d3d12_release_dlss)(context, feature) }
    }

    /// Destroys a D3D12 context.
    ///
    /// # Safety
    ///
    /// `context` must be live, with its features released; it is dead afterwards.
    pub unsafe fn d3d12_destroy_context(&self, context: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.d3d12_destroy_context)(context) }
    }

    /// The Vulkan instance extensions NGX needs.
    pub fn vulkan_instance_extensions(&self) -> Result<Vec<std::ffi::CString>, UpscaleError> {
        self.name_project()?;
        self.extension_list(
            "ackee_ngx_vulkan_instance_extensions",
            |out, out_len, needed, err, len| {
                // SAFETY: every pointer is ours and sized as the call expects.
                unsafe { (self.vulkan_instance_extensions)(out, out_len, needed, err, len) }
            },
        )
    }

    /// The Vulkan device extensions NGX needs on a physical device.
    ///
    /// # Safety
    ///
    /// `instance` and `physical_device` must be a live `VkInstance` and one of its physical
    /// devices.
    pub unsafe fn vulkan_device_extensions(
        &self,
        instance: *mut c_void,
        physical_device: *mut c_void,
    ) -> Result<Vec<std::ffi::CString>, UpscaleError> {
        self.name_project()?;
        self.extension_list(
            "ackee_ngx_vulkan_device_extensions",
            |out, out_len, needed, err, len| {
                // SAFETY: the caller promises live Vulkan handles; the buffers are ours.
                unsafe {
                    (self.vulkan_device_extensions)(
                        instance,
                        physical_device,
                        out,
                        out_len,
                        needed,
                        err,
                        len,
                    )
                }
            },
        )
    }

    fn extension_list(
        &self,
        what: &str,
        f: impl Fn(*mut c_char, usize, *mut usize, *mut c_char, usize) -> i32,
    ) -> Result<Vec<std::ffi::CString>, UpscaleError> {
        let mut buffer = vec![0u8; 4096];
        loop {
            let mut needed = 0usize;
            call(what, |err, len| {
                f(
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &mut needed,
                    err,
                    len,
                )
            })?;
            if needed <= buffer.len() {
                return Ok(names(&buffer[..needed]));
            }
            buffer.resize(needed, 0);
        }
    }

    /// Initialises NGX on a Vulkan device.
    ///
    /// # Safety
    ///
    /// The handles must be live and belong together, the device must have been created with
    /// the extensions NGX asks for, and the two function pointers must be the instance's
    /// `vkGetInstanceProcAddr` and `vkGetDeviceProcAddr`.
    pub unsafe fn vulkan_create_context(
        &self,
        instance: *mut c_void,
        physical_device: *mut c_void,
        device: *mut c_void,
        get_instance_proc_addr: *mut c_void,
        get_device_proc_addr: *mut c_void,
    ) -> Result<*mut c_void, UpscaleError> {
        self.name_project()?;
        let path = data_path();
        let mut context = std::ptr::null_mut();
        call("ackee_ngx_vulkan_create_context", |err, len| {
            // SAFETY: the caller promises live, matching handles; the strings and outputs are
            // ours.
            unsafe {
                (self.vulkan_create_context)(
                    instance,
                    physical_device,
                    device,
                    get_instance_proc_addr,
                    get_device_proc_addr,
                    path.as_ptr(),
                    ENGINE_VERSION.as_ptr(),
                    &mut context,
                    err,
                    len,
                )
            }
        })?;
        Ok(context)
    }

    /// Records a DLSS feature's creation into a Vulkan command buffer, with the Super Resolution
    /// render preset `preset` as for [`Shim::d3d12_create_dlss`].
    ///
    /// # Safety
    ///
    /// `context` must be a live Vulkan context and `command_buffer` a `VkCommandBuffer` in the
    /// recording state on its device.
    pub unsafe fn vulkan_create_dlss(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: &DlssCreate,
        preset: u32,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        if let Some(presets) = &self.presets {
            call("ackee_ngx_vulkan_create_dlss_preset", |err, len| {
                // SAFETY: as the caller promises; the description and outputs are ours.
                unsafe {
                    (presets.vulkan_create)(
                        context,
                        command_buffer,
                        desc,
                        preset,
                        &mut feature,
                        err,
                        len,
                    )
                }
            })?;
        } else {
            call("ackee_ngx_vulkan_create_dlss", |err, len| {
                // SAFETY: as above.
                unsafe {
                    (self.vulkan_create_dlss)(context, command_buffer, desc, &mut feature, err, len)
                }
            })?;
        }
        Ok(feature)
    }

    /// Records a DLSS evaluation into a Vulkan command buffer.
    ///
    /// # Safety
    ///
    /// As [`Shim::vulkan_create_dlss`], and the images must be live, in the layouts
    /// `ackee_ngx.h` describes, and stay alive until the command buffer has executed.
    #[expect(clippy::too_many_arguments, reason = "mirrors the C call")]
    pub unsafe fn vulkan_evaluate_dlss(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        colour: &VkImage,
        depth: &VkImage,
        motion: &VkImage,
        exposure: Option<&VkImage>,
        output: &VkImage,
        frame: &DlssFrame,
    ) -> Result<(), UpscaleError> {
        let exposure = exposure.map_or(std::ptr::null(), |image| image as *const VkImage);
        call("ackee_ngx_vulkan_evaluate_dlss", |err, len| {
            // SAFETY: as the caller promises; the image descriptions and frame are ours.
            unsafe {
                (self.vulkan_evaluate_dlss)(
                    context,
                    command_buffer,
                    feature,
                    colour,
                    depth,
                    motion,
                    exposure,
                    output,
                    frame,
                    err,
                    len,
                )
            }
        })
    }

    /// Releases a Vulkan feature.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, and no command buffer using
    /// the feature may still be executing; `feature` is dead afterwards.
    pub unsafe fn vulkan_release_dlss(&self, context: *mut c_void, feature: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.vulkan_release_dlss)(context, feature) }
    }

    /// Destroys a Vulkan context.
    ///
    /// # Safety
    ///
    /// `context` must be live, with its features released and its device idle; it is dead
    /// afterwards.
    pub unsafe fn vulkan_destroy_context(&self, context: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.vulkan_destroy_context)(context) }
    }

    /// Ray Reconstruction's entry points, or why the shim has none.
    pub fn rr(&self) -> Result<&RrEntryPoints, UpscaleError> {
        self.rr.as_ref().ok_or_else(|| {
            UpscaleError::Unavailable(format!(
                "{} speaks shim interface {}; DLSS Ray Reconstruction needs {RR_INTERFACE} \
                 (rebuild ackee_ngx with DLSS_SDK set)",
                self.path.display(),
                self.version
            ))
        })
    }

    /// Frame Generation's entry points, or why the shim has none.
    pub fn fg(&self) -> Result<&FgEntryPoints, UpscaleError> {
        self.fg.as_ref().ok_or_else(|| {
            UpscaleError::Unavailable(format!(
                "{} speaks shim interface {}; DLSS Frame Generation needs {FG_INTERFACE} \
                 (rebuild ackee_ngx with DLSS_SDK set)",
                self.path.display(),
                self.version
            ))
        })
    }
}

impl FgEntryPoints {
    /// Whether Frame Generation can run on a context's device. `adapter_luid` is the adapter's
    /// LUID for the hardware-scheduling check (the device's own on D3D12 when `None`).
    ///
    /// # Safety
    ///
    /// `context` must be a live context from this shim.
    pub unsafe fn available(
        &self,
        context: *mut c_void,
        adapter_luid: Option<[u8; 8]>,
    ) -> Result<(), UpscaleError> {
        let luid = adapter_luid
            .as_ref()
            .map_or(std::ptr::null(), |luid| luid.as_ptr());
        call("ackee_ngx_fg_available", |err, len| {
            // SAFETY: the caller promises a live context; the LUID (8 bytes or null) and the
            // error buffer are ours.
            unsafe { (self.available)(context, luid, err, len) }
        })
    }

    /// Creates a Frame Generation feature on a D3D12 context.
    ///
    /// # Safety
    ///
    /// `context` must be a live D3D12 context from this shim.
    pub unsafe fn d3d12_create(
        &self,
        context: *mut c_void,
        desc: &FgCreate,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        call("ackee_ngx_d3d12_create_fg", |err, len| {
            // SAFETY: the caller promises a live context; the description and outputs are ours.
            unsafe { (self.d3d12_create)(context, desc, &mut feature, err, len) }
        })?;
        Ok(feature)
    }

    /// Evaluates Frame Generation on a D3D12 context's queue.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, and the images must be live
    /// `ID3D12Resource*`s (or null where optional) in the states `ackee_ngx.h` describes.
    pub unsafe fn d3d12_evaluate(
        &self,
        context: *mut c_void,
        feature: *mut c_void,
        images: &D3d12FgImages,
        frame: &FgFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_fg", |err, len| {
            // SAFETY: the caller promises live objects in the right states; the image list,
            // the frame and the error buffer are ours.
            unsafe { (self.d3d12_evaluate)(context, feature, images, frame, err, len) }
        })
    }

    /// Waits for the context's work and releases a D3D12 Frame Generation feature.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together; `feature` is dead afterwards.
    pub unsafe fn d3d12_release(&self, context: *mut c_void, feature: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.d3d12_release)(context, feature) }
    }

    /// Records a Frame Generation feature's creation into a Vulkan command buffer.
    ///
    /// # Safety
    ///
    /// `context` must be a live Vulkan context and `command_buffer` a `VkCommandBuffer` in the
    /// recording state on its device.
    pub unsafe fn vulkan_create(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: &FgCreate,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        call("ackee_ngx_vulkan_create_fg", |err, len| {
            // SAFETY: as the caller promises; the description and outputs are ours.
            unsafe { (self.vulkan_create)(context, command_buffer, desc, &mut feature, err, len) }
        })?;
        Ok(feature)
    }

    /// Records a Frame Generation evaluation into a Vulkan command buffer.
    ///
    /// # Safety
    ///
    /// As [`FgEntryPoints::vulkan_create`], `feature` must belong to `context`, and every image
    /// `images` points at must be live, in the layouts `ackee_ngx.h` describes, and stay alive
    /// until the command buffer has executed.
    pub unsafe fn vulkan_evaluate(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        images: &VkFgImages,
        frame: &FgFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_vulkan_evaluate_fg", |err, len| {
            // SAFETY: as the caller promises; the image list, frame and error buffer are ours.
            unsafe {
                (self.vulkan_evaluate)(context, command_buffer, feature, images, frame, err, len)
            }
        })
    }

    /// Releases a Vulkan Frame Generation feature.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, and no command buffer using
    /// the feature may still be executing; `feature` is dead afterwards.
    pub unsafe fn vulkan_release(&self, context: *mut c_void, feature: *mut c_void) {
        // SAFETY: as the caller promises.
        unsafe { (self.vulkan_release)(context, feature) }
    }
}

impl RrEntryPoints {
    /// Whether Ray Reconstruction can run on a context's device.
    ///
    /// # Safety
    ///
    /// `context` must be a live context from this shim.
    pub unsafe fn available(&self, context: *mut c_void) -> Result<(), UpscaleError> {
        call("ackee_ngx_rr_available", |err, len| {
            // SAFETY: the caller promises a live context; the error buffer is ours.
            unsafe { (self.available)(context, err, len) }
        })
    }

    /// Ray Reconstruction's optimal settings for a quality index at an output size.
    ///
    /// # Safety
    ///
    /// `context` must be a live context from this shim.
    pub unsafe fn optimal_settings(
        &self,
        context: *mut c_void,
        output: [u32; 2],
        quality: i32,
    ) -> Result<OptimalSettings, UpscaleError> {
        let mut settings = OptimalSettings::default();
        call("ackee_ngx_rr_optimal_settings", |err, len| {
            // SAFETY: the caller promises a live context; the output and error buffers are
            // ours and sized as the call expects.
            unsafe {
                (self.optimal_settings)(
                    context,
                    output[0],
                    output[1],
                    quality,
                    &mut settings,
                    err,
                    len,
                )
            }
        })?;
        Ok(settings)
    }

    /// Creates a Ray Reconstruction feature on a D3D12 context.
    ///
    /// # Safety
    ///
    /// `context` must be a live D3D12 context from this shim.
    pub unsafe fn d3d12_create(
        &self,
        context: *mut c_void,
        desc: &RrCreate,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        call("ackee_ngx_d3d12_create_rr", |err, len| {
            // SAFETY: the caller promises a live context; the description and outputs are ours.
            unsafe { (self.d3d12_create)(context, desc, &mut feature, err, len) }
        })?;
        Ok(feature)
    }

    /// Evaluates Ray Reconstruction on a D3D12 context's queue.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, and the images must be live
    /// `ID3D12Resource*`s (or null where optional) in the states `ackee_ngx.h` describes.
    pub unsafe fn d3d12_evaluate(
        &self,
        context: *mut c_void,
        feature: *mut c_void,
        images: &D3d12RrImages,
        frame: &RrFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_rr", |err, len| {
            // SAFETY: the caller promises live objects in the right states; the image list,
            // the frame and the error buffer are ours.
            unsafe { (self.d3d12_evaluate)(context, feature, images, frame, err, len) }
        })
    }

    /// Records a Ray Reconstruction feature's creation into a Vulkan command buffer.
    ///
    /// # Safety
    ///
    /// `context` must be a live Vulkan context and `command_buffer` a `VkCommandBuffer` in the
    /// recording state on its device.
    pub unsafe fn vulkan_create(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: &RrCreate,
    ) -> Result<*mut c_void, UpscaleError> {
        let mut feature = std::ptr::null_mut();
        call("ackee_ngx_vulkan_create_rr", |err, len| {
            // SAFETY: as the caller promises; the description and outputs are ours.
            unsafe { (self.vulkan_create)(context, command_buffer, desc, &mut feature, err, len) }
        })?;
        Ok(feature)
    }

    /// Records a Ray Reconstruction evaluation into a Vulkan command buffer.
    ///
    /// # Safety
    ///
    /// As [`RrEntryPoints::vulkan_create`], `feature` must belong to `context`, and every image
    /// `images` points at must be live, in the layouts `ackee_ngx.h` describes, and stay alive
    /// until the command buffer has executed.
    pub unsafe fn vulkan_evaluate(
        &self,
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        images: &VkRrImages,
        frame: &RrFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_vulkan_evaluate_rr", |err, len| {
            // SAFETY: as the caller promises; the image list, frame and error buffer are ours.
            unsafe {
                (self.vulkan_evaluate)(context, command_buffer, feature, images, frame, err, len)
            }
        })
    }
}

impl OnListEntryPoints {
    /// Records one DLSS evaluation into a D3D12 command list.
    ///
    /// # Safety
    ///
    /// `context` and `feature` must be live and belong together, `command_list` must be an
    /// `ID3D12GraphicsCommandList*` of the context's device in the recording state, and the
    /// images must be live `ID3D12Resource*`s in the states `ackee_ngx.h` describes when the
    /// list executes, and stay alive until it has.
    #[expect(clippy::too_many_arguments, reason = "mirrors the C call")]
    pub unsafe fn dlss(
        &self,
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        colour: *mut c_void,
        depth: *mut c_void,
        motion: *mut c_void,
        exposure: *mut c_void,
        output: *mut c_void,
        frame: &DlssFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_dlss_on_list", |err, len| {
            // SAFETY: as the caller promises; the frame and the error buffer are ours.
            unsafe {
                (self.dlss)(
                    context,
                    command_list,
                    feature,
                    colour,
                    depth,
                    motion,
                    exposure,
                    output,
                    frame,
                    err,
                    len,
                )
            }
        })
    }

    /// Records one Ray Reconstruction evaluation into a D3D12 command list.
    ///
    /// # Safety
    ///
    /// As [`OnListEntryPoints::dlss`], for the images `images` names (null where optional).
    pub unsafe fn rr(
        &self,
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        images: &D3d12RrImages,
        frame: &RrFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_rr_on_list", |err, len| {
            // SAFETY: as the caller promises; the image list, frame and error buffer are ours.
            unsafe { (self.rr)(context, command_list, feature, images, frame, err, len) }
        })
    }

    /// Records one Frame Generation evaluation into a D3D12 command list.
    ///
    /// # Safety
    ///
    /// As [`OnListEntryPoints::dlss`], for the images `images` names (null where optional).
    pub unsafe fn fg(
        &self,
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        images: &D3d12FgImages,
        frame: &FgFrame,
    ) -> Result<(), UpscaleError> {
        call("ackee_ngx_d3d12_evaluate_fg_on_list", |err, len| {
            // SAFETY: as the caller promises; the image list, frame and error buffer are ours.
            unsafe { (self.fg)(context, command_list, feature, images, frame, err, len) }
        })
    }
}
