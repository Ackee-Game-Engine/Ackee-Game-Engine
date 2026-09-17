//! GPU-driven rendering of static meshes: the frame's draws are culled per meshlet on the GPU,
//! which then writes the arguments of the draws that remain.
//!
//! The CPU's job each frame is to say what *could* be drawn — one [`MeshletInstance`] per static
//! opaque or masked mesh, whatever its size — and to group those into **buckets**, one per
//! pipeline and material. Everything after that happens on the GPU (`meshlet_cull.wgsl`):
//!
//! 1. `instance cull` tests each draw's bounds against the view frustum.
//! 2. `meshlet cull` tests each surviving draw's meshlets one by one — frustum, normal cone,
//!    and the depth pyramid where there is one — and appends the survivors to their bucket's
//!    block of the visible list, counting them into that bucket's indirect draw.
//! 3. One `draw_indirect` per bucket then draws them, the vertex shader finding each vertex
//!    through the geometry arena ([`crate::geometry`], `meshlet_draw.wgsl`).
//!
//! Two things fall out of this that the vertex path cannot do. Culling is per cluster rather
//! than per object, so half a warehouse aisle is dropped while the other half draws. And a
//! bucket is one draw however many *meshes* are in it — geometry comes from the arena, not from
//! a bound vertex buffer — so a thousand different props sharing a material become one call.
//!
//! What stays on the vertex path: skinned meshes (their vertices are posed, not fetched),
//! transparent materials (which must be drawn back to front, and the GPU appends in whatever
//! order its lanes finish), sprites, particles, terrain and foliage, which have culling of
//! their own.

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::geometry::GeometryArena;
use crate::gpu_scene::{Aabb, Frustum};

/// Threads per workgroup in every culling pass. Must match `@workgroup_size` in
/// `meshlet_cull.wgsl`.
const CULL_WORKGROUP: u32 = 64;

/// Meshlets one task workgroup looks at. Must match `TASK_GROUP` and `@workgroup_size` in
/// `meshlet_mesh.wgsl`.
const TASK_GROUP: u32 = 32;

/// Triangles a draw covers per meshlet. Must match `MESHLET_MAX_TRIANGLES` in
/// `common/meshlet.wgsl` and [`ackee_asset::meshlets::MESHLET_MAX_TRIANGLES`].
const MAX_TRIANGLES: u32 = 124;

/// Words of the control buffer; see the constants in `meshlet_cull.wgsl`.
const CONTROL_WORDS: u64 = 9;
/// Where the control buffer's counters start: the two indirect dispatches come first.
const CONTROL_VISIBLE: usize = 7;
const CONTROL_OCCLUDED: usize = 8;

/// Bytes an indirect draw's arguments take here. wgpu reads four words; the fifth is the
/// bucket's block start, which the cull needs and the draw call does not, so the array is
/// strided past what the driver reads.
const DRAW_ARGS_BYTES: u64 = 32;

/// A meshlet as the GPU reads it. Must match `Meshlet` in `common/meshlet.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct MeshletGpu {
    pub center: [f32; 3],
    pub radius: f32,
    pub cone_axis: [f32; 3],
    pub cone_cutoff: f32,
    /// Into the arena's meshlet vertex table.
    pub vertex_offset: u32,
    /// Into the arena's meshlet triangle table, counted in bytes.
    pub triangle_offset: u32,
    pub vertex_count: u32,
    pub triangle_count: u32,
}

/// One static draw the GPU may cull. Must match `MeshletInstance` in `common/meshlet.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceGpu {
    /// xyz: the mesh's local bounds; w unused.
    bounds_min: [f32; 4],
    bounds_max: [f32; 4],
    /// x: the object index, y: the mesh's first arena vertex, z: its first meshlet, w: how
    /// many meshlets it has.
    data: [u32; 4],
    /// x: the bucket, y: flags, zw: unused.
    extra: [u32; 4],
}

/// A material that is alpha tested or drawn from both sides has triangles facing the viewer
/// whatever its normals say. Must match `MESHLET_NO_CONE_CULL` in `common/meshlet.wgsl`.
const NO_CONE_CULL: u32 = 1;

/// What a culling pass is told about the view. Must match `MeshletCull` in `meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CullUniform {
    planes: [[f32; 4]; 6],
    camera: [f32; 4],
    /// x: draws offered, y: 1 when the cone test runs, z: where the deferred list starts in
    /// the scratch buffer, w: 1 when a depth pyramid is bound.
    counts: [u32; 4],
    /// x and y: the pyramid's top level in texels, z: its level count, w: unused.
    pyramid: [f32; 4],
    /// x: the bucket offset appends go through, y: 1 to draw what the pyramid culled instead
    /// of what it kept (the Occlusion debug view), z: 1 when task and mesh shaders draw,
    /// w: unused.
    flags: [u32; 4],
    /// Where this view's own blocks start, since every view culls the same draws into one set
    /// of buffers. x: its surviving draws in the scratch buffer, y: its control words.
    offsets: [u32; 4],
    pyramid_view_proj: [[f32; 4]; 4],
}

/// One bucket's indirect draw arguments and the block of the visible list it fills. Must match
/// `MeshletDraw` in `meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawArgs {
    /// Compute path: the vertices a draw covers per meshlet. Mesh path: the surviving draws,
    /// counted by the instance cull, which is the task dispatch's `x`.
    vertex_count: u32,
    /// Compute path: the meshlets kept. Mesh path: task workgroups per surviving draw, `y`.
    instance_count: u32,
    /// Compute path: the first vertex, always zero. Mesh path: the dispatch's `z`, always one.
    first_vertex: u32,
    first_instance: u32,
    first_visible: u32,
    /// Where the bucket's surviving draws go, which is its first draw.
    first_survivor: u32,
    pad: [u32; 2],
}

