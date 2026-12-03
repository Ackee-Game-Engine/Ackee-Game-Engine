//! Runtime meshes (ABI 1.54, ADR 0154): geometry and materials gameplay makes while the game
//! runs, for a road laid along a curve, a fence the player drags out, terrain it digs.
//!
//! A [`MeshData`] is vertex data and triangles, split into submeshes that each wear a material
//! slot. [`Context::create_mesh`] hands it to the engine and answers a [`MeshHandle`];
//! [`Context::update_mesh`] replaces the geometry of a mesh in place (every entity wearing it
//! is drawn with the new geometry and new bounds) and [`Context::destroy_mesh`] frees it.
//! Materials are [`MaterialRef`]s: a material file by path ([`Context::material_asset`]) or one
//! made from a few numbers ([`Context::create_material`]). [`Context::spawn_mesh`] spawns an
//! entity wearing a mesh, and [`Context::set_mesh_of`] dresses an entity that is already there.
//!
//! The entity is an ordinary one: drawn, lit and shadowed as an imported model is, culled by
//! its mesh's bounds, moved with [`Context::set_transform_of`] (in the frame it spawns too)
//! and removed with `despawn`. With [`MeshFlags::COLLIDER`] it also gets a fixed triangle
//! collider, so [`Context::raycast`] and bodies hit it.
//!
//! What a frame makes or changes is uploaded at the end of it, every mesh at once; making
//! or updating a mesh costs a copy of its data until then. The meshes are the world's and
//! last until destroyed (or the game ends), whatever happens to the entities wearing them.
//! On an older host every call answers `None` or `false`, and does nothing.

use ackee_script_api::*;

use crate::{Color, Context, Entity, Transform, Vec3};

/// A runtime mesh the engine holds ([`Context::create_mesh`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeshHandle(pub u32);

/// A material an entity's submesh wears: a material file ([`Context::material_asset`]) or a
/// runtime material ([`Context::create_material`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MaterialRef(pub u32);

/// A run of a mesh's indices and the material slot it wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Submesh {
    /// The first index of the run, into [`MeshData::indices`]: a multiple of three.
    pub first_index: u32,
    /// How many indices: a multiple of three, not zero.
    pub index_count: u32,
    /// Which of the entity's materials it wears (the index into the `materials` given to
    /// [`Context::spawn_mesh`]).
    pub material_slot: u32,
}

/// A mesh's geometry. `positions` and `normals` hold one entry per vertex; `uvs` and `colors`
/// one per vertex too, or none (UVs of zero, white). `indices` are a triangle list,
/// counter-clockwise front faces seen from the side the normals point to. No `submeshes` is
/// one submesh of every index wearing slot 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Linear RGBA, multiplying the material's base colour.
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub submeshes: Vec<Submesh>,
}

impl MeshData {
    /// Empties every list, keeping their memory for the next build.
    pub fn clear(&mut self) {
        self.positions.clear();
        self.normals.clear();
        self.uvs.clear();
        self.colors.clear();
        self.indices.clear();
        self.submeshes.clear();
    }

    /// Adds a vertex (with a colour only where the mesh has colours, and a UV only where it
    /// has UVs or this is its first vertex) and answers its index.
    pub fn push_vertex(&mut self, position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> u32 {
        let index = self.positions.len() as u32;
        self.positions.push(position);
        self.normals.push(normal);
        if self.uvs.len() == index as usize {
            self.uvs.push(uv);
        }
        index
    }

    /// Adds a triangle of three vertices' indices.
    pub fn push_triangle(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend_from_slice(&[a, b, c]);
    }

    /// Closes a submesh: every index added since the last one (or the start) wears `slot`.
    /// Nothing for no new indices.
    pub fn end_submesh(&mut self, slot: u32) {
        let first = self
            .submeshes
            .last()
            .map_or(0, |s| s.first_index + s.index_count);
        let count = self.indices.len() as u32 - first;
        if count > 0 {
            self.submeshes.push(Submesh {
                first_index: first,
                index_count: count,
                material_slot: slot,
            });
        }
    }
}

/// What an entity wearing a mesh gets beside its drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MeshFlags(pub u32);

impl MeshFlags {
    /// Nothing more.
    pub const NONE: Self = Self(0);
    /// A fixed triangle collider of the mesh, made again whenever it changes, so raycasts and
    /// bodies hit it.
    pub const COLLIDER: Self = Self(ACKEE_MESH_COLLIDER);
}

/// A material made from numbers ([`Context::create_material`]): lit, and blended where
/// `base_color`'s alpha is below 1. Enough for asphalt, paint, concrete and kerb stone.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeMaterial {
    /// Linear RGBA; multiplied by the texture where there is one.
    pub base_color: Color,
    /// 0 (mirror) to 1 (chalk).
    pub roughness: f32,
    /// 0 (paint, stone) to 1 (bare metal).
    pub metallic: f32,
    /// Linear RGB, added on top of the lighting.
    pub emissive: Vec3,
    /// An sRGB image relative to the asset directory, tiled across the surface.
    pub texture: Option<String>,
    /// How many times the texture repeats per UV unit, in U and V.
    pub uv_scale: [f32; 2],
    /// Back faces are drawn too.
    pub double_sided: bool,
    /// It casts shadows: false for paint lying on a road.
    pub cast_shadows: bool,
}

