//! HDR scene target, bloom, the tonemapping composite and FXAA.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

pub(crate) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MAX_BLOOM_MIPS: usize = 6;

/// How edges are smoothed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AntiAliasing {
    #[default]
    None,
    /// Fast approximate anti-aliasing on the final image: cheap, slightly soft.
    Fxaa,
    /// Temporal anti-aliasing: a jittered camera blended over frames with motion vectors.
    /// Smooths edges and shimmering best; fast motion can soften for a few frames.
    Taa,
}

/// Screen-space ambient occlusion: darkens ambient light in creases and where objects meet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientOcclusion {
    /// How far occluders reach, in meters.
    pub radius: f32,
    /// Exponent on the visibility: above 1 darkens.
    pub intensity: f32,
}

/// How reflections are traced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ReflectionMode {
    /// Ray traced where the GPU has ray queries ([`crate::RenderCaps::ray_query`]), and
    /// screen space everywhere else. What a scene asks for unless it says otherwise.
    #[default]
    Auto,
    /// Always the screen-space trace, even on a GPU that could trace the scene.
    ScreenSpace,
    /// Ray traced. On a GPU without ray queries this is the screen-space trace with a warning,
    /// since a scene must still render.
    RayTraced,
}

/// How much of the screen the ray-traced reflections are traced at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ReflectionResolution {
    /// A ray per 2×2 pixels, denoised back up. The default: the cost is a quarter and the
    /// denoiser is what decides the quality either way.
    #[default]
    Half,
    /// A ray per pixel.
    Full,
}

impl ReflectionResolution {
    /// Pixels per traced ray across and down.
    pub fn scale(self) -> u32 {
        match self {
            Self::Half => 2,
            Self::Full => 1,
        }
    }
}

/// Reflections on smooth surfaces, over the reflection probes and the sky. The Full tier only.
///
/// Screen space (Phase 13) marches the depth buffer and reads the previous frame's colour,
/// which can only show what is already on screen. Ray traced (Phase 16) traces the scene's
/// acceleration structures, which shows what isn't — behind the camera, off the edge of the
/// frame, behind the surface — at the cost of building those structures. Where both are on,
/// the traced result comes first and the screen-space one fills the pixels it skipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reflections {
    /// Screen space or ray traced.
    pub mode: ReflectionMode,
    /// Ray traced: rays per pixel.
    pub resolution: ReflectionResolution,
    /// Ray traced: how far a ray travels, and how far from the camera a mesh joins the ray
    /// scene, in meters.
    pub distance: f32,
    /// Screen space: how far a reflected ray may travel, in meters.
    pub reach: f32,
    /// Screen space: how thick a surface is taken to be when a ray passes behind it, in
    /// meters. Too little and rays slip behind things; too much and they stop at the first
    /// thing near them.
    pub thickness: f32,
    /// Screen space: steps along a ray. More is further and finer, and costs proportionally.
    pub steps: u32,
    /// Roughness at which a surface stops taking the traced reflection and keeps only the
    /// environment's. The screen-space trace is a mirror ray with nothing to blur it, so it
    /// stops early; the ray-traced one samples the GGX lobe and its denoiser widens with
    /// roughness, so it carries further. [`Reflections::cut`] picks the one in force.
    pub max_roughness: f32,
}

impl Default for Reflections {
    fn default() -> Self {
        Self {
            mode: ReflectionMode::Auto,
            resolution: ReflectionResolution::Half,
            distance: 250.0,
            reach: 25.0,
            thickness: 0.35,
            steps: 96,
            max_roughness: 0.4,
        }
    }
}

impl Reflections {
    /// The roughness a surface stops taking the trace at, which is further out when the scene
    /// itself is traced.
    pub fn cut(&self, ray_traced: bool) -> f32 {
        if ray_traced {
            self.max_roughness.max(RAY_TRACED_MAX_ROUGHNESS)
        } else {
            self.max_roughness
        }
    }
}

/// The roughness ray-traced reflections reach to at least. Past it a GGX lobe is wide enough
/// that the probes and the prefiltered sky say the same thing for a fraction of the cost.
pub const RAY_TRACED_MAX_ROUGHNESS: f32 = 0.8;

impl Default for AmbientOcclusion {
    fn default() -> Self {
        Self {
            radius: 0.5,
            intensity: 1.0,
        }
    }
}