/// Which bucket a draw is drawing, bound with a dynamic offset. Must match `MeshletDrawInfo`
/// in `meshlet_draw.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawInfo {
    /// x: the bucket's first entry in the visible list, y: its first surviving draw in the
    /// scratch buffer, zw: unused.
    base: [u32; 4],
}

/// A mesh's place in the arena, as the frame's builder is handed it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletMesh {
    /// The mesh's first arena vertex, which the meshlet vertex table's entries are relative to.
    pub vertex_offset: u32,
    /// Its first meshlet in the arena, and how many.
    pub first_meshlet: u32,
    pub meshlet_count: u32,
    pub bounds: Aabb,
}

/// One draw the frame offers the GPU.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletDraw {
    /// The object whose model matrix places it, in the frame's object buffer.
    pub object: u32,
    pub mesh: MeshletMesh,
    /// The bucket, an index into the frame's bucket list.
    pub bucket: u32,
    /// Whether the normal cone may cull it: a masked or double-sided material shows triangles
    /// whose normals face away, so its clusters are never cone culled.
    pub cone_cullable: bool,
}

/// Which of the two paths a frame's meshlets are drawn by. They draw the same picture; the
/// difference is where the per-meshlet test runs and what it costs to get a triangle to the
/// rasterizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MeshletPath {
    /// A compute pass writes the meshlets that live to a list, and one indirect draw per
    /// bucket covers that list as instances of a fixed 124 triangles.
    #[default]
    Compute,
    /// A task shader tests them and launches a mesh workgroup per survivor, which emits its
    /// vertices and triangles exactly. Needs [`crate::RenderCaps::mesh_shaders`].
    MeshShader,
}

/// What one frame's meshlet path came to, handed from the extraction to the draw.
#[derive(Debug, Default)]
pub(crate) struct MeshletFrame {
    /// Buckets, in draw order. Each is drawn twice — once for what the first cull pass found
    /// and once for what the deferred pass found — through the two entries in `draws`.
    pub buckets: u32,
    /// Meshlets the frame offered, over every draw.
    pub meshlets: u32,
    /// Draws offered.
    pub instances: u32,
    /// Views culled for: the camera first, then the shadow cascades.
    pub views: u32,
    /// Which path draws them.
    pub path: MeshletPath,
    /// Workgroups the instance cull dispatches.
    instance_groups: u32,
}

impl MeshletFrame {
    pub fn is_empty(&self) -> bool {
        self.buckets == 0 || self.instances == 0
    }
}

/// Counts the GPU wrote, read back a frame or two late.
///
/// Reading them back in the frame that wrote them would mean waiting for the GPU, which is the
/// one thing a renderer must not do. So the control buffer is copied into a staging buffer at
/// the end of each frame and mapped without blocking; whatever has arrived by the next frame is
/// what [`crate::RenderStats`] reports. The numbers are therefore a frame or two old, which is
/// what a counter displayed at sixty hertz is anyway.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MeshletCounts {
    pub visible: u32,
    pub occluded: u32,
}

/// Everything the meshlet path owns between frames.
#[derive(Debug)]
pub(crate) struct MeshletRenderer {
    cull_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    /// The task and mesh stages' own group: the same tables, plus what a task shader needs to
    /// cull with, and with each binding visible only to the stage that reads it — a single
    /// layout for both paths would put every table on the vertex stage at once.
    mesh_draw_layout: wgpu::BindGroupLayout,
    mesh_draw_group: Option<wgpu::BindGroup>,
    instance_cull: wgpu::ComputePipeline,
    meshlet_cull: wgpu::ComputePipeline,
    deferred_cull: wgpu::ComputePipeline,

    /// This frame's draws.
    instances: wgpu::Buffer,
    instance_capacity: u32,
    /// The (draw, meshlet) pairs the cull appends, two blocks per bucket.
    visible: wgpu::Buffer,
    visible_capacity: u32,
    /// Indirect arguments, two entries per bucket.
    draws: wgpu::Buffer,
    draw_capacity: u32,
    /// Surviving draws, then the deferred meshlets.
    scratch: wgpu::Buffer,
    scratch_capacity: u32,
    /// The dispatch arguments and the counters, [`CONTROL_WORDS`] per view.
    control: wgpu::Buffer,
    control_capacity: u32,
    /// A copy of the counters, mapped without blocking.
    readback: wgpu::Buffer,
    /// Whether a copy is in flight, and whether it arrived.
    readback_state: ReadbackState,
    readback_ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    counts: MeshletCounts,

    /// Two entries — one per cull pass — bound with a dynamic offset.
    cull_uniform: wgpu::Buffer,
    cull_stride: u64,
    /// One entry per bucket and phase, bound with a dynamic offset.
    draw_info: wgpu::Buffer,
    draw_info_stride: u64,
    draw_info_capacity: u32,