impl Default for RuntimeMaterial {
    fn default() -> Self {
        Self {
            base_color: Color::WHITE,
            roughness: 0.5,
            metallic: 0.0,
            emissive: Vec3::ZERO,
            texture: None,
            uv_scale: [1.0, 1.0],
            double_sided: false,
            cast_shadows: true,
        }
    }
}

/// The mesh's lists as the ABI carries them.
struct RawMesh {
    positions: Vec<AckeeVec3>,
    normals: Vec<AckeeVec3>,
    uvs: Vec<AckeeVec2>,
    colors: Vec<AckeeColor>,
    submeshes: Vec<AckeeSubmesh>,
}

impl RawMesh {
    fn new(data: &MeshData) -> Self {
        let v3 = |&[x, y, z]: &[f32; 3]| AckeeVec3 { x, y, z };
        Self {
            positions: data.positions.iter().map(v3).collect(),
            normals: data.normals.iter().map(v3).collect(),
            uvs: data.uvs.iter().map(|&[x, y]| AckeeVec2 { x, y }).collect(),
            colors: data
                .colors
                .iter()
                .map(|&[r, g, b, a]| AckeeColor { r, g, b, a })
                .collect(),
            submeshes: data
                .submeshes
                .iter()
                .map(|s| AckeeSubmesh {
                    first_index: s.first_index,
                    index_count: s.index_count,
                    material_slot: s.material_slot,
                })
                .collect(),
        }
    }
}

