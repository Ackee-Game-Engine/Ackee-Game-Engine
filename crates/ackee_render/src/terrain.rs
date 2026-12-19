//! Terrain rendering: CDLOD over the tiles of an `ackee_terrain` terrain.
//!
//! Each terrain keeps its tiles in texture arrays, one slot per uploaded tile: 16-bit heights
//! (`R16Uint`, read with `textureLoad` in the vertex stage, which both tiers allow), hole masks
//! (`R8Uint`) and the two splat maps (`Rgba8Unorm`). Every frame the quadtree nodes to draw are
//! selected on the CPU ([`ackee_terrain::lod::select`]) for the camera and, with coarser
//! ranges, for each shadow cascade, and drawn as instances of one shared grid mesh. Instances
//! are vertex attributes, so the Downlevel tier needs no storage buffers.
//!
//! The layers' albedo, normal and ORM textures live in three more arrays, one layer each
//! ([`Renderer::set_terrain_textures`](crate::Renderer::set_terrain_textures)). Block-compressed
//! cooked textures stay compressed where the GPU supports it; layers without a texture of a
//! kind get a plain one (white albedo, flat normal, unoccluded rough dielectric).

use std::collections::HashMap;

use ackee_asset::{
    ColorSpace, CookedTexture, ImageData, TextureData, TextureEncoding, TextureUsage,
    mip_level_count,
};
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_terrain::lod::{GRID, LodRanges, LodSource, SelectedNode, TileBounds};
use ackee_terrain::material::{array_size, mip_offset, mip_size};
use ackee_terrain::{
    CELL_RESOLUTION, MAX_LAYERS, TerrainLayout, TextureKind, TileData, VERTEX_RESOLUTION,
};
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::{Aabb, Frustum};

/// Tile slots a terrain can hold at most (Phase 55b raised it from 64): its splat array has two
/// layers a slot, and 256 layers is the least a device the engine runs on allows.
pub const MAX_TERRAIN_SLOTS: u32 = 128;
/// Shadow cascades use this share of the camera's detail (never below the minimum of 2).
pub const SHADOW_DETAIL_SCALE: f32 = 0.5;

const HEIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Uint;
const HOLE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
const SPLAT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What a terrain looks like to the renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainDesc {
    /// Tiles along X and Z.
    pub tiles: (u32, u32),
    /// Size along X in meters.
    pub world_size: f32,
    /// Height of the highest sample in meters.
    pub height_scale: f32,
    /// How each splat layer looks (at most eight).
    pub layers: Vec<TerrainLayerLook>,
    /// How far layer heights reach into each other where layers blend (above 0, at most 1).
    pub height_blend: f32,
    /// How strongly noise varies the brightness across the terrain (0 to 1).
    pub macro_variation: f32,
    /// How many times larger the layers' textures are laid in the distance, where repeats every
    /// few metres are a pattern: 0 (or 1) lays them the same everywhere.
    pub far_scale: f32,
    /// How strongly the ground mirrors light, as a share of a smooth dielectric's: 1 for stone and
    /// wet clay, a third or less for grass and loose soil, which scatter it among their blades and
    /// crumbs. Wet ground mirrors as water whatever this is.
    pub specular: f32,
    /// How many level-0 nodes away the finest detail reaches (at least 2).
    pub detail: f32,
    /// Tiles the GPU holds at once (at most [`MAX_TERRAIN_SLOTS`]).
    pub slots: u32,
}

impl TerrainDesc {
    pub fn layout(&self) -> TerrainLayout {
        TerrainLayout {
            tiles: self.tiles,
            world_size: self.world_size,
            height_scale: self.height_scale,
        }
    }
}

/// The factors of one splat layer; its textures are set with
/// [`Renderer::set_terrain_textures`](crate::Renderer::set_terrain_textures).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainLayerLook {
    /// Linear RGB multiplying the albedo texture.
    pub albedo: [f32; 3],
    /// Multiplies the ORM texture's roughness.
    pub roughness: f32,
    pub normal_scale: f32,
    /// Meters one texture repeat covers.
    pub size: f32,
    /// A global material parameter slot
    /// ([`Renderer::material_parameter_slot`](crate::Renderer::material_parameter_slot))
    /// whose rgb multiplies `albedo`.
    pub albedo_parameter: Option<u32>,
    /// A slot whose x multiplies `roughness`.
    pub roughness_parameter: Option<u32>,
}

impl Default for TerrainLayerLook {
    fn default() -> Self {
        Self {
            albedo: [1.0; 3],
            roughness: 1.0,
            normal_scale: 1.0,
            size: 4.0,
            albedo_parameter: None,
            roughness_parameter: None,
        }
    }
}

/// One layer's textures: sRGB albedo with height in alpha, a tangent-space normal map (X and
/// Y; green up the image) and occlusion, roughness and metallic in red, green and blue.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TerrainLayerTextures<'a> {
    pub albedo: Option<&'a TextureData>,
    pub normal: Option<&'a TextureData>,
    pub orm: Option<&'a TextureData>,
}

impl<'a> TerrainLayerTextures<'a> {
    fn get(&self, kind: TextureKind) -> Option<&'a TextureData> {
        match kind {
            TextureKind::Albedo => self.albedo,
            TextureKind::Normal => self.normal,
            TextureKind::Orm => self.orm,
        }
    }
}

/// A layer texture that couldn't join its array: its size is not the array's size or a
/// power-of-two multiple of it. The layer draws without a texture of that kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainTextureMisfit {
    pub layer: usize,
    pub kind: TextureKind,
    pub size: (u32, u32),
    pub array_size: (u32, u32),
}

/// Draws a terrain uploaded with [`crate::Renderer::create_terrain`] at the entity's
/// translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainRenderer {
    pub terrain: ackee_core::Handle<GpuTerrain>,
}

impl Component for TerrainRenderer {}

/// A terrain's GPU data.
#[derive(Debug, Clone)]
pub struct GpuTerrain {
    pub(crate) desc: TerrainDesc,
    heights: wgpu::Texture,
    holes: wgpu::Texture,
    splat: wgpu::Texture,
    /// Albedo, normal and ORM, in [`TextureKind::ALL`] order.
    layer_arrays: [wgpu::Texture; 3],
    uniform: wgpu::Buffer,
    pub(crate) bind_group: wgpu::BindGroup,
    /// The ground map's view ([`crate::Renderer::set_terrain_ground_map`]).
    ground: Option<wgpu::TextureView>,
    /// Uploaded tiles: their slot and node bounds.
    tiles: HashMap<(u32, u32), (u32, TileBounds)>,
    free: Vec<u32>,
    /// Bumped whenever a tile's heights are written, so what is built from them (the ray
    /// scene's grids) can tell a tile that has changed from one that has not.
    versions: HashMap<(u32, u32), u64>,
    /// The next version to hand out; monotonic across the terrain.
    version: u64,
}

impl GpuTerrain {
    /// How many tiles are uploaded.
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn has_tile(&self, x: u32, z: u32) -> bool {
        self.tiles.contains_key(&(x, z))
    }

    /// How many times this tile's heights have been written, counted across the terrain. A
    /// tile that has streamed out and back is a new version, since its slot may be another
    /// tile's by then.
    pub(crate) fn tile_version(&self, x: u32, z: u32) -> u64 {
        self.versions.get(&(x, z)).copied().unwrap_or_default()
    }

    /// Records that a tile's heights have changed.
    fn bump_version(&mut self, x: u32, z: u32) {
        self.version += 1;
        self.versions.insert((x, z), self.version);
    }

