//! GPU-driven rendering of static meshes: the frame's draws are culled per meshlet on the GPU,
//! which then writes the arguments of the draws that remain.
//!
//! The CPU's job each frame is to say what *could* be drawn — one `MeshletInstance` per static
//! opaque or masked mesh, whatever its size — and to group those into **buckets**, one per
//! pipeline and material. Everything after that happens on the GPU (`meshlet_cull.wgsl`):
//!
//! 1. `instance cull` tests each draw's bounds against the view frustum.
//! 2. `meshlet cull` tests each surviving draw's meshlets one by one — frustum, normal cone,
//!    and the depth pyramid where there is one — and marks the survivors in their bucket's
//!    block of the visible list.
//! 3. `meshlet compact` writes each bucket's marked meshlets into its block in draw order and
//!    meshlet order, and counts them into the bucket's indirect draw. Appending them as the
//!    lanes finished would be quicker to write, but a bucket is one instanced draw, and the
//!    order of its instances is the order they rasterize in: where two meshlets meet at
//!    exactly the same depth, it decides which one shows, and it would differ from run to run.
//! 4. One `draw_indirect` per bucket then draws them, the vertex shader finding each vertex
//!    through the geometry arena (`crate::geometry`, `meshlet_draw.wgsl`).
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

/// Triangles a draw covers per meshlet. Must match `MESHLET_MAX_TRIANGLES` in
/// `common/meshlet.wgsl` and [`ackee_asset::meshlets::MESHLET_MAX_TRIANGLES`].
const MAX_TRIANGLES: u32 = 124;

/// Words of the control buffer per view; see the constants in `meshlet_cull.wgsl`.
const CONTROL_WORDS: u64 = 9;
/// Where the meshlet pass's workgroup count lands in a view's control words, and where the
/// deferred pass's does.
const CONTROL_MESHLET_DISPATCH: u64 = 0;
const CONTROL_DEFERRED_DISPATCH: u64 = 3;
/// Bytes of one indirect dispatch's arguments.
const DISPATCH_BYTES: u64 = 12;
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
    /// x: the bucket, y: flags, z: the draw's first slot in its bucket's block (the meshlets
    /// of the bucket's draws before it), w: unused.
    extra: [u32; 4],
}

/// A material that is alpha tested or drawn from both sides has triangles facing the viewer
/// whatever its normals say. Must match `MESHLET_NO_CONE_CULL` in `common/meshlet.wgsl`.
const NO_CONE_CULL: u32 = 1;
/// A draw only the sun's cascades take: the rooms culled it (ADR 0064), and the camera's view
/// leaves it out. Must match `MESHLET_SUN_ONLY` in `common/meshlet.wgsl`.
const SUN_ONLY: u32 = 2;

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
    /// of what it kept (the Occlusion debug view), z: the mesh grid's row width, w: 1 in the
    /// camera's view, which leaves out the draws marked [`SUN_ONLY`].
    flags: [u32; 4],
    /// Where this view's own blocks start, since every view culls the same draws into one set
    /// of buffers. x: its surviving draws in the scratch buffer, y: its control words, z: the
    /// marks, a bit per slot of the visible list, which follow every view's control words.
    offsets: [u32; 4],
    pyramid_view_proj: [[f32; 4]; 4],
    /// A cascade's receivers ([`crate::shadows::CascadeReceivers`]), where `offsets.w` is 1:
    /// inward planes with their margin; and the sweep, xyz the light's direction of travel and w
    /// the floor its shadows fall to.
    receivers: [[f32; 4]; 6],
    sweep: [f32; 4],
    /// The compaction's: where its words start in the control buffer, the chunks of
    /// [`COMPACT_BITS`] marks, the buckets, and the marks of this view and phase.
    compact: [u32; 4],
    /// x: the words from one [`DrawInfo`] to the next (its uniform stride), yzw: unused.
    draw_info: [u32; 4],
}

