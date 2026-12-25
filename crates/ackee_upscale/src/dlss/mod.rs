//! NVIDIA DLSS: Super Resolution and DLAA ([`Dlss`]), Ray Reconstruction
//! ([`DlssRayReconstruction`]) and Frame Generation ([`sl_generation`](self)), through NVIDIA
//! Streamline (Phase 117, [ADR 0149](../../../../docs/adr/0149-nvidia-streamline.md)).
//!
//! The engine builds and runs without DLSS: [`Dlss::new`] returns
//! [`UpscaleError::Unavailable`] with the reason whenever it cannot run -- another vendor's GPU,
//! a backend other than D3D12 or Vulkan, a platform other than Windows, no Streamline beside the
//! executable, an old driver, or a device Streamline does not serve. [`probe_adapter`] answers
//! the part of that question that is about the GPU from an adapter's info, and [`files`] the
//! part that is about files.
//!
//! # Where it comes from
//!
//! `scripts/fetch-dlss.ps1` copies NVIDIA's files out of a Streamline SDK. They are looked for in
//! `ACKEE_DLSS_DIR`, then the executable's directory, then (for test binaries in
//! `target/<profile>/deps`) the profile directory. Streamline must be there before the graphics
//! device is, so whoever makes the device makes it through [`streamline`].
//!
//! # Conventions
//!
//! The crate's inputs convert to NVIDIA's like this:
//!
//! - **Motion**: ours is an NDC delta, current minus previous, +y up. DLSS wants render pixels
//!   pointing from the current pixel to where it was last frame, +y down. Since
//!   `previous_uv = uv - motion * (0.5, -0.5)`, the pixel vector is
//!   `motion * (-render_width / 2, +render_height / 2)`, which is DLSS's motion vector scale (Streamline is given the same in its
//!   normalised form).
//!   This is the conversion in the programming guide's own dense-motion resolve shader
//!   (`Velocity * float2(0.5, -0.5) * ViewSize`, negated), and the moving-disk test checks it.
//! - **Jitter**: ours is the projection offset in render pixels, +y up. DLSS's is in render
//!   pixels with the motion vectors' axes (+y down) and the same sense as the projection
//!   offset (NVIDIA's samples pass the offset they translate clip space by, with y flipped),
//!   so it is `(jitter.x, -jitter.y)`. A static scene converging sharply depends on this sign,
//!   and the tests compare it against the flipped one.
//! - **Depth** is 0 near and 1 far, not inverted; **colour** is linear HDR (the HDR flag);
//!   motion is at the render size (the low-resolution flag) with the jitter removed.
//! - **Exposure** goes in as a 1×1 `R32Float` texture holding [`UpscaleInputs::exposure`], which
//!   the programming guide prefers to DLSS's own auto-exposure.
//! - **Quality**: [`Quality::Native`] (render size equal to the output size) is DLAA; the other
//!   modes map to DLSS's MaxQuality, Balanced, MaxPerf and UltraPerformance. The feature is
//!   created at the render size DLSS recommends for the mode ([`Dlss::optimal_render_size`])
//!   and evaluated at whatever render size inside the mode's range the renderer drew at.
//!   `sharpness` is ignored: DLSS's sharpening is deprecated.
//!
//! # How an evaluation reaches the GPU
//!
//! wgpu 30 forbids mixing its own commands with raw backend commands in one encoder, so
//! [`Dlss`] cannot record NVIDIA's work into the caller's encoder. It records it into an encoder
//! of its own and splices that into the frame ([`Upscaler::record_into`],
//! [`crate::FrameCommands`]):
//!
//! 1. A one-workgroup compute pass goes into the frame's encoder that binds the inputs as
//!    sampled textures and the output as a storage texture. That is how wgpu is made to put
//!    them in the states they are tagged with -- `NON_PIXEL_SHADER_RESOURCE` and
//!    `UNORDERED_ACCESS` on D3D12, `SHADER_READ_ONLY_OPTIMAL` and `GENERAL` on Vulkan -- because
//!    wgpu leaves a resource in its last use's state at the end of a command buffer.
//! 2. Streamline records the evaluation into the raw command list of a fresh wgpu encoder
//!    ([`wgpu::CommandEncoder::as_hal_mut`]): the `ID3D12GraphicsCommandList` the engine's
//!    patched wgpu-hal hands out (`raw_command_list`), or the `VkCommandBuffer`. That command
//!    buffer is spliced into the frame straight after what was recorded so far. DLSS puts every
//!    resource back in the state it found it in, so wgpu's tracking stays true.
//! 3. The same compute pass goes into the frame's next encoder. That makes it the textures'
//!    last use in the submission, so none is freed while NVIDIA's work may still read it, and
//!    orders the frame's later work after its writes to the output.
//!
//! Nothing is submitted early: the frame goes to the GPU in one submission, in the order it was
//! recorded, as it does with FSR. [`Upscaler::record`], which has only the caller's encoder,
//! splices by submitting that encoder and then NVIDIA's command buffer.
//!
//! # The model
//!
//! [`Dlss::set_model`] chooses the network Super Resolution runs ([`DlssModel`]). It is read when
//! the feature is made, so a new model makes the feature again the way a new quality mode does:
//! one frame with its history reset. DLSS cannot be asked which it runs, so a request that is
//! not the mode's default is checked by the video memory it takes, and [`Dlss::active_model`]
//! says what came of it. The [`model`] module has the presets and why they were chosen.

mod camera;
#[cfg(windows)]
mod decode;
pub mod files;
pub mod model;
mod ray_reconstruction;
#[cfg(windows)]
mod record;
#[cfg(windows)]
pub mod sl_generation;
#[cfg(windows)]
mod sl_native;
#[cfg(windows)]
mod sl_rr;
#[cfg(windows)]
pub mod streamline;