    /// Every uploaded tile and the texture slot it sits in, in tile order (the map they come
    /// from has none, and the clipmap's dispatches should not depend on it).
    pub(crate) fn tile_slots(&self) -> Vec<crate::voxel::TileSlot> {
        let mut tiles: Vec<crate::voxel::TileSlot> = self
            .tiles
            .iter()
            .map(|(&tile, &(slot, _))| (tile, slot))
            .collect();
        tiles.sort_unstable();
        tiles
    }

    pub fn desc(&self) -> &TerrainDesc {
        &self.desc
    }

    /// The size, format and layer count of the texture array for a kind of layer texture.
    pub fn layer_array(&self, kind: TextureKind) -> (u32, u32, wgpu::TextureFormat, u32) {
        let texture = &self.layer_arrays[kind as usize];
        (
            texture.width(),
            texture.height(),
            texture.format(),
            texture.depth_or_array_layers(),
        )
    }
}

impl LodSource for GpuTerrain {
    fn bounds(&self, x: u32, z: u32) -> Option<&TileBounds> {
        self.tiles.get(&(x, z)).map(|(_, bounds)| bounds)
    }

    fn loaded(&self) -> Option<Vec<(u32, u32)>> {
        Some(self.tiles.keys().copied().collect())
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GridVertex {
    grid: [u32; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct TerrainInstance {
    node: [u32; 4],
    info: [u32; 4],
    /// Where vertices start morphing toward the next coarser grid, for the node's level and
    /// the two above it.
    morph_start: [f32; MORPH_STAGES],
    /// Where they finish.
    morph_end: [f32; MORPH_STAGES],
}

/// Levels a vertex can morph through: a fully morphed vertex goes on morphing with the next
/// coarser level, so it lands where that level's nodes put the same point.
const MORPH_STAGES: usize = 3;

/// One texel that nothing reads: the window beside it is zero.
pub(crate) fn no_ground_map(device: &wgpu::Device) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee no ground map"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct TerrainUniform {
    origin: [f32; 4],
    params: [f32; 4],
    camera: [f32; 4],
    material: [f32; 4],
    /// The surface-state window, the same four numbers the frame uniform carries
    /// ([`crate::surface_state`]). The terrain keeps its own copy because its shadow and
    /// motion passes bind a light's or a view's uniform at group 0 rather than the frame's,
    /// and all three have to put a vertex in the same place.
    surface: [f32; 4],
    layers: [TerrainLayerUniform; MAX_LAYERS],
    /// The ground map's window: its corner, and one over its size; zeros for none.
    ground: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct TerrainLayerUniform {
    look: [f32; 4],
    tiling: [f32; 4],
}

const GRID_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Uint32x3];
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![1 => Uint32x4, 2 => Uint32x4, 3 => Float32x3, 4 => Float32x3];

fn vertex_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    [
        wgpu::VertexBufferLayout {
            array_stride: size_of::<GridVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &GRID_ATTRIBUTES,
        },
        wgpu::VertexBufferLayout {
            array_stride: size_of::<TerrainInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        },
    ]
}

/// The node mesh: a `GRID` × `GRID` grid whose cells split along the same diagonal as
/// physics heightfields (from the −X+Z corner to the +X−Z corner), and a skirt along each side
/// whose lower vertices carry that side's bit.
fn grid_mesh() -> (Vec<GridVertex>, Vec<u32>) {
    let side = GRID + 1;
    let mut vertices = Vec::new();
    for z in 0..side {
        for x in 0..side {
            vertices.push(GridVertex { grid: [x, z, 0] });
        }
    }
    let index = |x: u32, z: u32| z * side + x;
    let mut indices = Vec::new();
    for z in 0..GRID {
        for x in 0..GRID {
            let (p00, p10, p01, p11) = (
                index(x, z),
                index(x, z + 1),
                index(x + 1, z),
                index(x + 1, z + 1),
            );
            indices.extend_from_slice(&[p00, p10, p01, p10, p11, p01]);
        }
    }
    // Sides: −X, +X, −Z, +Z.
    let edges: [&dyn Fn(u32) -> (u32, u32); 4] =
        [&|i| (0, i), &|i| (GRID, i), &|i| (i, 0), &|i| (i, GRID)];
    for (bit, edge) in edges.iter().enumerate() {
        let first = vertices.len() as u32;
        for i in 0..side {
            let (x, z) = edge(i);
            vertices.push(GridVertex {
                grid: [x, z, 1 << bit],
            });
        }
        for i in 0..GRID {
            let (a, b) = (edge(i), edge(i + 1));
            let (a, b) = (index(a.0, a.1), index(b.0, b.1));
            let (sa, sb) = (first + i, first + i + 1);
            indices.extend_from_slice(&[a, sa, b, b, sa, sb]);
        }
    }
    (vertices, indices)
}

/// Draw ranges of one terrain in the frame's instance buffer.
#[derive(Debug, Clone)]
pub(crate) struct TerrainDraw {
    pub terrain: ackee_core::Handle<GpuTerrain>,
    /// The forward (and pre-pass) instances.
    pub forward: std::ops::Range<u64>,
    /// Per shadow cascade.
    pub cascades: Vec<std::ops::Range<u64>>,
}

/// What a terrain's own resources are made with: the layout of its bind group and what every
/// terrain's group binds besides its own textures.
///
/// A copy is the assets half's (Phase 23, step 3): making a terrain and setting its textures
/// are uploads, and the frame half's [`TerrainGpu`] keeps the pipelines. Every handle here is
/// shared, so the copies are the same layout and the same buffers.
#[derive(Clone)]
pub(crate) struct TerrainFactory {
    pub layout: wgpu::BindGroupLayout,
    /// The global material parameters, bound into every terrain's group.
    parameters: wgpu::Buffer,
    /// The surface state ([`crate::surface_state`]), bound into every terrain's group for the
    /// vertex stage. The renderer's, and the same view for its whole life, which is what lets
    /// a terrain's bind group be built once and a tier be switched under it.
    surface_state: wgpu::TextureView,
    sampler: wgpu::Sampler,
    layer_sampler: wgpu::Sampler,
    /// What a terrain without a ground map binds in its place.
    no_ground: wgpu::TextureView,
}

/// The renderer's terrain state: layouts, pipelines, the node mesh and the frame's instances.
pub(crate) struct TerrainGpu {
    /// The layout and the shared bindings every terrain's group is made with.
    pub factory: TerrainFactory,
    /// Where the surface state's window sits, copied into every terrain's uniform.
    surface_window: [f32; 4],
    pipelines: Option<TerrainPipelines>,
    grid_vertices: wgpu::Buffer,
    grid_indices: wgpu::Buffer,
    index_count: u32,
    instances: wgpu::Buffer,
    instance_capacity: u64,
}

pub(crate) struct TerrainPipelines {
    forward: wgpu::RenderPipeline,
    /// The forward pipeline of a frame that tests against the pre-pass's depth
    /// (`Renderer::set_depth_reuse`): the same, writing no depth.
    forward_reuse: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    motion: wgpu::RenderPipeline,
}

/// The shaders and layouts terrain pipelines are built from.
pub(crate) struct TerrainPipelineInputs<'a> {
    pub forward_shader: &'a str,
    pub shadow_shader: &'a str,
    pub motion_shader: &'a str,
    pub frame_layout: &'a wgpu::BindGroupLayout,
    pub shadow_light_layout: &'a wgpu::BindGroupLayout,
    pub motion_view_layout: &'a wgpu::BindGroupLayout,
    pub hdr_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub velocity_format: wgpu::TextureFormat,
    pub depth_copy_format: wgpu::TextureFormat,
    /// The pre-pass's normal and roughness target.
    pub normal_format: wgpu::TextureFormat,
    /// The pre-pass scatter target's format: the fourth thing the pre-pass writes.
    pub scatter_format: wgpu::TextureFormat,
    pub cache: Option<&'a wgpu::PipelineCache>,
}

impl TerrainGpu {
    /// `compute` makes the terrain bind group visible to compute shaders as well, for the
    /// voxel clipmap's ground pass (the Full tier; the Downlevel tier has no compute at all,
    /// and its GL backend rejects the flag).
    pub fn new(
        device: &wgpu::Device,
        compute: bool,
        parameters: &wgpu::Buffer,
        surface_state: &wgpu::TextureView,
    ) -> Self {
        use wgpu::util::DeviceExt;
        let with_compute = |stages: wgpu::ShaderStages| {
            if compute {
                stages | wgpu::ShaderStages::COMPUTE
            } else {
                stages
            }
        };
        let texture = |binding, sample_type, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee terrain layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: with_compute(wgpu::ShaderStages::VERTEX_FRAGMENT),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(
                    1,
                    wgpu::TextureSampleType::Uint,
                    with_compute(wgpu::ShaderStages::VERTEX_FRAGMENT),
                ),
                texture(
                    2,
                    wgpu::TextureSampleType::Uint,
                    with_compute(wgpu::ShaderStages::FRAGMENT),
                ),
                texture(
                    3,
                    wgpu::TextureSampleType::Float { filterable: true },
                    with_compute(wgpu::ShaderStages::FRAGMENT),
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: with_compute(wgpu::ShaderStages::FRAGMENT),
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(
                    5,
                    wgpu::TextureSampleType::Float { filterable: true },
                    with_compute(wgpu::ShaderStages::FRAGMENT),
                ),
                texture(
                    6,
                    wgpu::TextureSampleType::Float { filterable: true },
                    with_compute(wgpu::ShaderStages::FRAGMENT),
                ),
                texture(
                    7,
                    wgpu::TextureSampleType::Float { filterable: true },
                    with_compute(wgpu::ShaderStages::FRAGMENT),
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: with_compute(wgpu::ShaderStages::FRAGMENT),
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The global material parameters, the same buffer the materials bind.
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: with_compute(wgpu::ShaderStages::FRAGMENT),
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The surface state ([`crate::surface_state`]), for the **vertex** stage
                // alone: what has been trodden into the snow, which is what lowers a vertex.
                // The fragment stage reads the same texture through the frame group, so
                // declaring it here to the vertex stage costs the Downlevel tier's sixteen
                // fragment textures nothing -- and the vertex stage, which until the
                // blendshape path had none at all, has the room.
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                // The ground map over the whole terrain.
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee terrain sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // Like the material sampler; wgpu lowers the anisotropy where it isn't supported.
        let layer_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee terrain layer sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let (vertices, indices) = grid_mesh();
        let grid_vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee terrain grid vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let grid_indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee terrain grid indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let instance_capacity = 256;
        Self {
            factory: TerrainFactory {
                layout,
                parameters: parameters.clone(),
                surface_state: surface_state.clone(),
                no_ground: no_ground_map(device),
                sampler,
                layer_sampler,
            },
            surface_window: [0.0; 4],
            pipelines: None,
            grid_vertices,
            grid_indices,
            index_count: indices.len() as u32,
            instances: create_instance_buffer(device, instance_capacity),
            instance_capacity,
        }
    }

    /// Uses pipelines from [`Self::build_pipelines`].
    /// Where the surface-state window sits, for the uniforms the next frame writes.
    pub fn set_surface_window(&mut self, window: [f32; 4]) {
        self.surface_window = window;
    }

    pub fn set_pipelines(&mut self, pipelines: TerrainPipelines) {
        self.pipelines = Some(pipelines);
    }

    /// Builds the pipelines (again after a shader reload or tier change).
    pub fn build_pipelines(
        &self,
        device: &wgpu::Device,
        inputs: &TerrainPipelineInputs<'_>,
    ) -> TerrainPipelines {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let forward_shader = module("ackee terrain shader", inputs.forward_shader);
        let shadow_shader = module("ackee terrain shadow shader", inputs.shadow_shader);
        let motion_shader = module("ackee terrain motion shader", inputs.motion_shader);
        let pipeline_layout = |label, first: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(first), Some(&self.factory.layout)],
                immediate_size: 0,
            })
        };
        let buffers = vertex_layouts().map(Some);
        let depth = |bias| wgpu::DepthStencilState {
            format: inputs.depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias,
        };
        // Skirts face either way, and terrain may be seen from below through holes.
        let primitive = wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        };
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let forward_layout = pipeline_layout("ackee terrain layout", inputs.frame_layout);
        let forward = |reuse: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee terrain pipeline"),
                layout: Some(&forward_layout),
                vertex: wgpu::VertexState {
                    module: &forward_shader,
                    entry_point: Some("vs_terrain"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive,
                depth_stencil: Some(match reuse {
                    true => wgpu::DepthStencilState {
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        ..depth(Default::default())
                    },
                    false => depth(Default::default()),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &forward_shader,
                    entry_point: Some("fs_terrain"),
                    compilation_options: Default::default(),
                    targets: &[target(inputs.hdr_format)],
                }),
                multiview_mask: None,
                cache: inputs.cache,
            })
        };
        let shadow_layout =
            pipeline_layout("ackee terrain shadow layout", inputs.shadow_light_layout);
        let shadow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee terrain shadow pipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shadow_shader,
                entry_point: Some("vs_terrain_shadow"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive,
            depth_stencil: Some(depth(wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            })),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shadow_shader,
                entry_point: Some("fs_terrain_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: inputs.cache,
        });
        let motion_layout =
            pipeline_layout("ackee terrain motion layout", inputs.motion_view_layout);
        let motion = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee terrain motion pipeline"),
            layout: Some(&motion_layout),
            vertex: wgpu::VertexState {
                module: &motion_shader,
                entry_point: Some("vs_terrain_motion"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive,
            depth_stencil: Some(depth(Default::default())),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &motion_shader,
                entry_point: Some("fs_terrain_motion"),
                compilation_options: Default::default(),
                targets: &[
                    target(inputs.velocity_format),
                    target(inputs.depth_copy_format),
                    target(inputs.normal_format),
                    target(inputs.scatter_format),
                ],
            }),
            multiview_mask: None,
            cache: inputs.cache,
        });
        TerrainPipelines {
            forward: forward(false),
            forward_reuse: forward(true),
            shadow,
            motion,
        }
    }
}

