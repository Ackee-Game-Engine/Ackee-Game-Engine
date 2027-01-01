//! ABI 1.54 engine functions (ADR 0154): runtime meshes, geometry and materials gameplay makes
//! while the game runs.
//!
//! The calls check what a module hands over and keep it in [`RuntimeMeshes`], a resource of
//! the world, under a handle the module is answered with at once. The engine uploads at the
//! end of the frame (`ackee_engine`'s `runtime_meshes`): what a frame made or changed, every
//! mesh at once, then the entities wearing them. A mesh's vertex data is not kept once it is
//! on the GPU, except as a collider's triangles for a mesh an entity wants a collider of.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ackee_core::Handle;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{Collider, ColliderMesh, MeshGeometry};
use ackee_render::{GpuMesh, Material, MeshParts, MeshRenderer};
use ackee_script_api::*;

use crate::api::{HostState, from_abi_transform};
use crate::{from_abi_entity, to_abi_entity};

/// A runtime mesh's geometry as checked: one entry per vertex in each list (`uvs` and
/// `colors` may be empty), a triangle list, and the runs of it each material slot wears.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeMeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Never empty once checked: a mesh made without submeshes is one of every index, slot 0.
    pub submeshes: Vec<RuntimeSubmesh>,
}

/// A run of a runtime mesh's indices and the material slot it wears.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeSubmesh {
    pub first_index: u32,
    pub index_count: u32,
    pub material_slot: u32,
}

impl RuntimeMeshData {
    /// The smallest box holding every vertex: `(min, max)`.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in &self.positions {
            for i in 0..3 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        (min, max)
    }

    /// The triangles for a collider.
    pub fn collider_geometry(&self) -> MeshGeometry {
        MeshGeometry {
            vertices: self.positions.iter().map(|&p| p.into()).collect(),
            indices: self.indices.as_chunks::<3>().0.to_vec(),
        }
    }
}

/// A runtime mesh: what is to be uploaded, and what has been.
#[derive(Debug, Clone, Default)]
pub struct RuntimeMesh {
    /// One more each time its geometry changes; an entity wearing it is brought up to date
    /// when the one it was dressed with is older.
    pub generation: u64,
    /// Geometry made or changed this frame, for the engine to upload; `None` once it has.
    pub pending: Option<RuntimeMeshData>,
    /// Its submeshes on the GPU, each with its material slot, in the order of its submeshes.
    /// Empty without a renderer.
    pub gpu: Vec<(Handle<GpuMesh>, u32)>,
    /// Its triangles, kept for colliders once an entity has asked for one.
    pub collider: Option<Arc<MeshGeometry>>,
    /// Whether an entity has asked for a collider of it: its triangles are kept from the next
    /// change on.
    pub wants_collider: bool,
    /// Its vertices' box, `(min, max)`.
    pub bounds: ([f32; 3], [f32; 3]),
}

/// What a runtime material is made from.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeMaterialSource {
    /// Parameters, and a texture relative to the asset directory.
    Params {
        desc: AckeeMaterialDesc,
        texture: Option<String>,
    },
    /// A material file, relative to the asset directory.
    File(String),
}

/// A runtime material: what it is made from and, once the engine has made it, its handle.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeMaterial {
    pub source: RuntimeMaterialSource,
    pub gpu: Option<Handle<Material>>,
}

/// Every runtime mesh and material of the world, by the handles modules hold (ABI 1.54).
#[derive(Debug, Default)]
pub struct RuntimeMeshes {
    next_mesh: u32,
    next_material: u32,
    pub meshes: BTreeMap<u32, RuntimeMesh>,
    pub materials: BTreeMap<u32, RuntimeMaterial>,
    /// Material files by path, so a file asked for twice is one material.
    pub material_files: HashMap<String, u32>,
    /// One more each time a material is made, made on the GPU or freed.
    pub materials_generation: u64,
    /// GPU meshes and materials freed this frame, for the engine to release.
    pub freed_meshes: Vec<Handle<GpuMesh>>,
    pub freed_materials: Vec<Handle<Material>>,
    /// The material a slot without one wears, made by the engine when first needed.
    pub default_material: Option<Handle<Material>>,
}

