//! Upscalers (Phase 22): the renderer draws at a fraction of the output and one of these
//! reconstructs the output from the jittered frame, its depth and its motion.
//!
//! The crate depends on wgpu and nothing of the engine's, so the renderer can pick an upscaler
//! without the upscalers knowing about render graphs, materials or tiers. Every upscaler takes
//! the same [`UpscaleInputs`] and records its work into the caller's command encoder:
//!
//! - [`fsr3`]: AMD's FidelityFX FSR 3.1 upscaler ported to WGSL compute. It runs on every GPU
//!   the Full tier runs on, and it is our shader and our history, so a frame drawn twice is the
//!   same frame twice.
//! - [`fsr1`]: FSR 1's EASU and RCAS as two fragment passes, for the Downlevel tier.
//! - [`dlss`]: NVIDIA DLSS through `ackee_ngx`, a shim loaded at run time from beside the
//!   executable. The engine builds and runs without it.
//! - [`bilinear`]: a plain stretch, the reference the others are measured against.
//! - [`frame_generation`]: frames generated between rendered ones, behind an interface of their
//!   own ([`frame_generation::FrameGenerator`]): AMD's FidelityFX FSR 3 frame interpolation and
//!   optical flow ported to WGSL compute.
//!
//! # Conventions
//!
//! The inputs are the renderer's own, and each upscaler converts them to what its algorithm
//! expects:
//!
//! - **Colour** is linear HDR (`Rgba16Float`) before exposure and tonemapping, at the render
//!   size, drawn with the jittered projection.
//! - **Depth** is device depth in an `R32Float` texture at the render size: 0 at the near
//!   plane, 1 at the far plane (not reversed), 1 where nothing was drawn.
//! - **Motion** is an `Rg16Float` NDC delta, *current minus previous*, with the jitter removed:
//!   a full screen is 2 across and +y is up. To find where a pixel was last frame,
//!   `previous_uv = uv - motion * (0.5, -0.5)`. The renderer fills in the camera's motion
//!   where the pre-pass wrote none (the sky), so every pixel carries a vector.
//! - **Jitter** is the offset added to the projection, in render pixels, x to the right and
//!   **y up** (the NDC direction): the clip-space translation is `2 * jitter / render_size`.
//! - **Output** is an `Rgba16Float` texture at the output size created with
//!   `STORAGE_BINDING | TEXTURE_BINDING`, still linear HDR: exposure, bloom and tonemapping come
//!   after the upscaler.
// The unsafe code is DLSS's, which is Windows only; elsewhere the crate has none and the
// workspace's `deny` holds.
#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "DLSS and FSR reach the GPU through wgpu-hal and NGX"
    )
)]

pub mod bilinear;
pub mod dlss;
pub mod frame_generation;
pub mod fsr1;
pub mod fsr3;

/// Where a render or compute pass writes when it began and ended: a set, and the first of two
/// queries in it.
pub type PassStamp = fn() -> Option<(wgpu::QuerySet, u32)>;

static PASS_STAMP: std::sync::OnceLock<PassStamp> = std::sync::OnceLock::new();

/// Has every pass the upscalers and frame generators record from now on ask `stamp` for its
/// timestamps. For a caller whose device can time a pass only from the pass itself, as Apple's
/// GPUs can; the first caller's is kept.
pub fn time_passes_with(stamp: PassStamp) {
    let _ = PASS_STAMP.set(stamp);
}

/// The timestamps of the pass about to begin.
pub(crate) fn stamp() -> Stamp {
    Stamp(PASS_STAMP.get().and_then(|stamp| stamp()))
}

pub(crate) struct Stamp(Option<(wgpu::QuerySet, u32)>);

impl Stamp {
    pub fn render(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let (query_set, first) = self.0.as_ref()?;
        Some(wgpu::RenderPassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(*first),
            end_of_pass_write_index: Some(first + 1),
        })
    }

    pub fn compute(&self) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let (query_set, first) = self.0.as_ref()?;
        Some(wgpu::ComputePassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(*first),
            end_of_pass_write_index: Some(first + 1),
        })
    }
}

