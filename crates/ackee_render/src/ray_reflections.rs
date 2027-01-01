//! Ray-traced reflections: the passes that trace the ray scene and turn one ray a pixel into
//! something the shading can use ([ADR 0033](../../../docs/adr/0033-ray-scene.md)).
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
//!
//! A frame denoised by DLSS Ray Reconstruction ([`crate::ray_reconstruction`]) runs the trace
//! alone, at the render size, and copies the raw rays to where the shading reads the denoised
//! ones: NVIDIA's denoiser wants the noise. A copy rather than the trace's own target, because
//! the trace binds the frame group the shading reads through, and a texture cannot be written
//! as storage while that group samples it.

use std::borrow::Cow;

use ackee_core::math::Mat4;
use bytemuck::{Pod, Zeroable};

/// The traced radiance and the denoiser's history.
const REFLECTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The hit point's motion in normalized device coordinates, in rg. Four channels rather than
/// two because `Rg16Float` is not a storage format WebGPU guarantees and wgpu refuses it.
const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Frames a pixel may accumulate before it stops taking new rays into account. Higher is
/// quieter and slower to react; 32 settles in about half a second at 60 Hz.
const MAX_ACCUMULATED_FRAMES: f32 = 32.0;
/// The widest the spatial blur reaches, in traced texels, at the roughness the trace stops at.
const MAX_BLUR_RADIUS: f32 = 4.0;
/// The a-trous filter's passes, by the step each takes between its taps, in traced texels. Each
/// pass reaches two steps out, so three of them cover a 29-texel footprint for the price of
/// seventy-five taps; a pass whose step the radius does not reach copies its input through.
const ATROUS_STEPS: [f32; 3] = [1.0, 2.0, 4.0];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ReflectionParams {
    inverse_view_proj: [[f32; 4]; 4],
    view_proj: [[f32; 4]; 4],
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
    /// The camera's view-projection *without* the temporal anti-aliasing jitter.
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
    /// Where the a-trous passes hand their work on to each other: the first writes one, the
    /// second reads it and writes the other, and the last writes `resolved`.
    scratch: [wgpu::TextureView; 2],
    /// What the shading reads.
    resolved: wgpu::TextureView,
    trace_params: wgpu::Buffer,
    denoise_params: wgpu::Buffer,
    /// One a pass: they differ in the step they take.
    atrous_params: [wgpu::Buffer; 3],
}

