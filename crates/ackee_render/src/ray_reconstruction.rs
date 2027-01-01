//! DLSS Ray Reconstruction in the renderer (Phase 22, milestone 22f): the guide buffers NVIDIA's
//! denoiser reads beside the frame, and the pass that finishes them.
//!
//! A frame draws with Ray Reconstruction when [`crate::AntiAliasing::Dlss`] draws with DLSS,
//! [`crate::PostSettings::ray_reconstruction`] is on, the device has
//! [`crate::RenderCaps::ray_reconstruction`] and the reflections are traced that frame. Such a
//! frame differs from a Super Resolution one in four places:
//!
//! 1. The reflections are traced one ray a pixel at the render size, whatever their resolution
//!    setting, and Phase 16's denoiser does not run: the raw rays are copied to the target the
//!    forward shader reads (frame binding 19), so it composites the noisy colour NVIDIA asks
//!    for. The forward shader's hand-made bilinear filter lands on one texel at 1:1, so it is
//!    a point sample of the pixel's own ray, and untraced texels still fall back to the probes
//!    and the sky.
//! 2. The pre-pass's vertex-path and meshlet draws (and the recovery pass for the meshlets the
//!    depth pyramid wrongly hid) use a permutation of their pipelines built with `RR_GUIDES`
//!    (`motion.wgsl`, `meshlet_motion.wgsl`), which writes three targets more: the diffuse
//!    albedo, the reflectance at normal incidence and the depth again. They draw in a render
//!    pass of their own before the rest of the pre-pass -- virtual geometry, terrain and
//!    foliage -- which keeps the four targets it always had, as does the hair's pre-pass.
//! 3. `ray_reconstruction.wgsl` turns those into the guides: the diffuse albedo where the depth
//!    still matches, and otherwise (virtual geometry, terrain, foliage, hair) a neutral surface
//!    -- the sky's grey diffuse albedo and a dielectric's reflectance -- or the sky's values;
//!    the specular albedo from `rr_specular_albedo`; the rays' hit distance; and the specular
//!    motion, which is the trace's own reflection motion (the target TAA reads, written by the
//!    trace whether or not the denoiser runs) where a ray was traced and the surface's motion
//!    where none was.
//!
//! The albedos are the material's as the pre-pass samples it: decals and the weather, which
//! the forward shader applies on top, are not in them, and a face is taken as a dielectric.
//! 4. The upscale pass calls [`ackee_upscale::dlss::DlssRayReconstruction::record`] with these
//!    guides, the pre-pass's octahedral normal and roughness, and the camera's matrices.
//!
//! Nothing here is made until a frame asks for it: the targets, this pass and the pre-pass
//! permutation are built on the first frame with Ray Reconstruction, and a frame without it
//! draws exactly as it did before they existed.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

/// The pre-pass's diffuse albedo and reflectance-at-normal-incidence targets.
const ALBEDO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The pre-pass's second copy of the depth, as the depth copy holds it on a device with float
/// render targets (the only kind that upscales).
const DRAWN_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The hit distance guide: `R32Float`, since `R16Float` is not a storage format WebGPU
/// guarantees. NGX takes either.
const HIT_DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The specular motion guide: `Rg32Float`, since `Rg16Float` is not a storage format WebGPU
/// guarantees either. NGX takes either for motion vectors.
const SPECULAR_MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

/// The three colour targets the pre-pass's `RR_GUIDES` permutation writes after its usual
/// four, in the order `motion.wgsl` writes them.
pub(crate) fn guide_targets() -> [Option<wgpu::ColorTargetState>; 3] {
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    [
        target(ALBEDO_FORMAT),
        target(ALBEDO_FORMAT),
        target(DRAWN_DEPTH_FORMAT),
    ]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GuideParams {
    inverse_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    size: [f32; 4],
}

/// What a frame's guides are finished with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GuideFrame {
    /// The camera's view-projection without the jitter.
    pub view_proj: Mat4,
    pub camera_position: Vec3,
    /// How far a reflection ray travels, in metres: a ray that went this far met nothing.
    pub ray_distance: f32,
}

struct Targets {
    width: u32,
    height: u32,
    drawn_diffuse: wgpu::TextureView,
    drawn_f0: wgpu::TextureView,
    drawn_depth: wgpu::TextureView,
    diffuse: wgpu::Texture,
    diffuse_view: wgpu::TextureView,
    specular: wgpu::Texture,
    specular_view: wgpu::TextureView,
    hit_distance: wgpu::Texture,
    hit_distance_view: wgpu::TextureView,
    specular_motion: wgpu::Texture,
    specular_motion_view: wgpu::TextureView,
}

/// The guides' pass and targets. See the module documentation.
pub(crate) struct RayReconstructionGuides {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    targets: Option<Targets>,
}

