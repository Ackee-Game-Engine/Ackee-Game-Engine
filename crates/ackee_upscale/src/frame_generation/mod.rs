//! Frame generation (Phase 22): a frame halfway in time between the last frame the renderer drew
//! and this one, so the engine can present twice as many frames as it renders.
//!
//! A [`FrameGenerator`] takes this frame's HUD-less colour, depth and motion, keeps what it needs
//! of the frames before, and writes the generated frame into a texture ([`InterpolationInputs`]).
//! Nothing here touches the swapchain: the engine presents the generated frame and the real one
//! through wgpu with its own pacing. [`Fsr3FrameGeneration`] is the portable implementation; DLSS
//! Frame Generation implements the same trait.
//!
//! # FSR 3 frame generation
//!
//! [`Fsr3FrameGeneration`] is AMD FidelityFX FSR 3.1's frame interpolation and the optical flow it
//! depends on, ported to WGSL compute from the FidelityFX SDK v1.1.4 (MIT; see `LICENSES.md`):
//! the same passes in the same order with the same arithmetic, on the paths the SDK compiles for
//! GPUs without wave64 and accelerated `msad4` (32-bit floats, workgroup-memory reductions), and
//! the host constants of `ffx_frameinterpolation.cpp`, `ffx_opticalflow.cpp` and `ffx_fsr3.cpp`.
//! Each frame runs:
//!
//! 1. **Prepare** (render size; `ffxFrameInterpolationPrepare`, which FSR 3 runs when its upscaler
//!    does not provide these): the depth dilated to each pixel's nearest neighbour, the motion
//!    there, and the previous frame's depth reconstructed from this one's.
//! 2. **Optical flow** (display size; `ffxOpticalflowContextDispatch`): the frame's perceived luma
//!    and its six-level SPD pyramid; scene change detection from 3x3 regional histograms; then
//!    from the coarsest level to the finest, a block search, a 3x3 median filter and a 2x
//!    upscale of the prediction. The result is a vector per 8x8 block.
//! 3. **Frame interpolation** (`ffxFrameInterpolationDispatch`): setup (clears, and the frames
//!    since the last reset or scene change); unless resetting, the interpolated frame's depth,
//!    the game motion vector field (each pixel's half motion scattered to where it lands, with a
//!    depth and colour-match priority), its SPD inpainting pyramid, the optical flow's vector
//!    field and the disocclusion masks; the interpolation from both fields (display size); an
//!    SPD pyramid of the result; and the inpainting of the holes, with the UI composited over it.
//! 4. The current frame is kept as the next frame's previous one.
//!
//! The first frame after a reset (and a detected scene change) is a copy of the current frame,
//! as in the SDK, so the engine may present or drop it. For the first ten frames after one, the
//! game vectors are used alone; the optical flow joins after that.
//!
//! # Conventions
//!
//! - `current` is this frame after tonemapping and without the UI, at the output size, in one of
//!   `Rgba8Unorm`, `Bgra8Unorm`, `Rgb10a2Unorm`, `Rgba16Float` (or the `Srgb` variants), with
//!   `TEXTURE_BINDING | COPY_SRC`. [`InterpolationInputs::transfer_function`] says how the values
//!   the shader reads are encoded: `Srgb` for sRGB-encoded values in a non-sRGB format; for an
//!   `Srgb` format (whose reads are linear) and linear values, [`TransferFunction::LINEAR`].
//! - `depth` and `motion` are the crate's (see the crate documentation) at the render size; the
//!   depth texture's size is the maximum render size, so the render size may change inside it.
//! - `ui` is optional, premultiplied, at the output size: it is composited over the generated
//!   frame as `(1 - a) * colour + ui.rgb` and never interpolated.
//! - `output` is at least the output size. `Rgba8Unorm` and `Rgba16Float` outputs created with
//!   `STORAGE_BINDING` are written directly; any other format among `current`'s (WebGPU cannot
//!   store `Bgra8Unorm`, `Rgb10a2Unorm` or the sRGB formats without a feature) needs
//!   `RENDER_ATTACHMENT` and is filled by a draw from an internal texture.
//! - The device binds at least five storage buffers to a compute stage (WebGPU's default, and
//!   the engine's Full tier, bind eight; wgpu's downlevel defaults four), and every internal
//!   buffer fits its `max_storage_buffer_binding_size` (wgpu's 128 MiB default, which Ackee
//!   requests): under 128 MiB, a maximum render size up to 33,554,432 texels (8K) and a display
//!   size up to about 50 million. A frame past that fails with the reason, before anything is
//!   made (see `frame_generation/resources.rs`).
//!
//! # Where the port differs from the HLSL, and why
//!
//! - **Formats and atomics**: see `frame_generation/resources.rs`. WebGPU has no texture atomics,
//!   no 8- or 16-bit integer storage formats and binds at most four storage textures to a pass,
//!   so the vector fields, depths, luma, vectors, scene change state and the inpainting pyramid
//!   are storage buffers, at most five to a pass; values the SDK keeps in 16-bit float formats
//!   are rounded to half precision with bit arithmetic.
//! - **The output is not read and written in place**: the interpolation writes an intermediate
//!   (`Rgba8Unorm` for 8-bit outputs, as the SDK's output would hold it; `Rgba16Float`, rounded to
//!   1023 levels for `Rgb10a2Unorm`, otherwise), which the pyramid and the inpainting read.
//! - **SPD's last workgroup** (both inpainting pyramids) and **the scene change's last workgroup**
//!   are dispatches of their own, as in the upscaler's port: WGSL promises no coherence between
//!   workgroups inside a dispatch.
//! - **Races the SDK leaves to scheduling are ordered**: the game vector field's secondary vectors
//!   run after every primary one (the SDK's walk stops after four primary hits, which depends on
//!   which primaries landed first), and the scene change's history is committed after every
//!   workgroup has read it. Two runs on the same inputs give the same bytes.
//! - **Wave operations** (the optical flow search's sum and minimum) are workgroup reductions,
//!   and the reductions the SDK leaves to lockstep execution have barriers.
//! - **Out-of-range access and undefined arithmetic**: every load and store checks its bounds
//!   (D3D reads zero and drops writes outside a resource); `pow(0, y)`, `pow` of a negative, the
//!   0/0 of an optical flow neighbourhood that does not move, the `0 * log(0)` of the first scene
//!   change after a reset, `normalize(0)` and the inpainting's 0/0 of an all-hole frame are
//!   written out with the values D3D ends up with (the last gives black rather than NaN).
//! - **Surfaces are cleared whole**: the setup pass covers the maximum render size, so an entry
//!   written at a larger render size cannot outlive it (the SDK clears the render size only).
//! - **Not ported**: the HUD-less mode that restores UI pixels from a second back buffer (the UI
//!   comes as its own texture, composited as the SDK's swapchain composites its UI texture), the
//!   distortion field (its default, an offset of zero, is built in), the debug view, tear lines
//!   and reset indicators, letterboxing (the interpolation rect is the whole frame), async
//!   compute, and presentation and pacing (the engine's).

