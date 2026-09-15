//! Terrain rendering: CDLOD over the tiles of an `ackee_terrain` terrain.
//!
//! Each terrain keeps its tiles in texture arrays, one slot per uploaded tile: 16-bit heights
//! (`R16Uint`, read with `textureLoad` in the vertex stage, which both tiers allow), hole masks
//! (`R8Uint`) and the two splat maps (`Rgba8Unorm`). Every frame the quadtree nodes to draw are
//! selected on the CPU ([`ackee_terrain::lod::select`]) for the camera and, with coarser
//! ranges, for each shadow cascade, and drawn as instances of one shared grid mesh. Instances
//! are vertex attributes, so the Downlevel tier needs no storage buffers.

use std::collections::HashMap;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Component;
use ackee_terrain::lod::{GRID, LodRanges, LodSource, SelectedNode, TileBounds};
use ackee_terrain::{CELL_RESOLUTION, MAX_LAYERS, TerrainLayout, TileData, VERTEX_RESOLUTION};
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::{Aabb, Frustum};

/// Tile slots a terrain can hold at most.
pub const MAX_TERRAIN_SLOTS: u32 = 64;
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
    /// Linear RGB albedo and roughness per splat layer (at most eight).
    pub layers: Vec<TerrainLayerLook>,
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

/// The shading of one splat layer until layers have textures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainLayerLook {
    pub albedo: [f32; 3],
    pub roughness: f32,
}

impl Default for TerrainLayerLook {
    fn default() -> Self {
        Self {
            albedo: [0.5, 0.5, 0.5],
            roughness: 0.9,
        }
    }
}

/// Draws a terrain uploaded with [`crate::Renderer::create_terrain`] at the entity's
/// translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainRenderer {
    pub terrain: ackee_core::Handle<GpuTerrain>,
}

impl Component for TerrainRenderer {}

/// A terrain's GPU data.
#[derive(Debug)]
pub struct GpuTerrain {
    pub(crate) desc: TerrainDesc,
    heights: wgpu::Texture,
    holes: wgpu::Texture,
    splat: wgpu::Texture,
    uniform: wgpu::Buffer,
    pub(crate) bind_group: wgpu::BindGroup,
    /// Uploaded tiles: their slot and node bounds.
    tiles: HashMap<(u32, u32), (u32, TileBounds)>,
    free: Vec<u32>,
}

impl GpuTerrain {
    /// How many tiles are uploaded.
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn has_tile(&self, x: u32, z: u32) -> bool {
        self.tiles.contains_key(&(x, z))
    }

    pub fn desc(&self) -> &TerrainDesc {
        &self.desc
    }
}