/// A frame's Ray Reconstruction guides read back to the CPU, at the render size
/// ([`crate::Renderer::read_ray_reconstruction_guides`]).
#[derive(Debug, Clone)]
pub struct RayReconstructionGuideImages {
    /// Linear diffuse albedo in rgb.
    pub diffuse_albedo: ackee_asset::ImageData,
    /// Linear view-dependent specular albedo in rgb.
    pub specular_albedo: ackee_asset::ImageData,
    /// The reflection ray's hit distance in metres a pixel, row by row;
    /// [`ackee_upscale::dlss::SKY_HIT_DISTANCE`] for the sky, a miss, or no ray.
    pub hit_distance: Vec<f32>,
    /// The motion of what each pixel's reflection shows, in NDC (current minus previous, the
    /// pre-pass's convention), row by row; zero for the sky.
    pub specular_motion: Vec<[f32; 2]>,
}

/// The textures [`ackee_upscale::dlss::RayReconstructionGuides`] is made from.
pub(crate) struct GuideTextures<'a> {
    pub diffuse_albedo: &'a wgpu::Texture,
    pub specular_albedo: &'a wgpu::Texture,
    pub hit_distance: &'a wgpu::Texture,
    pub specular_motion: &'a wgpu::Texture,
}

impl RayReconstructionGuides {
    /// Builds the pass from `ray_reconstruction.wgsl`, preprocessed for the tier.
    pub fn new(device: &wgpu::Device, source: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                // Everything is read texel by texel, and the depths are 32-bit floats.
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let storage = |binding, format| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ray reconstruction guides layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: compute,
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
                texture(4),
                texture(5),
                texture(6),
                storage(7, ALBEDO_FORMAT),
                storage(8, ALBEDO_FORMAT),
                storage(9, HIT_DISTANCE_FORMAT),
                texture(10),
                texture(11),
                storage(12, SPECULAR_MOTION_FORMAT),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee ray reconstruction guides"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee ray reconstruction guides"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee ray reconstruction guides"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_guides"),
            compilation_options: Default::default(),
            cache,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee ray reconstruction guide params"),
            size: size_of::<GuideParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            params,
            targets: None,
        }
    }

    /// Creates the render-size targets, unless they are that size already.
    pub fn ensure_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if self
            .targets
            .as_ref()
            .is_some_and(|t| (t.width, t.height) == (width, height))
        {
            return;
        }
        use wgpu::TextureUsages as U;
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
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
        let drawn = |label, format| {
            texture(label, format, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING)
                .create_view(&Default::default())
        };
        // Copied from only by `Renderer::read_ray_reconstruction_guides`, for tests and tools.
        let guide = |label, format| {
            texture(
                label,
                format,
                U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
            )
        };
        let diffuse = guide("ackee ray reconstruction diffuse albedo", ALBEDO_FORMAT);
        let specular = guide("ackee ray reconstruction specular albedo", ALBEDO_FORMAT);
        let hit_distance = guide("ackee ray reconstruction hit distance", HIT_DISTANCE_FORMAT);
        let specular_motion = guide(
            "ackee ray reconstruction specular motion",
            SPECULAR_MOTION_FORMAT,
        );
        self.targets = Some(Targets {
            width,
            height,
            drawn_diffuse: drawn("ackee pre-pass diffuse albedo", ALBEDO_FORMAT),
            drawn_f0: drawn("ackee pre-pass reflectance", ALBEDO_FORMAT),
            drawn_depth: drawn("ackee pre-pass guide depth", DRAWN_DEPTH_FORMAT),
            diffuse_view: diffuse.create_view(&Default::default()),
            diffuse,
            specular_view: specular.create_view(&Default::default()),
            specular,
            hit_distance_view: hit_distance.create_view(&Default::default()),
            hit_distance,
            specular_motion_view: specular_motion.create_view(&Default::default()),
            specular_motion,
        });
    }

    /// The three targets the pre-pass's guide draws write after its usual four, in order.
    pub fn drawn_views(&self) -> Option<[&wgpu::TextureView; 3]> {
        self.targets
            .as_ref()
            .map(|t| [&t.drawn_diffuse, &t.drawn_f0, &t.drawn_depth])
    }

    /// The finished guides, which the pass writes.
    pub fn guide_views(&self) -> Option<[&wgpu::TextureView; 3]> {
        self.targets
            .as_ref()
            .map(|t| [&t.diffuse_view, &t.specular_view, &t.hit_distance_view])
    }

    /// The finished specular motion guide, which the pass writes beside [`Self::guide_views`].
    pub fn specular_motion_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|t| &t.specular_motion_view)
    }

    /// The finished guides as textures, for NGX.
    pub fn textures(&self) -> Option<GuideTextures<'_>> {
        self.targets.as_ref().map(|t| GuideTextures {
            diffuse_albedo: &t.diffuse,
            specular_albedo: &t.specular,
            hit_distance: &t.hit_distance,
            specular_motion: &t.specular_motion,
        })
    }

    /// Reads the specular motion guide back, waiting for the GPU: for the tests and the tools,
    /// like [`crate::Renderer::read_ray_reconstruction_guides`], and never for a frame. Eight
    /// bytes a texel, which the renderer's RGBA8 readback does not copy.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_specular_motion(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Option<Vec<[f32; 2]>>, crate::RenderError> {
        let Some(targets) = self.targets.as_ref() else {
            return Ok(None);
        };
        let unpadded = targets.width * 8;
        let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee specular motion readback"),
            size: u64::from(padded * targets.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee specular motion readback"),
        });
        encoder.copy_texture_to_buffer(
            targets.specular_motion.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(targets.height),
                },
            },
            targets.specular_motion.size(),
        );
        queue.submit([encoder.finish()]);
        let ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = ready.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            done.store(result.is_ok(), std::sync::atomic::Ordering::Release);
        });
        // In slices with a deadline, as `read_texture` waits, rather than indefinitely.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !ready.load(std::sync::atomic::Ordering::Acquire) {
            if std::time::Instant::now() >= deadline {
                return Err(crate::RenderError::Readback(
                    "the specular motion guide did not come back within 20 s".into(),
                ));
            }
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_millis(100)),
            });
        }
        let motion = {
            let mapped = buffer
                .get_mapped_range(..)
                .map_err(|e| crate::RenderError::Readback(e.to_string()))?;
            mapped
                .chunks_exact(padded as usize)
                .flat_map(|row| {
                    bytemuck::cast_slice::<u8, f32>(&row[..unpadded as usize])
                        .as_chunks::<2>()
                        .0
                        .to_vec()
                })
                .collect()
        };
        buffer.unmap();
        Ok(Some(motion))
    }

    /// There is no blocking readback in a browser.
    #[cfg(target_arch = "wasm32")]
    pub fn read_specular_motion(
        &self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
    ) -> Result<Option<Vec<[f32; 2]>>, crate::RenderError> {
        Ok(None)
    }

    /// Writes this frame's parameters.
    pub fn prepare(&self, queue: &wgpu::Queue, frame: GuideFrame) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let params = GuideParams {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            camera: [
                frame.camera_position.x,
                frame.camera_position.y,
                frame.camera_position.z,
                frame.ray_distance.max(0.1),
            ],
            size: [targets.width as f32, targets.height as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
    }

    /// Finishes the guides from the pre-pass's depth copy, normals and motion, and the raw
    /// traced reflections and their motion (at the render size).
    #[allow(
        clippy::too_many_arguments,
        reason = "the pass reads the pre-pass's and the trace's targets"
    )]
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        traced: &wgpu::TextureView,
        reflection_motion: &wgpu::TextureView,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let views = [
            depth,
            normals,
            &targets.drawn_diffuse,
            &targets.drawn_f0,
            &targets.drawn_depth,
            traced,
            &targets.diffuse_view,
            &targets.specular_view,
            &targets.hit_distance_view,
            reflection_motion,
            velocity,
            &targets.specular_motion_view,
        ];
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: self.params.as_entire_binding(),
        }];
        entries.extend(
            views
                .iter()
                .zip(1u32..)
                .map(|(view, binding)| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                }),
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ray reconstruction guides"),
            layout: &self.layout,
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee ray reconstruction guides"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(targets.width.div_ceil(8), targets.height.div_ceil(8), 1);
    }
}

