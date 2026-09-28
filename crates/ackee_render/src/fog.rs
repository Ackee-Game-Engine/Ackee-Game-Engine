//! Volumetric fog: the froxel volume, who fills it and what reads it.
//!
//! The model is Wronski's (*Volumetric Fog: Unified Compute Shader Based Solution to Atmospheric
//! Scattering*, 2014) as everyone has since built it: cut the frustum into froxels, work out
//! what scatters in each one, then integrate along the view. The shader is `fog.wgsl` and the
//! comment at its head says how; this owns the textures, the pipelines and the order.
//!
//! The Full tier only. The volume is written by compute shaders into storage textures, which
//! is exactly what the Downlevel tier does not have; there the shading falls back to analytic
//! exponential height fog with a single scattering term for the sun, which is the same fog
//! without the shadows in it -- no god rays, and a lamp lights no cone.
//!
//! Fog volumes are binned into the cluster grid the way point lights are
//! ([`crate::clustered`]): a froxel adds up only the volumes its cluster lists, in the order
//! they came in, which is the same air, byte for byte, as adding up every one of them. A froxel
//! the grid does not cover -- past the camera's far plane, where the fog still reaches -- and
//! every froxel under an orthographic camera add up every volume, as they always did.
//!
//! Three compute passes fill the volume: this frame's scattering, then the resolve that blends
//! it with last frame's -- the history clamped to this frame's neighbourhood, so a light that
//! moves or goes out takes its glow with it instead of leaving a trail -- then the integration
//! along the view. A fourth pass, after the surfaces, draws the shafts of the spot lights the
//! frame hands it ([`FogBeam`]) per pixel instead of through the froxels, which are ten pixels
//! across and draw a narrow cone's edge as a staircase. `fog.wgsl`'s head says why each is
//! there, and ADR 0054 why the spot lights went that way.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::clustered::{CullLight, CullMargin};

/// The froxel grid. A hundred and sixty by ninety is a quarter of a 640 x 360 image, which is
/// as fine as fog needs to be, and sixty-four slices is one every few metres over its reach.
pub const FROXELS: (u32, u32, u32) = (160, 90, 64);
/// How far the froxels reach, in world units. Past this a surface takes the last slice, which
/// is fully fogged -- and anything that far off should be.
pub const FOG_DISTANCE: f32 = 200.0;
/// How much of last frame's fog is kept. High, because the jitter that hides the froxel grid
/// is what the history is smoothing away.
const HISTORY_BLEND: f32 = 0.9;
/// Fog volumes a frame can hold.
///
/// Sixteen until Phase 25, when every froxel walked every volume. Now a froxel walks its
/// cluster's list and a volume costs a sphere test per cluster in the culling pass, so the cap
/// is what a large level asks for: the mist in each hollow, the smoke in each room, the steam
/// off each vent, which is tens in a level and a few hundred in an open world, where Unity's
/// HDRP allows up to two hundred and fifty-six local fog volumes on screen. A froxel still adds
/// up at most [`crate::clustered::FULL_FOG_VOLUMES_PER_CLUSTER`] of them, the first in the
/// frame's order. Past this the ones nearest the camera are kept, in the frame's order, and
/// the renderer says so once.
pub const MAX_FOG_VOLUMES: usize = 256;

/// Spot lights whose shafts a frame draws per pixel ([`FogBeam`]); past this the rest go
/// through the froxels as they always did. The nearest to the camera are the ones kept. Eight
/// is a scene with every lamp in a street pointed down into the mist, and a pixel pays for one
/// only where its view ray passes through the cone.
pub const MAX_FOG_BEAMS: usize = 8;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The fog a scene is under, everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogSettings {
    /// How much of it there is, per world unit, at `height`. Zero is no fog, which is the
    /// default and renders exactly the frame a scene without fog always did.
    pub density: f32,
    /// The height the density is quoted at. Below it the fog does not thicken further.
    pub height: f32,
    /// How fast it thins going up, per world unit. A tenth puts the top of the mist about
    /// twenty metres up.
    pub falloff: f32,
    /// What colour it scatters: white for water vapour, brown for dust, and anything for smoke.
    pub albedo: [f32; 3],
    /// How forward it scatters, from 0 (evenly) to just under 1 (a halo round every light).
    /// Real fog is mildly forward-scattering, which is why headlights glare.
    pub anisotropy: f32,
}