mod constants;
mod pipelines;
mod resources;
mod shaders;

use crate::UpscaleError;
use constants::{
    FrameInterpolationContext, FrameParams, INPAINTING_PYRAMID_CONSTANTS_SIZE, Layout,
    OPTICAL_FLOW_CONSTANTS_SIZE, OPTICAL_FLOW_LEVELS, OpticalFlowContext, SCD_HISTOGRAM_SIZE,
    Transfer, UNIFORM_SLOT,
};
use pipelines::{Blit, MAX_STORAGE_BUFFERS, Pipelines, STORAGE_FORMATS};
use resources::Resources;
use wgpu::util::DeviceExt;

/// How the colour values a shader reads from the frame are encoded (the SDK's
/// `backBufferTransferFunction` and `minMaxLuminance`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TransferFunction {
    /// sRGB-encoded values, 0 to 1 (a non-sRGB format holding gamma-encoded colour).
    #[default]
    Srgb,
    /// SMPTE ST 2084 (PQ) values for Rec. 2020 primaries, with the display's peak luminance in
    /// nits.
    Pq {
        /// The display's peak luminance, in nits.
        max_luminance: f32,
    },
    /// Linear scRGB values (1.0 is 80 nits), with the display's luminance range in nits.
    ScRgb {
        /// The display's black level, in nits.
        min_luminance: f32,
        /// The display's peak luminance, in nits.
        max_luminance: f32,
    },
}

impl TransferFunction {
    /// Linear values, 0 to 1: scRGB over 0 to 80 nits, which leaves them as they are.
    pub const LINEAR: TransferFunction = TransferFunction::ScRgb {
        min_luminance: 0.0,
        max_luminance: 80.0,
    };

