//! DLSS through NVIDIA Streamline (Phase 117a, ADR 0149): starting it, making the wgpu instance
//! and device it serves, and what the features share each frame.
//!
//! Streamline has to be there before the graphics device is: [`create_instance`] starts it and
//! makes the wgpu instance through it, and [`adopt`] tells it which device it serves. From then
//! on [`super::Dlss`], [`super::DlssRayReconstruction`] and the window's Frame Generation run
//! on it for that device, and for no other: Streamline serves one device in a process.
//!
//! **One set of camera constants a frame.** Every feature of Streamline's reads the same
//! constants, found by the frame's number and the viewport's, and they may be set once in a
//! frame. So the renderer numbers its frames ([`begin_frame`], with the number its latency
//! markers carry too) and hands over the camera there; whichever feature records first sets the
//! constants, and the rest of the frame's features find them. A caller that numbers nothing (a
//! test) gets a new number with each frame it records.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use ackee_streamline::{Api, Feature, Options, Streamline, Token, sys};
use ash::vk::Handle as _;
use windows_core::Interface as _;

use super::FrameGenerationCamera;
use crate::{UpscaleError, UpscaleInputs};

type Dx12 = wgpu::hal::api::Dx12;
type Vulkan = wgpu::hal::api::Vulkan;

/// The id a game that names none of its own identifies itself to NVIDIA's driver with.
const ACKEE_PROJECT_ID: &str = "7c9d4a52-3b1e-4f0a-9c68-2f5b8f6e1d37";

/// The viewport the window's frame is drawn in: Frame Generation's inputs are looked for here.
pub const MAIN_VIEWPORT: u32 = 0;

/// The device Streamline serves: its `VkDevice` or `ID3D12Device*`, 0 before there is one.
static SERVED: AtomicU64 = AtomicU64::new(0);

fn unavailable(why: impl std::fmt::Display) -> UpscaleError {
    UpscaleError::Unavailable(why.to_string())
}

pub(super) fn failed(error: ackee_streamline::CallFailed) -> UpscaleError {
    UpscaleError::Failed(error.to_string())
}

/// Where Streamline's files are, if they are where the engine looks for NVIDIA's.
pub fn directory() -> Option<PathBuf> {
    ackee_streamline::find(&super::files::search_directories())
}

fn start(api: Api, features: &[Feature]) -> Result<&'static Streamline, UpscaleError> {
    let directory =
        directory().ok_or_else(|| unavailable("no sl.interposer.dll beside the executable"))?;
    let directory = std::path::absolute(&directory).map_err(unavailable)?;
    Streamline::start(&Options {
        directory,
        api,
        features: features.to_vec(),
        project_id: super::project_id().unwrap_or_else(|| ACKEE_PROJECT_ID.to_owned()),
        engine_version: env!("CARGO_PKG_VERSION").to_owned(),
        allow_updates: false,
    })
    .map_err(unavailable)
}

/// Starts Streamline with `features` and makes a wgpu instance of one backend -- Vulkan where
/// `desc` allows it, else D3D12 -- whose devices and swapchains go through it.
pub fn create_instance(
    desc: &wgpu::InstanceDescriptor,
    features: &[Feature],
) -> Result<wgpu::Instance, UpscaleError> {
    let hal_desc = wgpu::hal::InstanceDescriptor {
        name: "ackee",
        flags: desc.flags,
        memory_budget_thresholds: desc.memory_budget_thresholds,
        backend_options: desc.backend_options.clone(),
        telemetry: None,
        display: None,
    };
    if desc.backends.contains(wgpu::Backends::VULKAN) {
        let streamline = start(Api::Vulkan, features)?;
        // SAFETY: the interposer is loaded for the life of the process, exports the loader's
        // entry points and forwards what it does not watch to the loader.
        let entry = unsafe { ash::Entry::load_from(streamline.interposer()) }
            .map_err(|error| unavailable(format!("the interposer has no Vulkan: {error}")))?;
        // SAFETY: as above, and no callback is given.
        let instance =
            unsafe { wgpu::hal::vulkan::Instance::init_with_entry(entry, &hal_desc, None) }
                .map_err(|error| {
                    unavailable(format!("no Vulkan instance through Streamline: {error}"))
                })?;
        // SAFETY: the instance was just made by wgpu-hal and is handed over whole.
        return Ok(unsafe { wgpu::Instance::from_hal::<Vulkan>(instance) });
    }
    if desc.backends.contains(wgpu::Backends::DX12) {
        start(Api::D3d12, features)?;
        // SAFETY: making a D3D12 instance has no precondition.
        let mut instance =
            unsafe { <wgpu::hal::dx12::Instance as wgpu::hal::Instance>::init(&hal_desc) }
                .map_err(|error| unavailable(format!("no D3D12 instance: {error}")))?;
        instance.set_interposer(wgpu::hal::dx12::Interposer {
            device_opened,
            upgrade,
        });
        // SAFETY: as for Vulkan.
        return Ok(unsafe { wgpu::Instance::from_hal::<Dx12>(instance) });
    }
    Err(unavailable("Streamline runs on Vulkan and D3D12"))
}

