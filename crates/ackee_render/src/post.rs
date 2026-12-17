//! HDR scene target, bloom, the tonemapping composite and FXAA.

use crate::graph::BeginPass as _;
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
    /// A temporal upscaler in place of TAA: the scene is drawn at a fraction of the output
    /// ([`PostSettings::upscaler_quality`]) and reconstructed at the output's size from the
    /// jittered frame, its depth and its motion. The portable FSR, which every Full-tier GPU
    /// runs. The Downlevel tier has no temporal upscaler: it draws at the same fraction with TAA
    /// and takes the tonemapped frame to the output's size with FSR 1's EASU and RCAS.
    Fsr,
    /// NVIDIA DLSS where the GPU and the library are there, and FSR where they are not
    /// ([`crate::Renderer::upscaler_available`] says which). DLSS draws at the render size NGX
    /// recommends for the quality mode, and at [`crate::UpscalerQuality::Native`] is DLAA.
    Dlss,
}

impl AntiAliasing {
    /// Whether this is one of the temporal upscalers, which draw below the output's size and
    /// replace TAA's resolve with their own.
    pub fn upscales(self) -> bool {
        matches!(self, Self::Fsr | Self::Dlss)
    }
}

/// The sharpening an upscaler applies unless a scene or a player says otherwise: 0.8, the
/// default of AMD's FidelityFX FSR samples, on the 0 (none) to 1 (most) scale that FSR's
/// RCAS pass and [`ackee_upscale::UpscaleInputs::sharpness`] share.
pub const DEFAULT_SHARPNESS: f32 = 0.8;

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
    /// A multiplier, the camera's photographic settings, or metered from the frame.
    pub exposure: crate::exposure::Exposure,
    /// ACES filmic tonemapping; off clamps instead, keeping exact colors (2D games).
    pub tonemapping: bool,
    pub anti_aliasing: AntiAliasing,
    /// How far below the output an upscaler draws ([`AntiAliasing::Fsr`] and
    /// [`AntiAliasing::Dlss`]); choosing one sets the render scale. Ignored by the other
    /// modes.
    pub upscaler_quality: ackee_upscale::Quality,
    /// How much an upscaler sharpens what it reconstructs, 0 (none) to 1 (most). Ignored by
    /// the other modes.
    pub sharpness: f32,
    /// Whether [`AntiAliasing::Dlss`] denoises the ray-traced reflections with DLSS Ray
    /// Reconstruction where it can ([`crate::RenderCaps::ray_reconstruction`]): the tracer's
    /// raw rays go to NVIDIA's denoiser with the surface's albedos, normal and roughness, in
    /// place of the engine's own denoiser and Super Resolution. On by default; it changes
    /// nothing unless DLSS draws and reflections are traced.
    pub ray_reconstruction: bool,
    /// Off by default. GTAO at half resolution on the Full tier, a reduced SSAO on Downlevel.
    pub ambient_occlusion: Option<AmbientOcclusion>,
    /// Off by default, and ignored on the Downlevel tier.
    pub reflections: Option<Reflections>,
    /// The lens's depth of field, from the active camera's physical settings. Off by default,
    /// and only for a perspective camera -- a 2D scene has no focus plane.
    pub depth_of_field: Option<crate::camera_effects::DepthOfField>,
    /// Motion blur from the velocity buffer. Off by default.
    pub motion_blur: Option<crate::camera_effects::MotionBlur>,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            bloom_threshold: 1.0,
            bloom_intensity: 0.35,
            exposure: crate::exposure::Exposure::Manual(1.0),
            tonemapping: true,
            anti_aliasing: AntiAliasing::None,
            upscaler_quality: ackee_upscale::Quality::Quality,
            sharpness: DEFAULT_SHARPNESS,
            ray_reconstruction: true,
            ambient_occlusion: None,
            reflections: None,
            depth_of_field: None,
            motion_blur: None,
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
    /// 1 when the exposure comes from the metered 1 x 1 texture rather than `exposure`.
    metered: f32,
    /// 1 for the exposure debug view: stops away from the exposure, as a ramp.
    debug_exposure: f32,
    /// A thermal imager's picture ([`crate::ThermalView::params`]); zeros for none.
    thermal: [f32; 4],
    /// x: what its noise varies with.
    thermal_seed: [f32; 4],
}

