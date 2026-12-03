//! Runtime meshes (ABI 1.54, ADR 0154): what gameplay made of geometry and materials this
//! frame, uploaded at the end of it, and the entities wearing them dressed.
//!
//! The script host keeps the meshes and materials gameplay made in
//! [`ackee_script_host::RuntimeMeshes`] and marks each entity wearing one with
//! [`RuntimeMeshOf`]. [`update_runtime_meshes`] runs after the frame's requests: it frees
//! what was destroyed, uploads every mesh made or changed (one GPU mesh per submesh) and
//! every material made, then gives each entity whose mesh or materials changed the
//! [`MeshRenderer`] and [`MeshParts`] an imported model would have — so it is drawn, lit,
//! shadowed and culled by its bounds the same way — and, where it asked, a triangle collider.
//!
//! Without a renderer (a headless run) nothing is uploaded and no entity is drawn; the
//! colliders are made all the same, so a simulation hits the same roads with or without one.

use std::path::Path;
use std::sync::Arc;

use ackee_asset::MeshData;
use ackee_core::Handle;
use ackee_ecs::{Entity, World};
use ackee_physics::{Collider, ColliderMesh, Physics};
use ackee_render::{Material, MeshPart, MeshParts, MeshRenderer, Renderer};
use ackee_scene::format::{
    ColliderDesc, MaterialDesc as SceneMaterial, MaterialTemplate, ShapeDesc,
};
use ackee_script_api::{
    ACKEE_MATERIAL_DOUBLE_SIDED, ACKEE_MATERIAL_NO_SHADOWS, ACKEE_MESH_COLLIDER, AckeeMaterialDesc,
};
use ackee_script_host::{RuntimeMaterialSource, RuntimeMeshData, RuntimeMeshOf, RuntimeMeshes};

use crate::game::{GameAssets, ModelMaterial, RenderAssetCache, build_material_desc};

/// Uploads what gameplay made of runtime meshes this frame and dresses the entities wearing
/// them. A frame without runtime meshes returns at once.
pub fn update_runtime_meshes(world: &mut World) {
    let Some(mut all) = world.remove_resource::<RuntimeMeshes>() else {
        return;
    };
    let drawn = !ackee_render::is_headless(world) && world.resource::<Renderer>().is_some();
    if drawn {
        upload(world, &mut all);
    } else {
        // Nothing to draw with: the geometry is needed only for colliders.
        for mesh in all.meshes.values_mut() {
            if let Some(data) = mesh.pending.take()
                && mesh.wants_collider
            {
                mesh.collider = Some(Arc::new(data.collider_geometry()));
            }
        }
        all.freed_meshes.clear();
        all.freed_materials.clear();
    }
    dress(world, &all, drawn);
    world.insert_resource(all);
}

/// Frees, uploads and makes on the renderer what changed.
fn upload(world: &mut World, all: &mut RuntimeMeshes) {
    let root = world
        .resource::<GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default();
    if world.resource::<RenderAssetCache>().is_none() {
        world.insert_resource(RenderAssetCache::default());
    }
    let mut cache = world
        .remove_resource::<RenderAssetCache>()
        .expect("inserted above");
    let renderer = world
        .resource_mut::<Renderer>()
        .expect("checked by the caller");
    for mesh in all.freed_meshes.drain(..) {
        renderer.remove_mesh(mesh);
    }
    for material in all.freed_materials.drain(..) {
        renderer.remove_material(material);
    }
    for mesh in all.meshes.values_mut() {
        let Some(data) = mesh.pending.take() else {
            continue;
        };
        if mesh.wants_collider {
            mesh.collider = Some(Arc::new(data.collider_geometry()));
        }
        let submeshes = split(data);
        // The same number of submeshes as before: each is replaced in place, so the handles
        // entities wear stay good. Otherwise new ones, and the old freed.
        if submeshes.len() == mesh.gpu.len() {
            for ((handle, slot), (part, new_slot)) in mesh.gpu.iter_mut().zip(&submeshes) {
                renderer.replace_dynamic_mesh(*handle, part);
                *slot = *new_slot;
            }
        } else {
            for (handle, _) in mesh.gpu.drain(..) {
                renderer.remove_mesh(handle);
            }
            mesh.gpu = submeshes
                .iter()
                .map(|(part, slot)| (renderer.upload_dynamic_mesh(part), *slot))
                .collect();
        }
    }
    let mut made = false;
    for material in all.materials.values_mut() {
        if material.gpu.is_some() {
            continue;
        }
        let desc = match &material.source {
            RuntimeMaterialSource::Params { desc, texture } => {
                params_material(&mut cache, renderer, &root, desc, texture.as_deref())
            }
            RuntimeMaterialSource::File(path) => {
                let scene = SceneMaterial::load(&root.join(path)).unwrap_or_else(|error| {
                    ackee_core::log::error!(%error, path = %path, "cannot load material");
                    SceneMaterial::default()
                });
                build_material_desc(
                    &mut cache,
                    renderer,
                    &root,
                    Some(&scene),
                    None,
                    ModelMaterial::First,
                )
            }
        };
        material.gpu = Some(renderer.create_material(desc));
        made = true;
    }
    if made {
        all.materials_generation += 1;
    }
    if all.default_material.is_none() {
        let desc = build_material_desc(
            &mut cache,
            renderer,
            &root,
            Some(&SceneMaterial::default()),
            None,
            ModelMaterial::First,
        );
        all.default_material = Some(renderer.create_material(desc));
    }
    world.insert_resource(cache);
}

