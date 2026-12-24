//! NVIDIA DLSS Super Resolution and DLAA through `ackee_ngx`, a C shim over NGX that is loaded
//! at run time (Phase 22, milestone 22e), with Ray Reconstruction (22f) and Frame Generation
//! (22g) on the same shim.
//!
//! The engine builds and runs without DLSS: [`Dlss::new`] returns
//! [`UpscaleError::Unavailable`] with the reason whenever it cannot run -- another vendor's GPU,
//! a backend other than D3D12 or Vulkan, a platform other than Windows, no `ackee_ngx.dll`
//! (or one built without the DLSS SDK), no `nvngx_dlss.dll` beside it, an old driver, or a
//! Vulkan device created without the extensions NGX needs. [`probe`] answers the cheap part of
//! that question from an adapter's info before any device exists.
//!
//! # Where the shim comes from
//!
//! `ackee_ngx.dll` is built by `cargo build -p ackee_ngx` with `DLSS_SDK` naming NVIDIA's DLSS
//! SDK, and NVIDIA's `nvngx_dlss.dll` is copied beside it by `scripts/fetch-dlss.ps1`. The shim
//! is looked for in `ACKEE_DLSS_DIR`, then the executable's directory, then (for test binaries
//! in `target/<profile>/deps`) the profile directory. NGX looks for `nvngx_dlss.dll` beside the
//! executable and beside the shim. [`files`] says which of them are here, and finds an SDK that
//! is on the computer but was never set up.
//!
//! # Conventions
//!
//! The crate's inputs convert to NGX's like this:
//!
//! - **Motion**: ours is an NDC delta, current minus previous, +y up. NGX wants render pixels
//!   pointing from the current pixel to where it was last frame, +y down. Since
//!   `previous_uv = uv - motion * (0.5, -0.5)`, the pixel vector is
//!   `motion * (-render_width / 2, +render_height / 2)`, which is NGX's motion vector scale.
//!   This is the conversion in the programming guide's own dense-motion resolve shader
//!   (`Velocity * float2(0.5, -0.5) * ViewSize`, negated), and the moving-disk test checks it.
//! - **Jitter**: ours is the projection offset in render pixels, +y up. NGX's is in render
//!   pixels with the motion vectors' axes (+y down) and the same sense as the projection
//!   offset (NVIDIA's samples pass the offset they translate clip space by, with y flipped),
//!   so it is `(jitter.x, -jitter.y)`. A static scene converging sharply depends on this sign,
//!   and the tests compare it against the flipped one.
//! - **Depth** is 0 near and 1 far, not inverted; **colour** is linear HDR (the HDR flag);
//!   motion is at the render size (the low-resolution flag) with the jitter removed.
//! - **Exposure** goes in as a 1×1 `R32Float` texture holding [`UpscaleInputs::exposure`], which
//!   the programming guide prefers to DLSS's own auto-exposure.
//! - **Quality**: [`Quality::Native`] (render size equal to the output size) is DLAA; the other
//!   modes map to NGX's MaxQuality, Balanced, MaxPerf and UltraPerformance. The feature is
//!   created at the render size NGX recommends for the mode ([`Dlss::optimal_render_size`])
//!   and evaluated at whatever render size inside the mode's range the renderer drew at.
//!   `sharpness` is ignored: NGX's sharpening is deprecated.
//!
//! # How an evaluation reaches the GPU
//!
//! wgpu 30 forbids mixing its own commands with raw backend commands in one encoder, so
//! [`Dlss`] cannot record NGX's work into the caller's encoder. Since 28e it records it into an
//! encoder of its own and splices that into the frame ([`Upscaler::record_into`],
//! [`crate::FrameCommands`]):
//!
//! 1. A one-workgroup compute pass goes into the frame's encoder that binds the inputs as
//!    sampled textures and the output as a storage texture. That is how wgpu is made to put
//!    them in the states NGX requires -- `NON_PIXEL_SHADER_RESOURCE` and `UNORDERED_ACCESS` on
//!    D3D12, `SHADER_READ_ONLY_OPTIMAL` and `GENERAL` on Vulkan -- because wgpu leaves a
//!    resource in its last use's state at the end of a command buffer.
//! 2. NGX records the evaluation into the raw command list of a fresh wgpu encoder
//!    ([`wgpu::CommandEncoder::as_hal_mut`]): the `ID3D12GraphicsCommandList` the engine's
//!    patched wgpu-hal hands out (`raw_command_list`) through the shim's interface-6 entry
//!    points on D3D12, the `VkCommandBuffer` on Vulkan. That command buffer is spliced into the
//!    frame straight after what was recorded so far. NGX puts every resource back in the state
//!    it found it in, so wgpu's tracking stays true.
//! 3. The same compute pass goes into the frame's next encoder. That makes it the textures'
//!    last use in the submission, so none is freed while NGX's work may still read it, and
//!    orders the frame's later work after NGX's writes to the output.
//!
//! Nothing is submitted early: the frame goes to the GPU in one submission, in the order it was
//! recorded, as it does with FSR.
//!
//! **The submitting path.** Before 28e, step 2 submitted the frame so far and then NGX's work on
//! its own -- on D3D12 the shim records into a command list of its own and executes it on
//! wgpu's queue. That path remains for an `ackee_ngx.dll` older than interface 6 on D3D12, and
//! for `ACKEE_DLSS_SPLICE=off` (or [`set_splicing`]) on both APIs, which is the escape hatch:
//! [`Upscaler::submits`] says when it is taken, so a renderer can submit everything before the
//! upscaler first. [`Upscaler::record`], which has only the caller's encoder, splices by
//! submitting that encoder and then NGX's command buffer, as before.
//!
//! # The model: Transformer or CNN
//!
//! [`Dlss::set_model`] chooses the network Super Resolution runs through NGX's render presets:
//! NGX's default ([`DlssModel::Auto`]), the Transformer model or the older CNN model, which
//! NVIDIA has deprecated but still ships. The preset is read when the feature is created, so a
//! new model recreates the feature the way a new quality mode does: one frame with its history
//! reset. NGX cannot be asked which preset a feature runs, so a CNN request is checked by the
//! video memory NGX reports, and [`Dlss::active_model`] says what came of it. The [`model`]
//! module has the presets and why they were chosen.
//!
//! # Ray Reconstruction
//!
//! [`DlssRayReconstruction`] (milestone 22f) denoises and upscales noisy ray-traced lighting in
//! one pass, guided by the albedos, normal and roughness in [`RayReconstructionGuides`]. It
//! needs shim interface 2 (an interface-1 `ackee_ngx.dll` still serves [`Dlss`]) and
//! `nvngx_dlssd.dll` beside the shim, and it records the way [`Dlss`] does. Its module
//! documentation lists what the renderer must write.
//!
//! # Frame Generation
//!
//! [`DlssFrameGeneration`] (milestone 22g) generates a frame halfway between two rendered ones
//! and implements [`crate::frame_generation::FrameGenerator`], taking the same inputs as the
//! FSR 3 generator. It needs shim interface 3, `nvngx_dlssg.dll` beside the shim, an RTX 40
//! series GPU or later and hardware-accelerated GPU scheduling, and it records the way [`Dlss`]
//! does. Besides the trait's inputs it wants the camera's matrices
//! ([`FrameGenerationCamera`], through [`DlssFrameGeneration::set_camera`]); its module
//! documentation says how the inputs map onto NGX's and what presenting is left to the engine.