/// What the post-processing is built from: the two shaders, the surface it writes and
/// whether the device has compute (which decides which metering path is built).
pub(crate) struct PostInputs<'a> {
    pub output_format: wgpu::TextureFormat,
    pub post: &'a str,
    pub exposure: &'a str,
    pub compute: bool,
    pub cache: Option<&'a wgpu::PipelineCache>,
}

struct Pass {
    target: usize,
    bind_group: wgpu::BindGroup,
    /// Kept alive alongside the bind group that references it.
    _params: wgpu::Buffer,
}

/// FSR 1 standing in for the composite's stretch: the composite tonemaps and grades into
/// `intermediate` at the render size, and EASU and RCAS take that to the output.
struct Spatial {
    /// Behind a lock because the frame graph holds the post-processing by shared reference, and
    /// recording writes FSR 1's constants; it is taken once a frame.
    fsr1: std::sync::Mutex<ackee_upscale::fsr1::Fsr1>,
    /// MetalFX, which takes FSR 1's place where a game asks for it and the device has it.
    metalfx: std::sync::Mutex<ackee_upscale::metalfx::MetalFx>,
    /// The composite's result at the render size, in the output's format: sRGB where the output
    /// is, so the composite's pipeline serves both and FSR 1 reads the bytes it would have
    /// written (see `ackee_upscale::fsr1` on sRGB sources).
    intermediate: wgpu::TextureView,
    /// The render size `intermediate` was made at.
    size: (u32, u32),
    output_size: [u32; 2],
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
    /// What the bloom, the metering and the composite read instead of `hdr_view` while an
    /// upscaler is on: its output, at the output's size, with the identifier it was given so
    /// the chain is only rebuilt when the texture is a new one. `None` reads the scene target.
    upscaled: Option<(u64, wgpu::TextureView)>,
    /// FSR 1 in place of the composite's stretch ([`PostProcess::set_spatial`]).
    spatial: Option<Spatial>,
    /// A debug view is showing: no bloom, exposure or tonemapping, so its colors are exact.
    pub(crate) debug: bool,
    /// The exposure debug view: the composite draws stops away from the exposure as a ramp.
    pub(crate) debug_exposure: bool,
    /// The thermal view: the composite makes an imager's picture of the signal it is given.
    pub(crate) thermal: Option<crate::ThermalView>,
    /// Metering, where the exposure is [`crate::exposure::Exposure::Auto`].
    pub(crate) exposure: crate::exposure::ExposureGpu,
    /// The composite's uniform as last written, so a frame can change the exposure in it
    /// without rebuilding anything. Behind a lock because the frame graph holds this by
    /// shared reference and the renderer must stay `Sync`; it is taken once a frame.
    composite_params: std::sync::Mutex<Params>,
    mips: Vec<wgpu::TextureView>,
    down_passes: Vec<Pass>,
    up_passes: Vec<Pass>,
    /// Scene bind group, bloom bind group, and the params buffer they use.
    composite_pass: (wgpu::BindGroup, wgpu::BindGroup, wgpu::Buffer),
    /// Tonemapping, grading and the film effects.
    pub(crate) grading: crate::grading::ColorGrading,
    /// The grade as the composite reads it, written whenever the grade changes.
    grading_buffer: wgpu::Buffer,
    /// The cooked lookup table, or the identity cube when the grade names none.
    lut_view: wgpu::TextureView,
    lut_sampler: wgpu::Sampler,
    /// Whether `lut_view` is a table worth sampling.
    has_lut: bool,
    /// Counts frames, so the grain moves and the dither does not stand still.
    frame: std::sync::atomic::AtomicU32,
    /// The size the passes were built for, so a new lookup table can rebuild them.
    width: u32,
    height: u32,
    /// What the surface takes: sRGB, or one of the two HDR encodings.
    pub(crate) display: crate::grading::DisplayOutput,
    /// How bright the display is, for the encodings written in real units.
    pub(crate) brightness: crate::grading::DisplayBrightness,
    pub(crate) settings: PostSettings,
}