    /// The depth pyramid the occlusion test reads, and the pipeline that builds it. `None`
    /// until a frame has a depth pre-pass to build one from.
    pyramid: Option<DepthPyramid>,
    hzb: wgpu::ComputePipeline,
    hzb_top: wgpu::ComputePipeline,
    /// The group that fills level 0 from the pre-pass depth, and the depth targets'
    /// generation it was made for.
    hzb_top_group: Option<(u64, wgpu::BindGroup)>,
    hzb_layout: wgpu::BindGroupLayout,
    /// One entry per pyramid level, bound with a dynamic offset.
    hzb_uniform: wgpu::Buffer,
    hzb_stride: u64,
    /// Bumped whenever the pyramid is remade.
    pyramid_generation: u64,
    /// A 1x1 texture to bind where there is no depth pyramid yet, so the layout is the same
    /// whether occlusion culling is running or not.
    empty_pyramid: wgpu::TextureView,
    /// The bind group for a cull pass, rebuilt when the arena or a buffer moves.
    cull_group: Option<wgpu::BindGroup>,
    draw_group: Option<wgpu::BindGroup>,
    /// What the groups above were built for.
    built_for: BuiltFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BuiltFor {
    arena_generation: u64,
    objects_generation: u64,
    buffers: u64,
    pyramid: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadbackState {
    /// Nothing in flight: the next frame copies the counters and asks for a map.
    Idle,
    /// A copy has been asked for and the map has not landed yet.
    Mapping,
}

/// The shader modules the meshlet path is built from.
pub(crate) struct MeshletShaders<'a> {
    pub cull: &'a wgpu::ShaderModule,
    pub hzb: &'a wgpu::ShaderModule,
}

/// The depth pyramid the occlusion test reads: the pre-pass depth, and then a chain of levels
/// each holding the *furthest* depth of the four texels below it (`hzb.wgsl`).
///
/// Erring further is what makes it safe. A meshlet is called hidden only when even the deepest
/// thing already drawn over its rectangle is in front of it, so a level that rounded the other
/// way would claim things are hidden that are not — which is the one mistake an occlusion test
/// must never make.
#[derive(Debug)]
pub(crate) struct DepthPyramid {
    /// Kept so the views below outlive nothing.
    _texture: wgpu::Texture,
    /// Every level, for the cull's `textureLoad`.
    view: wgpu::TextureView,
    /// One view per level, as the reduction's source and destination.
    levels: Vec<wgpu::TextureView>,
    /// A bind group per level past the first, reading the level below it.
    groups: Vec<wgpu::BindGroup>,
    size: (u32, u32),
    /// What the depths it holds were rendered with, and whether it holds any yet.
    view_proj: Mat4,
    filled: bool,
}

impl DepthPyramid {
    /// The pyramid for a screen of this size, or `None` when it is already the right one.
    fn resize(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        width: u32,
        height: u32,
    ) -> Self {
        let size = (width.max(1), height.max(1));
        let levels = 32 - size.0.max(size.1).leading_zeros();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee depth pyramid"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PYRAMID_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let level_views: Vec<wgpu::TextureView> = (0..levels)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("ackee depth pyramid level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let groups = (1..levels as usize)
            .map(|level| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee depth pyramid level"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&level_views[level - 1]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&level_views[level]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: uniform,
                                offset: 0,
                                size: wgpu::BufferSize::new(16),
                            }),
                        },
                    ],
                })
            })
            .collect();
        Self {
            view: texture.create_view(&Default::default()),
            _texture: texture,
            levels: level_views,
            groups,
            size,
            view_proj: Mat4::IDENTITY,
            filled: false,
        }
    }

    /// How many levels it has.
    fn level_count(&self) -> u32 {
        self.levels.len() as u32
    }

    /// Its size and levels, and what it was last rendered with.
    fn shape(&self) -> MeshletPyramid {
        MeshletPyramid {
            size: [self.size.0 as f32, self.size.1 as f32],
            levels: self.level_count(),
            view_proj: self.view_proj,
        }
    }

    /// What a cull pass is told about it, or `None` until a frame has filled it: reading a
    /// pyramid nothing has written is reading whatever the texture was allocated over, which
    /// would cull by chance.
    fn view(&self) -> Option<MeshletPyramid> {
        self.filled.then(|| self.shape())
    }
}

/// The pyramid's format. A depth a cull compares against is the clip-space one the pre-pass
/// already writes as a colour, so this is what that target is.
const PYRAMID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

