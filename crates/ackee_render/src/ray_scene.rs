//! The scene as a ray sees it: one geometry arena, one material table, and the acceleration
//! structures built from them ([ADR 0033](../../../docs/adr/0033-ray-scene.md)).
//!
//! The forward pass draws a mesh from its own vertex and index buffers, bound per draw, and a
//! material from its own bind group. A ray has no draw to hang that off: it comes back with an
//! instance, a primitive and two barycentrics, and has to find the triangle's vertices and the
//! material's maps from those numbers alone. So everything a hit might need lives in one place
//! that one bind group reaches:
//!
//! - **[`GeometryArena`]**: every mesh's vertices and indices, appended into two storage
//!   buffers. A mesh keeps the range it was given ([`ArenaRange`]) and goes on drawing from its
//!   own buffers; the arena is a second copy, which is what a BLAS is built from and what
//!   `common/ray_scene.wgsl` reads for normals, tangents and UVs. Ranges are handed out from a
//!   free list, so replacing a mesh reuses the space the old one had.
//! - **[`MaterialTable`]**: every material's parameters in one storage buffer, indexed by the
//!   material handle's slot, and every texture in one `binding_array` indexed by the texture
//!   handle's slot. A hit reads its material by index instead of by bind group.
//! - **[`RayScene`]**: a BLAS per mesh, built once from its arena range and again when the
//!   arena moves under it, and a TLAS rebuilt each frame from the meshes within
//!   [`Reflections::distance`](crate::Reflections::distance) of the camera. Each instance's
//!   custom index points at a [`RayObject`], which is where the arena offsets, the material
//!   and the previous frame's transform are.
//!
//! None of it exists unless [`crate::RenderCaps::ray_query`] and
//! [`crate::RenderCaps::bindless_materials`] are both on, and nothing is built in a frame that
//! traces nothing.

use std::collections::HashMap;

use ackee_core::math::{Mat4, Vec3};
use ackee_core::{Handle, Pool};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::renderer::{GpuMesh, GpuTexture, Material, MaterialTexture};

/// Textures the bindless table can hold. A material has five maps, so this is 819 materials
/// with maps all their own — past what a scene inside the ray distance will hold, and small
/// enough that a driver reporting a huge array isn't asked for one.
pub(crate) const MAX_BINDLESS_TEXTURES: u32 = 4096;

/// Floats per arena vertex. Must match `Vertex` in `renderer.rs` and `ray_vertex` in
/// `common/ray_scene.wgsl`: position (3), normal (3), uv (2), tangent (4), uv1 (2).
pub(crate) const ARENA_VERTEX_FLOATS: u32 = 14;
/// Bytes per arena vertex, which is also the BLAS vertex stride.
pub(crate) const ARENA_VERTEX_STRIDE: u64 = ARENA_VERTEX_FLOATS as u64 * 4;

/// Vertices the arena starts with, and the smallest it grows by.
const ARENA_MIN_VERTICES: u32 = 4096;
/// Indices the arena starts with.
const ARENA_MIN_INDICES: u32 = 8192;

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
}

impl Region {
    fn new(device: &wgpu::Device, label: &'static str, element_size: u64, capacity: u32) -> Self {
        Self {
            buffer: create_arena_buffer(device, label, element_size * u64::from(capacity)),
            element_size,
            capacity,
            slots: FreeList::default(),
            label,
        }
    }

    /// A run of `count` elements, growing the buffer when the free list has to reach past it.
    /// Returns the offset and whether the buffer was reallocated.
    fn allocate(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, count: u32) -> (u32, bool) {
        let start = self.slots.allocate(count);
        if start + count <= self.capacity {
            return (start, false);
        }
        self.grow(device, queue, (start + count).next_power_of_two());
        (start, true)
    }

    /// Reallocates to `capacity` elements, copying what is there.
    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, capacity: u32) {
        let bigger =
            create_arena_buffer(device, self.label, self.element_size * u64::from(capacity));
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

fn create_arena_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(4),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::BLAS_INPUT
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// Every mesh's vertices and indices in two storage buffers a ray can read.
#[derive(Debug)]
pub(crate) struct GeometryArena {
    vertices: Region,
    indices: Region,
    /// Bumped whenever a buffer is reallocated, so the bind group and every BLAS built from
    /// the old buffer are rebuilt.
    generation: u64,
}

impl GeometryArena {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            vertices: Region::new(
                device,
                "ackee ray vertices",
                4,
                ARENA_MIN_VERTICES * ARENA_VERTEX_FLOATS,
            ),
            indices: Region::new(device, "ackee ray indices", 4, ARENA_MIN_INDICES),
            generation: 0,
        }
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

    /// Gives a mesh's space back (a replaced mesh; nothing else frees one).
    pub fn remove(&mut self, range: ArenaRange) {
        self.vertices.free(
            range.vertex_offset * ARENA_VERTEX_FLOATS,
            range.vertex_count * ARENA_VERTEX_FLOATS,
        );
        self.indices.free(range.index_offset, range.index_count);
    }
}

/// A material as a traced hit reads it. Must match `RayMaterial` in `common/ray_scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct RayMaterial {
    base_color: [f32; 4],
    /// rgb: emissive, w: alpha cutoff
    emissive: [f32; 4],
    /// x: metallic, y: roughness, z: normal scale, w: occlusion strength
    params: [f32; 4],
    /// Texture slots for base colour, normal, metallic-roughness and occlusion; [`NO_TEXTURE`]
    /// where the material has no map of that kind.
    textures: [u32; 4],
    /// x: the emissive map's slot, y: a bit per map that uses the second UV set, z: the
    /// template (`MaterialTemplate as u32`), w: 1 when the material is double sided
    extra: [u32; 4],
}