impl PostProcess {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        inputs: PostInputs<'_>,
    ) -> Self {
        let PostInputs {
            output_format,
            post: shader_source,
            exposure: exposure_source,
            compute,
            cache,
        } = inputs;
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
            // The bloom the composite adds, the 1 x 1 texture the metering wrote, and the
            // grade: its uniform, its lookup cube and the sampler that reads the cube.
            entries: &[
                texture_entry(0),
                texture_entry(1),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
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
        let exposure = crate::exposure::ExposureGpu::new(device, exposure_source, compute, cache);
        let grading = crate::grading::ColorGrading::default();
        let grading_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee grading"),
            size: size_of::<crate::grading::GradingUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // The identity cube stands in where a scene names no table, so the bind group always
        // has one and the shader flag is the only thing that decides.
        let lut_view = upload_lut(device, queue, &ackee_asset::lut::Lut::identity());
        let lut_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee grading lut"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bloom_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&placeholder),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&exposure.result_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: grading_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&lut_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&lut_sampler),
                },
            ],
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
            upscaled: None,
            spatial: None,
            debug: false,
            debug_exposure: false,
            thermal: None,
            exposure,
            composite_params: std::sync::Mutex::new(Params::zeroed()),
            mips: Vec::new(),
            down_passes: Vec::new(),
            up_passes: Vec::new(),
            composite_pass: (dummy_group.clone(), dummy_group, dummy_buffer),
            grading,
            grading_buffer,
            lut_view,
            lut_sampler,
            has_lut: false,
            frame: std::sync::atomic::AtomicU32::new(0),
            width,
            height,
            // An offscreen target is always sRGB; a surface says otherwise by its format.
            display: crate::grading::DisplayOutput::for_format(output_format),
            brightness: Default::default(),
            settings: PostSettings::default(),
        };
        post.resize(device, width, height);
        post
    }

    pub(crate) fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        let hdr = create_texture(device, width, height, "ackee hdr scene");
        self.hdr_view = hdr.create_view(&Default::default());
        self.hdr_texture = Some(hdr);
        self.build_chain(device);
    }

    /// Reads an upscaler's output instead of the scene target, or the scene target again with
    /// `None`. `id` names the texture, so asking again for the one already read rebuilds
    /// nothing.
    ///
    /// The bloom chain is sized from what it reads, so an upscaled frame blooms at the output's
    /// size and the composite reads it one to one. Otherwise the composite stretches the scene
    /// to the output, or hands it to FSR 1 ([`PostProcess::set_spatial`]).
    /// What the chain reads: the upscaler's output where one runs, else the HDR scene.
    pub(crate) fn source_view(&self) -> &wgpu::TextureView {
        match &self.upscaled {
            Some((_, view)) => view,
            None => &self.hdr_view,
        }
    }

    /// The format the chain writes: the window's or the offscreen target's.
    pub(crate) fn output_format(&self) -> wgpu::TextureFormat {
        self.output_format
    }

    pub(crate) fn set_upscaled(
        &mut self,
        device: &wgpu::Device,
        upscaled: Option<(u64, &wgpu::TextureView)>,
    ) {
        let current = self.upscaled.as_ref().map(|(id, _)| *id);
        if current == upscaled.map(|(id, _)| id) {
            return;
        }
        self.upscaled = upscaled.map(|(id, view)| (id, view.clone()));
        self.build_chain(device);
    }

    /// Replaces the composite's linear stretch to the output with FSR 1, for an upscaling mode
    /// drawn without a temporal upscaler (the Downlevel tier), or goes back to the stretch with
    /// `None`. `output` is the output's size.
    ///
    /// The composite then tonemaps and grades into a texture at the render size, in the output's
    /// format, and [`ackee_upscale::fsr1::Fsr1`] takes it to the output with EASU and, at a
    /// sharpness above zero, RCAS -- the order the FSR 1 guide asks for, on perceptual colour.
    /// Everything before the composite (bloom and the metering included) is as it was. A
    /// display that takes linear scRGB hands FSR 1 linear values; every sRGB and PQ output is
    /// the encoded colour it is written for. Nothing is made or kept while it is off.
    pub(crate) fn set_spatial(&mut self, device: &wgpu::Device, output: Option<[u32; 2]>) {
        let Some(output_size) = output else {
            self.spatial = None;
            return;
        };
        let size = (self.width.max(1), self.height.max(1));
        if let Some(spatial) = self.spatial.as_mut().filter(|spatial| spatial.size == size) {
            spatial.output_size = output_size;
            return;
        }
        let intermediate = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee fsr1 source"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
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
        let (fsr1, metalfx) = match self.spatial.take() {
            Some(spatial) => (spatial.fsr1, spatial.metalfx),
            None => (
                std::sync::Mutex::new(ackee_upscale::fsr1::Fsr1::new(device, self.output_format)),
                Default::default(),
            ),
        };
        self.spatial = Some(Spatial {
            fsr1,
            metalfx,
            intermediate,
            size,
            output_size,
        });
    }

    /// The bloom mips, their passes, the composite's bind groups, the metering's source and
    /// the FXAA target, all built over what the chain reads.
    fn build_chain(&mut self, device: &wgpu::Device) {
        let (width, height) = (self.width, self.height);
        let source_view = match &self.upscaled {
            Some((_, view)) => view.clone(),
            None => self.hdr_view.clone(),
        };
        let source_size = source_view.texture().size();
        self.mips.clear();
        let (mut w, mut h) = (source_size.width, source_size.height);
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
                &source_view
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

        let params = self.composite_params(size_of_view(&source_view), None);
        *self.composite_params.lock().expect("not poisoned") = params;
        let buffer = uniform(device, params);
        let scene_group = self.source_group(device, &source_view, &buffer);
        let bloom_view = self.mips.first().unwrap_or(&source_view);
        let bloom_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee composite bloom"),
            layout: &self.bloom_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(bloom_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.exposure.result_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.grading_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.lut_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.lut_sampler),
                },
            ],
        });
        self.composite_pass = (scene_group, bloom_group, buffer);
        // Both metering paths read the HDR scene: the compute one counts every texel into a
        // histogram, the fragment one samples a grid of it.
        self.exposure.set_source(device, &source_view);
        self.exposure.reset();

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

    /// Sets the grade, uploading its lookup table if it has one.
    ///
    /// A grade that changes nothing leaves the table unbound, so the composite skips the
    /// lookup entirely and a frame that grades nothing keeps its exact colours.
    pub(crate) fn set_grading(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grading: crate::grading::ColorGrading,
    ) {
        if self.grading == grading {
            return;
        }
        let table = grading.lut.as_ref().filter(|lut| !lut.is_identity());
        let changed = table.is_some() != self.has_lut
            || table != self.grading.lut.as_ref().filter(|lut| !lut.is_identity());
        if changed {
            let lut = table
                .cloned()
                .unwrap_or_else(ackee_asset::lut::Lut::identity);
            self.lut_view = upload_lut(device, queue, &lut);
            self.has_lut = table.is_some();
        }
        self.grading = grading;
        if changed {
            // Only a new table needs the bind group again; every dial is in the uniform.
            self.resize(device, self.width, self.height);
        } else {
            self.write_grading(queue);
        }
    }

    /// Writes the grade into its uniform. Called whenever it changes, and once a frame so the
    /// grain and the dither move.
    pub(crate) fn write_grading(&self, queue: &wgpu::Queue) {
        let frame = self
            .frame
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // A seed the grain and dither vary with. It counts frames rather than reading a clock,
        // so a replay of the same frames gets the same grain.
        let seed = (frame % 4096) as f32 * 0.6180339;
        let uniform = crate::grading::GradingUniform::new(
            &self.grading,
            self.has_lut,
            seed,
            // A debug view wants its exact colours, whatever the grade asked for.
            self.grading.dither && !self.debug,
            self.display,
            self.brightness,
        );
        queue.write_buffer(&self.grading_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// The composite's uniform for the settings in force.
    fn composite_params(
        &self,
        texel_size: [f32; 2],
        physical: Option<&crate::exposure::PhysicalCamera>,
    ) -> Params {
        let metered = self.settings.exposure.is_metered() && !self.debug;
        Params {
            texel_size,
            intensity: if self.mips.is_empty() || self.debug {
                0.0
            } else {
                self.settings.bloom_intensity
            },
            // A debug view shows exact colours, so it is not exposed -- except the exposure
            // view, which is about the exposure and would show nothing without it.
            exposure: if self.debug && !self.debug_exposure {
                1.0
            } else {
                self.settings.exposure.multiplier(physical)
            },
            tonemap: f32::from(u8::from(
                self.settings.tonemapping && (!self.debug || self.debug_exposure),
            )),
            metered: f32::from(u8::from(metered || self.debug_exposure)),
            debug_exposure: f32::from(u8::from(self.debug_exposure)),
            thermal: self.thermal.map_or([0.0; 4], |view| view.params()),
            thermal_seed: match self.thermal {
                // Frames counted, as the grain counts them, so a replay gets the same noise.
                Some(_) => {
                    let frame = self.frame.load(std::sync::atomic::Ordering::Relaxed);
                    [(frame % 512) as f32, 0.0, 0.0, 0.0]
                }
                None => [0.0; 4],
            },
            ..Params::zeroed()
        }
    }

    /// Writes this frame's exposure into the composite's uniform. The camera can change every
    /// frame and the metered value changes on the GPU, so this is written per frame rather
    /// than only when the settings do.
    pub(crate) fn write_frame_params(
        &self,
        queue: &wgpu::Queue,
        physical: Option<&crate::exposure::PhysicalCamera>,
    ) {
        self.write_grading(queue);
        let mut current = self.composite_params.lock().expect("not poisoned");
        let params = self.composite_params(current.texel_size, physical);
        if params.exposure == current.exposure
            && params.metered == current.metered
            && params.debug_exposure == current.debug_exposure
            && params.tonemap == current.tonemap
            && params.intensity == current.intensity
            && params.thermal == current.thermal
            && params.thermal_seed == current.thermal_seed
        {
            return;
        }
        *current = params;
        queue.write_buffer(&self.composite_pass.2, 0, bytemuck::bytes_of(&params));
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

    /// Runs bloom, the metering and the tonemapped composite into `output`, through FSR 1 where
    /// it stands in for the stretch.
    ///
    /// `delta` is the frame's time step in seconds, which is what auto-exposure adapts by, so
    /// a replay stepped at a fixed rate settles on the same exposure every run.
    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn ackee_upscale::FrameCommands,
        output: &wgpu::TextureView,
        delta: f32,
    ) {
        let encoder = frame.encoder();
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
        // The metering, before the composite that reads it.
        if let crate::exposure::Exposure::Auto(auto) = self.settings.exposure
            && !self.debug
        {
            self.exposure.record(queue, encoder, &auto, delta);
        } else if self.debug_exposure {
            // The exposure view meters whatever the settings are, so the ramp has a middle.
            let auto = crate::exposure::AutoExposure::default();
            self.exposure.record(queue, encoder, &auto, delta);
        }
        // FXAA is at the render size, before a spatial upscaler, and is the stretch without one.
        let (composite_target, fxaa_target) = match (&self.spatial, &self.fxaa_pass) {
            (Some(spatial), Some((target, _))) => (target, &spatial.intermediate),
            (Some(spatial), None) => (&spatial.intermediate, output),
            (None, Some((target, _))) => (target, output),
            (None, None) => (output, output),
        };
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
                fxaa_target,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                &self.fxaa,
                &[&pass.bind_group],
            );
        }
        if let Some(spatial) = &self.spatial
            && !(ackee_upscale::metalfx::wanted()
                == ackee_upscale::metalfx::SpatialUpscaler::MetalFx
                && spatial
                    .metalfx
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .record(
                        device,
                        frame,
                        &ackee_upscale::metalfx::MetalFxFrame {
                            source: &spatial.intermediate,
                            output,
                            output_size: spatial.output_size,
                        },
                    ))
        {
            let encoder = frame.encoder();
            let size = [spatial.size.0, spatial.size.1];
            spatial
                .fsr1
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record(
                    device,
                    queue,
                    encoder,
                    &ackee_upscale::fsr1::Fsr1Frame {
                        source: &spatial.intermediate,
                        source_texture_size: size,
                        source_size: size,
                        source_srgb: self.output_format.is_srgb(),
                        output,
                        output_size: spatial.output_size,
                        sharpness: self.settings.sharpness.clamp(0.0, 1.0),
                    },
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
    let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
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
                | wgpu::TextureUsages::COPY_SRC
                // The deferred pipeline's lighting pass writes it from compute (ADR 0069),
                // where the device has storage textures at all (not WebGL2).
                | match device.limits().max_storage_textures_per_shader_stage > 0 {
                    true => wgpu::TextureUsages::STORAGE_BINDING,
                    false => wgpu::TextureUsages::empty(),
                },
        view_formats: &[],
    })
}

/// Uploads a lookup table as a `LUT_SIZE³` `Rgba16Float` 3D texture.
fn upload_lut(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: &ackee_asset::lut::Lut,
) -> wgpu::TextureView {
    let size = ackee_asset::lut::LUT_SIZE as u32;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee grading lut"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let texels: Vec<u16> = lut
        .entries
        .iter()
        .flat_map(|[r, g, b]| {
            [
                crate::environment::half(*r),
                crate::environment::half(*g),
                crate::environment::half(*b),
                crate::environment::half(1.0),
            ]
        })
        .collect();
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size * 8),
            rows_per_image: Some(size),
        },
        texture.size(),
    );
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    })
}

fn uniform(device: &wgpu::Device, params: Params) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ackee post params"),
        contents: bytemuck::bytes_of(&params),
        // The composite's copy is written again each frame: the exposure follows the camera
        // and the meter, neither of which is known when the passes are built.
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}