/// How far below the output the renderer draws. `Native` draws at the output size and uses the
/// upscaler as anti-aliasing alone (DLAA, or FSR's native anti-aliasing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Quality {
    /// 1×: anti-aliasing at the output size.
    Native,
    /// 1.5× per axis.
    #[default]
    Quality,
    /// 1.7× per axis.
    Balanced,
    /// 2× per axis.
    Performance,
    /// 3× per axis.
    UltraPerformance,
}

impl Quality {
    /// Every mode, in the order of [`Quality::index`].
    pub const ALL: [Quality; 5] = [
        Quality::Native,
        Quality::Quality,
        Quality::Balanced,
        Quality::Performance,
        Quality::UltraPerformance,
    ];

    /// The output size divided by the render size, per axis.
    pub fn ratio(self) -> f32 {
        match self {
            Quality::Native => 1.0,
            Quality::Quality => 1.5,
            Quality::Balanced => 1.7,
            Quality::Performance => 2.0,
            Quality::UltraPerformance => 3.0,
        }
    }

    /// The render scale this mode asks for: the reciprocal of [`Quality::ratio`].
    pub fn render_scale(self) -> f32 {
        1.0 / self.ratio()
    }

    /// The mode's number in the settings by name (`upscaler_quality`), 0 to 4.
    pub fn index(self) -> u32 {
        self as u32
    }

    /// The mode for a number from the settings by name; `None` outside 0 to 4.
    pub fn from_index(index: u32) -> Option<Quality> {
        Quality::ALL.get(index as usize).copied()
    }

    /// A short name for logs and the editor.
    pub fn label(self) -> &'static str {
        match self {
            Quality::Native => "Native",
            Quality::Quality => "Quality",
            Quality::Balanced => "Balanced",
            Quality::Performance => "Performance",
            Quality::UltraPerformance => "Ultra Performance",
        }
    }
}

/// How many phases the jitter sequence needs so that every output pixel is covered by render
/// samples: eight at the output size, growing with the square of the ratio, as both the FSR and
/// the DLSS integration guides ask.
pub fn jitter_phases(render_width: u32, output_width: u32) -> u32 {
    let ratio = output_width.max(1) as f32 / render_width.max(1) as f32;
    ((8.0 * ratio * ratio).ceil() as u32).max(8)
}

/// The texture mip bias for drawing at `render_width` and upscaling to `output_width`, so
/// textures are as sharp as they would be at the output size: `log2(render / output)`, zero at
/// the output size.
pub fn mip_bias(render_width: u32, output_width: u32) -> f32 {
    if render_width >= output_width {
        return 0.0;
    }
    (render_width.max(1) as f32 / output_width.max(1) as f32).log2()
}