/// The marks one workgroup of the compaction takes (`COMPACT_BITS` in `meshlet_cull.wgsl`).
const COMPACT_BITS: u32 = 2048;

/// One bucket's indirect draw arguments and the block of the visible list it fills. Must match
/// `MeshletDraw` in `meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawArgs {
    vertex_count: u32,
    /// The meshlets the cull kept, which is also how many mesh workgroups the mesh-shader path
    /// dispatches for the bucket.
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
    first_visible: u32,
    /// The bucket's draws, a run of the instance buffer: the first and how many. What the
    /// compaction walks.
    bucket_first_instance: u32,
    bucket_instances: u32,
    pad: u32,
}

/// Which bucket a draw is drawing, bound with a dynamic offset. Must match `MeshletDrawInfo`
/// in `meshlet_draw.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawInfo {
    /// x: the bucket's first entry in the visible list, y: its first surviving draw in the
    /// scratch buffer, zw: unused.
    base: [u32; 4],
    /// The mesh-shader path's draw: x, y and z the workgroup grid `draw_mesh_tasks_indirect`
    /// launches, w the meshlets the cull kept. The cull writes it, and the mesh shaders read it
    /// back through this same uniform to find a workgroup's meshlet in the grid (Phase 28g):
    /// a bucket can keep more meshlets than one dimension of a dispatch may count, so they are
    /// laid out in rows, and the last row's tail has to know where the bucket ends.
    tasks: [u32; 4],
}

/// Where a draw's grid sits in its [`DrawInfo`], in bytes.
const DRAW_INFO_TASKS: u64 = 16;

/// The widest row a bucket's mesh grid is laid out in, under the device's per-dimension limit.
const MAX_GRID_WIDTH: u32 = 32768;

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
    /// Whether only the sun's cascades draw it: a mesh in a room the frame's rooms and
    /// portals culled (ADR 0064), which the camera's view leaves out.
    pub sun_only: bool,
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
    /// The same list, drawn as one mesh workgroup per meshlet, which emits its vertices and
    /// triangles exactly rather than padding every one to 124. Needs
    /// [`crate::RenderCaps::mesh_shaders`].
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
    /// Where the marks start in the control buffer and how many words they take, in words;
    /// cleared before the cull sets any.
    marks: (u32, u32),
    /// The compaction's chunks of [`COMPACT_BITS`] marks, in each view and phase.
    compact_chunks: u32,
}

/// What one frame needs each of the cull's buffers to hold. Every field is a count of the
/// buffer's own unit — instances, meshlets, draw entries, words — and [`MeshletRenderer::grow`]
/// rounds each up to a power of two before it reallocates.
#[derive(Debug, Clone, Copy)]
struct Capacities {
    instances: u32,
    visible: u32,
    draws: u32,
    scratch: u32,
    control: u32,
    cull_uniforms: u32,
    dispatches: u32,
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
    /// The tables a draw reads, visible to the vertex stage and — where the adapter has mesh
    /// shaders — to the mesh stage as well, so one group serves both paths.
    draw_layout: wgpu::BindGroupLayout,
    instance_cull: wgpu::ComputePipeline,
    meshlet_cull: wgpu::ComputePipeline,
    deferred_cull: wgpu::ComputePipeline,
    compact_count: wgpu::ComputePipeline,
    compact_scan: wgpu::ComputePipeline,
    compact_write: wgpu::ComputePipeline,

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
    /// The counters, [`CONTROL_WORDS`] per view, then the marks: a bit per slot of the visible
    /// list. Storage, never indirect: a compute pass is one usage scope, and a buffer it writes
    /// cannot also be what it dispatches from.
    control: wgpu::Buffer,
    control_capacity: u32,
    /// The arguments the two culling passes are dispatched with: one triple per view for the
    /// meshlet pass and one more for the deferred pass. Indirect, never bound — the counts are
    /// copied in from `control` between passes, which is four bytes and no synchronisation.
    dispatch: wgpu::Buffer,
    dispatch_capacity: u32,
    /// The same, for the mesh-shader path's draws: a triple per bucket and phase, whose `x`
    /// the cull counts up as it appends. An indirect draw's arguments and a mesh dispatch's are
    /// different shapes, so they cannot share `draws`.
    /// A copy of the counters, mapped without blocking.
    readback: wgpu::Buffer,
    /// Whether a copy is in flight, and whether it arrived.
    readback_state: ReadbackState,
    readback_ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    counts: MeshletCounts,