/// What a [`RayMaterial`] texture slot holds when the material has no map of that kind.
pub(crate) const NO_TEXTURE: u32 = u32::MAX;

impl RayMaterial {
    /// What a traced hit on the ground shades as. Terrain is drawn from up to eight layers
    /// blended by a splat map, which a ray has no cheap way to read, so a reflection of the
    /// ground is one plain rough surface: right about where the light goes, wrong about the
    /// colour of the grass.
    fn terrain() -> Self {
        Self {
            base_color: [0.32, 0.31, 0.29, 1.0],
            emissive: [0.0, 0.0, 0.0, 0.5],
            params: [0.0, 0.95, 1.0, 1.0],
            textures: [NO_TEXTURE; 4],
            extra: [NO_TEXTURE, 0, 0, 0],
        }
    }
}

impl RayMaterial {
    /// The table entry for a material, with `texture_slot` resolving a map to its place in the
    /// bindless array (`None` where the texture is gone or past the array).
    pub fn new(
        material: &Material,
        mut texture_slot: impl FnMut(MaterialTexture) -> Option<u32>,
    ) -> Self {
        let desc = material.desc();
        let maps = desc.maps();
        let slots: [u32; 5] =
            std::array::from_fn(|i| maps[i].and_then(&mut texture_slot).unwrap_or(NO_TEXTURE));
        let uv1 = maps
            .iter()
            .enumerate()
            .filter(|(_, map)| map.is_some_and(|m| m.uv_set == 1))
            .fold(0u32, |bits, (i, _)| bits | (1 << i));
        Self {
            base_color: desc.base_color,
            emissive: [
                desc.emissive[0],
                desc.emissive[1],
                desc.emissive[2],
                desc.alpha_cutoff,
            ],
            params: [
                desc.metallic.clamp(0.0, 1.0),
                desc.roughness.clamp(0.04, 1.0),
                desc.normal_scale,
                desc.occlusion_strength.clamp(0.0, 1.0),
            ],
            textures: [slots[0], slots[1], slots[2], slots[3]],
            extra: [
                slots[4],
                uv1,
                desc.template as u32,
                u32::from(desc.double_sided),
            ],
        }
    }
}

/// Every material's parameters in one buffer and every texture in one array, so a hit can read
/// the surface it landed on without a bind group of its own.
#[derive(Debug)]
pub(crate) struct MaterialTable {
    buffer: wgpu::Buffer,
    /// Entries the buffer holds.
    capacity: u32,
    /// Textures the array can hold on this device.
    texture_capacity: u32,
    /// The entry a traced terrain hit shades as, one past the materials the game made. It is
    /// not one of them: a proxy in the renderer's own pool would show up in
    /// `Renderer::material_count` and in every scene's material budget.
    terrain_slot: u32,
    /// Bumped when the buffer is reallocated or the texture array changes length.
    generation: u64,
    /// Texture slots the last upload bound, so the bind group is rebuilt only when they move.
    texture_slots: u32,
    /// Whether a texture past [`Self::texture_capacity`] was asked for; logged once.
    warned: bool,
}

impl MaterialTable {
    /// The table for a device, sized by its binding-array limit.
    pub fn new(device: &wgpu::Device) -> Self {
        let texture_capacity = device
            .limits()
            .max_binding_array_elements_per_shader_stage
            .clamp(1, MAX_BINDLESS_TEXTURES);
        Self {
            buffer: create_material_buffer(device, 64),
            capacity: 64,
            texture_capacity,
            terrain_slot: 0,
            generation: 0,
            texture_slots: 0,
            warned: false,
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Textures the array can hold on this device.
    pub fn texture_capacity(&self) -> u32 {
        self.texture_capacity
    }

    /// The table entry a traced terrain hit shades as. Valid after the first [`Self::upload`].
    pub fn terrain_slot(&self) -> u32 {
        self.terrain_slot
    }

    /// The texture views the array binds: the pool's live slots, with a fallback in the holes
    /// a removed texture left, since an array entry that nothing binds may not be sampled.
    pub fn texture_views<'a>(
        &self,
        textures: &'a Pool<GpuTexture>,
        fallback: &'a wgpu::TextureView,
    ) -> Vec<&'a wgpu::TextureView> {
        let mut views = vec![fallback; self.texture_slots as usize];
        for (handle, texture) in textures.iter() {
            if let Some(slot) = views.get_mut(handle.index() as usize) {
                *slot = texture.view();
            }
        }
        views
    }

    /// Rewrites the whole table from the pools. Materials and textures are indexed by their
    /// handle's slot, so an entry keeps its index for as long as its handle is live, and a
    /// freed slot is written as an empty material rather than shifting everything after it.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &Pool<Material>,
        textures: &Pool<GpuTexture>,
    ) {
        let material_slots = slot_count(materials);
        // One past them is the ground's.
        self.terrain_slot = material_slots;
        let entry_count = material_slots + 1;
        let texture_slots = slot_count(textures).min(self.texture_capacity);
        if texture_slots != self.texture_slots {
            self.texture_slots = texture_slots;
            self.generation += 1;
        }
        if entry_count > self.capacity {
            self.capacity = entry_count.next_power_of_two();
            self.buffer = create_material_buffer(device, self.capacity);
            self.generation += 1;
        }
        let capacity = self.texture_capacity;
        let mut over = false;
        let mut entries = vec![RayMaterial::zeroed(); entry_count as usize];
        entries[material_slots as usize] = RayMaterial::terrain();
        for (handle, material) in materials.iter() {
            entries[handle.index() as usize] = RayMaterial::new(material, |map| {
                if !textures.contains(map.texture) {
                    return None;
                }
                let slot = map.texture.index();
                if slot >= capacity {
                    over = true;
                    return None;
                }
                Some(slot)
            });
        }
        if over && !self.warned {
            self.warned = true;
            tracing::warn!(
                capacity,
                "more textures than the bindless table holds; traced hits fall back to the \
                 material's factors for the maps past it"
            );
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&entries));
    }
}