    fn sdk(self) -> Transfer {
        match self {
            TransferFunction::Srgb => Transfer {
                function: 0,
                min_max_luminance: [0.0, 1.0],
            },
            TransferFunction::Pq { max_luminance } => Transfer {
                function: 1,
                min_max_luminance: [0.0, max_luminance],
            },
            TransferFunction::ScRgb {
                min_luminance,
                max_luminance,
            } => Transfer {
                function: 2,
                min_max_luminance: [min_luminance, max_luminance],
            },
        }
    }
}

/// One frame's worth of what a frame generator reads and writes. See the module documentation for
/// the formats and conventions.
pub struct InterpolationInputs<'a> {
    /// This frame, tonemapped and without the UI ("HUD-less"), at the output size
    /// (`TEXTURE_BINDING | COPY_SRC`).
    pub current: &'a wgpu::Texture,
    /// Device depth at the render size (`R32Float`, `TEXTURE_BINDING`), as for the upscalers.
    pub depth: &'a wgpu::Texture,
    /// NDC motion at the render size (`Rg16Float`, `TEXTURE_BINDING`), as for the upscalers.
    pub motion: &'a wgpu::Texture,
    /// The UI, premultiplied, at the output size (`TEXTURE_BINDING`), composited over the
    /// generated frame. `None` composites nothing.
    pub ui: Option<&'a wgpu::Texture>,
    /// The generated frame, at least the output size.
    pub output: &'a wgpu::Texture,
    /// The render size the depth and motion were drawn at (the textures may be larger).
    pub render_size: [u32; 2],
    /// The output size: `current`'s and `ui`'s size.
    pub output_size: [u32; 2],
    /// The projection's offset this frame, in render pixels, +y up.
    pub jitter: [f32; 2],
    /// The camera's near plane in metres.
    pub near: f32,
    /// The camera's far plane in metres.
    pub far: f32,
    /// The camera's vertical field of view in radians.
    pub vertical_fov: f32,
    /// Throw the history away: the first frame, a camera cut, a resize. The generated frame is
    /// then a copy of `current`.
    pub reset: bool,
    /// Seconds since the previous frame.
    pub delta_seconds: f32,
    /// How `current`'s values are encoded.
    pub transfer_function: TransferFunction,
}

impl std::fmt::Debug for InterpolationInputs<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InterpolationInputs")
            .field("render_size", &self.render_size)
            .field("output_size", &self.output_size)
            .field("jitter", &self.jitter)
            .field("reset", &self.reset)
            .field("ui", &self.ui.is_some())
            .field("transfer_function", &self.transfer_function)
            .finish_non_exhaustive()
    }
}

/// A frame generator. It owns its history and any size-dependent resources, and reallocates them
/// (with a reset) when the sizes or formats in [`InterpolationInputs`] change.
pub trait FrameGenerator: crate::MaybeSend {
    /// A short name for logs and the profiler.
    fn name(&self) -> &'static str;

    /// Records one generated frame into `encoder`: the frame halfway between the previous call's
    /// `current` and this call's, written to `inputs.output`.
    fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError>;

    /// Records one generated frame into `frame`, splicing in what wgpu's encoder cannot hold
    /// rather than submitting anything (28e; see [`crate::Upscaler::record_into`]). By default
    /// it is [`FrameGenerator::record`] into the frame's encoder.
    fn record_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn crate::FrameCommands,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError> {
        self.record(device, queue, frame.encoder(), inputs)
    }

    /// Whether [`FrameGenerator::record_into`] still submits the frame's encoder and replaces it
    /// (see [`crate::Upscaler::submits`]). `false` by default.
    fn submits(&self) -> bool {
        false
    }
}

/// The formats `current` may take.
const CURRENT_FORMATS: [wgpu::TextureFormat; 6] = [
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgb10a2Unorm,
    wgpu::TextureFormat::Rgba16Float,
];

/// What the resources are allocated for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    display_size: [u32; 2],
    max_render_size: [u32; 2],
    current_format: wgpu::TextureFormat,
    intermediate_format: wgpu::TextureFormat,
    staging: bool,
}

/// The size-dependent half: the resources and the contexts that go with them.
struct State {
    key: Key,
    resources: Resources,
    frame_interpolation: FrameInterpolationContext,
    optical_flow: OpticalFlowContext,
}