impl Default for FogSettings {
    fn default() -> Self {
        Self {
            density: 0.0,
            height: 0.0,
            falloff: 0.1,
            albedo: [1.0; 3],
            anisotropy: 0.3,
        }
    }
}

impl FogSettings {
    /// Whether there is any fog to draw.
    pub fn any(&self) -> bool {
        self.density > 0.0
    }
}

/// A box or a sphere of thicker air, placed in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedFogVolume {
    /// Where it is and how it is turned.
    pub transform: Mat4,
    /// Half extents for a box; the radius is the first component for a sphere.
    pub half_extents: Vec3,
    pub sphere: bool,
    /// How far in from its edge the fog fades up to full, in world units.
    pub blend: f32,
    pub fog: FogSettings,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    inverse_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    fog: [f32; 4],
    albedo: [f32; 4],
    jitter: [f32; 4],
    counts: [u32; 4],
    /// Per beam: x the light's index, y the cosine of its outer half-angle as bits.
    beams: [[u32; 4]; MAX_FOG_BEAMS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct VolumeUniform {
    world_to_local: [[f32; 4]; 4],
    shape: [f32; 4],
    fog: [f32; 4],
    albedo: [f32; 4],
}

impl PlacedFogVolume {
    /// The sphere around the air it thickens: its centre, and how far the farthest of it is.
    pub(crate) fn bounds(&self) -> (Vec3, f32) {
        let centre = self.transform.transform_point3(Vec3::ZERO);
        // What `fog.wgsl` tests against, in the volume's own space: a sphere of the first
        // half extent, or a box of all three, never thinner than a millimetre.
        let radius = if self.sphere {
            // A sphere turned by the transform is an ellipsoid whose longest axis is the
            // longest column -- as long as the columns are square to each other. A sheared
            // one (a non-uniform scale under a turned parent) can reach further, and takes the
            // bound that holds for any matrix instead.
            let axes = [
                self.transform.x_axis.truncate(),
                self.transform.y_axis.truncate(),
                self.transform.z_axis.truncate(),
            ];
            let square = |a: Vec3, b: Vec3| a.dot(b).abs() <= 1e-4 * a.length() * b.length();
            let reach =
                if square(axes[0], axes[1]) && square(axes[1], axes[2]) && square(axes[0], axes[2])
                {
                    axes.iter().map(|axis| axis.length()).fold(0.0, f32::max)
                } else {
                    axes.iter()
                        .map(|axis| axis.length_squared())
                        .sum::<f32>()
                        .sqrt()
                };
            self.half_extents.x.max(1e-3) * reach
        } else {
            let half = self.half_extents.max(Vec3::splat(1e-3));
            (0..8u32)
                .map(|corner| {
                    let sign = |bit: u32| if corner & bit == 0 { -1.0 } else { 1.0 };
                    self.transform
                        .transform_vector3(half * Vec3::new(sign(1), sign(2), sign(4)))
                        .length()
                })
                .fold(0.0, f32::max)
        };
        (centre, radius)
    }
}

/// The spheres the culling pass bins `volumes` by, grown by `margin`, in their order.
pub(crate) fn volume_spheres(
    volumes: &[PlacedFogVolume],
    view: &Mat4,
    camera: Vec3,
    margin: &CullMargin,
) -> Vec<CullLight> {
    volumes
        .iter()
        .take(MAX_FOG_VOLUMES)
        .map(|volume| {
            let (centre, radius) = volume.bounds();
            margin.sphere(view, camera, centre, radius)
        })
        .collect()
}

/// What a frame tells the fog.
pub(crate) struct FogFrame<'a> {
    pub settings: FogSettings,
    pub volumes: &'a [PlacedFogVolume],
    /// The view-projection the frame is drawn with, the temporal filter's jitter and all.
    pub view_proj: Mat4,
    /// The same without the jitter, which is what [`FogFrame::previous_view_proj`] is.
    pub camera_view_proj: Mat4,
    /// Last frame's unjittered view-projection, where there was a last frame.
    pub previous_view_proj: Option<Mat4>,
    pub camera: Vec3,
    /// The frame counter, which the jitter is a function of: a replay of the same frames gives
    /// the same fog.
    pub frame: u32,
    /// The spot lights whose shafts are drawn per pixel, at most [`MAX_FOG_BEAMS`].
    pub beams: &'a [FogBeam],
}

