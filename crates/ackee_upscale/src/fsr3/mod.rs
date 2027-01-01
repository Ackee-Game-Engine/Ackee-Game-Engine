//! AMD FidelityFX FSR 3.1's upscaler ported to WGSL compute (Phase 22).
//!
//! The port follows the FidelityFX SDK v1.1.4 (MIT; see `LICENSES.md`): the same passes in the
//! same order with the same arithmetic, the 32-bit paths (`FFX_HALF` 0), the permutation for
//! Ackee's inputs (HDR colour, render-size motion without jitter, depth 0 near to 1 far with a
//! finite far plane) and the host-side constants of `ffx_fsr3upscaler.cpp`. Each frame runs:
//!
//! 1. **Prepare inputs** (render size): the dilated depth and motion, the previous frame's
//!    nearest depth reconstructed by pushing this frame's depth along its motion, the farthest
//!    depth and the frame's luma.
//! 2. **Luma pyramid** (SPD): the half-size farthest depth, and the scene's average luma and
//!    auto-exposure (the SDK's frame info), run as the tiles and then the last workgroup.
//! 3. **Shading change pyramid** (SPD): how the luma changed against the reprojected last frame.
//! 4. **Shading change** (half size) from the pyramid's first three mips.
//! 5. **Prepare reactivity** (render size): disocclusion, motion divergence, shading change and
//!    the reactive and transparency masks dilated into one texture; the accumulation count;
//!    new locks on thin features.
//! 6. **Luma instability** (render size): four frames of luma history and how much a pixel
//!    flickers.
//! 7. **Accumulate** (output size): reproject the history with a Lanczos kernel, upsample the
//!    frame with one, rectify the history against the frame's neighbourhood and blend.
//! 8. **RCAS** (output size), when sharpening.
//!
//! The internal resources are allocated for the size of the input colour texture (FSR's
//! maximum render size) and the output size, and reallocated, with the history reset, when
//! either changes. Inside that, the render size may change from frame to frame, which FSR
//! handles as dynamic resolution. `fsr3/resources.rs` lists the resources and their formats.
//!
//! # Conversions from the engine's conventions
//!
//! - **Motion** is the engine's NDC delta (current minus previous, +y up) and FSR's is a UV
//!   offset to where the pixel was (+y down): FSR's is `motion * (-0.5, 0.5)`, which the
//!   motion vector scale constant applies (the SDK's `motionVectorScale` of `(-0.5 * width,
//!   0.5 * height)`). The motion has no jitter in it, so there is no jitter cancellation.
//! - **Jitter**: FSR's is in render pixels with +y down (its projection offset is `(2x / w,
//!   -2y / h)`), so the engine's y is negated.
//! - **Depth**: not inverted, not infinite; the device-to-view constants come from the near
//!   and far planes and the vertical field of view as the SDK computes them.
//! - **Exposure**: the colour is not pre-exposed (pre-exposure 1) and the engine's exposure is
//!   FSR's exposure input, a value here rather than a 1x1 texture. FSR applies it for its
//!   internal tonemapping and divides it out before writing, so the output is linear HDR in the
//!   input's scale. FSR's own auto-exposure is computed (in the frame info) but not used, as in
//!   the SDK without `FFX_FSR3UPSCALER_ENABLE_AUTO_EXPOSURE`.
//! - **Sharpness** 0 to 1 is the SDK's: RCAS runs above 0 with `FsrRcasCon(2 - 2 * sharpness)`.
//! - **Frame time** is the SDK's milliseconds; **jitter phases** is the target the SDK's
//!   jitter sequence length steps towards, one a frame.
//! - Missing reactive and transparency masks are a 1x1 zero texture, as in the SDK.
//!
//! # Where the port differs from the HLSL, and why
//!
//! - **SPD** uses its workgroup-memory path (`FFX_SPD_NO_WAVE_OPERATIONS`). The SDK's single
//!   dispatch hands the tiles' results to the last workgroup to finish through a global
//!   atomic counter and a `globallycoherent` texture; WGSL promises no memory coherence
//!   between workgroups in a dispatch, so the last workgroup's part is a second, one-workgroup
//!   dispatch (for the luma pyramid) with the same arithmetic. The shading change pyramid
//!   stops at mip 2: the SDK computes mips 3 to 5 and the last workgroup, but nothing reads
//!   them.
//! - **Formats**: see `fsr3/resources.rs`. Values the SDK keeps as 16-bit floats in formats WebGPU
//!   cannot write are rounded to half precision in the shader; the reconstructed depth, whose
//!   `InterlockedMin` on a texture WebGPU lacks, is an `atomicMax` on a buffer of the distance
//!   below 1.0, which orders the same and makes a zeroed buffer the SDK's clear value.
//! - **Out-of-range access**: D3D reads zero outside a resource and drops writes there; WGSL
//!   leaves both to the implementation, so every load and store checks its bounds. The engine's
//!   inputs may be larger than the render size, and nothing outside the render size is read.
//! - **Undefined arithmetic** the SDK relies on D3D to define is written out: the first frame's
//!   division by the previous frame's zero render size (a NaN that fails every test), the 0/0
//!   in the motion divergence and the thin-feature test, `pow(0, y)`, `log(0)`, and RCAS's
//!   `rcp(0)` and `max(NaN, x)`.
//! - **Lanczos**: the reference kernel for the history and the approximation for the upsample,
//!   which is what the SDK compiles for every GPU except wave32/64 AMD ones, which get a LUT.
//! - **Reset** rebuilds the context, as destroying and re-creating the SDK's would. The SDK's own
//!   reset keeps the previous frame's jitter, sizes and luma, so its first frame after a cut still
//!   measures shading change against the frame before; here that frame is exactly what a new
//!   upscaler would produce.
//! - The debug view pass and the reactive mask generators are not ported.
//! - WebGPU's resource limits: every pass binds at most four storage textures and four storage
//!   buffers, which is why the SPD mips are split as they are.