impl TerrainFactory {
    /// A terrain with empty slots and untextured layers.
    pub fn create(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        desc: &TerrainDesc,
    ) -> GpuTerrain {
        // Arrays keep at least two layers: GL can't bind a single-layer texture as an array.
        let tiles = desc.tiles.0 * desc.tiles.1;
        let most = MAX_TERRAIN_SLOTS.min(device.limits().max_texture_array_layers / 2);
        let slots = desc.slots.clamp(2, most).min(tiles.max(2));
        let array = |label, size: u32, layers: u32, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let heights = array(
            "ackee terrain heights",
            VERTEX_RESOLUTION,
            array_layers(slots),
            HEIGHT_FORMAT,
        );
        let holes = array(
            "ackee terrain holes",
            CELL_RESOLUTION,
            array_layers(slots),
            HOLE_FORMAT,
        );
        let splat = array(
            "ackee terrain splat",
            VERTEX_RESOLUTION,
            array_layers(slots * 2),
            SPLAT_FORMAT,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee terrain uniform"),
            size: size_of::<TerrainUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layers = layer_count(desc);
        let layer_arrays = TextureKind::ALL.map(|kind| {
            let (array, _) = LayerArray::build(kind, &[], layers, false);
            array.upload(device, queue)
        });
        let bind_group = self.bind_group(
            device,
            &uniform,
            [&heights, &holes, &splat],
            &layer_arrays,
            None,
        );
        GpuTerrain {
            desc: TerrainDesc {
                slots,
                ..desc.clone()
            },
            heights,
            holes,
            splat,
            layer_arrays,
            uniform,
            bind_group,
            ground: None,
            tiles: HashMap::new(),
            free: (0..slots).rev().collect(),
            versions: HashMap::new(),
            version: 0,
        }
    }

    /// Replaces a terrain's layer textures (one entry per layer; missing entries and kinds
    /// are untextured). `compressed` keeps block-compressed cooked textures compressed.
    /// Returns the textures that couldn't join their array.
    pub fn set_textures(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrain: &mut GpuTerrain,
        textures: &[TerrainLayerTextures<'_>],
        compressed: bool,
    ) -> Vec<TerrainTextureMisfit> {
        let layers = layer_count(&terrain.desc);
        let mut misfits = Vec::new();
        terrain.layer_arrays = TextureKind::ALL.map(|kind| {
            let of_kind: Vec<Option<&TextureData>> =
                textures.iter().map(|layer| layer.get(kind)).collect();
            let (array, kind_misfits) = LayerArray::build(kind, &of_kind, layers, compressed);
            misfits.extend(kind_misfits);
            array.upload(device, queue)
        });
        terrain.bind_group = self.bind_group(
            device,
            &terrain.uniform,
            [&terrain.heights, &terrain.holes, &terrain.splat],
            &terrain.layer_arrays,
            terrain.ground.as_ref(),
        );
        misfits
    }

    /// Lays a map over the whole terrain: rgb the colour the layers are multiplied by, half
    /// leaving them as they are, and alpha how much of the sky, and past the shadow cascades of
    /// the sun, the ground sees. `None` takes it off.
    pub fn set_ground_map(
        &self,
        device: &wgpu::Device,
        terrain: &mut GpuTerrain,
        map: Option<wgpu::TextureView>,
    ) {
        terrain.ground = map;
        terrain.bind_group = self.bind_group(
            device,
            &terrain.uniform,
            [&terrain.heights, &terrain.holes, &terrain.splat],
            &terrain.layer_arrays,
            terrain.ground.as_ref(),
        );
    }

    fn bind_group(
        &self,
        device: &wgpu::Device,
        uniform: &wgpu::Buffer,
        [heights, holes, splat]: [&wgpu::Texture; 3],
        layer_arrays: &[wgpu::Texture; 3],
        ground: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        let view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let [albedo, normal, orm] = layer_arrays.each_ref().map(view);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee terrain bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view(heights)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view(holes)),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view(splat)),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&albedo),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&normal),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&orm),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.layer_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: self.parameters.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&self.surface_state),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(ground.unwrap_or(&self.no_ground)),
                },
            ],
        })
    }
}