/// A spot light whose shaft through the fog is worked out per pixel rather than read from the
/// froxels (`fs_beams` in `fog.wgsl`). The froxels skip it: the renderer flags it in the light's
/// own uniform, so a shaft is never counted twice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FogBeam {
    /// Its index in the frame's local lights.
    pub light: u32,
    /// The cosine of its cone's outer half-angle, which is where the shaft ends sideways.
    pub cos_outer: f32,
}

/// The froxel volumes, the three compute passes that fill them, and the pass that draws the
/// beams.
pub(crate) struct FogGpu {
    params: wgpu::Buffer,
    volumes: wgpu::Buffer,
    integrated: wgpu::TextureView,
    scatter_group: wgpu::BindGroup,
    resolve_groups: [wgpu::BindGroup; 2],
    integrate_groups: [wgpu::BindGroup; 2],
    pipelines: FogPipelines,
    /// Bound as group 0 while the integration runs. The frame group holds the integrated
    /// volume as a texture to read, and a dispatch may not both read a texture and write it;
    /// the integration does not need the frame group anyway, so it is given nothing.
    empty_group: wgpu::BindGroup,
    /// The layouts the pipelines were built against, kept so they can be rebuilt when the tier
    /// or the shader changes without touching the volumes. Rebuilding those would leave every
    /// bind group that holds them -- the frame's, the sky's -- pointing at a texture nothing
    /// writes any more.
    layouts: FogLayouts,
    /// Which of the two the last frame wrote.
    parity: usize,
    /// Whether a history worth reading exists.
    history: bool,
    /// How many beams this frame draws.
    beams: u32,
    /// Whether the scene has any fog at all.
    pub enabled: bool,
    /// Whether a frame has had more than [`MAX_FOG_VOLUMES`], which is said once.
    warned: bool,
}

struct FogLayouts {
    scatter: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    integrate: wgpu::BindGroupLayout,
    beams: wgpu::BindGroupLayout,
    empty: wgpu::BindGroupLayout,
}

struct FogPipelines {
    scatter: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    integrate: wgpu::ComputePipeline,
    beams: wgpu::RenderPipeline,
}

impl FogPipelines {
    fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        layouts: &FogLayouts,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee fog shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
        });
        let layout =
            |label: &str, first: &wgpu::BindGroupLayout, second: &wgpu::BindGroupLayout| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(first), Some(second)],
                    immediate_size: 0,
                })
            };
        let compute = |label: &str,
                       first: &wgpu::BindGroupLayout,
                       second: &wgpu::BindGroupLayout,
                       entry_point: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout(label, first, second)),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache,
            })
        };
        let beams = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee fog beams"),
            layout: Some(&layout("ackee fog beams", frame_layout, &layouts.beams)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_beams"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_beams"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Added to what the surfaces left: the shaft is light the air sends the
                    // camera on top of whatever is behind it, already dimmed by the air in
                    // front of it.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });
        Self {
            scatter: compute(
                "ackee fog scattering",
                frame_layout,
                &layouts.scatter,
                "cs_scatter",
            ),
            resolve: compute(
                "ackee fog resolve",
                frame_layout,
                &layouts.resolve,
                "cs_resolve",
            ),
            integrate: compute(
                "ackee fog integration",
                &layouts.empty,
                &layouts.integrate,
                "cs_integrate",
            ),
            beams,
        }
    }
}

