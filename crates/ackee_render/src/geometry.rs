//! The geometry arena: every static mesh's vertices, indices and meshlets in a handful of
//! storage buffers, so a pass that has no draw to hang a binding off can still read them.
//!
//! Two features need this and want the same bytes. A ray comes back with an instance, a
//! primitive and two barycentrics, and has to find the triangle from those numbers alone
//! ([`crate::ray_scene`]). A meshlet cull comes back with an object and a meshlet index, and
//! has to find the meshlet's vertices the same way ([`crate::meshlets`]). Keeping one copy for
//! both is the whole point: a scene that traces *and* drives itself would otherwise hold every
//! mesh three times over.
//!
//! The arena is five regions with a free list each:
//!
//! - **vertices**, [`ARENA_VERTEX_FLOATS`] floats each, in the layout `Vertex` in
//!   `renderer.rs` declares. A BLAS is built straight out of this region, which is why it is
//!   floats rather than a struct: a WGSL struct of the engine's 56-byte vertex would be padded
//!   to 64 and stop matching the buffer.
//! - **indices**, one `u32` each, mesh-local, so a BLAS built from a range passes
//!   `first_vertex` and the shader adds it back.
//! - **meshlet descriptors**, one [`crate::meshlets::MeshletGpu`] each.
//! - **meshlet vertices**, one `u32` each: the mesh-local vertex index a meshlet's local index
//!   resolves to.
//! - **meshlet triangles**, one `u32` per four local indices, packed a byte each.
//!
//! The arena keeps the ranges it gave each mesh ([`MeshPlacement`]), and it is the mesh's only
//! copy (Phase 33a): the vertex path draws from the arena's slices too ([`MeshBuffers`]), which
//! is why the vertex region carries `VERTEX` and the index region `INDEX`. A slice starting at
//! the mesh's first vertex is all a draw needs, because its indices are mesh-local; the draw
//! calls, the indirect arguments and `vertex_index` in every shader are what they were when
//! each mesh had buffers of its own.
//!
//! **One owner** ([ADR 0065](../../../docs/adr/0065-the-geometry-arena-has-one-owner.md)): the
//! arena belongs to the frame -- the draw is what reserves posed copies and terrain grids in it,
//! grows it and bumps its generation -- so an upload does not write to it. It queues its
//! vertices, indices and meshlets as an [`ArenaUpload`], and the frame places what was queued
//! before it draws, in the order it was queued, which is the order the uploads used to write
//! in. A mesh's ranges are therefore the arena's to know, not the mesh's.
//!
//! Ranges come from free lists, so replacing a mesh reuses the space the old one had. Growing
//! a region reallocates it, which bumps [`GeometryArena::generation`] — every bind group and
//! every acceleration structure built against the old buffer is then stale.
//!
//! **A ceiling, not a panic.** A region is one buffer, bound whole, so it can grow only as far
//! as the device's largest buffer and storage binding (2 GiB on a desktop GPU, which the
//! renderer asks for; 128 MiB at the WebGPU floor). A mesh whose copy would take a region past
//! that is not placed: the frame builds it a vertex and an index buffer of its own from the
//! bytes the upload queued (the arena's *overflow*), it draws from those on the vertex path as
//! every mesh did before the arena, and it is left out of the ray scene and the GPU-driven
//! cull. The arena says so once, with how much it holds. A posed character or a traced terrain
//! tile that would not fit is skinned in the vertex shader or left untraced the same way.
//!
//! The arena follows the adapter, not the tier, so a renderer switched to the Downlevel tier
//! draws from it as well; a device that has no arena at all (no ray queries and no GPU-driven
//! path, every Downlevel-only one) gives each mesh its own buffers at upload, as before.

use std::collections::HashMap;

use ackee_core::Handle;

use crate::GpuMesh;

/// Floats per arena vertex. Must match `Vertex` in `renderer.rs` and `ray_vertex` in
/// `common/ray_scene.wgsl`: position (3), normal (3), uv (2), tangent (4), uv1 (2).
pub(crate) const ARENA_VERTEX_FLOATS: u32 = 14;
/// Bytes per arena vertex, which is also the BLAS vertex stride.
pub(crate) const ARENA_VERTEX_STRIDE: u64 = ARENA_VERTEX_FLOATS as u64 * 4;

/// Vertices the arena starts with, and the smallest it grows by.
const ARENA_MIN_VERTICES: u32 = 4096;
/// Indices the arena starts with.
const ARENA_MIN_INDICES: u32 = 8192;