impl TerrainGpu {
    /// Selects every terrain's nodes for the camera and the cascades, writes the instances and
    /// uniforms, and returns the draw ranges.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrains: &crate::shared_pool::PoolSnapshot<GpuTerrain>,
        (placed, scalability): (
            &[(Vec3, ackee_core::Handle<GpuTerrain>)],
            &crate::Scalability,
        ),
        (camera, camera_view_proj): (Vec3, &Mat4),
        cascades: &[Mat4],
    ) -> (Vec<TerrainDraw>, u32, u32) {
        let mut instances: Vec<TerrainInstance> = Vec::new();
        let mut draws = Vec::new();
        let (mut forward_nodes, mut shadow_nodes) = (0, 0);
        let mut nodes = Vec::new();
        for &(origin, handle) in placed {
            let Some(terrain) = terrains.get(handle) else {
                continue;
            };
            let layout = terrain.desc.layout();
            let detail = scalability.terrain_detail(terrain.desc.detail);
            let ranges = LodRanges::for_layout(&layout, detail);
            let local_camera = camera - origin;
            let model = Mat4::from_translation(origin);
            let mut add = |ranges: &LodRanges, view_proj: &Mat4, instances: &mut Vec<_>| {
                let frustum = Frustum::new(view_proj);
                nodes.clear();
                ackee_terrain::lod::select(
                    &layout,
                    terrain,
                    local_camera,
                    ranges,
                    &mut |min, max| frustum.intersects(&model, &Aabb { min, max }),
                    &mut nodes,
                );
                let start = instances.len() as u64;
                instances.extend(nodes.iter().map(|node| instance(terrain, ranges, node)));
                start..instances.len() as u64
            };
            let forward = add(&ranges, camera_view_proj, &mut instances);
            forward_nodes += (forward.end - forward.start) as u32;
            let shadow_ranges = LodRanges::for_layout(&layout, detail * SHADOW_DETAIL_SCALE);
            let cascades: Vec<_> = cascades
                .iter()
                .map(|view_proj| add(&shadow_ranges, view_proj, &mut instances))
                .collect();
            shadow_nodes += cascades
                .iter()
                .map(|r| (r.end - r.start) as u32)
                .sum::<u32>();
            // Where the nodes' tiles are counted from. A far or a large terrain (Phase 55b)
            // counts them from the lowest tile any node drawn this frame is on, whose corner is
            // worked out in `f64`: the shader then adds only a few tiles to a corner near the
            // camera, rather than thousands of kilometres to a corner far from it.
            let base = placement_base(&layout, origin, &instances[forward.start as usize..]);
            if base != (0, 0) {
                for instance in &mut instances[forward.start as usize..] {
                    instance.node[0] -= base.0;
                    instance.node[1] -= base.1;
                }
            }
            // Exactly `origin + tile_min(0, 0)` for a terrain placed as it always was.
            let corner = layout.tile_corner_in(origin, base.0, base.1);
            let default_look = TerrainLayerLook::default();
            let layers = std::array::from_fn(|i| {
                let look = terrain.desc.layers.get(i).unwrap_or(&default_look);
                let [r, g, b] = look.albedo;
                TerrainLayerUniform {
                    look: [r, g, b, look.roughness],
                    tiling: [
                        1.0 / look.size.max(1e-3),
                        look.normal_scale,
                        // Bit-cast: the parameter codes are integers riding in a float
                        // uniform, as the two spare tiling slots always were.
                        f32::from_bits(crate::parameters::slot_code(look.albedo_parameter)),
                        f32::from_bits(crate::parameters::slot_code(look.roughness_parameter)),
                    ],
                }
            });
            let uniform = TerrainUniform {
                origin: [corner.x, corner.z, origin.y, layout.tile_size()],
                params: [
                    layout.height_scale,
                    layout.cell_size(),
                    layout.cell_size(),
                    terrain.desc.layers.len().clamp(1, MAX_LAYERS) as f32,
                ],
                camera: camera
                    .extend(terrain.desc.specular.clamp(0.0, 1.0))
                    .to_array(),
                material: [
                    terrain.desc.height_blend.clamp(1e-3, 1.0),
                    terrain.desc.macro_variation.clamp(0.0, 1.0),
                    ranges.ranges[0],
                    terrain.desc.far_scale.max(0.0),
                ],
                surface: self.surface_window,
                layers,
                ground: match &terrain.ground {
                    Some(_) => {
                        let whole = layout.tile_corner_in(origin, 0, 0);
                        let size = layout.tile_size();
                        [
                            whole.x,
                            whole.z,
                            1.0 / (size * terrain.desc.tiles.0 as f32).max(1e-3),
                            1.0 / (size * terrain.desc.tiles.1 as f32).max(1e-3),
                        ]
                    }
                    None => [0.0; 4],
                },
            };
            queue.write_buffer(&terrain.uniform, 0, bytemuck::bytes_of(&uniform));
            draws.push(TerrainDraw {
                terrain: handle,
                forward,
                cascades,
            });
        }
        if !instances.is_empty() {
            let needed = instances.len() as u64;
            if needed > self.instance_capacity {
                self.instance_capacity = needed.next_power_of_two();
                self.instances = create_instance_buffer(device, self.instance_capacity);
            }
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        }
        (draws, forward_nodes, shadow_nodes)
    }

    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        terrain: &GpuTerrain,
        range: &std::ops::Range<u64>,
    ) {
        if range.is_empty() {
            return;
        }
        let stride = size_of::<TerrainInstance>() as u64;
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &terrain.bind_group, &[]);
        pass.set_vertex_buffer(0, self.grid_vertices.slice(..));
        pass.set_vertex_buffer(
            1,
            self.instances
                .slice(range.start * stride..range.end * stride),
        );
        pass.set_index_buffer(self.grid_indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..(range.end - range.start) as u32);
    }

    /// Draws the terrains into the forward pass (the frame bind group is set by the caller at
    /// group 0 before each terrain).
    /// Draws the terrain into the forward pass; with `reuse`, tested against the pre-pass's
    /// depth (`Renderer::set_depth_reuse`).
    pub fn draw_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        terrains: &crate::shared_pool::PoolSnapshot<GpuTerrain>,
        draws: &[TerrainDraw],
        reuse: bool,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        let pipeline = match reuse {
            true => &pipelines.forward_reuse,
            false => &pipelines.forward,
        };
        for draw in draws {
            if let Some(terrain) = terrains.get(draw.terrain) {
                pass.set_bind_group(0, frame, &[]);
                self.draw(pass, pipeline, terrain, &draw.forward);
            }
        }
    }

    pub fn draw_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        light: (&wgpu::BindGroup, u32),
        terrains: &crate::shared_pool::PoolSnapshot<GpuTerrain>,
        draws: &[TerrainDraw],
        cascade: usize,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in draws {
            if let (Some(terrain), Some(range)) =
                (terrains.get(draw.terrain), draw.cascades.get(cascade))
            {
                pass.set_bind_group(0, light.0, &[light.1]);
                self.draw(pass, &pipelines.shadow, terrain, range);
            }
        }
    }

    pub fn draw_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view: &wgpu::BindGroup,
        terrains: &crate::shared_pool::PoolSnapshot<GpuTerrain>,
        draws: &[TerrainDraw],
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in draws {
            if let Some(terrain) = terrains.get(draw.terrain) {
                pass.set_bind_group(0, view, &[]);
                self.draw(pass, &pipelines.motion, terrain, &draw.forward);
            }
        }
    }
}

