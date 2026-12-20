//! Octahedral impostors (Phase 51g): a mesh far away drawn as one quad.
//!
//! **Baking.** [`Renderer::bake_impostor`](crate::Renderer::bake_impostor) renders any mesh (or
//! set of meshes, each with its material) into an atlas of `frames × frames` views, each from a
//! direction on the octahedron (or, by default, its upper half: views from above, which is all a
//! tree or a rock is ever seen from), orthographic over the sphere around the mesh. Each view
//! keeps the material's colour and coverage, the mesh-space normal, and how far towards the
//! viewer the surface is. Colour and coverage are stored premultiplied, so filtering and the
//! mips never bleed the empty background into an edge. The bake is drawn by the frame half at
//! the start of the next frame (the mesh may live only in the geometry arena, which is the
//! frame's), so the handle exists at once and the atlas is filled before anything draws it.
//!
//! **Drawing.** An instance is a quad facing the camera, as big as the baked sphere. Its view
//! direction, turned into the mesh's space, picks the three nearest frames and their weights;
//! each corner of the quad is projected into each frame's view, so the three images line up
//! where they overlap. The fragment stage blends them, cuts out below half coverage, lights the
//! surface with the baked normal as ground is lit (`impostor.wgsl`), and writes the depth the
//! baked surface is at, so an impostor meets the ground and its neighbours where its mesh would.
//! The pre-pass draws the same depth and the camera's motion (`impostor_motion.wgsl`).
//!
//! **Cross-fading.** Foliage layers ([`crate::FoliageImpostor`]) fade their last level of detail
//! out between two distances while the impostor fades in, with the same ordered dither and
//! complementary thresholds (`common/foliage.wgsl`), so between them every pixel of the
//! silhouette is covered exactly once.
//!
//! **Both tiers.** Instances are vertex attributes and the atlas two filtered textures, which
//! the Downlevel tier has (it is two textures a draw, well inside the GL backend's sixteen); the
//! bake and the mips are render passes. Which instances draw as impostors is worked out on the
//! CPU on both tiers, so they draw the same thing.
//!
//! The baking and drawing take any mesh and any instance list, not foliage only: Phase 67's
//! crowds are meant to reuse them for their farthest agents.

use crate::graph::BeginPass as _;
use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3, Vec4};
use bytemuck::{Pod, Zeroable};

use crate::renderer::{GpuMesh, Material, MaterialTemplate};
use crate::shared_pool::PoolSnapshot;

/// The colour atlas's format: linear colour stored as sRGB.
pub const ALBEDO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The normal and depth atlas's format.
pub const NORMAL_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const BAKE_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Bytes between two views' uniforms in the bake (the dynamic offset alignment every device
/// allows).
const BAKE_STRIDE: u64 = 256;
/// The finest a view's mips go: four pixels a side keeps every mip of one view clear of its
/// neighbours'.
const SMALLEST_MIP: u32 = 4;

/// How an impostor is baked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImpostorSettings {
    /// Views along each side of the atlas: `frames²` in all, at least two.
    pub frames: u32,
    /// Pixels along each side of one view.
    pub resolution: u32,
    /// Views from above only (trees, rocks, buildings), or from every side.
    pub hemisphere: bool,
    /// The roughness the impostor's surface is lit with.
    pub roughness: f32,
    /// How much the mesh's second UV set's x, the share of the sky a vertex sees
    /// ([`crate::FoliageLeaf::occlusion`]), darkens the baked colour: 0 not at all.
    pub occlusion: f32,
}

impl Default for ImpostorSettings {
    fn default() -> Self {
        Self {
            frames: 8,
            resolution: 128,
            hemisphere: true,
            roughness: 0.85,
            occlusion: 0.0,
        }
    }
}

impl ImpostorSettings {
    /// Pixels along each side of the atlas.
    pub fn atlas_size(&self) -> u32 {
        self.frames.max(2) * self.resolution.max(8)
    }

    /// Mip levels of the atlas: down to `SMALLEST_MIP` pixels a view.
    pub fn mip_levels(&self) -> u32 {
        let mut levels = 1;
        let mut size = self.resolution.max(8);
        while size / 2 >= SMALLEST_MIP {
            size /= 2;
            levels += 1;
        }
        levels
    }

    /// The direction frame `(i, j)` was baked from, from the mesh towards the viewer, in the
    /// mesh's space (`impostor_decode` in common/impostor.wgsl).
    pub fn frame_direction(&self, i: u32, j: u32) -> Vec3 {
        let last = (self.frames.max(2) - 1) as f32;
        let (u, v) = (i as f32 / last, j as f32 / last);
        let (fx, fy) = (u * 2.0 - 1.0, v * 2.0 - 1.0);
        if self.hemisphere {
            let x = (fx - fy) * 0.5;
            let z = (fx + fy) * 0.5;
            return Vec3::new(x, (1.0 - x.abs() - z.abs()).max(0.0), z).normalize_or(Vec3::Y);
        }
        let mut n = Vec3::new(fx, 1.0 - fx.abs() - fy.abs(), fy);
        if n.y < 0.0 {
            let (x, z) = (n.x, n.z);
            n.x = (1.0 - z.abs()) * if x >= 0.0 { 1.0 } else { -1.0 };
            n.z = (1.0 - x.abs()) * if z >= 0.0 { 1.0 } else { -1.0 };
        }
        n.normalize_or(Vec3::Y)
    }
}