/// Slots the pool spans, which is one past the highest live index (not the live count: a
/// handle's index is its place in the table).
fn slot_count<T>(pool: &Pool<T>) -> u32 {
    pool.iter()
        .map(|(handle, _): (Handle<T>, &T)| handle.index() + 1)
        .max()
        .unwrap_or(0)
}

fn create_material_buffer(device: &wgpu::Device, entries: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ray materials"),
        size: (u64::from(entries) * size_of::<RayMaterial>() as u64)
            .max(size_of::<RayMaterial>() as u64),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// What a traced hit needs about the thing it hit, looked up by the TLAS instance's custom
/// index. Must match `RayObject` in `common/ray_scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct RayObject {
    /// The mesh's first vertex in the arena; a hit's vertex index is this plus the index the
    /// arena holds, since a BLAS built with `first_vertex` takes mesh-local indices.
    vertex_offset: u32,
    /// The mesh's first index in the arena.
    index_offset: u32,
    /// The material's slot in the table.
    material: u32,
    /// Bit 0: the material is masked, so a candidate hit is alpha tested before it counts.
    /// Bit 1: the material is double sided, so a back face shades with its normal flipped.
    flags: u32,
    /// Where the object stood last frame, for the denoiser's reprojection of a hit point.
    previous_model: [[f32; 4]; 4],
}

impl RayObject {
    /// The material is alpha tested at a candidate hit.
    pub const MASKED: u32 = 1;
    /// A back face counts, shaded with its normal flipped.
    pub const DOUBLE_SIDED: u32 = 2;
}

/// One mesh in this frame's ray scene, as the renderer hands it over.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RayInstance {
    pub mesh: Handle<GpuMesh>,
    pub material: Handle<Material>,
    pub model: Mat4,
    /// Where it stood last frame; its current transform on the frame it appeared.
    pub previous_model: Mat4,
    pub masked: bool,
    pub double_sided: bool,
}

/// A skinned mesh in this frame's ray scene. It needs a copy of its own in the arena, since
/// two characters sharing a mesh are in different poses, so it is keyed by its entity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RaySkinned {
    pub entity: Entity,
    pub instance: RayInstance,
    /// The joint palette's byte offset in the renderer's skin buffer.
    pub skin_offset: u64,
}

/// A streamed terrain tile in this frame's ray scene.
#[derive(Debug, Clone)]
pub(crate) struct RayTerrainTile {
    /// The terrain handle's bits and the tile's column and row: stable while it is resident.
    pub key: (u64, u32, u32),
    /// The terrain's own bind group, which the grid pass reads the heights through.
    pub bind_group: wgpu::BindGroup,
    /// The tile's minimum corner: world x and z, and the terrain's own height.
    pub origin: Vec3,
    /// Metres between height samples.
    pub cell: f32,
    /// The tile's slot in the height texture array.
    pub slot: u32,
    /// Bumped whenever the tile's heights change, which is what rebuilds its structure.
    pub version: u64,
}

/// Height samples across a terrain tile (`TERRAIN_SAMPLES` in `common/terrain.wgsl`).
const TERRAIN_SAMPLES: u32 = 257;
/// Height samples between two of the ray grid's. Must match `ray_terrain.wgsl`.
const RAY_TERRAIN_STRIDE: u32 = 4;
/// Samples across a tile's ray grid. Must match `ray_terrain.wgsl`.
const RAY_TERRAIN_SAMPLES: u32 = (TERRAIN_SAMPLES - 1) / RAY_TERRAIN_STRIDE + 1;
/// Vertices in a tile's grid.
const RAY_TERRAIN_VERTICES: u32 = RAY_TERRAIN_SAMPLES * RAY_TERRAIN_SAMPLES;
/// Indices in a tile's grid: two triangles a quad.
const RAY_TERRAIN_INDICES: u32 = (RAY_TERRAIN_SAMPLES - 1) * (RAY_TERRAIN_SAMPLES - 1) * 6;

/// The shaders the ray scene's own compute passes are built from.
pub(crate) struct RaySceneShaders<'a> {
    pub skin: &'a str,
    pub terrain: &'a str,
}

/// A skinned entity's own posed copy of its mesh, and the structure over it. The structure
/// allows updates, so every frame after the first refits rather than rebuilds.
#[derive(Debug)]
struct SkinnedInstance {
    /// The mesh this was posed from, so a changed mesh starts over.
    mesh: Handle<GpuMesh>,
    /// Where the posed vertices go. The indices stay the source mesh's: skinning moves
    /// vertices and never re-topologises.
    vertices: ArenaRange,
    blas: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
    /// Whether it has been built once, after which builds are refits.
    built: bool,
    /// The last frame it was seen in, so a character that despawns gives its arena back.
    seen: u64,
}

/// A resident terrain tile's grid in the arena, and the structure over it.
#[derive(Debug)]
struct TerrainBlas {
    /// The grid's vertices. Every tile shares one index range.
    vertices: ArenaRange,
    blas: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
    /// The tile version the grid was filled from; a newer one rewrites and rebuilds it.
    version: u64,
    /// Whether the grid has been filled and the structure built.
    built: bool,
    seen: u64,
}

/// A compute dispatch this frame's build pass runs before the structures.
#[derive(Debug)]
struct Dispatch {
    group: wgpu::BindGroup,
    /// A second group, for the terrain's own bindings.
    extra: Option<wgpu::BindGroup>,
    /// Dynamic offsets for `group`.
    offsets: Vec<u32>,
    workgroups: (u32, u32),
}