/// A mesh's second copy, waiting for the frame to place it in the arena.
#[derive(Debug)]
pub(crate) struct ArenaUpload {
    pub mesh: Handle<GpuMesh>,
    /// [`ARENA_VERTEX_FLOATS`] floats a vertex.
    pub vertices: Vec<u8>,
    /// Mesh-local.
    pub indices: Vec<u32>,
    /// Its meshlets, where the GPU-driven path draws it.
    pub meshlets: Option<ackee_asset::meshlets::MeshletData>,
}

/// What an upload asks of the arena, in the order the uploads were made.
#[derive(Debug)]
pub(crate) enum ArenaCommand {
    /// A new mesh's copy.
    Place(ArenaUpload),
    /// A mesh replaced in place (hot reload): `to` takes the ranges `from` was placed in, and
    /// gives its old ones back.
    Replace {
        from: Handle<GpuMesh>,
        to: Handle<GpuMesh>,
    },
    /// A mesh freed ([`crate::Renderer::remove_mesh`]): its ranges go back to the free lists.
    Remove(Handle<GpuMesh>),
}

/// Where a mesh sits in the arena: what its BLAS is built from, what a hit reads its normals,
/// tangents and UVs through, and what a meshlet draw fetches vertices from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MeshPlacement {
    pub vertices: Option<ArenaRange>,
    /// Its meshlets. `None` for a skinned mesh, which stays on the vertex path, and on a
    /// device without the GPU-driven path.
    pub meshlets: Option<MeshletRange>,
}

/// Where a mesh sits in the [`GeometryArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ArenaRange {
    /// First vertex, counted in vertices.
    pub vertex_offset: u32,
    pub vertex_count: u32,
    /// First index, counted in indices. The values stored are mesh-local, so a BLAS built from
    /// this range passes `first_vertex: vertex_offset` and the shader adds it back by hand.
    pub index_offset: u32,
    pub index_count: u32,
}

/// A free run of slots, counted in elements.
#[derive(Debug, Clone, Copy)]
struct Run {
    start: u32,
    len: u32,
}

/// Which elements of a region are in use: everything below `used` except the runs in `free`.
#[derive(Debug, Default)]
struct FreeList {
    /// The first element past everything handed out.
    used: u32,
    /// Holes below `used`, sorted by start and never touching each other.
    free: Vec<Run>,
}

impl FreeList {
    /// A run of `count` elements, from a hole if one fits and otherwise past `used`. First
    /// fit: the list is short (it only grows when a mesh is replaced by a smaller one), and
    /// first fit keeps the order the arena was filled in, so a rebuild is deterministic.
    fn allocate(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        if let Some(index) = self.free.iter().position(|run| run.len >= count) {
            let run = self.free[index];
            if run.len == count {
                self.free.remove(index);
            } else {
                self.free[index] = Run {
                    start: run.start + count,
                    len: run.len - count,
                };
            }
            return run.start;
        }
        let start = self.used;
        self.used += count;
        start
    }

    /// Gives a run back, merging it with the runs on either side.
    fn free(&mut self, start: u32, count: u32) {
        if count == 0 {
            return;
        }
        // A run at the very end lowers the used mark instead of joining the list, together
        // with any holes it now touches, so an arena filled and emptied goes back to empty.
        if start + count == self.used {
            self.used = start;
            while let Some(index) = self
                .free
                .iter()
                .position(|run| run.start + run.len == self.used)
            {
                self.used = self.free.remove(index).start;
            }
            return;
        }
        let index = self.free.partition_point(|run| run.start < start);
        self.free.insert(index, Run { start, len: count });
        // Merge with the next run, then with the previous one.
        if index + 1 < self.free.len()
            && self.free[index].start + self.free[index].len == self.free[index + 1].start
        {
            self.free[index].len += self.free[index + 1].len;
            self.free.remove(index + 1);
        }
        if index > 0
            && self.free[index - 1].start + self.free[index - 1].len == self.free[index].start
        {
            self.free[index - 1].len += self.free[index].len;
            self.free.remove(index);
        }
    }
}

/// A growable buffer of fixed-size elements with a free list.
#[derive(Debug)]
struct Region {
    buffer: wgpu::Buffer,
    element_size: u64,
    /// Elements the buffer holds.
    capacity: u32,
    slots: FreeList,
    label: &'static str,
    /// Whether an acceleration structure is built from this region, which is a usage flag the
    /// device refuses without ray queries. Kept per region rather than passed in, because a
    /// region that grows has to reallocate with the flags it was made with.
    blas_input: bool,
    /// Anything else this region is used as. The vertices are drawn from directly — a skinned
    /// mesh's posed copy lives here and is bound as an ordinary vertex buffer — so they carry
    /// `VERTEX` as well.
    extra: wgpu::BufferUsages,
    /// The most elements the buffer may ever hold: the device's buffer and binding limit.
    limit: u32,
}