mod dlssg;
#[cfg(windows)]
mod dlssg_native;
pub mod files;
pub mod model;
mod ray_reconstruction;
#[cfg(windows)]
mod rr_native;
#[cfg(windows)]
mod shim;
#[cfg(windows)]
pub mod sl_generation;
#[cfg(windows)]
mod sl_native;
#[cfg(windows)]
mod sl_rr;
#[cfg(windows)]
pub mod streamline;
#[cfg(windows)]
mod vulkan;

use crate::{Quality, UpscaleError, UpscaleInputs, Upscaler};

pub use dlssg::{DlssFrameGeneration, FrameGenerationCamera};
pub use model::DlssModel;
pub use ray_reconstruction::{
    DlssRayReconstruction, NormalRoughness, RayReconstructionGuides, RayReconstructionMatrices,
    SKY_DIFFUSE_ALBEDO, SKY_HIT_DISTANCE, SPECULAR_ALBEDO_WGSL,
};
pub use vulkan_api::*;

/// NVIDIA's PCI vendor id.
pub const NVIDIA_VENDOR: u32 = 0x10DE;

/// Whether DLSS could run on an adapter, answered without a device: an NVIDIA GPU, the D3D12 or
/// Vulkan backend, Windows, and a loadable `ackee_ngx.dll` built with the SDK. The rest (the
/// driver, `nvngx_dlss.dll`, Vulkan extensions) is only known once [`Dlss::new`] initialises
/// NGX on a device.
pub fn probe(adapter_info: &wgpu::AdapterInfo) -> Result<(), UpscaleError> {
    probe_adapter(adapter_info)?;
    library().map(|_| ())
}

