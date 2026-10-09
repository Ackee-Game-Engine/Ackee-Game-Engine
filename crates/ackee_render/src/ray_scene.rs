//! The scene as a ray sees it: one geometry arena, one material table, and the acceleration
//! structures built from them ([ADR 0033](../../../docs/adr/0033-ray-scene.md)).
//!
//! The forward pass draws a mesh from its own vertex and index buffers, bound per draw, and a
//! material from its own bind group. A ray has no draw to hang that off: it comes back with an
//! instance, a primitive and two barycentrics, and has to find the triangle's vertices and the
//! material's maps from those numbers alone. So everything a hit might need lives in one place
//! that one bind group reaches:
//!
//! - **[`GeometryArena`]**, which the renderer owns because the meshlet path wants the same
//!   bytes ([`crate::geometry`]): every mesh's vertices and indices in storage buffers, which
//!   is what a BLAS is built from and what `common/ray_scene.wgsl` reads for normals, tangents
//!   and UVs. Every method here that reaches into it is handed it.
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

use std::collections::{HashMap, HashSet};

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::geometry::{ARENA_VERTEX_STRIDE, ArenaRange, GeometryArena};
use crate::opacity_micromap::{AttachedMicromap, MicromapBlas, MicromapStats, Micromaps};
use crate::renderer::{GpuMesh, GpuTexture, Material, MaterialTexture};
use crate::shared_pool::PoolSnapshot;

/// Textures the bindless table is laid out for before a scene asks for more. A material has
/// five maps, so this is 819 materials with maps all their own, which is what every scene the
/// engine shipped before Phase 25 fitted in.
///
/// It is where the table *starts*, not where it stops: past it the array doubles, up to what
/// the device allows ([`bindless_texture_limit`]). It starts here rather than at the device's
/// limit because the array's length is part of the scene's bind group layout, and a layout of
/// a million entries is a million descriptors written into every bind group made from it —
/// twice a frame, since the group names the TLAS and is made fresh in each pass that traces.
/// A scene of a few hundred textures has no business paying for that, and one under this
/// size draws with exactly the layout, pipelines and bytes it always did.
pub(crate) const INITIAL_BINDLESS_TEXTURES: u32 = 4096;

/// How much of the D3D12 shader-visible descriptor heap one scene bind group may take. wgpu
/// copies a bind group's descriptors into that one heap, which holds
/// `max_non_sampler_bindings` of them (a million, as the renderer asks for it), and a binding
/// array takes its whole length there however few views are bound — each slot past the views
/// given is written as a null descriptor, every time a group is made. The scene's group is
/// made once in each pass that traces — two a frame — and lives until the GPU has finished
/// the frame, with up to three frames in flight; an eighth leaves the other half of the heap
/// for every other bind group the renderer has. Vulkan has no such heap: a partially bound
/// array there costs the views it binds, and the device's binding-array limit is the answer.
const BINDLESS_HEAP_SHARE: u32 = 8;

/// The most textures the bindless table may grow to on a device with `limits` on `backend`:
/// its binding-array limit, and on D3D12 the share of the descriptor heap above. On the RTX
/// 4070 that is the whole binding-array limit on Vulkan and 125,000 on D3D12.
pub(crate) fn bindless_texture_limit(limits: &wgpu::Limits, backend: wgpu::Backend) -> u32 {
    let heap = match backend {
        wgpu::Backend::Dx12 => limits.max_non_sampler_bindings / BINDLESS_HEAP_SHARE,
        _ => u32::MAX,
    };
    limits
        .max_binding_array_elements_per_shader_stage
        .min(heap)
        .max(1)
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
    /// The global material parameters this material multiplies by, as slot + 1 (0: none):
    /// x base colour, y roughness, z emissive. The same codes the rasterized path uses.
    parameters: [u32; 4],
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
            parameters: [0; 4],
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
            parameters: [
                crate::parameters::slot_code(desc.base_color_parameter),
                crate::parameters::slot_code(desc.roughness_parameter),
                crate::parameters::slot_code(desc.emissive_parameter),
                0,
            ],
        }
    }
}

/// Every material's parameters in one buffer and every texture in one array, so a hit can read
/// the surface it landed on without a bind group of its own.
///
/// The array is indexed by the texture handle's slot, so its length is one past the highest
/// live slot, and it grows by doubling from [`INITIAL_BINDLESS_TEXTURES`] to the device's
/// limit as a scene's textures pass each size. Growing it changes the scene's bind group
/// layout, which [`RayScene::prepare`] reports so that the pipelines built against the old
/// one are rebuilt before the frame traces.
///
/// A material with a map past the limit loses *every* map in traced hits, not just that one:
/// it shades as its factors, the way a material with no maps at all does, rather than as a
/// half-textured surface that looks like a bug in the art. Each such material is warned about
/// once and listed ([`Self::dropped`]) for the editor's Problems panel.
#[derive(Debug)]
pub(crate) struct MaterialTable {
    buffer: wgpu::Buffer,
    /// Entries the buffer holds.
    capacity: u32,
    /// The array's length in the scene layout: [`INITIAL_BINDLESS_TEXTURES`], doubled as
    /// scenes need, and never past [`Self::texture_limit`].
    texture_capacity: u32,
    /// The most the array may grow to on this device ([`bindless_texture_limit`]).
    texture_limit: u32,
    /// A smaller limit a test has asked for, to reach the fallback without a million
    /// textures. It narrows which slots a material may use; the layout is left as it is.
    forced_limit: Option<u32>,
    /// The entry a traced terrain hit shades as, one past the materials the game made. It is
    /// not one of them: a proxy in the renderer's own pool would show up in
    /// `Renderer::material_count` and in every scene's material budget.
    terrain_slot: u32,
    /// Bumped when the buffer is reallocated or the texture array changes length.
    generation: u64,
    /// Texture slots the last upload bound, so the bind group is rebuilt only when they move.
    texture_slots: u32,
    /// The materials the last upload wrote without their maps, in slot order.
    dropped: Vec<Handle<Material>>,
    /// The materials a warning has been logged for, so each is named once and not every time
    /// the table is written.
    warned: HashSet<Handle<Material>>,
}