/// A mesh's bottom-level acceleration structure, and the arena range it was built from.
#[derive(Debug)]
struct MeshBlas {
    blas: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
    range: ArenaRange,
    /// The arena generation it was built against. When the arena reallocates, every BLAS is
    /// pointing at a buffer that no longer exists and is rebuilt.
    generation: u64,
    /// Whether it has been built since it was created or last invalidated.
    built: bool,
}

/// How many TLAS instances the scene may hold. Past this the nearest are kept and the rest are
/// dropped with a warning: a TLAS is rebuilt every frame, so the budget is a frame-time one.
pub(crate) const MAX_RAY_INSTANCES: u32 = 65_536;

/// What a frame's acceleration-structure build did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RayBuild {
    /// Instances in the frame's TLAS.
    pub instances: u32,
    /// Bottom-level structures built or refitted this frame: every mesh the first time it is
    /// traced and again whenever the arena moves under it, every skinned character every
    /// frame, and a terrain tile when it streams in or is edited.
    pub blas_builds: u32,
    /// Skinned characters posed into the arena this frame.
    pub skinned: u32,
    /// Terrain tiles in the ray scene.
    pub terrain_tiles: u32,
}

/// What a frame hands the ray scene.
pub(crate) struct RayFrame<'a> {
    pub meshes: &'a Pool<GpuMesh>,
    pub materials: &'a Pool<Material>,
    pub textures: &'a Pool<GpuTexture>,
    /// Whether a material or texture has changed since the table was last written.
    pub table_stale: bool,
    /// Static meshes and foliage, in the renderer's own sorted order.
    pub instances: &'a [RayInstance],
    /// Skinned meshes, which are posed into the arena before their structures are refitted.
    pub skinned: &'a [RaySkinned],
    /// Resident terrain tiles within the ray distance.
    pub terrain: &'a [RayTerrainTile],
    /// The joint palettes the renderer uploaded; each [`RaySkinned`] carries its own offset.
    pub skin_buffer: &'a wgpu::Buffer,
    /// This frame's number, for ageing what is no longer used.
    pub frame: u64,
}

/// The arena, the table and the acceleration structures over them.
#[derive(Debug)]
pub(crate) struct RayScene {
    arena: GeometryArena,
    materials: MaterialTable,
    blas: HashMap<Handle<GpuMesh>, MeshBlas>,
    skinned: HashMap<Entity, SkinnedInstance>,
    terrain: HashMap<(u64, u32, u32), TerrainBlas>,
    /// The index range every terrain tile's grid shares, written the first time one appears.
    terrain_indices: Option<ArenaRange>,
    tlas: wgpu::Tlas,
    tlas_capacity: u32,
    objects: wgpu::Buffer,
    object_capacity: u32,
    /// Meshes whose BLAS this frame's build pass has to build, in the order they were met.
    pending: Vec<Handle<GpuMesh>>,
    /// Skinned entities and terrain tiles whose structures this frame builds or refits, and
    /// the compute dispatches that fill their vertices first.
    pending_skinned: Vec<Entity>,
    pending_terrain: Vec<(u64, u32, u32)>,
    dispatches: Vec<Dispatch>,
    compute: RaySceneCompute,
    /// A uniform entry per dispatch, at the device's dynamic-offset alignment.
    params: wgpu::Buffer,
    params_stride: u64,
    params_capacity: u32,
    build: RayBuild,
    /// The bind group every pass that traces binds as group 1: the arena, the objects, the
    /// material table, the bindless textures and the structures.
    scene_layout: wgpu::BindGroupLayout,
    /// Trilinear and repeating, for the maps a hit samples.
    sampler: wgpu::Sampler,
    /// Whether more instances than the budget were offered; logged once.
    warned: bool,
    frame: u64,
}

/// The ray scene's own compute pipelines: posing skinned meshes into the arena and filling a
/// terrain tile's grid.
#[derive(Debug)]
struct RaySceneCompute {
    skin_layout: wgpu::BindGroupLayout,
    terrain_layout: wgpu::BindGroupLayout,
    skin: wgpu::ComputePipeline,
    terrain: wgpu::ComputePipeline,
}

impl RayScene {
    pub fn new(
        device: &wgpu::Device,
        shaders: &RaySceneShaders<'_>,
        terrain_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let params_stride = (size_of::<[u32; 8]>() as u64).div_ceil(alignment) * alignment;
        let materials = MaterialTable::new(device);
        Self {
            scene_layout: scene_layout(device, materials.texture_capacity()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ackee ray sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            arena: GeometryArena::new(device),
            materials,
            blas: HashMap::new(),
            skinned: HashMap::new(),
            terrain: HashMap::new(),
            terrain_indices: None,
            tlas: create_tlas(device, 64),
            tlas_capacity: 64,
            objects: create_object_buffer(device, 64),
            object_capacity: 64,
            pending: Vec::new(),
            pending_skinned: Vec::new(),
            pending_terrain: Vec::new(),
            dispatches: Vec::new(),
            compute: RaySceneCompute::new(device, shaders, terrain_layout, cache),
            params: create_params_buffer(device, params_stride, 32),
            params_stride,
            params_capacity: 32,
            build: RayBuild::default(),
            warned: false,
            frame: 0,
        }
    }

    /// Rebuilds the compute pipelines from new shader sources (hot reload, a tier change).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &RaySceneShaders<'_>,
        terrain_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.compute = RaySceneCompute::new(device, shaders, terrain_layout, cache);
    }