/// The part of [`probe`] that is about the GPU and not about files: an NVIDIA GPU on a backend
/// DLSS runs on. Where this fails, no library on the machine would make a difference.
pub fn probe_adapter(adapter_info: &wgpu::AdapterInfo) -> Result<(), UpscaleError> {
    if adapter_info.vendor != NVIDIA_VENDOR {
        return Err(UpscaleError::Unavailable(format!(
            "DLSS needs an NVIDIA GPU; {} is vendor {:#06x}",
            adapter_info.name, adapter_info.vendor
        )));
    }
    if !matches!(
        adapter_info.backend,
        wgpu::Backend::Dx12 | wgpu::Backend::Vulkan
    ) {
        return Err(UpscaleError::Unavailable(format!(
            "DLSS runs on D3D12 and Vulkan; {} is on {:?}",
            adapter_info.name, adapter_info.backend
        )));
    }
    Ok(())
}

/// Loads `ackee_ngx.dll` from the usual places (see the module documentation) and returns
/// where it was found, or why it could not be used.
pub fn library() -> Result<std::path::PathBuf, UpscaleError> {
    #[cfg(windows)]
    {
        shim::load(&shim::search_directories()).map(|shim| shim.path.clone())
    }
    #[cfg(not(windows))]
    {
        Err(not_windows())
    }
}

/// The game's NGX project id, from [`set_project_id`].
static PROJECT_ID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Names the NGX project id the game identifies itself to NVIDIA's driver with (`[project]
/// dlss_project_id` in `ackee.toml`), for every NGX device initialised from now on.
///
/// NGX asks an engine without an NVIDIA application id for a GUID-like project id, and the
/// driver keeps its per-application settings, and NVIDIA any per-application fix or switch,
/// under it (the DLSS programming guide, section 5.2.1). So each game names its own: one id
/// shared by every Ackee game would make them all one application to the driver. Until a game
/// names one, NGX is given the id Ackee was built with. A shim older than interface 4 cannot
/// take one and keeps Ackee's.
pub fn set_project_id(id: &str) -> Result<(), UpscaleError> {
    if !is_project_id(id) {
        return Err(UpscaleError::Failed(format!(
            "`{id}` is not an NGX project id (8-4-4-4-12 hexadecimal digits)"
        )));
    }
    *PROJECT_ID
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(id.to_ascii_lowercase());
    Ok(())
}