    /// Two entries per view — one per cull pass — bound with a dynamic offset.
    cull_uniform: wgpu::Buffer,
    cull_stride: u64,
    cull_capacity: u32,
    /// One entry per bucket and phase, bound with a dynamic offset.
    draw_info: wgpu::Buffer,
    draw_info_stride: u64,
    draw_info_capacity: u32,
    /// The widest row the mesh-shader path's grids are laid out in: the device's per-dimension
    /// limit, or narrower for a test ([`MeshletRenderer::set_mesh_row_width`]).
    mesh_row: u32,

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
    /// EXPERIMENT 33d: the draw group with the shadow stream in place of the vertices.
    shadow_draw_group: Option<wgpu::BindGroup>,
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
        mesh_shaders: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let cull_layout = cull_layout(device);
        let draw_layout = draw_layout(device, mesh_shaders);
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
            compact_count: pipeline("cs_compact_count", "ackee meshlet compact count"),
            compact_scan: pipeline("cs_compact_scan", "ackee meshlet compact scan"),
            compact_write: pipeline("cs_compact_write", "ackee meshlet compact write"),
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
            dispatch: dispatch_buffer(device, 8),
            dispatch_capacity: 8,
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee meshlet counters"),
                size: CONTROL_WORDS * 8 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            readback_state: ReadbackState::Idle,
            readback_ready: std::sync::Arc::default(),
            counts: MeshletCounts::default(),
            cull_uniform: uniform_buffer(device, "ackee meshlet cull", cull_stride * 16),
            cull_stride,
            cull_capacity: 16,
            draw_info: draw_info_buffer(device, draw_info_stride * 32),
            draw_info_stride,
            draw_info_capacity: 32,
            mesh_row: mesh_grid_width(device),
            empty_pyramid: empty.create_view(&Default::default()),
            cull_layout,
            draw_layout,
            cull_group: None,
            draw_group: None,
            shadow_draw_group: None,
            built_for: BuiltFor::default(),
        }
    }

    /// Rebuilds the culling pipelines from new shader sources (hot reload, a tier change).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &MeshletShaders<'_>,
        mesh_shaders: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        *self = Self {
            counts: self.counts,
            ..Self::new(device, shaders, mesh_shaders, cache)
        };
    }

    /// The layout every meshlet draw pipeline binds as group 3, on either path.
    pub fn draw_layout(&self) -> &wgpu::BindGroupLayout {
        &self.draw_layout
    }

    /// The depth pyramid as virtual geometry's traversal is told about it, or `None` until a
    /// frame has filled one. The two paths draw into the same targets, so what hid a meshlet
    /// hides a cluster and there is no reason to build a second pyramid.
    pub fn virtual_pyramid(&self) -> Option<crate::virtual_cull::VirtualPyramid> {
        let shape = self.pyramid.as_ref().and_then(DepthPyramid::view)?;
        Some(crate::virtual_cull::VirtualPyramid {
            size: shape.size,
            levels: shape.levels,
            view_proj: shape.view_proj,
        })
    }

    /// The pyramid's texture, or the 1x1 stand-in, so a bind group has the same shape whether
    /// there is a pyramid or not.
    pub fn pyramid_or_empty(&self) -> &wgpu::TextureView {
        match self.pyramid.as_ref().filter(|p| p.filled) {
            Some(pyramid) => &pyramid.view,
            None => &self.empty_pyramid,
        }
    }

    /// Bumped whenever the pyramid is remade, so a bind group holding the old one is rebuilt.
    pub fn pyramid_generation(&self) -> u64 {
        self.pyramid_generation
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
        path: MeshletPath,
    ) -> MeshletFrame {
        self.poll_counts(device);
        if draws.is_empty() || buckets == 0 || view.is_empty() {
            return MeshletFrame::default();
        }
        // Each bucket's block holds every meshlet its draws could contribute, so a cull can
        // never run a bucket past its end however much it keeps.
        let mut per_bucket = vec![0u32; buckets as usize];
        // The frame's draws are sorted by bucket, so a bucket's are a run.
        let mut first_draw = vec![0u32; buckets as usize];
        let mut bucket_draws = vec![0u32; buckets as usize];
        for (index, draw) in draws.iter().enumerate() {
            let bucket = draw.bucket as usize;
            if bucket_draws[bucket] == 0 {
                first_draw[bucket] = index as u32;
            }
            bucket_draws[bucket] += 1;
            per_bucket[bucket] += draw.mesh.meshlet_count;
        }
        per_bucket.fill(0);
        let instances: Vec<InstanceGpu> = draws
            .iter()
            .map(|draw| {
                // The draw's meshlets have their own slots in the block, after its bucket's
                // draws before it: where the cull marks them and the compaction finds them.
                let slot = per_bucket[draw.bucket as usize];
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
                        (u32::from(!draw.cone_cullable) * NO_CONE_CULL)
                            | (u32::from(draw.sun_only) * SUN_ONLY),
                        slot,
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
        // Each view's and phase's run of marks starts on a word, for the compaction.
        let visible = (meshlets.next_multiple_of(32) + 32) * (views + 1);
        let marks = (views * CONTROL_WORDS as u32, visible.div_ceil(32));
        let compact_chunks = meshlets.div_ceil(COMPACT_BITS);
        // A count per chunk and a base per bucket, for each view and phase.
        let compact_words = views * 2 * (compact_chunks + buckets);
        self.grow(
            device,
            Capacities {
                instances: instance_count,
                visible,
                draws: entries,
                scratch: views * instance_count + meshlets,
                control: marks.0 + marks.1 + compact_words,
                cull_uniforms: views * 2,
                dispatches: views + 1,
            },
        );

        let mut args = Vec::with_capacity(entries as usize);
        let mut info = vec![0u8; entries as usize * self.draw_info_stride as usize];
        let mut first_visible = 0u32;
        for index in 0..view.len() {
            let survivors = index as u32 * instance_count;
            for phase in 0..2 {
                // Only the camera view defers, so only its second block is ever filled.
                let used = phase == 0 || index == 0;
                if used {
                    first_visible = first_visible.next_multiple_of(32);
                }
                for bucket in 0..buckets as usize {
                    let entry = (index * 2 + phase) * buckets as usize + bucket;
                    let at = entry * self.draw_info_stride as usize;
                    // The grid starts empty and one row deep; the cull counts it up.
                    info[at..at + size_of::<DrawInfo>()].copy_from_slice(bytemuck::bytes_of(
                        &DrawInfo {
                            base: [first_visible, survivors + first_draw[bucket], 0, 0],
                            tasks: [0, 1, 1, 0],
                        },
                    ));
                    args.push(DrawArgs {
                        vertex_count: MAX_TRIANGLES * 3,
                        instance_count: 0,
                        first_vertex: 0,
                        first_instance: 0,
                        first_visible,
                        bucket_first_instance: first_draw[bucket],
                        bucket_instances: bucket_draws[bucket],
                        pad: 0,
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
        // A triple per view for the meshlet pass, and one more for the deferred pass. The `x`
        // of each is copied in from the counters once the pass before it has written them; `y`
        // and `z` are one and stay one.
        let dispatch: Vec<u32> = (0..=views).flat_map(|_| [0, 1, 1]).collect();
        queue.write_buffer(&self.dispatch, 0, bytemuck::cast_slice(&dispatch));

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
        let compact_base = marks.0 + marks.1;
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
                self.mesh_row,
                u32::from(index == 0),
            ],
            offsets: [
                index * instance_count,
                index * CONTROL_WORDS as u32,
                marks.0,
                u32::from(one.receivers.is_some()),
            ],
            pyramid_view_proj: against
                .map_or(one.view_proj, |p| p.view_proj)
                .to_cols_array_2d(),
            receivers: one
                .receivers
                .map_or([[0.0; 4]; 6], |(r, _)| r.planes.map(|p| p.to_array())),
            sweep: one.receivers.map_or([0.0; 4], |(_, s)| {
                [s.direction.x, s.direction.y, s.direction.z, s.floor]
            }),
            compact: [
                // A view's and phase's words: `bucket_offset / buckets` is `view * 2 + phase`.
                compact_base + bucket_offset / buckets * (compact_chunks + buckets),
                compact_chunks,
                buckets,
                meshlets,
            ],
            draw_info: [(self.draw_info_stride / 4) as u32, 0, 0, 0],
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
            path,
            instance_groups: instance_count.div_ceil(CULL_WORKGROUP),
            marks,
            compact_chunks,
        }
    }

    /// Grows the frame's buffers, which invalidates the bind groups over them.
    fn grow(&mut self, device: &wgpu::Device, want: Capacities) {
        let Capacities {
            instances,
            visible,
            draws,
            scratch,
            control,
            cull_uniforms,
            dispatches,
        } = want;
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
        if cull_uniforms > self.cull_capacity {
            self.cull_capacity = cull_uniforms.next_power_of_two();
            self.cull_uniform = uniform_buffer(
                device,
                "ackee meshlet cull",
                self.cull_stride * u64::from(self.cull_capacity),
            );
            moved = true;
        }
        if control > self.control_capacity {
            self.control_capacity = control.next_power_of_two();
            self.control = control_buffer(device, self.control_capacity);
            moved = true;
        }
        if dispatches > self.dispatch_capacity {
            self.dispatch_capacity = dispatches.next_power_of_two();
            self.dispatch = dispatch_buffer(device, self.dispatch_capacity);
        }
        if draws > self.draw_info_capacity {
            self.draw_info_capacity = draws.next_power_of_two();
            self.draw_info = draw_info_buffer(
                device,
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
        if self.cull_group.is_some() && self.built_for == wanted {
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
                    resource: entire(&self.draw_info),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(
                        pyramid.unwrap_or(&self.empty_pyramid),
                    ),
                },
            ],
        }));
        let tables = [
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
        ];
        self.draw_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet draw"),
            layout: &self.draw_layout,
            entries: &tables,
        }));
        self.shadow_draw_group = arena.shadow_stream().map(|stream| {
            let mut entries = tables.clone();
            entries[6].resource = entire(stream);
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee meshlet shadow draw"),
                layout: &self.draw_layout,
                entries: &entries,
            })
        });
    }

    /// Records the frustum and cone culling: the instance pass, then the meshlet pass over
    /// whatever it left, dispatched from the count the GPU itself wrote, then the compaction
    /// of what that kept.
    pub fn record_cull(&self, encoder: &mut wgpu::CommandEncoder, frame: &MeshletFrame) {
        let Some(group) = self.cull_group.as_ref().filter(|_| !frame.is_empty()) else {
            return;
        };
        // No meshlet is kept yet, in any view or phase.
        if frame.marks.1 > 0 {
            encoder.clear_buffer(
                &self.control,
                u64::from(frame.marks.0) * 4,
                Some(u64::from(frame.marks.1) * 4),
            );
        }
        // Every view's instance cull, in one pass: they write different blocks and read the
        // same instances, so nothing here depends on anything else here.
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee instance cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.instance_cull);
            for view in 0..frame.views {
                pass.set_bind_group(0, group, &[self.cull_offset(view, 0)]);
                pass.dispatch_workgroups(frame.instance_groups, 1, 1);
            }
        }
        // What each of them found, into the arguments the pass below is dispatched with. A
        // pass cannot dispatch from a buffer it writes, so the count crosses in a copy.
        for view in 0..frame.views {
            encoder.copy_buffer_to_buffer(
                &self.control,
                self.control_offset(view) + CONTROL_MESHLET_DISPATCH * 4,
                &self.dispatch,
                u64::from(view) * DISPATCH_BYTES,
                4,
            );
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee meshlet cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.meshlet_cull);
        for view in 0..frame.views {
            pass.set_bind_group(0, group, &[self.cull_offset(view, 0)]);
            pass.dispatch_workgroups_indirect(&self.dispatch, u64::from(view) * DISPATCH_BYTES);
        }
        drop(pass);
        self.record_compact(encoder, frame, 0..frame.views, 0);
    }

    /// Writes the views' kept meshlets, for one phase, into their buckets' blocks in the
    /// frame's order, and sets the buckets' draws to them. A pass of its own, after the pass
    /// that marked them.
    fn record_compact(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &MeshletFrame,
        views: std::ops::Range<u32>,
        phase: u32,
    ) {
        let Some(group) = self.cull_group.as_ref() else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee meshlet compact"),
            timestamp_writes: None,
        });
        // Each pass over every view before the next, so the GPU has every view's chunks to
        // spread at once.
        let stages: [(&wgpu::ComputePipeline, u32); 3] = [
            (&self.compact_count, frame.compact_chunks),
            (&self.compact_scan, 1),
            (&self.compact_write, frame.compact_chunks),
        ];
        for (pipeline, groups) in stages {
            pass.set_pipeline(pipeline);
            for view in views.clone() {
                pass.set_bind_group(0, group, &[self.cull_offset(view, phase)]);
                pass.dispatch_workgroups(groups.max(1), 1, 1);
            }
        }
    }

    /// Where a view's control words start, in bytes.
    fn control_offset(&self, view: u32) -> u64 {
        u64::from(view) * CONTROL_WORDS * 4
    }

    /// The dynamic offset of a view's cull uniform, for the first or the deferred pass.
    fn cull_offset(&self, view: u32, phase: u32) -> u32 {
        u32::try_from((u64::from(view) * 2 + u64::from(phase)) * self.cull_stride)
            .expect("the uniform is small")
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
        // Only the camera view defers, and its control block is where the meshlet pass counted
        // the workgroups this one needs. The last triple of the dispatch buffer is its own.
        let deferred = u64::from(frame.views) * DISPATCH_BYTES;
        encoder.copy_buffer_to_buffer(
            &self.control,
            CONTROL_DEFERRED_DISPATCH * 4,
            &self.dispatch,
            deferred,
            4,
        );
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee deferred meshlet cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.deferred_cull);
        pass.set_bind_group(0, group, &[self.cull_offset(0, 1)]);
        pass.dispatch_workgroups_indirect(&self.dispatch, deferred);
        drop(pass);
        self.record_compact(encoder, frame, 0..1, 1);
    }

    /// Draws one bucket in one phase. The caller has already bound the frame and the bucket's
    /// material, and set the pipeline.
    ///
    /// `tasks` draws it with the mesh-shader pipeline, whose arguments the same entry holds as
    /// a task dispatch rather than as vertices and instances. The deferred phase is always the
    /// compute path, because a task shader cannot be re-run half way through a frame.
    pub fn draw_bucket(&self, pass: &mut wgpu::RenderPass<'_>, entry: u32, tasks: bool) {
        self.draw_entry(pass, entry, tasks, &self.draw_group);
    }

    /// EXPERIMENT 33d: a shadow view's bucket, from the shadow stream where it is kept.
    pub fn draw_shadow_bucket(&self, pass: &mut wgpu::RenderPass<'_>, entry: u32, tasks: bool) {
        match self.shadow_draw_group.is_some() {
            true => self.draw_entry(pass, entry, tasks, &self.shadow_draw_group),
            false => self.draw_entry(pass, entry, tasks, &self.draw_group),
        }
    }

    /// Lays the mesh-shader path's grids out in rows of `width` workgroups rather than the
    /// device's widest, so a test can make a bucket span rows; `None` puts the device's back.
    pub fn set_mesh_row_width(&mut self, device: &wgpu::Device, width: Option<u32>) {
        self.mesh_row = width.unwrap_or(u32::MAX).clamp(1, mesh_grid_width(device));
    }

    /// The entry of one (view, phase, bucket), which is how the arguments and the per-draw
    /// uniforms are laid out.
    pub fn entry(frame: &MeshletFrame, view: u32, phase: u32, bucket: u32) -> u32 {
        (view * 2 + phase) * frame.buckets + bucket
    }

    fn draw_entry(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        entry: u32,
        tasks: bool,
        group: &Option<wgpu::BindGroup>,
    ) {
        let Some(group) = group.as_ref() else {
            return;
        };
        let offset = u32::try_from(u64::from(entry) * self.draw_info_stride)
            .expect("the draw info buffer is small");
        pass.set_bind_group(3, group, &[offset]);
        if tasks {
            pass.draw_mesh_tasks_indirect(
                &self.draw_info,
                u64::from(entry) * self.draw_info_stride + DRAW_INFO_TASKS,
            );
        } else {
            pass.draw_indirect(&self.draws, u64::from(entry) * DRAW_ARGS_BYTES);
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
    /// A cascade's receivers and how far its shadows fall: a draw whose shadow cannot fall
    /// into the slice the camera reads the cascade for is not drawn into it.
    pub receivers: Option<(
        crate::shadows::CascadeReceivers,
        crate::shadows::ShadowSweep,
    )>,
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

/// The widest a mesh grid's rows may be on `device`.
fn mesh_grid_width(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_mesh_workgroups_per_dimension
        .clamp(1, MAX_GRID_WIDTH)
}

/// The per-draw uniforms, which hold the mesh-shader path's draw arguments too: the cull
/// writes those (storage), the draw launches from them (indirect) and the mesh shaders read
/// them back (uniform). A pass that writes it is never one that draws from it.
fn draw_info_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet draws"),
        size: size.max(256),
        usage: wgpu::BufferUsages::UNIFORM
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST,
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
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn dispatch_buffer(device: &wgpu::Device, triples: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet dispatch"),
        size: u64::from(triples) * DISPATCH_BYTES,
        // Storage as well: the cull counts the mesh-shader path's workgroups into one of these
        // as it appends. A compute pass that writes it is never the pass that dispatches from
        // it, which is what keeps the two usages apart.
        usage: wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST,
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
            storage(8, false),
            wgpu::BindGroupLayoutEntry {
                binding: 9,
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

fn draw_layout(device: &wgpu::Device, mesh_shaders: bool) -> wgpu::BindGroupLayout {
    // A mesh shader emits the vertices a vertex shader would, from the same tables, so where
    // the adapter has one every entry is visible to that stage too. Asking for the stage on an
    // adapter without the feature is a validation error, which is what the flag is for.
    let stages = if mesh_shaders {
        wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::MESH
    } else {
        wgpu::ShaderStages::VERTEX
    };
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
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
                visibility: stages,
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
        // The cull uniform is std140-shaped: six planes, five vec4s, a matrix, then six
        // receiver planes, the sweep and the compaction's words.
        assert_eq!(size_of::<CullUniform>(), 96 + 80 + 64 + 96 + 16 + 16 + 16);
        assert_eq!(size_of::<DrawInfo>(), 32);
        assert_eq!(
            DRAW_INFO_TASKS as usize,
            std::mem::offset_of!(DrawInfo, tasks)
        );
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
        assert_eq!(
            CONTROL_OCCLUDED,
            CONTROL_VISIBLE + 1,
            "the counters are adjacent"
        );
        assert_eq!(CONTROL_WORDS as usize, CONTROL_OCCLUDED + 1);
    }
}