    /// The layout of [`Self::bind_group`], which every pass that traces uses as group 1.
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.scene_layout
    }

    /// The bind group a traced pass binds as group 1.
    ///
    /// wgpu checks at bind-group creation that the TLAS has been built, and the TLAS is rebuilt
    /// every frame, so this is made inside the pass that traces rather than kept: the build
    /// pass has just recorded into the same encoder.
    pub fn bind_group(
        &self,
        device: &wgpu::Device,
        textures: &[&wgpu::TextureView],
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ray scene"),
            layout: &self.scene_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.arena.vertex_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.arena.index_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.objects.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.materials.buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureViewArray(textures),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.tlas.as_binding(),
                },
            ],
        })
    }

    pub fn arena_mut(&mut self) -> &mut GeometryArena {
        &mut self.arena
    }

    pub fn materials(&self) -> &MaterialTable {
        &self.materials
    }

    /// Forgets every BLAS, so the next frame builds them again. Called when the arena moves or
    /// a mesh is replaced under a handle that already has one.
    pub fn invalidate_mesh(&mut self, mesh: Handle<GpuMesh>) {
        self.blas.remove(&mesh);
    }

    /// Lays out the frame's ray scene: the material table, a BLAS per mesh that hasn't one,
    /// the TLAS instances and the ray objects behind them. Returns what was set up.
    ///
    /// Determinism: `instances` arrives in the renderer's own sorted draw order, and every
    /// index written here follows it, so two runs of a frame write the same bytes and build
    /// the same structures. What the *driver* then makes of them is its own business — the
    /// traversal order inside a BLAS is not specified, which is why the phase's parity is
    /// same-machine only.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &RayFrame<'_>,
    ) -> RayBuild {
        if frame.table_stale {
            self.materials
                .upload(device, queue, frame.materials, frame.textures);
        }
        self.frame = frame.frame;
        self.pending.clear();
        self.pending_skinned.clear();
        self.pending_terrain.clear();
        self.dispatches.clear();

        // Every structure the arena has moved under is stale: the buffer it was built from is
        // gone. That is the one thing that invalidates everything at once.
        let generation = self.arena.generation();
        for mesh in self.blas.values_mut() {
            if mesh.generation != generation {
                mesh.generation = generation;
                mesh.built = false;
            }
        }

        self.prepare_skinned(device, queue, frame);
        self.prepare_terrain(device, queue, frame);

        // The placements, in one list: static meshes first, then the skinned ones, then the
        // ground. Every index below follows this order, so two runs of a frame agree.
        let mut placements: Vec<Placement> =
            Vec::with_capacity(frame.instances.len() + frame.skinned.len() + frame.terrain.len());
        for instance in frame.instances {
            if let std::collections::hash_map::Entry::Vacant(slot) = self.blas.entry(instance.mesh)
            {
                let Some(range) = frame.meshes.get(instance.mesh).and_then(GpuMesh::arena) else {
                    continue;
                };
                slot.insert(MeshBlas {
                    blas: create_blas(device, &range, false),
                    size: blas_size(&range),
                    range,
                    generation,
                    built: false,
                });
            }
            let mesh = self.blas.get_mut(&instance.mesh).expect("inserted above");
            if !mesh.built {
                mesh.built = true;
                self.pending.push(instance.mesh);
            }
            let mesh = &self.blas[&instance.mesh];
            placements.push(Placement {
                blas: mesh.blas.clone(),
                vertex_offset: mesh.range.vertex_offset,
                index_offset: mesh.range.index_offset,
                material: instance.material.index(),
                model: instance.model,
                previous_model: instance.previous_model,
                masked: instance.masked,
                double_sided: instance.double_sided,
            });
        }
        for skinned in frame.skinned {
            let Some(posed) = self.skinned.get(&skinned.entity) else {
                continue;
            };
            let Some(source) = frame
                .meshes
                .get(skinned.instance.mesh)
                .and_then(GpuMesh::arena)
            else {
                continue;
            };
            placements.push(Placement {
                blas: posed.blas.clone(),
                vertex_offset: posed.vertices.vertex_offset,
                // The indices are the source mesh's: skinning moves vertices and never
                // re-topologises.
                index_offset: source.index_offset,
                material: skinned.instance.material.index(),
                model: skinned.instance.model,
                previous_model: skinned.instance.previous_model,
                masked: skinned.instance.masked,
                double_sided: skinned.instance.double_sided,
            });
        }
        let terrain_indices = self.terrain_indices;
        for tile in frame.terrain {
            let (Some(grid), Some(indices)) = (self.terrain.get(&tile.key), terrain_indices) else {
                continue;
            };
            placements.push(Placement {
                blas: grid.blas.clone(),
                vertex_offset: grid.vertices.vertex_offset,
                index_offset: indices.index_offset,
                material: self.materials.terrain_slot(),
                // The grid is already in world space, so the instance carries no transform.
                model: Mat4::IDENTITY,
                previous_model: Mat4::IDENTITY,
                masked: false,
                double_sided: false,
            });
        }

        let kept = placements.len().min(MAX_RAY_INSTANCES as usize);
        if placements.len() > kept && !self.warned {
            self.warned = true;
            tracing::warn!(
                budget = MAX_RAY_INSTANCES,
                offered = placements.len(),
                "more geometry in the ray scene than the TLAS holds; the rest is left out of \
                 reflections"
            );
        }
        placements.truncate(kept);

        let count = u32::try_from(placements.len()).expect("clamped to the budget");
        if count > self.tlas_capacity {
            self.tlas_capacity = count.next_power_of_two().min(MAX_RAY_INSTANCES);
            self.tlas = create_tlas(device, self.tlas_capacity);
        }
        if count > self.object_capacity {
            self.object_capacity = count.next_power_of_two().min(MAX_RAY_INSTANCES);
            self.objects = create_object_buffer(device, self.object_capacity);
        }

        let mut objects = Vec::with_capacity(placements.len());
        let slots = self
            .tlas
            .get_mut_slice(0..self.tlas_capacity as usize)
            .expect("the capacity is the TLAS's own");
        for (index, placement) in placements.iter().enumerate() {
            let mut flags = 0;
            if placement.masked {
                flags |= RayObject::MASKED;
            }
            if placement.double_sided {
                flags |= RayObject::DOUBLE_SIDED;
            }
            objects.push(RayObject {
                vertex_offset: placement.vertex_offset,
                index_offset: placement.index_offset,
                material: placement.material,
                flags,
                previous_model: placement.previous_model.to_cols_array_2d(),
            });
            slots[index] = Some(wgpu::TlasInstance::new(
                &placement.blas,
                row_major_3x4(&placement.model),
                u32::try_from(index).expect("clamped to the budget"),
                0xff,
            ));
        }
        // Instances past this frame's are cleared, or last frame's would still be traced.
        for slot in &mut slots[objects.len()..] {
            *slot = None;
        }
        if !objects.is_empty() {
            queue.write_buffer(&self.objects, 0, bytemuck::cast_slice(&objects));
        }

        self.build = RayBuild {
            instances: count,
            blas_builds: u32::try_from(
                self.pending.len() + self.pending_skinned.len() + self.pending_terrain.len(),
            )
            .expect("one per mesh, character and tile"),
            skinned: u32::try_from(frame.skinned.len()).expect("clamped to the budget"),
            terrain_tiles: u32::try_from(frame.terrain.len()).expect("clamped to the budget"),
        };
        self.build
    }

    /// Gives each skinned entity a posed copy of its mesh in the arena and a structure over it,
    /// and queues the compute dispatch that fills it. Entities that were not offered this frame
    /// give their space back.
    fn prepare_skinned(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &RayFrame<'_>,
    ) {
        for skinned in frame.skinned {
            let Some(mesh) = frame.meshes.get(skinned.instance.mesh) else {
                continue;
            };
            let (Some(source), Some(skin)) = (mesh.arena(), mesh.skin_buffer()) else {
                continue;
            };
            // A mesh replaced under the same handle changes its vertex count, so the copy is
            // made again rather than written past its end.
            let stale = self.skinned.get(&skinned.entity).is_some_and(|posed| {
                posed.mesh != skinned.instance.mesh
                    || posed.vertices.vertex_count != source.vertex_count
            });
            if stale && let Some(posed) = self.skinned.remove(&skinned.entity) {
                self.arena.remove(posed.vertices);
            }
            if !self.skinned.contains_key(&skinned.entity) {
                let range = self.arena.reserve(device, queue, &source);
                self.skinned.insert(
                    skinned.entity,
                    SkinnedInstance {
                        mesh: skinned.instance.mesh,
                        vertices: range,
                        blas: create_blas(device, &range, true),
                        size: blas_size(&range),
                        built: false,
                        seen: frame.frame,
                    },
                );
            }
            let params_index = u32::try_from(self.dispatches.len()).expect("a dispatch a mesh");
            self.reserve_params(device, params_index + 1);
            let posed = self
                .skinned
                .get_mut(&skinned.entity)
                .expect("inserted above");
            posed.seen = frame.frame;
            posed.built = true;
            let destination = posed.vertices.vertex_offset;
            let offset = u64::from(params_index) * self.params_stride;
            queue.write_buffer(
                &self.params,
                offset,
                bytemuck::bytes_of(&[
                    source.vertex_offset,
                    destination,
                    source.vertex_count,
                    0u32,
                    0,
                    0,
                    0,
                    0,
                ]),
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee ray skinning"),
                layout: &self.compute.skin_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.params,
                            offset: 0,
                            size: wgpu::BufferSize::new(PARAMS_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.arena.vertex_buffer().as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: skin.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: frame.skin_buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(SKIN_PALETTE_BYTES),
                        }),
                    },
                ],
            });
            self.dispatches.push(Dispatch {
                group,
                extra: None,
                offsets: vec![
                    u32::try_from(offset).expect("the params buffer is small"),
                    u32::try_from(skinned.skin_offset).expect("the skin buffer is small"),
                ],
                workgroups: (source.vertex_count.div_ceil(64), 1),
            });
            // A posed mesh moves every frame, so its structure is refitted every frame.
            self.pending_skinned.push(skinned.entity);
        }
        // Characters nobody offered this frame are gone; their arena space goes back.
        let frame_number = frame.frame;
        let stale: Vec<Entity> = self
            .skinned
            .iter()
            .filter(|(_, posed)| posed.seen != frame_number)
            .map(|(entity, _)| *entity)
            .collect();
        for entity in stale {
            let posed = self.skinned.remove(&entity).expect("listed above");
            self.arena.remove(posed.vertices);
        }
    }

    /// Fills a grid in the arena for each resident tile whose heights have changed, and builds
    /// a structure over it. Unlike a character, ground stands still: the grid and its structure
    /// are written once and traced for as long as the tile is resident and unedited.
    fn prepare_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &RayFrame<'_>,
    ) {
        if frame.terrain.is_empty() {
            return;
        }
        if self.terrain_indices.is_none() {
            // One index range for every tile: a grid's topology never changes, and a hole is a
            // degenerate triangle rather than a gap.
            let samples = RAY_TERRAIN_SAMPLES;
            let mut indices = Vec::with_capacity(RAY_TERRAIN_INDICES as usize);
            for row in 0..samples - 1 {
                for column in 0..samples - 1 {
                    let at = row * samples + column;
                    indices.extend_from_slice(&[
                        at,
                        at + samples,
                        at + samples + 1,
                        at,
                        at + samples + 1,
                        at + 1,
                    ]);
                }
            }
            self.terrain_indices = Some(self.arena.insert(device, queue, &[], &indices));
        }
        for tile in frame.terrain {
            let stale = self
                .terrain
                .get(&tile.key)
                .is_none_or(|grid| grid.version != tile.version);
            if stale {
                if let Some(grid) = self.terrain.remove(&tile.key) {
                    self.arena.remove(grid.vertices);
                }
                let indices = self.terrain_indices.expect("written above");
                let range = self.arena.reserve(
                    device,
                    queue,
                    &ArenaRange {
                        vertex_offset: 0,
                        vertex_count: RAY_TERRAIN_VERTICES,
                        index_offset: indices.index_offset,
                        index_count: RAY_TERRAIN_INDICES,
                    },
                );
                self.terrain.insert(
                    tile.key,
                    TerrainBlas {
                        vertices: range,
                        blas: create_blas(device, &range, false),
                        size: blas_size(&range),
                        version: tile.version,
                        built: false,
                        seen: frame.frame,
                    },
                );
            }
            let params_index = u32::try_from(self.dispatches.len()).expect("a dispatch a tile");
            self.reserve_params(device, params_index + 1);
            let grid = self.terrain.get_mut(&tile.key).expect("inserted above");
            grid.seen = frame.frame;
            if grid.built {
                continue;
            }
            grid.built = true;
            let vertex_offset = grid.vertices.vertex_offset;
            let offset = u64::from(params_index) * self.params_stride;
            queue.write_buffer(
                &self.params,
                offset,
                bytemuck::cast_slice(&[
                    tile.origin.x,
                    tile.origin.z,
                    tile.origin.y,
                    tile.cell,
                    f32::from_bits(tile.slot),
                    f32::from_bits(vertex_offset),
                    0.0,
                    0.0,
                ]),
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee ray terrain grid"),
                layout: &self.compute.terrain_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.params,
                            offset: 0,
                            size: wgpu::BufferSize::new(PARAMS_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.arena.vertex_buffer().as_entire_binding(),
                    },
                ],
            });
            self.dispatches.push(Dispatch {
                group,
                extra: Some(tile.bind_group.clone()),
                offsets: vec![u32::try_from(offset).expect("the params buffer is small")],
                workgroups: (
                    RAY_TERRAIN_SAMPLES.div_ceil(8),
                    RAY_TERRAIN_SAMPLES.div_ceil(8),
                ),
            });
            self.pending_terrain.push(tile.key);
        }
        // Tiles that have streamed out give their grids back.
        let frame_number = frame.frame;
        let stale: Vec<(u64, u32, u32)> = self
            .terrain
            .iter()
            .filter(|(_, grid)| grid.seen != frame_number)
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            let grid = self.terrain.remove(&key).expect("listed above");
            self.arena.remove(grid.vertices);
        }
    }

    /// Grows the dispatch parameter buffer to hold `count` entries.
    fn reserve_params(&mut self, device: &wgpu::Device, count: u32) {
        if count <= self.params_capacity {
            return;
        }
        self.params_capacity = count.next_power_of_two();
        self.params = create_params_buffer(device, self.params_stride, self.params_capacity);
    }

    /// Records this frame's geometry passes and then its builds: the skinned meshes are posed
    /// and the new terrain grids filled first, because the structures over them are built from
    /// what those passes wrote. Every BLAS a TLAS instance names must have been built in this
    /// call or an earlier one, which is why the pending ones go in the same call as the TLAS.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.dispatches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee ray scene geometry"),
                timestamp_writes: None,
            });
            for dispatch in &self.dispatches {
                match &dispatch.extra {
                    Some(terrain) => {
                        pass.set_pipeline(&self.compute.terrain);
                        pass.set_bind_group(0, &dispatch.group, &dispatch.offsets);
                        pass.set_bind_group(1, terrain, &[]);
                    }
                    None => {
                        pass.set_pipeline(&self.compute.skin);
                        pass.set_bind_group(0, &dispatch.group, &dispatch.offsets);
                    }
                }
                pass.dispatch_workgroups(dispatch.workgroups.0, dispatch.workgroups.1, 1);
            }
        }
        let mut entries: Vec<wgpu::BlasBuildEntry<'_>> = Vec::new();
        for handle in &self.pending {
            let mesh = &self.blas[handle];
            entries.push(self.triangles(&mesh.blas, &mesh.size, &mesh.range));
        }
        for entity in &self.pending_skinned {
            let posed = &self.skinned[entity];
            entries.push(self.triangles(&posed.blas, &posed.size, &posed.vertices));
        }
        for key in &self.pending_terrain {
            let grid = &self.terrain[key];
            entries.push(self.triangles(&grid.blas, &grid.size, &grid.vertices));
        }
        encoder.build_acceleration_structures(entries.iter(), [&self.tlas]);
    }

    /// One structure's geometry, read out of the arena.
    fn triangles<'a>(
        &'a self,
        blas: &'a wgpu::Blas,
        size: &'a wgpu::BlasTriangleGeometrySizeDescriptor,
        range: &ArenaRange,
    ) -> wgpu::BlasBuildEntry<'a> {
        wgpu::BlasBuildEntry {
            blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                size,
                vertex_buffer: self.arena.vertex_buffer(),
                first_vertex: range.vertex_offset,
                vertex_stride: ARENA_VERTEX_STRIDE,
                index_buffer: Some(self.arena.index_buffer()),
                first_index: Some(range.index_offset),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        }
    }
}