impl Region {
    fn new(
        device: &wgpu::Device,
        label: &'static str,
        element_size: u64,
        capacity: u32,
        blas_input: bool,
        extra: wgpu::BufferUsages,
    ) -> Self {
        let limit = u32::try_from(region_byte_limit(device) / element_size).unwrap_or(u32::MAX);
        Self {
            limit,
            buffer: create_arena_buffer(
                device,
                label,
                element_size * u64::from(capacity),
                blas_input,
                extra,
            ),
            element_size,
            capacity,
            slots: FreeList::default(),
            label,
            blas_input,
            extra,
        }
    }

    /// A run of `count` elements, growing the buffer when the free list has to reach past it.
    /// Returns the offset and whether the buffer was reallocated. Growth doubles, up to the
    /// region's limit; a caller asks [`Region::fits`] first.
    fn allocate(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, count: u32) -> (u32, bool) {
        let start = self.slots.allocate(count);
        if start + count <= self.capacity {
            return (start, false);
        }
        let needed = start + count;
        self.grow(
            device,
            queue,
            needed.next_power_of_two().min(self.limit).max(needed),
        );
        (start, true)
    }

    /// Whether `count` more elements fit under the region's limit. Conservative: it asks
    /// about the mark everything handed out sits below, not about the holes under it, because
    /// a request that fits a hole fits this too.
    fn fits(&self, count: u64) -> bool {
        u64::from(self.slots.used) + count <= u64::from(self.limit)
    }

    /// Reallocates to `capacity` elements, copying what is there.
    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, capacity: u32) {
        let bigger = create_arena_buffer(
            device,
            self.label,
            self.element_size * u64::from(capacity),
            self.blas_input,
            self.extra,
        );
        // The whole old buffer: `slots.used` already counts the run this growth is for, which
        // has not been written yet.
        let kept = self.buffer.size().min(bigger.size());
        if kept > 0 {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee arena growth"),
            });
            encoder.copy_buffer_to_buffer(&self.buffer, 0, &bigger, 0, kept);
            queue.submit([encoder.finish()]);
        }
        self.buffer = bigger;
        self.capacity = capacity;
    }

    /// Gives a run of `count` elements at `start` back to the free list.
    fn free(&mut self, start: u32, count: u32) {
        self.slots.free(start, count);
    }

    fn write(&self, queue: &wgpu::Queue, offset: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, u64::from(offset) * self.element_size, bytes);
        }
    }
}

/// The most bytes one region of the arena may hold on `device`: its largest buffer and its
/// largest storage binding, whichever is smaller (the vertex region is bound whole), rounded
/// down to whole words.
fn region_byte_limit(device: &wgpu::Device) -> u64 {
    let limits = device.limits();
    limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size)
        & !3
}

fn create_arena_buffer(
    device: &wgpu::Device,
    label: &'static str,
    size: u64,
    blas_input: bool,
    extra: wgpu::BufferUsages,
) -> wgpu::Buffer {
    // `BLAS_INPUT` is a ray-tracing usage and a device without the feature refuses a buffer
    // that asks for it. The arena outlived that assumption when the meshlet path started
    // filling it too, so it is asked for where a BLAS is actually built and nowhere else.
    let mut usage = wgpu::BufferUsages::STORAGE
        | wgpu::BufferUsages::COPY_DST
        | wgpu::BufferUsages::COPY_SRC
        | extra;
    usage.set(wgpu::BufferUsages::BLAS_INPUT, blas_input);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(4),
        usage,
        mapped_at_creation: false,
    })
}

/// Every mesh's vertices and indices in two storage buffers a ray can read.
#[derive(Debug)]
pub(crate) struct GeometryArena {
    vertices: Region,
    indices: Region,
    /// One [`crate::meshlets::MeshletGpu`] per entry.
    meshlets: Region,
    /// One arena vertex index per entry.
    meshlet_vertices: Region,
    /// Four local triangle indices per entry, a byte each.
    meshlet_triangles: Region,
    /// Bumped whenever a buffer is reallocated, so the bind group and every BLAS built from
    /// the old buffer are rebuilt.
    generation: u64,
    /// Meshes left unplaced because their copy would take a region past the device's limit,
    /// and whether that has been said yet.
    unplaced: u32,
    /// Where each placed mesh sits.
    placements: HashMap<Handle<GpuMesh>, MeshPlacement>,
    /// The meshes past the ceiling, in buffers of their own (Phase 33a).
    overflow: HashMap<Handle<GpuMesh>, Overflow>,
    /// EXPERIMENT 33d: positions and UVs again, eight floats a vertex, at the vertices' own
    /// offsets, for the meshlet shadow pass to fetch (`ACKEE_SHADOW_STREAM=on`).
    shadow_stream: Option<(wgpu::Buffer, u32)>,
}