mod constants;
mod pipelines;
mod resources;
mod shaders;

use crate::{UpscaleError, UpscaleInputs, Upscaler};
use constants::{Context, FrameParams};
use pipelines::Pipelines;
use resources::Resources;
use wgpu::util::DeviceExt;

/// The FSR 3.1 upscaler. See the module documentation.
pub struct Fsr3 {
    pipelines: Pipelines,
    sampler: wgpu::Sampler,
    /// The 1x1 zero texture for a missing reactive or transparency mask.
    no_mask: wgpu::TextureView,
    state: Option<State>,
}

/// The size-dependent half: the resources and the context that goes with them.
struct State {
    resources: Resources,
    context: Context,
}

impl std::fmt::Debug for Fsr3 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sizes = self
            .state
            .as_ref()
            .map(|s| (s.resources.max_render_size, s.resources.upscale_size));
        f.debug_struct("Fsr3")
            .field("max_render_size_and_output_size", &sizes)
            .finish_non_exhaustive()
    }
}

impl Fsr3 {
    /// Creates the pipelines. The internal resources are allocated on the first frame.
    pub fn new(device: &wgpu::Device) -> Self {
        let pipelines = Pipelines::new(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee fsr3 linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let no_mask = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee fsr3 no mask"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            pipelines,
            sampler,
            no_mask,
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
        Err(UpscaleError::Failed(format!("fsr3: {what}")))
    }
}

fn fits(size: [u32; 2], texture: &wgpu::Texture) -> bool {
    size[0] <= texture.width() && size[1] <= texture.height()
}

/// Clears a texture view to zero with an empty render pass.
fn clear(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee fsr3 clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: crate::stamp().render(),
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::ComputePipeline,
    bind_group: &wgpu::BindGroup,
    groups: [u32; 2],
) {
    if groups[0] == 0 || groups[1] == 0 {
        return;
    }
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(label),
        timestamp_writes: crate::stamp().compute(),
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], 1);
}