/// One frame's worth of what an upscaler reads and writes. See the crate documentation for the
/// formats and conventions.
pub struct UpscaleInputs<'a> {
    /// Linear HDR colour at the render size (`Rgba16Float`, `TEXTURE_BINDING`).
    pub colour: &'a wgpu::Texture,
    /// Device depth at the render size (`R32Float`, `TEXTURE_BINDING`).
    pub depth: &'a wgpu::Texture,
    /// NDC motion at the render size (`Rg16Float`, `TEXTURE_BINDING`).
    pub motion: &'a wgpu::Texture,
    /// How much each pixel should trust the current frame over the history, 0 to 1
    /// (`R8Unorm` at the render size): particles, precipitation, transparent surfaces and
    /// anything else drawn without motion. `None` means no pixel is reactive.
    pub reactive: Option<&'a wgpu::Texture>,
    /// Where transparent or composited content lies over the opaque scene, 0 to 1 (`R8Unorm`
    /// at the render size). `None` means nothing is.
    pub transparency: Option<&'a wgpu::Texture>,
    /// The output (`Rgba16Float` at the output size, `STORAGE_BINDING | TEXTURE_BINDING`).
    pub output: &'a wgpu::Texture,
    /// The render size the inputs were drawn at; the textures may be larger (a pool), in
    /// which case only this rectangle from the top left is valid.
    pub render_size: [u32; 2],
    /// The output size.
    pub output_size: [u32; 2],
    /// The projection's offset this frame, in render pixels, +y up.
    pub jitter: [f32; 2],
    /// The number of phases in the jitter sequence ([`jitter_phases`]).
    pub jitter_phases: u32,
    /// Throw the history away: the first frame, a camera cut, a resize, a mode change.
    pub reset: bool,
    /// Sharpening, 0 (none) to 1 (most).
    pub sharpness: f32,
    /// Seconds since the previous frame, for the upscalers that use it.
    pub delta_seconds: f32,
    /// The camera's near plane in metres.
    pub near: f32,
    /// The camera's far plane in metres.
    pub far: f32,
    /// The camera's vertical field of view in radians.
    pub vertical_fov: f32,
    /// The exposure the tonemapper will apply (a multiplier on the linear colour), 1 when not
    /// known. Upscalers that weigh history by brightness use it.
    pub exposure: f32,
}

impl std::fmt::Debug for UpscaleInputs<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpscaleInputs")
            .field("render_size", &self.render_size)
            .field("output_size", &self.output_size)
            .field("jitter", &self.jitter)
            .field("jitter_phases", &self.jitter_phases)
            .field("reset", &self.reset)
            .field("sharpness", &self.sharpness)
            .finish_non_exhaustive()
    }
}

/// Why an upscaler could not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpscaleError {
    /// The upscaler cannot run on this device (a missing library, GPU, backend or feature),
    /// with the reason for the log.
    Unavailable(String),
    /// The upscaler ran and failed.
    Failed(String),
}

impl std::fmt::Display for UpscaleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpscaleError::Unavailable(why) => write!(f, "unavailable: {why}"),
            UpscaleError::Failed(why) => write!(f, "failed: {why}"),
        }
    }
}

impl std::error::Error for UpscaleError {}

/// `Send` on native targets and nothing on wasm32, where wgpu's WebGPU objects live on one
/// thread and are not `Send`: the renderer can hand an upscaler across threads wherever wgpu
/// lets it, and the crate still builds for the web.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
/// `Send` on native targets and nothing on wasm32 (see the native definition).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// Where an upscaler or frame generator records a frame's work (28e): the frame's command
/// encoder, and a way to put a command buffer recorded elsewhere into the frame's submission at
/// this point.
///
/// wgpu 30 takes an encoder's commands from wgpu or from raw backend calls, never both, so work
/// only a raw command list can hold -- an NGX evaluation -- is recorded into an encoder of its
/// own and spliced into the frame between what came before it and what comes after, rather than
/// submitted on its own ahead of the frame. A render graph implements this for its passes; a
/// caller without one can use [`CommandSequence`].
pub trait FrameCommands {
    /// The encoder the frame is recording into now.
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder;

    /// Puts `commands` in the frame's submission straight after what [`FrameCommands::encoder`]
    /// holds so far, and carries on recording into a fresh encoder.
    fn splice(&mut self, commands: wgpu::CommandBuffer);
}

/// A [`FrameCommands`] that keeps the command buffers in order, for callers without a render
/// graph: record into it, then submit [`CommandSequence::finish`]'s buffers in one submission.
pub struct CommandSequence {
    device: wgpu::Device,
    label: &'static str,
    encoder: wgpu::CommandEncoder,
    finished: Vec<wgpu::CommandBuffer>,
    spliced: usize,
}

impl std::fmt::Debug for CommandSequence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSequence")
            .field("label", &self.label)
            .field("finished", &self.finished.len())
            .field("spliced", &self.spliced)
            .finish_non_exhaustive()
    }
}