/// AMD FidelityFX FSR 3.1's frame interpolation and optical flow, ported to WGSL compute. See the
/// module documentation.
pub struct Fsr3FrameGeneration {
    pipelines: Pipelines,
    blit: Blit,
    sampler: wgpu::Sampler,
    /// The 1x1 transparent texture for a missing UI.
    no_ui: wgpu::TextureView,
    state: Option<State>,
}

impl std::fmt::Debug for Fsr3FrameGeneration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = self.state.as_ref().map(|s| s.key);
        f.debug_struct("Fsr3FrameGeneration")
            .field("allocated_for", &key)
            .finish_non_exhaustive()
    }
}

impl Fsr3FrameGeneration {
    /// Creates the pipelines. The internal resources are allocated on the first frame.
    ///
    /// The device must bind at least five storage buffers to a compute stage (see the module
    /// documentation): on one that binds fewer, the pipelines raise a validation error here.
    pub fn new(device: &wgpu::Device) -> Self {
        let pipelines = Pipelines::new(device);
        let blit = Blit::new(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee frame generation linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let no_ui = resources::texture(
            device,
            "ackee frame generation no ui",
            [1, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .view;
        Self {
            pipelines,
            blit,
            sampler,
            no_ui,
            state: None,
        }
    }

    /// Drops the internal resources, which the next frame allocates again with a new history.
    pub fn release(&mut self) {
        self.state = None;
    }
}

fn check(condition: bool, what: &str) -> Result<(), UpscaleError> {
    if condition {
        Ok(())
    } else {
        Err(UpscaleError::Failed(format!(
            "fsr3 frame generation: {what}"
        )))
    }
}

/// Whether a device with `limits` runs the passes and binds every buffer for `layout`; why not
/// otherwise.
fn check_device(layout: &Layout, limits: &wgpu::Limits) -> Result<(), String> {
    if limits.max_storage_buffers_per_shader_stage < MAX_STORAGE_BUFFERS {
        return Err(format!(
            "the device binds {} storage buffers to a shader stage, and the passes bind \
             {MAX_STORAGE_BUFFERS}",
            limits.max_storage_buffers_per_shader_stage
        ));
    }
    resources::check_limits(layout, limits)
}

fn fits(size: [u32; 2], texture: &wgpu::Texture) -> bool {
    size[0] <= texture.width() && size[1] <= texture.height()
}

fn is_size(size: [u32; 2], texture: &wgpu::Texture) -> bool {
    size[0] == texture.width() && size[1] == texture.height()
}

fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::ComputePipeline,
    bind_group: &wgpu::BindGroup,
    groups: [u32; 3],
) {
    if groups.contains(&0) {
        return;
    }
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(label),
        timestamp_writes: crate::stamp().compute(),
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

/// Groups of `group` threads covering `size`.
fn groups(size: [u32; 2], group: u32) -> [u32; 3] {
    [size[0].div_ceil(group), size[1].div_ceil(group), 1]
}

/// One slot of a buffer of 256-byte uniform slots.
fn slot(buffer: &wgpu::Buffer, index: usize, size: u64) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset: index as u64 * UNIFORM_SLOT,
        size: wgpu::BufferSize::new(size),
    })
}

/// Bytes for `values`, each padded to a 256-byte uniform slot.
fn slots<T: bytemuck::Pod>(values: &[T]) -> Vec<u8> {
    let mut bytes = vec![0; values.len() * UNIFORM_SLOT as usize];
    for (i, value) in values.iter().enumerate() {
        let value = bytemuck::bytes_of(value);
        let start = i * UNIFORM_SLOT as usize;
        bytes[start..start + value.len()].copy_from_slice(value);
    }
    bytes
}