impl FogGpu {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let volume = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: FROXELS.0,
                    height: FROXELS.1,
                    depth_or_array_layers: FROXELS.2,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            })
        };
        let scatter_textures = [
            volume("ackee fog scattering a"),
            volume("ackee fog scattering b"),
        ];
        let current_texture = volume("ackee fog scattering this frame");
        let integrated_texture = volume("ackee fog integrated");
        let scatter = [view(&scatter_textures[0]), view(&scatter_textures[1])];
        let current = view(&current_texture);
        let integrated = view(&integrated_texture);

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee fog params"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let volumes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee fog volumes"),
            size: (size_of::<VolumeUniform>() * MAX_FOG_VOLUMES) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee fog sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let compute = wgpu::ShaderStages::COMPUTE;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let storage_texture = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FORMAT,
            view_dimension: wgpu::TextureViewDimension::D3,
        };
        let sampled_3d = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let storage_buffer = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        // A layout per pass, because a pass may not read the volume it is writing: the first
        // writes this frame's scattering, the second reads it and last frame's and writes the
        // blend, the third reads that and writes the integrated volume. The beams read the
        // integrated volume through the frame group, and the scene's depth through their own.
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let layouts = FogLayouts {
            scatter: layout(
                "ackee fog scattering",
                &[
                    entry(0, compute, uniform),
                    entry(1, compute, storage_buffer),
                    entry(7, compute, storage_texture),
                ],
            ),
            resolve: layout(
                "ackee fog resolve",
                &[
                    entry(0, compute, uniform),
                    entry(8, compute, sampled_3d),
                    entry(2, compute, storage_texture),
                    entry(3, compute, sampled_3d),
                    entry(
                        4,
                        compute,
                        wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    ),
                ],
            ),
            integrate: layout(
                "ackee fog integration",
                &[
                    entry(0, compute, uniform),
                    entry(5, compute, storage_texture),
                    entry(6, compute, sampled_3d),
                ],
            ),
            beams: layout(
                "ackee fog beams",
                &[
                    entry(0, fragment, uniform),
                    entry(1, fragment, storage_buffer),
                    entry(
                        9,
                        fragment,
                        wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                    ),
                ],
            ),
            empty: layout("ackee fog (nothing)", &[]),
        };

        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let scatter_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog scattering"),
            layout: &layouts.scatter,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: volumes.as_entire_binding(),
                },
                texture(7, &current),
            ],
        });
        let resolve_groups = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee fog resolve"),
                layout: &layouts.resolve,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    texture(8, &current),
                    texture(2, &scatter[i]),
                    texture(3, &scatter[1 - i]),
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        });
        let integrate_groups = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee fog integration"),
                layout: &layouts.integrate,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    texture(5, &integrated),
                    texture(6, &scatter[i]),
                ],
            })
        });
        let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog (nothing)"),
            layout: &layouts.empty,
            entries: &[],
        });
        Self {
            pipelines: FogPipelines::new(device, frame_layout, &layouts, shader, cache),
            empty_group,
            layouts,
            params,
            volumes,
            integrated,
            scatter_group,
            resolve_groups,
            integrate_groups,
            parity: 0,
            history: false,
            beams: 0,
            enabled: false,
            warned: false,
        }
    }

    /// The volumes a frame keeps: all of them up to [`MAX_FOG_VOLUMES`], and past it the ones
    /// nearest the camera, in the frame's order. Says so the first time it happens.
    pub fn select<'a>(
        &mut self,
        volumes: &'a [PlacedFogVolume],
        camera: Vec3,
    ) -> Cow<'a, [PlacedFogVolume]> {
        if volumes.len() > MAX_FOG_VOLUMES && !self.warned {
            self.warned = true;
            ackee_core::log::warn!(
                volumes = volumes.len(),
                limit = MAX_FOG_VOLUMES,
                "more fog volumes than a frame holds; the ones nearest the camera are kept"
            );
        }
        crate::clustered::nearest_kept(volumes, MAX_FOG_VOLUMES, |volume| {
            let (centre, radius) = volume.bounds();
            (centre.distance(camera) - radius).max(0.0)
        })
    }

    /// Rebuilds the pipelines, for a shader reload or a change of tier. The volumes and every
    /// group that holds them are left alone.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = FogPipelines::new(device, frame_layout, &self.layouts, shader, cache);
        // A change of tier changes what the frame group means, and a history from the other
        // tier is not this one's.
        self.history = false;
    }

    /// The integrated volume the shading reads.
    ///
    /// Always the real one, even with no fog in the scene: whether there is any is a number in
    /// the frame uniform, and a texture that never changes is one fewer reason to rebuild
    /// every bind group that holds it. An unfilled volume is never read, because the number
    /// says not to.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.integrated
    }

    /// Writes this frame's parameters and its volumes, and picks which volume to write into.
    pub fn prepare(&mut self, queue: &wgpu::Queue, frame: &FogFrame<'_>) {
        self.parity = 1 - self.parity;
        let settings = frame.settings;
        // A Halton pair inside the froxel, so successive frames sample different parts of it
        // and the history blend adds them up. It is a function of the frame counter and
        // nothing else, so a replay repeats.
        let jitter = [
            halton(frame.frame + 1, 2) - 0.5,
            halton(frame.frame + 1, 3) - 0.5,
            halton(frame.frame + 1, 5) - 0.5,
        ];
        let params = Params {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            previous_view_proj: frame
                .previous_view_proj
                .unwrap_or(frame.view_proj)
                .to_cols_array_2d(),
            camera: frame.camera.extend(FOG_DISTANCE).to_array(),
            fog: [
                settings.density.max(0.0),
                settings.height,
                settings.falloff.max(0.0),
                settings.anisotropy.clamp(-0.9, 0.9),
            ],
            albedo: [
                settings.albedo[0],
                settings.albedo[1],
                settings.albedo[2],
                match self.history {
                    true => HISTORY_BLEND,
                    false => 0.0,
                },
            ],
            // Where this frame's samples along a beam sit in their steps: the pixel moves them
            // about too, and the frame counter moves every pixel's from one frame to the next.
            jitter: [jitter[0], jitter[1], jitter[2], halton(frame.frame + 1, 7)],
            counts: [
                frame.volumes.len().min(MAX_FOG_VOLUMES) as u32,
                u32::from(self.history),
                // A camera that has not moved since last frame: each froxel's history is the
                // texel it already has, read as it is (`fog.wgsl` says why this is not left to
                // the reprojection).
                u32::from(frame.previous_view_proj == Some(frame.camera_view_proj)),
                frame.beams.len().min(MAX_FOG_BEAMS) as u32,
            ],
            beams: std::array::from_fn(|i| {
                frame
                    .beams
                    .get(i)
                    .map_or([0; 4], |beam| [beam.light, beam.cos_outer.to_bits(), 0, 0])
            }),
        };
        self.beams = params.counts[3];
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        // Only the volumes there are: the shader reads no further than the count above, and
        // the clusters list none past it.
        let mut volumes = vec![VolumeUniform::default(); frame.volumes.len().min(MAX_FOG_VOLUMES)];
        for (slot, placed) in frame.volumes.iter().take(MAX_FOG_VOLUMES).enumerate() {
            volumes[slot] = VolumeUniform {
                world_to_local: placed.transform.inverse().to_cols_array_2d(),
                shape: placed
                    .half_extents
                    .extend(f32::from(u8::from(placed.sphere)))
                    .to_array(),
                fog: [
                    placed.fog.density.max(0.0),
                    placed.fog.height,
                    placed.fog.anisotropy.clamp(-0.9, 0.9),
                    placed.blend.max(1e-3),
                ],
                albedo: [
                    placed.fog.albedo[0],
                    placed.fog.albedo[1],
                    placed.fog.albedo[2],
                    0.0,
                ],
            };
        }
        if !volumes.is_empty() {
            queue.write_buffer(&self.volumes, 0, bytemuck::cast_slice(&volumes));
        }
        self.history = true;
    }

    /// Fills the froxels, blends them with last frame's and integrates them.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, frame_bind_group: &wgpu::BindGroup) {
        let groups = (FROXELS.0.div_ceil(8), FROXELS.1.div_ceil(8));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee fog"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipelines.scatter);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &self.scatter_group, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        pass.set_pipeline(&self.pipelines.resolve);
        pass.set_bind_group(1, &self.resolve_groups[self.parity], &[]);
        pass.dispatch_workgroups(groups.0, groups.1, FROXELS.2.div_ceil(4));
        pass.set_pipeline(&self.pipelines.integrate);
        pass.set_bind_group(0, &self.empty_group, &[]);
        pass.set_bind_group(1, &self.integrate_groups[self.parity], &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Adds the beams' shafts to `target`, in front of the scene whose depth is `depth`. After
    /// [`FogGpu::record`], whose integrated volume they are dimmed by.
    pub fn record_beams(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        if self.beams == 0 {
            return;
        }
        // The depth target is the frame graph's and can change from one frame to the next, so
        // the group that holds it is made where it is used.
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog beams"),
            layout: &self.layouts.beams,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.volumes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee fog beams"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipelines.beams);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The Halton sequence's `index`-th value in `base`.
fn halton(mut index: u32, base: u32) -> f32 {
    let mut result = 0.0;
    let mut fraction = 1.0 / base as f32;
    while index > 0 {
        result += fraction * (index % base) as f32;
        index /= base;
        fraction /= base as f32;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_is_off_until_a_scene_asks_for_it() {
        assert!(!FogSettings::default().any());
        assert!(
            FogSettings {
                density: 0.02,
                ..Default::default()
            }
            .any()
        );
    }

    #[test]
    fn the_jitter_repeats_for_the_same_frame_and_moves_between_frames() {
        let at = |frame: u32| halton(frame + 1, 2);
        assert_eq!(at(7), at(7));
        assert_ne!(at(7), at(8));
        for frame in 0..64 {
            assert!((0.0..1.0).contains(&at(frame)));
        }
    }
}