/// A view's level right and its up, for a view from `toward` (`impostor_right` and
/// `impostor_up` in common/impostor.wgsl).
pub fn view_axes(toward: Vec3) -> (Vec3, Vec3) {
    let right = Vec3::Y.cross(toward);
    let right = if right.length_squared() < 1e-8 {
        Vec3::X
    } else {
        right.normalize()
    };
    (right, toward.cross(right))
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ImpostorUniform {
    /// x: frames along a side, y: 1 for a hemisphere, z: the sphere's radius, w: roughness.
    info: [f32; 4],
    /// xyz: the sphere's centre in the mesh's space.
    center: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BakeView {
    view_proj: [[f32; 4]; 4],
    /// xyz: from the centre towards the viewer, w: the radius.
    toward: [f32; 4],
    center: [f32; 4],
}

/// A baked impostor on the GPU: its atlas and the sphere it was baked in.
#[derive(Debug)]
pub struct GpuImpostor {
    settings: ImpostorSettings,
    center: Vec3,
    radius: f32,
    group: wgpu::BindGroup,
    albedo: wgpu::Texture,
    normal_depth: wgpu::Texture,
    _uniform: wgpu::Buffer,
}

impl GpuImpostor {
    pub fn settings(&self) -> ImpostorSettings {
        self.settings
    }

    /// The sphere it was baked in, in the mesh's space: its centre and radius.
    pub fn bounds(&self) -> (Vec3, f32) {
        (self.center, self.radius)
    }

    pub(crate) fn textures(&self) -> [&wgpu::Texture; 2] {
        [&self.albedo, &self.normal_depth]
    }
}

/// A bake the frame half has to draw: the impostor and the meshes it is of. An atlas baked
/// elsewhere (a tool job, Phase 57f) has its top level written already and no parts: only
/// its mips are made.
#[derive(Debug, Clone)]
pub(crate) struct ImpostorBake {
    pub impostor: Handle<GpuImpostor>,
    pub parts: Vec<(Handle<GpuMesh>, Handle<Material>)>,
    pub uploaded: bool,
}

/// What the draw pipelines are built from, kept until the first frame that draws an impostor.
struct ImpostorInputs {
    forward_shader: String,
    motion_shader: String,
    bake_shader: String,
    mip_shader: String,
    shadow_shader: String,
    frame_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    motion_view_layout: wgpu::BindGroupLayout,
    shadow_light_layout: wgpu::BindGroupLayout,
    /// The foliage layer's uniform (its camera and fade), group 2.
    layer_layout: wgpu::BindGroupLayout,
    formats: [wgpu::TextureFormat; 6],
    cache: Option<wgpu::PipelineCache>,
}

struct ImpostorPipelines {
    forward: wgpu::RenderPipeline,
    /// Over the pre-pass's depth.
    forward_reuse: wgpu::RenderPipeline,
    motion: wgpu::RenderPipeline,
    /// Into the sun's shadow cascades, facing the light.
    shadow: wgpu::RenderPipeline,
}

struct BakePipelines {
    /// `masked * 2 + double_sided`.
    bake: [wgpu::RenderPipeline; 4],
    /// `[albedo, normal and depth]`.
    mip: [wgpu::RenderPipeline; 2],
}

/// One impostor instance as the draw reads it: where it stands and how it is turned, the same
/// two vectors a foliage instance is, so a crowd member's first two vectors are one too.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct ImpostorInstance {
    /// xyz: where the mesh's origin goes, in the world; w: its scale.
    pub placement: [f32; 4],
    /// Its rotation, a unit quaternion (xyz, w).
    pub rotation: [f32; 4],
}

impl ImpostorInstance {
    pub fn new(position: Vec3, rotation: ackee_core::math::Quat, scale: f32) -> Self {
        Self {
            placement: [position.x, position.y, position.z, scale],
            rotation: rotation.to_array(),
        }
    }

    pub fn position(&self) -> Vec3 {
        Vec3::new(self.placement[0], self.placement[1], self.placement[2])
    }
}

/// A model drawn as an octahedral impostor in the distance (Phase 51g), beside its
/// [`MeshRenderer`](crate::MeshRenderer).
///
/// Nearer than `distance` the mesh draws as it always did. Over the next `fade` metres the
/// mesh (its last level of detail, where it has levels) fades out by a dither while the
/// impostor fades in with the complementary one, so each pixel of the silhouette is covered
/// once. Past that the impostor alone is drawn, and casts the shadow when `shadows` asks; the
/// mesh stays in the ray scene, the voxel clipmap and the sun's shadow views where any of those
/// is built that frame, as a mesh behind a closed room's walls does, since they want the real
/// surface and cost no more for it.
///
/// Every entity with the same impostor is drawn in one instanced draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshImpostor {
    pub impostor: Handle<GpuImpostor>,
    pub distance: f32,
    pub fade: f32,
    pub shadows: bool,
}

impl ackee_ecs::Component for MeshImpostor {}

impl MeshImpostor {
    /// Where the mesh starts fading and where it has gone.
    pub fn range(&self) -> (f32, f32) {
        let start = self.distance.max(0.0);
        (start, start + self.fade.max(1e-3))
    }

