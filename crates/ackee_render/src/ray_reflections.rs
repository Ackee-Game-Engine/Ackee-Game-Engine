//! Ray-traced reflections: the passes that trace the ray scene and turn one ray a pixel into
//! something the shading can use ([ADR 0032](../../../docs/adr/0032-ray-scene.md)).
//!
//! Three compute passes, all at the traced resolution (half the frame's by default):
//!
//! 1. `ray-traced reflections` (`ray_reflections.wgsl`) traces one GGX ray a pixel and shades
//!    what it hits through `common/ray_scene.wgsl`, writing the radiance, the hit distance and
//!    the hit point's screen motion.
//! 2. `reflection denoiser` (`ray_denoise.wgsl`, `cs_temporal`) blends the frame into the
//!    reprojected history, clamped to this frame's neighbourhood.
//! 3. The same shader's `cs_atrous` blurs the result with a radius that grows with roughness.
//!
//! The forward shader reads the last pass's target in place of the prefiltered environment's
//! specular, and Phase 13's screen-space trace fills the pixels this one skipped. Nothing here
//! exists without [`crate::RenderCaps::ray_query`].

use std::borrow::Cow;

use ackee_core::math::Mat4;
use bytemuck::{Pod, Zeroable};

use crate::ray_scene::RayScene;

/// The traced radiance and the denoiser's history.
const REFLECTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The hit point's motion in normalized device coordinates, in rg. Four channels rather than
/// two because `Rg16Float` is not a storage format WebGPU guarantees and wgpu refuses it.
const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Frames a pixel may accumulate before it stops taking new rays into account. Higher is
/// quieter and slower to react; 32 settles in about half a second at 60 Hz.
const MAX_ACCUMULATED_FRAMES: f32 = 32.0;
/// The widest the spatial blur reaches, in traced texels, at the roughness the trace stops at.
const MAX_BLUR_RADIUS: f32 = 3.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ReflectionParams {
    inverse_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    size: [f32; 4],
    settings: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DenoiseParams {
    size: [f32; 4],
    settings: [f32; 4],
}

/// The shader sources these passes are built from.
pub(crate) struct RayShaders<'a> {
    pub reflections: &'a str,
    pub denoise: &'a str,
}

/// What a frame's reflections are traced with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReflectionFrame {
    pub view_proj: Mat4,
    /// How far a ray travels, in meters.
    pub distance: f32,
    /// The roughness a surface stops tracing at.
    pub max_roughness: f32,
}

struct Targets {
    /// The traced resolution, which is the frame's divided by the scale.
    width: u32,
    height: u32,
    /// Pixels per traced pixel (1 or 2).
    scale: u32,
    traced: wgpu::TextureView,
    motion: wgpu::TextureView,
    /// The temporal pass's output, which is also next frame's history.
    accumulated: wgpu::Texture,
    accumulated_view: wgpu::TextureView,
    history: wgpu::Texture,
    history_view: wgpu::TextureView,
    /// What the shading reads.
    resolved: wgpu::TextureView,
    trace_params: wgpu::Buffer,
    denoise_params: wgpu::Buffer,
}

/// The pipelines, layouts and targets of the traced reflections.
pub(crate) struct RayReflections {
    /// Bind group 1 of the trace: the arena, the table and the acceleration structures.
    scene_layout: wgpu::BindGroupLayout,
    /// Bind group 2 of the trace: the parameters, the pre-pass and the targets.
    trace_layout: wgpu::BindGroupLayout,
    /// The denoiser's one bind group.
    denoise_layout: wgpu::BindGroupLayout,
    trace: wgpu::ComputePipeline,
    temporal: wgpu::ComputePipeline,
    atrous: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
    /// 1x1 black: what the shading reads where nothing traced.
    empty: wgpu::TextureView,
    targets: Option<Targets>,
    /// Bumped when the targets are recreated, so the frame bind group is rebuilt.
    pub generation: u64,
    /// Whether the history holds anything worth reprojecting.
    history_valid: bool,
    /// The view-projection the history was traced with. Kept here rather than taken from the
    /// pre-pass, whose own copy exists only while temporal anti-aliasing is on.
    previous_view_proj: Option<Mat4>,
    frame: u32,
}