/// wgpu-hal is opening a D3D12 device made from an instance of [`create_instance`]'s.
///
/// # Safety
///
/// `device` is a live `ID3D12Device`.
unsafe fn device_opened(device: *mut c_void) {
    // A second device beside the one it serves is made without it.
    if serves_any() {
        return;
    }
    if let Some(streamline) = Streamline::current() {
        // SAFETY: the caller's promise.
        if let Err(error) = unsafe { streamline.set_d3d12_device(device) } {
            tracing::warn!(%error, "Streamline did not take the D3D12 device; going on without it");
            streamline.give_up(format!("Streamline did not take the D3D12 device: {error}"));
        }
    }
}

/// Puts Streamline's proxy in front of a D3D12 or DXGI interface.
///
/// # Safety
///
/// `interface` points at a live interface pointer whose reference the caller owns.
unsafe fn upgrade(interface: *mut *mut c_void) -> bool {
    let Some(streamline) = Streamline::current() else {
        return false;
    };
    // SAFETY: the caller's promise.
    match unsafe { streamline.upgrade(interface) } {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "Streamline has no proxy for an interface");
            false
        }
    }
}

/// The raw device behind `device`, as a number to compare.
fn raw_device(device: &wgpu::Device) -> Option<u64> {
    // SAFETY: the device is only read for its handle.
    if let Some(hal) = unsafe { device.as_hal::<Vulkan>() } {
        return Some(hal.raw_device().handle().as_raw());
    }
    // SAFETY: as above.
    unsafe { device.as_hal::<Dx12>() }.map(|hal| hal.raw_device().as_raw() as u64)
}

/// Holds the device Streamline serves, and shuts Streamline down when dropped.
///
/// Streamline has to stop before its device is destroyed, or the process crashes on its way out.
/// So this keeps the device alive, waits for the GPU, stops Streamline and only then lets go.
/// Whatever records with Streamline (a [`super::Dlss`]) may be dropped before or after it.
#[derive(Debug)]
pub struct Session {
    device: wgpu::Device,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        if let Some(streamline) = Streamline::current() {
            streamline.shut_down();
        }
        SERVED.store(0, Ordering::Release);
    }
}

/// Takes `device`, made from an instance of [`create_instance`]'s, as the one Streamline serves,
/// for as long as the session returned is kept. `None` where Streamline does not run, or serves
/// a device already.
#[must_use = "Streamline stops when the session is dropped"]
pub fn adopt(device: &wgpu::Device) -> Option<Session> {
    Streamline::current()?;
    let raw = raw_device(device)?;
    SERVED
        .compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    Some(Session {
        device: device.clone(),
    })
}

/// Whether Streamline serves a device.
pub fn serves_any() -> bool {
    SERVED.load(Ordering::Acquire) != 0
}

/// Streamline, where it runs and serves `device`.
pub fn serving(device: &wgpu::Device) -> Option<&'static Streamline> {
    let streamline = Streamline::current()?;
    let served = SERVED.load(Ordering::Acquire);
    (served != 0 && raw_device(device) == Some(served)).then_some(streamline)
}

/// Whether `feature` runs on `adapter`, which came from an instance of [`create_instance`]'s.
pub fn supported(adapter: &wgpu::Adapter, feature: Feature) -> Result<(), UpscaleError> {
    let streamline =
        Streamline::current().ok_or_else(|| unavailable("Streamline is not running"))?;
    // SAFETY: the adapter is only read for its handle, used while it is alive.
    if let Some(hal) = unsafe { adapter.as_hal::<Vulkan>() } {
        let physical = hal.raw_physical_device().as_raw() as usize as *mut c_void;
        // SAFETY: the physical device is live and of an instance made through the interposer.
        return unsafe { streamline.supported_on_vulkan(feature, physical) }.map_err(unavailable);
    }
    // SAFETY: as above.
    let Some(hal) = (unsafe { adapter.as_hal::<Dx12>() }) else {
        return Err(unavailable("the adapter is on neither Vulkan nor D3D12"));
    };
    // SAFETY: the adapter is live.
    let desc = unsafe { hal.as_raw().GetDesc2() }.map_err(unavailable)?;
    let mut luid = [0u8; 8];
    luid[..4].copy_from_slice(&desc.AdapterLuid.LowPart.to_le_bytes());
    luid[4..].copy_from_slice(&desc.AdapterLuid.HighPart.to_le_bytes());
    streamline
        .supported_on_adapter(feature, luid)
        .map_err(unavailable)
}