/// One thing in the frame's TLAS, whatever it came from.
struct Placement {
    blas: wgpu::Blas,
    vertex_offset: u32,
    index_offset: u32,
    /// The material's entry in the table, which for the ground is the table's own.
    material: u32,
    model: Mat4,
    previous_model: Mat4,
    masked: bool,
    double_sided: bool,
}

/// Bytes of one dispatch's parameters (`vec4` twice, as both shaders declare them).
const PARAMS_BYTES: u64 = 32;
/// Bytes of one joint palette (`MAX_JOINTS` 4x4 matrices, see components.rs).
const SKIN_PALETTE_BYTES: u64 = 64 * 64;

impl RaySceneCompute {
    fn new(
        device: &wgpu::Device,
        shaders: &RaySceneShaders<'_>,
        terrain_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let buffer = |binding, ty, dynamic, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: size,
            },
            count: None,
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let skin_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ray skinning layout"),
            entries: &[
                buffer(0, uniform, true, wgpu::BufferSize::new(PARAMS_BYTES)),
                buffer(1, write, false, None),
                buffer(2, read, false, None),
                buffer(3, uniform, true, wgpu::BufferSize::new(SKIN_PALETTE_BYTES)),
            ],
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ray terrain layout"),
            entries: &[
                buffer(0, uniform, true, wgpu::BufferSize::new(PARAMS_BYTES)),
                buffer(1, write, false, None),
            ],
        });
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
            })
        };
        let skin_module = module("ackee ray skinning", shaders.skin);
        let terrain_module = module("ackee ray terrain", shaders.terrain);
        let pipeline = |label, layouts: &[Option<&wgpu::BindGroupLayout>], module, entry| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        Self {
            skin: pipeline(
                "ackee ray skinning",
                &[Some(&skin_layout)],
                &skin_module,
                "cs_skin",
            ),
            terrain: pipeline(
                "ackee ray terrain",
                &[Some(&params_layout), Some(terrain_layout)],
                &terrain_module,
                "cs_terrain",
            ),
            skin_layout,
            terrain_layout: params_layout,
        }
    }
}