/// Whether a terrain is placed in `f64` (Phase 55b): large, or far from the world origin.
fn far_placement(layout: &TerrainLayout, origin: Vec3) -> bool {
    layout.is_large() || origin.x.abs().max(origin.z.abs()) > ackee_terrain::PRECISE_BEYOND
}

/// The tile a terrain's drawn nodes are counted from: `(0, 0)` for a terrain placed as it
/// always was, and for a far or a large one (Phase 55b) the lowest column and row any of this
/// frame's `instances` is on, so every node's tile stays a small count from a corner near the
/// camera.
fn placement_base(
    layout: &TerrainLayout,
    origin: Vec3,
    instances: &[TerrainInstance],
) -> (u32, u32) {
    if !far_placement(layout, origin) || instances.is_empty() {
        return (0, 0);
    }
    let x = instances.iter().map(|i| i.node[0]).min().unwrap_or(0);
    let z = instances.iter().map(|i| i.node[1]).min().unwrap_or(0);
    (x, z)
}

/// Where the terrain shader puts a node's grid sample on the ground, `x` and `z`, as its
/// `terrain_point` does in `f32` before morphing: the uniform's corner plus the node's tile
/// (counted from `placement_base`) times the tile size plus the sample times the cell size.
/// What the placement tests hold the far terrain's vertices to.
pub fn shader_sample_xz(
    corner: [f32; 2],
    tile_size: f32,
    cell_size: f32,
    tile: (u32, u32),
    sample: (u32, u32),
) -> [f32; 2] {
    let tile_min = [
        corner[0] + tile.0 as f32 * tile_size,
        corner[1] + tile.1 as f32 * tile_size,
    ];
    [
        tile_min[0] + sample.0 as f32 * cell_size,
        tile_min[1] + sample.1 as f32 * cell_size,
    ]
}