impl RuntimeMeshes {
    pub(crate) fn add_mesh(&mut self, data: RuntimeMeshData) -> u32 {
        self.next_mesh = self.next_mesh.checked_add(1).unwrap_or(1);
        while self.next_mesh == 0 || self.meshes.contains_key(&self.next_mesh) {
            self.next_mesh = self.next_mesh.wrapping_add(1);
        }
        let mut mesh = RuntimeMesh::default();
        mesh.set(data);
        self.meshes.insert(self.next_mesh, mesh);
        self.next_mesh
    }

    pub(crate) fn add_material(&mut self, source: RuntimeMaterialSource) -> u32 {
        self.next_material = self.next_material.checked_add(1).unwrap_or(1);
        while self.next_material == 0 || self.materials.contains_key(&self.next_material) {
            self.next_material = self.next_material.wrapping_add(1);
        }
        self.materials
            .insert(self.next_material, RuntimeMaterial { source, gpu: None });
        self.materials_generation += 1;
        self.next_material
    }

    pub(crate) fn free_mesh(&mut self, mesh: u32) -> bool {
        let Some(entry) = self.meshes.remove(&mesh) else {
            return false;
        };
        self.freed_meshes
            .extend(entry.gpu.into_iter().map(|(handle, _)| handle));
        true
    }

    pub(crate) fn free_material(&mut self, material: u32) -> bool {
        let Some(entry) = self.materials.remove(&material) else {
            return false;
        };
        if let RuntimeMaterialSource::File(path) = &entry.source {
            self.material_files.remove(path);
        }
        self.freed_materials.extend(entry.gpu);
        self.materials_generation += 1;
        true
    }
}

impl RuntimeMesh {
    pub(crate) fn set(&mut self, data: RuntimeMeshData) {
        self.generation += 1;
        self.bounds = data.bounds();
        self.pending = Some(data);
    }
}

/// What an entity wears of the runtime meshes: which mesh, the material of each slot, and
/// whether it has a collider of it (`ACKEE_MESH_COLLIDER`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeMeshOf {
    pub mesh: u32,
    pub materials: Vec<u32>,
    pub flags: u32,
    /// The mesh's and the materials' generations the entity was last dressed with; `None`
    /// until the engine has.
    pub dressed: Option<(u64, u64)>,
}

impl Component for RuntimeMeshOf {}