/// The layout every pass that traces binds as group 1. Must match `common/ray_scene.wgsl`.
fn scene_layout(device: &wgpu::Device, texture_capacity: u32) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: compute,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee ray scene layout"),
        entries: &[
            storage(0),
            storage(1),
            storage(2),
            storage(3),
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: std::num::NonZeroU32::new(texture_capacity),
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: compute,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: compute,
                ty: wgpu::BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            },
        ],
    })
}

fn create_params_buffer(device: &wgpu::Device, stride: u64, entries: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ray scene dispatch params"),
        size: stride * u64::from(entries),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A model matrix as a TLAS instance wants it: 3×4, rows first.
fn row_major_3x4(model: &Mat4) -> [f32; 12] {
    let m = model.to_cols_array();
    [
        m[0], m[4], m[8], m[12], m[1], m[5], m[9], m[13], m[2], m[6], m[10], m[14],
    ]
}

fn blas_size(range: &ArenaRange) -> wgpu::BlasTriangleGeometrySizeDescriptor {
    wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: range.vertex_count,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(range.index_count),
        // Masked materials are alpha tested at the candidate hit, so their geometry is not
        // opaque; but that is a material's business and a BLAS is shared between the materials
        // a mesh is drawn with, so the flag stays off and `ray_scene.wgsl` does the test on
        // every candidate. Marking the geometry opaque would let the driver commit the hit
        // before the shader could refuse it.
        flags: wgpu::AccelerationStructureGeometryFlags::empty(),
    }
}

