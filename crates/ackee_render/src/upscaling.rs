//! The renderer's side of a temporal upscaler (Phase 22): what it hands one besides the frame.
//!
//! An upscaler ([`ackee_upscale::Upscaler`]) takes the jittered frame at the render size, its
//! depth and its motion, and writes the output's size. Three things it needs are not in a frame
//! the renderer draws for TAA, and this module makes them:
//!
//! - **Motion for the sky.** The pre-pass writes motion only where geometry was drawn; the sky
//!   is the camera's motion alone, filled in here so every pixel carries a vector (TAA works the
//!   same vector out for itself, in its resolve).
//! - **The reactive and transparency masks.** Particles, precipitation, hair strands and
//!   transparent materials are drawn after the opaque scene with no motion vectors of their
//!   own; an upscaler that reprojected them by the surface behind them would smear them into
//!   trails. The forward pass keeps the opaque scene before its first transparent draw and the
//!   masks are the difference the transparent passes made (see `upscale_inputs.wgsl`).
//! - **Somewhere to write.** An `Rgba16Float` texture at the output's size, which the bloom,
//!   the metering and the composite then read instead of the scene target.
//!
//! The upscaler itself is the renderer's (`Renderer::make_upscaler`): this module holds no
//! history, so it is the same for every upscaler, and the step that runs one is in one place in
//! the frame for DLSS, ray reconstruction and frame generation to hook into.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};

use crate::post::HDR_FORMAT;

/// The masks' format: one channel, 0 to 1, which is what every upscaler reads them as.
pub(crate) const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The pre-pass's motion vectors, which the sky's motion is written into.
const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// Which debug view the debug pass draws (`Params::settings.x` in `upscale_inputs.wgsl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpscaleDebug {
    MotionVectors = 0,
    ReactiveMask = 1,
    /// The reactive mask's view with no upscaler drawing: there is no mask, so it is black.
    Black = 2,
}

/// The uniform the passes read. Must match `Params` in `upscale_inputs.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    reprojection: [[f32; 4]; 4],
    settings: [f32; 4],
}

/// The textures the upscaled frame is made with, at one render size and one output size.
pub(crate) struct UpscaleTargets {
    render_size: (u32, u32),
    output_size: (u32, u32),
    /// The opaque scene and its sky, copied out of the scene target before the first
    /// transparent draw.
    pub opaque: wgpu::Texture,
    pub opaque_view: wgpu::TextureView,
    pub reactive: wgpu::Texture,
    pub reactive_view: wgpu::TextureView,
    pub transparency: wgpu::Texture,
    pub transparency_view: wgpu::TextureView,
    /// What the upscaler writes and the post-processing reads.
    pub output: wgpu::Texture,
    pub output_view: wgpu::TextureView,
    /// Names `output` to the post-processing, which rebuilds its chain only for a new one.
    pub id: u64,
}

/// The passes that make an upscaler's inputs, and the textures they make them in.
pub(crate) struct UpscaleGpu {
    layout: wgpu::BindGroupLayout,
    sky_motion: wgpu::RenderPipeline,
    masks: wgpu::RenderPipeline,
    debug: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    targets: Option<UpscaleTargets>,
}