impl MeshletRenderer {
    pub fn new(
        device: &wgpu::Device,
        shaders: &MeshletShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let cull_layout = cull_layout(device);
        let draw_layout = draw_layout(device);
        let mesh_draw_layout = mesh_draw_layout(device);
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let cull_stride = (size_of::<CullUniform>() as u64).div_ceil(alignment) * alignment;
        let draw_info_stride = (size_of::<DrawInfo>() as u64).div_ceil(alignment) * alignment;
        let empty = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee empty depth pyramid"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let pipeline = |entry: &str, label: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(&cull_layout)],
                        immediate_size: 0,
                    }),
                ),
                module: shaders.cull,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let hzb_layout = hzb_layout(device);
        let hzb_stride = 16u64.div_ceil(alignment) * alignment;
        Self {
            hzb: device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("ackee depth pyramid"),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("ackee depth pyramid"),
                        bind_group_layouts: &[Some(&hzb_layout)],
                        immediate_size: 0,
                    }),
                ),
                module: shaders.hzb,
                entry_point: Some("cs_hzb"),
                compilation_options: Default::default(),
                cache,
            }),
            hzb_top: device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("ackee depth pyramid top"),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("ackee depth pyramid"),
                        bind_group_layouts: &[Some(&hzb_layout)],
                        immediate_size: 0,
                    }),
                ),
                module: shaders.hzb,
                entry_point: Some("cs_hzb_top"),
                compilation_options: Default::default(),
                cache,
            }),
            hzb_top_group: None,
            hzb_layout,
            hzb_uniform: uniform_buffer(device, "ackee depth pyramid levels", hzb_stride * 16),
            hzb_stride,
            pyramid: None,
            pyramid_generation: 0,
            instance_cull: pipeline("cs_instance_cull", "ackee instance cull"),
            meshlet_cull: pipeline("cs_meshlet_cull", "ackee meshlet cull"),
            deferred_cull: pipeline("cs_meshlet_deferred", "ackee deferred meshlet cull"),
            instances: storage_buffer(device, "ackee meshlet instances", 64 * 64),
            instance_capacity: 64,
            visible: storage_buffer(device, "ackee visible meshlets", 1024 * 8),
            visible_capacity: 1024,
            draws: indirect_buffer(device, 16),
            draw_capacity: 16,
            scratch: storage_buffer(device, "ackee meshlet scratch", 1024 * 8),
            scratch_capacity: 1024,
            control: control_buffer(device, CONTROL_WORDS as u32 * 8),
            control_capacity: CONTROL_WORDS as u32 * 8,
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee meshlet counters"),
                size: CONTROL_WORDS * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            readback_state: ReadbackState::Idle,
            readback_ready: std::sync::Arc::default(),
            counts: MeshletCounts::default(),
            cull_uniform: uniform_buffer(device, "ackee meshlet cull", cull_stride * 2),
            cull_stride,
            draw_info: uniform_buffer(device, "ackee meshlet draws", draw_info_stride * 32),
            draw_info_stride,
            draw_info_capacity: 32,
            empty_pyramid: empty.create_view(&Default::default()),
            cull_layout,
            draw_layout,
            mesh_draw_layout,
            mesh_draw_group: None,
            cull_group: None,
            draw_group: None,
            built_for: BuiltFor::default(),
        }
    }

    /// Rebuilds the culling pipelines from new shader sources (hot reload, a tier change).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &MeshletShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        *self = Self {
            counts: self.counts,
            ..Self::new(device, shaders, cache)
        };
    }

    /// The layout the compute path's draw pipelines bind as group 3.
    pub fn draw_layout(&self) -> &wgpu::BindGroupLayout {
        &self.draw_layout
    }

    /// The layout the task and mesh pipelines bind as group 3.
    pub fn mesh_draw_layout(&self) -> &wgpu::BindGroupLayout {
        &self.mesh_draw_layout
    }

    /// The counts the GPU last reported.
    pub fn counts(&self) -> MeshletCounts {
        self.counts
    }

    /// Lays out the frame: uploads the draws, sizes the buffers, and writes the bucket blocks
    /// and the cull parameters.
    ///
    /// `draws` must already be sorted by bucket — the renderer sorts its draw list for
    /// batching anyway — so a bucket's draws are a run and its block is a prefix sum.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[MeshletDraw],
        buckets: u32,
        view: &[MeshletView],
    ) -> MeshletFrame {
        self.poll_counts(device);
        if draws.is_empty() || buckets == 0 || view.is_empty() {
            return MeshletFrame::default();
        }
        // Each bucket's block holds every meshlet its draws could contribute, so a cull can
        // never run a bucket past its end however much it keeps.
        let mut per_bucket = vec![0u32; buckets as usize];
        // The frame's draws are sorted by bucket, so a bucket's are a run: its first draw is
        // also where its surviving draws go, and how many it has is that run's length.
        let mut first_draw = vec![0u32; buckets as usize];
        let mut widest = vec![0u32; buckets as usize];
        for (index, draw) in draws.iter().enumerate() {
            let bucket = draw.bucket as usize;
            if per_bucket[bucket] == 0 {
                first_draw[bucket] = index as u32;
            }
            widest[bucket] = widest[bucket].max(draw.mesh.meshlet_count);
            per_bucket[bucket] += draw.mesh.meshlet_count;
        }
        per_bucket.fill(0);
        let instances: Vec<InstanceGpu> = draws
            .iter()
            .map(|draw| {
                per_bucket[draw.bucket as usize] += draw.mesh.meshlet_count;
                InstanceGpu {
                    bounds_min: [
                        draw.mesh.bounds.min.x,
                        draw.mesh.bounds.min.y,
                        draw.mesh.bounds.min.z,
                        0.0,
                    ],
                    bounds_max: [
                        draw.mesh.bounds.max.x,
                        draw.mesh.bounds.max.y,
                        draw.mesh.bounds.max.z,
                        0.0,
                    ],
                    data: [
                        draw.object,
                        draw.mesh.vertex_offset,
                        draw.mesh.first_meshlet,
                        draw.mesh.meshlet_count,
                    ],
                    extra: [
                        draw.bucket,
                        u32::from(!draw.cone_cullable) * NO_CONE_CULL,
                        0,
                        0,
                    ],
                }
            })
            .collect();
        let meshlets: u32 = per_bucket.iter().sum();

        // Every view culls the same draws into blocks of one set of buffers. The camera view
        // has two blocks a bucket — what the first cull kept and what the deferred pass
        // recovered — and a shadow view one, since nothing defers without a depth pyramid. Its
        // second block is written all the same, empty, so an entry is always
        // `(view * 2 + phase) * buckets + bucket` and nothing has to look a view up.
        let views = view.len() as u32;
        let entries = views * buckets * 2;
        let instance_count = instances.len() as u32;
        self.grow(
            device,
            instance_count,
            meshlets * (views + 1),
            entries,
            views * instance_count + meshlets,
            views * CONTROL_WORDS as u32,
        );

        let mut args = Vec::with_capacity(entries as usize);
        let mut info = vec![0u8; entries as usize * self.draw_info_stride as usize];
        let mut first_visible = 0;
        for (index, one) in view.iter().enumerate() {
            let survivors = index as u32 * instance_count;
            for phase in 0..2 {
                // Only the camera view defers, so only its second block is ever filled.
                let used = phase == 0 || index == 0;
                for bucket in 0..buckets as usize {
                    let entry = (index * 2 + phase) * buckets as usize + bucket;
                    let at = entry * self.draw_info_stride as usize;
                    info[at..at + size_of::<DrawInfo>()].copy_from_slice(bytemuck::bytes_of(
                        &DrawInfo {
                            base: [first_visible, survivors + first_draw[bucket], 0, 0],
                        },
                    ));
                    // Phase zero is a task dispatch on the mesh-shader path and an ordinary
                    // indirect draw everywhere else; phase one, the meshlets the deferred pass
                    // recovered, is always drawn by the compute path.
                    let mesh_tasks = one.path == MeshletPath::MeshShader && phase == 0;
                    args.push(if mesh_tasks {
                        DrawArgs {
                            vertex_count: 0,
                            instance_count: widest[bucket].div_ceil(TASK_GROUP).max(1),
                            first_vertex: 1,
                            first_instance: 0,
                            first_visible,
                            first_survivor: survivors + first_draw[bucket],
                            pad: [0; 2],
                        }
                    } else {
                        DrawArgs {
                            vertex_count: MAX_TRIANGLES * 3,
                            instance_count: 0,
                            first_vertex: 0,
                            first_instance: 0,
                            first_visible,
                            first_survivor: survivors + first_draw[bucket],
                            pad: [0; 2],
                        }
                    });
                    if used {
                        first_visible += per_bucket[bucket];
                    }
                }
            }
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        queue.write_buffer(&self.draws, 0, bytemuck::cast_slice(&args));
        queue.write_buffer(&self.draw_info, 0, &info);
        // The dispatch arguments start at nothing and one workgroup deep; the counters start at
        // nothing. The `y` and `z` of each dispatch never move.
        let control: Vec<u32> = (0..views)
            .flat_map(|_| [0, 1, 1, 0, 1, 1, 0, 0, 0])
            .collect();
        queue.write_buffer(&self.control, 0, bytemuck::cast_slice(&control));

        // The camera view's first pass tests against the pyramid as the *previous* frame left
        // it, and only once a frame has left one; its deferred pass tests against the one this
        // frame rebuilds between the two, which is why a meshlet the first test rejected is not
        // simply gone. A shadow view has no pyramid at all.
        let held = self.pyramid.as_ref().and_then(DepthPyramid::view);
        let camera = &view[0];
        let rebuilt = camera
            .occlusion
            .then(|| {
                self.pyramid.as_ref().map(|pyramid| MeshletPyramid {
                    view_proj: camera.view_proj,
                    ..pyramid.shape()
                })
            })
            .flatten();
        let deferred_start = views * instance_count;
        let uniform = |one: &MeshletView,
                       index: u32,
                       bucket_offset: u32,
                       against: Option<MeshletPyramid>| CullUniform {
            planes: one.frustum.planes().map(|p| p.to_array()),
            camera: [one.camera.x, one.camera.y, one.camera.z, 0.0],
            counts: [
                instance_count,
                u32::from(one.cone_culling),
                deferred_start,
                u32::from(against.is_some()),
            ],
            pyramid: against.map_or([0.0; 4], |p| [p.size[0], p.size[1], p.levels as f32, 0.0]),
            flags: [
                bucket_offset,
                u32::from(one.show_occluded),
                u32::from(one.path == MeshletPath::MeshShader),
                0,
            ],
            offsets: [index * instance_count, index * CONTROL_WORDS as u32, 0, 0],
            pyramid_view_proj: against
                .map_or(one.view_proj, |p| p.view_proj)
                .to_cols_array_2d(),
        };
        let mut uniforms = vec![0u8; view.len() * 2 * self.cull_stride as usize];
        for (index, one) in view.iter().enumerate() {
            let at = index * 2 * self.cull_stride as usize;
            let camera_view = index == 0;
            let first = uniform(
                one,
                index as u32,
                index as u32 * 2 * buckets,
                if camera_view { held } else { None },
            );
            uniforms[at..at + size_of::<CullUniform>()].copy_from_slice(bytemuck::bytes_of(&first));
            let second = uniform(
                one,
                index as u32,
                (index as u32 * 2 + 1) * buckets,
                if camera_view { rebuilt } else { None },
            );
            let at = at + self.cull_stride as usize;
            uniforms[at..at + size_of::<CullUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&second));
        }
        queue.write_buffer(&self.cull_uniform, 0, &uniforms);
        // What the pyramid holds once this frame's build pass has run, for the frames after it.
        // Recorded here rather than there, so the build pass itself touches nothing.
        if let Some(pyramid) = self.pyramid.as_mut().filter(|_| camera.occlusion) {
            pyramid.view_proj = camera.view_proj;
            pyramid.filled = true;
        }
        MeshletFrame {
            buckets,
            meshlets,
            instances: instance_count,
            views,
            path: camera.path,
            instance_groups: instance_count.div_ceil(CULL_WORKGROUP),
        }
    }

    /// Grows the frame's buffers, which invalidates the bind groups over them.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        instances: u32,
        visible: u32,
        draws: u32,
        scratch: u32,
        control: u32,
    ) {
        let mut moved = false;
        if instances > self.instance_capacity {
            self.instance_capacity = instances.next_power_of_two();
            self.instances = storage_buffer(
                device,
                "ackee meshlet instances",
                u64::from(self.instance_capacity) * size_of::<InstanceGpu>() as u64,
            );
            moved = true;
        }
        if visible > self.visible_capacity {
            self.visible_capacity = visible.next_power_of_two();
            self.visible = storage_buffer(
                device,
                "ackee visible meshlets",
                u64::from(self.visible_capacity) * 8,
            );
            moved = true;
        }
        // The scratch buffer holds every view's surviving draws and then the meshlets the
        // camera view deferred: at worst every draw, per view, and every meshlet.
        if scratch > self.scratch_capacity {
            self.scratch_capacity = scratch.next_power_of_two();
            self.scratch = storage_buffer(
                device,
                "ackee meshlet scratch",
                u64::from(self.scratch_capacity) * 8,
            );
            moved = true;
        }
        if draws > self.draw_capacity {
            self.draw_capacity = draws.next_power_of_two();
            self.draws = indirect_buffer(device, self.draw_capacity);
            moved = true;
        }
        if control > self.control_capacity {
            self.control_capacity = control.next_power_of_two();
            self.control = control_buffer(device, self.control_capacity);
            moved = true;
        }
        if draws > self.draw_info_capacity {
            self.draw_info_capacity = draws.next_power_of_two();
            self.draw_info = uniform_buffer(
                device,
                "ackee meshlet draws",
                self.draw_info_stride * u64::from(self.draw_info_capacity),
            );
            moved = true;
        }
        if moved {
            self.built_for.buffers = self.built_for.buffers.wrapping_add(1);
            self.cull_group = None;
            self.draw_group = None;
        }
    }

    /// Makes the bind groups, if what they were made for has moved.
    pub fn ensure_groups(
        &mut self,
        device: &wgpu::Device,
        arena: &GeometryArena,
        objects: &crate::gpu_scene::ObjectBuffers,
    ) {
        let pyramid = self.pyramid.as_ref().map(|p| &p.view);
        let wanted = BuiltFor {
            arena_generation: arena.generation(),
            objects_generation: objects.generation(),
            buffers: self.built_for.buffers,
            pyramid: self.pyramid_generation,
        };
        if self.cull_group.is_some() && self.mesh_draw_group.is_some() && self.built_for == wanted {
            return;
        }
        self.built_for = wanted;
        fn entire(buffer: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
            buffer.as_entire_binding()
        }
        self.cull_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet cull"),
            layout: &self.cull_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.cull_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<CullUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(objects.buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(arena.meshlet_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(&self.visible),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(&self.draws),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(&self.scratch),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(&self.control),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(
                        pyramid.unwrap_or(&self.empty_pyramid),
                    ),
                },
            ],
        }));
        self.mesh_draw_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet mesh draw"),
            layout: &self.mesh_draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.draw_info,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<DrawInfo>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.cull_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<CullUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(arena.meshlet_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(arena.meshlet_vertex_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(arena.meshlet_triangle_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(arena.vertex_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(objects.buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: entire(&self.scratch),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: entire(&self.control),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(
                        pyramid.unwrap_or(&self.empty_pyramid),
                    ),
                },
            ],
        }));
        self.draw_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet draw"),
            layout: &self.draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.draw_info,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<DrawInfo>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(&self.visible),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(arena.meshlet_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(arena.meshlet_vertex_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(arena.meshlet_triangle_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(arena.vertex_buffer()),
                },
            ],
        }));
    }

    /// Records the frustum and cone culling: the instance pass, then the meshlet pass over
    /// whatever it left, dispatched from the count the GPU itself wrote.
    pub fn record_cull(&self, encoder: &mut wgpu::CommandEncoder, frame: &MeshletFrame) {
        let Some(group) = self.cull_group.as_ref().filter(|_| !frame.is_empty()) else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee meshlet cull"),
            timestamp_writes: None,
        });
        // One view at a time. The two dispatches have to alternate rather than run as two
        // batches: the second reads the count the first wrote for that view.
        for view in 0..frame.views {
            let offset = u32::try_from(u64::from(view) * 2 * self.cull_stride)
                .expect("the uniform is small");
            pass.set_pipeline(&self.instance_cull);
            pass.set_bind_group(0, group, &[offset]);
            pass.dispatch_workgroups(frame.instance_groups, 1, 1);
            pass.set_pipeline(&self.meshlet_cull);
            pass.dispatch_workgroups_indirect(&self.control, self.control_offset(view));
        }
    }

    /// Where a view's control words start, in bytes.
    fn control_offset(&self, view: u32) -> u64 {
        u64::from(view) * CONTROL_WORDS * 4
    }

    /// Makes sure the pyramid matches the screen, and writes each level's size.
    ///
    /// Remaking it loses what it held, which is last frame's depth: the frame that follows
    /// culls nothing by occlusion and the one after it is back to normal. A resize is a
    /// stutter already.
    pub fn ensure_pyramid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        depth: &wgpu::TextureView,
        depth_generation: u64,
    ) {
        let size = (size.0.max(1), size.1.max(1));
        let same = self.pyramid.as_ref().is_some_and(|p| p.size == size);
        if same
            && self
                .hzb_top_group
                .as_ref()
                .is_some_and(|(generation, _)| *generation == depth_generation)
        {
            return;
        }
        if same {
            self.hzb_top_group = Some((depth_generation, self.top_group(device, depth)));
            return;
        }
        self.pyramid_generation += 1;
        let pyramid =
            DepthPyramid::resize(device, &self.hzb_layout, &self.hzb_uniform, size.0, size.1);
        let mut sizes = vec![0u8; pyramid.levels.len() * self.hzb_stride as usize];
        for level in 0..pyramid.levels.len() {
            let (width, height) = ((size.0 >> level).max(1), (size.1 >> level).max(1));
            let at = level * self.hzb_stride as usize;
            sizes[at..at + 16].copy_from_slice(bytemuck::cast_slice(&[width, height, 0u32, 0u32]));
        }
        queue.write_buffer(&self.hzb_uniform, 0, &sizes);
        self.pyramid = Some(pyramid);
        self.hzb_top_group = Some((depth_generation, self.top_group(device, depth)));
        self.cull_group = None;
    }

    /// The group that reads the pre-pass depth and writes the pyramid's level 0.
    fn top_group(&self, device: &wgpu::Device, depth: &wgpu::TextureView) -> wgpu::BindGroup {
        let pyramid = self.pyramid.as_ref().expect("made just above");
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee depth pyramid top"),
            layout: &self.hzb_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&pyramid.levels[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.hzb_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(16),
                    }),
                },
            ],
        })
    }

    /// What this frame's culling should be told about the pyramid.
    /// Rebuilds the pyramid from this frame's pre-pass depth. What it was rendered with was
    /// recorded by [`MeshletRenderer::prepare`], which is also what told the deferred pass to
    /// project into it — so this records GPU work and touches nothing else.
    pub fn record_pyramid(&self, encoder: &mut wgpu::CommandEncoder) {
        let (Some(pyramid), Some((_, top))) = (self.pyramid.as_ref(), self.hzb_top_group.as_ref())
        else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee depth pyramid"),
            timestamp_writes: None,
        });
        // Level 0 is the pre-pass depth as it is: the same clip-space values a cull projects
        // into. Every level above it is the furthest of the four below.
        pass.set_pipeline(&self.hzb_top);
        pass.set_bind_group(0, top, &[0]);
        pass.dispatch_workgroups(pyramid.size.0.div_ceil(8), pyramid.size.1.div_ceil(8), 1);
        pass.set_pipeline(&self.hzb);
        for level in 1..pyramid.levels.len() {
            let offset = u32::try_from(level as u64 * self.hzb_stride).expect("small");
            pass.set_bind_group(0, &pyramid.groups[level - 1], &[offset]);
            let width = (pyramid.size.0 >> level).max(1);
            let height = (pyramid.size.1 >> level).max(1);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
    }

    /// Records the deferred pass: the meshlets the depth pyramid rejected, tested again now
    /// that it holds this frame's own depth.
    pub fn record_deferred(&self, encoder: &mut wgpu::CommandEncoder, frame: &MeshletFrame) {
        let Some(group) = self.cull_group.as_ref().filter(|_| !frame.is_empty()) else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee deferred meshlet cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.deferred_cull);
        pass.set_bind_group(
            0,
            group,
            &[u32::try_from(self.cull_stride).expect("the uniform is small")],
        );
        // Only the camera view defers, and word 3 of its control block is where the meshlet
        // pass counted the workgroups this one needs.
        pass.dispatch_workgroups_indirect(&self.control, 12);
    }

    /// Draws one bucket in one phase. The caller has already bound the frame and the bucket's
    /// material, and set the pipeline.
    ///
    /// `tasks` draws it with the mesh-shader pipeline, whose arguments the same entry holds as
    /// a task dispatch rather than as vertices and instances. The deferred phase is always the
    /// compute path, because a task shader cannot be re-run half way through a frame.
    pub fn draw_bucket(&self, pass: &mut wgpu::RenderPass<'_>, entry: u32, tasks: bool) {
        self.draw_entry(pass, entry, tasks);
    }

    /// The entry of one (view, phase, bucket), which is how the arguments and the per-draw
    /// uniforms are laid out.
    pub fn entry(frame: &MeshletFrame, view: u32, phase: u32, bucket: u32) -> u32 {
        (view * 2 + phase) * frame.buckets + bucket
    }

    fn draw_entry(&self, pass: &mut wgpu::RenderPass<'_>, entry: u32, tasks: bool) {
        let group = if tasks {
            self.mesh_draw_group.as_ref()
        } else {
            self.draw_group.as_ref()
        };
        let Some(group) = group else {
            return;
        };
        let offset = u32::try_from(u64::from(entry) * self.draw_info_stride)
            .expect("the draw info buffer is small");
        let at = u64::from(entry) * DRAW_ARGS_BYTES;
        if tasks {
            // The cull uniform is bound too, at the entry the first pass reads.
            pass.set_bind_group(3, group, &[offset, 0]);
            pass.draw_mesh_tasks_indirect(&self.draws, at);
        } else {
            pass.set_bind_group(3, group, &[offset]);
            pass.draw_indirect(&self.draws, at);
        }
    }

    /// Copies the counters into the staging buffer, at the end of a frame.
    pub fn record_readback(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.readback_state == ReadbackState::Idle {
            // The camera view's block; a shadow view's counts are not what a frame reports.
            encoder.copy_buffer_to_buffer(&self.control, 0, &self.readback, 0, CONTROL_WORDS * 4);
        }
    }

    /// Asks for the copy to be mapped, once the frame that made it has been submitted.
    pub fn start_readback(&mut self) {
        if self.readback_state != ReadbackState::Idle {
            return;
        }
        self.readback_state = ReadbackState::Mapping;
        let ready = self.readback_ready.clone();
        ready.store(false, std::sync::atomic::Ordering::Release);
        self.readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                ready.store(result.is_ok(), std::sync::atomic::Ordering::Release);
            });
    }

    /// Takes whatever the last copy holds, without waiting for one that hasn't arrived.
    fn poll_counts(&mut self, device: &wgpu::Device) {
        if self.readback_state != ReadbackState::Mapping {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        if !self
            .readback_ready
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        {
            let Ok(view) = self.readback.get_mapped_range(..) else {
                return;
            };
            let words: &[u32] = bytemuck::cast_slice(&view);
            self.counts = MeshletCounts {
                visible: words[CONTROL_VISIBLE],
                occluded: words[CONTROL_OCCLUDED],
            };
        }
        self.readback.unmap();
        self.readback_state = ReadbackState::Idle;
    }
}