/// A material from `material_create`'s parameters.
fn params_material(
    cache: &mut RenderAssetCache,
    renderer: &mut Renderer,
    root: &Path,
    desc: &AckeeMaterialDesc,
    texture: Option<&str>,
) -> ackee_render::MaterialDesc {
    let c = desc.base_color;
    let scene = SceneMaterial {
        template: if c.a < 1.0 {
            MaterialTemplate::Transparent
        } else {
            MaterialTemplate::Lit
        },
        base_color: [c.r, c.g, c.b, c.a],
        texture: texture.map(str::to_owned),
        metallic: desc.metallic.clamp(0.0, 1.0),
        roughness: desc.roughness.clamp(0.0, 1.0),
        emissive: [desc.emissive.x, desc.emissive.y, desc.emissive.z],
        double_sided: desc.flags & ACKEE_MATERIAL_DOUBLE_SIDED != 0,
        cast_shadows: Some(desc.flags & ACKEE_MATERIAL_NO_SHADOWS == 0),
        ..SceneMaterial::default()
    };
    let mut built = build_material_desc(
        cache,
        renderer,
        root,
        Some(&scene),
        None,
        ModelMaterial::First,
    );
    let scale = |s: f32| if s == 0.0 { 1.0 } else { s };
    built.texture_transform.scale = [scale(desc.uv_scale.x), scale(desc.uv_scale.y)];
    built
}

/// One mesh per submesh, holding only the vertices its indices name, with its material slot
/// and tangents ([`ackee_asset::fast_tangents`]: the renderer's own would cost a mesh rebuilt
/// every frame tens of milliseconds).
fn split(data: RuntimeMeshData) -> Vec<(MeshData, u32)> {
    let mut parts = split_vertices(data);
    for (part, _) in &mut parts {
        part.tangents =
            ackee_asset::fast_tangents(&part.positions, &part.normals, &part.uvs, &part.indices);
    }
    parts
}

fn split_vertices(data: RuntimeMeshData) -> Vec<(MeshData, u32)> {
    let whole = data.submeshes.len() == 1
        && data.submeshes[0].first_index == 0
        && data.submeshes[0].index_count as usize == data.indices.len();
    if whole {
        // One submesh of every index: the lists as they are, moved rather than copied.
        let slot = data.submeshes[0].material_slot;
        return vec![(
            MeshData {
                positions: data.positions,
                normals: data.normals,
                uvs: data.uvs,
                colors: data.colors,
                indices: data.indices,
                ..MeshData::default()
            },
            slot,
        )];
    }
    let mut remap = vec![u32::MAX; data.positions.len()];
    data.submeshes
        .iter()
        .map(|run| {
            let start = run.first_index as usize;
            let indices = &data.indices[start..start + run.index_count as usize];
            let mut part = MeshData::default();
            let mut used = Vec::new();
            part.indices = indices
                .iter()
                .map(|&i| {
                    let slot = &mut remap[i as usize];
                    if *slot == u32::MAX {
                        *slot = used.len() as u32;
                        used.push(i as usize);
                    }
                    *slot
                })
                .collect();
            part.positions = used.iter().map(|&i| data.positions[i]).collect();
            part.normals = used.iter().map(|&i| data.normals[i]).collect();
            if !data.uvs.is_empty() {
                part.uvs = used.iter().map(|&i| data.uvs[i]).collect();
            }
            if !data.colors.is_empty() {
                part.colors = used.iter().map(|&i| data.colors[i]).collect();
            }
            for &i in &used {
                remap[i] = u32::MAX;
            }
            (part, run.material_slot)
        })
        .collect()
}