/// The world's runtime meshes, made on first use.
pub(crate) fn meshes(world: &mut World) -> &mut RuntimeMeshes {
    if world.resource::<RuntimeMeshes>().is_none() {
        world.insert_resource(RuntimeMeshes::default());
    }
    world
        .resource_mut::<RuntimeMeshes>()
        .expect("inserted above")
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

/// The data, checked as `mesh_create` documents; `None` where it is refused.
pub fn check_mesh(
    positions: &[AckeeVec3],
    normals: &[AckeeVec3],
    uvs: &[AckeeVec2],
    colors: &[AckeeColor],
    indices: &[u32],
    submeshes: &[AckeeSubmesh],
) -> Option<RuntimeMeshData> {
    let vertices = positions.len();
    if vertices == 0
        || vertices > u32::MAX as usize
        || normals.len() != vertices
        || !(uvs.is_empty() || uvs.len() == vertices)
        || !(colors.is_empty() || colors.len() == vertices)
        || indices.is_empty()
        || !indices.len().is_multiple_of(3)
        || indices.iter().any(|&i| i as usize >= vertices)
    {
        return None;
    }
    let positions: Vec<[f32; 3]> = positions.iter().map(|v| [v.x, v.y, v.z]).collect();
    let normals: Vec<[f32; 3]> = normals.iter().map(|v| [v.x, v.y, v.z]).collect();
    let uvs: Vec<[f32; 2]> = uvs.iter().map(|v| [v.x, v.y]).collect();
    let colors: Vec<[f32; 4]> = colors.iter().map(|c| [c.r, c.g, c.b, c.a]).collect();
    if !finite(positions.as_flattened())
        || !finite(normals.as_flattened())
        || !finite(uvs.as_flattened())
        || !finite(colors.as_flattened())
    {
        return None;
    }
    let total = indices.len() as u64;
    let submeshes: Vec<RuntimeSubmesh> = if submeshes.is_empty() {
        vec![RuntimeSubmesh {
            first_index: 0,
            index_count: indices.len() as u32,
            material_slot: 0,
        }]
    } else {
        let mut runs = Vec::with_capacity(submeshes.len());
        for s in submeshes {
            if s.index_count == 0
                || !s.index_count.is_multiple_of(3)
                || !s.first_index.is_multiple_of(3)
                || u64::from(s.first_index) + u64::from(s.index_count) > total
            {
                return None;
            }
            runs.push(RuntimeSubmesh {
                first_index: s.first_index,
                index_count: s.index_count,
                material_slot: s.material_slot,
            });
        }
        runs
    };
    Some(RuntimeMeshData {
        positions,
        normals,
        uvs,
        colors,
        indices: indices.to_vec(),
        submeshes,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mesh_create(
    _: &mut HostState,
    world: &mut World,
    positions: &[AckeeVec3],
    normals: &[AckeeVec3],
    uvs: &[AckeeVec2],
    colors: &[AckeeColor],
    indices: &[u32],
    submeshes: &[AckeeSubmesh],
) -> u32 {
    match check_mesh(positions, normals, uvs, colors, indices, submeshes) {
        Some(data) => meshes(world).add_mesh(data),
        None => 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mesh_update(
    _: &mut HostState,
    world: &mut World,
    mesh: u32,
    positions: &[AckeeVec3],
    normals: &[AckeeVec3],
    uvs: &[AckeeVec2],
    colors: &[AckeeColor],
    indices: &[u32],
    submeshes: &[AckeeSubmesh],
) -> bool {
    let Some(data) = check_mesh(positions, normals, uvs, colors, indices, submeshes) else {
        return false;
    };
    match meshes(world).meshes.get_mut(&mesh) {
        Some(entry) => {
            entry.set(data);
            true
        }
        None => false,
    }
}

pub(crate) fn mesh_destroy(_: &mut HostState, world: &mut World, mesh: u32) -> bool {
    meshes(world).free_mesh(mesh)
}

pub(crate) fn material_create(
    _: &mut HostState,
    world: &mut World,
    desc: AckeeMaterialDesc,
    texture: Option<&str>,
) -> u32 {
    let numbers = [
        desc.base_color.r,
        desc.base_color.g,
        desc.base_color.b,
        desc.base_color.a,
        desc.emissive.x,
        desc.emissive.y,
        desc.emissive.z,
        desc.roughness,
        desc.metallic,
        desc.uv_scale.x,
        desc.uv_scale.y,
    ];
    if !finite(&numbers) {
        return 0;
    }
    let texture = match texture.filter(|t| !t.is_empty()) {
        Some(path) if !crate::api_ui_designer::plain_path(path) => return 0,
        Some(path) => Some(path.to_owned()),
        None => None,
    };
    meshes(world).add_material(RuntimeMaterialSource::Params { desc, texture })
}

pub(crate) fn material_load(_: &mut HostState, world: &mut World, path: &str) -> u32 {
    if !crate::api_ui_designer::plain_path(path) {
        return 0;
    }
    let all = meshes(world);
    if let Some(&material) = all.material_files.get(path) {
        return material;
    }
    let material = all.add_material(RuntimeMaterialSource::File(path.to_owned()));
    all.material_files.insert(path.to_owned(), material);
    material
}

pub(crate) fn material_destroy(_: &mut HostState, world: &mut World, material: u32) -> bool {
    meshes(world).free_material(material)
}

/// Dresses `entity` in `mesh`, or takes the runtime mesh it wears off for mesh 0.
pub(crate) fn wear(
    world: &mut World,
    entity: Entity,
    mesh: u32,
    materials: &[u32],
    flags: u32,
) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    if mesh != 0 {
        let all = meshes(world);
        let Some(entry) = all.meshes.get_mut(&mesh) else {
            return false;
        };
        if flags & ACKEE_MESH_COLLIDER != 0 {
            entry.wants_collider = true;
        }
    }
    undress(world, entity);
    if mesh != 0 {
        let _ = world.insert(
            entity,
            RuntimeMeshOf {
                mesh,
                materials: materials.to_vec(),
                flags,
                dressed: None,
            },
        );
    }
    true
}

/// Takes what a runtime mesh put on `entity` off it: its drawing and, where it had one, its
/// collider.
pub fn undress(world: &mut World, entity: Entity) {
    let Some(was) = world.remove::<RuntimeMeshOf>(entity) else {
        return;
    };
    if was.dressed.is_some() {
        let _ = world.remove::<MeshRenderer>(entity);
        let _ = world.remove::<MeshParts>(entity);
    }
    if was.flags & ACKEE_MESH_COLLIDER != 0 && world.remove::<Collider>(entity).is_some() {
        let _ = world.remove::<ColliderMesh>(entity);
        if let Some(physics) = world.resource_mut::<ackee_physics::Physics>() {
            physics.forget(entity);
        }
    }
}

pub(crate) fn mesh_spawn(
    _: &mut HostState,
    world: &mut World,
    mesh: u32,
    materials: &[u32],
    transform: Option<AckeeTransform>,
    flags: u32,
) -> AckeeEntity {
    if !world
        .resource::<RuntimeMeshes>()
        .is_some_and(|all| all.meshes.contains_key(&mesh))
    {
        return AckeeEntity::default();
    }
    let transform = transform
        .as_ref()
        .map(from_abi_transform)
        .unwrap_or_default();
    let entity = world.spawn_bundle((transform, ackee_scene::Name("Runtime mesh".into())));
    wear(world, entity, mesh, materials, flags);
    to_abi_entity(entity)
}

pub(crate) fn mesh_set_of(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    mesh: u32,
    materials: &[u32],
    flags: u32,
) -> bool {
    wear(world, from_abi_entity(entity), mesh, materials, flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v3(x: f32, y: f32, z: f32) -> AckeeVec3 {
        AckeeVec3 { x, y, z }
    }

    fn triangle() -> (Vec<AckeeVec3>, Vec<AckeeVec3>, Vec<u32>) {
        (
            vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(0.0, 0.0, 1.0)],
            vec![v3(0.0, 1.0, 0.0); 3],
            vec![0, 2, 1],
        )
    }

    #[test]
    fn a_triangle_is_one_submesh_of_slot_zero_with_its_bounds() {
        let (p, n, i) = triangle();
        let data = check_mesh(&p, &n, &[], &[], &i, &[]).expect("a good triangle");
        assert_eq!(
            data.submeshes,
            vec![RuntimeSubmesh {
                first_index: 0,
                index_count: 3,
                material_slot: 0
            }]
        );
        assert_eq!(data.bounds(), ([0.0, 0.0, 0.0], [1.0, 0.0, 1.0]));
    }

    #[test]
    fn bad_data_is_refused() {
        let (p, n, i) = triangle();
        let check = |p: &[AckeeVec3], n: &[AckeeVec3], i: &[u32], s: &[AckeeSubmesh]| {
            check_mesh(p, n, &[], &[], i, s).is_some()
        };
        assert!(!check(&[], &[], &[], &[]), "no vertices");
        assert!(!check(&p, &n[..2], &i, &[]), "a normal short");
        assert!(!check(&p, &n, &[0, 1], &[]), "not whole triangles");
        assert!(
            !check(&p, &n, &[0, 1, 3], &[]),
            "an index past the vertices"
        );
        let mut nan = p.clone();
        nan[1].x = f32::NAN;
        assert!(!check(&nan, &n, &i, &[]), "a value that is not finite");
        let outside = AckeeSubmesh {
            first_index: 3,
            index_count: 3,
            material_slot: 0,
        };
        assert!(!check(&p, &n, &i, &[outside]), "a submesh past the indices");
        let uvs = [AckeeVec2::default(); 2];
        assert!(
            check_mesh(&p, &n, &uvs, &[], &i, &[]).is_none(),
            "UVs for some vertices only"
        );
    }

    #[test]
    fn a_destroyed_mesh_hands_its_gpu_meshes_back() {
        let mut world = World::new();
        let (p, n, i) = triangle();
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        let mesh = mesh_create(&mut state, &mut world, &p, &n, &[], &[], &i, &[]);
        assert_ne!(mesh, 0);
        assert!(mesh_destroy(&mut state, &mut world, mesh));
        assert!(!mesh_destroy(&mut state, &mut world, mesh), "only once");
        assert_eq!(
            material_load(&mut state, &mut world, "a.material.ron"),
            material_load(&mut state, &mut world, "a.material.ron"),
            "one material per file"
        );
        assert_eq!(material_load(&mut state, &mut world, "../out.ron"), 0);
    }
}