/// The id [`set_project_id`] named, if any.
pub fn project_id() -> Option<String> {
    PROJECT_ID
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Whether `text` is GUID-like as NGX checks a project id: 8-4-4-4-12 hexadecimal digits.
pub fn is_project_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// [`set_splicing`]'s choice: 0 while none was made, 1 on, 2 off.
static SPLICING: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Chooses whether DLSS objects created from now on splice NGX's work into the frame (28e;
/// see the module documentation) or take the older path that submits the frame so far first.
/// `None` goes back to `ACKEE_DLSS_SPLICE`, which is on unless it says `off`.
pub fn set_splicing(splicing: Option<bool>) {
    let value = match splicing {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    SPLICING.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Whether DLSS objects created now splice NGX's work into the frame where the shim allows it:
/// [`set_splicing`]'s choice, else `ACKEE_DLSS_SPLICE` (on unless `off`, `0` or `false`).
pub fn splicing() -> bool {
    match SPLICING.load(std::sync::atomic::Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => !ackee_core::cvar::forced_off("r.dlss_splice"),
    }
}

#[cfg(not(windows))]
fn not_windows() -> UpscaleError {
    UpscaleError::Unavailable("DLSS is built for Windows only".to_owned())
}

/// DLSS Super Resolution (and DLAA at 1:1) as an [`Upscaler`]. See the module documentation.
pub struct Dlss {
    #[cfg(windows)]
    inner: Runtime,
    #[cfg(not(windows))]
    inner: std::convert::Infallible,
}

/// What runs DLSS: Streamline, or the NGX shim where Streamline does not serve the device.
#[cfg(windows)]
enum Runtime {
    Streamline(Box<sl_native::Inner>),
    Ngx(Box<native::Inner>),
}

/// Reads or calls the same member of whichever runtime there is.
#[cfg(windows)]
macro_rules! runtime {
    ($inner:expr, $name:ident => $body:expr) => {
        match $inner {
            Runtime::Streamline($name) => $body,
            Runtime::Ngx($name) => $body,
        }
    };
}

impl std::fmt::Debug for Dlss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dlss").finish_non_exhaustive()
    }
}

impl Dlss {
    /// Initialises NGX on `device` and checks DLSS can run there, loading the shim from the
    /// usual places.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            if let Some(streamline) = streamline::serving(device) {
                return Ok(Self {
                    inner: Runtime::Streamline(Box::new(sl_native::Inner::new(
                        streamline, device,
                    )?)),
                });
            }
            Self::new_with_shim_from(device, queue, &shim::search_directories())
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue);
            Err(not_windows())
        }
    }

    /// [`Dlss::new`], loading the shim from `directory` only.
    pub fn new_with_shim_dir(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        directory: &std::path::Path,
    ) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            Self::new_with_shim_from(device, queue, &[directory.to_path_buf()])
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, directory);
            Err(not_windows())
        }
    }

    #[cfg(windows)]
    fn new_with_shim_from(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        directories: &[std::path::PathBuf],
    ) -> Result<Self, UpscaleError> {
        let shim = shim::load(directories)?;
        Ok(Self {
            inner: Runtime::Ngx(Box::new(native::Inner::new(shim, device, queue)?)),
        })
    }

    /// What runs DLSS here: `"streamline"` or `"ngx"`.
    pub fn runtime(&self) -> &'static str {
        #[cfg(windows)]
        {
            match self.inner {
                Runtime::Streamline(_) => "streamline",
                Runtime::Ngx(_) => "ngx",
            }
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The backend DLSS runs on: [`wgpu::Backend::Dx12`] or [`wgpu::Backend::Vulkan`].
    pub fn backend(&self) -> wgpu::Backend {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.backend())
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The quality mode the feature is created for when the render size is below the output
    /// size (at 1:1 it is always DLAA). [`Quality::Quality`] by default.
    pub fn quality(&self) -> Quality {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.quality)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// Chooses the quality mode; the feature is recreated on the next frame if it changes.
    pub fn set_quality(&mut self, quality: Quality) {
        #[cfg(windows)]
        {
            runtime!(&mut self.inner, inner => inner.quality = quality);
        }
        #[cfg(not(windows))]
        {
            let _ = quality;
            match self.inner {}
        }
    }

    /// The Super Resolution model asked for ([`DlssModel::Auto`] by default).
    pub fn model(&self) -> DlssModel {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.model)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// Chooses the Super Resolution model; the feature is recreated on the next frame if the
    /// preset it asks for in the mode drawing changes, which resets its history for that frame.
    pub fn set_model(&mut self, model: DlssModel) {
        #[cfg(windows)]
        {
            runtime!(&mut self.inner, inner => inner.model = model);
        }
        #[cfg(not(windows))]
        {
            let _ = model;
            match self.inner {}
        }
    }

    /// The model the live feature runs: [`DlssModel::Transformer`] or [`DlssModel::Cnn`], never
    /// `Auto`; `None` before the first frame. It is [`DlssModel::Transformer`] for a CNN request
    /// NGX did not take -- a DLSS library without the CNN presets, a driver-side override, or a
    /// shim older than interface 5 -- which is what a menu shows as "CNN isn't available".
    /// NGX's default presets in the SDK Ackee builds against are all Transformer ones, so
    /// [`DlssModel::Auto`] reads as the Transformer model.
    pub fn active_model(&self) -> Option<DlssModel> {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.active()).map(|(model, _)| model)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The Super Resolution render preset the live feature was created with (a
    /// [`model::preset`] value; 0 is NGX's default), or `None` before the first frame.
    pub fn active_preset(&self) -> Option<u32> {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.active()).map(|(_, preset)| preset)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The video memory NGX's DLSS Super Resolution library holds in this process, in bytes:
    /// every live feature's. `None` where the shim (older than interface 5) or the library
    /// cannot say.
    pub fn vram_bytes(&self) -> Option<u64> {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.vram_bytes())
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The render size NGX recommends for `quality` at `output` (the output itself for
    /// [`Quality::Native`]), or `None` when NGX does not offer the mode there.
    pub fn optimal_render_size(&self, output: [u32; 2], quality: Quality) -> Option<[u32; 2]> {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.optimal_render_size(output, quality))
        }
        #[cfg(not(windows))]
        {
            let _ = (output, quality);
            match self.inner {}
        }
    }

    /// The inclusive range of render sizes NGX evaluates `quality` at, at `output`, without
    /// recreating the feature (its dynamic resolution): `(min, max)`, or `None` where NGX does
    /// not offer the mode. [`Quality::Native`] asks for the range of the mode a frame below
    /// the output is drawn with, [`Quality::default`]; a frame at the output's own size is
    /// DLAA, which is another feature.
    pub fn render_size_range(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<([u32; 2], [u32; 2])> {
        #[cfg(windows)]
        {
            let quality = match quality {
                Quality::Native => Quality::default(),
                other => other,
            };
            runtime!(&self.inner, inner => inner.render_size_range(output, quality))
        }
        #[cfg(not(windows))]
        {
            let _ = (output, quality);
            match self.inner {}
        }
    }
}

impl Upscaler for Dlss {
    fn name(&self) -> &'static str {
        "dlss"
    }

    /// Records one frame's upscale. Having only `encoder`, it submits what `encoder` holds and
    /// then NGX's work, and carries on in a fresh encoder (see the module documentation);
    /// [`Upscaler::record_into`] submits nothing.
    fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            let mut frame = crate::SubmittingEncoder {
                device,
                queue,
                encoder,
            };
            runtime!(&mut self.inner, inner => inner.record(device, queue, &mut frame, inputs))
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, encoder, inputs);
            match self.inner {}
        }
    }

    fn record_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn crate::FrameCommands,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            runtime!(&mut self.inner, inner => inner.record(device, queue, frame, inputs))
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, frame, inputs);
            match self.inner {}
        }
    }

    fn submits(&self) -> bool {
        #[cfg(windows)]
        {
            match &self.inner {
                Runtime::Streamline(_) => false,
                Runtime::Ngx(ngx) => !ngx.splices(),
            }
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }
}