/// EXPERIMENT 33d: floats per vertex in the shadow stream.
pub(crate) const SHADOW_STREAM_FLOATS: u32 = 8;

/// EXPERIMENT 33d: whether the shadow stream is kept.
pub(crate) fn shadow_stream_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("ACKEE_SHADOW_STREAM").is_ok_and(|v| v == "on"))
}

fn shadow_stream_buffer(device: &wgpu::Device, vertices: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee arena shadow stream"),
        size: (u64::from(vertices) * u64::from(SHADOW_STREAM_FLOATS) * 4).max(4),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// A mesh the arena could not place, in buffers of its own.
#[derive(Debug)]
struct Overflow {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    vertex_count: u32,
    index_count: u32,
}

/// Where a draw finds a mesh's vertices and indices (Phase 33a): its slices of the arena, the
/// arena's overflow, or, on a device without an arena, the mesh's own buffers.
///
/// Both are bound as slices that start at the mesh, so a mesh-local index lands on its vertex
/// and a draw is issued exactly as it was when every mesh had buffers of its own: from index 0,
/// with no base vertex, and with the same `vertex_index` in the shader.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshBuffers<'a> {
    pub vertices: &'a wgpu::Buffer,
    /// First vertex, counted in [`ARENA_VERTEX_STRIDE`]-byte vertices.
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub indices: &'a wgpu::Buffer,
    /// First index, counted in `u32`s.
    pub first_index: u32,
    pub index_count: u32,
}

impl<'a> MeshBuffers<'a> {
    /// The vertices from the mesh's first on. `None` for a mesh without any, which draws
    /// nothing (a slice may not be empty).
    pub fn vertex_slice(&self) -> Option<wgpu::BufferSlice<'a>> {
        (self.vertex_count > 0).then(|| {
            self.vertices
                .slice(u64::from(self.first_vertex) * ARENA_VERTEX_STRIDE..)
        })
    }

    /// The mesh's indices and nothing past them. `None` for a mesh without any.
    pub fn index_slice(&self) -> Option<wgpu::BufferSlice<'a>> {
        (self.index_count > 0).then(|| {
            let first = u64::from(self.first_index) * 4;
            self.indices
                .slice(first..first + u64::from(self.index_count) * 4)
        })
    }
}

impl GeometryArena {
    /// `traces` where the device builds acceleration structures from the arena, which is the
    /// only reason its vertices and indices carry a ray-tracing usage flag. The meshlet tables
    /// never do: nothing traces a meshlet.
    pub fn new(device: &wgpu::Device, traces: bool) -> Self {
        Self {
            vertices: Region::new(
                device,
                "ackee arena vertices",
                4,
                ARENA_MIN_VERTICES * ARENA_VERTEX_FLOATS,
                traces,
                // A skinned mesh's posed copy is written here by the skinning pass and then
                // drawn from here, through the ordinary vertex path.
                wgpu::BufferUsages::VERTEX,
            ),
            indices: Region::new(
                device,
                "ackee arena indices",
                4,
                ARENA_MIN_INDICES,
                traces,
                // The vertex path draws a placed mesh's slice of it (Phase 33a).
                wgpu::BufferUsages::INDEX,
            ),
            meshlets: Region::new(
                device,
                "ackee arena meshlets",
                size_of::<crate::meshlets::MeshletGpu>() as u64,
                ARENA_MIN_MESHLETS,
                false,
                wgpu::BufferUsages::empty(),
            ),
            meshlet_vertices: Region::new(
                device,
                "ackee arena meshlet vertices",
                4,
                ARENA_MIN_MESHLETS * 32,
                false,
                wgpu::BufferUsages::empty(),
            ),
            meshlet_triangles: Region::new(
                device,
                "ackee arena meshlet triangles",
                4,
                ARENA_MIN_MESHLETS * 32,
                false,
                wgpu::BufferUsages::empty(),
            ),
            generation: 0,
            unplaced: 0,
            placements: HashMap::new(),
            overflow: HashMap::new(),
            shadow_stream: shadow_stream_on().then(|| {
                (
                    shadow_stream_buffer(device, ARENA_MIN_VERTICES),
                    ARENA_MIN_VERTICES,
                )
            }),
        }
    }