fn instance(terrain: &GpuTerrain, ranges: &LodRanges, node: &SelectedNode) -> TerrainInstance {
    let (slot, _) = terrain.tiles[&node.tile];
    let (width, depth) = terrain.desc.tiles;
    let size = GRID << node.level;
    // Skirts only where the node meets another tile, not along the terrain's outer edge.
    let mut skirts = 0;
    if node.cell.0 == 0 && node.tile.0 > 0 {
        skirts |= 1;
    }
    if node.cell.0 + size == CELL_RESOLUTION && node.tile.0 + 1 < width {
        skirts |= 2;
    }
    if node.cell.1 == 0 && node.tile.1 > 0 {
        skirts |= 4;
    }
    if node.cell.1 + size == CELL_RESOLUTION && node.tile.1 + 1 < depth {
        skirts |= 8;
    }
    let mut morph_start = [0.0; MORPH_STAGES];
    let mut morph_end = [0.0; MORPH_STAGES];
    for stage in 0..MORPH_STAGES {
        // The root level never morphs.
        let level = (node.level + stage as u32).min(ackee_terrain::lod::ROOT_LEVEL);
        (morph_start[stage], morph_end[stage]) = ranges.morph(level);
    }
    TerrainInstance {
        node: [node.tile.0, node.tile.1, node.cell.0, node.cell.1],
        info: [node.level, slot, skirts, 0],
        morph_start,
        morph_end,
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee terrain instances"),
        size: capacity * size_of::<TerrainInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Layers in a terrain's texture arrays: one per splat layer, at least two (see
/// [`TerrainGpu::create`]) and never a count [`array_layers`] rejects.
fn layer_count(desc: &TerrainDesc) -> usize {
    array_layers(desc.layers.len().clamp(2, MAX_LAYERS) as u32) as usize
}

/// The layers to give a square texture array, so wgpu's GL backend doesn't take it for a cube
/// map.
///
/// When the GLES backend creates a texture it has only the descriptor to go on, and a square
/// 2D texture with a multiple of six layers is cube compatible, so it makes a cube map array.
/// The 2D array view the shader then asks for binds the wrong target, wgpu-hal logs that its
/// heuristics assumed a cube array, and the terrain doesn't draw at all. One layer more than
/// asked for costs that layer's memory and keeps every array a plain 2D array on every
/// backend.
fn array_layers(layers: u32) -> u32 {
    match layers.is_multiple_of(6) {
        true => layers + 1,
        false => layers,
    }
}

/// A texture array's contents, built on the CPU.
#[derive(Debug, PartialEq)]
struct LayerArray {
    kind: TextureKind,
    width: u32,
    height: u32,
    mips: u32,
    layers: u32,
    encoding: TextureEncoding,
    /// Layer by layer, each layer's mip levels largest first.
    bytes: Vec<u8>,
}

/// How the renderer stores each kind of layer texture.
trait LayerTextureKind: Copy {
    fn color_space(self) -> ColorSpace;
    fn usage(self) -> TextureUsage;
    fn compressed_encoding(self) -> TextureEncoding;
    fn plain_texel(self) -> [u8; 4];
}

impl LayerTextureKind for TextureKind {
    fn color_space(self) -> ColorSpace {
        match self {
            TextureKind::Albedo => ColorSpace::Srgb,
            TextureKind::Normal | TextureKind::Orm => ColorSpace::Linear,
        }
    }

    fn usage(self) -> TextureUsage {
        TextureUsage {
            color: self == TextureKind::Albedo,
            normal: self == TextureKind::Normal,
            data: self == TextureKind::Orm,
            sprite: false,
            mask: false,
        }
    }

    /// The encoding a cooked texture of this kind has when it is compressed.
    fn compressed_encoding(self) -> TextureEncoding {
        match self {
            TextureKind::Normal => TextureEncoding::Bc5,
            TextureKind::Albedo | TextureKind::Orm => TextureEncoding::Bc7,
        }
    }

    /// The texel of a layer without a texture of this kind: white albedo at full height, a
    /// flat normal, and no occlusion, full roughness and no metal.
    fn plain_texel(self) -> [u8; 4] {
        match self {
            TextureKind::Albedo => [255, 255, 255, 255],
            TextureKind::Normal => [128, 128, 255, 255],
            TextureKind::Orm => [255, 255, 0, 255],
        }
    }
}

/// Size of plain arrays (no layer has a texture of the kind).
const PLAIN_SIZE: u32 = 4;

impl LayerArray {
    /// Builds the array for `layers` layers from each layer's texture of `kind` (missing
    /// entries are plain). Textures that can't join are left out and returned.
    fn build(
        kind: TextureKind,
        textures: &[Option<&TextureData>],
        layers: usize,
        compressed: bool,
    ) -> (Self, Vec<TerrainTextureMisfit>) {
        // A layer is a slice of an array that is resident whole, so a streamed texture has its
        // levels read here (Phase 28i); one that cannot be read is drawn plain.
        let resolved: Vec<Option<std::borrow::Cow<'_, TextureData>>> = textures
            .iter()
            .map(|texture| {
                texture.and_then(|texture| {
                    texture
                        .resolved()
                        .inspect_err(|error| {
                            tracing::warn!(%error, "cannot read a terrain layer's texture");
                        })
                        .ok()
                })
            })
            .collect();
        let textures: Vec<Option<&TextureData>> =
            resolved.iter().map(|texture| texture.as_deref()).collect();
        let given: Vec<(usize, &TextureData)> = textures
            .iter()
            .take(layers)
            .enumerate()
            .filter_map(|(layer, texture)| texture.map(|texture| (layer, texture)))
            .collect();
        let sizes: Vec<(u32, u32)> = given
            .iter()
            .map(|(_, texture)| (texture.width(), texture.height()))
            .collect();
        let (width, height) = array_size(&sizes).unwrap_or((PLAIN_SIZE, PLAIN_SIZE));
        let mut misfits = Vec::new();
        let mut fitting: Vec<Option<(&TextureData, usize)>> = vec![None; layers];
        for ((layer, texture), size) in given.into_iter().zip(sizes) {
            match mip_offset(size, (width, height)) {
                Some(offset) => fitting[layer] = Some((texture, offset)),
                None => misfits.push(TerrainTextureMisfit {
                    layer,
                    kind,
                    size,
                    array_size: (width, height),
                }),
            }
        }
        let mips = mip_level_count(width, height);
        let target = kind.compressed_encoding();
        let blocks = width.is_multiple_of(4) && height.is_multiple_of(4);
        let any = fitting.iter().any(Option::is_some);
        let all_compressed = fitting.iter().flatten().all(|(texture, _)| {
            matches!(texture, TextureData::Cooked(cooked) if cooked.encoding == target)
        });
        let encoding = if compressed && blocks && any && all_compressed {
            target
        } else {
            TextureEncoding::Rgba8
        };
        let plain = plain_levels(kind, encoding, (width, height), mips);
        let mut bytes = Vec::new();
        for layer in fitting {
            match layer {
                // Resolved above: a streamed texture is never in `fitting`.
                None | Some((TextureData::Streamed(_), _)) => bytes.extend_from_slice(&plain),
                Some((TextureData::Cooked(cooked), offset)) if cooked.encoding == encoding => {
                    for level in &cooked.levels[offset..offset + mips as usize] {
                        bytes.extend_from_slice(level);
                    }
                }
                Some((TextureData::Cooked(cooked), offset)) => {
                    for level in offset..offset + mips as usize {
                        bytes.extend_from_slice(&cooked.decode_level(level).rgba8);
                    }
                }
                Some((TextureData::Image(image), offset)) => {
                    let mut level = image.clone();
                    for _ in 0..offset {
                        level = level.downsample(kind.color_space());
                    }
                    for mip in level.mip_chain(kind.color_space()) {
                        bytes.extend_from_slice(&mip.rgba8);
                    }
                }
            }
        }
        let array = Self {
            kind,
            width,
            height,
            mips,
            layers: layers as u32,
            encoding,
            bytes,
        };
        (array, misfits)
    }

    fn format(&self) -> wgpu::TextureFormat {
        use wgpu::TextureFormat as F;
        match (self.encoding, self.kind) {
            (TextureEncoding::Rgba8, TextureKind::Albedo) => F::Rgba8UnormSrgb,
            (TextureEncoding::Rgba8, _) => F::Rgba8Unorm,
            (TextureEncoding::Bc7, TextureKind::Albedo) => F::Bc7RgbaUnormSrgb,
            (TextureEncoding::Bc7, _) => F::Bc7RgbaUnorm,
            (TextureEncoding::Bc5, _) => F::Bc5RgUnorm,
            // An array is built in its kind's own encoding or RGBA8, so these never occur;
            // they are here because a cooked texture can have them.
            (TextureEncoding::Bc6h, _) => F::Bc6hRgbUfloat,
            (TextureEncoding::Rgba16f, _) => F::Rgba16Float,
            (TextureEncoding::Bc1, TextureKind::Albedo) => F::Bc1RgbaUnormSrgb,
            (TextureEncoding::Bc1, _) => F::Bc1RgbaUnorm,
            (TextureEncoding::Bc4, _) => F::Bc4RUnorm,
            (TextureEncoding::Astc4x4, TextureKind::Albedo) => F::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::UnormSrgb,
            },
            (TextureEncoding::Astc4x4, _) => F::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::Unorm,
            },
            (TextureEncoding::Astc8x8, TextureKind::Albedo) => F::Astc {
                block: wgpu::AstcBlock::B8x8,
                channel: wgpu::AstcChannel::UnormSrgb,
            },
            (TextureEncoding::Astc8x8, _) => F::Astc {
                block: wgpu::AstcBlock::B8x8,
                channel: wgpu::AstcChannel::Unorm,
            },
        }
    }

    fn upload(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Texture {
        use wgpu::util::DeviceExt;
        device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(match self.kind {
                    TextureKind::Albedo => "ackee terrain albedo",
                    TextureKind::Normal => "ackee terrain normals",
                    TextureKind::Orm => "ackee terrain orm",
                }),
                size: wgpu::Extent3d {
                    width: self.width,
                    height: self.height,
                    depth_or_array_layers: self.layers,
                },
                mip_level_count: self.mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &self.bytes,
        )
    }
}