/// Post-processing settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostSettings {
    /// HDR luminance above which pixels contribute to bloom.
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    pub exposure: f32,
    /// ACES filmic tonemapping; off clamps instead, keeping exact colors (2D games).
    pub tonemapping: bool,
    pub anti_aliasing: AntiAliasing,
    /// Off by default. GTAO at half resolution on the Full tier, a reduced SSAO on Downlevel.
    pub ambient_occlusion: Option<AmbientOcclusion>,
    /// Off by default, and ignored on the Downlevel tier.
    pub reflections: Option<Reflections>,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            bloom_threshold: 1.0,
            bloom_intensity: 0.35,
            exposure: 1.0,
            tonemapping: true,
            anti_aliasing: AntiAliasing::None,
            ambient_occlusion: None,
            reflections: None,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    texel_size: [f32; 2],
    value: f32,
    intensity: f32,
    exposure: f32,
    tonemap: f32,
    _pad: [f32; 2],
}

struct Pass {
    target: usize,
    bind_group: wgpu::BindGroup,
    /// Kept alive alongside the bind group that references it.
    _params: wgpu::Buffer,
}

pub(crate) struct PostProcess {
    sampler: wgpu::Sampler,
    source_layout: wgpu::BindGroupLayout,
    bloom_layout: wgpu::BindGroupLayout,
    bright: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    fxaa: wgpu::RenderPipeline,
    output_format: wgpu::TextureFormat,
    /// FXAA: the composite goes here, then FXAA writes the output.
    fxaa_pass: Option<(wgpu::TextureView, Pass)>,
    pub(crate) hdr_view: wgpu::TextureView,
    /// The same texture, for the copy the reflections read next frame.
    pub(crate) hdr_texture: Option<wgpu::Texture>,
    /// A debug view is showing: no bloom, exposure or tonemapping, so its colors are exact.
    pub(crate) debug: bool,
    mips: Vec<wgpu::TextureView>,
    down_passes: Vec<Pass>,
    up_passes: Vec<Pass>,
    /// Scene bind group, bloom bind group, and the params buffer they use.
    composite_pass: (wgpu::BindGroup, wgpu::BindGroup, wgpu::Buffer),
    pub(crate) settings: PostSettings,
}