/// Brings every entity wearing a runtime mesh up to date with it and its materials.
fn dress(world: &mut World, all: &RuntimeMeshes, drawn: bool) {
    let stale: Vec<(Entity, RuntimeMeshOf)> = world
        .query_ref::<(Entity, &RuntimeMeshOf)>()
        .filter(|(_, of)| {
            let now = all
                .meshes
                .get(&of.mesh)
                .map(|mesh| (mesh.generation, all.materials_generation));
            of.dressed != now || now.is_none()
        })
        .map(|(entity, of)| (entity, of.clone()))
        .collect();
    for (entity, of) in stale {
        let Some(mesh) = all.meshes.get(&of.mesh) else {
            // Its mesh was destroyed: it is drawn with nothing, and keeps nothing of it.
            ackee_script_host::undress_runtime_mesh(world, entity);
            continue;
        };
        if drawn && !mesh.gpu.is_empty() {
            if of.dressed.is_none() {
                // What it wore before (a prefab's model) is given back, as a despawn would.
                take_off_model(world, entity);
            }
            let material_of = |slot: u32| -> Handle<Material> {
                of.materials
                    .get(slot as usize)
                    .and_then(|m| all.materials.get(m))
                    .and_then(|m| m.gpu)
                    .or(all.default_material)
                    .expect("`upload` makes the default material")
            };
            let (first, rest) = mesh.gpu.split_first().expect("not empty");
            let _ = world.insert(
                entity,
                MeshRenderer {
                    mesh: first.0,
                    material: material_of(first.1),
                },
            );
            if rest.is_empty() {
                let _ = world.remove::<MeshParts>(entity);
            } else {
                let parts = rest
                    .iter()
                    .map(|&(mesh, slot)| MeshPart {
                        mesh,
                        material: material_of(slot),
                    })
                    .collect();
                let _ = world.insert(entity, MeshParts { parts });
            }
        }
        let remade_mesh = of
            .dressed
            .is_none_or(|(generation, _)| generation != mesh.generation);
        if of.flags & ACKEE_MESH_COLLIDER != 0
            && remade_mesh
            && let Some(geometry) = &mesh.collider
        {
            let collider = ColliderDesc {
                shape: ShapeDesc::TriMesh {
                    mesh: format!("runtime mesh {}", of.mesh),
                },
                ..ColliderDesc::default()
            };
            let _ = world.insert(entity, Collider(collider));
            let _ = world.insert(entity, ColliderMesh(geometry.clone()));
            if let Some(physics) = world.resource_mut::<Physics>() {
                physics.forget(entity);
            }
        }
        if let Some(worn) = world.get_mut::<RuntimeMeshOf>(entity) {
            worn.dressed = Some((mesh.generation, all.materials_generation));
        }
    }
}

/// Gives back the materials of a model an entity wore before a runtime mesh, as a despawn
/// gives them back, and takes the model's drawing off it.
fn take_off_model(world: &mut World, entity: Entity) {
    let mut materials: Vec<Handle<Material>> = Vec::new();
    if let Some(renderer) = world.remove::<MeshRenderer>(entity) {
        materials.push(renderer.material);
    }
    if let Some(parts) = world.remove::<MeshParts>(entity) {
        materials.extend(parts.parts.iter().map(|part| part.material));
    }
    for material in materials {
        crate::game::release_material(world, material);
    }
}

/// Before a despawn gives back what an entity holds: a runtime mesh's materials belong to the
/// runtime meshes, not to the entity, so its drawing is taken off first and nothing of it is
/// freed with the entity.
pub fn release(world: &mut World, entity: Entity) {
    if world.get::<RuntimeMeshOf>(entity).is_some() {
        let _ = world.remove::<MeshRenderer>(entity);
        let _ = world.remove::<MeshParts>(entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_script_host::RuntimeSubmesh;

    fn quad_pair() -> RuntimeMeshData {
        // Two quads side by side, eight vertices, each quad its own submesh.
        let mut positions = Vec::new();
        for x in 0..4 {
            positions.push([x as f32, 0.0, 0.0]);
            positions.push([x as f32, 0.0, 1.0]);
        }
        positions.truncate(8);
        RuntimeMeshData {
            normals: vec![[0.0, 1.0, 0.0]; positions.len()],
            uvs: Vec::new(),
            colors: Vec::new(),
            indices: vec![0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7],
            submeshes: vec![
                RuntimeSubmesh {
                    first_index: 0,
                    index_count: 6,
                    material_slot: 0,
                },
                RuntimeSubmesh {
                    first_index: 6,
                    index_count: 6,
                    material_slot: 1,
                },
            ],
            positions,
        }
    }

    #[test]
    fn each_submesh_keeps_only_its_own_vertices() {
        let parts = split(quad_pair());
        assert_eq!(parts.len(), 2);
        for (part, _) in &parts {
            assert_eq!(part.positions.len(), 4);
            assert_eq!(part.normals.len(), 4);
            assert_eq!(part.indices, vec![0, 1, 2, 2, 1, 3]);
        }
        assert_eq!(parts[1].0.positions[0], [2.0, 0.0, 0.0]);
        assert_eq!(parts[1].1, 1);
    }

    #[test]
    fn one_whole_submesh_is_the_mesh_as_given() {
        let mut data = quad_pair();
        data.submeshes = vec![RuntimeSubmesh {
            first_index: 0,
            index_count: 12,
            material_slot: 3,
        }];
        let parts = split(data);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].0.positions.len(), 8);
        assert_eq!(parts[0].1, 3);
    }
}