    /// EXPERIMENT 33d: the shadow stream, where it is kept.
    pub fn shadow_stream(&self) -> Option<&wgpu::Buffer> {
        self.shadow_stream.as_ref().map(|(buffer, _)| buffer)
    }

    /// EXPERIMENT 33d: a placed mesh's positions and UVs into the shadow stream.
    fn write_shadow_stream(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        range: &ArenaRange,
        vertices: &[u8],
    ) {
        let Some((buffer, capacity)) = self.shadow_stream.as_mut() else {
            return;
        };
        let needed = range.vertex_offset + range.vertex_count;
        if needed > *capacity {
            tracing::info!(vertices = needed, "EXPERIMENT 33d: the shadow stream grows");
            let grown = needed.next_power_of_two();
            let bigger = shadow_stream_buffer(device, grown);
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, 0, &bigger, 0, buffer.size());
            queue.submit([encoder.finish()]);
            *buffer = bigger;
            *capacity = grown;
            self.generation += 1;
        }
        let floats: &[f32] = bytemuck::cast_slice(vertices);
        let stream: Vec<f32> = floats
            .as_chunks::<{ ARENA_VERTEX_FLOATS as usize }>()
            .0
            .iter()
            .flat_map(|v| [v[0], v[1], v[2], v[6], v[7], v[12], v[13], 0.0])
            .collect();
        queue.write_buffer(
            buffer,
            u64::from(range.vertex_offset) * u64::from(SHADOW_STREAM_FLOATS) * 4,
            bytemuck::cast_slice(&stream),
        );
    }

    /// Where the vertex path finds `mesh`'s vertices and indices: its slices of the arena, or
    /// the overflow buffers the frame built it past the ceiling. `None` for a mesh the arena
    /// has never been given.
    pub fn buffers(&self, mesh: Handle<GpuMesh>) -> Option<MeshBuffers<'_>> {
        if let Some(range) = self.placements.get(&mesh).and_then(|p| p.vertices) {
            return Some(MeshBuffers {
                vertices: &self.vertices.buffer,
                first_vertex: range.vertex_offset,
                vertex_count: range.vertex_count,
                indices: &self.indices.buffer,
                first_index: range.index_offset,
                index_count: range.index_count,
            });
        }
        self.overflow.get(&mesh).map(|own| MeshBuffers {
            vertices: &own.vertices,
            first_vertex: 0,
            vertex_count: own.vertex_count,
            indices: &own.indices,
            first_index: 0,
            index_count: own.index_count,
        })
    }

    /// The overflow: how many meshes the frame built buffers of their own for, past the
    /// ceiling, and the bytes those take.
    pub fn overflow_report(&self) -> (u32, u64) {
        let bytes = self
            .overflow
            .values()
            .map(|own| own.vertices.size() + own.indices.size())
            .sum();
        (self.overflow.len() as u32, bytes)
    }

    /// The bytes the regions hold: everything handed out, holes included.
    pub fn held_bytes(&self) -> u64 {
        [
            &self.vertices,
            &self.indices,
            &self.meshlets,
            &self.meshlet_vertices,
            &self.meshlet_triangles,
        ]
        .iter()
        .map(|region| u64::from(region.slots.used) * region.element_size)
        .sum()
    }

    /// The bytes every region's buffer takes on the GPU, held or not: what the arena costs.
    pub fn allocated_bytes(&self) -> u64 {
        [
            &self.vertices,
            &self.indices,
            &self.meshlets,
            &self.meshlet_vertices,
            &self.meshlet_triangles,
        ]
        .iter()
        .map(|region| region.buffer.size())
        .sum()
    }

    /// Buffers of a mesh's own, for one the arena cannot place: made from the bytes the upload
    /// queued, as `upload_mesh` made every mesh's before the arena became the only copy.
    fn build_overflow(device: &wgpu::Device, upload: &ArenaUpload) -> Overflow {
        use wgpu::util::DeviceExt as _;
        // Storage as well, as an arena slice is: the voxelizer reads a mesh's triangles there.
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee mesh vertices (past the arena)"),
            contents: &upload.vertices,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee mesh indices (past the arena)"),
            contents: bytemuck::cast_slice(&upload.indices),
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE,
        });
        Overflow {
            vertices,
            indices,
            vertex_count: (upload.vertices.len() as u64 / ARENA_VERTEX_STRIDE) as u32,
            index_count: upload.indices.len() as u32,
        }
    }

    /// Whether the vertex region can take `vertices` more without growing past what the device
    /// will bind.
    ///
    /// Conservative: it asks about the mark everything handed out sits below, not about the
    /// holes under it, because a request that fits a hole fits this too. A caller told `false`
    /// does without the copy rather than being handed one the next bind group would refuse.
    pub fn fits_vertices(&self, vertices: u32) -> bool {
        self.vertices
            .fits(u64::from(vertices) * u64::from(ARENA_VERTEX_FLOATS))
    }

    /// Whether a mesh of `vertices` and `indices`, and its meshlet tables where it has them,
    /// fits under every region's limit.
    fn fits_upload(&self, upload: &ArenaUpload) -> bool {
        let fits_mesh = self.vertices.fits(upload.vertices.len() as u64 / 4)
            && self.indices.fits(upload.indices.len() as u64);
        let fits_meshlets = upload.meshlets.as_ref().is_none_or(|data| {
            self.meshlets.fits(data.meshlets.len() as u64)
                && self.meshlet_vertices.fits(data.vertices.len() as u64)
                && self
                    .meshlet_triangles
                    .fits(data.triangles.len().div_ceil(4) as u64)
        });
        fits_mesh && fits_meshlets
    }

    /// The bytes the vertex region holds and may hold: what the arena says when it is full.
    pub fn vertex_bytes(&self) -> (u64, u64) {
        (
            u64::from(self.vertices.slots.used) * 4,
            u64::from(self.vertices.limit) * 4,
        )
    }

    pub fn vertex_buffer(&self) -> &wgpu::Buffer {
        &self.vertices.buffer
    }

    pub fn index_buffer(&self) -> &wgpu::Buffer {
        &self.indices.buffer
    }

    /// Bumped when either buffer is reallocated: bind groups and BLASes made before it are
    /// stale.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Space for `source.vertex_count` vertices, for something that fills them on the GPU: a
    /// skinned mesh's pose or a terrain tile's grid. The indices come from `source`, which is
    /// what makes a posed mesh share its topology with the one it was posed from.
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &ArenaRange,
    ) -> ArenaRange {
        let floats = source.vertex_count * ARENA_VERTEX_FLOATS;
        let (float_offset, grew) = self.vertices.allocate(device, queue, floats);
        if grew {
            self.generation += 1;
        }
        ArenaRange {
            vertex_offset: float_offset / ARENA_VERTEX_FLOATS,
            vertex_count: source.vertex_count,
            index_offset: source.index_offset,
            index_count: source.index_count,
        }
    }

    /// Appends a mesh. `vertices` is [`ARENA_VERTEX_FLOATS`] floats per vertex and `indices`
    /// are mesh-local.
    pub fn insert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[u8],
        indices: &[u32],
    ) -> ArenaRange {
        let floats = u32::try_from(vertices.len() / 4).expect("mesh has too many vertices");
        let vertex_count = floats / ARENA_VERTEX_FLOATS;
        let index_count = u32::try_from(indices.len()).expect("mesh has too many indices");
        let (float_offset, grew_vertices) = self.vertices.allocate(device, queue, floats);
        let (index_offset, grew_indices) = self.indices.allocate(device, queue, index_count);
        if grew_vertices || grew_indices {
            self.generation += 1;
        }
        self.vertices.write(queue, float_offset, vertices);
        self.indices
            .write(queue, index_offset, bytemuck::cast_slice(indices));
        ArenaRange {
            vertex_offset: float_offset / ARENA_VERTEX_FLOATS,
            vertex_count,
            index_offset,
            index_count,
        }
    }

    /// Gives back space that came from [`GeometryArena::reserve`]: the vertices alone.
    ///
    /// A reserved range carries the *source* mesh's index range, because a posed copy shares
    /// the topology it was posed from and never got indices of its own. Handing those back
    /// would free a run the source mesh is still drawing with, so this frees what was really
    /// allocated and nothing else.
    pub fn remove_reserved(&mut self, range: ArenaRange) {
        self.vertices.free(
            range.vertex_offset * ARENA_VERTEX_FLOATS,
            range.vertex_count * ARENA_VERTEX_FLOATS,
        );
    }

    /// Gives a mesh's space back (a replaced mesh; nothing else frees one).
    pub fn remove(&mut self, range: ArenaRange) {
        self.vertices.free(
            range.vertex_offset * ARENA_VERTEX_FLOATS,
            range.vertex_count * ARENA_VERTEX_FLOATS,
        );
        self.indices.free(range.index_offset, range.index_count);
    }
}