impl PostProcess {
    pub(crate) fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        shader_source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee post shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader_source)),
        });
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee post source layout"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let bloom_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee post bloom layout"),
            entries: &[texture_entry(0)],
        });
        let single = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee post layout"),
            bind_group_layouts: &[Some(&source_layout)],
            immediate_size: 0,
        });
        let double = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee composite layout"),
            bind_group_layouts: &[Some(&source_layout), Some(&bloom_layout)],
            immediate_size: 0,
        });
        let pipeline = |label, layout: &wgpu::PipelineLayout, entry, format, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let bright = pipeline("ackee bloom bright", &single, "fs_bright", HDR_FORMAT, None);
        let downsample = pipeline(
            "ackee bloom downsample",
            &single,
            "fs_downsample",
            HDR_FORMAT,
            None,
        );
        let upsample = pipeline(
            "ackee bloom upsample",
            &single,
            "fs_upsample",
            HDR_FORMAT,
            Some(additive),
        );
        let composite = pipeline(
            "ackee composite",
            &double,
            "fs_composite",
            output_format,
            None,
        );
        let fxaa = pipeline("ackee fxaa", &single, "fs_fxaa", output_format, None);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee post sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let placeholder = create_target(device, 1, 1, "placeholder");
        let dummy_buffer = uniform(device, Params::zeroed());
        let dummy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bloom_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&placeholder),
            }],
        });
        let mut post = Self {
            sampler,
            source_layout,
            bloom_layout,
            bright,
            downsample,
            upsample,
            composite,
            fxaa,
            output_format,
            fxaa_pass: None,
            hdr_view: placeholder,
            hdr_texture: None,
            debug: false,
            mips: Vec::new(),
            down_passes: Vec::new(),
            up_passes: Vec::new(),
            composite_pass: (dummy_group.clone(), dummy_group, dummy_buffer),
            settings: PostSettings::default(),
        };
        post.resize(device, width, height);
        post
    }

    pub(crate) fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let hdr = create_texture(device, width, height, "ackee hdr scene");
        self.hdr_view = hdr.create_view(&Default::default());
        self.hdr_texture = Some(hdr);
        self.mips.clear();
        let (mut w, mut h) = (width, height);
        while self.mips.len() < MAX_BLOOM_MIPS && w > 8 && h > 8 {
            w = (w / 2).max(1);
            h = (h / 2).max(1);
            self.mips
                .push(create_target(device, w, h, "ackee bloom mip"));
        }
        let size_of_view = |view: &wgpu::TextureView| {
            let size = view.texture().size();
            [1.0 / size.width as f32, 1.0 / size.height as f32]
        };

        // Downsample passes: hdr -> mip0 (bright pass), mip i -> mip i+1.
        self.down_passes.clear();
        for target in 0..self.mips.len() {
            let source = if target == 0 {
                &self.hdr_view
            } else {
                &self.mips[target - 1]
            };
            let params = Params {
                texel_size: size_of_view(source),
                value: self.settings.bloom_threshold,
                ..Params::zeroed()
            };
            self.down_passes
                .push(self.pass(device, source, target, params));
        }
        // Upsample passes: mip i+1 -> mip i (additive), from smallest to largest.
        self.up_passes.clear();
        for target in (0..self.mips.len().saturating_sub(1)).rev() {
            let source = &self.mips[target + 1];
            let params = Params {
                texel_size: size_of_view(source),
                value: 1.0,
                ..Params::zeroed()
            };
            self.up_passes
                .push(self.pass(device, source, target, params));
        }

        let params = Params {
            texel_size: size_of_view(&self.hdr_view),
            intensity: if self.mips.is_empty() || self.debug {
                0.0
            } else {
                self.settings.bloom_intensity
            },
            exposure: if self.debug {
                1.0
            } else {
                self.settings.exposure
            },
            tonemap: f32::from(u8::from(self.settings.tonemapping && !self.debug)),
            ..Params::zeroed()
        };
        let buffer = uniform(device, params);
        let scene_group = self.source_group(device, &self.hdr_view, &buffer);
        let bloom_view = self.mips.first().unwrap_or(&self.hdr_view);
        let bloom_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee composite bloom"),
            layout: &self.bloom_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(bloom_view),
            }],
        });
        self.composite_pass = (scene_group, bloom_group, buffer);

        self.fxaa_pass = (self.settings.anti_aliasing == AntiAliasing::Fxaa).then(|| {
            let target = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee fxaa source"),
                    size: wgpu::Extent3d {
                        width: width.max(1),
                        height: height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.output_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            let params = Params {
                texel_size: size_of_view(&target),
                ..Params::zeroed()
            };
            let pass = self.pass(device, &target, 0, params);
            (target, pass)
        });
    }

    fn pass(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        target: usize,
        params: Params,
    ) -> Pass {
        let params = uniform(device, params);
        Pass {
            target,
            bind_group: self.source_group(device, source, &params),
            _params: params,
        }
    }

    fn source_group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee post source"),
            layout: &self.source_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        })
    }

    /// Runs bloom and writes the tonemapped image into `output`.
    pub(crate) fn run(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        for pass in &self.down_passes {
            let pipeline = if pass.target == 0 {
                &self.bright
            } else {
                &self.downsample
            };
            fullscreen(
                encoder,
                &self.mips[pass.target],
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                pipeline,
                &[&pass.bind_group],
            );
        }
        for pass in &self.up_passes {
            fullscreen(
                encoder,
                &self.mips[pass.target],
                wgpu::LoadOp::Load,
                &self.upsample,
                &[&pass.bind_group],
            );
        }
        let composite_target = self.fxaa_pass.as_ref().map_or(output, |(target, _)| target);
        fullscreen(
            encoder,
            composite_target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &self.composite,
            &[&self.composite_pass.0, &self.composite_pass.1],
        );
        if let Some((_, pass)) = &self.fxaa_pass {
            fullscreen(
                encoder,
                output,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &self.fxaa,
                &[&pass.bind_group],
            );
        }
    }
}

fn fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    pipeline: &wgpu::RenderPipeline,
    groups: &[&wgpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ackee post pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    for (i, group) in groups.iter().enumerate() {
        pass.set_bind_group(i as u32, *group, &[]);
    }
    pass.draw(0..3, 0..1);
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn create_target(device: &wgpu::Device, width: u32, height: u32, label: &str) -> wgpu::TextureView {
    create_texture(device, width, height, label).create_view(&Default::default())
}

fn create_texture(device: &wgpu::Device, width: u32, height: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                // The reflections keep a copy of the lit frame to march next frame.
                | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn uniform(device: &wgpu::Device, params: Params) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ackee post params"),
        contents: bytemuck::bytes_of(&params),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}