#[cfg(test)]
mod tests {
    /// The body of a WGSL function, whitespace folded, from its `fn` line to its closing brace.
    fn function(source: &str, name: &str) -> String {
        let start = source
            .find(&format!("fn {name}"))
            .unwrap_or_else(|| panic!("a function {name}"));
        let end = start + source[start..].find("\n}").expect("the function's end") + 2;
        source[start..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The renderer's copy of the specular albedo approximation is the Ray Reconstruction
    /// library's, token for token: a module of this crate cannot import across crates.
    #[test]
    fn the_specular_albedo_is_the_librarys() {
        let renderer = include_str!("shaders/common/rr_specular_albedo.wesl");
        assert_eq!(
            function(renderer, "rr_specular_albedo"),
            function(
                ackee_upscale::dlss::SPECULAR_ALBEDO_WGSL,
                "rr_specular_albedo"
            )
        );
    }

    /// The sky's values in the guide pass are the library's constants.
    #[test]
    fn the_sky_values_are_the_librarys() {
        let shader = include_str!("shaders/ray_reconstruction.wesl");
        let constant = |name: &str| -> String {
            let start = shader
                .find(&format!("const {name}"))
                .unwrap_or_else(|| panic!("a constant {name}"));
            let line = &shader[start..start + shader[start..].find(';').expect("its end")];
            line.split('=').nth(1).expect("a value").trim().to_owned()
        };
        assert_eq!(
            constant("SKY_HIT_DISTANCE").parse::<f32>().unwrap(),
            ackee_upscale::dlss::SKY_HIT_DISTANCE
        );
        let [r, g, b] = ackee_upscale::dlss::SKY_DIFFUSE_ALBEDO;
        assert!(r == g && g == b, "a grey the shader writes as one value");
        assert_eq!(
            constant("NEUTRAL_DIFFUSE_ALBEDO"),
            format!("vec3<f32>({r:?})")
        );
    }
}