/// Where a mesh's meshlets sit in the arena, or nothing for a mesh that has none: a skinned
/// one, which stays on the vertex path, or one uploaded before the arena existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MeshletRange {
    /// First descriptor, counted in descriptors.
    pub offset: u32,
    pub count: u32,
    /// First entry of the mesh's run in the meshlet vertex table, counted in entries. The
    /// descriptors' own `vertex_offset` is relative to this, so a mesh's table is written once
    /// and never patched.
    pub vertex_offset: u32,
    pub vertex_count: u32,
    /// First word of the mesh's run in the triangle table, counted in words (four local
    /// indices each).
    pub triangle_offset: u32,
    pub triangle_words: u32,
}

/// Meshlet descriptors the arena starts with.
const ARENA_MIN_MESHLETS: u32 = 1024;

impl GeometryArena {
    pub fn meshlet_buffer(&self) -> &wgpu::Buffer {
        &self.meshlets.buffer
    }

    pub fn meshlet_vertex_buffer(&self) -> &wgpu::Buffer {
        &self.meshlet_vertices.buffer
    }

    pub fn meshlet_triangle_buffer(&self) -> &wgpu::Buffer {
        &self.meshlet_triangles.buffer
    }

    /// Appends a mesh's meshlets: the descriptors, the vertex table and the triangle table.
    ///
    /// The descriptors are written with their offsets already shifted into the arena, so a
    /// shader reads a meshlet's tables without knowing which mesh it came from. The triangle
    /// table is padded to a whole word per mesh, which the cooked data already is.
    pub fn insert_meshlets(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &ackee_asset::meshlets::MeshletData,
        mesh: &ArenaRange,
    ) -> MeshletRange {
        let count = u32::try_from(data.meshlets.len()).expect("a mesh has few enough meshlets");
        let vertex_count = u32::try_from(data.vertices.len()).expect("few enough entries");
        let mut triangles = data.triangles.clone();
        while !triangles.len().is_multiple_of(4) {
            triangles.push(0);
        }
        let triangle_words = u32::try_from(triangles.len() / 4).expect("few enough words");

        let (offset, grew_meshlets) = self.meshlets.allocate(device, queue, count);
        let (vertex_offset, grew_vertices) =
            self.meshlet_vertices.allocate(device, queue, vertex_count);
        let (triangle_offset, grew_triangles) =
            self.meshlet_triangles
                .allocate(device, queue, triangle_words);
        if grew_meshlets || grew_vertices || grew_triangles {
            self.generation += 1;
        }

        let descriptors: Vec<crate::meshlets::MeshletGpu> = data
            .meshlets
            .iter()
            .map(|m| crate::meshlets::MeshletGpu {
                center: m.center,
                radius: m.radius,
                cone_axis: m.cone_axis,
                cone_cutoff: m.cone_cutoff,
                // Shifted into the arena here, so the shader adds nothing back. The mesh's own
                // vertices are found through `mesh.vertex_offset` for the same reason.
                vertex_offset: vertex_offset + m.vertex_offset,
                triangle_offset: triangle_offset * 4 + m.triangle_offset,
                vertex_count: m.vertex_count,
                triangle_count: m.triangle_count,
            })
            .collect();
        // The mesh's own vertex table entries are mesh-local; shift them to the arena.
        let table: Vec<u32> = data
            .vertices
            .iter()
            .map(|&v| v + mesh.vertex_offset)
            .collect();
        self.meshlets
            .write(queue, offset, bytemuck::cast_slice(&descriptors));
        self.meshlet_vertices
            .write(queue, vertex_offset, bytemuck::cast_slice(&table));
        self.meshlet_triangles
            .write(queue, triangle_offset, &triangles);
        MeshletRange {
            offset,
            count,
            vertex_offset,
            vertex_count,
            triangle_offset,
            triangle_words,
        }
    }