    /// How much of the mesh draws at `distance` from the camera: 1 nearer than the fade, 0 past
    /// it, linearly between (`foliage_mesh_fade` in common/foliage.wgsl).
    pub fn mesh_fade(&self, distance: f32) -> f32 {
        let (start, end) = self.range();
        ((end - distance) / (end - start)).clamp(0.0, 1.0)
    }
}

/// A frame's instances of one impostor with one fade: the scene's [`MeshImpostor`]s, grouped by
/// impostor and range, and each crowd's far members.
#[derive(Debug, Clone)]
pub(crate) struct ImpostorBatch {
    pub impostor: Handle<GpuImpostor>,
    /// Where the impostor starts fading in, and where it is whole.
    pub range: (f32, f32),
    /// Whether the instances past the fade cast into the sun's cascades.
    pub shadows: bool,
    /// Every instance drawn as the impostor (past where it starts), in view or not.
    pub instances: Vec<ImpostorInstance>,
}

/// One batch's draws this frame: its instances in the camera's view, then those casting
/// shadows, in the frame's instance buffer.
#[derive(Debug, Clone)]
struct BatchDraw {
    impostor: Handle<GpuImpostor>,
    uniform: usize,
    visible: std::ops::Range<u32>,
    shadow: std::ops::Range<u32>,
}

/// The frame's mesh and crowd impostors.
#[derive(Debug, Default)]
pub(crate) struct ImpostorFrame {
    draws: Vec<BatchDraw>,
    /// Instances in view, over every batch.
    pub instances: u32,
    /// Instances drawn into the shadow cascades.
    pub shadow_instances: u32,
}

/// The uniform a batch binds at group 2: a foliage layer's (`FoliageLayer` in
/// common/foliage.wgsl), with no wind.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BatchUniform {
    wind: [f32; 4],
    direction: [f32; 4],
    fade: [f32; 4],
    camera: [f32; 4],
    /// The foliage layer's wind volume window (Phase 53d): zero, no volume, since a mesh's or
    /// a crowd's impostor does not sway. The layer layout is the foliage's, so the uniform is
    /// its size.
    volume: [f32; 4],
    /// A model has no [`crate::FoliageLeaf`] and stands on no ground map: zeros.
    leaf: [f32; 4],
    ground: [f32; 4],
}

/// The renderer's impostor layouts and sampler (both halves make bind groups against them), and
/// the frame half's pipelines, built the first time they are needed.
pub(crate) struct ImpostorGpu {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    bake_layout: wgpu::BindGroupLayout,
    mip_layout: wgpu::BindGroupLayout,
    inputs: Option<ImpostorInputs>,
    pipelines: Option<ImpostorPipelines>,
    bake_pipelines: Option<BakePipelines>,
    /// The frame's impostors of meshes and crowds ([`ImpostorBatch`]): each batch's camera and
    /// fade, as a foliage layer's uniform is, and one instance buffer for all of them.
    batch_uniforms: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The wind volume a batch's layer group binds (the foliage layer layout's second entry,
    /// Phase 53d): still air, since a mesh's or a crowd's impostor does not sway.
    still_air: Option<wgpu::TextureView>,
    /// And the ground map it stands on, which is none: the layout's third entry.
    no_ground: Option<wgpu::TextureView>,
    batch_instances: Option<wgpu::Buffer>,
    /// The pre-pass's depth as the forward pipeline over it reads it: the layout, and the group
    /// with the generation of the targets it was made for.
    pre_pass_layout: wgpu::BindGroupLayout,
    pre_pass: Option<(u64, wgpu::BindGroup)>,
}

impl std::fmt::Debug for ImpostorGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImpostorGpu")
            .field("pipelines", &self.pipelines.is_some())
            .field("bake_pipelines", &self.bake_pipelines.is_some())
            .finish_non_exhaustive()
    }
}

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![7 => Float32x4, 8 => Float32x4];
const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 5 => Float32x4, 6 => Float32x2
];
/// An instance as the draw reads it: the same two vectors a foliage instance is.
pub(crate) const INSTANCE_SIZE: u64 = 32;