impl MaterialTable {
    /// The table for a device, laid out for [`INITIAL_BINDLESS_TEXTURES`] or the device's
    /// limit where that is smaller.
    pub fn new(device: &wgpu::Device) -> Self {
        let texture_limit = bindless_texture_limit(&device.limits(), device.adapter_info().backend);
        Self {
            buffer: create_material_buffer(device, 64),
            capacity: 64,
            texture_capacity: INITIAL_BINDLESS_TEXTURES.min(texture_limit),
            texture_limit,
            forced_limit: None,
            terrain_slot: 0,
            generation: 0,
            texture_slots: 0,
            dropped: Vec::new(),
            warned: HashSet::new(),
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// The array's length in the scene layout now.
    pub fn texture_capacity(&self) -> u32 {
        self.texture_capacity
    }

    /// The most textures a material may reach: the device's limit, or a test's smaller one.
    pub fn texture_limit(&self) -> u32 {
        self.forced_limit
            .map_or(self.texture_limit, |forced| forced.min(self.texture_limit))
    }

    /// Narrows [`Self::texture_limit`] for a test; `None` gives the device's back. Takes
    /// effect at the next upload.
    pub fn force_texture_limit(&mut self, limit: Option<u32>) {
        self.forced_limit = limit.map(|limit| limit.max(1));
    }

    /// The materials the last upload wrote without their maps, because one of them was past
    /// [`Self::texture_limit`].
    pub fn dropped(&self) -> &[Handle<Material>] {
        &self.dropped
    }

    /// The table entry a traced terrain hit shades as. Valid after the first [`Self::upload`].
    pub fn terrain_slot(&self) -> u32 {
        self.terrain_slot
    }

    /// The texture views the array binds: the pool's live slots, with a fallback in the holes
    /// a removed texture left, since an array entry that nothing binds may not be sampled.
    pub fn texture_views<'a>(
        &self,
        textures: &'a PoolSnapshot<GpuTexture>,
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
    ///
    /// Returns whether the texture array grew, which changes the scene's bind group layout.
    /// The array grows to the next power of two that holds every slot a material may use, so
    /// a scene that loads its textures a few at a time rebuilds its traced pipelines a handful
    /// of times over its life (4,096 → 8,192 → 16,384 …) rather than once a texture.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &PoolSnapshot<Material>,
        textures: &PoolSnapshot<GpuTexture>,
    ) -> bool {
        let material_slots = slot_count(materials);
        // One past them is the ground's.
        self.terrain_slot = material_slots;
        let entry_count = material_slots + 1;
        let limit = self.texture_limit();
        let wanted = slot_count(textures);
        let grew = wanted.min(limit) > self.texture_capacity;
        if grew {
            self.texture_capacity = wanted
                .min(limit)
                .next_power_of_two()
                .min(self.texture_limit);
            self.generation += 1;
        }
        let texture_slots = wanted.min(self.texture_capacity);
        if texture_slots != self.texture_slots {
            self.texture_slots = texture_slots;
            self.generation += 1;
        }
        if entry_count > self.capacity {
            self.capacity = entry_count.next_power_of_two();
            self.buffer = create_material_buffer(device, self.capacity);
            self.generation += 1;
        }
        self.dropped.clear();
        let mut entries = vec![RayMaterial::zeroed(); entry_count as usize];
        entries[material_slots as usize] = RayMaterial::terrain();
        for (handle, material) in materials.iter() {
            // One map past the limit takes the material's others with it: a surface shaded by
            // its factors reads as a plain material, one with its colour and without its normal
            // map (or the other way round) reads as broken art.
            let over = material
                .desc()
                .maps()
                .into_iter()
                .flatten()
                .any(|map| textures.contains(map.texture) && map.texture.index() >= limit);
            entries[handle.index() as usize] = RayMaterial::new(material, |map| {
                (!over && textures.contains(map.texture)).then(|| map.texture.index())
            });
            if over {
                self.dropped.push(handle);
                if self.warned.insert(handle) {
                    tracing::warn!(
                        material = handle.index(),
                        limit,
                        "a material's textures are past the bindless table's limit on this \
                         device; its ray-traced reflections shade with its base colour and \
                         factors instead of its maps"
                    );
                }
            }
        }
        // Slot order, so the list reads the same however the pool iterates.
        self.dropped.sort_by_key(|handle| handle.index());
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&entries));
        grew
    }
}

/// Slots the pool spans, which is one past the highest live index (not the live count: a
/// handle's index is its place in the table).
fn slot_count<T>(pool: &PoolSnapshot<T>) -> u32 {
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
    /// A virtual model traced through its cluster BLAS (RTX Mega Geometry): a hit's geometry
    /// index is its cluster's row in `ray_clusters`, `index_offset` is where the model's
    /// materials start in that table and `vertex_offset` how many there are.
    pub const CLUSTERS: u32 = 4;
    /// A masked mesh traced through its opacity micromap (Phase 28h): only the micro-triangles
    /// the bake left unknown reach the alpha test. Nothing in the shaders reads it; it is there
    /// for the debug views and the tests.
    pub const MICROMAP: u32 = 8;
}

/// A TLAS instance as Vulkan reads it (`VkAccelerationStructureInstanceKHR`), for the ray
/// scene's TLAS when RTX Mega Geometry builds it: the same bytes wgpu-hal writes for a
/// [`wgpu::TlasInstance`] (custom index and mask, no flags), naming the BLAS by its address.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct RawTlasInstance {
    pub transform: [f32; 12],
    pub custom_index_and_mask: u32,
    pub sbt_offset_and_flags: u32,
    pub blas_address: u64,
}

/// A virtual model traced through its cluster BLAS this frame (RTX Mega Geometry,
/// [`crate::mega_geometry`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct RayClusterInstance {
    pub blas_address: u64,
    /// The model's materials in the cluster table: where they start and how many.
    pub materials_base: u32,
    pub materials_count: u32,
    /// The entity's material, which the object's flags come from.
    pub material: Handle<Material>,
    pub model: Mat4,
    pub previous_model: Mat4,
    pub masked: bool,
    pub double_sided: bool,
    /// Where it is in the world, for ranking it when the TLAS is full.
    pub centre: Vec3,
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

/// A skinned mesh in this frame's ray scene.
///
/// It needs a copy of its own in the arena, since two characters sharing a mesh are in
/// different poses — and it has one: the skinning pass ([`crate::skinning`]) posed it there for
/// the raster passes, and the structure over it is refitted from exactly those vertices. The
/// ray scene used to pose its own copy with a compute pass of its own, which meant a traced
/// character was skinned twice a frame and the two copies could disagree.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RaySkinned {
    pub entity: Entity,
    /// Which draw of the model this is, as [`crate::skinning::posed_slot`] packs it: the
    /// primitive and the level of detail. A character's body, head and clothes are one entity,
    /// one palette and three copies.
    pub part: u32,
    pub instance: RayInstance,
    /// The posed copy in the arena: this frame's vertices, and the source mesh's indices.
    pub vertices: ArenaRange,
}

/// What a posed copy in the arena is keyed by: the entity and its primitive.
type SkinnedKey = (Entity, u32);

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
    pub terrain: &'a str,
}

/// The structure over a skinned entity's posed copy. The structure allows updates, so every
/// frame after the first refits rather than rebuilds.
#[derive(Debug)]
struct SkinnedInstance {
    /// The range the structure was built over. The skinning pass alternates between two copies
    /// so that last frame's pose survives for the motion vectors, so this changes every frame
    /// and the structure is rebuilt rather than refitted when it does.
    vertices: ArenaRange,
    blas: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
    /// Whether its geometry is marked opaque: the character's material is not masked.
    opaque: bool,
    /// Whether it has been built over `vertices`, after which builds are refits.
    built: bool,
    /// The last frame it was seen in, so a character that despawns gives its structure back.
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

/// A terrain grid this frame's build pass fills before the structures over it.
#[derive(Debug)]
struct Dispatch {
    group: wgpu::BindGroup,
    /// A second group, for the terrain's own bindings.
    extra: wgpu::BindGroup,
    /// Dynamic offsets for `group`.
    offsets: Vec<u32>,
    workgroups: (u32, u32),
}

/// What a mesh's BLAS is built as, which is the other half of its key: a mesh drawn with an
/// opaque material and with a masked one has a structure for each (Phase 28h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BlasKind {
    /// Every material it is traced with here is opaque, so its geometry is marked opaque and
    /// a ray commits a hit on it without the shader seeing a candidate.
    Opaque,
    /// A masked material: not opaque, so every candidate goes through the alpha test in
    /// `ray_scene.wgsl`.
    Masked,
    /// A masked material whose alpha is baked into an opacity micromap
    /// ([`crate::opacity_micromap`]): only the micro-triangles the bake could not decide reach
    /// the shader as candidates.
    Micromap,
}