/// The frame being recorded.
struct Frame {
    number: u32,
    /// The renderer numbers its frames.
    numbered: bool,
    camera: Option<FrameGenerationCamera>,
    /// The viewports whose constants this frame has.
    set: Vec<u32>,
}

static FRAME: Mutex<Frame> = Mutex::new(Frame {
    number: 0,
    numbered: false,
    camera: None,
    set: Vec::new(),
});

/// Starts recording the frame numbered `number`, seen by `camera`.
pub fn begin_frame(number: u32, camera: Option<FrameGenerationCamera>) {
    let mut frame = FRAME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !frame.numbered || frame.number != number {
        frame.set.clear();
    }
    frame.number = number;
    frame.numbered = true;
    frame.camera = camera;
}

/// What a frame's constants say besides its camera.
#[derive(Clone, Copy, Debug)]
pub(super) struct FrameView {
    /// In render pixels, +y up.
    pub(super) jitter: [f32; 2],
    pub(super) output_size: [u32; 2],
    pub(super) near: f32,
    pub(super) far: f32,
    pub(super) vertical_fov: f32,
}

impl From<&UpscaleInputs<'_>> for FrameView {
    fn from(inputs: &UpscaleInputs<'_>) -> Self {
        Self {
            jitter: inputs.jitter,
            output_size: inputs.output_size,
            near: inputs.near,
            far: inputs.far,
            vertical_fov: inputs.vertical_fov,
        }
    }
}

/// The token of the frame being recorded, with its constants set for `viewport` from the
/// feature's inputs, seen by the camera [`begin_frame`] gave, or else by `camera`.
pub(super) fn frame_token(
    streamline: &Streamline,
    viewport: u32,
    view: &FrameView,
    camera: Option<FrameGenerationCamera>,
    reset: bool,
) -> Result<Token, UpscaleError> {
    let mut frame = FRAME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if frame.set.contains(&viewport) {
        if frame.numbered {
            // This viewport's constants are set already: another feature's, this frame.
            return streamline.token(frame.number).map_err(failed);
        }
        frame.number = frame.number.wrapping_add(1);
        frame.set.clear();
    }
    let token = streamline.token(frame.number).map_err(failed)?;
    let constants = constants(view, frame.camera.or(camera).as_ref(), reset)?;
    streamline
        .set_constants(&constants, token, viewport)
        .map_err(failed)?;
    frame.set.push(viewport);
    Ok(token)
}

/// `glam`'s column-major array of a matrix for column vectors is, read by rows, the same
/// transform's matrix for row vectors, which is what Streamline takes.
pub(super) fn rows(matrix: [f32; 16]) -> sys::Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[row * 4 + column]))
}

const IDENTITY: sys::Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

fn constants(
    view: &FrameView,
    camera: Option<&FrameGenerationCamera>,
    reset: bool,
) -> Result<sys::Constants, UpscaleError> {
    use sys::Structure as _;
    let aspect = view.output_size[0] as f32 / view.output_size[1].max(1) as f32;
    let camera =
        super::camera::camera_constants(camera, view.near, view.far, view.vertical_fov, aspect)?;
    Ok(sys::Constants {
        header: sys::Constants::header(),
        view_to_clip: rows(camera.view_to_clip),
        clip_to_view: rows(camera.clip_to_view),
        clip_to_lens_clip: IDENTITY,
        clip_to_previous_clip: rows(camera.clip_to_prev_clip),
        previous_clip_to_clip: rows(camera.prev_clip_to_clip),
        jitter: [view.jitter[0], -view.jitter[1]],
        // Ours is an NDC delta, current minus previous, +y up; Streamline multiplies by the
        // render size and wants pixels towards the previous frame, +y down.
        motion_scale: [-0.5, 0.5],
        pinhole_offset: [0.0; 2],
        camera_position: camera.position,
        camera_up: camera.up,
        camera_right: camera.right,
        camera_forward: camera.forward,
        near: view.near,
        far: view.far,
        vertical_fov: view.vertical_fov,
        aspect,
        invalid_motion: 0.0,
        depth_inverted: sys::FALSE,
        camera_motion_included: sys::TRUE,
        motion_3d: sys::FALSE,
        reset: if reset { sys::TRUE } else { sys::FALSE },
        orthographic: sys::FALSE,
        motion_dilated: sys::FALSE,
        motion_jittered: sys::FALSE,
        minimum_depth_separation: 40.0,
    })
}