impl LodSource for GpuTerrain {
    fn bounds(&self, x: u32, z: u32) -> Option<&TileBounds> {
        self.tiles.get(&(x, z)).map(|(_, bounds)| bounds)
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct TerrainUniform {
    origin: [f32; 4],
    params: [f32; 4],
    camera: [f32; 4],
    layers: [[f32; 4]; MAX_LAYERS],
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

/// The renderer's terrain state: layouts, pipelines, the node mesh and the frame's instances.
pub(crate) struct TerrainGpu {
    pub layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pipelines: Option<TerrainPipelines>,
    grid_vertices: wgpu::Buffer,
    grid_indices: wgpu::Buffer,
    index_count: u32,
    instances: wgpu::Buffer,
    instance_capacity: u64,
}

pub(crate) struct TerrainPipelines {
    forward: wgpu::RenderPipeline,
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
    pub cache: Option<&'a wgpu::PipelineCache>,
}

impl TerrainGpu {
    pub fn new(device: &wgpu::Device) -> Self {
        use wgpu::util::DeviceExt;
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
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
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
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                ),
                texture(
                    2,
                    wgpu::TextureSampleType::Uint,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture(
                    3,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::ShaderStages::FRAGMENT,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
            layout,
            sampler,
            pipelines: None,
            grid_vertices,
            grid_indices,
            index_count: indices.len() as u32,
            instances: create_instance_buffer(device, instance_capacity),
            instance_capacity,
        }
    }

    /// Uses pipelines from [`Self::build_pipelines`].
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
                bind_group_layouts: &[Some(first), Some(&self.layout)],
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
        let forward = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee terrain pipeline"),
            layout: Some(&forward_layout),
            vertex: wgpu::VertexState {
                module: &forward_shader,
                entry_point: Some("vs_terrain"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive,
            depth_stencil: Some(depth(Default::default())),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &forward_shader,
                entry_point: Some("fs_terrain"),
                compilation_options: Default::default(),
                targets: &[target(inputs.hdr_format)],
            }),
            multiview_mask: None,
            cache: inputs.cache,
        });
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
                ],
            }),
            multiview_mask: None,
            cache: inputs.cache,
        });
        TerrainPipelines {
            forward,
            shadow,
            motion,
        }
    }

    /// A terrain with empty slots.
    pub fn create(&self, device: &wgpu::Device, desc: &TerrainDesc) -> GpuTerrain {
        let slots = desc.slots.clamp(1, MAX_TERRAIN_SLOTS);
        let tiles = desc.tiles.0 * desc.tiles.1;
        let slots = slots.min(tiles.max(1));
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
            slots,
            HEIGHT_FORMAT,
        );
        let holes = array("ackee terrain holes", CELL_RESOLUTION, slots, HOLE_FORMAT);
        let splat = array(
            "ackee terrain splat",
            VERTEX_RESOLUTION,
            slots * 2,
            SPLAT_FORMAT,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee terrain uniform"),
            size: size_of::<TerrainUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee terrain bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view(&heights)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view(&holes)),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&view(&splat)),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        GpuTerrain {
            desc: TerrainDesc {
                slots,
                ..desc.clone()
            },
            heights,
            holes,
            splat,
            uniform,
            bind_group,
            tiles: HashMap::new(),
            free: (0..slots).rev().collect(),
        }
    }

    /// Selects every terrain's nodes for the camera and the cascades, writes the instances and
    /// uniforms, and returns the draw ranges.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrains: &ackee_core::Pool<GpuTerrain>,
        placed: &[(Vec3, ackee_core::Handle<GpuTerrain>)],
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
            let ranges = LodRanges::for_layout(&layout, terrain.desc.detail);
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
            let shadow_ranges =
                LodRanges::for_layout(&layout, terrain.desc.detail * SHADOW_DETAIL_SCALE);
            let cascades: Vec<_> = cascades
                .iter()
                .map(|view_proj| add(&shadow_ranges, view_proj, &mut instances))
                .collect();
            shadow_nodes += cascades
                .iter()
                .map(|r| (r.end - r.start) as u32)
                .sum::<u32>();
            let [min_x, min_z] = layout.tile_min(0, 0);
            let mut layers = [[0.5, 0.5, 0.5, 0.9]; MAX_LAYERS];
            for (slot, look) in layers.iter_mut().zip(&terrain.desc.layers) {
                let [r, g, b] = look.albedo;
                *slot = [r, g, b, look.roughness];
            }
            let uniform = TerrainUniform {
                origin: [
                    origin.x + min_x,
                    origin.z + min_z,
                    origin.y,
                    layout.tile_size(),
                ],
                params: [
                    layout.height_scale,
                    layout.cell_size(),
                    layout.cell_size(),
                    terrain.desc.layers.len().clamp(1, MAX_LAYERS) as f32,
                ],
                camera: camera.extend(1.0).to_array(),
                layers,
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
    pub fn draw_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        terrains: &ackee_core::Pool<GpuTerrain>,
        draws: &[TerrainDraw],
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in draws {
            if let Some(terrain) = terrains.get(draw.terrain) {
                pass.set_bind_group(0, frame, &[]);
                self.draw(pass, &pipelines.forward, terrain, &draw.forward);
            }
        }
    }

    pub fn draw_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        light: (&wgpu::BindGroup, u32),
        terrains: &ackee_core::Pool<GpuTerrain>,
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
        terrains: &ackee_core::Pool<GpuTerrain>,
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

/// Uploads a tile into a free slot (or its existing one). False when every slot is taken.
pub(crate) fn upload_tile(
    queue: &wgpu::Queue,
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
    let write = |texture: &wgpu::Texture, layer: u32, size: u32, bytes: &[u8], per_texel: u32| {
        queue.write_texture(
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
    true
}

/// Frees a tile's slot. False when the tile wasn't uploaded.
pub(crate) fn remove_tile(terrain: &mut GpuTerrain, x: u32, z: u32) -> bool {
    match terrain.tiles.remove(&(x, z)) {
        Some((slot, _)) => {
            terrain.free.push(slot);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(size_of::<TerrainUniform>(), 3 * 16 + 8 * 16);
    }
}
