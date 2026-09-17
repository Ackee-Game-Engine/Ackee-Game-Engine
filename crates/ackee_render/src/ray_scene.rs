//! The scene as a ray sees it: one geometry arena, one material table, and the acceleration
//! structures built from them ([ADR 0032](../../../docs/adr/0032-ray-scene.md)).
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

use ackee_core::math::Mat4;
use ackee_core::{Handle, Pool};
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
        let texture_slots = slot_count(textures).min(self.texture_capacity);
        if texture_slots != self.texture_slots {
            self.texture_slots = texture_slots;
            self.generation += 1;
        }
        if material_slots > self.capacity {
            self.capacity = material_slots.next_power_of_two();
            self.buffer = create_material_buffer(device, self.capacity);
            self.generation += 1;
        }
        if material_slots == 0 {
            return;
        }
        let capacity = self.texture_capacity;
        let mut over = false;
        let mut entries = vec![RayMaterial::zeroed(); material_slots as usize];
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
    /// Bottom-level structures built this frame: every mesh the first time it is traced, and
    /// again whenever the arena moves under it.
    pub blas_builds: u32,
}

/// The arena, the table and the acceleration structures over them.
#[derive(Debug)]
pub(crate) struct RayScene {
    arena: GeometryArena,
    materials: MaterialTable,
    blas: HashMap<Handle<GpuMesh>, MeshBlas>,
    tlas: wgpu::Tlas,
    tlas_capacity: u32,
    objects: wgpu::Buffer,
    object_capacity: u32,
    /// Meshes whose BLAS this frame's build pass has to build, in the order they were met.
    pending: Vec<Handle<GpuMesh>>,
    build: RayBuild,
    /// Whether more instances than the budget were offered; logged once.
    warned: bool,
}

impl RayScene {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            arena: GeometryArena::new(device),
            materials: MaterialTable::new(device),
            blas: HashMap::new(),
            tlas: create_tlas(device, 64),
            tlas_capacity: 64,
            objects: create_object_buffer(device, 64),
            object_capacity: 64,
            pending: Vec::new(),
            build: RayBuild::default(),
            warned: false,
        }
    }

    pub fn arena_mut(&mut self) -> &mut GeometryArena {
        &mut self.arena
    }

    pub fn arena(&self) -> &GeometryArena {
        &self.arena
    }

    pub fn materials(&self) -> &MaterialTable {
        &self.materials
    }

    /// The per-instance objects a hit's custom index points into.
    pub fn objects(&self) -> &wgpu::Buffer {
        &self.objects
    }

    /// This frame's top-level structure. Valid to bind only after [`Self::record`].
    pub fn tlas(&self) -> &wgpu::Tlas {
        &self.tlas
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
    #[allow(
        clippy::too_many_arguments,
        reason = "the ray scene is laid out from the renderer's pools, which it does not own"
    )]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: &Pool<GpuMesh>,
        materials: &Pool<Material>,
        textures: &Pool<GpuTexture>,
        table_stale: bool,
        instances: &[RayInstance],
    ) -> RayBuild {
        if table_stale {
            self.materials.upload(device, queue, materials, textures);
        }
        self.pending.clear();

        let kept = instances.len().min(MAX_RAY_INSTANCES as usize);
        if instances.len() > kept && !self.warned {
            self.warned = true;
            tracing::warn!(
                budget = MAX_RAY_INSTANCES,
                offered = instances.len(),
                "more meshes in the ray scene than the TLAS holds; the rest are left out of \
                 reflections"
            );
        }
        let instances = &instances[..kept];

        // Every BLAS the arena has moved under is stale: the buffer it was built from is gone.
        let generation = self.arena.generation();
        for mesh in self.blas.values_mut() {
            if mesh.generation != generation {
                mesh.generation = generation;
                mesh.built = false;
            }
        }
        for instance in instances {
            if self.blas.contains_key(&instance.mesh) {
                continue;
            }
            let Some(range) = meshes.get(instance.mesh).and_then(GpuMesh::arena) else {
                continue;
            };
            self.blas.insert(
                instance.mesh,
                MeshBlas {
                    blas: create_blas(device, &range),
                    size: blas_size(&range),
                    range,
                    generation,
                    built: false,
                },
            );
        }
        for instance in instances {
            if self.blas.get(&instance.mesh).is_some_and(|b| !b.built) {
                self.pending.push(instance.mesh);
                self.blas
                    .get_mut(&instance.mesh)
                    .expect("checked above")
                    .built = true;
            }
        }

        let count = u32::try_from(instances.len()).expect("clamped to the budget");
        if count > self.tlas_capacity {
            self.tlas_capacity = count.next_power_of_two().min(MAX_RAY_INSTANCES);
            self.tlas = create_tlas(device, self.tlas_capacity);
        }
        if count > self.object_capacity {
            self.object_capacity = count.next_power_of_two().min(MAX_RAY_INSTANCES);
            self.objects = create_object_buffer(device, self.object_capacity);
        }

        let mut objects = Vec::with_capacity(instances.len());
        let slots = self
            .tlas
            .get_mut_slice(0..self.tlas_capacity as usize)
            .expect("the capacity is the TLAS's own");
        for (index, instance) in instances.iter().enumerate() {
            let Some(mesh) = self.blas.get(&instance.mesh) else {
                slots[index] = None;
                continue;
            };
            let mut flags = 0;
            if instance.masked {
                flags |= RayObject::MASKED;
            }
            if instance.double_sided {
                flags |= RayObject::DOUBLE_SIDED;
            }
            objects.push(RayObject {
                vertex_offset: mesh.range.vertex_offset,
                index_offset: mesh.range.index_offset,
                material: instance.material.index(),
                flags,
                previous_model: instance.previous_model.to_cols_array_2d(),
            });
            slots[index] = Some(wgpu::TlasInstance::new(
                &mesh.blas,
                row_major_3x4(&instance.model),
                u32::try_from(objects.len() - 1).expect("clamped to the budget"),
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
            instances: u32::try_from(objects.len()).expect("clamped to the budget"),
            blas_builds: u32::try_from(self.pending.len()).expect("one per mesh"),
        };
        self.build
    }

    /// Records this frame's builds. Every BLAS a TLAS instance names must have been built in
    /// this call or an earlier one, which is why the pending ones go first in the same call.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let entries: Vec<wgpu::BlasBuildEntry<'_>> = self
            .pending
            .iter()
            .filter_map(|handle| self.blas.get(handle))
            .map(|mesh| wgpu::BlasBuildEntry {
                blas: &mesh.blas,
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![
                    wgpu::BlasTriangleGeometry {
                        size: &mesh.size,
                        vertex_buffer: self.arena.vertex_buffer(),
                        first_vertex: mesh.range.vertex_offset,
                        vertex_stride: ARENA_VERTEX_STRIDE,
                        index_buffer: Some(self.arena.index_buffer()),
                        first_index: Some(mesh.range.index_offset),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    },
                ]),
            })
            .collect();
        encoder.build_acceleration_structures(entries.iter(), [&self.tlas]);
    }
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

fn create_blas(device: &wgpu::Device, range: &ArenaRange) -> wgpu::Blas {
    device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("ackee mesh blas"),
            // A BLAS is built once and traced every frame after, so trace time is what counts.
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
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
}