/// The identifier the next output texture gets. Global rather than per [`UpscaleGpu`], because
/// a shader reload makes a new one and the post-processing must never mistake the new one's
/// first texture for the old one's.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl UpscaleGpu {
    pub fn new(device: &wgpu::Device, source: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee upscale inputs"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        // Everything is read with textureLoad, so the textures bind unfilterable: the pre-pass
        // depth is R32Float on the Full tier, which a filtering binding would refuse.
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee upscale inputs layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee upscale inputs"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, entry, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache,
            })
        };
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let sky_motion = pipeline(
            "ackee sky motion",
            "fs_sky_motion",
            &[target(VELOCITY_FORMAT)],
        );
        let masks = pipeline(
            "ackee reactive mask",
            "fs_masks",
            &[target(MASK_FORMAT), target(MASK_FORMAT)],
        );
        let debug = pipeline("ackee upscale debug", "fs_debug", &[target(HDR_FORMAT)]);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee upscale inputs"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            sky_motion,
            masks,
            debug,
            params,
            targets: None,
        }
    }

    /// The textures, made at these sizes if they are not already. Returns whether they were
    /// made, which is a reason to reset the upscaler's history.
    pub fn ensure_targets(
        &mut self,
        device: &wgpu::Device,
        render_size: (u32, u32),
        output_size: (u32, u32),
    ) -> bool {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.render_size == render_size && t.output_size == output_size)
        {
            return false;
        }
        let texture = |label, (width, height): (u32, u32), format, usage| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            (texture, view)
        };
        use wgpu::TextureUsages as U;
        let (opaque, opaque_view) = texture(
            "ackee opaque colour",
            render_size,
            HDR_FORMAT,
            U::COPY_DST | U::TEXTURE_BINDING,
        );
        let mask_usage = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING;
        let (reactive, reactive_view) =
            texture("ackee reactive mask", render_size, MASK_FORMAT, mask_usage);
        let (transparency, transparency_view) = texture(
            "ackee transparency mask",
            render_size,
            MASK_FORMAT,
            mask_usage,
        );
        let (output, output_view) = texture(
            "ackee upscaled",
            output_size,
            HDR_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.targets = Some(UpscaleTargets {
            render_size,
            output_size,
            opaque,
            opaque_view,
            reactive,
            reactive_view,
            transparency,
            transparency_view,
            output,
            output_view,
            id,
        });
        true
    }

    /// The textures, once [`UpscaleGpu::ensure_targets`] has made them.
    pub fn targets(&self) -> Option<&UpscaleTargets> {
        self.targets.as_ref()
    }

    /// Lets the textures go, when no upscaler is drawing.
    pub fn release_targets(&mut self) {
        self.targets = None;
    }

    /// Writes this frame's uniform: the camera's reprojection (last frame's unjittered
    /// view-projection times the inverse of this frame's) and the debug view.
    pub fn prepare(
        &self,
        queue: &wgpu::Queue,
        reprojection: ackee_core::math::Mat4,
        debug: UpscaleDebug,
    ) {
        let params = Params {
            reprojection: reprojection.to_cols_array_2d(),
            settings: [debug as u32 as f32, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
    }

    fn group(
        &self,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
        first: &wgpu::TextureView,
        second: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee upscale inputs"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                view(1, depth),
                view(2, first),
                view(3, second),
            ],
        })
    }

    /// Fills the camera's motion into `velocity` wherever `depth` says nothing was drawn.
    pub fn record_sky_motion(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
    ) {
        let group = self.group(device, depth, depth, depth);
        fullscreen(
            encoder,
            "ackee sky motion",
            &[velocity],
            &self.sky_motion,
            &group,
        );
    }

    /// Writes the reactive and transparency masks from the finished colour and the opaque
    /// scene kept before the first transparent draw.
    pub fn record_masks(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        finished: &wgpu::TextureView,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let group = self.group(device, depth, finished, &targets.opaque_view);
        fullscreen(
            encoder,
            "ackee reactive mask",
            &[&targets.reactive_view, &targets.transparency_view],
            &self.masks,
            &group,
        );
    }

    /// Draws the motion-vector or reactive-mask debug view over `hdr`. `motion` is the
    /// pre-pass's motion vectors; the masks are this module's own, where it has them.
    pub fn record_debug(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        motion: &wgpu::TextureView,
        hdr: &wgpu::TextureView,
        view: UpscaleDebug,
    ) {
        let (first, second) = match (view, self.targets.as_ref()) {
            (UpscaleDebug::ReactiveMask, Some(targets)) => {
                (&targets.reactive_view, &targets.transparency_view)
            }
            _ => (motion, depth),
        };
        let group = self.group(device, depth, first, second);
        fullscreen(encoder, "ackee upscale debug", &[hdr], &self.debug, &group);
    }
}

/// One fullscreen triangle into `targets`, loading what is there: the sky's motion keeps the
/// geometry's where it discards, and the masks and the debug views cover every pixel anyway.
fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    targets: &[&wgpu::TextureView],
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = targets
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        })
        .collect();
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &attachments,
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
