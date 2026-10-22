//! Impostors for any model (Phase 51g): an entity's `impostor` section draws its model as an
//! octahedral impostor in the distance.
//!
//! The section becomes a [`PendingImpostor`] when the entity spawns, a prefab's included (a
//! terrain scatter's props carry their layer's). Once the entity has its mesh and there is a
//! renderer, [`bake_pending`] bakes the impostor from what it draws -- its mesh and further
//! primitives with their materials, or its last level of detail's where it has levels -- and
//! gives the entity a [`MeshImpostor`], which the renderer draws past the section's distance
//! and cross-fades with the mesh over its fade. Baking is the renderer's, so it happens when
//! the scene loads rather than in the cook, which has none.
//!
//! Entities that draw the same meshes and materials with the same settings share one impostor
//! ([`ImpostorLibrary`]): a thousand scattered rocks of one prefab are one bake and one draw.
//! The last of them to go gives it back ([`release`]). A run without a renderer bakes nothing
//! and draws nothing, so headless reports are what they were.

use std::collections::{BTreeMap, HashMap};

use ackee_core::Handle;
use ackee_ecs::{Component, Entity, World};
use ackee_render::{
    GpuImpostor, ImpostorSettings, MeshImpostor, MeshLods, MeshParts, MeshRenderer, Renderer,
};
use ackee_scene::render_extras::ImpostorDesc;

/// An `impostor` section waiting for its entity's mesh and a renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PendingImpostor(pub ImpostorDesc);

impl Component for PendingImpostor {}

/// What makes two impostors the same bake: the meshes and materials, and the settings.
type Key = (Vec<u64>, [u32; 4]);

/// The impostors baked so far, each with how many entities draw it.
#[derive(Debug, Default)]
pub struct ImpostorLibrary {
    baked: BTreeMap<Key, (Handle<GpuImpostor>, u32)>,
    users: HashMap<Entity, Key>,
}

impl ImpostorLibrary {
    /// Impostors baked and still drawn.
    pub fn len(&self) -> usize {
        self.baked.len()
    }

    pub fn is_empty(&self) -> bool {
        self.baked.is_empty()
    }
}

/// The meshes and materials an entity draws far away: its last level of detail's where it has
/// levels, else its own mesh and further primitives.
fn parts_of(
    renderer: &MeshRenderer,
    parts: Option<&MeshParts>,
    lods: Option<&MeshLods>,
) -> Vec<(
    Handle<ackee_render::GpuMesh>,
    Handle<ackee_render::Material>,
)> {
    if let Some(lods) = lods.filter(|lods| lods.levels.len() > 1) {
        let last = lods.levels.len() - 1;
        let level = &lods.levels[last];
        let mut out = vec![(level.mesh, level.material.unwrap_or(renderer.material))];
        match lods.level_parts.len() == lods.levels.len() {
            true => out.extend(lods.level_parts[last].iter().map(|p| (p.mesh, p.material))),
            false => out.extend(
                parts
                    .iter()
                    .flat_map(|p| &p.parts)
                    .map(|p| (p.mesh, p.material)),
            ),
        }
        return out;
    }
    std::iter::once((renderer.mesh, renderer.material))
        .chain(
            parts
                .iter()
                .flat_map(|p| &p.parts)
                .map(|p| (p.mesh, p.material)),
        )
        .collect()
}

/// Each frame, before drawing: bakes the impostors of entities whose section is waiting and
/// whose mesh has arrived, in entity order, and gives them their [`MeshImpostor`].
pub fn bake_pending(world: &mut World) {
    if world.resource::<Renderer>().is_none() {
        return;
    }
    let mut pending: Vec<(Entity, ImpostorDesc, Vec<_>)> = world
        .query_ref::<(
            Entity,
            &PendingImpostor,
            &MeshRenderer,
            Option<&MeshParts>,
            Option<&MeshLods>,
        )>()
        .map(|(entity, pending, renderer, parts, lods)| {
            (entity, pending.0, parts_of(renderer, parts, lods))
        })
        .collect();
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|(entity, ..)| entity.to_bits());
    let mut library = world
        .remove_resource::<ImpostorLibrary>()
        .unwrap_or_default();
    for (entity, desc, parts) in pending {
        world.remove::<PendingImpostor>(entity);
        let settings = ImpostorSettings {
            frames: desc.frames.clamp(2, 32),
            resolution: desc.resolution.clamp(8, 512),
            hemisphere: desc.hemisphere,
            roughness: 0.85,
        };
        let key: Key = (
            parts
                .iter()
                .flat_map(|(mesh, material)| [mesh.to_bits(), material.to_bits()])
                .collect(),
            [
                settings.frames,
                settings.resolution,
                u32::from(settings.hemisphere),
                0,
            ],
        );
        let Some(renderer) = world.resource_mut::<Renderer>() else {
            break;
        };
        let handle = match library.baked.get_mut(&key) {
            Some((handle, users)) => {
                *users += 1;
                *handle
            }
            None => {
                let roughness = parts
                    .first()
                    .and_then(|(_, material)| renderer.material_desc(*material))
                    .map_or(0.85, |desc| desc.roughness);
                let handle = renderer.bake_impostor(
                    &parts,
                    ImpostorSettings {
                        roughness,
                        ..settings
                    },
                );
                library.baked.insert(key.clone(), (handle, 1));
                handle
            }
        };
        library.users.insert(entity, key);
        let _ = world.insert(
            entity,
            MeshImpostor {
                impostor: handle,
                distance: desc.distance,
                fade: desc.fade,
                shadows: desc.shadows,
            },
        );
    }
    world.insert_resource(library);
}

/// An entity going: its share of its impostor given back, and the impostor with the last share.
pub fn release(world: &mut World, entity: Entity) {
    let Some(key) = world
        .resource_mut::<ImpostorLibrary>()
        .and_then(|library| library.users.remove(&entity))
    else {
        return;
    };
    let gone = world.resource_mut::<ImpostorLibrary>().and_then(|library| {
        let (handle, users) = library.baked.get_mut(&key)?;
        *users = users.saturating_sub(1);
        let handle = *handle;
        (*users == 0).then(|| {
            library.baked.remove(&key);
            handle
        })
    });
    if let (Some(handle), Some(renderer)) = (gone, world.resource_mut::<Renderer>()) {
        renderer.destroy_impostor(handle);
    }
}