impl FrameGenerator for Fsr3FrameGeneration {
    fn name(&self) -> &'static str {
        "fsr3 frame generation"
    }

    fn record(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError> {
        let render_size = inputs.render_size;
        let display_size = inputs.output_size;
        if render_size.contains(&0) || display_size.contains(&0) {
            return Ok(());
        }
        check(
            fits(render_size, inputs.depth),
            "the render size is larger than the depth texture",
        )?;
        check(
            fits(render_size, inputs.motion),
            "the render size is larger than the motion texture",
        )?;
        check(
            inputs.depth.format() == wgpu::TextureFormat::R32Float,
            "the depth is not R32Float",
        )?;
        check(
            is_size(display_size, inputs.current),
            "the current frame is not the output size",
        )?;
        check(
            CURRENT_FORMATS.contains(&inputs.current.format()),
            "the current frame's format is not supported",
        )?;
        check(
            inputs
                .current
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC),
            "the current frame lacks TEXTURE_BINDING | COPY_SRC",
        )?;
        if let Some(ui) = inputs.ui {
            check(is_size(display_size, ui), "the UI is not the output size")?;
        }
        check(
            fits(display_size, inputs.output),
            "the output size is larger than the output texture",
        )?;
        let output_format = inputs.output.format();
        let direct = STORAGE_FORMATS.contains(&output_format)
            && inputs
                .output
                .usage()
                .contains(wgpu::TextureUsages::STORAGE_BINDING);
        check(
            direct
                || (CURRENT_FORMATS.contains(&output_format)
                    && inputs
                        .output
                        .usage()
                        .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)),
            "the output is neither an Rgba8Unorm or Rgba16Float storage texture nor a supported \
             render attachment",
        )?;

        // The intermediate holds what the SDK's output would: 8 bits for 8-bit linear formats,
        // half floats otherwise (rounded to 10 bits for Rgb10a2Unorm).
        let (intermediate_format, intermediate_steps) = match output_format {
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm => {
                (wgpu::TextureFormat::Rgba8Unorm, 0.0)
            }
            wgpu::TextureFormat::Rgb10a2Unorm => (wgpu::TextureFormat::Rgba16Float, 1023.0),
            _ => (wgpu::TextureFormat::Rgba16Float, 0.0),
        };

        let key = Key {
            display_size,
            max_render_size: [inputs.depth.width(), inputs.depth.height()],
            current_format: inputs.current.format(),
            intermediate_format,
            staging: !direct,
        };
        let state = match &mut self.state {
            Some(state) if state.key == key => state,
            state => {
                let layout = Layout::new(key.display_size, key.max_render_size);
                // Sizes the device cannot bind fail the frame here, before anything is made,
                // rather than as a validation error.
                if let Err(why) = check_device(&layout, &device.limits()) {
                    *state = None;
                    return Err(UpscaleError::Unavailable(format!(
                        "fsr3 frame generation: {why}"
                    )));
                }
                state.insert(State {
                    key,
                    resources: Resources::new(
                        device,
                        layout,
                        key.current_format,
                        key.intermediate_format,
                        key.staging,
                    ),
                    frame_interpolation: FrameInterpolationContext::default(),
                    optical_flow: OpticalFlowContext::default(),
                })
            }
        };

        let params = FrameParams {
            render_size,
            display_size,
            max_render_size: key.max_render_size,
            // The SDK's jitter is +y down.
            jitter: [inputs.jitter[0], -inputs.jitter[1]],
            camera_near: inputs.near,
            camera_far: inputs.far,
            camera_fov_angle_vertical: inputs.vertical_fov,
            frame_time_delta_ms: if inputs.delta_seconds.is_finite() {
                inputs.delta_seconds * 1000.0
            } else {
                0.0
            },
            reset: inputs.reset,
            transfer: inputs.transfer_function.sdk(),
            ui_composite: inputs.ui.is_some(),
            intermediate_steps,
        };
        let r = &state.resources;
        let layout = &r.layout;
        let (fi_constants, fi_reset) = state.frame_interpolation.prepare(&params, layout);
        let (of_constants, of_plan) = state.optical_flow.prepare(&params, layout);
        let p = &self.pipelines;

        let fi_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee frame generation constants"),
            contents: bytemuck::bytes_of(&fi_constants),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let of_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee optical flow constants"),
            contents: &slots(&of_constants),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let (mv_pyramid, mv_spd) = constants::inpainting_pyramid_constants(render_size);
        let (colour_pyramid, colour_spd) = constants::inpainting_pyramid_constants(display_size);
        let spd_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee frame generation inpainting pyramid constants"),
            contents: &slots(&[mv_pyramid, colour_pyramid]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let fi = fi_buffer.as_entire_binding();
        let of = |level: usize| slot(&of_buffer, level, OPTICAL_FLOW_CONSTANTS_SIZE);
        let spd = |index: usize| slot(&spd_buffer, index, INPAINTING_PYRAMID_CONSTANTS_SIZE);

        use wgpu::BindingResource::{Sampler, TextureView as View};
        let sampler = Sampler(&self.sampler);
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let current = view(inputs.current);
        let depth = view(inputs.depth);
        let motion = view(inputs.motion);
        let ui = inputs.ui.map(view);
        let ui = ui.as_ref().unwrap_or(&self.no_ui);
        let output = view(inputs.output);

        let render_groups = groups(render_size, 8);
        let display_groups = groups(display_size, 8);

        // 1. Prepare: dilate, and reconstruct the previous frame's depth (cleared to far).
        encoder.clear_buffer(&r.reconstructed_depth_previous_frame, 0, None);
        let group = p.fi_reconstruct_and_dilate.bind(
            device,
            &[
                fi.clone(),
                View(&motion),
                View(&depth),
                r.reconstructed_depth_previous_frame.as_entire_binding(),
                View(&r.dilated_motion_vectors.view),
                View(&r.dilated_depth.view),
            ],
        );
        dispatch(
            encoder,
            "ackee frame generation reconstruct and dilate",
            &p.fi_reconstruct_and_dilate.pipelines[0],
            &group,
            render_groups,
        );

        // 2. Optical flow.
        let current_luma = usize::from(of_plan.odd);
        let previous_luma = 1 - current_luma;
        if of_plan.reset_accumulation {
            for buffer in [&r.scd, &r.scd_histogram, &r.scd_previous_histogram]
                .into_iter()
                .chain(&r.luma)
            {
                encoder.clear_buffer(buffer, 0, None);
            }
        }
        // Levels 1 to 6 are ORed into, byte by byte.
        encoder.clear_buffer(
            &r.luma[current_luma],
            4 * u64::from(layout.luma_level1_offset()),
            Some(4 * u64::from(layout.luma_words - layout.luma_level1_offset())),
        );

        let group = p.of_prepare_luma.bind(
            device,
            &[
                of(0),
                View(&current),
                r.luma[current_luma].as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee optical flow prepare luma",
            &p.of_prepare_luma.pipelines[0],
            &group,
            groups([layout.luma_levels[0][3], layout.luma_levels[0][1]], 16),
        );

        let luma_spd = constants::spd_setup([0, 0, display_size[0], display_size[1]]);
        let group = p
            .of_luma_pyramid
            .bind(device, &[of(0), r.luma[current_luma].as_entire_binding()]);
        dispatch(
            encoder,
            "ackee optical flow luma pyramid",
            &p.of_luma_pyramid.pipelines[0],
            &group,
            [luma_spd.dispatch[0], luma_spd.dispatch[1], 1],
        );

        let group = p.of_scd_histogram.bind(
            device,
            &[
                of(0),
                r.luma[current_luma].as_entire_binding(),
                r.scd_histogram.as_entire_binding(),
            ],
        );
        let strata_width = (display_size[0] / 4) / 3;
        dispatch(
            encoder,
            "ackee optical flow scd histogram",
            &p.of_scd_histogram.pipelines[0],
            &group,
            [strata_width.div_ceil(32), 16, 9],
        );

        let group = p.of_scd_divergence.bind(
            device,
            &[
                of(0),
                r.scd_histogram.as_entire_binding(),
                r.scd_previous_histogram.as_entire_binding(),
                r.scd.as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee optical flow scd divergence",
            &p.of_scd_divergence.pipelines[0],
            &group,
            [9, 3, 1],
        );
        let group = p.of_scd_finish.bind(
            device,
            &[
                of(0),
                r.scd_histogram.as_entire_binding(),
                r.scd_previous_histogram.as_entire_binding(),
                r.scd.as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee optical flow scd finish",
            &p.of_scd_finish.pipelines[0],
            &group,
            [SCD_HISTOGRAM_SIZE.div_ceil(256), 1, 1],
        );

        for level in (0..OPTICAL_FLOW_LEVELS).rev() {
            let a = constants::flow_set_a(of_plan.odd, level);
            let b = 1 - a;
            let luma_size = [
                (display_size[0] >> level).max(1),
                (display_size[1] >> level).max(1),
            ];

            // Search: the prediction in A's level is read and the result written over it.
            let group = p.of_search.bind(
                device,
                &[
                    of(level),
                    r.luma[current_luma].as_entire_binding(),
                    r.luma[previous_luma].as_entire_binding(),
                    r.flow[a].as_entire_binding(),
                    r.scd.as_entire_binding(),
                ],
            );
            dispatch(
                encoder,
                "ackee optical flow search",
                &p.of_search.pipelines[0],
                &group,
                [
                    (luma_size[0].div_ceil(4) * 16).div_ceil(64),
                    luma_size[1].div_ceil(16),
                    1,
                ],
            );

            // Filter: A's level into B's, or into the output at level 0.
            let target = if level == 0 {
                &r.optical_flow_vector
            } else {
                &r.flow[b]
            };
            let group = p.of_filter.bind(
                device,
                &[
                    of(level),
                    r.flow[a].as_entire_binding(),
                    target.as_entire_binding(),
                ],
            );
            let flow_size = [layout.flow_levels[level][0], layout.flow_levels[level][1]];
            dispatch(
                encoder,
                "ackee optical flow filter",
                &p.of_filter.pipelines[0],
                &group,
                [flow_size[0].div_ceil(16), flow_size[1].div_ceil(4), 1],
            );

            // Scale: B's level into B's next finer level, the next search's prediction.
            if level > 0 {
                let group = p.of_scale.bind(
                    device,
                    &[
                        of(level),
                        r.luma[current_luma].as_entire_binding(),
                        r.luma[previous_luma].as_entire_binding(),
                        r.flow[b].as_entire_binding(),
                        r.scd.as_entire_binding(),
                    ],
                );
                let next = [
                    layout.flow_levels[level - 1][0],
                    layout.flow_levels[level - 1][1],
                ];
                dispatch(
                    encoder,
                    "ackee optical flow scale",
                    &p.of_scale.pipelines[0],
                    &group,
                    [next[0].div_ceil(4), next[1].div_ceil(4), 1],
                );
            }
        }

        // 3. Frame interpolation.
        let previous = &r.previous_interpolation_source.view;
        let setup_size = [
            key.max_render_size[0].max(layout.optical_flow_field_size[0]),
            key.max_render_size[1].max(layout.optical_flow_field_size[1]),
        ];
        let group = p.fi_setup.bind(
            device,
            &[
                fi.clone(),
                r.scd.as_entire_binding(),
                r.game_motion_vector_field[0].as_entire_binding(),
                r.optical_flow_motion_vector_field.as_entire_binding(),
                r.counters.as_entire_binding(),
                View(&r.disocclusion_mask.view),
                r.game_motion_vector_field[1].as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee frame generation setup",
            &p.fi_setup.pipelines[0],
            &group,
            groups(setup_size, 8),
        );

        if !fi_reset {
            encoder.clear_buffer(&r.reconstructed_depth_interpolated_frame, 0, None);
            let group = p.fi_reconstruct_previous_depth.bind(
                device,
                &[
                    fi.clone(),
                    View(&r.dilated_motion_vectors.view),
                    View(&r.dilated_depth.view),
                    r.reconstructed_depth_interpolated_frame.as_entire_binding(),
                ],
            );
            dispatch(
                encoder,
                "ackee frame generation reconstruct previous depth",
                &p.fi_reconstruct_previous_depth.pipelines[0],
                &group,
                render_groups,
            );

            let group = p.fi_game_motion_vector_field.bind(
                device,
                &[
                    fi.clone(),
                    View(&r.dilated_motion_vectors.view),
                    View(&r.dilated_depth.view),
                    View(previous),
                    View(&current),
                    sampler.clone(),
                    r.game_motion_vector_field[0].as_entire_binding(),
                    r.game_motion_vector_field[1].as_entire_binding(),
                ],
            );
            dispatch(
                encoder,
                "ackee frame generation game vector field (primary)",
                &p.fi_game_motion_vector_field.pipelines[0],
                &group,
                render_groups,
            );
            dispatch(
                encoder,
                "ackee frame generation game vector field (secondary)",
                &p.fi_game_motion_vector_field.pipelines[1],
                &group,
                render_groups,
            );

            let group = p.fi_game_vector_field_inpainting_pyramid.bind(
                device,
                &[
                    fi.clone(),
                    spd(0),
                    r.game_motion_vector_field[0].as_entire_binding(),
                    r.inpainting_pyramid.as_entire_binding(),
                    r.game_motion_vector_field[1].as_entire_binding(),
                ],
            );
            dispatch(
                encoder,
                "ackee frame generation game vector field pyramid",
                &p.fi_game_vector_field_inpainting_pyramid.pipelines[0],
                &group,
                [mv_spd.dispatch[0], mv_spd.dispatch[1], 1],
            );
            if mv_spd.mips > 6 {
                dispatch(
                    encoder,
                    "ackee frame generation game vector field pyramid (last)",
                    &p.fi_game_vector_field_inpainting_pyramid.pipelines[1],
                    &group,
                    [1, 1, 1],
                );
            }

            let group = p.fi_optical_flow_vector_field.bind(
                device,
                &[
                    fi.clone(),
                    r.optical_flow_vector.as_entire_binding(),
                    View(previous),
                    View(&current),
                    sampler.clone(),
                    r.optical_flow_motion_vector_field.as_entire_binding(),
                ],
            );
            // uint32_t(displaySize / float(opticalFlowBlockSize) + 7) / 8.
            let of_groups = display_size.map(|size| {
                (size as f32 / constants::OPTICAL_FLOW_BLOCK_SIZE as f32 + 7.0) as u32 / 8
            });
            dispatch(
                encoder,
                "ackee frame generation optical flow vector field",
                &p.fi_optical_flow_vector_field.pipelines[0],
                &group,
                [of_groups[0], of_groups[1], 1],
            );

            let group = p.fi_disocclusion_mask.bind(
                device,
                &[
                    fi.clone(),
                    r.game_motion_vector_field[0].as_entire_binding(),
                    r.reconstructed_depth_previous_frame.as_entire_binding(),
                    View(&r.dilated_depth.view),
                    r.reconstructed_depth_interpolated_frame.as_entire_binding(),
                    r.inpainting_pyramid.as_entire_binding(),
                    View(&r.disocclusion_mask.view),
                    r.game_motion_vector_field[1].as_entire_binding(),
                ],
            );
            dispatch(
                encoder,
                "ackee frame generation disocclusion mask",
                &p.fi_disocclusion_mask.pipelines[0],
                &group,
                render_groups,
            );
        }

        let intermediate = usize::from(intermediate_format == wgpu::TextureFormat::Rgba8Unorm);
        let group = p.fi_interpolation[intermediate].bind(
            device,
            &[
                fi.clone(),
                r.game_motion_vector_field[0].as_entire_binding(),
                r.optical_flow_motion_vector_field.as_entire_binding(),
                View(previous),
                View(&current),
                View(&r.disocclusion_mask.view),
                r.inpainting_pyramid.as_entire_binding(),
                r.counters.as_entire_binding(),
                sampler.clone(),
                View(&r.interpolated.view),
                r.game_motion_vector_field[1].as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee frame generation interpolation",
            &p.fi_interpolation[intermediate].pipelines[0],
            &group,
            display_groups,
        );

        let group = p.fi_inpainting_pyramid.bind(
            device,
            &[
                fi.clone(),
                spd(1),
                View(&r.interpolated.view),
                r.inpainting_pyramid.as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee frame generation inpainting pyramid",
            &p.fi_inpainting_pyramid.pipelines[0],
            &group,
            [colour_spd.dispatch[0], colour_spd.dispatch[1], 1],
        );
        if colour_spd.mips > 6 {
            dispatch(
                encoder,
                "ackee frame generation inpainting pyramid (last)",
                &p.fi_inpainting_pyramid.pipelines[1],
                &group,
                [1, 1, 1],
            );
        }

        // Inpainting, into the output or the staging texture the draw copies from.
        let (target, target_format) = match &r.staging_output {
            Some(staging) => (&staging.view, intermediate_format),
            None => (&output, output_format),
        };
        let inpainting = usize::from(target_format == wgpu::TextureFormat::Rgba8Unorm);
        let group = p.fi_inpainting[inpainting].bind(
            device,
            &[
                fi.clone(),
                r.inpainting_pyramid.as_entire_binding(),
                View(&r.interpolated.view),
                View(ui),
                View(target),
            ],
        );
        dispatch(
            encoder,
            "ackee frame generation inpainting",
            &p.fi_inpainting[inpainting].pipelines[0],
            &group,
            display_groups,
        );

        if let Some(staging) = &r.staging_output {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee frame generation blit"),
                layout: &self.blit.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: View(&staging.view),
                }],
            });
            let pipeline = self.blit.pipeline(device, output_format);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee frame generation blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: crate::stamp().render(),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(
                0.0,
                0.0,
                display_size[0] as f32,
                display_size[1] as f32,
                0.0,
                1.0,
            );
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }

        // 4. Keep this frame for the next one.
        encoder.copy_texture_to_texture(
            inputs.current.as_image_copy(),
            r.previous_interpolation_source.texture.as_image_copy(),
            wgpu::Extent3d {
                width: display_size[0],
                height: display_size[1],
                depth_or_array_layers: 1,
            },
        );

        Ok(())
    }
}