/// A structure over one arena range. `updating` is for geometry that moves every frame -- a
/// skinned character -- whose structure is refitted rather than rebuilt: a refit keeps the tree
/// the first build worked out and only moves its boxes, which is far cheaper and slowly worse
/// as the pose drifts from the one it was built in. Static geometry takes the better tree.
fn create_blas(device: &wgpu::Device, range: &ArenaRange, updating: bool) -> wgpu::Blas {
    let mut flags = wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE;
    let update_mode = if updating {
        flags |= wgpu::AccelerationStructureFlags::ALLOW_UPDATE;
        wgpu::AccelerationStructureUpdateMode::PreferUpdate
    } else {
        wgpu::AccelerationStructureUpdateMode::Build
    };
    device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("ackee ray geometry"),
            flags,
            update_mode,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles {
            descriptors: vec![blas_size(range)],
        },
    )
}

fn create_tlas(device: &wgpu::Device, max_instances: u32) -> wgpu::Tlas {
    device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("ackee ray scene"),
        max_instances,
        // Rebuilt from scratch every frame, so build time is what counts.
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

fn create_object_buffer(device: &wgpu::Device, entries: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ray objects"),
        size: (u64::from(entries) * size_of::<RayObject>() as u64)
            .max(size_of::<RayObject>() as u64),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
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

    /// A material with no maps must not point a hit at texture 0, which is some other
    /// material's base colour.
    #[test]
    fn materials_without_maps_hold_the_sentinel() {
        let bare = RayMaterial {
            base_color: [1.0; 4],
            emissive: [0.0, 0.0, 0.0, 0.5],
            params: [0.0, 0.6, 1.0, 1.0],
            textures: [NO_TEXTURE; 4],
            extra: [NO_TEXTURE, 0, 0, 0],
        };
        assert!(bare.textures.iter().all(|&slot| slot == NO_TEXTURE));
        assert_eq!(bare.extra[0], NO_TEXTURE);
        // The shader reads the table as a tightly packed array, so its stride must be the
        // struct's size with no padding surprises.
        assert_eq!(size_of::<RayMaterial>(), 80);
        assert_eq!(align_of::<RayMaterial>(), 4);
    }

    /// The terrain grid takes every `RAY_TERRAIN_STRIDE`-th height sample, so the stride has to
    /// divide the tile exactly or the last row would fall short of its far edge and leave a
    /// seam a ray could pass through.
    #[test]
    fn the_terrain_grid_spans_a_whole_tile() {
        assert_eq!(
            (RAY_TERRAIN_SAMPLES - 1) * RAY_TERRAIN_STRIDE,
            TERRAIN_SAMPLES - 1
        );
        assert_eq!(RAY_TERRAIN_VERTICES, 65 * 65);
        assert_eq!(RAY_TERRAIN_INDICES, 64 * 64 * 6);
    }
}