/// A list's length as the ABI's count; a list too long for one is refused by the host as a
/// count that does not match.
fn count<T>(list: &[T]) -> u32 {
    u32::try_from(list.len()).unwrap_or(u32::MAX)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.54 runtime mesh calls.
    pub fn has_runtime_meshes(&self) -> bool {
        self.api().abi_minor >= ACKEE_RUNTIME_MESHES_MINOR
    }

    /// Makes a mesh of `data`, uploaded at the end of the frame. `None` for data the host
    /// refuses (no vertices, lists of different lengths, an index past the vertices, indices
    /// not whole triangles, a submesh outside them, a value that is not finite), in a parallel
    /// tick, and on an older host.
    pub fn create_mesh(&mut self, data: &MeshData) -> Option<MeshHandle> {
        if !self.has_runtime_meshes() {
            return None;
        }
        let raw = RawMesh::new(data);
        let mesh = host_call!(
            self,
            mesh_create,
            raw.positions.as_ptr(),
            count(&raw.positions),
            raw.normals.as_ptr(),
            count(&raw.normals),
            raw.uvs.as_ptr(),
            count(&raw.uvs),
            raw.colors.as_ptr(),
            count(&raw.colors),
            data.indices.as_ptr(),
            count(&data.indices),
            raw.submeshes.as_ptr(),
            count(&raw.submeshes),
        );
        (mesh != 0).then_some(MeshHandle(mesh))
    }

    /// Replaces `mesh`'s geometry with `data`, checked as [`Context::create_mesh`] checks it.
    /// Every entity wearing it is drawn with the new geometry, and its new bounds, from the
    /// end of the frame; a collider of it is made again. False for a mesh that is not there,
    /// data refused, in a parallel tick, and on an older host.
    pub fn update_mesh(&mut self, mesh: MeshHandle, data: &MeshData) -> bool {
        if !self.has_runtime_meshes() {
            return false;
        }
        let raw = RawMesh::new(data);
        host_call!(
            self,
            mesh_update,
            mesh.0,
            raw.positions.as_ptr(),
            count(&raw.positions),
            raw.normals.as_ptr(),
            count(&raw.normals),
            raw.uvs.as_ptr(),
            count(&raw.uvs),
            raw.colors.as_ptr(),
            count(&raw.colors),
            data.indices.as_ptr(),
            count(&data.indices),
            raw.submeshes.as_ptr(),
            count(&raw.submeshes),
        )
    }

    /// Frees `mesh`. The entities wearing it stay, drawn with nothing (and without its
    /// collider) from the end of the frame. False for a mesh that is not there, in a parallel
    /// tick, and on an older host.
    pub fn destroy_mesh(&mut self, mesh: MeshHandle) -> bool {
        self.has_runtime_meshes() && host_call!(self, mesh_destroy, mesh.0)
    }

    /// The material file `path` (`*.material.ron`, relative to the asset directory), the same
    /// [`MaterialRef`] each time it is asked for. `None` for an empty path or one leaving the
    /// asset directory, in a parallel tick, and on an older host; a file that will not load
    /// draws as the default material, as it would in a scene.
    pub fn material_asset(&mut self, path: &str) -> Option<MaterialRef> {
        if !self.has_runtime_meshes() {
            return None;
        }
        let material = host_call!(self, material_load, path.as_ptr().cast(), path.len());
        (material != 0).then_some(MaterialRef(material))
    }

    /// Makes a material of `material`'s numbers (and texture). `None` for a number that is not
    /// finite, a texture path leaving the asset directory, in a parallel tick, and on an older
    /// host.
    pub fn create_material(&mut self, material: &RuntimeMaterial) -> Option<MaterialRef> {
        if !self.has_runtime_meshes() {
            return None;
        }
        let mut flags = 0;
        if material.double_sided {
            flags |= ACKEE_MATERIAL_DOUBLE_SIDED;
        }
        if !material.cast_shadows {
            flags |= ACKEE_MATERIAL_NO_SHADOWS;
        }
        let desc = AckeeMaterialDesc {
            struct_size: size_of::<AckeeMaterialDesc>() as u32,
            flags,
            base_color: material.base_color.raw(),
            emissive: AckeeVec3 {
                x: material.emissive.x,
                y: material.emissive.y,
                z: material.emissive.z,
            },
            roughness: material.roughness,
            metallic: material.metallic,
            uv_scale: AckeeVec2 {
                x: material.uv_scale[0],
                y: material.uv_scale[1],
            },
        };
        let texture = material.texture.as_deref().unwrap_or("");
        let handle = host_call!(
            self,
            material_create,
            &desc,
            texture.as_ptr().cast(),
            texture.len()
        );
        (handle != 0).then_some(MaterialRef(handle))
    }

    /// Frees `material`; entities wearing it draw with the default material from the end of
    /// the frame. False for a material that is not there, in a parallel tick, and on an older
    /// host.
    pub fn destroy_material(&mut self, material: MaterialRef) -> bool {
        self.has_runtime_meshes() && host_call!(self, material_destroy, material.0)
    }

    /// Spawns an entity at `transform` wearing `mesh`: submesh slot `i` in `materials[i]`
    /// (a slot past the list wears the default material). It is drawn from the end of the
    /// frame. `None` for a mesh that is not there, in a parallel tick, and on an older host.
    pub fn spawn_mesh(
        &mut self,
        mesh: MeshHandle,
        materials: &[MaterialRef],
        transform: &Transform,
        flags: MeshFlags,
    ) -> Option<Entity> {
        if !self.has_runtime_meshes() {
            return None;
        }
        let raw = transform.to_raw();
        let materials: Vec<u32> = materials.iter().map(|m| m.0).collect();
        let entity = Entity(host_call!(
            self,
            mesh_spawn,
            mesh.0,
            materials.as_ptr(),
            count(&materials),
            &raw,
            flags.0
        ));
        (entity.0 != AckeeEntity::default()).then_some(entity)
    }

    /// Dresses `entity` in `mesh` with `materials` (as [`Context::spawn_mesh`] takes them), in
    /// place of what it wore; `None` takes the runtime mesh it wears off. False for a dead
    /// entity, a mesh that is not there, in a parallel tick, and on an older host.
    pub fn set_mesh_of(
        &mut self,
        entity: Entity,
        mesh: Option<MeshHandle>,
        materials: &[MaterialRef],
        flags: MeshFlags,
    ) -> bool {
        if !self.has_runtime_meshes() {
            return false;
        }
        let materials: Vec<u32> = materials.iter().map(|m| m.0).collect();
        host_call!(
            self,
            mesh_set_of,
            entity.0,
            mesh.map_or(0, |m| m.0),
            materials.as_ptr(),
            count(&materials),
            flags.0
        )
    }
}