impl ImpostorGpu {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee impostor layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee impostor sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let bake_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee impostor bake layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<BakeView>() as u64),
                },
                count: None,
            }],
        });
        let mip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee impostor mip layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pre_pass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee impostor pre-pass depth layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        Self {
            pre_pass_layout,
            pre_pass: None,
            layout,
            sampler,
            bake_layout,
            mip_layout,
            inputs: None,
            pipelines: None,
            bake_pipelines: None,
            batch_uniforms: Vec::new(),
            still_air: None,
            no_ground: None,
            batch_instances: None,
        }
    }

    /// Takes the depth the pre-pass draws, for a frame whose forward pass goes over it; made
    /// again when the targets are (`generation`).
    pub fn set_pre_pass_depth(
        &mut self,
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
        generation: u64,
    ) {
        if self
            .pre_pass
            .as_ref()
            .is_some_and(|(g, _)| *g == generation)
        {
            return;
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee impostor pre-pass depth"),
            layout: &self.pre_pass_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        self.pre_pass = Some((generation, group));
    }

    /// The layout an impostor's bind group is made against, and its sampler: what the assets
    /// half needs to make one.
    pub fn layout(&self) -> (&wgpu::BindGroupLayout, &wgpu::Sampler) {
        (&self.layout, &self.sampler)
    }

    /// Takes what the pipelines are built from (again after a shader reload or tier change);
    /// they are built the next time an impostor is baked or drawn.
    pub fn set_inputs(
        &mut self,
        inputs: &crate::foliage::FoliagePipelineInputs<'_>,
        layer_layout: &wgpu::BindGroupLayout,
        shaders: [&str; 5],
    ) {
        self.inputs = Some(ImpostorInputs {
            forward_shader: shaders[0].to_owned(),
            motion_shader: shaders[1].to_owned(),
            bake_shader: shaders[2].to_owned(),
            mip_shader: shaders[3].to_owned(),
            shadow_shader: shaders[4].to_owned(),
            frame_layout: inputs.frame_layout.clone(),
            material_layout: inputs.material_layout.clone(),
            motion_view_layout: inputs.motion_view_layout.clone(),
            shadow_light_layout: inputs.shadow_light_layout.clone(),
            layer_layout: layer_layout.clone(),
            formats: [
                inputs.hdr_format,
                inputs.depth_format,
                inputs.velocity_format,
                inputs.depth_copy_format,
                inputs.normal_format,
                inputs.scatter_format,
            ],
            cache: inputs.cache.cloned(),
        });
        self.pipelines = None;
        self.bake_pipelines = None;
        // Made against the layer layout these inputs carry, so made again.
        self.batch_uniforms.clear();
    }

    /// An impostor waiting to be baked: its atlas (empty), the sphere it covers and its bind
    /// group. The assets half makes it; the frame half fills it ([`Self::bake`]).
    pub fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (layout, sampler): (&wgpu::BindGroupLayout, &wgpu::Sampler),
        settings: ImpostorSettings,
        (center, radius): (Vec3, f32),
    ) -> GpuImpostor {
        let settings = ImpostorSettings {
            frames: settings.frames.max(2),
            resolution: settings.resolution.max(8),
            ..settings
        };
        let size = settings.atlas_size();
        let texture = |label, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: settings.mip_levels(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let albedo = texture("ackee impostor albedo", ALBEDO_FORMAT);
        let normal_depth = texture("ackee impostor normal and depth", NORMAL_DEPTH_FORMAT);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee impostor"),
            size: size_of::<ImpostorUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &uniform,
            0,
            bytemuck::bytes_of(&ImpostorUniform {
                info: [
                    settings.frames as f32,
                    f32::from(u8::from(settings.hemisphere)),
                    radius,
                    settings.roughness,
                ],
                center: center.extend(0.0).to_array(),
            }),
        );
        let albedo_view = albedo.create_view(&Default::default());
        let normal_view = normal_depth.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee impostor"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        GpuImpostor {
            settings,
            center,
            radius,
            group,
            albedo,
            normal_depth,
            _uniform: uniform,
        }
    }

    fn module(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        })
    }

    fn build_bake_pipelines(
        &self,
        device: &wgpu::Device,
        inputs: &ImpostorInputs,
    ) -> BakePipelines {
        let bake_shader = Self::module(device, "ackee impostor bake shader", &inputs.bake_shader);
        let mip_shader = Self::module(device, "ackee impostor mip shader", &inputs.mip_shader);
        let bake_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee impostor bake layout"),
            bind_group_layouts: &[Some(&self.bake_layout), Some(&inputs.material_layout)],
            immediate_size: 0,
        });
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: 56,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MESH_ATTRIBUTES,
        })];
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let bake = |masked: bool, double_sided: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee impostor bake pipeline"),
                layout: Some(&bake_layout),
                vertex: wgpu::VertexState {
                    module: &bake_shader,
                    entry_point: Some("vs_bake"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                // The faces the mesh draws with: a card with a triangle each way shows the one
                // that faces the view, whose normal is its own.
                primitive: wgpu::PrimitiveState {
                    cull_mode: (!double_sided).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: BAKE_DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &bake_shader,
                    entry_point: Some(if masked { "fs_bake_masked" } else { "fs_bake" }),
                    compilation_options: Default::default(),
                    targets: &[target(ALBEDO_FORMAT), target(NORMAL_DEPTH_FORMAT)],
                }),
                multiview_mask: None,
                cache: inputs.cache.as_ref(),
            })
        };
        let mip_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee impostor mip layout"),
            bind_group_layouts: &[Some(&self.mip_layout)],
            immediate_size: 0,
        });
        let mip = |format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee impostor mip pipeline"),
                layout: Some(&mip_layout),
                vertex: wgpu::VertexState {
                    module: &mip_shader,
                    entry_point: Some("vs_mip"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &mip_shader,
                    entry_point: Some("fs_mip"),
                    compilation_options: Default::default(),
                    targets: &[target(format)],
                }),
                multiview_mask: None,
                cache: inputs.cache.as_ref(),
            })
        };
        BakePipelines {
            bake: [
                bake(false, false),
                bake(false, true),
                bake(true, false),
                bake(true, true),
            ],
            mip: [mip(ALBEDO_FORMAT), mip(NORMAL_DEPTH_FORMAT)],
        }
    }

    fn build_pipelines(&self, device: &wgpu::Device, inputs: &ImpostorInputs) -> ImpostorPipelines {
        let forward_shader = Self::module(device, "ackee impostor shader", &inputs.forward_shader);
        let motion_shader = Self::module(
            device,
            "ackee impostor motion shader",
            &inputs.motion_shader,
        );
        let layout = |label, first: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(first), Some(&self.layout), Some(&inputs.layer_layout)],
                immediate_size: 0,
            })
        };
        let [hdr, depth_format, velocity, depth_copy, normal, scatter] = inputs.formats;
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: INSTANCE_SIZE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        })];
        let depth = |write: bool, compare| wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(write),
            depth_compare: Some(compare),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let cache = inputs.cache.as_ref();
        let forward_layout = layout("ackee impostor layout", &inputs.frame_layout);
        let reuse_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee impostor layout over the pre-pass depth"),
            bind_group_layouts: &[
                Some(&inputs.frame_layout),
                Some(&self.layout),
                Some(&inputs.layer_layout),
                Some(&self.pre_pass_layout),
            ],
            immediate_size: 0,
        });
        // Built into the shaders where the device can take the promise (`CONSERVATIVE_DEPTH`).
        let reuse_early = inputs.forward_shader.contains("fs_impostor_reuse_early");
        let forward = |reuse: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee impostor pipeline"),
                layout: Some(match reuse {
                    true => &reuse_layout,
                    false => &forward_layout,
                }),
                vertex: wgpu::VertexState {
                    module: &forward_shader,
                    entry_point: Some(match reuse && reuse_early {
                        true => "vs_impostor_nearest",
                        false => "vs_impostor",
                    }),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: Default::default(),
                depth_stencil: Some(match reuse {
                    true => depth(false, wgpu::CompareFunction::LessEqual),
                    false => depth(true, wgpu::CompareFunction::Less),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &forward_shader,
                    entry_point: Some(match (reuse, reuse_early) {
                        (true, true) => "fs_impostor_reuse_early",
                        (true, false) => "fs_impostor_reuse",
                        (false, _) => "fs_impostor",
                    }),
                    compilation_options: Default::default(),
                    targets: &[target(hdr)],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let motion_early = inputs.motion_shader.contains("fs_impostor_motion_early");
        let motion_layout = layout("ackee impostor motion layout", &inputs.motion_view_layout);
        let motion = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee impostor motion pipeline"),
            layout: Some(&motion_layout),
            vertex: wgpu::VertexState {
                module: &motion_shader,
                entry_point: Some(match motion_early {
                    true => "vs_impostor_motion_nearest",
                    false => "vs_impostor_motion",
                }),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: Default::default(),
            depth_stencil: Some(depth(true, wgpu::CompareFunction::Less)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &motion_shader,
                entry_point: Some(match motion_early {
                    true => "fs_impostor_motion_early",
                    false => "fs_impostor_motion",
                }),
                compilation_options: Default::default(),
                targets: &[
                    target(velocity),
                    target(depth_copy),
                    target(normal),
                    target(scatter),
                ],
            }),
            multiview_mask: None,
            cache,
        });
        let shadow_shader = Self::module(
            device,
            "ackee impostor shadow shader",
            &inputs.shadow_shader,
        );
        let shadow_layout = layout("ackee impostor shadow layout", &inputs.shadow_light_layout);
        let shadow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee impostor shadow pipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_impostor_shadow"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: Default::default(),
            // The same bias the other casters draw with.
            depth_stencil: Some(wgpu::DepthStencilState {
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
                ..depth(true, wgpu::CompareFunction::Less)
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_impostor_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache,
        });
        ImpostorPipelines {
            forward: forward(false),
            forward_reuse: forward(true),
            motion,
            shadow,
        }
    }

    /// Writes an atlas baked elsewhere (Phase 57f's tool job) into an impostor's top level:
    /// colour and coverage (premultiplied sRGB) and normal and depth, `atlas_size²` texels of
    /// four bytes each. Its mips are made by the next frame's bake, as a drawn bake's are.
    pub fn write_atlas(
        queue: &wgpu::Queue,
        impostor: &GpuImpostor,
        albedo: &[u8],
        normal_depth: &[u8],
    ) {
        let size = impostor.settings.atlas_size();
        for (texture, bytes) in [
            (&impostor.albedo, albedo),
            (&impostor.normal_depth, normal_depth),
        ] {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * size),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Builds the draw pipelines if they are not yet, ahead of a frame that draws impostors.
    pub fn ensure_pipelines(&mut self, device: &wgpu::Device) {
        if self.pipelines.is_none()
            && let Some(inputs) = &self.inputs
        {
            self.pipelines = Some(self.build_pipelines(device, inputs));
        }
    }

    /// Draws the bakes waiting in `bakes` into their atlases, then their mips.
    #[allow(clippy::too_many_arguments)]
    pub fn bake(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bakes: &[ImpostorBake],
        impostors: &PoolSnapshot<GpuImpostor>,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
    ) {
        if bakes.is_empty() {
            return;
        }
        if self.bake_pipelines.is_none()
            && let Some(inputs) = &self.inputs
        {
            self.bake_pipelines = Some(self.build_bake_pipelines(device, inputs));
        }
        let Some(pipelines) = &self.bake_pipelines else {
            return;
        };
        let (meshes, arena) = meshes;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee impostor bake"),
        });
        // Every bake's uniforms, kept alive until the encoder is submitted.
        let mut keep = Vec::new();
        for bake in bakes {
            let Some(impostor) = impostors.get(bake.impostor) else {
                continue;
            };
            let settings = impostor.settings;
            let frames = settings.frames;
            let size = settings.atlas_size();
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee impostor bake views"),
                size: u64::from(frames * frames) * BAKE_STRIDE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut views = vec![0u8; (u64::from(frames * frames) * BAKE_STRIDE) as usize];
            for j in 0..frames {
                for i in 0..frames {
                    let view = bake_view(&settings, i, j, impostor.center, impostor.radius);
                    let at = ((j * frames + i) as u64 * BAKE_STRIDE) as usize;
                    views[at..at + size_of::<BakeView>()]
                        .copy_from_slice(bytemuck::bytes_of(&view));
                }
            }
            queue.write_buffer(&uniform, 0, &views);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee impostor bake views"),
                layout: &self.bake_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<BakeView>() as u64),
                    }),
                }],
            });
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee impostor bake depth"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BAKE_DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let level = |texture: &wgpu::Texture, mip: u32| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            let (albedo_view, normal_view) =
                (level(&impostor.albedo, 0), level(&impostor.normal_depth, 0));
            let depth_view = depth.create_view(&Default::default());
            // An atlas baked elsewhere has its top level already: only its mips are drawn.
            if !bake.uploaded {
                let clear = |view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                };
                let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ackee impostor bake"),
                    color_attachments: &[clear(&albedo_view), clear(&normal_view)],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let resolution = settings.resolution as f32;
                for j in 0..frames {
                    for i in 0..frames {
                        pass.set_viewport(
                            i as f32 * resolution,
                            j as f32 * resolution,
                            resolution,
                            resolution,
                            0.0,
                            1.0,
                        );
                        let offset = ((j * frames + i) as u64 * BAKE_STRIDE) as u32;
                        pass.set_bind_group(0, &group, &[offset]);
                        for &(mesh_handle, material_handle) in &bake.parts {
                            let (Some(mesh), Some(material)) =
                                (meshes.get(mesh_handle), materials.get(material_handle))
                            else {
                                continue;
                            };
                            let Some((vertices, indices)) =
                                mesh.buffers(mesh_handle, arena).and_then(|buffers| {
                                    buffers.vertex_slice().zip(buffers.index_slice())
                                })
                            else {
                                continue;
                            };
                            let desc = material.desc();
                            let masked = desc.template == MaterialTemplate::Masked;
                            pass.set_pipeline(
                                &pipelines.bake
                                    [usize::from(masked) * 2 + usize::from(desc.double_sided)],
                            );
                            pass.set_bind_group(1, material.bind_group(), &[]);
                            pass.set_vertex_buffer(0, vertices);
                            pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(0..mesh.index_count(), 0, 0..1);
                        }
                    }
                }
            }
            // The mips, each level from the one above it.
            for mip in 1..settings.mip_levels() {
                for (k, texture) in [&impostor.albedo, &impostor.normal_depth]
                    .into_iter()
                    .enumerate()
                {
                    let source = level(texture, mip - 1);
                    let target = level(texture, mip);
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("ackee impostor mip"),
                        layout: &self.mip_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&source),
                        }],
                    });
                    let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
                        label: Some("ackee impostor mip"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&pipelines.mip[k]);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            keep.push((uniform, depth));
        }
        queue.submit([encoder.finish()]);
        drop(keep);
    }

    /// Lays out the frame's mesh and crowd impostors ([`ImpostorBatch`]): each batch's instances
    /// in the camera's view, and (where the batch casts and `shadows` is on) those past its fade
    /// for the shadow cascades, the same on both tiers. Uploads them and each batch's uniform.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_batches(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        batches: &[ImpostorBatch],
        impostors: &PoolSnapshot<GpuImpostor>,
        camera: Vec3,
        view_proj: &Mat4,
        shadows: bool,
    ) -> ImpostorFrame {
        let mut frame = ImpostorFrame::default();
        if batches.is_empty() {
            return frame;
        }
        let Some(layer_layout) = self.inputs.as_ref().map(|i| i.layer_layout.clone()) else {
            return frame;
        };
        let planes = normalized_planes(view_proj);
        let mut data: Vec<ImpostorInstance> = Vec::new();
        for batch in batches {
            let Some(set) = impostors.get(batch.impostor) else {
                continue;
            };
            let (center, radius) = set.bounds();
            let (start, end) = batch.range;
            let first = data.len() as u32;
            data.extend(batch.instances.iter().filter(|instance| {
                let scale = instance.placement[3];
                let at = instance.position()
                    + ackee_core::math::Quat::from_array(instance.rotation) * (center * scale);
                instance.position().distance(camera) > start
                    && sphere_in(&planes, at, radius * scale.abs())
            }));
            let visible = first..data.len() as u32;
            let shadow_first = data.len() as u32;
            if batch.shadows && shadows {
                data.extend(
                    batch
                        .instances
                        .iter()
                        .filter(|instance| instance.position().distance(camera) >= end),
                );
            }
            let shadow = shadow_first..data.len() as u32;
            if visible.is_empty() && shadow.is_empty() {
                continue;
            }
            frame.instances += visible.len() as u32;
            frame.shadow_instances += shadow.len() as u32;
            let uniform = frame.draws.len();
            if self.batch_uniforms.len() <= uniform {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee impostor batch"),
                    size: size_of::<BatchUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let still_air = self
                    .still_air
                    .get_or_insert_with(|| crate::wind_volume::still_air(device));
                let no_ground = self
                    .no_ground
                    .get_or_insert_with(|| crate::terrain::no_ground_map(device));
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee impostor batch"),
                    layout: &layer_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(still_air),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(no_ground),
                        },
                    ],
                });
                self.batch_uniforms.push((buffer, group));
            }
            queue.write_buffer(
                &self.batch_uniforms[uniform].0,
                0,
                bytemuck::bytes_of(&BatchUniform {
                    wind: [0.0; 4],
                    direction: [1.0, 0.0, 0.0, 0.0],
                    fade: [start, end.max(start + 1e-3), 0.0, 0.0],
                    camera: camera.extend(1.0).to_array(),
                    volume: [0.0; 4],
                    leaf: [0.0; 4],
                    ground: [0.0; 4],
                }),
            );
            frame.draws.push(BatchDraw {
                impostor: batch.impostor,
                uniform,
                visible,
                shadow,
            });
        }
        if frame.draws.is_empty() {
            return frame;
        }
        let bytes = data.len() as u64 * INSTANCE_SIZE;
        if self
            .batch_instances
            .as_ref()
            .is_none_or(|b| b.size() < bytes)
        {
            self.batch_instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee impostor batch instances"),
                size: bytes.next_power_of_two().max(INSTANCE_SIZE),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(buffer) = &self.batch_instances {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&data));
        }
        self.ensure_pipelines(device);
        frame
    }

    fn batch_slice(&self, range: &std::ops::Range<u32>) -> Option<wgpu::BufferSlice<'_>> {
        let buffer = self.batch_instances.as_ref()?;
        Some(
            buffer.slice(
                u64::from(range.start) * INSTANCE_SIZE..u64::from(range.end) * INSTANCE_SIZE,
            ),
        )
    }

    /// Draws the frame's mesh and crowd impostors into the forward pass; with `reuse`, over the
    /// pre-pass's depth.
    pub fn draw_batches_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
        impostors: &PoolSnapshot<GpuImpostor>,
        frame: &ImpostorFrame,
        reuse: bool,
    ) {
        for draw in &frame.draws {
            let count = draw.visible.end - draw.visible.start;
            let (Some(set), Some(slice), Some((_, group)), true) = (
                impostors.get(draw.impostor),
                self.batch_slice(&draw.visible),
                self.batch_uniforms.get(draw.uniform),
                count > 0,
            ) else {
                continue;
            };
            self.draw_forward(pass, frame_group, set, group, slice, count, reuse);
        }
    }

    /// The same into the depth and motion pre-pass.
    pub fn draw_batches_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view_group: &wgpu::BindGroup,
        impostors: &PoolSnapshot<GpuImpostor>,
        frame: &ImpostorFrame,
    ) {
        for draw in &frame.draws {
            let count = draw.visible.end - draw.visible.start;
            let (Some(set), Some(slice), Some((_, group)), true) = (
                impostors.get(draw.impostor),
                self.batch_slice(&draw.visible),
                self.batch_uniforms.get(draw.uniform),
                count > 0,
            ) else {
                continue;
            };
            self.draw_motion(pass, view_group, set, group, slice, count);
        }
    }

    /// Draws the casting instances into one of the sun's shadow cascades (its light group and
    /// offset): each billboard turned to the light.
    pub fn draw_batches_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        light: (&wgpu::BindGroup, u32),
        impostors: &PoolSnapshot<GpuImpostor>,
        frame: &ImpostorFrame,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in &frame.draws {
            let count = draw.shadow.end - draw.shadow.start;
            let (Some(set), Some(slice), Some((_, group)), true) = (
                impostors.get(draw.impostor),
                self.batch_slice(&draw.shadow),
                self.batch_uniforms.get(draw.uniform),
                count > 0,
            ) else {
                continue;
            };
            pass.set_pipeline(&pipelines.shadow);
            pass.set_bind_group(0, light.0, &[light.1]);
            pass.set_bind_group(1, &set.group, &[]);
            pass.set_bind_group(2, group, &[]);
            pass.set_vertex_buffer(0, slice);
            pass.draw(0..6, 0..count);
        }
    }

    /// Draws `count` instances of `impostor` from `instances`, with a layer's camera and fade
    /// at group 2, into the forward pass (frame group at 0); with `reuse`, over the pre-pass's
    /// depth.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
        impostor: &GpuImpostor,
        layer_group: &wgpu::BindGroup,
        instances: wgpu::BufferSlice<'_>,
        count: u32,
        reuse: bool,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        if count == 0 {
            return;
        }
        pass.set_pipeline(match reuse {
            true => &pipelines.forward_reuse,
            false => &pipelines.forward,
        });
        pass.set_bind_group(0, frame_group, &[]);
        pass.set_bind_group(1, &impostor.group, &[]);
        pass.set_bind_group(2, layer_group, &[]);
        if reuse {
            let (_, depth) = self
                .pre_pass
                .as_ref()
                .expect("a frame over the pre-pass's depth has handed it over");
            pass.set_bind_group(3, depth, &[]);
        }
        pass.set_vertex_buffer(0, instances);
        pass.draw(0..6, 0..count);
    }

    /// The same into the depth and motion pre-pass (the view group at 0).
    pub fn draw_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view_group: &wgpu::BindGroup,
        impostor: &GpuImpostor,
        layer_group: &wgpu::BindGroup,
        instances: wgpu::BufferSlice<'_>,
        count: u32,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        if count == 0 {
            return;
        }
        pass.set_pipeline(&pipelines.motion);
        pass.set_bind_group(0, view_group, &[]);
        pass.set_bind_group(1, &impostor.group, &[]);
        pass.set_bind_group(2, layer_group, &[]);
        pass.set_vertex_buffer(0, instances);
        pass.draw(0..6, 0..count);
    }
}