/// The viewports in use, so that each upscaler has its own and the first has the main one.
static VIEWPORTS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// A viewport of Streamline's, given back when dropped.
#[derive(Debug)]
pub(super) struct Viewport(pub(super) u32);

impl Viewport {
    pub(super) fn new() -> Self {
        let mut used = VIEWPORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let free = (MAIN_VIEWPORT..)
            .find(|viewport| !used.contains(viewport))
            .expect("fewer than four billion viewports");
        used.push(free);
        Self(free)
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        VIEWPORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|viewport| *viewport != self.0);
    }
}

/// A texture as Streamline is told of it, in the state wgpu leaves one in after a compute pass
/// sampled it, or wrote it where `written`.
pub(super) fn resource(
    texture: &wgpu::Texture,
    view: &wgpu::TextureView,
    written: bool,
) -> Result<sys::Resource, UpscaleError> {
    use sys::Structure as _;
    let size = texture.size();
    let mut resource = sys::Resource {
        header: sys::Resource::header(),
        kind: 0,
        native: std::ptr::null_mut(),
        memory: std::ptr::null_mut(),
        view: std::ptr::null_mut(),
        state: 0,
        width: size.width,
        height: size.height,
        native_format: 0,
        mip_levels: texture.mip_level_count(),
        array_layers: size.depth_or_array_layers,
        gpu_address: 0,
        flags: 0,
        usage: 0,
        internal_flags: 0,
        reserved: 0,
    };
    // SAFETY: the texture is only asked which backend it is of.
    let d3d12 = unsafe { texture.as_hal::<Dx12>() }.is_some();
    if d3d12 {
        const UNORDERED_ACCESS: u32 = 0x8;
        /// Read by any shader, as wgpu-hal maps a sampled texture.
        const SHADER_RESOURCE: u32 = 0x40 | 0x80;
        resource.native = super::record::d3d12_resource(texture)?;
        resource.state = if written {
            UNORDERED_ACCESS
        } else {
            SHADER_RESOURCE
        };
        return Ok(resource);
    }
    let image = super::record::vk_image(texture, view)?;
    resource.native = image.image as usize as *mut c_void;
    resource.view = image.image_view as usize as *mut c_void;
    resource.native_format = image.format;
    resource.state = if written {
        ash::vk::ImageLayout::GENERAL
    } else {
        ash::vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
    }
    .as_raw() as u32;
    let usage = texture.usage();
    let mut flags = ash::vk::ImageUsageFlags::empty();
    for (ours, theirs) in [
        (
            wgpu::TextureUsages::TEXTURE_BINDING,
            ash::vk::ImageUsageFlags::SAMPLED,
        ),
        (
            wgpu::TextureUsages::STORAGE_BINDING,
            ash::vk::ImageUsageFlags::STORAGE,
        ),
        (
            wgpu::TextureUsages::COPY_SRC,
            ash::vk::ImageUsageFlags::TRANSFER_SRC,
        ),
        (
            wgpu::TextureUsages::COPY_DST,
            ash::vk::ImageUsageFlags::TRANSFER_DST,
        ),
        (
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            ash::vk::ImageUsageFlags::COLOR_ATTACHMENT,
        ),
    ] {
        if usage.contains(ours) {
            flags |= theirs;
        }
    }
    resource.usage = flags.as_raw();
    Ok(resource)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_vector_matrix_is_read_as_its_row_vector_one() {
        // A translation by (1, 2, 3): glam keeps it in the last column, which is the last four
        // of the array; a row-vector matrix keeps it in the last row.
        let mut translation = [0.0; 16];
        for diagonal in [0, 5, 10, 15] {
            translation[diagonal] = 1.0;
        }
        translation[12..15].copy_from_slice(&[1.0, 2.0, 3.0]);
        assert_eq!(rows(translation)[3], [1.0, 2.0, 3.0, 1.0]);
    }

    #[test]
    fn the_first_upscaler_has_the_main_viewport_and_gives_it_back() {
        let first = Viewport::new();
        let second = Viewport::new();
        assert_eq!((first.0, second.0), (MAIN_VIEWPORT, 1));
        drop(first);
        assert_eq!(Viewport::new().0, MAIN_VIEWPORT);
    }
}