impl Upscaler for Fsr3 {
    fn name(&self) -> &'static str {
        "fsr3"
    }

    fn record(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        let render_size = inputs.render_size;
        let upscale_size = inputs.output_size;
        if render_size.contains(&0) || upscale_size.contains(&0) {
            return Ok(());
        }
        check(
            fits(render_size, inputs.colour),
            "the render size is larger than the colour texture",
        )?;
        check(
            fits(render_size, inputs.depth),
            "the render size is larger than the depth texture",
        )?;
        check(
            fits(render_size, inputs.motion),
            "the render size is larger than the motion texture",
        )?;
        check(
            fits(upscale_size, inputs.output),
            "the output size is larger than the output texture",
        )?;
        check(
            inputs.depth.format() == wgpu::TextureFormat::R32Float,
            "the depth is not R32Float",
        )?;
        check(
            inputs.output.format() == wgpu::TextureFormat::Rgba16Float
                && inputs
                    .output
                    .usage()
                    .contains(wgpu::TextureUsages::STORAGE_BINDING),
            "the output is not an Rgba16Float storage texture",
        )?;

        // FSR's maximum render size is the colour texture's.
        let max_render_size = [inputs.colour.width(), inputs.colour.height()];
        let state = match &mut self.state {
            Some(state)
                if state.resources.max_render_size == max_render_size
                    && state.resources.upscale_size == upscale_size =>
            {
                state
            }
            state => state.insert(State {
                resources: Resources::new(device, max_render_size, upscale_size),
                context: Context::new(max_render_size, upscale_size),
            }),
        };

        let params = FrameParams::from_engine(inputs, render_size, upscale_size);
        let plan = state.context.prepare(&params);
        let r = &state.resources;
        let p = &self.pipelines;

        let constants = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee fsr3 constants"),
            contents: bytemuck::bytes_of(&state.context.constants),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let cb = constants.as_entire_binding();

        // The SDK's `isOddFrame` resource selection.
        let (previous, current) = if plan.odd { (1, 0) } else { (0, 1) };
        let current_luma = usize::from(plan.odd);
        let previous_luma = 1 - current_luma;

        // Clears.
        if plan.first_execution {
            for texture in r.accumulation.iter().chain(&r.luma) {
                clear(encoder, &texture.view);
            }
        }
        encoder.clear_buffer(&r.reconstructed_depth, 0, None);
        for view in &r.spd_mip_views {
            clear(encoder, view);
        }

        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let colour = view(inputs.colour);
        let depth = view(inputs.depth);
        let motion = view(inputs.motion);
        let output = view(inputs.output);
        let reactive = inputs.reactive.map(view);
        let transparency = inputs.transparency.map(view);
        let reactive = reactive.as_ref().unwrap_or(&self.no_mask);
        let transparency = transparency.as_ref().unwrap_or(&self.no_mask);

        use wgpu::BindingResource::{Sampler, TextureView as View};
        let sampler = Sampler(&self.sampler);

        let src = [render_size[0].div_ceil(8), render_size[1].div_ceil(8)];
        let dst = [upscale_size[0].div_ceil(8), upscale_size[1].div_ceil(8)];
        let shading_change = [
            ((render_size[0] as f32 * 0.5) as u32).div_ceil(8),
            ((render_size[1] as f32 * 0.5) as u32).div_ceil(8),
        ];

        // 1. Prepare inputs.
        let group = p.prepare_inputs.bind(
            device,
            &[
                cb.clone(),
                View(&motion),
                View(&depth),
                View(&colour),
                View(&r.dilated_motion_vectors.view),
                View(&r.dilated_depth.view),
                r.reconstructed_depth.as_entire_binding(),
                View(&r.farthest_depth.view),
                View(&r.luma[current_luma].view),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 prepare inputs",
            &p.prepare_inputs.pipelines[0],
            &group,
            src,
        );

        // 2. Luma pyramid: the tiles, then the last workgroup.
        let group = p.luma_pyramid.bind(
            device,
            &[
                cb.clone(),
                View(&r.luma[current_luma].view),
                View(&r.farthest_depth.view),
                r.spd_mip5.as_entire_binding(),
                View(&r.farthest_depth_mip1.view),
                r.frame_info.as_entire_binding(),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 luma pyramid",
            &p.luma_pyramid.pipelines[0],
            &group,
            plan.spd_dispatch,
        );
        if plan.spd_mips > 6 {
            dispatch(
                encoder,
                "ackee fsr3 luma pyramid (last)",
                &p.luma_pyramid.pipelines[1],
                &group,
                [1, 1],
            );
        }

        // 3. Shading change pyramid.
        let group = p.shading_change_pyramid.bind(
            device,
            &[
                cb.clone(),
                View(&r.luma[current_luma].view),
                View(&r.luma[previous_luma].view),
                View(&r.dilated_motion_vectors.view),
                View(&r.spd_mip_views[0]),
                View(&r.spd_mip_views[1]),
                View(&r.spd_mip_views[2]),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 shading change pyramid",
            &p.shading_change_pyramid.pipelines[0],
            &group,
            plan.spd_dispatch,
        );

        // 4. Shading change.
        let group = p.shading_change.bind(
            device,
            &[
                cb.clone(),
                View(&r.spd_mips.view),
                sampler.clone(),
                View(&r.shading_change.view),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 shading change",
            &p.shading_change.pipelines[0],
            &group,
            shading_change,
        );

        // 5. Prepare reactivity.
        let group = p.prepare_reactivity.bind(
            device,
            &[
                cb.clone(),
                r.reconstructed_depth.as_entire_binding(),
                View(&r.dilated_motion_vectors.view),
                View(&r.dilated_depth.view),
                View(reactive),
                View(transparency),
                View(&r.accumulation[previous].view),
                View(&r.shading_change.view),
                View(&r.luma[current_luma].view),
                sampler.clone(),
                View(&r.dilated_reactive_masks.view),
                r.new_locks.as_entire_binding(),
                View(&r.accumulation[current].view),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 prepare reactivity",
            &p.prepare_reactivity.pipelines[0],
            &group,
            src,
        );

        // 6. Luma instability.
        let group = p.luma_instability.bind(
            device,
            &[
                cb.clone(),
                View(&r.dilated_reactive_masks.view),
                View(&r.dilated_motion_vectors.view),
                View(&r.luma_history[previous].view),
                View(&r.farthest_depth_mip1.view),
                View(&r.luma[current_luma].view),
                sampler.clone(),
                View(&r.luma_history[current].view),
                View(&r.luma_instability.view),
            ],
        );
        dispatch(
            encoder,
            "ackee fsr3 luma instability",
            &p.luma_instability.pipelines[0],
            &group,
            src,
        );

        // 7. Accumulate.
        let group = p.accumulate.bind(
            device,
            &[
                cb.clone(),
                View(&r.dilated_reactive_masks.view),
                View(&r.dilated_motion_vectors.view),
                View(&r.internal_upscaled[previous].view),
                View(&r.farthest_depth_mip1.view),
                View(&r.luma_instability.view),
                View(&colour),
                sampler.clone(),
                View(&r.internal_upscaled[current].view),
                View(&output),
                r.new_locks.as_entire_binding(),
            ],
        );
        let accumulate = &p.accumulate.pipelines[usize::from(plan.sharpening)];
        dispatch(encoder, "ackee fsr3 accumulate", accumulate, &group, dst);

        // 8. RCAS.
        if plan.sharpening {
            let group = p.rcas.bind(
                device,
                &[
                    cb.clone(),
                    View(&r.internal_upscaled[current].view),
                    View(&output),
                ],
            );
            let groups = [upscale_size[0].div_ceil(16), upscale_size[1].div_ceil(16)];
            dispatch(
                encoder,
                "ackee fsr3 rcas",
                &p.rcas.pipelines[0],
                &group,
                groups,
            );
        }

        Ok(())
    }
}