    /// Gives a mesh's meshlet tables back (a replaced mesh; nothing else frees one).
    pub fn remove_meshlets(&mut self, range: MeshletRange) {
        self.meshlets.free(range.offset, range.count);
        self.meshlet_vertices
            .free(range.vertex_offset, range.vertex_count);
        self.meshlet_triangles
            .free(range.triangle_offset, range.triangle_words);
    }

    /// Carries out what the uploads queued, in order: a copy placed for every new mesh, and a
    /// replaced mesh's old ranges given back once its new ones are placed, which is the order
    /// the uploads wrote in when they wrote to the arena themselves.
    pub fn apply(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        commands: Vec<ArenaCommand>,
    ) {
        for command in commands {
            match command {
                ArenaCommand::Place(upload) => {
                    // Past the ceiling: buffers of the mesh's own, made here from the bytes
                    // the upload queued, and the vertex path.
                    if !self.fits_upload(&upload) {
                        if self.unplaced == 0 {
                            let (held, limit) = self.vertex_bytes();
                            tracing::warn!(
                                held_mib = held >> 20,
                                limit_mib = limit >> 20,
                                "the geometry arena is at this device's buffer limit; meshes                                  past it draw from their own buffers, untraced and outside the                                  GPU-driven cull (lower `mesh_quality` to load fewer levels)",
                            );
                        }
                        self.unplaced += 1;
                        self.overflow
                            .insert(upload.mesh, Self::build_overflow(device, &upload));
                        continue;
                    }
                    let range = self.insert(device, queue, &upload.vertices, &upload.indices);
                    self.write_shadow_stream(device, queue, &range, &upload.vertices);
                    let meshlets = upload
                        .meshlets
                        .as_ref()
                        .map(|data| self.insert_meshlets(device, queue, data, &range));
                    self.placements.insert(
                        upload.mesh,
                        MeshPlacement {
                            vertices: Some(range),
                            meshlets,
                        },
                    );
                }
                ArenaCommand::Replace { from, to } => {
                    if let Some(old) = self.placements.remove(&to) {
                        if let Some(range) = old.vertices {
                            self.remove(range);
                        }
                        if let Some(range) = old.meshlets {
                            self.remove_meshlets(range);
                        }
                    }
                    if let Some(new) = self.placements.remove(&from) {
                        self.placements.insert(to, new);
                    }
                    // The same for a mesh past the ceiling: its old buffers go, its new ones
                    // move to the handle everything names.
                    self.overflow.remove(&to);
                    if let Some(new) = self.overflow.remove(&from) {
                        self.overflow.insert(to, new);
                    }
                }
                ArenaCommand::Remove(mesh) => {
                    self.overflow.remove(&mesh);
                    if let Some(old) = self.placements.remove(&mesh) {
                        if let Some(range) = old.vertices {
                            self.remove(range);
                        }
                        if let Some(range) = old.meshlets {
                            self.remove_meshlets(range);
                        }
                    }
                }
            }
        }
    }