/// Whether the ray scene marks the geometry of opaque materials opaque (Phase 28h's step 0;
/// on unless `ACKEE_RAY_OPAQUE_GEOMETRY=off`, which a test uses to show the frames are the
/// same either way).
fn opaque_geometry() -> bool {
    !std::env::var("ACKEE_RAY_OPAQUE_GEOMETRY")
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false"))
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

/// How many TLAS instances the scene may hold on a device with `limits`: the device's
/// `max_tlas_instance_count`, and no more than the [`RayObject`] buffer beside the TLAS can
/// hold in one storage binding. On the RTX 4070 the first is 2^24 under both Vulkan and D3D12,
/// and the second is what binds: the renderer asks for the WebGPU-class 128 MiB storage
/// binding (raising it would resize the geometry arena and virtual geometry's page pool, and
/// every frame they draw), which is 1,677,721 objects of 80 bytes.
///
/// Past it the instances nearest the camera are kept and the rest are left out of the frame's
/// TLAS with a warning ([`nearest_instances`]). The TLAS is rebuilt every frame, so well
/// before this the budget that bites is frame time, which `docs/perf.md` measures.
pub(crate) fn ray_instance_limit(limits: &wgpu::Limits) -> u32 {
    // The WebGPU-class binding, whatever larger one the device was given for the geometry
    // arena (ADR 0065), so a scene's TLAS budget is the one it always had.
    let binding = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size)
        .min(crate::renderer::CLASSIC_STORAGE_BINDING);
    let objects = u32::try_from(binding / size_of::<RayObject>() as u64).unwrap_or(u32::MAX);
    limits.max_tlas_instance_count.min(objects).max(1)
}

/// The placements a TLAS of `limit` instances keeps when more than that are offered: the
/// `limit` nearest `camera`, by squared distance to each placement's centre, ties going to the
/// one that came first. Returned in their original order, so the instances that survive keep
/// the relative order — and so the custom indices — the renderer's sorted draw order gave them.
///
/// Nearest rather than first in handle order, because the handle order is the order things
/// were loaded in: a level streamed in from one end would keep the far end it loaded first and
/// drop the room the camera is standing in.
pub(crate) fn nearest_instances(centres: &[Vec3], camera: Vec3, limit: usize) -> Vec<usize> {
    if centres.len() <= limit {
        return (0..centres.len()).collect();
    }
    if limit == 0 {
        return Vec::new();
    }
    let mut keyed: Vec<(f32, usize)> = centres
        .iter()
        .enumerate()
        .map(|(index, centre)| {
            // A degenerate transform's NaN ranks last, whatever its sign bit says.
            let distance = centre.distance_squared(camera);
            (
                if distance.is_nan() {
                    f32::INFINITY
                } else {
                    distance
                },
                index,
            )
        })
        .collect();
    // A total order — distance, then index — so the selection is the same on every run and
    // every machine, whatever `select_nth_unstable_by` does with equal keys.
    let order = |a: &(f32, usize), b: &(f32, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
    keyed.select_nth_unstable_by(limit - 1, order);
    let mut kept: Vec<usize> = keyed[..limit].iter().map(|&(_, index)| index).collect();
    kept.sort_unstable();
    kept
}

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
    /// Instances offered this frame and left out of the TLAS because there were more than the
    /// budget ([`RayScene::instance_limit`]).
    pub instances_dropped: u32,
    /// The bindless texture array grew this frame, so the scene's bind group layout is a new
    /// one and every pipeline built against [`RayScene::layout`] has to be built again before
    /// it traces.
    pub layout_changed: bool,
}

/// What a frame hands the ray scene.
pub(crate) struct RayFrame<'a> {
    pub meshes: &'a PoolSnapshot<GpuMesh>,
    pub materials: &'a PoolSnapshot<Material>,
    pub textures: &'a PoolSnapshot<GpuTexture>,
    /// Whether a material or texture has changed since the table was last written.
    pub table_stale: bool,
    /// Static meshes and foliage, in the renderer's own sorted order.
    pub instances: &'a [RayInstance],
    /// Skinned meshes, which are posed into the arena before their structures are refitted.
    pub skinned: &'a [RaySkinned],
    /// Resident terrain tiles within the ray distance.
    pub terrain: &'a [RayTerrainTile],
    /// Where the camera stands, which decides the instances kept when there are more than the
    /// TLAS may hold.
    pub camera: Vec3,
    /// This frame's number, for ageing what is no longer used.
    pub frame: u64,
    /// Virtual models traced through their cluster BLAS (RTX Mega Geometry); empty otherwise.
    pub clusters: &'a [RayClusterInstance],
    /// Whether masked meshes may trace through their opacity micromaps this frame
    /// ([`crate::Renderer::set_opacity_micromaps`]); the device has to build them as well.
    pub micromaps: bool,
    /// Where RTX Mega Geometry builds this frame's TLAS: an ordinary BLAS's address. The TLAS's
    /// instances are then laid out as raw instances ([`RayScene::take_raw_instances`]) rather
    /// than written into the `wgpu::Tlas`, and [`RayScene::record`] leaves the TLAS out.
    pub raw_address: Option<&'a dyn Fn(&wgpu::Blas) -> u64>,
}