/// What a culling pass is told about the view it is culling for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletView {
    pub frustum: Frustum,
    pub view_proj: Mat4,
    pub camera: Vec3,
    /// Off for a shadow view, whose "camera" is a direction rather than a point.
    pub cone_culling: bool,
    /// Whether this frame rebuilds the depth pyramid, which is what lets the deferred pass
    /// recover a meshlet the first pass thought was hidden. Off without a depth pre-pass to
    /// build one from, and then the frustum and the cones cull alone.
    pub occlusion: bool,
    /// Draw what the pyramid culled instead of what it kept (the Occlusion debug view).
    pub show_occluded: bool,
    /// Which of the two paths draws the meshlets that survive.
    pub path: MeshletPath,
}

/// A depth pyramid a cull tests against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletPyramid {
    pub size: [f32; 2],
    pub levels: u32,
    pub view_proj: Mat4,
}

fn storage_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn uniform_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn indirect_buffer(device: &wgpu::Device, entries: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet indirect draws"),
        size: (u64::from(entries) * DRAW_ARGS_BYTES).max(DRAW_ARGS_BYTES),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn control_buffer(device: &wgpu::Device, words: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet control"),
        size: u64::from(words) * 4,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn cull_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee meshlet cull"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1, true),
            storage(2, true),
            storage(3, true),
            storage(4, false),
            storage(5, false),
            storage(6, false),
            storage(7, false),
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// The reduction's bindings: the level below, the level being written, and its size.
fn hzb_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee depth pyramid"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: PYRAMID_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

/// The task and mesh stages' bindings. Each one is visible only to the stage that reads it:
/// a task shader needs what it culls with, a mesh shader needs what it emits from, and the
/// per-stage storage-buffer limit is eight either way.
fn mesh_draw_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let task = wgpu::ShaderStages::TASK;
    let mesh = wgpu::ShaderStages::MESH;
    let storage = |binding, visibility, read_only| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let uniform = |binding, visibility, dynamic| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee meshlet mesh draw"),
        entries: &[
            uniform(0, task | mesh, true),
            uniform(1, task, true),
            storage(2, task | mesh, true),
            storage(3, task | mesh, true),
            storage(4, mesh, true),
            storage(5, mesh, true),
            storage(6, mesh, true),
            storage(7, task | mesh, true),
            storage(8, task, false),
            storage(9, task, false),
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: task,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

fn draw_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee meshlet draw"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1),
            storage(2),
            storage(3),
            storage(4),
            storage(5),
            storage(6),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shaders read these as flat arrays and structs; a stride that disagreed would draw
    /// one meshlet's triangles with another's vertices, which is exactly the kind of mistake
    /// that only shows up as a flicker in one corner of one scene.
    #[test]
    fn the_gpu_structs_are_the_size_the_shaders_read() {
        assert_eq!(size_of::<MeshletGpu>(), 48);
        assert_eq!(size_of::<InstanceGpu>(), 64);
        // wgpu reads the first sixteen bytes of these as its own draw arguments.
        assert_eq!(size_of::<DrawArgs>(), DRAW_ARGS_BYTES as usize);
        assert_eq!(size_of::<wgpu::util::DrawIndirectArgs>(), 16);
        // The cull uniform is std140-shaped: six planes, five vec4s, then a matrix.
        assert_eq!(size_of::<CullUniform>(), 96 + 80 + 64);
        assert_eq!(
            MAX_TRIANGLES as usize,
            ackee_asset::meshlets::MESHLET_MAX_TRIANGLES,
            "a draw covers exactly what a meshlet can hold"
        );
    }

    /// The control buffer is read three ways: as two indirect dispatches and as counters. The
    /// words each of them lives at must not overlap.
    #[test]
    fn the_control_words_do_not_overlap() {
        // Dispatch arguments are three words each, and wgpu reads them at a four-byte-aligned
        // offset: word 0 and word 3.
        assert_eq!(
            CONTROL_VISIBLE, 7,
            "past both dispatches and the deferred count"
        );
        assert!(CONTROL_OCCLUDED > CONTROL_VISIBLE);
        assert_eq!(CONTROL_WORDS as usize, CONTROL_OCCLUDED + 1);
    }
}