    /// How many meshes the arena has left unplaced at the device's limit.
    pub fn unplaced(&self) -> u32 {
        self.unplaced
    }

    /// Lowers every region's ceiling to `bytes`: for a test of a device at the WebGPU floor,
    /// which a desktop GPU never is.
    pub fn cap(&mut self, bytes: u64) {
        for region in [
            &mut self.vertices,
            &mut self.indices,
            &mut self.meshlets,
            &mut self.meshlet_vertices,
            &mut self.meshlet_triangles,
        ] {
            let elements = u32::try_from(bytes / region.element_size).unwrap_or(u32::MAX);
            region.limit = region.limit.min(elements).max(region.capacity);
        }
    }

    /// Where a mesh's copy sits, once the frame has placed it.
    pub fn placement(&self, mesh: Handle<GpuMesh>) -> MeshPlacement {
        self.placements.get(&mesh).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The free list is the part of the arena a mistake in would be hardest to see: a run
    /// handed out twice shows up as one mesh wearing another's triangles, and only in a
    /// reflection. It needs no GPU, so it is tested on its own.
    #[test]
    fn the_free_list_reuses_and_merges_runs() {
        let mut slots = FreeList::default();
        // Three runs in order.
        assert_eq!(slots.allocate(10), 0);
        assert_eq!(slots.allocate(10), 10);
        assert_eq!(slots.allocate(10), 20);
        assert_eq!(slots.used, 30);

        // Freeing the middle one leaves a hole the next fitting request takes.
        slots.free(10, 10);
        assert_eq!(slots.allocate(4), 10);
        assert_eq!(slots.allocate(6), 14, "the rest of the hole");
        assert_eq!(slots.used, 30, "nothing new was needed");

        // Two neighbouring holes become one big enough for a run neither could hold.
        slots.free(10, 4);
        slots.free(14, 6);
        assert_eq!(slots.free.len(), 1, "the holes merged");
        assert_eq!(slots.allocate(10), 10);

        // A run at the end gives its space back rather than joining the list, and takes the
        // holes it now touches with it.
        slots.free(10, 10);
        slots.free(20, 10);
        assert_eq!(slots.used, 10);
        assert!(slots.free.is_empty());

        // A run that fits nowhere goes past the mark, leaving the hole behind it.
        slots.free(0, 4);
        assert_eq!(slots.allocate(8), 10);
        assert_eq!(slots.allocate(4), 0, "the hole is still there");
        assert_eq!(slots.allocate(0), 0, "an empty run asks for nothing");
        assert_eq!(slots.used, 18);
    }
}