impl std::fmt::Debug for RayReflections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RayReflections")
            .field(
                "traced",
                &self.targets.as_ref().map(|t| (t.width, t.height)),
            )
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl RayReflections {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shaders: &RayShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        texture_capacity: u32,
        // Whether the pre-pass's depth copy is filterable (`Rgba8Unorm` where the GPU cannot
        // render to 32-bit float textures, `R32Float` otherwise). Both are only read texel by
        // texel here, but a bind group's sample type has to match the view's exactly.
        depth_filterable: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let storage_buffer = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ray scene layout"),
            entries: &[
                storage_buffer(0),
                storage_buffer(1),
                storage_buffer(2),
                storage_buffer(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: compute,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: std::num::NonZeroU32::new(texture_capacity),
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: compute,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: compute,
                    ty: wgpu::BindingType::AccelerationStructure {
                        vertex_return: false,
                    },
                    count: None,
                },
            ],
        });
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let sampled = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let storage_texture = |binding, format| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let depth_texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: depth_filterable,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let trace_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ray reflections layout"),
            entries: &[
                uniform(0),
                depth_texture(1),
                sampled(2),
                storage_texture(3, REFLECTION_FORMAT),
                storage_texture(4, MOTION_FORMAT),
            ],
        });
        let denoise_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee reflection denoiser layout"),
            entries: &[
                uniform(0),
                depth_texture(1),
                sampled(2),
                sampled(3),
                sampled(4),
                sampled(5),
                storage_texture(6, REFLECTION_FORMAT),
            ],
        });

        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            })
        };
        let trace_module = module("ackee ray reflections", shaders.reflections);
        let denoise_module = module("ackee reflection denoiser", shaders.denoise);
        let trace_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee ray reflections"),
                bind_group_layouts: &[Some(frame_layout), Some(&scene_layout), Some(&trace_layout)],
                immediate_size: 0,
            });
        let denoise_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee reflection denoiser"),
                bind_group_layouts: &[Some(&denoise_layout)],
                immediate_size: 0,
            });
        let pipeline = |label, layout, module, entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let empty = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee no traced reflections"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: REFLECTION_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            empty.as_image_copy(),
            &[0; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        Self {
            trace: pipeline(
                "ackee ray reflections",
                &trace_pipeline_layout,
                &trace_module,
                "cs_trace",
            ),
            temporal: pipeline(
                "ackee reflection temporal",
                &denoise_pipeline_layout,
                &denoise_module,
                "cs_temporal",
            ),
            atrous: pipeline(
                "ackee reflection blur",
                &denoise_pipeline_layout,
                &denoise_module,
                "cs_atrous",
            ),
            scene_layout,
            trace_layout,
            denoise_layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ackee ray sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            empty: empty.create_view(&Default::default()),
            targets: None,
            generation: 0,
            history_valid: false,
            previous_view_proj: None,
            frame: 0,
        }
    }

    /// What the forward shader reads in place of the prefiltered specular; a 1x1 black texture
    /// with no confidence when nothing traced this frame.
    pub fn resolved_view(&self, enabled: bool) -> &wgpu::TextureView {
        match (&self.targets, enabled) {
            (Some(targets), true) => &targets.resolved,
            _ => &self.empty,
        }
    }

    /// Creates the size-dependent targets. `scale` is pixels per traced pixel.
    pub fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32, scale: u32) {
        let (traced_width, traced_height) =
            (width.div_ceil(scale).max(1), height.div_ceil(scale).max(1));
        if self
            .targets
            .as_ref()
            .is_some_and(|t| (t.width, t.height, t.scale) == (traced_width, traced_height, scale))
        {
            return;
        }
        use wgpu::TextureUsages as U;
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: traced_width,
                    height: traced_height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let traced = texture(
            "ackee traced reflections",
            REFLECTION_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING,
        );
        let motion = texture(
            "ackee reflection motion",
            MOTION_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING,
        );
        let accumulated = texture(
            "ackee accumulated reflections",
            REFLECTION_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let history = texture(
            "ackee reflection history",
            REFLECTION_FORMAT,
            U::TEXTURE_BINDING | U::COPY_DST,
        );
        let resolved = texture(
            "ackee denoised reflections",
            REFLECTION_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING,
        );
        let uniform_buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        self.targets = Some(Targets {
            width: traced_width,
            height: traced_height,
            scale,
            traced: traced.create_view(&Default::default()),
            motion: motion.create_view(&Default::default()),
            accumulated_view: accumulated.create_view(&Default::default()),
            accumulated,
            history_view: history.create_view(&Default::default()),
            history,
            resolved: resolved.create_view(&Default::default()),
            trace_params: uniform_buffer(
                "ackee ray reflection params",
                size_of::<ReflectionParams>() as u64,
            ),
            denoise_params: uniform_buffer(
                "ackee reflection denoise params",
                size_of::<DenoiseParams>() as u64,
            ),
        });
        self.history_valid = false;
        self.generation += 1;
    }

    /// Forgets the accumulated reflections (a cut, a resize, or reflections turned back on).
    pub fn reset_history(&mut self) {
        self.history_valid = false;
        self.previous_view_proj = None;
    }

    /// Writes this frame's parameters and steps the frame counter the Halton points follow.
    pub fn prepare(&mut self, queue: &wgpu::Queue, frame: ReflectionFrame) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let params = ReflectionParams {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            previous_view_proj: self
                .previous_view_proj
                .unwrap_or(frame.view_proj)
                .to_cols_array_2d(),
            size: [
                targets.width as f32,
                targets.height as f32,
                targets.scale as f32,
                self.frame as f32,
            ],
            settings: [
                frame.distance.max(0.1),
                frame.max_roughness.clamp(0.0, 1.0),
                f32::from(u8::from(self.history_valid)),
                0.0,
            ],
        };
        queue.write_buffer(&targets.trace_params, 0, bytemuck::bytes_of(&params));
        let denoise = DenoiseParams {
            size: [
                targets.width as f32,
                targets.height as f32,
                targets.scale as f32,
                f32::from(u8::from(self.history_valid)),
            ],
            settings: [
                MAX_BLUR_RADIUS,
                MAX_ACCUMULATED_FRAMES,
                frame.max_roughness.clamp(0.01, 1.0),
                0.0,
            ],
        };
        queue.write_buffer(&targets.denoise_params, 0, bytemuck::bytes_of(&denoise));
        self.previous_view_proj = Some(frame.view_proj);
        self.frame = self.frame.wrapping_add(1);
    }

    /// The bind group for the ray scene. wgpu checks at bind-group creation that the TLAS has
    /// been built, and the TLAS is rebuilt every frame, so this is made inside the reflection
    /// pass rather than kept: the build pass has just recorded into the same encoder.
    fn scene_group(
        &self,
        device: &wgpu::Device,
        scene: &RayScene,
        textures: &[&wgpu::TextureView],
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ray scene"),
            layout: &self.scene_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene.arena().vertex_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scene.arena().index_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: scene.objects().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: scene.materials().buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureViewArray(textures),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: scene.tlas().as_binding(),
                },
            ],
        })
    }

    /// Traces the reflections and denoises them. `frame_group` is the lighting's bind group 0.
    #[allow(
        clippy::too_many_arguments,
        reason = "the pass borrows the renderer's device, encoder and pre-pass targets"
    )]
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &RayScene,
        textures: &[&wgpu::TextureView],
        frame_group: &wgpu::BindGroup,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let groups = (targets.width.div_ceil(8), targets.height.div_ceil(8));
        let trace_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ray reflections"),
            layout: &self.trace_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: targets.trace_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(normals),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&targets.traced),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&targets.motion),
                },
            ],
        });
        // The denoiser's two passes share a layout: the temporal one reads the trace and the
        // history, the spatial one reads the temporal result and ignores the history.
        let denoise_group = |input: &wgpu::TextureView, output: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee reflection denoiser"),
                layout: &self.denoise_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: targets.denoise_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(normals),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(input),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&targets.motion),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(&targets.history_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(output),
                    },
                ],
            })
        };
        let temporal_group = denoise_group(&targets.traced, &targets.accumulated_view);
        let atrous_group = denoise_group(&targets.accumulated_view, &targets.resolved);
        let scene_group = self.scene_group(device, scene, textures);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee ray-traced reflections"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.trace);
            pass.set_bind_group(0, frame_group, &[]);
            pass.set_bind_group(1, &scene_group, &[]);
            pass.set_bind_group(2, &trace_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        let targets = self.targets.as_ref().expect("checked above");
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee reflection denoiser"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.temporal);
            pass.set_bind_group(0, &temporal_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
            pass.set_pipeline(&self.atrous);
            pass.set_bind_group(0, &atrous_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        // The temporal result, not the blurred one, is what next frame reprojects: feeding a
        // blur back into itself smears a reflection across the screen over a few seconds.
        encoder.copy_texture_to_texture(
            targets.accumulated.as_image_copy(),
            targets.history.as_image_copy(),
            wgpu::Extent3d {
                width: targets.width,
                height: targets.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Call once the frame's commands are submitted: the history now holds something.
    pub fn set_history_valid(&mut self) {
        self.history_valid = self.targets.is_some();
    }
}