fn normalized_planes(view_proj: &Mat4) -> [Vec4; 6] {
    crate::gpu_scene::Frustum::new(view_proj)
        .planes()
        .map(|plane| plane / plane.truncate().length().max(f32::EPSILON))
}

fn sphere_in(planes: &[Vec4; 6], center: Vec3, radius: f32) -> bool {
    planes
        .iter()
        .all(|p| p.truncate().dot(center) + p.w >= -radius)
}

/// The view frame `(i, j)` is baked with: orthographic over the sphere, depth 0 at its front.
fn bake_view(settings: &ImpostorSettings, i: u32, j: u32, center: Vec3, radius: f32) -> BakeView {
    let toward = settings.frame_direction(i, j);
    let (right, up) = view_axes(toward);
    let r = radius.max(1e-4);
    let row = |axis: Vec3, scale: f32, offset: f32| {
        Vec4::new(axis.x * scale, axis.y * scale, axis.z * scale, offset)
    };
    let rows = [
        row(right, 1.0 / r, -right.dot(center) / r),
        row(up, 1.0 / r, -up.dot(center) / r),
        row(toward, -0.5 / r, 0.5 + toward.dot(center) * 0.5 / r),
        Vec4::new(0.0, 0.0, 0.0, 1.0),
    ];
    let view_proj = Mat4::from_cols(rows[0], rows[1], rows[2], rows[3]).transpose();
    BakeView {
        view_proj: view_proj.to_cols_array_2d(),
        toward: toward.extend(r).to_array(),
        center: center.extend(settings.occlusion).to_array(),
    }
}