/// The arena, the table and the acceleration structures over them.
#[derive(Debug)]
pub(crate) struct RayScene {
    materials: MaterialTable,
    /// A BLAS per mesh and what it is built as ([`BlasKind`]).
    blas: HashMap<(Handle<GpuMesh>, BlasKind), MeshBlas>,
    /// Whether opaque materials' geometry is marked opaque ([`opaque_geometry`]).
    opaque_geometry: bool,
    /// Where the device builds opacity micromaps ([`crate::RenderCaps::opacity_micromaps`]).
    micromap_builder: Option<Micromaps>,
    /// The micromaps attached to masked meshes ([`crate::Renderer::set_opacity_micromap`]).
    micromaps: HashMap<Handle<GpuMesh>, AttachedMicromap>,
    /// Meshes whose micromap could not be made on the device; they trace the masked BLAS, and
    /// are not tried again until a micromap is attached anew.
    micromap_failed: HashSet<Handle<GpuMesh>>,
    /// Meshes whose micromap BLAS this frame builds, through the raw encoder.
    pending_micromap: Vec<Handle<GpuMesh>>,
    /// Masked meshes this frame traces through their micromaps.
    micromap_meshes: HashSet<Handle<GpuMesh>>,
    skinned: HashMap<SkinnedKey, SkinnedInstance>,
    terrain: HashMap<(u64, u32, u32), TerrainBlas>,
    /// The index range every terrain tile's grid shares, written the first time one appears.
    terrain_indices: Option<ArenaRange>,
    tlas: wgpu::Tlas,
    tlas_capacity: u32,
    objects: wgpu::Buffer,
    object_capacity: u32,
    /// The most instances a TLAS may hold on this device ([`ray_instance_limit`]). The TLAS
    /// and the object buffer start at 64 and double toward it as scenes need.
    instance_limit: u32,
    /// A smaller budget a test has asked for, to reach the selection without millions of
    /// instances.
    forced_instance_limit: Option<u32>,
    /// Meshes whose BLAS this frame's build pass has to build, in the order they were met.
    pending: Vec<(Handle<GpuMesh>, BlasKind)>,
    /// Skinned entities and terrain tiles whose structures this frame builds or refits, and
    /// the compute dispatches that fill their vertices first.
    pending_skinned: Vec<SkinnedKey>,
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
    /// Whether the scene's layout has RTX Mega Geometry's two bindings (the page buffer and the
    /// cluster table), and the small buffer a frame without them binds in their place.
    clusters: bool,
    cluster_fallback: Option<wgpu::Buffer>,
    /// This frame's TLAS as raw instances, and the BLAS they name, where RTX Mega Geometry
    /// builds it.
    raw: bool,
    raw_instances: Vec<RawTlasInstance>,
    raw_structures: Vec<wgpu::Blas>,
}

/// The ray scene's own compute pipeline: filling a terrain tile's grid. Characters are posed by
/// the frame's one skinning pass ([`crate::skinning`]), which a ray reads the result of like
/// every other pass does.
#[derive(Debug)]
struct RaySceneCompute {
    terrain_layout: wgpu::BindGroupLayout,
    terrain: wgpu::ComputePipeline,
}

impl RayScene {
    /// `clusters` gives the scene layout RTX Mega Geometry's bindings, where the device has it
    /// ([`crate::RenderCaps::mega_geometry`]); every other device's layout is as it was.
    pub fn new(
        device: &wgpu::Device,
        shaders: &RaySceneShaders<'_>,
        terrain_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
        clusters: bool,
    ) -> Self {
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let params_stride = (size_of::<[u32; 8]>() as u64).div_ceil(alignment) * alignment;
        let materials = MaterialTable::new(device);
        Self {
            clusters,
            cluster_fallback: clusters.then(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee ray clusters (none)"),
                    size: 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            }),
            raw: false,
            raw_instances: Vec::new(),
            raw_structures: Vec::new(),
            scene_layout: scene_layout(device, materials.texture_capacity(), clusters),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("ackee ray sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            materials,
            blas: HashMap::new(),
            opaque_geometry: opaque_geometry(),
            micromap_builder: None,
            micromaps: HashMap::new(),
            micromap_failed: HashSet::new(),
            pending_micromap: Vec::new(),
            micromap_meshes: HashSet::new(),
            skinned: HashMap::new(),
            terrain: HashMap::new(),
            terrain_indices: None,
            tlas: create_tlas(device, 64),
            tlas_capacity: 64,
            objects: create_object_buffer(device, 64),
            object_capacity: 64,
            instance_limit: ray_instance_limit(&device.limits()),
            forced_instance_limit: None,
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
        arena: &GeometryArena,
        textures: &[&wgpu::TextureView],
        parameters: &wgpu::Buffer,
        clusters: Option<(&wgpu::Buffer, &wgpu::Buffer)>,
    ) -> wgpu::BindGroup {
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: arena.vertex_buffer().as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: arena.index_buffer().as_entire_binding(),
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
            wgpu::BindGroupEntry {
                binding: 7,
                resource: parameters.as_entire_binding(),
            },
        ];
        // RTX Mega Geometry's page buffer and cluster table, or the placeholder where this
        // frame traces without them.
        if let Some(fallback) = self.cluster_fallback.as_ref() {
            let (pages, table) = clusters.unwrap_or((fallback, fallback));
            entries.push(wgpu::BindGroupEntry {
                binding: 8,
                resource: pages.as_entire_binding(),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 9,
                resource: table.as_entire_binding(),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ray scene"),
            layout: &self.scene_layout,
            entries: &entries,
        })
    }

    /// The TLAS every pass that traces binds, which RTX Mega Geometry builds into.
    pub fn tlas(&self) -> &wgpu::Tlas {
        &self.tlas
    }

    /// This frame's TLAS as raw instances and the BLAS they name, where the frame was
    /// prepared with [`RayFrame::raw_address`].
    pub fn take_raw_instances(&mut self) -> (Vec<RawTlasInstance>, Vec<wgpu::Blas>) {
        (
            std::mem::take(&mut self.raw_instances),
            std::mem::take(&mut self.raw_structures),
        )
    }

    pub fn materials(&self) -> &MaterialTable {
        &self.materials
    }

    pub fn materials_mut(&mut self) -> &mut MaterialTable {
        &mut self.materials
    }

    /// The most instances this frame's TLAS may hold: the device's budget
    /// ([`ray_instance_limit`]), or a test's smaller one.
    pub fn instance_limit(&self) -> u32 {
        self.forced_instance_limit
            .map_or(self.instance_limit, |forced| {
                forced.min(self.instance_limit)
            })
    }

    /// Narrows [`Self::instance_limit`] for a test; `None` gives the device's back.
    pub fn force_instance_limit(&mut self, limit: Option<u32>) {
        self.forced_instance_limit = limit;
    }

    /// The index run every terrain tile's grid shares, once the first tile has been met. Read
    /// back by a test only, which the web has no way to run.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn terrain_indices(&self) -> Option<ArenaRange> {
        self.terrain_indices
    }

    /// Forgets every BLAS, so the next frame builds them again. Called when the arena moves or
    /// a mesh is replaced under a handle that already has one.
    pub fn invalidate_mesh(&mut self, mesh: Handle<GpuMesh>) {
        self.blas.retain(|(handle, _), _| *handle != mesh);
    }

    /// The device's micromap builder, where it has one.
    pub fn set_micromap_builder(&mut self, builder: Option<Micromaps>) {
        self.micromap_builder = builder;
    }

    /// Attaches a masked mesh's micromap, or takes it away: the mesh's micromap BLAS is built
    /// again over the new one the next time it is traced.
    pub fn set_micromap(&mut self, mesh: Handle<GpuMesh>, attached: Option<AttachedMicromap>) {
        self.blas.remove(&(mesh, BlasKind::Micromap));
        self.micromap_failed.remove(&mesh);
        if let Some(builder) = self.micromap_builder.as_mut() {
            builder.forget(mesh);
        }
        match attached {
            Some(attached) => self.micromaps.insert(mesh, attached),
            None => self.micromaps.remove(&mesh),
        };
    }

    /// Takes away every micromap baked from `texture`, whose pixels have changed.
    pub fn forget_micromaps_of(&mut self, texture: Handle<GpuTexture>) {
        let stale: Vec<Handle<GpuMesh>> = self
            .micromaps
            .iter()
            .filter(|(_, attached)| attached.binding.texture == Some(texture))
            .map(|(mesh, _)| *mesh)
            .collect();
        for mesh in stale {
            self.set_micromap(mesh, None);
        }
    }