use crate::{Quality, UpscaleError, UpscaleInputs, Upscaler};

pub use camera::FrameGenerationCamera;
pub use model::{DlssModel, Generation};
pub use ray_reconstruction::{
    DlssRayReconstruction, NormalRoughness, RayReconstructionGuides, RayReconstructionMatrices,
    SKY_DIFFUSE_ALBEDO, SKY_HIT_DISTANCE, SPECULAR_ALBEDO_WGSL,
};

/// NVIDIA's PCI vendor id.
pub const NVIDIA_VENDOR: u32 = 0x10DE;

/// Whether DLSS could run on an adapter as far as its info says: an NVIDIA GPU on a backend DLSS
/// runs on. Where this fails, no file on the machine would make a difference; where it passes,
/// whether the GPU and its driver run a feature is Streamline's to answer
/// ([`streamline::supported`]).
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

/// The game's project id, from [`set_project_id`].
static PROJECT_ID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Names the project id the game identifies itself to NVIDIA's driver with (`[project]
/// dlss_project_id` in `ackee.toml`), read when Streamline starts.
///
/// NVIDIA asks an engine without an application id of its for a GUID-like project id, and the
/// driver keeps its per-application settings, and NVIDIA any per-application fix or switch,
/// under it (the DLSS programming guide, section 5.2.1). So each game names its own: one id
/// shared by every Ackee game would make them all one application to the driver. Until a game
/// names one, NVIDIA is given Ackee's own.
pub fn set_project_id(id: &str) -> Result<(), UpscaleError> {
    if !is_project_id(id) {
        return Err(UpscaleError::Failed(format!(
            "`{id}` is not a DLSS project id (8-4-4-4-12 hexadecimal digits)"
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

/// Whether `text` is GUID-like as NVIDIA checks a project id: 8-4-4-4-12 hexadecimal digits.
pub fn is_project_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// The Streamline that serves `device`, or that none does.
#[cfg(windows)]
fn served(device: &wgpu::Device) -> Result<&'static ackee_streamline::Streamline, UpscaleError> {
    streamline::serving(device).ok_or_else(|| {
        UpscaleError::Unavailable("NVIDIA Streamline does not serve this device".to_owned())
    })
}

#[cfg(not(windows))]
fn not_windows() -> UpscaleError {
    UpscaleError::Unavailable("DLSS is built for Windows only".to_owned())
}

/// DLSS Super Resolution (and DLAA at 1:1) as an [`Upscaler`]. See the module documentation.
pub struct Dlss {
    #[cfg(windows)]
    inner: sl_native::Inner,
    #[cfg(not(windows))]
    inner: std::convert::Infallible,
}

impl std::fmt::Debug for Dlss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dlss").finish_non_exhaustive()
    }
}

impl Dlss {
    /// DLSS on `device`, or why it cannot run there: Streamline has to serve the device
    /// ([`streamline`]) and have started with Super Resolution.
    pub fn new(device: &wgpu::Device) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            let streamline = served(device)?;
            Ok(Self {
                inner: sl_native::Inner::new(streamline, device)?,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = device;
            Err(not_windows())
        }
    }

    /// The backend DLSS runs on: [`wgpu::Backend::Dx12`] or [`wgpu::Backend::Vulkan`].
    pub fn backend(&self) -> wgpu::Backend {
        #[cfg(windows)]
        {
            self.inner.backend()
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
            self.inner.quality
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
            self.inner.quality = quality;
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
            self.inner.model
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
            self.inner.model = model;
        }
        #[cfg(not(windows))]
        {
            let _ = model;
            match self.inner {}
        }
    }

    /// The model the live feature runs, never `Auto`; `None` before the first frame. It is not
    /// the one asked for where NVIDIA's library did not take that: a version without it, or one
    /// chosen for every game in the NVIDIA app.
    pub fn active_model(&self) -> Option<DlssModel> {
        #[cfg(windows)]
        {
            self.inner.active().map(|(model, _)| model)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The Super Resolution render preset the live feature was asked for with (a
    /// [`model::preset`] value; 0 is NVIDIA's default), or `None` before the first frame.
    pub fn active_preset(&self) -> Option<u32> {
        #[cfg(windows)]
        {
            self.inner.active().map(|(_, preset)| preset)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The video memory DLSS Super Resolution holds for this feature, in bytes; `None` where
    /// it cannot say.
    pub fn vram_bytes(&self) -> Option<u64> {
        #[cfg(windows)]
        {
            self.inner.vram_bytes()
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The render size NVIDIA recommends for `quality` at `output` (the output itself for
    /// [`Quality::Native`]), or `None` when NVIDIA does not offer the mode there.
    pub fn optimal_render_size(&self, output: [u32; 2], quality: Quality) -> Option<[u32; 2]> {
        #[cfg(windows)]
        {
            self.inner.optimal_render_size(output, quality)
        }
        #[cfg(not(windows))]
        {
            let _ = (output, quality);
            match self.inner {}
        }
    }

    /// The inclusive range of render sizes NVIDIA evaluates `quality` at, at `output`, without
    /// recreating the feature (its dynamic resolution): `(min, max)`, or `None` where NVIDIA does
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
            self.inner.render_size_range(output, quality)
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
    /// then NVIDIA's work, and carries on in a fresh encoder (see the module documentation);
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
            self.inner.record(device, queue, &mut frame, inputs)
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
            self.inner.record(device, queue, frame, inputs)
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, frame, inputs);
            match self.inner {}
        }
    }
}