/// The sphere around a set of meshes' bounds.
pub(crate) fn bounding_sphere(bounds: impl IntoIterator<Item = (Vec3, Vec3)>) -> (Vec3, f32) {
    let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (min, max) in bounds {
        low = low.min(min);
        high = high.max(max);
    }
    if low.x > high.x {
        return (Vec3::ZERO, 1.0);
    }
    let center = (low + high) * 0.5;
    (center, ((high - low) * 0.5).length().max(1e-3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_structs_match_the_shaders() {
        assert_eq!(size_of::<ImpostorUniform>(), 32);
        assert_eq!(size_of::<ImpostorInstance>() as u64, INSTANCE_SIZE);
        // A foliage layer's uniform, which the shaders read at group 2, copied here for a model's
        // impostors: the two are one size, whatever it grows to.
        assert_eq!(
            size_of::<BatchUniform>(),
            size_of::<crate::foliage::WindUniform>()
        );
        assert!(size_of::<BakeView>() as u64 <= BAKE_STRIDE);
    }

    #[test]
    fn frames_cover_the_hemisphere_and_the_sphere() {
        let half = ImpostorSettings::default();
        // The middle frame looks straight down; the corners look along the horizon.
        let mid = (half.frames - 1) / 2;
        assert!(half.frame_direction(mid, mid).y > 0.8 || half.frames % 2 == 0);
        for (i, j) in [(0, 0), (7, 0), (0, 7), (7, 7)] {
            let d = half.frame_direction(i, j);
            assert!(d.y.abs() < 1e-6, "{d:?}");
        }
        let whole = ImpostorSettings {
            hemisphere: false,
            ..Default::default()
        };
        assert!(whole.frame_direction(0, 0).y < -0.99);
        for j in 0..8 {
            for i in 0..8 {
                assert!((whole.frame_direction(i, j).length() - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn a_bake_view_puts_the_sphere_in_the_frame() {
        let settings = ImpostorSettings::default();
        let (center, radius) = (Vec3::new(0.0, 4.0, 0.0), 5.0);
        for (i, j) in [(0, 0), (3, 4), (7, 7)] {
            let view = bake_view(&settings, i, j, center, radius);
            let m = Mat4::from_cols_array_2d(&view.view_proj);
            let toward = Vec3::from_slice(&view.toward[..3]);
            // The centre in the middle, half way deep; the front of the sphere at depth 0.
            let c = m * center.extend(1.0);
            assert!(c.x.abs() < 1e-5 && c.y.abs() < 1e-5 && (c.z - 0.5).abs() < 1e-5);
            let front = m * (center + toward * radius).extend(1.0);
            assert!(front.z.abs() < 1e-5);
            let (right, up) = view_axes(toward);
            let edge = m * (center + right * radius + up * radius).extend(1.0);
            assert!((edge.x - 1.0).abs() < 1e-5 && (edge.y - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn mips_stop_before_views_run_together() {
        let settings = ImpostorSettings::default();
        assert_eq!(settings.mip_levels(), 6); // 128, 64, 32, 16, 8, 4
        assert_eq!(settings.atlas_size(), 1024);
    }
}