    /// What the frame's micromaps came to.
    pub fn micromap_stats(&self) -> MicromapStats {
        let mut stats = self
            .micromap_builder
            .as_ref()
            .map_or_else(Default::default, Micromaps::stats);
        stats.meshes = u32::try_from(self.micromap_meshes.len()).unwrap_or(u32::MAX);
        stats
    }

    /// After the frame's submission: the micromap builder lets go of what finished frames held.
    pub fn submitted(&mut self, queue: &wgpu::Queue) {
        if let Some(builder) = self.micromap_builder.as_mut() {
            builder.submitted(queue);
        }
    }

    /// This frame's micromap and micromap-BLAS builds, in a raw encoder of their own that goes
    /// to the GPU before [`Self::record`]'s builds; `None` when there are none.
    pub fn record_micromaps(
        &self,
        device: &wgpu::Device,
    ) -> Result<Option<wgpu::CommandBuffer>, String> {
        match self.micromap_builder.as_ref() {
            Some(builder) if !self.pending_micromap.is_empty() => builder.record(device),
            _ => Ok(None),
        }
    }

    /// What a masked instance of `mesh` drawn with `material` traces: its micromap BLAS where
    /// the frame may, the device builds micromaps, the mesh has one that was baked for this
    /// material as it is, and the device takes its levels; the masked BLAS otherwise.
    fn masked_kind(
        &self,
        frame: &RayFrame<'_>,
        mesh: Handle<GpuMesh>,
        material: Handle<Material>,
    ) -> BlasKind {
        let Some(builder) = self.micromap_builder.as_ref().filter(|_| frame.micromaps) else {
            return BlasKind::Masked;
        };
        let usable = !self.micromap_failed.contains(&mesh)
            && self.micromaps.get(&mesh).is_some_and(|attached| {
                attached.binding.micromap.max_level() <= builder.max_level()
                    && !self.materials.dropped().contains(&material)
                    && frame
                        .materials
                        .get(material)
                        .is_some_and(|m| attached.binding.matches(m, frame.textures))
            });
        match usable {
            true => BlasKind::Micromap,
            false => BlasKind::Masked,
        }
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
        arena: &mut GeometryArena,
        frame: &RayFrame<'_>,
    ) -> RayBuild {
        // A texture array that grew is a new layout: made here, before anything this frame makes
        // a bind group from it, and reported so the pipelines follow.
        let layout_changed = frame.table_stale
            && self
                .materials
                .upload(device, queue, frame.materials, frame.textures);
        if layout_changed {
            self.scene_layout =
                scene_layout(device, self.materials.texture_capacity(), self.clusters);
        }
        self.frame = frame.frame;
        self.pending.clear();
        self.pending_micromap.clear();
        self.micromap_meshes.clear();
        self.pending_skinned.clear();
        self.pending_terrain.clear();
        self.dispatches.clear();

        // Every structure the arena has moved under is stale: the buffer it was built from is
        // gone. That is the one thing that invalidates everything at once.
        let generation = arena.generation();
        for mesh in self.blas.values_mut() {
            if mesh.generation != generation {
                mesh.generation = generation;
                mesh.built = false;
            }
        }

        self.prepare_skinned(device, frame);
        self.prepare_terrain(device, queue, arena, frame);

        // The placements, in one list: static meshes first, then the skinned ones, then the
        // ground. Every index below follows this order, so two runs of a frame agree.
        let mut placements: Vec<Placement> =
            Vec::with_capacity(frame.instances.len() + frame.skinned.len() + frame.terrain.len());
        for instance in frame.instances {
            let mut kind = match (instance.masked, self.opaque_geometry) {
                (true, _) => self.masked_kind(frame, instance.mesh, instance.material),
                (false, true) => BlasKind::Opaque,
                (false, false) => BlasKind::Masked,
            };
            if !self.blas.contains_key(&(instance.mesh, kind)) {
                let range = match frame.meshes.contains(instance.mesh) {
                    true => arena.placement(instance.mesh).vertices,
                    false => None,
                };
                let Some(range) = range else {
                    continue;
                };
                // A micromap BLAS is made large enough for the build over the micromap, which
                // wgpu does not know to allow for; one that cannot be made traces masked.
                let micromap_size = match kind {
                    BlasKind::Micromap => {
                        let attached = &self.micromaps[&instance.mesh];
                        let builder = self
                            .micromap_builder
                            .as_mut()
                            .expect("only chosen with a builder");
                        match builder.prepare_mesh(device, instance.mesh, attached, &range) {
                            Ok(size) => Some(size),
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "a masked mesh's opacity micromap could not be made; it is \
                                     alpha tested at every candidate"
                                );
                                self.micromap_failed.insert(instance.mesh);
                                kind = BlasKind::Masked;
                                None
                            }
                        }
                    }
                    _ => None,
                };
                let key = (instance.mesh, kind);
                if let std::collections::hash_map::Entry::Vacant(slot) = self.blas.entry(key) {
                    let opaque = kind == BlasKind::Opaque;
                    let blas = match &micromap_size {
                        Some(size) => create_blas_sized(device, size.clone(), false),
                        None => create_blas(device, &range, false, opaque),
                    };
                    slot.insert(MeshBlas {
                        blas,
                        size: micromap_size.unwrap_or_else(|| blas_size(&range, opaque)),
                        range,
                        generation,
                        built: false,
                    });
                }
            }
            let key = (instance.mesh, kind);
            if kind == BlasKind::Micromap {
                self.micromap_meshes.insert(instance.mesh);
            }
            let mesh = self.blas.get_mut(&key).expect("inserted above");
            if !mesh.built {
                mesh.built = true;
                match kind {
                    BlasKind::Micromap => self.pending_micromap.push(instance.mesh),
                    _ => self.pending.push(key),
                }
            }
            let mesh = &self.blas[&key];
            placements.push(Placement {
                blas: PlacementBlas::Wgpu(mesh.blas.clone()),
                vertex_offset: mesh.range.vertex_offset,
                index_offset: mesh.range.index_offset,
                material: instance.material.index(),
                model: instance.model,
                previous_model: instance.previous_model,
                masked: instance.masked,
                double_sided: instance.double_sided,
                centre: centre_of(frame.meshes.get(instance.mesh), &instance.model),
                clusters: false,
                micromap: kind == BlasKind::Micromap,
            });
        }
        // The micromap BLAS this frame builds, for the raw encoder.
        if let Some(builder) = self.micromap_builder.as_mut() {
            let builds = self
                .pending_micromap
                .iter()
                .map(|&mesh| {
                    let entry = &self.blas[&(mesh, BlasKind::Micromap)];
                    MicromapBlas {
                        mesh,
                        blas: entry.blas.clone(),
                        range: entry.range,
                    }
                })
                .collect();
            builder.plan(builds);
        }
        // Virtual models traced through their clusters, where the proxies went before.
        for cluster in frame.clusters {
            placements.push(Placement {
                blas: PlacementBlas::Address(cluster.blas_address),
                vertex_offset: cluster.materials_count,
                index_offset: cluster.materials_base,
                material: cluster.material.index(),
                model: cluster.model,
                previous_model: cluster.previous_model,
                masked: cluster.masked,
                double_sided: cluster.double_sided,
                centre: cluster.centre,
                clusters: true,
                micromap: false,
            });
        }
        for skinned in frame.skinned {
            let Some(posed) = self.skinned.get(&(skinned.entity, skinned.part)) else {
                continue;
            };
            let source = match frame.meshes.contains(skinned.instance.mesh) {
                true => arena.placement(skinned.instance.mesh).vertices,
                false => None,
            };
            let Some(source) = source else {
                continue;
            };
            placements.push(Placement {
                blas: PlacementBlas::Wgpu(posed.blas.clone()),
                vertex_offset: posed.vertices.vertex_offset,
                // The indices are the source mesh's: skinning moves vertices and never
                // re-topologises.
                index_offset: source.index_offset,
                material: skinned.instance.material.index(),
                model: skinned.instance.model,
                previous_model: skinned.instance.previous_model,
                masked: skinned.instance.masked,
                double_sided: skinned.instance.double_sided,
                // The bind pose's centre: near enough to where a character stands to rank it
                // against the rest of the scene.
                centre: centre_of(
                    frame.meshes.get(skinned.instance.mesh),
                    &skinned.instance.model,
                ),
                clusters: false,
                micromap: false,
            });
        }
        let terrain_indices = self.terrain_indices;
        for tile in frame.terrain {
            let (Some(grid), Some(indices)) = (self.terrain.get(&tile.key), terrain_indices) else {
                continue;
            };
            placements.push(Placement {
                blas: PlacementBlas::Wgpu(grid.blas.clone()),
                vertex_offset: grid.vertices.vertex_offset,
                index_offset: indices.index_offset,
                material: self.materials.terrain_slot(),
                // The grid is already in world space, so the instance carries no transform.
                model: Mat4::IDENTITY,
                previous_model: Mat4::IDENTITY,
                masked: false,
                double_sided: false,
                centre: tile.origin
                    + Vec3::new(1.0, 0.0, 1.0) * (tile.cell * (TERRAIN_SAMPLES - 1) as f32 * 0.5),
                clusters: false,
                micromap: false,
            });
        }

        let limit = self.instance_limit();
        let offered = placements.len();
        if offered > limit as usize {
            if !self.warned {
                self.warned = true;
                tracing::warn!(
                    budget = limit,
                    offered,
                    "more geometry in the ray scene than the TLAS holds; the nearest is kept \
                     and the rest is left out of reflections"
                );
            }
            let centres: Vec<Vec3> = placements.iter().map(|p| p.centre).collect();
            let kept = nearest_instances(&centres, frame.camera, limit as usize);
            let mut kept = kept.into_iter().peekable();
            let mut index = 0;
            placements.retain(|_| {
                let keep = kept.next_if_eq(&index).is_some();
                index += 1;
                keep
            });
        }

        let count = u32::try_from(placements.len()).expect("clamped to the budget");
        if count > self.tlas_capacity {
            self.tlas_capacity = count.next_power_of_two().min(self.instance_limit);
            self.tlas = create_tlas(device, self.tlas_capacity);
        }
        if count > self.object_capacity {
            self.object_capacity = count.next_power_of_two().min(self.instance_limit);
            self.objects = create_object_buffer(device, self.object_capacity);
        }

        let mut objects = Vec::with_capacity(placements.len());
        for placement in &placements {
            let mut flags = 0;
            if placement.masked {
                flags |= RayObject::MASKED;
            }
            if placement.double_sided {
                flags |= RayObject::DOUBLE_SIDED;
            }
            if placement.clusters {
                flags |= RayObject::CLUSTERS;
            }
            if placement.micromap {
                flags |= RayObject::MICROMAP;
            }
            objects.push(RayObject {
                vertex_offset: placement.vertex_offset,
                index_offset: placement.index_offset,
                material: placement.material,
                flags,
                previous_model: placement.previous_model.to_cols_array_2d(),
            });
        }
        self.raw = frame.raw_address.is_some();
        self.raw_instances.clear();
        self.raw_structures.clear();
        if let Some(address) = frame.raw_address {
            // RTX Mega Geometry builds the TLAS: the same instances, naming each BLAS by its
            // address, and the BLAS held until the frame is done.
            for (index, placement) in placements.iter().enumerate() {
                let blas_address = match &placement.blas {
                    PlacementBlas::Wgpu(blas) => {
                        self.raw_structures.push(blas.clone());
                        address(blas)
                    }
                    PlacementBlas::Address(address) => *address,
                };
                let index = u32::try_from(index).expect("clamped to the budget");
                self.raw_instances.push(RawTlasInstance {
                    transform: row_major_3x4(&placement.model),
                    custom_index_and_mask: (index & 0x00ff_ffff) | (0xff << 24),
                    sbt_offset_and_flags: 0,
                    blas_address,
                });
            }
        } else {
            let slots = self
                .tlas
                .get_mut_slice(0..self.tlas_capacity as usize)
                .expect("the capacity is the TLAS's own");
            for (index, placement) in placements.iter().enumerate() {
                let PlacementBlas::Wgpu(blas) = &placement.blas else {
                    unreachable!("cluster BLAS are only offered to a raw TLAS");
                };
                slots[index] = Some(wgpu::TlasInstance::new(
                    blas,
                    row_major_3x4(&placement.model),
                    u32::try_from(index).expect("clamped to the budget"),
                    0xff,
                ));
            }
            // Instances past this frame's are cleared, or last frame's would still be traced.
            for slot in &mut slots[objects.len()..] {
                *slot = None;
            }
        }
        if !objects.is_empty() {
            queue.write_buffer(&self.objects, 0, bytemuck::cast_slice(&objects));
        }

        self.build = RayBuild {
            instances: count,
            blas_builds: u32::try_from(
                self.pending.len()
                    + self.pending_micromap.len()
                    + self.pending_skinned.len()
                    + self.pending_terrain.len(),
            )
            .expect("one per mesh, character and tile"),
            skinned: u32::try_from(frame.skinned.len()).expect("clamped to the budget"),
            terrain_tiles: u32::try_from(frame.terrain.len()).expect("clamped to the budget"),
            instances_dropped: u32::try_from(offered - placements.len())
                .expect("fewer than were offered"),
            layout_changed,
        };
        self.build
    }

    /// Gives each skinned entity a structure over the posed copy the skinning pass filled.
    ///
    /// The vertices are already there: [`crate::skinning`] posed them this frame for the raster
    /// passes, and a ray reads the same bytes the forward pass drew. All this has to decide is
    /// whether the structure over them can be refitted — the usual case, a character moving —
    /// or has to be built again, which is what a copy landing somewhere else in the arena
    /// means.
    fn prepare_skinned(&mut self, device: &wgpu::Device, frame: &RayFrame<'_>) {
        for skinned in frame.skinned {
            let key = (skinned.entity, skinned.part);
            let range = skinned.vertices;
            let opaque = !skinned.instance.masked && self.opaque_geometry;
            // A copy that moved — the skinning pass alternating, or a mesh replaced under the
            // same handle — is a structure built over vertices that are no longer its own; and
            // one whose material became masked, or stopped being, is built with the other
            // geometry flag.
            let moved = self
                .skinned
                .get(&key)
                .is_some_and(|posed| posed.vertices != range || posed.opaque != opaque);
            if moved && let Some(posed) = self.skinned.get_mut(&key) {
                posed.vertices = range;
                posed.blas = create_blas(device, &range, true, opaque);
                posed.size = blas_size(&range, opaque);
                posed.opaque = opaque;
                posed.built = false;
            }
            let posed = self.skinned.entry(key).or_insert_with(|| SkinnedInstance {
                vertices: range,
                blas: create_blas(device, &range, true, opaque),
                size: blas_size(&range, opaque),
                opaque,
                built: false,
                seen: frame.frame,
            });
            posed.seen = frame.frame;
            posed.built = true;
            // A posed mesh moves every frame, so its structure is refitted every frame.
            self.pending_skinned.push(key);
        }
        // Characters nobody offered this frame are gone; their structures go with them. The
        // arena space is the skinning pass's, and it ages its copies out the same way.
        let frame_number = frame.frame;
        self.skinned.retain(|_, posed| posed.seen == frame_number);
    }

    /// Fills a grid in the arena for each resident tile whose heights have changed, and builds
    /// a structure over it. Unlike a character, ground stands still: the grid and its structure
    /// are written once and traced for as long as the tile is resident and unedited.
    fn prepare_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        arena: &mut GeometryArena,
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
            self.terrain_indices = Some(arena.insert(device, queue, &[], &indices));
        }
        for tile in frame.terrain {
            let stale = self
                .terrain
                .get(&tile.key)
                .is_none_or(|grid| grid.version != tile.version);
            if stale {
                // A grid's range carries the index run every tile shares, which is not the
                // grid's to give back: only its vertices were reserved.
                if let Some(grid) = self.terrain.remove(&tile.key) {
                    arena.remove_reserved(grid.vertices);
                }
                // A tile the arena has no room for is left out of the ray scene, as a mesh
                // past the arena's ceiling is (ADR 0065).
                if !arena.fits_vertices(RAY_TERRAIN_VERTICES) {
                    continue;
                }
                let indices = self.terrain_indices.expect("written above");
                let range = arena.reserve(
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
                        // The ground is never masked.
                        blas: create_blas(device, &range, false, self.opaque_geometry),
                        size: blas_size(&range, self.opaque_geometry),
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
                        resource: arena.vertex_buffer().as_entire_binding(),
                    },
                ],
            });
            self.dispatches.push(Dispatch {
                group,
                extra: tile.bind_group.clone(),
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
            arena.remove_reserved(grid.vertices);
        }
    }

    /// Marks every terrain grid stale, so each tile's is filled again from where the tile now
    /// is (a floating origin's rebase, Phase 55c). The grids are world-space; the old ones go
    /// back to the arena as the new ones are made.
    pub(crate) fn invalidate_terrain(&mut self) {
        for grid in self.terrain.values_mut() {
            grid.version = u64::MAX;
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
    pub fn record(&self, arena: &GeometryArena, encoder: &mut wgpu::CommandEncoder) {
        if !self.dispatches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee ray scene geometry"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.compute.terrain);
            for dispatch in &self.dispatches {
                pass.set_bind_group(0, &dispatch.group, &dispatch.offsets);
                pass.set_bind_group(1, &dispatch.extra, &[]);
                pass.dispatch_workgroups(dispatch.workgroups.0, dispatch.workgroups.1, 1);
            }
        }
        let mut entries: Vec<wgpu::BlasBuildEntry<'_>> = Vec::new();
        for key in &self.pending {
            let mesh = &self.blas[key];
            entries.push(Self::triangles(arena, &mesh.blas, &mesh.size, &mesh.range));
        }
        for key in &self.pending_skinned {
            let posed = &self.skinned[key];
            entries.push(Self::triangles(
                arena,
                &posed.blas,
                &posed.size,
                &posed.vertices,
            ));
        }
        for key in &self.pending_terrain {
            let grid = &self.terrain[key];
            entries.push(Self::triangles(
                arena,
                &grid.blas,
                &grid.size,
                &grid.vertices,
            ));
        }
        if self.raw {
            // RTX Mega Geometry builds the TLAS in its own encoder, after these.
            encoder.build_acceleration_structures(entries.iter(), []);
        } else {
            encoder.build_acceleration_structures(entries.iter(), [&self.tlas]);
        }
    }

    /// One structure's geometry, read out of the arena.
    fn triangles<'a>(
        arena: &'a GeometryArena,
        blas: &'a wgpu::Blas,
        size: &'a wgpu::BlasTriangleGeometrySizeDescriptor,
        range: &ArenaRange,
    ) -> wgpu::BlasBuildEntry<'a> {
        wgpu::BlasBuildEntry {
            blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                size,
                vertex_buffer: arena.vertex_buffer(),
                first_vertex: range.vertex_offset,
                vertex_stride: ARENA_VERTEX_STRIDE,
                index_buffer: Some(arena.index_buffer()),
                first_index: Some(range.index_offset),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        }
    }
}