/// Every mip level of a plain layer, largest first.
fn plain_levels(
    kind: TextureKind,
    encoding: TextureEncoding,
    size: (u32, u32),
    mips: u32,
) -> Vec<u8> {
    let texel = kind.plain_texel();
    // A uniform image compresses to the same block everywhere: encode one and repeat it.
    let block = (encoding != TextureEncoding::Rgba8).then(|| {
        let image = ImageData {
            width: 4,
            height: 4,
            rgba8: texel.repeat(16),
        };
        CookedTexture::cook(&image, kind.usage(), true).levels[0].clone()
    });
    let mut bytes = Vec::new();
    for level in 0..mips as usize {
        let (width, height) = mip_size(size, level);
        match &block {
            None => bytes.extend(texel.repeat((width * height) as usize)),
            Some(block) => {
                let blocks = encoding.level_bytes(width, height) / block.len();
                bytes.extend(block.repeat(blocks));
            }
        }
    }
    bytes
}

/// Uploads a tile into a free slot (or its existing one). False when every slot is taken.
///
/// The slot may have held another tile a frame is still drawing, so the texels wait for the
/// frame ([`GpuWrites`](crate::asset_changes::GpuWrites)).
pub(crate) fn upload_tile(
    writes: &mut crate::asset_changes::GpuWrites,
    terrain: &mut GpuTerrain,
    x: u32,
    z: u32,
    tile: &TileData,
) -> bool {
    let slot = match terrain.tiles.get(&(x, z)) {
        Some((slot, _)) => *slot,
        None => match terrain.free.pop() {
            Some(slot) => slot,
            None => return false,
        },
    };
    let mut write =
        |texture: &wgpu::Texture, layer: u32, size: u32, bytes: &[u8], per_texel: u32| {
            writes.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * per_texel),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        };
    let heights: Vec<u8> = tile
        .heights()
        .iter()
        .flat_map(|h| h.to_le_bytes())
        .collect();
    write(&terrain.heights, slot, VERTEX_RESOLUTION, &heights, 2);
    let holes: Vec<u8> = (0..CELL_RESOLUTION * CELL_RESOLUTION)
        .map(|i| u8::from(tile.hole_bits()[(i / 8) as usize] & (1 << (i % 8)) != 0))
        .collect();
    write(&terrain.holes, slot, CELL_RESOLUTION, &holes, 1);
    for map in 0..2 {
        write(
            &terrain.splat,
            slot * 2 + map as u32,
            VERTEX_RESOLUTION,
            tile.splat_map(map),
            4,
        );
    }
    terrain.tiles.insert((x, z), (slot, TileBounds::new(tile)));
    terrain.bump_version(x, z);
    true
}

/// Writes the part of an uploaded tile inside `rect` again (an editor's brush dab): heights and
/// splat weights of its vertices and holes of its cells. False when the tile isn't uploaded.
/// The texels wait for the frame, as [`upload_tile`]'s do.
pub(crate) fn update_tile_region(
    writes: &mut crate::asset_changes::GpuWrites,
    terrain: &mut GpuTerrain,
    x: u32,
    z: u32,
    tile: &TileData,
    rect: ackee_terrain::TileRect,
) -> bool {
    let Some((slot, bounds)) = terrain.tiles.get_mut(&(x, z)) else {
        return false;
    };
    let slot = *slot;
    let mut write = |texture: &wgpu::Texture,
                     layer: u32,
                     rect: ackee_terrain::TileRect,
                     bytes: &[u8],
                     per_texel: u32| {
        if rect.is_empty() {
            return;
        }
        writes.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.column,
                    y: rect.row,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(rect.width * per_texel),
                rows_per_image: Some(rect.height),
            },
            wgpu::Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            },
        );
    };
    let vertices = |rect: ackee_terrain::TileRect| {
        (rect.row..rect.row + rect.height)
            .flat_map(move |row| (rect.column..rect.column + rect.width).map(move |c| (c, row)))
    };
    let heights: Vec<u8> = vertices(rect)
        .flat_map(|(c, r)| tile.height(c, r).to_le_bytes())
        .collect();
    write(&terrain.heights, slot, rect, &heights, 2);
    let cells = rect.cells();
    let holes: Vec<u8> = vertices(cells)
        .map(|(c, r)| u8::from(tile.is_hole(c, r)))
        .collect();
    write(&terrain.holes, slot, cells, &holes, 1);
    for map in 0..2 {
        let splat: Vec<u8> = vertices(rect)
            .flat_map(|(c, r)| {
                let weights = tile.splat(c, r);
                let start = map * 4;
                [
                    weights[start],
                    weights[start + 1],
                    weights[start + 2],
                    weights[start + 3],
                ]
            })
            .collect();
        write(&terrain.splat, slot * 2 + map as u32, rect, &splat, 4);
    }
    *bounds = TileBounds::new(tile);
    terrain.bump_version(x, z);
    true
}