/// The Vulkan side: NGX needs instance and device extensions that wgpu does not enable on its
/// own, so a renderer that wants DLSS on Vulkan creates its instance and device through these.
mod vulkan_api {
    use crate::UpscaleError;
    use std::ffi::CString;

    /// The Vulkan instance extensions NGX needs for DLSS.
    pub fn vulkan_instance_extensions() -> Result<Vec<CString>, UpscaleError> {
        #[cfg(windows)]
        {
            super::vulkan::instance_extensions()
        }
        #[cfg(not(windows))]
        {
            Err(super::not_windows())
        }
    }

    /// The Vulkan device extensions NGX needs for DLSS on `adapter` (a Vulkan adapter).
    pub fn vulkan_device_extensions(adapter: &wgpu::Adapter) -> Result<Vec<CString>, UpscaleError> {
        #[cfg(windows)]
        {
            super::vulkan::device_extensions(adapter)
        }
        #[cfg(not(windows))]
        {
            let _ = adapter;
            Err(super::not_windows())
        }
    }

    /// A Vulkan-only wgpu instance with the instance extensions NGX needs enabled (those the
    /// loader offers). The display handle in `desc` is not used, as Vulkan does not use it.
    pub fn create_vulkan_instance(
        desc: &wgpu::InstanceDescriptor,
    ) -> Result<wgpu::Instance, UpscaleError> {
        #[cfg(windows)]
        {
            super::vulkan::create_instance(desc)
        }
        #[cfg(not(windows))]
        {
            let _ = desc;
            Err(super::not_windows())
        }
    }

    /// A device on a Vulkan `adapter` with the device extensions NGX needs enabled (those the
    /// adapter offers), as [`wgpu::Adapter::request_device`] would create it otherwise.
    pub fn request_vulkan_device(
        adapter: &wgpu::Adapter,
        desc: &wgpu::DeviceDescriptor<'_>,
    ) -> Result<(wgpu::Device, wgpu::Queue), UpscaleError> {
        #[cfg(windows)]
        {
            super::vulkan::request_device(adapter, desc)
        }
        #[cfg(not(windows))]
        {
            let _ = (adapter, desc);
            Err(super::not_windows())
        }
    }
}

#[cfg(windows)]
mod native;