/// What a TLAS instance names: a BLAS wgpu made, or a cluster BLAS by its address.
enum PlacementBlas {
    Wgpu(wgpu::Blas),
    Address(u64),
}

/// One thing in the frame's TLAS, whatever it came from.
struct Placement {
    blas: PlacementBlas,
    vertex_offset: u32,
    index_offset: u32,
    /// The material's entry in the table, which for the ground is the table's own.
    material: u32,
    model: Mat4,
    previous_model: Mat4,
    masked: bool,
    double_sided: bool,
    /// Where it is in the world, for ranking it against the camera when the TLAS is full.
    centre: Vec3,
    /// A virtual model's cluster BLAS (RTX Mega Geometry).
    clusters: bool,
    /// A masked mesh's BLAS over its opacity micromap.
    micromap: bool,
}

/// The world-space centre of a mesh's bounds under `model`, or the model's origin where the
/// mesh is gone.
fn centre_of(mesh: Option<&GpuMesh>, model: &Mat4) -> Vec3 {
    let local = mesh.map_or(Vec3::ZERO, |mesh| {
        let bounds = mesh.bounds();
        (bounds.min + bounds.max) * 0.5
    });
    model.transform_point3(local)
}

/// Bytes of one dispatch's parameters (`vec4` twice, as both shaders declare them).
const PARAMS_BYTES: u64 = 32;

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
        let write = wgpu::BufferBindingType::Storage { read_only: false };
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
            terrain: pipeline(
                "ackee ray terrain",
                &[Some(&params_layout), Some(terrain_layout)],
                &terrain_module,
                "cs_terrain",
            ),
            terrain_layout: params_layout,
        }
    }
}