/// Frees a tile's slot. False when the tile wasn't uploaded.
pub(crate) fn remove_tile(terrain: &mut GpuTerrain, x: u32, z: u32) -> bool {
    match terrain.tiles.remove(&(x, z)) {
        Some((slot, _)) => {
            terrain.free.push(slot);
            // The slot is another tile's now, so anything built from this one is stale.
            terrain.bump_version(x, z);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The terrain's texture arrays must never look cube compatible to wgpu's GL backend,
    /// which would bind them as cube map arrays and leave the terrain undrawn. The island
    /// sample's 24 tile slots (and the 48 splat layers that follow) are exactly that case.
    #[test]
    fn texture_arrays_never_have_a_cube_compatible_layer_count() {
        for layers in 1..200u32 {
            let given = array_layers(layers);
            assert!(given >= layers, "{layers} layers became {given}");
            assert!(
                !given.is_multiple_of(6),
                "{layers} layers became {given}, which wgpu takes for a cube map"
            );
        }
        assert_eq!(array_layers(24), 25);
        assert_eq!(array_layers(48), 49);
        // Counts that are already fine are left alone, so nothing else changes size.
        assert_eq!(array_layers(4), 4);
        assert_eq!(array_layers(64), 64);
    }

    /// Phase 55b: a far terrain's nodes are counted from a tile near the camera, whose corner
    /// is worked out in `f64`, so the shader's `f32` sums land its vertices to the millimetre;
    /// counted from the terrain's own corner 977 km away, as before, they land centimetres off.
    #[test]
    fn a_far_terrain_places_its_vertices_to_the_millimetre() {
        let layout = TerrainLayout {
            tiles: (8192, 8192),
            world_size: 8192.0 * 250.3,
            height_scale: 100.0,
        };
        let origin = Vec3::new(-977_171.0, 0.0, -977_168.0);
        let node = |x: u32, z: u32, c: u32, r: u32| TerrainInstance {
            node: [x, z, c, r],
            info: [0; 4],
            morph_start: [0.0; MORPH_STAGES],
            morph_end: [0.0; MORPH_STAGES],
        };
        let instances = [
            node(8001, 8000, 64, 128),
            node(8000, 8001, 200, 8),
            node(8002, 8002, 255, 255),
        ];
        let base = placement_base(&layout, origin, &instances);
        assert_eq!(base, (8000, 8000));
        let corner = layout.tile_corner_in(origin, base.0, base.1);
        let (size, cell) = (layout.tile_size(), layout.cell_size());
        let [width, depth] = layout.extent();
        let (mut worst_new, mut worst_old) = (0.0f64, 0.0f64);
        for i in &instances {
            let sample = (i.node[2], i.node[3]);
            let placed = shader_sample_xz(
                [corner.x, corner.z],
                size,
                cell,
                (i.node[0] - base.0, i.node[1] - base.1),
                sample,
            );
            let min = layout.tile_min_f64(i.node[0], i.node[1]);
            let exact = [
                f64::from(origin.x) + min[0] + f64::from(sample.0) * f64::from(cell),
                f64::from(origin.z) + min[1] + f64::from(sample.1) * f64::from(cell),
            ];
            let old = shader_sample_xz(
                [origin.x - width / 2.0, origin.z - depth / 2.0],
                size,
                cell,
                (i.node[0], i.node[1]),
                sample,
            );
            for axis in 0..2 {
                worst_new = worst_new.max((f64::from(placed[axis]) - exact[axis]).abs());
                worst_old = worst_old.max((f64::from(old[axis]) - exact[axis]).abs());
            }
        }
        assert!(worst_new < 1e-3, "{worst_new}");
        assert!(worst_old > 1e-2, "counted from the far corner: {worst_old}");

        // A terrain placed as it always was keeps its count from (0, 0) and its corner.
        let small = TerrainLayout {
            tiles: (4, 4),
            world_size: 1000.0,
            height_scale: 50.0,
        };
        let near = Vec3::new(10.0, 2.0, -3.0);
        assert_eq!(placement_base(&small, near, &instances), (0, 0));
        let [min_x, min_z] = small.tile_min(0, 0);
        assert_eq!(
            small.tile_corner_in(near, 0, 0),
            Vec3::new(near.x + min_x, near.y, near.z + min_z)
        );
    }

    #[test]
    fn the_grid_splits_cells_like_physics_and_has_skirts() {
        let (vertices, indices) = grid_mesh();
        let side = (GRID + 1) as usize;
        assert_eq!(vertices.len(), side * side + 4 * side);
        assert_eq!(indices.len(), (GRID * GRID * 6 + 4 * GRID * 6) as usize);
        let at = |i: u32| vertices[i as usize].grid;
        // The first cell's triangles share the diagonal from (0, 1) to (1, 0).
        assert_eq!(
            [at(indices[0]), at(indices[1]), at(indices[2])],
            [[0, 0, 0], [0, 1, 0], [1, 0, 0]]
        );
        assert_eq!(
            [at(indices[3]), at(indices[4]), at(indices[5])],
            [[0, 1, 0], [1, 1, 0], [1, 0, 0]]
        );
        // Skirt vertices repeat an edge position with their side's bit.
        let skirts: Vec<[u32; 3]> = vertices[side * side..].iter().map(|v| v.grid).collect();
        assert_eq!(skirts[0], [0, 0, 1]);
        assert_eq!(skirts[side], [GRID, 0, 2]);
        assert_eq!(skirts[2 * side + 5], [5, 0, 4]);
        assert_eq!(skirts[3 * side + 7], [7, GRID, 8]);
        assert!(indices.iter().all(|&i| (i as usize) < vertices.len()));
    }

    #[test]
    fn instances_match_their_attributes() {
        assert_eq!(size_of::<TerrainInstance>(), 56);
        assert_eq!(size_of::<GridVertex>(), 12);
        // Five vec4s -- origin, params, camera, material and the surface-state window -- and
        // then two a layer.
        assert_eq!(size_of::<TerrainUniform>(), 6 * 16 + 8 * 32);
    }

    fn image(size: u32, texel: [u8; 4]) -> ImageData {
        ImageData {
            width: size,
            height: size,
            rgba8: texel.repeat((size * size) as usize),
        }
    }

    fn cooked(size: u32, texel: [u8; 4], kind: TextureKind) -> TextureData {
        TextureData::Cooked(CookedTexture::cook(&image(size, texel), kind.usage(), true))
    }

    #[test]
    fn plain_arrays_have_a_layer_per_splat_layer_and_neutral_texels() {
        for kind in TextureKind::ALL {
            let (array, misfits) = LayerArray::build(kind, &[], 2, true);
            assert!(misfits.is_empty());
            assert_eq!(
                (array.width, array.height, array.mips, array.layers),
                (4, 4, 3, 2)
            );
            assert_eq!(array.encoding, TextureEncoding::Rgba8);
            assert_eq!(array.bytes.len(), 2 * (16 + 4 + 1) * 4);
            assert!(array.bytes.chunks(4).all(|t| t == kind.plain_texel()));
        }
    }

    #[test]
    fn images_join_with_their_mips_and_odd_sizes_are_left_out() {
        let big = TextureData::Image(image(16, [10, 20, 30, 40]));
        let small = TextureData::Image(image(8, [50, 60, 70, 80]));
        let odd = TextureData::Image(image(6, [1, 1, 1, 1]));
        let (array, misfits) = LayerArray::build(
            TextureKind::Orm,
            &[Some(&big), None, Some(&small), Some(&odd)],
            4,
            true,
        );
        assert_eq!(
            (array.width, array.height, array.mips, array.layers),
            (8, 8, 4, 4)
        );
        assert_eq!(array.encoding, TextureEncoding::Rgba8);
        assert_eq!(
            misfits,
            [TerrainTextureMisfit {
                layer: 3,
                kind: TextureKind::Orm,
                size: (6, 6),
                array_size: (8, 8),
            }]
        );
        let per_layer = ((64 + 16 + 4 + 1) * 4) as usize;
        let layer = |i: usize| &array.bytes[i * per_layer..(i + 1) * per_layer];
        assert!(layer(0).chunks(4).all(|t| t == [10, 20, 30, 40]));
        assert!(
            layer(1)
                .chunks(4)
                .all(|t| t == TextureKind::Orm.plain_texel())
        );
        assert!(layer(2).chunks(4).all(|t| t == [50, 60, 70, 80]));
        assert!(
            layer(3)
                .chunks(4)
                .all(|t| t == TextureKind::Orm.plain_texel())
        );
    }

    #[test]
    fn cooked_textures_stay_compressed_only_when_all_are() {
        let normal = cooked(16, [200, 100, 255, 255], TextureKind::Normal);
        let (array, _) = LayerArray::build(TextureKind::Normal, &[None, Some(&normal)], 3, true);
        assert_eq!(array.encoding, TextureEncoding::Bc5);
        assert_eq!(array.format(), wgpu::TextureFormat::Bc5RgUnorm);
        let level_bytes: usize = (0..5)
            .map(|l| {
                let (w, h) = mip_size((16, 16), l);
                TextureEncoding::Bc5.level_bytes(w, h)
            })
            .sum();
        assert_eq!(array.bytes.len(), 3 * level_bytes);
        let TextureData::Cooked(source) = &normal else {
            unreachable!()
        };
        assert_eq!(
            &array.bytes[level_bytes..level_bytes + source.levels[0].len()],
            &source.levels[0][..]
        );

        // Without GPU support, or next to an image, everything is decoded.
        let (array, _) = LayerArray::build(TextureKind::Normal, &[Some(&normal)], 2, false);
        assert_eq!(array.encoding, TextureEncoding::Rgba8);
        let image = TextureData::Image(image(16, [128, 128, 255, 255]));
        let (array, _) =
            LayerArray::build(TextureKind::Normal, &[Some(&normal), Some(&image)], 2, true);
        assert_eq!(array.encoding, TextureEncoding::Rgba8);
        assert_eq!(&array.bytes[..2], &[200, 100]);

        // Albedo compresses to sRGB BC7.
        let albedo = cooked(8, [255, 0, 0, 255], TextureKind::Albedo);
        let (array, _) = LayerArray::build(TextureKind::Albedo, &[Some(&albedo)], 2, true);
        assert_eq!(array.format(), wgpu::TextureFormat::Bc7RgbaUnormSrgb);
    }
}