/// The pipelines, layouts and targets of the traced reflections.
pub(crate) struct RayReflections {
    /// Bind group 2 of the trace: the parameters, the pre-pass and the targets.
    trace_layout: wgpu::BindGroupLayout,
    /// The denoiser's one bind group.
    denoise_layout: wgpu::BindGroupLayout,
    trace: wgpu::ComputePipeline,
    /// The trace's shader, kept so the pipeline can follow a new scene layout
    /// ([`Self::rebuild_trace`]) without the sources.
    trace_module: wgpu::ShaderModule,
    temporal: wgpu::ComputePipeline,
    atrous: wgpu::ComputePipeline,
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
        // The ray scene's bind group layout, which the trace binds as group 1.
        scene_layout: &wgpu::BindGroupLayout,
        // Whether the pre-pass's depth copy is filterable (`Rgba8Unorm` where the GPU cannot
        // render to 32-bit float textures, `R32Float` otherwise). Both are only read texel by
        // texel here, but a bind group's sample type has to match the view's exactly.
        depth_filterable: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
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
                bind_group_layouts: &[Some(frame_layout), Some(scene_layout), Some(&trace_layout)],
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
            // A handle to the same module: the pipeline closure's borrows outlive this field.
            trace_module: trace_module.clone(),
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
            trace_layout,
            denoise_layout,
            empty: empty.create_view(&Default::default()),
            targets: None,
            generation: 0,
            history_valid: false,
            previous_view_proj: None,
            frame: 0,
        }
    }

    /// Builds the trace pipeline again against a new scene layout: the ray scene's bindless
    /// texture array grew (`MaterialTable::upload`), and the array's length is part of the
    /// layout. Only the trace binds the scene, so only it is rebuilt; the targets and the
    /// denoiser's history stay, and the frame that grew the array reflects like the one before.
    pub fn rebuild_trace(
        &mut self,
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        scene_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee ray reflections"),
            bind_group_layouts: &[
                Some(frame_layout),
                Some(scene_layout),
                Some(&self.trace_layout),
            ],
            immediate_size: 0,
        });
        self.trace = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee ray reflections"),
            layout: Some(&layout),
            module: &self.trace_module,
            entry_point: Some("cs_trace"),
            compilation_options: Default::default(),
            cache,
        });
    }

    /// What the forward shader reads in place of the prefiltered specular; a 1x1 black texture
    /// with no confidence when nothing traced this frame.
    pub fn resolved_view(&self, enabled: bool) -> &wgpu::TextureView {
        match (&self.targets, enabled) {
            (Some(targets), true) => &targets.resolved,
            _ => &self.empty,
        }
    }

    /// The trace's own target: rgb the radiance each ray found, a how far it went (0 where
    /// nothing was traced). `None` before the targets are made.
    pub fn traced_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|targets| &targets.traced)
    }

    /// How the image in each reflection moved since last frame, in normalized device
    /// coordinates, with 1 in blue where a ray was traced. The temporal anti-aliasing reads it:
    /// a reflection's history is where the reflection was, not where the mirror was.
    pub fn motion_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|targets| &targets.motion)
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
        // The copies are Ray Reconstruction's: the raw rays go to where the shading reads.
        let traced = texture(
            "ackee traced reflections",
            REFLECTION_FORMAT,
            U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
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
            U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_DST,
        );
        let scratch = [0, 1].map(|_| {
            texture(
                "ackee reflection denoiser scratch",
                REFLECTION_FORMAT,
                U::STORAGE_BINDING | U::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        });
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
            scratch,
            resolved: resolved.create_view(&Default::default()),
            atrous_params: [0, 1, 2].map(|_| {
                uniform_buffer(
                    "ackee reflection a-trous params",
                    size_of::<DenoiseParams>() as u64,
                )
            }),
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

    /// Moves last frame's camera with the world (a floating origin's rebase, Phase 55c), so the
    /// reflections reproject as though nothing moved.
    pub(crate) fn shift_origin(&mut self, delta: ackee_core::math::Vec3) {
        if let Some(view_proj) = self.previous_view_proj.as_mut() {
            *view_proj *= ackee_core::math::Mat4::from_translation(delta);
        }
    }

    /// Forgets the accumulated reflections (a cut, a resize, or reflections turned back on).
    pub fn reset_history(&mut self) {
        self.history_valid = false;
        self.previous_view_proj = None;
    }

    /// Forgets the accumulated reflections but not the camera: after a frame Ray Reconstruction
    /// denoised, which left the denoiser's history where it was but traced from a camera the
    /// next frame's reflection motion is measured against. Forgetting the camera too would
    /// hand every frame of Ray Reconstruction a motion of zero.
    pub fn forget_denoised_history(&mut self) {
        self.history_valid = false;
    }

    /// Writes this frame's parameters and steps the frame counter the Halton points follow.
    pub fn prepare(&mut self, queue: &wgpu::Queue, frame: ReflectionFrame) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let params = ReflectionParams {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            view_proj: frame.view_proj.to_cols_array_2d(),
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
        for (index, (buffer, step)) in targets.atrous_params.iter().zip(ATROUS_STEPS).enumerate() {
            // Negative on the last pass, which is how it knows to hand the hit distance on.
            let last = index + 1 == ATROUS_STEPS.len();
            let mut pass = denoise;
            pass.settings[3] = if last { -step } else { step };
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&pass));
        }
        self.previous_view_proj = Some(frame.view_proj);
        self.frame = self.frame.wrapping_add(1);
    }

    /// Traces the reflections and, with `denoise`, denoises them; without, the raw rays are
    /// copied to what the shading reads (a frame Ray Reconstruction denoises). `frame_group` is
    /// the lighting's bind group 0.
    #[allow(
        clippy::too_many_arguments,
        reason = "the pass borrows the renderer's device, encoder and pre-pass targets"
    )]
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene_group: &wgpu::BindGroup,
        frame_group: &wgpu::BindGroup,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        denoise: bool,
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
        // The denoiser's passes share a layout and bind different textures through it: the
        // temporal one filters the frame's rays against the history, with their motion beside
        // them; the spatial ones filter the pass before, with the frame's rays beside it for
        // the hit distance the last of them carries through to the shading.
        let denoise_group = |params: &wgpu::Buffer,
                             input: &wgpu::TextureView,
                             extra: &wgpu::TextureView,
                             output: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee reflection denoiser"),
                layout: &self.denoise_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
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
                        resource: wgpu::BindingResource::TextureView(extra),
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
        let temporal_group = denoise_group(
            &targets.denoise_params,
            &targets.traced,
            &targets.motion,
            &targets.accumulated_view,
        );
        let chain = [
            (&targets.accumulated_view, &targets.scratch[0]),
            (&targets.scratch[0], &targets.scratch[1]),
            (&targets.scratch[1], &targets.resolved),
        ];
        let atrous_groups: Vec<wgpu::BindGroup> = chain
            .iter()
            .zip(&targets.atrous_params)
            .map(|((input, output), params)| denoise_group(params, input, &targets.traced, output))
            .collect();
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee ray-traced reflections"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&self.trace);
            pass.set_bind_group(0, frame_group, &[]);
            pass.set_bind_group(1, scene_group, &[]);
            pass.set_bind_group(2, &trace_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        let targets = self.targets.as_ref().expect("checked above");
        let extent = wgpu::Extent3d {
            width: targets.width,
            height: targets.height,
            depth_or_array_layers: 1,
        };
        if !denoise {
            encoder.copy_texture_to_texture(
                targets.traced.texture().as_image_copy(),
                targets.resolved.texture().as_image_copy(),
                extent,
            );
            return;
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee reflection denoiser"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&self.temporal);
            pass.set_bind_group(0, &temporal_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
            pass.set_pipeline(&self.atrous);
            for group in &atrous_groups {
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(groups.0, groups.1, 1);
            }
        }
        // The temporal result, not the blurred one, is what next frame reprojects: feeding a
        // blur back into itself smears a reflection across the screen over a few seconds.
        encoder.copy_texture_to_texture(
            targets.accumulated.as_image_copy(),
            targets.history.as_image_copy(),
            extent,
        );
    }

    /// Call once the frame's commands are submitted: the history now holds something.
    pub fn set_history_valid(&mut self) {
        self.history_valid = self.targets.is_some();
    }
}