/// The layout every pass that traces binds as group 1. Must match `common/ray_scene.wgsl`,
/// which declares bindings 8 and 9 under `MEGA_GEOMETRY` as `clusters` adds them here.
fn scene_layout(
    device: &wgpu::Device,
    texture_capacity: u32,
    clusters: bool,
) -> wgpu::BindGroupLayout {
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
    let mut entries = vec![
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
        // The global material parameters, the same buffer the rasterized materials bind --
        // as storage here, because a bind group may not hold both a binding array (the
        // bindless textures above) and a uniform buffer.
        storage(7),
    ];
    if clusters {
        // RTX Mega Geometry: the resident page buffer a cluster hit reads its vertices from,
        // and the cluster table its geometry index names.
        entries.push(storage(8));
        entries.push(storage(9));
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee ray scene layout"),
        entries: &entries,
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

/// The geometry of a structure over `range`. Masked materials are alpha tested at the
/// candidate hit, so their geometry is not opaque: marking it so would let the driver commit
/// the hit before the shader could refuse it. Every other material's is (`opaque`), so a ray
/// commits a hit on it in the traversal and the shader's candidate loop never sees it — which
/// is why a mesh's structure is keyed by what it is drawn with as well as by the mesh
/// ([`BlasKind`]). Until Phase 28h every structure was built non-opaque, shared between the
/// materials a mesh is drawn with, and the shader confirmed each candidate of an opaque
/// material at once: the same hits, through the slow path.
pub(crate) fn blas_size(
    range: &ArenaRange,
    opaque: bool,
) -> wgpu::BlasTriangleGeometrySizeDescriptor {
    wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count: range.vertex_count,
        index_format: Some(wgpu::IndexFormat::Uint32),
        index_count: Some(range.index_count),
        flags: match opaque {
            true => wgpu::AccelerationStructureGeometryFlags::OPAQUE,
            false => wgpu::AccelerationStructureGeometryFlags::empty(),
        },
    }
}

/// A structure over one arena range. `updating` is for geometry that moves every frame -- a
/// skinned character -- whose structure is refitted rather than rebuilt: a refit keeps the tree
/// the first build worked out and only moves its boxes, which is far cheaper and slowly worse
/// as the pose drifts from the one it was built in. Static geometry takes the better tree.
fn create_blas(
    device: &wgpu::Device,
    range: &ArenaRange,
    updating: bool,
    opaque: bool,
) -> wgpu::Blas {
    create_blas_sized(device, blas_size(range, opaque), updating)
}

/// The flags a static mesh's BLAS is made and built with.
pub(crate) const BLAS_FLAGS: wgpu::AccelerationStructureFlags =
    wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE;

/// A structure made for `size`: a mesh's own, or one grown for its micromap
/// ([`crate::opacity_micromap`]).
fn create_blas_sized(
    device: &wgpu::Device,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
    updating: bool,
) -> wgpu::Blas {
    let mut flags = BLAS_FLAGS;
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
            descriptors: vec![size],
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
            parameters: [0; 4],
        };
        assert!(bare.textures.iter().all(|&slot| slot == NO_TEXTURE));
        assert_eq!(bare.extra[0], NO_TEXTURE);
        assert!(
            bare.parameters.iter().all(|&code| code == 0),
            "a material that names no global parameter multiplies by nothing"
        );
        // The shader reads the table as a tightly packed array, so its stride must be the
        // struct's size with no padding surprises.
        assert_eq!(size_of::<RayMaterial>(), 96);
        assert_eq!(align_of::<RayMaterial>(), 4);
    }

    /// Past the budget the nearest are kept — not the first offered — ties go to the one that
    /// came first, and the survivors keep the order they came in.
    #[test]
    fn a_full_tlas_keeps_the_instances_nearest_the_camera() {
        let camera = Vec3::new(0.0, 0.0, 0.0);
        // Offered far to near, the way a level streamed in from its far end would be.
        let centres: Vec<Vec3> = (0..10)
            .map(|i| Vec3::new(0.0, 0.0, (10 - i) as f32))
            .collect();
        assert_eq!(nearest_instances(&centres, camera, 3), vec![7, 8, 9]);
        // Under the budget, everything, in order.
        assert_eq!(
            nearest_instances(&centres, camera, 10),
            (0..10).collect::<Vec<_>>()
        );
        assert_eq!(
            nearest_instances(&centres, camera, 64),
            (0..10).collect::<Vec<_>>()
        );
        assert!(nearest_instances(&centres, camera, 0).is_empty());

        // Ties: four at the same distance and room for two keeps the first two offered, on
        // any side of the camera.
        let ring = [
            Vec3::new(5.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 9.0),
            Vec3::new(-5.0, 0.0, 0.0),
            Vec3::new(0.0, 5.0, 0.0),
            Vec3::new(0.0, 0.0, -5.0),
        ];
        assert_eq!(nearest_instances(&ring, camera, 2), vec![0, 2]);
        assert_eq!(nearest_instances(&ring, camera, 4), vec![0, 2, 3, 4]);

        // The camera moving changes the answer; the same camera never does.
        let row: Vec<Vec3> = (0..100).map(|i| Vec3::new(i as f32, 0.0, 0.0)).collect();
        let at_end = nearest_instances(&row, Vec3::new(99.0, 0.0, 0.0), 10);
        assert_eq!(at_end, (90..100).collect::<Vec<_>>());
        let middle = nearest_instances(&row, Vec3::new(50.2, 0.0, 0.0), 5);
        assert_eq!(middle, vec![48, 49, 50, 51, 52]);
        assert_eq!(
            middle,
            nearest_instances(&row, Vec3::new(50.2, 0.0, 0.0), 5)
        );
        // A NaN centre (a degenerate transform) ranks last rather than poisoning the sort.
        let mut poisoned = row.clone();
        poisoned[50] = Vec3::splat(f32::NAN);
        assert!(!nearest_instances(&poisoned, Vec3::new(50.2, 0.0, 0.0), 5).contains(&50));
    }

    /// The budgets come from the device, with the object buffer and the D3D12 heap as the
    /// two places the engine's own layout narrows them.
    #[test]
    fn the_budgets_follow_the_device() {
        let mut limits = wgpu::Limits::downlevel_defaults();
        limits.max_tlas_instance_count = 1 << 24;
        // 128 MiB of 80-byte objects.
        assert_eq!(size_of::<RayObject>(), 80);
        assert_eq!(ray_instance_limit(&limits), 1_677_721);
        limits.max_tlas_instance_count = 1_000;
        assert_eq!(ray_instance_limit(&limits), 1_000);
        limits.max_tlas_instance_count = 0;
        assert_eq!(ray_instance_limit(&limits), 1, "never zero: a TLAS of one");

        // D3D12's heap is a million descriptors as the renderer asks for it: an eighth.
        limits.max_binding_array_elements_per_shader_stage = 1 << 20;
        let dx12 = wgpu::Backend::Dx12;
        let vulkan = wgpu::Backend::Vulkan;
        assert_eq!(bindless_texture_limit(&limits, dx12), 125_000);
        // Vulkan has no such heap.
        assert_eq!(bindless_texture_limit(&limits, vulkan), 1 << 20);
        // A device below the table's starting size starts at its own limit.
        limits.max_binding_array_elements_per_shader_stage = 500;
        assert_eq!(bindless_texture_limit(&limits, dx12), 500);
        assert_eq!(bindless_texture_limit(&limits, vulkan), 500);
        assert!(INITIAL_BINDLESS_TEXTURES.min(bindless_texture_limit(&limits, vulkan)) == 500);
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