impl CommandSequence {
    /// An empty sequence whose encoders are labelled `label`.
    pub fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            device: device.clone(),
            label,
            encoder: device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) }),
            finished: Vec::new(),
            spliced: 0,
        }
    }

    /// How many command buffers were spliced in so far.
    pub fn spliced(&self) -> usize {
        self.spliced
    }

    /// Every command buffer, in the order they are to be submitted.
    pub fn finish(mut self) -> Vec<wgpu::CommandBuffer> {
        self.finished.push(self.encoder.finish());
        self.finished
    }
}

impl FrameCommands for CommandSequence {
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        &mut self.encoder
    }

    fn splice(&mut self, commands: wgpu::CommandBuffer) {
        let fresh = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some(self.label),
            });
        let before = std::mem::replace(&mut self.encoder, fresh);
        self.finished.push(before.finish());
        self.finished.push(commands);
        self.spliced += 1;
    }
}

/// The caller's encoder alone, for [`Upscaler::record`] and [`frame_generation::FrameGenerator::record`]:
/// splicing submits what the encoder holds and then the spliced commands, which is the order a
/// frame submitted in one go would have had, at the cost of an extra submission.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct SubmittingEncoder<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut wgpu::CommandEncoder,
}

impl FrameCommands for SubmittingEncoder<'_> {
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.encoder
    }

    fn splice(&mut self, commands: wgpu::CommandBuffer) {
        let fresh = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee after splice"),
            });
        let before = std::mem::replace(self.encoder, fresh);
        self.queue.submit([before.finish(), commands]);
    }
}

/// An upscaler. It owns its history and any size-dependent resources, and reallocates them
/// when the sizes in [`UpscaleInputs`] change.
pub trait Upscaler: MaybeSend {
    /// A short name for logs and the profiler.
    fn name(&self) -> &'static str;

    /// Records one frame's upscale into `encoder`.
    ///
    /// An upscaler whose work wgpu's encoder cannot hold (DLSS) submits `encoder` with what it
    /// holds so far and replaces it with a fresh one; [`Upscaler::record_into`] avoids that.
    fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError>;

    /// Records one frame's upscale into `frame`, splicing in what wgpu's encoder cannot hold
    /// rather than submitting anything (28e). Unless [`Upscaler::submits`] says otherwise,
    /// nothing reaches the GPU before the caller submits `frame`'s command buffers. By default
    /// it is [`Upscaler::record`] into the frame's encoder.
    fn record_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        self.record(device, queue, frame.encoder(), inputs)
    }

    /// Whether [`Upscaler::record_into`] still submits the frame's encoder and replaces it, as
    /// [`Upscaler::record`] does: DLSS on D3D12 with an `ackee_ngx.dll` older than interface 6,
    /// or with `ACKEE_DLSS_SPLICE=off`. A caller that records parts of a frame out of order
    /// submits everything before such an upscaler first. `false` by default.
    fn submits(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_modes_round_trip_and_scale() {
        for quality in Quality::ALL {
            assert_eq!(Quality::from_index(quality.index()), Some(quality));
        }
        assert_eq!(Quality::from_index(5), None);
        assert_eq!(Quality::Native.render_scale(), 1.0);
        assert_eq!(Quality::Performance.render_scale(), 0.5);
    }

    #[test]
    fn the_jitter_grows_with_the_ratio() {
        assert_eq!(jitter_phases(1920, 1920), 8);
        assert_eq!(jitter_phases(1280, 1920), 18);
        assert_eq!(jitter_phases(960, 1920), 32);
        assert_eq!(jitter_phases(640, 1920), 72);
    }

    #[test]
    fn the_mip_bias_is_the_log_of_the_ratio() {
        assert_eq!(mip_bias(1920, 1920), 0.0);
        assert_eq!(mip_bias(960, 1920), -1.0);
        assert!((mip_bias(1280, 1920) - (1280.0f32 / 1920.0).log2()).abs() < 1e-6);
    }
}
